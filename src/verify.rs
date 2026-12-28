use crate::compact::{Family, Outcome, Reducer, Summary, finish};
use crate::compact_store::{Stream, Transcript};
use crate::config;
use crate::paths::js_whitespace;
use crate::plan::{Obligations, OutputMode, Request};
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
    output_id: Option<String>,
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
    reducer: Option<Reducer>,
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

fn capture(
    mut stream: impl Read,
    limit: usize,
    mode: Option<(Family, OutputMode)>,
    original: Stream,
) -> io::Result<Capture> {
    let mut result = Capture {
        reducer: mode.map(|(family, _)| Reducer::with_stream(family, original)),
        ..Default::default()
    };
    let keep_tail = matches!(mode, None | Some((_, OutputMode::Full)));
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
        if let Some(reducer) = &mut result.reducer {
            reducer.push(&buffer[pending..end]);
        }
        if !keep_tail {
            continue;
        }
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

type Save<'a> =
    dyn Fn(&Path, &str, u64, u64, Option<Transcript>) -> Result<Option<String>> + Sync + 'a;

struct Recorder<'a> {
    start: fn(&Path) -> Stream,
    save: &'a Save<'a>,
}

enum Execution {
    Plain(Outcome, String),
    Measured(Summary),
}

impl Execution {
    fn outcome(&self) -> Outcome {
        match self {
            Self::Plain(outcome, _) => *outcome,
            Self::Measured(summary) => summary.outcome,
        }
    }

    fn into_output(self, root: &Path, record: Option<&Recorder<'_>>) -> (String, Option<String>) {
        match self {
            Self::Plain(_, output) => (output, None),
            Self::Measured(summary) => {
                let id = record.and_then(|record| {
                    (record.save)(
                        root,
                        summary.family,
                        summary.input_chars,
                        summary.output_chars,
                        summary.retained,
                    )
                    .ok()
                    .flatten()
                });
                (summary.output, id)
            }
        }
    }
}

fn execute(
    gate: &config::Gate,
    cwd: &Path,
    start_stream: impl Fn() -> Stream,
    output_mode: Option<OutputMode>,
    stopped: impl Fn() -> bool,
) -> Result<Execution> {
    if stopped() {
        return Ok(Execution::Plain(
            Outcome {
                exit_code: 130,
                cancelled: true,
                ..Default::default()
            },
            output_mode.map_or_else(String::new, |_| "[cancelled]".into()),
        ));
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
            return Ok(Execution::Plain(
                Outcome {
                    exit_code: 1,
                    ..Default::default()
                },
                format!(
                    "Cannot start gate `{}` in {}: {err}",
                    gate.name,
                    crate::paths::display(cwd)
                ),
            ));
        }
    };
    let out = group.inner().stdout.take().unwrap();
    let err = group.inner().stderr.take().unwrap();
    let mode = output_mode.map(|mode| (Family::for_gate(&gate.command), mode));
    let out_stream = start_stream();
    let err_stream = start_stream();
    let stdout = thread::spawn(move || capture(out, limit, mode, out_stream));
    let stderr = thread::spawn(move || capture(err, limit, mode, err_stream));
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
    let mut out = stdout
        .join()
        .map_err(|_| anyhow::anyhow!("gate stdout reader failed"))??;
    let mut err = stderr
        .join()
        .map_err(|_| anyhow::anyhow!("gate stderr reader failed"))??;
    let outcome = Outcome {
        exit_code: code,
        timed_out_ms: timed_out.then_some(gate.timeout_ms),
        cancelled: was_cancelled,
    };
    let Some(mode) = output_mode else {
        return Ok(Execution::Plain(
            outcome,
            tail_output(out, err, limit, outcome.timed_out_ms, false),
        ));
    };
    let mut summary = finish(
        out.reducer.take().unwrap(),
        err.reducer.take().unwrap(),
        outcome,
        limit,
    );
    match mode {
        OutputMode::Full => {
            summary.output = tail_output(out, err, limit, outcome.timed_out_ms, was_cancelled);
        }
        OutputMode::FailuresOnly if code == 0 && !was_cancelled && !timed_out => {
            summary.output = success_evidence(&summary.output);
        }
        _ => return Ok(Execution::Measured(summary)),
    }
    summary.output_chars = summary.output.chars().count() as u64;
    Ok(Execution::Measured(summary))
}

fn success_evidence(output: &str) -> String {
    let mut keep_context = false;
    output
        .split_inclusive('\n')
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            let text = lower.trim();
            let node_pass = text.starts_with("✔ ") && text.ends_with("ms)");
            keep_context = (keep_context && line.starts_with([' ', '\t']))
                || (text.starts_with("# ") && text.ends_with(|ch: char| ch.is_ascii_digit()))
                || text.starts_with("ℹ ")
                || line.contains("SKIP")
                || (!node_pass && (text.contains("skip") || text.contains("error")))
                || [
                    "execut",
                    "ignor",
                    "not run",
                    "disabled",
                    "todo",
                    "truncat",
                    "incomplete",
                    "coverage",
                    "gap",
                    "cancel",
                    "timeout",
                    "timed out",
                    "warn",
                    "fail",
                    "fatal",
                    "panic",
                    "assert",
                    "traceback",
                    "exception",
                    "not ok",
                    "--> ",
                    "test result:",
                    "tests:",
                    " passed",
                    "tests run",
                ]
                .iter()
                .any(|word| text.contains(word));
            keep_context
        })
        .collect()
}

fn tail_output(
    out: Capture,
    err: Capture,
    limit: usize,
    timed_out_ms: Option<u64>,
    was_cancelled: bool,
) -> String {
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
    if let Some(marker) = timed_out_ms
        .map(|ms| format!("[timed out after {ms}ms]"))
        .or_else(|| was_cancelled.then(|| "[cancelled]".to_owned()))
    {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&marker);
    }
    output
}

fn run(
    root: &Path,
    request: &Request<'_>,
    obligations: &Obligations,
    cancellation: Option<&AtomicBool>,
    record_output: Option<&Recorder<'_>>,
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
                    let stream = || {
                        request
                            .output_mode
                            .and(record_output)
                            .map_or_else(Stream::default, |recorder| (recorder.start)(root))
                    };
                    let result = execute(gate, &cwd, stream, request.output_mode, || {
                        cancelled(stop, cancellation)
                    })
                    .map(|execution| {
                        let duration_ms = began.elapsed().as_millis();
                        let outcome = execution.outcome();
                        let passed = outcome.exit_code == 0 && !outcome.cancelled;
                        if fail_fast && !passed {
                            stop.store(true, Ordering::Release);
                        }
                        let (output, output_id) = execution.into_output(root, record_output);
                        GateResult {
                            name: gate.name.clone(),
                            command: gate.command.clone(),
                            passed,
                            exit_code: outcome.exit_code,
                            duration_ms,
                            started_at_ms: began.duration_since(start).as_millis(),
                            output,
                            output_id,
                            timed_out: outcome.timed_out_ms.map(|_| true),
                            cancelled: outcome.cancelled.then_some(true),
                        }
                    });
                    if result.is_err() {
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
    record_output: Option<&Recorder<'_>>,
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
        let (report, error) = match run(
            &repo.root,
            request,
            obligations,
            cancellation,
            record_output,
        ) {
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
    let record_output = Some(&Recorder {
        start: |root| Stream::new(Some(root)),
        save: &crate::compact_store::record,
    });
    let (mut value, success) = if multi {
        let report = run_many(
            &selection.targets,
            &selection.skipped_repos,
            &request,
            &obligations,
            cancellation,
            record_output,
        )?;
        (json!(report), report.passed)
    } else {
        let report = run(
            &obligations.primary,
            &request,
            &obligations,
            cancellation,
            record_output,
        )?;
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
        let captured = capture(input.as_bytes(), 3, None, Stream::default()).unwrap();
        assert_eq!(captured.body.count, 8192);
        assert_eq!(captured.body.chars.into_iter().collect::<String>(), "x🚀文");
        assert_eq!(captured.leading.count, 1);
        assert_eq!(captured.trailing.count, 2);
    }

    #[test]
    fn reducers_receive_only_new_bytes_including_untrimmed_split_unicode() {
        let input = format!(" {}🚀文 \t", "x".repeat(8190));
        for mode in [
            OutputMode::Compact,
            OutputMode::Full,
            OutputMode::FailuresOnly,
        ] {
            let captured = capture(
                input.as_bytes(),
                0,
                Some((Family::Generic, mode)),
                Stream::fixture(),
            )
            .unwrap();
            if mode == OutputMode::Full {
                assert_eq!(captured.body.count, 8192);
            } else {
                assert_eq!(captured.body.count, 0);
                assert_eq!(captured.leading.count + captured.trailing.count, 0);
            }
            let summary = finish(
                captured.reducer.unwrap(),
                Reducer::new(Family::Generic),
                Outcome::default(),
                0,
            );
            assert_eq!(summary.input_chars, input.chars().count() as u64);
            assert_eq!(summary.retained.unwrap().text(), input);
            assert_eq!(summary.output, input);
        }
    }

    fn test_repo(config: &str) -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".keel")).unwrap();
        std::fs::write(repo.path().join(".keel/config.yaml"), config).unwrap();
        repo
    }

    // Publish readiness from the actual gate process. With no peer the gate
    // holds its pipes open long past the cancellation assertion below.
    fn rendezvous_repo(config: &str) -> tempfile::TempDir {
        let repo = test_repo(config);
        std::fs::write(
            repo.path().join("gate.cjs"),
            r#"const fs = require('node:fs');
const [own, peer, code] = process.argv.slice(2);
fs.writeFileSync(own, 'ready');
if (peer) {
    const poll = setInterval(() => {
        if (fs.existsSync(peer)) {
            clearInterval(poll);
            process.exitCode = Number(code || 0);
        }
    }, 10);
} else {
    setTimeout(() => fs.writeFileSync('completed.marker', 'done'), 60_000);
}"#,
        )
        .unwrap();
        repo
    }

    fn cancel_when_started(root: &Path, cancellation: &AtomicBool) {
        let marker = root.join("started.marker");
        let deadline = Instant::now() + Duration::from_secs(30);
        while !marker.is_file() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        cancellation.store(true, Ordering::Release);
        assert!(marker.is_file(), "gate did not signal readiness");
    }

    fn assert_stopped_early(root: &Path, report: &Report, gate: &GateResult) {
        assert!(root.join("started.marker").is_file());
        assert!(!root.join("completed.marker").exists());
        assert!(!root.join("pending.marker").exists());
        assert_eq!(gate.exit_code, 130);
        assert_eq!(gate.cancelled, Some(true));
        assert_eq!(gate.timed_out, None);
        assert!(report.wall_ms < 30_000, "took {}ms", report.wall_ms);
    }

    #[test]
    fn parallel_runs_overlap_and_preserve_config_order() {
        let parallel_repo = rendezvous_repo(
            "verify:
  jobs: 2
  gates:
  - {name: first, command: node gate.cjs first.ready second.ready, timeoutMs: 45000}
  - {name: second, command: node gate.cjs second.ready first.ready, timeoutMs: 45000}
",
        );
        // Each gate needs the other to start before it can finish. A serial
        // scheduler deadlocks until the safety timeout, regardless of CPU load.
        let parallel = run(
            parallel_repo.path(),
            &Request::default(),
            &Obligations::default(),
            None,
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
        let repo = test_repo(
            "verify:
  jobs: 4
  gates:
  - {name: a, command: node step.cjs a, group: x}
  - {name: b, command: node step.cjs b a, group: x}
  - {name: sole, command: node step.cjs sole b, serial: true}
  - {name: c, command: node step.cjs c sole, group: z}
",
        );
        std::fs::write(
            repo.path().join("step.cjs"),
            r#"const fs = require('node:fs');
const [step, previous] = process.argv.slice(2);
if (previous && !fs.existsSync(previous)) process.exit(1);
fs.writeFileSync(step, 'done');"#,
        )
        .unwrap();
        let report = run(
            repo.path(),
            &Request::default(),
            &Obligations::default(),
            None,
            None,
        )
        .unwrap();
        assert!(report.passed);
        assert_eq!(report.jobs, 4);
        assert_eq!(report.gates.len(), 4);
        assert!(repo.path().join("c").is_file());
        for pair in report.gates.windows(2) {
            assert!(pair[0].started_at_ms + pair[0].duration_ms <= pair[1].started_at_ms);
        }
    }

    #[test]
    fn fail_fast_terminates_running_gate_without_starting_pending_gates() {
        let repo = rendezvous_repo(
            "verify:
  jobs: 2
  gates:
  - {name: fail, command: node gate.cjs fail.ready started.marker 7, timeoutMs: 45000}
  - {name: slow, command: node gate.cjs started.marker}
  - {name: pending, command: echo unexpected > pending.marker}
",
        );
        let report = run(
            repo.path(),
            &Request {
                fail_fast: true,
                ..Default::default()
            },
            &Obligations::default(),
            None,
            None,
        )
        .unwrap();
        assert!(!report.passed);
        assert_eq!(report.gates.len(), 2);
        assert_eq!(report.gates[0].exit_code, 7);
        assert_stopped_early(repo.path(), &report, &report.gates[1]);
    }

    fn target(name: &str, repo: &tempfile::TempDir) -> crate::repos::RepoTarget {
        crate::repos::RepoTarget {
            name: name.to_owned(),
            root: repo.path().to_owned(),
            selection: "explicit".to_owned(),
        }
    }

    #[test]
    fn completion_counts_the_chosen_display_even_when_the_retained_capture_is_complete() {
        let repo = test_repo(
            "verify:\n  gates: [{name: tiny, command: node tiny.cjs, maxOutputChars: 3}]\n",
        );
        std::fs::write(
            repo.path().join("tiny.cjs"),
            "process.stdout.write('  data🚀文!\\n');",
        )
        .unwrap();
        let raw = "  data🚀文!\n";
        for mode in [OutputMode::Full, OutputMode::Compact] {
            let lengths = std::sync::Mutex::new(Vec::new());
            let report = run(
                repo.path(),
                &Request {
                    output_mode: Some(mode),
                    ..Default::default()
                },
                &Obligations::default(),
                None,
                Some(&Recorder {
                    start: |_| Stream::fixture(),
                    save: &|root, family, input, output, retained| {
                        assert_eq!(root, repo.path());
                        assert_eq!(family, "generic");
                        assert_eq!(input, raw.chars().count() as u64);
                        assert_eq!(retained.unwrap().text(), raw);
                        lengths.lock().unwrap().push(output);
                        Ok(None)
                    },
                }),
            )
            .unwrap();
            assert!(report.passed);
            let text = &report.gates[0].output;
            assert!(text.contains("[truncated"));
            if mode == OutputMode::Full {
                assert_eq!(text, "[truncated: omitted 4 chars]\n🚀文!");
            }
            assert_eq!(*lengths.lock().unwrap(), [text.chars().count() as u64]);
        }
    }

    #[test]
    fn completion_measures_each_spawn_once_in_its_own_repository_even_on_store_failure() {
        let primary = test_repo(
            "verify:\n  gates:\n  - {name: success, cwd: sub, command: node gate.cjs}\n  - {name: absent, cwd: absent, command: echo missing}\n  - {name: skipped, os: [], command: echo skipped}\n",
        );
        let linked = test_repo("verify:\n  gates: [{name: broken, command: node gate.cjs}]\n");
        let sub = primary.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let count = "require('node:fs').appendFileSync('runs','x');";
        std::fs::write(
            sub.join("gate.cjs"),
            format!(
                "{count}process.stdout.write('private🦀');process.stderr.write('warning: 变量\\n');"
            ),
        )
        .unwrap();
        std::fs::write(
            linked.path().join("gate.cjs"),
            format!("{count}process.stdout.write('z'.repeat(300000)+'\\nerror: bad\\n');process.exitCode=7;"),
        )
        .unwrap();
        let repos = [target("primary", &primary), target("linked", &linked)];
        let calls = std::sync::Mutex::new(Vec::new());
        let observe =
            |root: &Path, family: &str, input: u64, output: u64, retained: Option<Transcript>| {
                calls.lock().unwrap().push((
                    root.to_owned(),
                    family.to_owned(),
                    input,
                    output,
                    retained.map(Transcript::text),
                ));
                anyhow::bail!("synthetic storage failure")
            };
        let run_observed = |request: &Request<'_>| {
            run_many(
                &repos,
                &[],
                request,
                &Obligations::default(),
                None,
                Some(&Recorder {
                    start: |_| Stream::fixture(),
                    save: &observe,
                }),
            )
            .unwrap()
        };
        let mut request = Request {
            output_mode: Some(OutputMode::FailuresOnly),
            preview: true,
            ..Default::default()
        };
        assert_eq!(run_observed(&request).executed, 0);
        assert!(calls.lock().unwrap().is_empty());
        assert!(!sub.join("runs").exists());
        request.preview = false;
        let report = run_observed(&request);
        assert!(!report.passed);
        let first = &report.repos[0].report.gates;
        assert!(first[0].passed);
        assert_eq!(first[0].output, "warning: 变量\n");
        assert!(first[1].output.contains("Cannot start gate"));
        let broken = &report.repos[1].report.gates[0];
        assert_eq!(broken.exit_code, 7);
        assert!(broken.output.contains("error: bad"));
        assert!(broken.output.contains("[truncated"));
        let serialized = json!(report).to_string();
        for hidden in [
            "private🦀",
            "retained",
            "outputId",
            "synthetic storage failure",
        ] {
            assert!(!serialized.contains(hidden));
        }
        for dir in [sub.as_path(), linked.path()] {
            assert_eq!(std::fs::read(dir.join("runs")).unwrap(), b"x");
        }
        let observed = calls.lock().unwrap();
        assert_eq!(observed.len(), 2);
        assert_eq!(
            observed[0],
            (
                primary.path().to_owned(),
                "generic".into(),
                "private🦀warning: 变量\n".chars().count() as u64,
                "warning: 变量\n".chars().count() as u64,
                Some("private🦀\nwarning: 变量\n".into())
            )
        );
        let (root, family, input, output, retained) = &observed[1];
        assert_eq!(root, linked.path());
        assert_eq!(family, "generic");
        assert_eq!(*input, 300_000 + "\nerror: bad\n".len() as u64);
        assert_eq!(*output, broken.output.chars().count() as u64);
        assert_eq!(
            retained.as_deref().unwrap(),
            format!("{}\nerror: bad\n", "z".repeat(300_000))
        );
        drop(observed);
        run_observed(&Request::default());
        assert_eq!(calls.lock().unwrap().len(), 2);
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
        let a = rendezvous_repo(
            "verify:\n  gates: [{name: slow, command: node gate.cjs started.marker}]\n",
        );
        let b = test_repo("verify:\n  gates: [{name: marker, command: 'echo ok>ran.marker'}]\n");
        let repos = [target("a", &a), target("b", &b)];
        let cancellation = AtomicBool::new(false);
        let result = thread::scope(|scope| {
            scope.spawn(|| cancel_when_started(a.path(), &cancellation));
            run_many(
                &repos,
                &[],
                &Request::default(),
                &Obligations::default(),
                Some(&cancellation),
                None,
            )
            .unwrap()
        });
        assert!(!result.passed);
        assert_eq!(result.repos.len(), 1);
        let report = &result.repos[0].report;
        assert_eq!(report.gates.len(), 1);
        assert_stopped_early(a.path(), report, &report.gates[0]);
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
        let repo = rendezvous_repo(
            "verify:
  jobs: 1
  gates:
  - {name: running, command: node gate.cjs started.marker}
  - {name: pending, command: echo unexpected > pending.marker}
",
        );
        let cancellation = AtomicBool::new(false);
        let report = thread::scope(|scope| {
            scope.spawn(|| cancel_when_started(repo.path(), &cancellation));
            run(
                repo.path(),
                &Request::default(),
                &Obligations::default(),
                Some(&cancellation),
                None,
            )
            .unwrap()
        });
        assert!(!report.passed);
        assert_eq!(report.gates.len(), 1);
        assert_stopped_early(repo.path(), &report, &report.gates[0]);
    }
}
