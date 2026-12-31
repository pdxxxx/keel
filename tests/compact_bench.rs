use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "support/compact_temp.rs"]
mod compact_temp;

struct Project {
    root: tempfile::TempDir,
    repo: PathBuf,
    home: PathBuf,
}

impl Project {
    fn new() -> Self {
        let root = compact_temp::tempdir();
        let repo = root.path().join("repo");
        let home = root.path().join("home");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir(&home).unwrap();
        Self { root, repo, home }
    }

    fn isolated(&self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command.env_clear().current_dir(&self.repo);
        for name in ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        for name in [
            "HOME",
            "USERPROFILE",
            "TEMP",
            "TMP",
            "TMPDIR",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "GEMINI_CLI_HOME",
        ] {
            command.env(name, &self.home);
        }
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.join("global.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.home.join("system.gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0");
        command
    }

    fn keel(&self) -> Command {
        let mut command = self.isolated(Path::new(env!("CARGO_BIN_EXE_keel")));
        command.env("KEEL_CEILING_DIRS", self.root.path());
        command
    }

    fn read(&self, args: &[&str]) -> Vec<u8> {
        let result = self.keel().args(args).output().unwrap();
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "keel {}: {} {}",
            args[0],
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.read(&[args, &["--json"]].concat())).unwrap()
    }

    fn recovered(&self) -> Value {
        self.json(&["gain", "--project"])["totals"]["recoveredRuns"].take()
    }

    fn filter(&self, format: &str, input: &[u8]) -> Vec<u8> {
        let mut child = self
            .keel()
            .args(["compact", "--format", format, "--json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        let result = std::thread::scope(|scope| {
            scope.spawn(move || {
                for piece in input.chunks(8192) {
                    pipe.write_all(piece).unwrap();
                }
            });
            child.wait_with_output().unwrap()
        });
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{format}: {} {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }

    fn once(&self) {
        assert_eq!(fs::read(self.repo.join("calls")).unwrap(), b"1");
    }
}

#[test]
fn long_originals_recover_and_invalid_bytes_pass_through() {
    let long = format!(
        "{}🦀{}\r\nerror: tail 界",
        "x".repeat(8191),
        "文".repeat(90_000)
    );
    let project = Project::new();
    let display = project.filter("log", long.as_bytes());
    assert!(display.len() < 512 && display.ends_with("error: tail 界".as_bytes()));
    let items = project.json(&["output", "list"]);
    let id = items[0]["outputId"].as_str().unwrap();
    assert_eq!(
        project.read(&["output", "show", id, "--full"]),
        long.as_bytes()
    );
    for input in [b"invalid\xfftext\n".as_slice(), b"escape\x1b[2J\n"] {
        assert_eq!(project.filter("log", input), input);
    }
}

const ORIGINAL: &str =
    "start\r\nerror: [x].* first 界\r\ninfo: x second\ninfo: [x].* third 🦀\r\nerror: final";
const MATCHED: &str = "error: [x].* first 界\r\ninfo: [x].* third 🦀\r\n";
const ERRORS: &str = "error: [x].* first 界\r\nerror: final";

fn save(project: &Project, input: &str) -> String {
    project.filter("log", input.as_bytes());
    let items = project.json(&["output", "list"]);
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(project.recovered(), 0);
    items[0]["outputId"].as_str().unwrap().to_owned()
}

fn selections(selectors: &[(&[&str], &str)]) {
    let project = Project::new();
    let id = save(&project, ORIGINAL);
    let mut credited = false;
    for &(selector, expected) in selectors {
        let args = [&["output", "show", &id][..], selector].concat();
        assert_eq!(project.read(&args), expected.as_bytes());
        credited |= !expected.is_empty();
        assert_eq!(project.recovered(), usize::from(credited));
        let shown = project.json(&args);
        assert_eq!(shown["text"], expected);
        assert_eq!(shown["partial"], false);
        assert_eq!(shown["redacted"], false);
        assert_eq!(project.recovered(), usize::from(credited));
    }
}

#[test]
fn inclusive_lines_and_full_share_one_recovery() {
    selections(&[
        (
            &["--lines", "2:3"],
            "error: [x].* first 界\r\ninfo: x second\n",
        ),
        (&["--full"], ORIGINAL),
    ]);
}

#[test]
fn literal_matches_return_original_records_and_credit_first_delivery_once() {
    selections(&[
        (&["--match", "absent"], ""),
        (&["--match", "[x].*"], MATCHED),
        (&["--errors"], ERRORS),
        (&["--full"], ORIGINAL),
    ]);
}

#[test]
fn errors_select_only_diagnostics_and_never_credit_an_empty_result() {
    for (input, expected) in [(ORIGINAL, ERRORS), ("start\r\ninfo: ready\n", "")] {
        let project = Project::new();
        let id = save(&project, input);
        for _ in 0..2 {
            assert_eq!(
                project.read(&["output", "show", &id, "--errors"]),
                expected.as_bytes()
            );
            assert_eq!(project.recovered(), usize::from(!expected.is_empty()));
        }
    }
}

#[test]
fn selectors_search_originals_even_when_display_folds_records() {
    let project = Project::new();
    let repeated = "queue waiting for synthetic response\r\n".repeat(24);
    let input = format!("{repeated}error: timeout at queue.rs:51:12\r\n");
    let display = project.filter("log", input.as_bytes());
    assert!(display.len() < input.len());
    let items = project.json(&["output", "list"]);
    let id = items[0]["outputId"].as_str().unwrap();
    let result = project.read(&["output", "show", id, "--match", "queue waiting"]);
    assert_eq!(result, repeated.as_bytes());
    assert_eq!(project.recovered(), 1);
    assert_eq!(
        project.read(&["output", "show", id, "--errors"]),
        b"error: timeout at queue.rs:51:12\r\n"
    );
    assert_eq!(project.recovered(), 1);
}

mod v5_rtk_parity {
    use super::{Project, compact_temp};
    use std::collections::BTreeSet;
    use std::fmt::Write;
    use std::fs;
    use std::io::Write as _;
    use std::path::Path;
    use std::process::{Command, Output, Stdio};
    use std::sync::LazyLock;

    const JSON: &str = "keel compact --format json";

    // Expose only the fixture executables on the child PATH.
    fn emitter() -> tempfile::TempDir {
        let tools = compact_temp::tempdir();
        fs::write(
            tools.path().join("emit.rs"),
            r#"
use std::{env, fs, io::{self, Write}};
fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let expected = fs::read_to_string("args").unwrap();
    let mut output = fs::read("out").unwrap();
    // RTK 1.4 can request NUL-delimited file names from its rg child.
    // Emit the same matches with the separator it explicitly requested.
    if env::var_os("RTK_DB_PATH").is_some() && args.iter().any(|arg| arg == "--null") {
        assert_eq!(expected, "-n\n--sort\npath\nassert_eq\ntests");
        assert_eq!(args, ["-n", "--with-filename", "--null", "-n", "--sort", "path", "-e", "assert_eq", "--", "tests"]);
        for line in output.split_mut(|b| *b == b'\n').filter(|line| !line.is_empty()) {
            *line.iter_mut().find(|b| **b == b':').unwrap() = 0;
        }
    } else {
        assert_eq!(args.join("\n"), expected);
    }
    let mut calls = fs::OpenOptions::new().create(true).append(true).open("calls").unwrap();
    calls.write_all(b"1").unwrap();
    io::stdout().write_all(&output).unwrap();
    io::stdout().flush().unwrap();
    io::stderr().write_all(&fs::read("err").unwrap()).unwrap();
    io::stderr().flush().unwrap();
    std::process::exit(env::var("BENCH_EXIT").unwrap().parse().unwrap());
}
"#,
        )
        .unwrap();
        let status = Command::new("rustc")
            .current_dir(tools.path())
            .args(["--edition", "2024", "emit.rs"])
            .status()
            .unwrap();
        assert!(status.success());
        tools
    }

    fn run(project: &Project, tools: &Path, command: &str, code: i32, raw: &str) -> Output {
        let mut keel = project.keel();
        if command == JSON {
            let mut child = keel
                .args(["compact", "--format", "json"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut pipe = child.stdin.take().unwrap();
            return std::thread::scope(|scope| {
                scope.spawn(move || pipe.write_all(raw.as_bytes()).unwrap());
                child.wait_with_output().unwrap()
            });
        }

        let (stdout, stderr) = match command {
            "git push origin main" | "cargo clippy" | "docker build ." => ("", raw),
            _ => (raw, ""),
        };
        keel.args(["run", "--compact", "--"]);
        native(project, tools, keel, command, code, stdout, stderr)
    }

    fn native(
        project: &Project,
        tools: &Path,
        mut cli: Command,
        command: &str,
        code: i32,
        stdout: &str,
        stderr: &str,
    ) -> Output {
        // All fixture arguments are single words. Use bare command names so
        // spaces in the host temp directory cannot change hint dispatch.
        let mut words = command.split_ascii_whitespace();
        let tool = words.next().unwrap();
        let exe = |name: &str| {
            tools
                .join(name)
                .with_extension(std::env::consts::EXE_EXTENSION)
        };
        if !exe(tool).exists() {
            fs::copy(exe("emit"), exe(tool)).unwrap();
        }
        let args = words.collect::<Vec<_>>();
        fs::write(project.repo.join("args"), args.join("\n")).unwrap();
        fs::write(project.repo.join("out"), stdout).unwrap();
        fs::write(project.repo.join("err"), stderr).unwrap();
        let result = cli
            .env("PATH", tools)
            .env("BENCH_EXIT", code.to_string())
            .arg(tool)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(code),
            "{command}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        project.once();
        result
    }

    fn recover(project: &Project, name: &str, raw: &str, stderr: &str) -> usize {
        static FOOTER: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(concat!(
                r"(?m)^\[keel: (?:[1-9][0-9]* lines omitted|output truncated|command failed)",
                r" \| full: keel output show ([0-9a-fA-F]{8})\]\r?\n\z",
            ))
            .unwrap()
        });
        let captures = FOOTER.captures(stderr).unwrap_or_else(|| {
            panic!(
                "{name}: missing or malformed footer {:?}",
                stderr.lines().last()
            )
        });
        assert_eq!(stderr.matches("[keel:").count(), 1, "{name}");
        let original = project.read(&["output", "show", &captures[1], "--full"]);
        assert!(
            original == raw.as_bytes(),
            "{name}: short ID recovered different bytes"
        );
        captures[0].len()
    }

    struct Bench {
        tools: tempfile::TempDir,
        programs: BTreeSet<&'static str>,
        table: String,
        input: usize,
        output: usize,
    }

    impl Bench {
        fn case(
            &mut self,
            command: &'static str,
            code: i32,
            raw: &str,
            floor: usize,
            keep: &[&str],
        ) -> String {
            let project = Project::new();
            let result = run(&project, self.tools.path(), command, code, raw);
            let name = if code == 0 {
                command.to_owned()
            } else {
                format!("{command} (exit {code})")
            };
            let stderr = String::from_utf8(result.stderr).unwrap();
            assert_eq!(result.status.code(), Some(code), "{name}: {stderr}");
            let footer_len = if stderr.contains("[keel:") {
                recover(&project, &name, raw, &stderr)
            } else {
                assert!(
                    matches!(
                        command,
                        "docker ps -a"
                            | "kubectl get pods"
                            | "kubectl logs billing"
                            | "gh pr view 418 --comments"
                    ),
                    "missing recovery: {name}"
                );
                assert_eq!(project.json(&["output", "list"]), serde_json::json!([]));
                assert_eq!(project.json(&["gain", "--project"])["totals"]["runs"], 1);
                0
            };
            if command != JSON {
                self.programs
                    .insert(command.split_ascii_whitespace().next().unwrap());
            }

            // Count every visible character, including stderr and the footer.
            let mut display = String::from_utf8(result.stdout).unwrap() + &stderr;
            let before = raw.chars().count();
            let after = display.chars().count();
            assert!(
                display.len() <= raw.len() && after <= before,
                "{name}: output grew"
            );
            assert!(
                (before - after) * 100 >= floor * before,
                "{name}: {before} -> {after} chars, below {floor}% reduction"
            );
            // The recovery hint must never satisfy a content assertion.
            display.truncate(display.len() - footer_len);
            assert!(!display.contains("[keel:"), "{name}: duplicate footer");
            for marker in keep {
                assert!(
                    display.contains(marker),
                    "{name}: lost {marker:?}\n{display}"
                );
            }
            self.input += before;
            self.output += after;
            writeln!(
                self.table,
                "| {name:<31} | {before:>11} | {after:>12} | {:>6.2}% |",
                saved(before, after)
            )
            .unwrap();
            display
        }
    }

    fn saved(before: usize, after: usize) -> f64 {
        (before - after) as f64 * 100.0 / before as f64
    }

    fn rows(count: usize, row: impl Fn(usize) -> String) -> String {
        (0..count).map(row).collect()
    }

    fn git(b: &mut Bench) {
        let status = format!(
            "On branch reconcile\nYour branch is ahead of 'origin/reconcile' by 2 commits.\n\
             Changes to be committed:\n{}\nUnmerged paths:\n\tboth modified:   src/router.rs\n\
             Changes not staged for commit:\n{}\nUntracked files:\n{}",
            rows(48, |i| format!(
                "\tnew file:   crates/api/src/routes/resource_{i}.rs\n"
            )),
            rows(96, |i| format!(
                "\tmodified:   crates/store/src/queries/account_{i}.rs\n"
            )),
            rows(36, |i| format!(
                "\ttests/fixtures/responses/account_{i}.json\n"
            )),
        );
        b.case(
            "git status",
            0,
            &status,
            85,
            &[
                "branch: reconcile (+2)",
                "staged (48)",
                "modified (96)",
                "untracked (36)",
                "conflicts (1): src/router.rs",
            ],
        );

        let mut patch = String::from(
            "diff --git a/Cargo.lock b/Cargo.lock\nindex 15f418c..1aa39d2 100644\n\
             --- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,240 +1,240 @@\n",
        );
        patch += &rows(60, |i| {
            format!(
                " [[package]]\n name = \"api-component-{i}\"\n-version = \"1.4.0\"\n+version = \"1.5.0\"\n source = \"registry+https://packages.example.invalid/index\"\n"
            )
        });
        for module in ["consumer", "producer", "scheduler"] {
            let path = format!("src/{module}.rs");
            writeln!(
                patch,
                "diff --git a/{path} b/{path}
index 163ad14..8fa12bc 100644
--- a/{path}
+++ b/{path}
@@ -41,7 +41,7 @@ fn dispatch() {{
     let mut job = queue.pop()?;
     job.mark_running();
     let key = job.key();
-    {module}.submit(key);
+    {module}.submit(key, job.deadline())?;
     metrics.sent.inc();
     job.commit();
     Ok(())"
            )
            .unwrap();
        }
        b.case(
            "git diff",
            0,
            &patch,
            80,
            &[
                "Cargo.lock: lockfile (+60 -60 omitted)",
                "-    consumer.submit(key);",
                "+    producer.submit(key, job.deadline())?;",
                "+    scheduler.submit(key, job.deadline())?;",
                "let key = job.key();",
            ],
        );

        let log = rows(64, |i| {
            format!(
                "commit {:08x}{i:032x}\nAuthor: Dev Team <dev@example.invalid>\nDate:   Thu Dec 31 12:{:02}:00 2026 +0000\n\n    route: migrate shard {i} to scoped leases\n\n    Release the lease after the write batch so the next reader can refresh the index.\n\n",
                0xc01a0000u32 + i as u32 * 256,
                59 - i % 60
            )
        });
        b.case(
            "git log",
            0,
            &log,
            80,
            &["c01a000 route: migrate shard 0", "(+39 older commits)"],
        );

        let mut progress = String::from("Enumerating objects: 320, done.\n");
        for phase in ["Counting", "Compressing", "Writing"] {
            progress += &rows(40, |i| {
                format!(
                    "{phase} objects: {:3}% ({}/320)\n",
                    (i + 1) * 100 / 40,
                    (i + 1) * 8
                )
            });
        }
        progress += "Total 320 (delta 185), reused 12 (delta 4)\nremote: Resolving deltas: 100% (185/185), done.\nTo example.invalid:team/service.git\n";
        b.case(
            "git push origin main",
            0,
            &format!("{progress}   7eab041..235dc9a  main -> main\n"),
            90,
            &[
                "To example.invalid:team/service.git",
                "7eab041..235dc9a  main -> main",
            ],
        );
        let rejected = " ! [remote rejected] main -> main (protected branch hook declined)\nerror: failed to push some refs to 'example.invalid:team/service.git'";
        b.case(
            "git push origin main",
            1,
            &format!("{progress}{rejected}\n"),
            90,
            &[rejected],
        );
    }

    fn search_and_files(b: &mut Bench) {
        let hits = rows(288, |i| {
            format!(
                "src/features/accounts/views/section_{:02}.tsx:{}:    const account = await loadAccount(session.userId, {{ region: regionId, includeArchived: false, trace: context.traceId, projection: fields[{}] }});\n",
                i / 9,
                20 + i % 9,
                i % 9
            )
        });
        b.case(
            "rg -n loadAccount src",
            0,
            &hits,
            80,
            &[
                "section_00.tsx\nL20: const account = await loadAccount",
                "(+3 more in file)",
                "more files omitted]",
            ],
        );

        let mut listing = String::from("total 1680\n");
        for dir in [".", "..", ".git", "node_modules", "target", "src"] {
            writeln!(listing, "drwxr-xr-x  12 dev staff  4096 Dec 30 09:12 {dir}").unwrap();
        }
        listing += &rows(144, |i| {
            format!(
                "-rw-r--r--   1 dev staff {:5} Dec 31 11:02 report-{i:03}.ts\n",
                1030 + i
            )
        });
        b.case(
            "ls -la",
            0,
            &listing,
            80,
            &[
                "src/",
                "report-000.ts",
                "node_modules/ (1 entries)",
                "more entries)",
            ],
        );

        let paths = rows(84, |i| {
            format!(
                "./src/services/shard_{i}.rs\n./target/debug/deps/libshard_{i}-{:016x}.rlib\n./node_modules/package-{i}/dist/index.js\n",
                0xada100 + i
            )
        });
        b.case(
            "find .",
            0,
            &paths,
            85,
            &[
                "shard_0.rs",
                "target/ (84 entries)",
                "node_modules/ (84 entries)",
            ],
        );

        let proof = "// FIXME: ERROR on expired leases must abort the transaction 界";
        let mut source = rows(60, |i| {
            format!("import {{ job{i} }} from './jobs/{i}';\r\n")
        });
        for i in 0..60 {
            writeln!(source, "export const route{i} = router.register('/api/v1/jobs/{i}', job{i}, {{ retries: 3, deadline: 1000 }});\r").unwrap();
            if i == 30 {
                writeln!(source, "{proof}\r").unwrap();
            } else {
                writeln!(source, "router.onComplete(route{i}, ctx => metrics.observe(ctx.duration, ctx.region, ctx.status));\r").unwrap();
            }
            writeln!(source, "router.onRetry(route{i}, ctx => queue.reschedule(ctx.jobId, ctx.attempt, ctx.nextRun));\r").unwrap();
        }
        source += &rows(60, |i| format!("registry.add(route{i});\r\n"));
        assert_eq!(source.lines().count(), 300);
        b.case(
            "cat src/routes.ts",
            0,
            &source,
            70,
            &["import { job0 }", proof, "registry.add(route59);"],
        );
    }

    fn build_and_lint(b: &mut Bench) {
        let tests = |offset| {
            rows(120, |i| {
                format!(
                    "test store::transactions::round_trip_batch_{} ... ok\n",
                    i + offset
                )
            })
        };
        let (first, second) = (tests(0), tests(120));
        let ok = "test result: ok. 240 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.36s";
        b.case(
            "cargo test",
            0,
            &format!("running 240 tests\n{first}{second}\n{ok}\n"),
            95,
            &["240 passed (1 suite, 1.36s)"],
        );
        let panic = "thread 'store::rollback' panicked at src/store.rs:217:9:\nassertion `left == right` failed\n  left: 41\n right: 42";
        let failed =
            "test result: FAILED. 240 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out";
        let input = format!(
            "running 241 tests\n{first}EXECUTED PostgreSQL rollback\n\
             SKIP replica check (no replica)\n{second}test store::rollback ... FAILED\n\n\
             failures:\n\n---- store::rollback stdout ----\n{panic}\n\n\
             failures:\n    store::rollback\n\n{failed}\n"
        );
        b.case(
            "cargo test",
            101,
            &input,
            90,
            &[
                "EXECUTED PostgreSQL rollback",
                "SKIP replica check (no replica)",
                "test store::rollback ... FAILED",
                panic,
                "failures:\n    store::rollback",
                failed,
            ],
        );

        let mut clippy = rows(64, |i| {
            format!(
                "warning: redundant clone\n  --> src/handlers/resource_{i}.rs:28:19\n   |\n28 |     submit(payload.clone());\n   |                   ^^^^^^^^ help: remove this\n   = note: `clippy::redundant_clone` on by default\n"
            )
        });
        clippy += "warning: `gateway` (lib) generated 64 warnings\n";
        b.case(
            "cargo clippy",
            0,
            &clippy,
            90,
            &[
                "warning: redundant clone",
                "src/handlers/resource_0.rs:28:19",
                "(+62 similar)",
                "generated 64 warnings",
            ],
        );

        let vitest = rows(96, |i| {
            format!(" ✓ src/pages/account-{i}.test.ts (3 tests) {}ms\n", 12 + i)
        });
        let green = format!(
            " RUN  v3.2.1\n{vitest}\n Test Files  96 passed (96)\n      Tests  288 passed (288)\n"
        );
        b.case(
            "vitest run",
            0,
            &green,
            90,
            &["96 passed (96)", "288 passed (288)"],
        );
        let js_failure = " FAIL  src/queue.test.ts > Queue > retries a stale item\n\
                          AssertionError: expected 2 to be 3\n- Expected: 3\n+ Received: 2\n \
                          ❯ src/queue.test.ts:47:18\n    at drain (src/queue.ts:82:5)";
        let red = format!(
            "{vitest}{js_failure}\n    at runSuite (node_modules/vitest/runner.js:12:8)\n \
             Test Files  1 failed | 96 passed (97)\n      Tests  1 failed | 288 passed (289)\n"
        );
        b.case(
            "vitest run",
            1,
            &red,
            85,
            &[
                js_failure,
                "1 failed | 96 passed (97)",
                "1 failed | 288 passed (289)",
            ],
        );

        let mut types = rows(72, |i| {
            format!(
                "src/forms/field{i}.ts(18,9): error TS2322: Type 'string' is not assignable to type 'number'.\n"
            )
        });
        let distinct = "src/router.ts(31,8): error TS2304: Cannot find name 'JobQueue'.";
        writeln!(types, "{distinct}\nFound 73 errors in 73 files.").unwrap();
        b.case(
            "tsc --noEmit",
            2,
            &types,
            90,
            &[
                "field0.ts(18,9): error TS2322: Type 'string' is not assignable to type 'number'.",
                "(+70 similar)",
                distinct,
                "Found 73 errors in 73 files.",
            ],
        );

        let unused = "18:7  error  'id' is assigned a value but never used  @typescript-eslint/no-unused-vars";
        let console = "25:3  error  Unexpected console statement  no-console";
        let lint = rows(40, |i| {
            format!("\n/work/src/routes/view{i}.tsx\n  {unused}\n  {console}\n")
        }) + "\n✖ 80 problems (80 errors, 0 warnings)\n";
        let display = b.case(
            "eslint src",
            1,
            &lint,
            70,
            &[
                "/work/src/routes/view0.tsx",
                unused,
                console,
                "✖ 80 problems (80 errors, 0 warnings)",
            ],
        );
        assert_eq!(display.matches("(+38 similar)").count(), 2);

        let warning = "npm WARN deprecated transport@1.4.0: use transport@2 instead";
        let install = rows(120, |i| {
            format!(
                "npm http fetch GET 200 https://registry.example.invalid/package-{i} {}ms (cache miss)\n",
                83 + i
            )
        }) + warning
            + "\nnpm WARN peer dependency missing: react@18\nadded 120 packages, and audited 121 packages in 4s\nfound 0 vulnerabilities\n";
        b.case(
            "npm install",
            0,
            &install,
            95,
            &[
                warning,
                "npm WARN peer dependency missing: react@18",
                "installed 120 packages in 4s",
            ],
        );
    }

    fn other_toolchains(b: &mut Bench) {
        let pytest = rows(120, |i| {
            format!(
                "tests/test_accounts.py::test_round_trip[tenant-{i}] PASSED [{:3}%]\n",
                (i + 1) * 100 / 121
            )
        });
        let traceback = "Traceback (most recent call last):\n  File \"tests/test_accounts.py\", line 91, in test_balance\n    assert total == 42\nE   AssertionError: assert 41 == 42";
        let failure =
            "FAILED tests/test_accounts.py::test_balance - AssertionError: assert 41 == 42";
        let session = format!(
            "================ test session starts ================\ncollected 121 items\n\
             {pytest}tests/test_accounts.py::test_balance FAILED [100%]\n\
             ================ FAILURES ================\n{traceback}\n{failure}\n\
             ================ 1 failed, 120 passed in 0.84s ================\n"
        );
        b.case(
            "pytest -vv",
            1,
            &session,
            90,
            &[
                "test_balance FAILED [100%]",
                traceback,
                failure,
                "1 failed, 120 passed",
            ],
        );

        let mut go = String::new();
        for package in ["cache", "storage", "router", "queue", "leases"] {
            go += &rows(32, |i| {
                format!(
                    "=== RUN   TestRoundTrip/region_{i}\n--- PASS: TestRoundTrip/region_{i} (0.01s)\n"
                )
            });
            writeln!(go, "PASS\nok  \texample.invalid/core/{package}\t0.323s").unwrap();
        }
        let failed = "    commit_test.go:83: expected revision 12, got 11\n--- FAIL: TestCommit (0.02s)\nFAIL\nFAIL\texample.invalid/core/transactions\t0.021s\nFAIL";
        writeln!(go, "=== RUN   TestCommit\n{failed}").unwrap();
        b.case(
            "go test -v ./...",
            1,
            &go,
            90,
            &["ok  \texample.invalid/core/cache", failed],
        );

        let passed = rows(100, |i| {
            format!("  Passed Billing.Tests.LedgerTests.Reconcile(batch: {i}) [12 ms]\n")
        });
        let summary = "Passed!  - Failed: 0, Passed: 100, Skipped: 0, Total: 100, Duration: 1 s";
        b.case(
            "dotnet test",
            0,
            &format!("{passed}{summary}\n"),
            95,
            &[summary],
        );

        let objects = rows(80, |i| {
            format!(
                "[{:3}%] Building CXX object CMakeFiles/api.dir/src/route_{i}.cc.o\n",
                i + 1
            )
        });
        let diagnostic = "src/queue.cc:81:7: error: 'drain' was not declared in this scope";
        let make = "gmake: *** [Makefile:91: all] Error 2";
        b.case(
            "cmake --build build",
            2,
            &format!("{objects}{diagnostic}\n{make}\n"),
            90,
            &[diagnostic, make],
        );
    }

    fn operations(b: &mut Bench) {
        let mut build = String::from(
            "#1 [internal] load build definition from Dockerfile\n#1 transferring dockerfile: 2.41kB done\n#1 DONE 0.0s\n",
        );
        for (stage, name) in ["deps", "builder", "runtime"].iter().enumerate() {
            for layer in 1..=8 {
                let step = stage * 8 + layer + 1;
                writeln!(build, "#{step} [{name} {layer}/8] COPY packages/module-{step}/ ./packages/module-{step}/\n#{step} sha256:{step:064x} 1.42MB / 1.42MB done\n#{step} DONE 0.3s").unwrap();
            }
        }
        let step = "#26 [test 1/1] RUN npm run check";
        let failure = "#26 ERROR: process \"/bin/sh -c npm run check\" did not complete successfully: exit code: 2";
        writeln!(build, "{step}\n#26 0.310 src/app.ts(12,4): error TS2304: Cannot find name 'Router'.\n{failure}\nERROR: failed to solve: exit code: 2").unwrap();
        b.case(
            "docker build .",
            1,
            &build,
            85,
            &[
                step,
                "src/app.ts(12,4): error TS2304: Cannot find name 'Router'.",
                failure,
                "ERROR: failed to solve: exit code: 2",
            ],
        );

        let mut containers = String::from(
            "CONTAINER ID   IMAGE                    COMMAND          CREATED       STATUS          PORTS        NAMES\n",
        );
        containers += &rows(200, |i| {
            format!(
                "{:012x}   registry.local/api:5.0   \"./api serve\"    2 hours ago   Up 2 hours      8080/tcp     api-{i:03}\n",
                0xa3bc2007d100u64 + i as u64
            )
        });
        let exited = "11ab23cd45ef   registry.local/etl:4.1   \"./etl sync\"     2 hours ago   Exited (137) 12 minutes ago   etl-sync";
        writeln!(containers, "{exited}").unwrap();
        b.case(
            "docker ps -a",
            0,
            &containers,
            70,
            &["CONTAINER ID", "api-000", exited, "more rows)"],
        );

        let mut pods = String::from(
            "NAME                                  READY   STATUS             RESTARTS        AGE\n",
        );
        pods += &rows(200, |i| {
            format!(
                "api-worker-7647d85d56-{i:05}            1/1     Running            0               3d\n"
            )
        });
        let unhealthy =
            "billing-worker-68dfcc78c6-4sxha       0/1     CrashLoopBackOff   19 (32s ago)    34m";
        writeln!(pods, "{unhealthy}").unwrap();
        b.case(
            "kubectl get pods",
            0,
            &pods,
            75,
            &["api-worker-7647d85d56-00000", unhealthy, "more rows)"],
        );

        let requests = |minute| {
            rows(60, |i| {
                format!(
                    "2026-12-31T10:{minute}:{i:02}Z INFO request_id={minute}-{i} GET /healthz HTTP 200\n"
                )
            })
        };
        let http = "2026-12-31T10:17:59Z ERROR POST /invoice HTTP 500 Internal Server Error\n    at invoice (src/billing.ts:104:17)";
        let logs = format!("{}{http}\n{}", requests(17), requests(18));
        b.case(
            "kubectl logs billing",
            0,
            &logs,
            90,
            &["GET /healthz HTTP 200", "×60", http],
        );

        let mut pr = String::from(
            "title:\tUse scoped leases for queue consumers\nstate:\tOPEN\nauthor:\tdev\n--\n\
             ## Summary\nRelease the lease after commit so consumers can retry an interrupted batch.\n\n\
             ## Coverage bot\n| File | Coverage | Lines |\n| --- | --- | --- |\n",
        );
        pr += &rows(80, |i| {
            format!("| src/consumers/partition_{i}.ts | 98% | {} |\n", 100 + i)
        });
        pr += "<!-- coverage-bot: generated report -->\n![build](https://ci.example.invalid/badges/build.svg)\n";
        let review = "reviewer requested changes: ERROR releasing the lease before commit can duplicate a debit (src/worker.ts:94).";
        writeln!(pr, "## Review\n{review}").unwrap();
        let display = b.case(
            "gh pr view 418 --comments",
            0,
            &pr,
            80,
            &[
                "Use scoped leases for queue consumers",
                "## Summary",
                review,
            ],
        );
        assert!(!display.contains("coverage-bot") && !display.contains("badges/build"));
    }

    fn other(b: &mut Bench) {
        let items: Vec<_> = (0..200)
            .map(|i| {
                serde_json::json!({
                    "id": i, "worker": format!("quartz-{i}"), "region": "北区",
                    "result": if i == 103 { "FAILED shard import" } else { "committed" }
                })
            })
            .collect();
        let raw = serde_json::to_string_pretty(&items).unwrap();
        b.case(
            JSON,
            0,
            &raw,
            95,
            &[
                "[json: 200 items",
                "quartz-0",
                "quartz-103",
                "FAILED shard import",
                "quartz-199",
            ],
        );

        let noise = |start| {
            rows(100, |i| {
                format!(
                    "INFO syncing shard {} from the primary region into local cache\n",
                    start + i
                )
            })
        };
        let incident = "ERROR stale cursor for shard 101\n    at sync (scripts/sync.js:94:11)";
        let log = format!(
            "{}{}\n{}EXECUTED 200 checks\n",
            noise(0),
            incident,
            noise(100)
        );
        b.case(
            "node scripts/sync.js",
            1,
            &log,
            70,
            &[
                "INFO syncing shard 0 ",
                incident,
                "EXECUTED 200 checks",
                "lines omitted",
            ],
        );

        let audit = rows(90, |i| {
            format!("TRACE scanning migration {i:04} for stale schema references\n")
        });
        let proof = "TRACE ERROR migration 0042 references a missing column";
        let raw =
            format!("{audit}{proof}\nEXECUTED migration audit\nsummary: 90 migrations, 1 issue\n");
        let display = b.case(
            "mytool audit",
            1,
            &raw,
            90,
            &[
                proof,
                "EXECUTED migration audit",
                "summary: 90 migrations, 1 issue",
            ],
        );
        assert!(
            !display.contains("TRACE scanning"),
            "routine trace rows were retained"
        );
    }

    #[test]
    fn sorted_search_and_windows_cargo_replay() {
        let tools = emitter();
        let hits = rows(1440, |i| {
            format!(
                "tests/case_{:02}.rs:{}:    assert_eq!(actual, expected);\n",
                i / 60,
                i % 60 + 1
            )
        });
        let suites = "running 25 tests\ntest result: ok. 25 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s\n".repeat(23);
        let progress = rows(23, |i| {
            let reason = if i == 0 {
                "output truncated"
            } else {
                "5 lines omitted"
            };
            format!(
                "     Running tests\\suite{i}.rs (target\\debug\\deps\\suite{i}-123.exe)\r\n[keel: {reason} | full: keel output show {i:08x}]\r\n"
            )
        });
        let rtk = std::env::var_os("KEEL_BENCH_RTK");
        if rtk.is_none() {
            println!("Keel only. Set KEEL_BENCH_RTK to compare the same inputs with RTK.");
        }
        for (command, out, err, marker) in [
            (
                "rg -n --sort path assert_eq tests",
                hits.as_str(),
                "",
                "assert_eq!",
            ),
            (
                "cargo test --offline --locked",
                suites.as_str(),
                progress.as_str(),
                "575 passed",
            ),
        ] {
            let project = Project::new();
            assert_eq!(
                project.read(&["rewrite", command]),
                format!("keel run --compact -- {command}\n").as_bytes()
            );
            let mut keel = project.keel();
            keel.args(["run", "--compact", "--"]);
            let result = native(&project, tools.path(), keel, command, 0, out, err);
            let stdout = String::from_utf8(result.stdout).unwrap();
            let stderr = String::from_utf8(result.stderr).unwrap();
            let raw = format!("{out}{err}");
            let footer = recover(&project, command, &raw, &stderr);
            assert!(stdout.contains(marker), "{stdout}");
            assert!(!stderr.contains("Running tests"));
            if !err.is_empty() {
                assert!(stdout.contains("23 suites"));
                assert!(stderr.contains("23 (1 truncated)"));
                assert!(stderr.len() - footer < 60);
            }
            let visible = stdout.chars().count() + stderr.chars().count();
            assert!(visible * 10 < raw.chars().count(), "{command}: {visible}");
            println!(
                "{command} | input {} chars | Keel {visible} chars",
                raw.chars().count()
            );

            if let Some(path) = &rtk {
                let project = Project::new();
                let exe = Path::new(path);
                assert!(
                    exe.is_absolute(),
                    "KEEL_BENCH_RTK requires an absolute path"
                );
                let mut cli = project.isolated(exe);
                cli.env("RTK_DB_PATH", project.home.join("tracking.db"))
                    .env("RTK_RECALL_DB", project.home.join("recall.db"))
                    .env("RTK_SUPPRESS_HOOK_WARNING", "1")
                    .env("RTK_TELEMETRY_DISABLED", "1")
                    .env("RTK_NO_UPDATE", "1");
                let result = native(&project, tools.path(), cli, command, 0, out, err);
                let display = String::from_utf8([result.stdout, result.stderr].concat()).unwrap();
                assert!(display.contains(marker), "{display}");
                if !err.is_empty() {
                    assert!(display.contains("23 suites"), "{display}");
                }
                println!("{command} | RTK {} chars", display.chars().count());
            }
        }
    }

    #[test]
    fn extended_commands_preserve_diagnostics_and_raw_formats() {
        let tools = emitter();
        let files = rows(250, |i| {
            format!("src/packages/api/commands/route_{i:03}.rs\n")
        });
        let tests = rows(120, |i| format!("case {i} ... ok (2ms)\n"))
            + "error: mismatch\nSKIP replica\nEXECUTED ledger\n";
        let mut pods = String::from("NAME               READY            STATUS\n");
        pods += &rows(200, |i| {
            format!("api-{i:03}            1/1              Running\n")
        });
        pods += "worker             0/1              CrashLoopBackOff\n";
        for (cmd, input, expected) in [
            ("rg --files --sort path src", files.as_str(), "route_000.rs"),
            ("git ls-files src", &files, "route_000.rs"),
            ("eza src", &files, "route_000.rs"),
            ("oc get pods", &pods, "CrashLoopBackOff"),
            ("podman ps", &pods, "CrashLoopBackOff"),
            (
                "deno test",
                &tests,
                "error: mismatch\nSKIP replica\nEXECUTED ledger",
            ),
        ] {
            let project = Project::new();
            let result = run(&project, tools.path(), cmd, 0, input);
            assert!(
                String::from_utf8_lossy(&result.stdout).contains(expected),
                "{cmd}"
            );
            assert!(
                (result.stdout.len() + result.stderr.len()) * 4 < input.len(),
                "{cmd}"
            );
        }
        for cmd in [
            "rg --files --null",
            "git ls-files -z",
            "oc get pods -o json",
        ] {
            let project = Project::new();
            let result = run(&project, tools.path(), cmd, 0, &files);
            assert_eq!(result.stdout, files.as_bytes(), "{cmd}");
            assert!(result.stderr.is_empty());
            assert_eq!(project.json(&["gain", "--project"])["totals"]["runs"], 0);
        }
    }

    #[test]
    fn default_compression_and_recovery() {
        let mut b = Bench {
            tools: emitter(),
            programs: BTreeSet::new(),
            table: String::from(
                "\n| Command                         | Input chars | Output chars |   Saved |\n\
                   |:--------------------------------|------------:|-------------:|--------:|\n",
            ),
            input: 0,
            output: 0,
        };
        git(&mut b);
        search_and_files(&mut b);
        build_and_lint(&mut b);
        other_toolchains(&mut b);
        operations(&mut b);
        other(&mut b);
        println!(
            "{}| {:<31} | {:>11} | {:>12} | {:>6.2}% |",
            b.table,
            "Weighted total",
            b.input,
            b.output,
            saved(b.input, b.output)
        );
        assert!(b.programs.len() >= 18, "only ran {:?}", b.programs);
        assert!((b.input - b.output) * 100 >= 80 * b.input);

        // Controls outside the compression corpus isolate the exit-status
        // trigger. All benchmark fixtures above also omit or clip some text.
        for code in [0, 1] {
            let project = Project::new();
            let raw = "index unchanged\n";
            let result = run(&project, b.tools.path(), "node check.js", code, raw);
            assert_eq!(result.status.code(), Some(code));
            assert_eq!(result.stdout, raw.as_bytes());
            if code == 0 {
                assert!(result.stderr.is_empty());
            } else {
                let stderr = String::from_utf8(result.stderr).unwrap();
                assert!(stderr.starts_with("[keel: command failed |"));
                recover(&project, "node check.js", raw, &stderr);
            }
        }
    }
}
