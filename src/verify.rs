use crate::config;
use crate::paths::js_whitespace;
use crate::plan::{Obligations, Request};
use crate::{linked, plan, tasks};
use anyhow::Result;
use command_group::CommandGroup;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GateResult {
    name: String,
    command: String,
    passed: bool,
    exit_code: i32,
    duration_ms: u128,
    started_at_ms: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    cancelled: Option<bool>,
    output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    timed_out: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    pub passed: bool,
    #[serde(flatten)]
    explanation: plan::Explanation,
    gates: Vec<GateResult>,
    jobs: usize,
    wall_ms: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<Vec<String>>,
}

#[cfg(windows)]
fn shell(script: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new("cmd.exe");
    command
        .args(["/D", "/S", "/C"])
        .raw_arg(format!("\"{script}\""));
    command
}

#[cfg(not(windows))]
fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

#[derive(Default)]
struct Tail {
    chars: VecDeque<char>,
    count: usize,
}

impl Tail {
    fn push(&mut self, character: char, limit: usize) {
        if limit != 0 && self.chars.len() == limit {
            self.chars.pop_front();
        }
        self.chars.push_back(character);
        self.count += 1;
    }

    fn append(&mut self, other: Self, limit: usize) {
        self.count += other.count - other.chars.len();
        for character in other.chars {
            self.push(character, limit);
        }
    }
}

#[derive(Default)]
struct Capture {
    leading: Tail,
    body: Tail,
    trailing: Tail,
}

impl Capture {
    fn accept(&mut self, text: &str, limit: usize) {
        for character in text.chars() {
            if js_whitespace(character) {
                if self.body.count == 0 {
                    &mut self.leading
                } else {
                    &mut self.trailing
                }
                .push(character, limit);
            } else {
                if self.trailing.count != 0 {
                    self.body.append(std::mem::take(&mut self.trailing), limit);
                }
                self.body.push(character, limit);
            }
        }
    }
}

fn capture(mut stream: impl Read, limit: usize) -> io::Result<Capture> {
    let mut result = Capture::default();
    let mut buffer = [0u8; 8192];
    let mut pending = 0;
    loop {
        let size = stream.read(&mut buffer[pending..])?;
        if size == 0 {
            if pending != 0 {
                result.accept("�", limit);
            }
            return Ok(result);
        }
        let end = size + pending;
        let mut offset = 0;
        while offset < end {
            match std::str::from_utf8(&buffer[offset..end]) {
                Ok(text) => {
                    result.accept(text, limit);
                    offset = end;
                }
                Err(err) => {
                    let valid = offset + err.valid_up_to();
                    result.accept(std::str::from_utf8(&buffer[offset..valid]).unwrap(), limit);
                    offset = valid;
                    let Some(length) = err.error_len() else { break };
                    result.accept("�", limit);
                    offset += length;
                }
            }
        }
        buffer.copy_within(offset..end, 0);
        pending = end - offset;
    }
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
}

#[cfg(windows)]
extern "system" fn interrupt(code: u32) -> i32 {
    if code == 0 || code == 1 {
        INTERRUPTED.store(true, Ordering::Relaxed);
        1
    } else {
        0
    }
}

#[cfg(unix)]
unsafe extern "C" {
    fn signal(number: std::ffi::c_int, handler: usize) -> usize;
}

#[cfg(unix)]
extern "C" fn interrupt(_: std::ffi::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

pub(crate) struct InterruptGuard {
    #[cfg(unix)]
    previous: usize,
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        // The handler is only registered for the lifetime of this command.
        #[cfg(unix)]
        unsafe {
            signal(2, self.previous);
        }
        #[cfg(windows)]
        unsafe {
            SetConsoleCtrlHandler(interrupt, 0);
        }
        INTERRUPTED.store(false, Ordering::Relaxed);
    }
}

pub(crate) fn install_interrupt_handler() -> io::Result<InterruptGuard> {
    INTERRUPTED.store(false, Ordering::Relaxed);
    #[cfg(unix)]
    {
        // Pass the prior disposition as an integer because SIG_DFL/SIG_IGN are
        // sentinels, not valid Rust function pointers.
        let previous = unsafe { signal(2, interrupt as *const () as usize) };
        if previous == usize::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(InterruptGuard { previous })
    }
    #[cfg(windows)]
    {
        if unsafe { SetConsoleCtrlHandler(interrupt, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(InterruptGuard {})
    }
    #[cfg(not(any(unix, windows)))]
    Ok(InterruptGuard {})
}

pub(crate) fn is_interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

pub(crate) fn check_interrupted() -> io::Result<()> {
    if is_interrupted() {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}

fn cancelled(local: &AtomicBool, external: Option<&AtomicBool>) -> bool {
    local.load(Ordering::Acquire)
        || is_interrupted()
        || external.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn execute(
    gate: &config::Gate,
    cwd: &Path,
    stopped: impl Fn() -> bool,
) -> Result<(i32, String, bool, bool)> {
    if stopped() {
        return Ok((130, String::new(), false, true));
    }
    let limit = gate.max_output_chars;
    let mut command = shell(&gate.command);
    command
        .current_dir(cwd)
        .envs(&gate.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    let child = command.group().kill_on_drop(true).spawn();
    #[cfg(not(windows))]
    let child = command.group_spawn();
    let mut group = match child {
        Ok(group) => group,
        Err(err) => {
            return Ok((
                1,
                format!(
                    "Cannot start gate `{}` in {}: {err}",
                    gate.name,
                    crate::paths::display(cwd)
                ),
                false,
                false,
            ));
        }
    };
    let out = group.inner().stdout.take().unwrap();
    let err = group.inner().stderr.take().unwrap();
    let stdout = thread::spawn(move || capture(out, limit));
    let stderr = thread::spawn(move || capture(err, limit));
    let start = Instant::now();
    let status = (|| loop {
        if let Some(status) = group.inner().try_wait()?
            && stdout.is_finished()
            && stderr.is_finished()
        {
            break Ok::<_, io::Error>((status.code().unwrap_or(1), false, false));
        }
        if stopped() {
            group.kill()?;
            group.inner().wait()?;
            break Ok((130, false, true));
        }
        if gate.timeout_ms != 0 && start.elapsed() >= Duration::from_millis(gate.timeout_ms) {
            group.kill()?;
            group.inner().wait()?;
            break Ok((124, true, false));
        }
        thread::sleep(Duration::from_millis(4));
    })();
    if status.is_err() {
        // On wait/kill errors, make a best-effort cleanup of this gate only.
        let _ = group.kill();
        let _ = group.inner().wait();
    }
    let (code, timed_out, was_cancelled) = status?;
    let out = stdout
        .join()
        .map_err(|_| anyhow::anyhow!("gate stdout reader failed"))??;
    let err = stderr
        .join()
        .map_err(|_| anyhow::anyhow!("gate stderr reader failed"))??;
    let mut tail = out.body;
    if err.body.count != 0 {
        if tail.count != 0 {
            tail.append(out.trailing, limit);
            tail.push('\n', limit);
            tail.append(err.leading, limit);
        }
        tail.append(err.body, limit);
    }
    let omitted = tail.count - tail.chars.len();
    let mut output = if omitted == 0 {
        String::new()
    } else {
        format!("[truncated: omitted {omitted} chars]\n")
    };
    output.extend(tail.chars);
    if timed_out {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&format!("[timed out after {}ms]", gate.timeout_ms));
    }
    Ok((code, output, timed_out, was_cancelled))
}

fn run(
    root: &Path,
    request: &Request<'_>,
    obligations: &Obligations,
    cancellation: Option<&AtomicBool>,
) -> Result<Report> {
    let plan::Prepared {
        gates: selected,
        jobs,
        skipped,
        mut explanation,
    } = plan::prepare(root, request, obligations)?;
    let fail_fast = request.fail_fast;
    if request.preview {
        explanation.finish(selected.len(), false);
        return Ok(Report {
            passed: explanation.ready() && !cancellation.is_some_and(|c| c.load(Ordering::Acquire)),
            explanation,
            jobs,
            skipped,
            gates: Vec::new(),
            wall_ms: 0,
        });
    }
    let start = Instant::now();
    let stop = AtomicBool::new(false);
    let (send, recv) = mpsc::channel();
    let mut pending = (0..selected.len()).collect::<VecDeque<_>>();
    let mut running: Vec<usize> = Vec::new();
    let mut results = Vec::new();
    let mut error = None;
    thread::scope(|scope| {
        loop {
            while running.len() < jobs && !cancelled(&stop, cancellation) {
                // Do not skip an exclusive gate: it is a barrier in config
                // order. A grouped gate may wait while distinct groups run.
                let mut next = None;
                for (position, &index) in pending.iter().enumerate() {
                    let gate = &selected[index];
                    if gate.serial {
                        if running.is_empty() {
                            next = Some(position);
                        }
                        break;
                    }
                    if running.iter().all(|&active| {
                        !selected[active].serial
                            && (gate.group.is_none() || gate.group != selected[active].group)
                    }) {
                        next = Some(position);
                        break;
                    }
                }
                let Some(index) = next.and_then(|pos| pending.remove(pos)) else {
                    break;
                };
                let gate = &selected[index];
                let send = send.clone();
                let stop = &stop;
                running.push(index);
                scope.spawn(move || {
                    let cwd = gate
                        .cwd
                        .as_ref()
                        .map_or_else(|| root.to_path_buf(), |dir| root.join(dir));
                    let began = Instant::now();
                    let result = execute(gate, &cwd, || cancelled(stop, cancellation)).map(
                        |(exit_code, output, timed_out, was_cancelled)| GateResult {
                            name: gate.name.clone(),
                            command: gate.command.clone(),
                            passed: exit_code == 0 && !was_cancelled,
                            exit_code,
                            duration_ms: began.elapsed().as_millis(),
                            started_at_ms: began.duration_since(start).as_millis(),
                            output,
                            timed_out: timed_out.then_some(true),
                            cancelled: was_cancelled.then_some(true),
                        },
                    );
                    if result.as_ref().is_err()
                        || (fail_fast && result.as_ref().is_ok_and(|gate| !gate.passed))
                    {
                        stop.store(true, Ordering::Release);
                    }
                    let _ = send.send((index, result));
                });
            }
            if running.is_empty() {
                break;
            }
            // Return regularly so external cancellation is observable without
            // having to wait for a previously running gate to finish normally.
            if let Ok((index, result)) = recv.recv_timeout(Duration::from_millis(10)) {
                running.retain(|active| *active != index);
                match result {
                    Ok(report) => results.push((index, report)),
                    Err(failure) => {
                        error.get_or_insert(failure);
                    }
                }
            }
        }
    });
    if let Some(error) = error {
        return Err(error);
    }
    results.sort_unstable_by_key(|(index, _)| *index);
    if !pending.is_empty() {
        let reason = if cancellation.is_some_and(|c| c.load(Ordering::Acquire)) || is_interrupted()
        {
            "cancelled"
        } else {
            "fail_fast"
        };
        for i in pending {
            explanation
                .skipped_details
                .push(json!({"gate":selected[i].name,"reason":reason}));
        }
    }
    explanation.executed = results.len();
    let incomplete = results.len() != selected.len()
        || results
            .iter()
            .any(|(_, g)| g.cancelled == Some(true) || g.timed_out == Some(true));
    explanation.finish(results.len(), incomplete);
    Ok(Report {
        passed: explanation.ready()
            && !cancelled(&stop, cancellation)
            && results.iter().all(|(_, gate)| gate.passed),
        explanation,
        jobs,
        wall_ms: start.elapsed().as_millis(),
        gates: results.into_iter().map(|(_, report)| report).collect(),
        skipped,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MultiReport {
    passed: bool,
    executed: usize,
    coverage: &'static str,
    gaps: Vec<Value>,
    wall_ms: u128,
    repos: Vec<RepoReport>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skipped_repos: Vec<String>,
}

#[derive(Serialize)]
struct RepoReport {
    name: String,
    root: String,
    #[serde(flatten)]
    report: Report,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn run_many(
    repos: &[crate::repos::RepoTarget],
    skipped_repos: &[String],
    request: &Request<'_>,
    obligations: &Obligations,
    cancellation: Option<&AtomicBool>,
) -> Result<MultiReport> {
    let mut gaps: Vec<_> = skipped_repos.iter().map(|name| json!({
        "repository":name, "reason":"not_checked_out","required":obligations.missing.contains(name)
    })).collect();
    let start = Instant::now();
    let policy_stop = AtomicBool::new(false);
    let mut reports = Vec::with_capacity(repos.len());
    let mut skipped_repos = skipped_repos.to_vec();
    for repo in repos {
        if cancelled(&policy_stop, cancellation) {
            gaps.push(json!({"repository":repo.name,"reason":if policy_stop.load(Ordering::Acquire) { "fail_fast" } else { "cancelled" }}));
            skipped_repos.push(repo.name.clone());
            continue;
        }
        let began = Instant::now();
        let (report, error) = match run(&repo.root, request, obligations, cancellation) {
            Ok(report) => (report, None),
            Err(error) => (
                Report {
                    passed: false,
                    explanation: plan::Explanation {
                        execution_source: "worktree",
                        coverage: "none",
                        gaps: vec![json!({"reason":"planning_error","required":true})],
                        ..Default::default()
                    },
                    gates: Vec::new(),
                    jobs: 0,
                    wall_ms: began.elapsed().as_millis(),
                    skipped: None,
                },
                Some(format!("{error:#}")),
            ),
        };
        for gap in &report.explanation.gaps {
            let mut gap = gap.clone();
            gap["repository"] = json!(repo.name);
            gaps.push(gap);
        }
        if request.fail_fast && !request.preview && !report.passed {
            policy_stop.store(true, Ordering::Release);
        }
        reports.push(RepoReport {
            name: repo.name.clone(),
            root: crate::paths::display(&repo.root),
            report,
            error,
        });
    }
    let executed = reports.iter().map(|r| r.report.explanation.executed).sum();
    let coverage = if reports
        .iter()
        .all(|r| r.report.explanation.coverage == "none")
    {
        "none"
    } else if !skipped_repos.is_empty()
        || reports
            .iter()
            .any(|r| r.report.explanation.coverage != "complete")
    {
        "partial"
    } else {
        "complete"
    };
    Ok(MultiReport {
        executed,
        coverage,
        gaps,
        passed: obligations.missing.is_empty()
            && !cancelled(&policy_stop, cancellation)
            && reports.iter().all(|repo| repo.report.passed),
        wall_ms: start.elapsed().as_millis(),
        repos: reports,
        skipped_repos,
    })
}

pub(crate) fn check(
    root: &Path,
    links: linked::Options<'_>,
    request: Request<'_>,
    cancellation: Option<&AtomicBool>,
) -> Result<(Value, bool)> {
    let (selection, obligations) = plan::resolve(root, links, &request)?;
    let multi = links.requested()
        || request.task.is_some()
        || selection.targets.len() > 1
        || !selection.skipped_repos.is_empty();
    let task = request
        .task
        .map(|id| tasks::acceptance(root, id, request.record))
        .transpose()?;
    let (mut value, success) = if multi {
        let report = run_many(
            &selection.targets,
            &selection.skipped_repos,
            &request,
            &obligations,
            cancellation,
        )?;
        (json!(report), report.passed)
    } else {
        let report = run(&obligations.primary, &request, &obligations, cancellation)?;
        (json!(report), report.passed)
    };
    if !obligations.triggers.is_empty() {
        value["contracts"] = json!(obligations.triggers);
    }
    if request.preview {
        // A plan is never evidence that a command succeeded.
        fn preview(value: &mut Value) {
            let map = value.as_object_mut().unwrap();
            let ready = map.remove("passed").unwrap();
            map.insert("ready".into(), ready);
            let planned = map.remove("coverage").unwrap();
            map.insert("plannedCoverage".into(), planned);
            map.insert("plan".into(), json!(true));
        }
        preview(&mut value);
        if let Some(rows) = value.get_mut("repos").and_then(Value::as_array_mut) {
            for row in rows {
                preview(row);
            }
        }
    }
    if let Some(task) = task {
        task.attach(root, &mut value, request.record)?;
    }
    Ok((value, success))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git;

    #[test]
    fn capture_decodes_chunk_boundaries_and_keeps_only_the_unicode_tail() {
        let input = format!(" {}🚀文 \t", "x".repeat(8190));
        let captured = capture(input.as_bytes(), 3).unwrap();
        assert_eq!(captured.body.count, 8192);
        assert_eq!(captured.body.chars.into_iter().collect::<String>(), "x🚀文");
        assert_eq!(captured.leading.count, 1);
        assert_eq!(captured.trailing.count, 2);
    }
    fn test_repo(config: &str) -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".keel")).unwrap();
        std::fs::write(repo.path().join(".keel/config.yaml"), config).unwrap();
        repo
    }

    fn delay(ms: u64) -> String {
        if cfg!(windows) {
            format!(
                "powershell -NoProfile -NonInteractive -Command \"Start-Sleep -Milliseconds {ms}\""
            )
        } else {
            format!("sleep {:.3}", ms as f64 / 1000.0)
        }
    }

    #[test]
    fn parallel_runs_overlap_and_preserve_config_order() {
        let rendezvous = |own: &str, peer: &str| {
            if cfg!(windows) {
                format!(
                    "powershell -NoProfile -NonInteractive -Command \"Set-Content -LiteralPath '{own}' 'ready'; while (-not (Test-Path -LiteralPath '{peer}')) {{ Start-Sleep -Milliseconds 25 }}\""
                )
            } else {
                format!("printf ready > {own}; while [ ! -f {peer} ]; do sleep 0.025; done")
            }
        };
        let first = rendezvous("first.ready", "second.ready");
        let second = rendezvous("second.ready", "first.ready");
        let parallel_repo = test_repo(&format!(
            "verify:\n  jobs: 2\n  gates:\n  - name: first\n    timeoutMs: 45000\n    command: >-\n      {first}\n  - name: second\n    timeoutMs: 45000\n    command: >-\n      {second}\n"
        ));
        // Each gate needs the other to start before it can finish. A serial
        // scheduler deadlocks until the safety timeout, regardless of CPU load.
        let parallel = run(
            parallel_repo.path(),
            &Request::default(),
            &Obligations::default(),
            None,
        )
        .unwrap();
        assert!(parallel.passed);
        assert_eq!(parallel.jobs, 2);
        assert_eq!(
            parallel
                .gates
                .iter()
                .map(|gate| gate.name.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"],
        );

        let check_marker = if cfg!(windows) {
            "if not exist finished.marker exit /b 1"
        } else {
            "test -f finished.marker"
        };
        let serial_repo = test_repo(&format!(
            "verify:\n  jobs: 2\n  gates:\n  - {{name: first, command: 'echo done > finished.marker'}}\n  - {{name: second, command: '{check_marker}'}}\n"
        ));
        let serial = run(
            serial_repo.path(),
            &Request {
                jobs: Some("1".parse().unwrap()),
                ..Default::default()
            },
            &Obligations::default(),
            None,
        )
        .unwrap();
        assert!(serial.passed);
        assert_eq!(serial.jobs, 1);
        assert_eq!(serial.gates.len(), 2);
        assert_eq!(serial.gates[0].name, "first");
        assert_eq!(serial.gates[1].name, "second");
        assert!(
            serial.gates[0].started_at_ms + serial.gates[0].duration_ms
                <= serial.gates[1].started_at_ms
        );
    }

    #[test]
    fn exclusive_barrier_and_groups_do_not_overlap() {
        let delay = delay(250);
        let repo = test_repo(&format!(
            "verify:\n  jobs: 4\n  gates:\n  - {{name: a, command: '{delay}', group: x}}\n  - {{name: b, command: '{delay}', group: x}}\n  - {{name: sole, command: '{delay}', serial: true}}\n  - {{name: c, command: '{delay}', group: z}}\n"
        ));
        let report = run(
            repo.path(),
            &Request::default(),
            &Obligations::default(),
            None,
        )
        .unwrap();
        assert!(report.passed);
        for pair in report.gates.windows(2) {
            assert!(pair[0].started_at_ms + pair[0].duration_ms <= pair[1].started_at_ms);
        }
    }

    #[test]
    fn fail_fast_terminates_running_gate_without_starting_pending_gates() {
        let fast = delay(600);
        let slow = delay(6000);
        let failure = if cfg!(windows) {
            format!("{fast} & exit /b 7")
        } else {
            format!("{fast}; exit 7")
        };
        let repo = test_repo(&format!(
            "verify:\n  jobs: 2\n  gates:\n  - {{name: fail, command: '{failure}'}}\n  - {{name: slow, command: '{slow}'}}\n  - {{name: pending, command: 'echo should-not-run'}}\n"
        ));
        let report = run(
            repo.path(),
            &Request {
                fail_fast: true,
                ..Default::default()
            },
            &Obligations::default(),
            None,
        )
        .unwrap();
        assert!(!report.passed);
        assert_eq!(report.gates.len(), 2);
        assert_eq!(report.gates[0].exit_code, 7);
        assert_eq!(report.gates[1].cancelled, Some(true));
        assert_eq!(report.gates[1].timed_out, None);
        assert!(report.wall_ms < 5000);
    }

    fn target(name: &str, repo: &tempfile::TempDir) -> crate::repos::RepoTarget {
        crate::repos::RepoTarget {
            name: name.to_owned(),
            root: repo.path().to_owned(),
            selection: "explicit".to_owned(),
        }
    }

    #[test]
    fn multi_repository_failure_policy_reports_deterministic_order() {
        let fail = if cfg!(windows) { "exit /b 9" } else { "exit 9" };
        let a = test_repo(&format!(
            "verify:\n  gates: [{{name: fail, command: '{fail}'}}]\n"
        ));
        let b = test_repo("verify:\n  gates: [{name: marker, command: 'echo ok>ran.marker'}]\n");
        let repos = [target("a", &a), target("b", &b)];
        let result = run_many(
            &repos,
            &["offline".into()],
            &Request {
                fail_fast: true,
                ..Default::default()
            },
            &Obligations::default(),
            None,
        )
        .unwrap();
        assert!(!result.passed);
        assert_eq!(result.repos[0].name, "a");
        assert_eq!(result.repos[0].report.gates[0].exit_code, 9);
        assert_eq!(result.skipped_repos, ["offline", "b"]);
        assert!(!b.path().join("ran.marker").exists());
        let result = run_many(
            &repos,
            &[],
            &Request::default(),
            &Obligations::default(),
            None,
        )
        .unwrap();
        assert!(!result.passed);
        assert_eq!(result.repos[1].name, "b");
        assert!(result.repos[1].report.passed);
        assert!(b.path().join("ran.marker").exists());
    }

    #[test]
    fn multi_repository_cancellation_stops_the_later_repository() {
        let separator = if cfg!(windows) { " & " } else { "; " };
        let slow = delay(6000);
        let a = test_repo(&format!(
            "verify:\n  gates: [{{name: slow, command: 'echo yes>started.marker{separator}{slow}'}}]\n"
        ));
        let b = test_repo("verify:\n  gates: [{name: marker, command: 'echo ok>ran.marker'}]\n");
        let repos = [target("a", &a), target("b", &b)];
        let cancellation = AtomicBool::new(false);
        let result = thread::scope(|scope| {
            scope.spawn(|| {
                let start = Instant::now();
                while !a.path().join("started.marker").exists()
                    && start.elapsed() < Duration::from_secs(3)
                {
                    thread::sleep(Duration::from_millis(10));
                }
                cancellation.store(true, Ordering::Release);
            });
            run_many(
                &repos,
                &[],
                &Request::default(),
                &Obligations::default(),
                Some(&cancellation),
            )
            .unwrap()
        });
        assert!(a.path().join("started.marker").exists());
        assert!(!result.passed);
        assert_eq!(result.repos.len(), 1);
        assert_eq!(result.repos[0].report.gates[0].cancelled, Some(true));
        assert_eq!(result.skipped_repos, ["b"]);
        assert!(!b.path().join("ran.marker").exists());
    }

    #[test]
    fn multi_repository_staged_filters_are_calculated_separately() {
        let settings = "verify:\n  gates:\n  - {name: left, command: 'echo left', paths: [left.flag]}\n  - {name: right, command: 'echo right', paths: [right.flag]}\n";
        let a = test_repo(settings);
        let b = test_repo(settings);
        for (repo, changed) in [(&a, "left.flag"), (&b, "right.flag")] {
            let invoke = |args: &[&str]| {
                let output = Command::new("git")
                    .args(args)
                    .current_dir(repo.path())
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            };
            invoke(&["init", "--quiet"]);
            std::fs::write(repo.path().join(changed), "synthetic").unwrap();
            invoke(&["add", "-f", "--", changed]);
        }
        let repos = [target("a", &a), target("b", &b)];
        let result = run_many(
            &repos,
            &[],
            &Request {
                mode: Some(git::Changes::Staged),
                ..Default::default()
            },
            &Obligations::default(),
            None,
        )
        .unwrap();
        assert!(result.passed);
        assert_eq!(result.repos[0].report.gates[0].name, "left");
        assert_eq!(result.repos[1].report.gates[0].name, "right");
        assert_eq!(result.repos[0].report.skipped.as_ref().unwrap(), &["right"]);
        assert_eq!(result.repos[1].report.skipped.as_ref().unwrap(), &["left"]);
    }

    #[test]
    fn request_cancellation_stops_only_its_running_gate() {
        let slow = delay(6000);
        let repo = test_repo(&format!(
            "verify:\n  jobs: 1\n  gates:\n  - {{name: running, command: '{slow}'}}\n  - {{name: pending, command: 'echo should-not-run'}}\n"
        ));
        let cancellation = AtomicBool::new(false);
        let report = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(450));
                cancellation.store(true, Ordering::Release);
            });
            run(
                repo.path(),
                &Request::default(),
                &Obligations::default(),
                Some(&cancellation),
            )
            .unwrap()
        });
        assert!(!report.passed);
        assert_eq!(report.gates.len(), 1);
        assert_eq!(report.gates[0].cancelled, Some(true));
        assert!(report.wall_ms < 5000);
    }
}
