use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[path = "support/compact_temp.rs"]
mod compact_temp;

struct Fixture {
    temporary: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = compact_temp::tempdir();
        let home = temporary.path().join("home");
        let repo = temporary.path().join("repo");
        fs::create_dir(&home).unwrap();
        fs::create_dir_all(repo.join(".git")).unwrap();
        Self {
            temporary,
            home,
            repo,
        }
    }

    fn command(&self, storage: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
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
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
        ] {
            command.env(name, &self.home);
        }
        command
            .env("KEEL_CEILING_DIRS", self.temporary.path())
            .env("KEEL_COMPACT_STORAGE", storage)
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.home.join("gitconfig-system"))
            .env("GIT_TERMINAL_PROMPT", "0");
        command
    }

    fn filter(&self, format: &str, input: &[u8], storage: &str) -> Vec<u8> {
        let mut child = self
            .command(storage)
            .args(["compact", "--format", format])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let output = std::thread::scope(|scope| {
            scope.spawn(move || stdin.write_all(input).unwrap());
            child.wait_with_output().unwrap()
        });
        assert!(output.status.success(), "{output:?}");
        assert!(
            output.stderr.is_empty() || output.stderr.starts_with(b"[keel: "),
            "{output:?}"
        );
        output.stdout
    }

    fn metadata(&self, arguments: &[&str]) -> Value {
        let output = self
            .command("full")
            .arg("--json")
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn human(&self, format: &str, input: &str) -> String {
        let output = String::from_utf8(self.filter(format, input.as_bytes(), "off")).unwrap();
        nonexpanding(format, input, &output);
        output
    }
}

fn nonexpanding(label: &str, input: &str, output: &str) {
    println!(
        "{label}: chars {} -> {}; bytes {} -> {}",
        input.chars().count(),
        output.chars().count(),
        input.len(),
        output.len()
    );
    assert!(output.chars().count() <= input.chars().count(), "{output}");
    assert!(output.len() <= input.len(), "{output}");
}

fn shrinks(input: &str, output: &str) {
    assert!(output.chars().count() < input.chars().count(), "{output}");
    assert!(output.len() < input.len(), "{output}");
}

fn ordered(output: &str, evidence: &[&str]) {
    let mut remaining = output;
    for detail in evidence {
        let position = remaining
            .find(detail)
            .unwrap_or_else(|| panic!("missing or reordered {detail:?}:\n{output}"));
        remaining = &remaining[position + detail.len()..];
    }
}

fn rg_context(path: &str, first: usize) -> String {
    let mut input = String::new();
    for group in 0..8 {
        let line = first + group * 10;
        input.push_str(&format!(
            "{path}-{line}-before {group} 界\n{path}:{}:17:hit {group} 🦀\n{path}-{}-after {group}\n",
            line + 1,
            line + 2
        ));
        if group != 7 {
            input.push_str("--\n");
        }
    }
    input
}

#[test]
fn routine_logs_keep_repeated_diagnostics_proof_totals_and_order() {
    let fixture = Fixture::new();
    let routine = "waiting for synthetic fixture response\n";
    let evidence = "warning: retry budget nearly exhausted\nwarning: retry budget nearly exhausted\n错误：读取失败\n错误：读取失败\n  at fixture.rs:42:17\nEXECUTED 7 local cases\nSKIP 2 unavailable targets\ntest result: FAILED. 6 passed; 1 failed; 2 ignored\n[timed out after 1200ms]\n[command exited with code 43]\n";
    let input = format!("{}{evidence}tail checkpoint\n", routine.repeat(40));
    let output = fixture.human("log", &input);
    let mut details = vec![routine.trim_end()];
    details.extend(evidence.lines());
    details.push("tail checkpoint");
    ordered(&output, &details);
    assert!(
        output.contains("39") || output.contains("40"),
        "missing repeat count: {output}"
    );
    shrinks(&input, &output);
}

#[test]
fn short_machine_and_unsafe_inputs_stay_byte_exact_for_human_formats() {
    let fixture = Fixture::new();
    for format in ["rg", "git-status", "git-diff", "git-log", "log"] {
        for input in [
            "短い\n",
            "{\"rows\":[\"重复\",\"重复\"]}\r\n",
            "{\"event\":1}\n{\"event\":2}\n",
            "path\0data\0",
            "ordinary\u{1b}[2Junsafe\nordinary\u{1b}[2Junsafe\n",
        ] {
            assert_eq!(
                fixture.filter(format, input.as_bytes(), "off"),
                input.as_bytes(),
                "{format}: {input:?}"
            );
        }
        assert_eq!(
            fixture.filter(format, b"invalid\xff\n", "off"),
            b"invalid\xff\n"
        );
    }
}

#[test]
fn reduced_crlf_unicode_output_recovers_exact_bytes_and_meter_denominators() {
    let fixture = Fixture::new();
    let input = rg_context("synthetic long directory/恢复 文件.rs", 100).replace('\n', "\r\n");
    let output = String::from_utf8(fixture.filter("rg", input.as_bytes(), "full")).unwrap();
    nonexpanding("recovery", &input, &output);
    let items = fixture.metadata(&["output", "list"]);
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["partial"], false);
    let identity = items[0]["outputId"].as_str().unwrap();
    let recovered = fixture
        .command("full")
        .args(["output", "show", identity, "--full"])
        .output()
        .unwrap();
    assert!(recovered.status.success(), "{recovered:?}");
    assert_eq!(recovered.stdout, input.as_bytes());
    let gain = fixture.metadata(&["gain", "--project"]);
    assert_eq!(gain["totals"]["runs"], 1);
    assert_eq!(gain["totals"]["inputChars"], input.chars().count());
    assert_eq!(gain["totals"]["outputChars"], output.chars().count());
    shrinks(&input, &output);
}

#[test]
fn full_recovery_after_adjacent_match_reduction_is_byte_exact() {
    let fixture = Fixture::new();
    let path = "synthetic long directory/exact 恢复 文件.rs";
    let input = (100..132)
        .map(|line| format!("{path}:{line}:17:hit {line} 🦀\r\n"))
        .collect::<String>();
    let output = String::from_utf8(fixture.filter("rg", input.as_bytes(), "full")).unwrap();
    nonexpanding("adjacent-recovery", &input, &output);
    shrinks(&input, &output);
    let items = fixture.metadata(&["output", "list"]);
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["partial"], false);
    let identity = items[0]["outputId"].as_str().unwrap();
    let recovered = fixture
        .command("full")
        .args(["output", "show", identity, "--full"])
        .output()
        .unwrap();
    assert!(recovered.status.success(), "{recovered:?}");
    assert_eq!(recovered.stdout, input.as_bytes());
    let gain = fixture.metadata(&["gain", "--project"]);
    assert_eq!(gain["totals"]["runs"], 1);
    assert_eq!(gain["totals"]["recoveredRuns"], 1);
    assert_eq!(gain["totals"]["inputChars"], input.chars().count());
    assert_eq!(gain["totals"]["outputChars"], output.chars().count());
}

#[test]
fn repeated_non_english_diagnostics_are_not_routine_log_duplicates() {
    let fixture = Fixture::new();
    let diagnostic = "错误：本地样例读取失败";
    let input = format!(
        "{}{}  at fixture.rs:42:17\nSKIP 2 unavailable targets\nEXECUTED 7 local cases\n",
        "waiting for synthetic response\n".repeat(40),
        format!("{diagnostic}\n").repeat(12)
    );
    let output = fixture.human("log", &input);
    assert_eq!(output.matches(diagnostic).count(), 12, "{output}");
    ordered(
        &output,
        &[
            diagnostic,
            "  at fixture.rs:42:17",
            "SKIP 2 unavailable targets",
            "EXECUTED 7 local cases",
        ],
    );
    shrinks(&input, &output);
}

#[test]
fn unavailable_storage_does_not_change_reduced_display() {
    let mut fixture = Fixture::new();
    fixture.home = fixture.temporary.path().join("blocked-storage");
    fs::write(&fixture.home, b"synthetic regular file").unwrap();
    let input = (100..132)
        .map(|line| format!("synthetic long directory/module.rs:{line}:17:hit {line} 界\n"))
        .collect::<String>();
    let without_storage = fixture.filter("rg", input.as_bytes(), "off");
    let with_storage = fixture.filter("rg", input.as_bytes(), "full");
    assert_eq!(with_storage, without_storage);
    let output = String::from_utf8(with_storage).unwrap();
    nonexpanding("unavailable-storage", &input, &output);
    shrinks(&input, &output);
    assert!(fixture.home.is_file());
}

fn native_tool(fixture: &Fixture) -> PathBuf {
    let source = fixture.temporary.path().join("synthetic_tool.rs");
    let binary = fixture
        .temporary
        .path()
        .join(format!("rg{}", std::env::consts::EXE_SUFFIX));
    fs::write(&source, r#"
use std::{fs, io::{self, Write}};
fn main() {
    let expected = fs::read_to_string("expected").unwrap();
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), expected.lines().collect::<Vec<_>>());
    fs::OpenOptions::new().create(true).append(true).open("calls").unwrap().write_all(b"x").unwrap();
    io::stdout().write_all(&fs::read("stdout").unwrap()).unwrap();
    io::stdout().flush().unwrap();
    io::stderr().write_all(&fs::read("stderr").unwrap()).unwrap();
    io::stderr().flush().unwrap();
    std::process::exit(43);
}
"#).unwrap();
    let output = Command::new("rustc")
        .current_dir(fixture.temporary.path())
        .args(["--edition", "2024"])
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    binary
}

fn run_tool(
    fixture: &Fixture,
    binary: &Path,
    arguments: &[&str],
    stdout: &[u8],
    stderr: &[u8],
) -> Output {
    fs::write(fixture.repo.join("expected"), arguments.join("\n")).unwrap();
    fs::write(fixture.repo.join("stdout"), stdout).unwrap();
    fs::write(fixture.repo.join("stderr"), stderr).unwrap();
    let before = fs::read(fixture.repo.join("calls"))
        .unwrap_or_default()
        .len();
    let output = fixture
        .command("full")
        .args(["run", "--compact", "--"])
        .arg(binary)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(43), "{output:?}");
    assert_eq!(
        fs::read(fixture.repo.join("calls")).unwrap().len(),
        before + 1
    );
    assert!(output.stderr.starts_with(stderr));
    if output.stderr.len() != stderr.len() {
        assert!(output.stderr[stderr.len()..].starts_with(b"[keel: "));
    }
    output
}

#[test]
fn native_child_reduction_preserves_exit_stderr_and_single_execution() {
    let fixture = Fixture::new();
    let binary = native_tool(&fixture);
    let path = "synthetic long repeated directory/module.rs";
    let input = (100..132)
        .map(|line| format!("{path}:{line}:17:hit {line}\n"))
        .collect::<String>();
    let stderr = "warning: repeated\r\nwarning: repeated\r\n错误：synthetic failure\r\nSKIP unavailable target\r\n";
    let result = run_tool(
        &fixture,
        &binary,
        &["-n", "hit", "."],
        input.as_bytes(),
        stderr.as_bytes(),
    );
    let output = String::from_utf8(result.stdout).unwrap();
    nonexpanding("native-rg", &input, &output);
    ordered(&output, &[path, "L100: 17:hit 100", "(+26 more in file)"]);
    shrinks(&input, &output);

    // The native runner must still filter context when the path and glob
    // would not be valid operands in the offline shell recognizer.
    let context = rg_context(path, 100);
    let absolute = fixture.repo.to_str().unwrap();
    let result = run_tool(
        &fixture,
        &binary,
        &["-n", "-A37", "hit", absolute, "-g", "!**/*test.go"],
        context.as_bytes(),
        b"",
    );
    let display = String::from_utf8(result.stdout).unwrap();
    shrinks(&context, &display);
    ordered(
        &display,
        &[
            "before 0", "hit 0", "after 0", "before 7", "hit 7", "after 7",
        ],
    );
}

#[test]
#[cfg(windows)]
fn powershell_selects_before_compaction_and_keeps_native_failure() {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    let fixture = Fixture::new();
    let binary = native_tool(&fixture);
    let path = "src/nested/example/module.rs";
    let line = |n| format!("{path}:{n}:    needle {n} 中文\r\n");
    fs::write(fixture.repo.join("expected"), "-n\nneedle\nsrc").unwrap();
    fs::write(
        fixture.repo.join("stdout"),
        (1..=30).map(line).collect::<String>(),
    )
    .unwrap();
    fs::write(fixture.repo.join("stderr"), "").unwrap();

    let input = "rg -n needle src | Select-Object -Skip 10 -Last 12";
    let proposal = fixture.metadata(&["rewrite", input]);
    let command = proposal["command"].as_str().unwrap();
    assert!(command.starts_with(input));
    let cli = fixture.command("full");
    let path = std::env::join_paths([
        binary.parent().unwrap(),
        Path::new(env!("CARGO_BIN_EXE_keel")).parent().unwrap(),
    ])
    .unwrap();
    let result = Command::new("powershell.exe")
        // Reproduce UTF-8 Windows runners without changing the caller's console.
        .creation_flags(CREATE_NO_WINDOW)
        .current_dir(&fixture.repo)
        .env_clear()
        .envs(
            cli.get_envs()
                .filter_map(|(key, value)| Some((key, value?))),
        )
        .env("PATH", path)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "[Console]::InputEncoding = [Text.UTF8Encoding]::new($true)\n\
             [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)\n\
             {command}\n\
             $succeeded = $?\n\
             if ([Console]::InputEncoding.GetPreamble().Length -ne 3) {{ exit 44 }}\n\
             if ($succeeded) {{ exit 0 }} else {{ exit $LASTEXITCODE }}"
        ))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(43), "{result:?}");
    assert_eq!(fs::read(fixture.repo.join("calls")).unwrap(), b"x");
    let saved = fixture.metadata(&["output", "list"]);
    assert_eq!(saved.as_array().unwrap().len(), 1);
    let original = fixture
        .command("full")
        .args([
            "output",
            "show",
            saved[0]["outputId"].as_str().unwrap(),
            "--full",
        ])
        .output()
        .unwrap();
    assert!(original.status.success());
    let expected = (9..=20).map(line).collect::<String>();
    assert_eq!(original.stdout, expected.as_bytes());
    shrinks(&expected, std::str::from_utf8(&result.stdout).unwrap());
}

#[test]
fn machine_command_options_bypass_human_compaction_and_measurement() {
    let fixture = Fixture::new();
    let binary = native_tool(&fixture);
    let git = fixture
        .temporary
        .path()
        .join(format!("git{}", std::env::consts::EXE_SUFFIX));
    fs::copy(&binary, &git).unwrap();
    let input = rg_context("synthetic long directory/bypass module.rs", 100);
    for (tool, arguments) in [
        (&binary, vec!["--json", "hit", "."]),
        (&binary, vec!["-n", "-A37", "--json", "hit", "."]),
        (&binary, vec!["--context=bad", "hit", "."]),
        (&binary, vec!["--null", "hit", "."]),
        (&git, vec!["status", "--porcelain=v1"]),
        (&git, vec!["status", "--porcelain=v2", "-z"]),
        (&git, vec!["diff", "--numstat"]),
        (&git, vec!["log", "--format=%H%x00%s"]),
    ] {
        let output = run_tool(
            &fixture,
            tool,
            &arguments,
            input.as_bytes(),
            b"diagnostic\r\n",
        );
        assert_eq!(output.stdout, input.as_bytes(), "{arguments:?}");
    }
    for machine in [
        b"{\"event\":\"synthetic\"}\r\n".as_slice(),
        b"path\0record\0",
    ] {
        let output = run_tool(&fixture, &binary, &["-n", "hit", "."], machine, b"");
        assert_eq!(output.stdout, machine);
    }
    assert_eq!(fixture.metadata(&["output", "list"]), serde_json::json!([]));
    assert_eq!(
        fixture.metadata(&["gain", "--project"])["totals"]["runs"],
        0
    );
}
