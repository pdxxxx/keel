use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[path = "support/compact_temp.rs"]
mod compact_temp;

const PROFILES: [&str; 5] = ["safe", "balanced", "aggressive", "full", "unknown"];

struct Fixture {
    temporary: tempfile::TempDir,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = compact_temp::tempdir();
        let project = temporary.path().join("project");
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::create_dir(temporary.path().join("home")).unwrap();
        Self { temporary, project }
    }

    fn command(&self, profile: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command.env_clear().current_dir(&self.project);
        for name in ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let home = self.temporary.path().join("home");
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "XDG_DATA_HOME",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
        ] {
            command.env(name, &home);
        }
        command
            .env("KEEL_CEILING_DIRS", self.temporary.path())
            .env("KEEL_COMPACT_STORAGE", "off")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("GIT_CONFIG_GLOBAL", home.join("global"))
            .env("GIT_CONFIG_SYSTEM", home.join("system"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("CARGO_NET_OFFLINE", "true");
        if profile != "unset" {
            command.env("KEEL_COMPACT_PROFILE", profile);
        }
        command
    }

    fn filter(&self, profile: &str, format: &str, storage: &str, input: &[u8]) -> Vec<u8> {
        let mut child = self
            .command(profile)
            .env("KEEL_COMPACT_STORAGE", storage)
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
        assert!(
            output.status.success()
                && (output.stderr.is_empty() || output.stderr.starts_with(b"[keel: ")),
            "{output:?}"
        );
        assert!(output.stdout.len() <= input.len());
        output.stdout
    }

    fn display(&self, profile: &str, format: &str, input: &str) -> String {
        let bytes = self.filter(profile, format, "off", input.as_bytes());
        let display = String::from_utf8(bytes).unwrap();
        assert!(display.chars().count() <= input.chars().count());
        display
    }

    fn json(&self, profile: &str, args: &[&str]) -> Value {
        let mut command = self.command(profile);
        if matches!(args[0], "gain" | "output") {
            command.env("KEEL_COMPACT_STORAGE", "full");
        }
        let output = command.arg("--json").args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn numbered() -> String {
    (101..=140)
        .map(|number| format!("{number}:08:    render_entry(模块, 🦀);  \r\n"))
        .collect()
}

#[test]
fn unchanged_human_runs_are_metered_and_bypasses_are_literal() {
    let fixture = Fixture::new();
    let input = "1:unrelated\r\n2:模块\r\n";
    for profile in ["safe", "balanced", "aggressive", "unknown", "full"] {
        let display = fixture.filter(profile, "rg", "counts", input.as_bytes());
        assert_eq!(display, input.as_bytes());
        let machine = b"{\"file\":\"synthetic\"}\r\n";
        assert_eq!(fixture.filter(profile, "rg", "counts", machine), machine);
    }
    let totals = &fixture.json("balanced", &["gain", "--project"])["totals"];
    assert_eq!(totals["runs"], 5);
    assert_eq!(totals["inputChars"], 5 * input.chars().count());
    assert_eq!(totals["outputChars"], totals["inputChars"]);
    assert_eq!(
        fixture
            .json("balanced", &["output", "list"])
            .as_array()
            .unwrap()
            .len(),
        5
    );
}

#[test]
fn streamed_spans_preserve_meters_and_never_depend_on_a_saved_original() {
    let input = (1..=12000)
        .map(|line| format!("{line}:08:    render_entry(模块, 🦀);  \r\n"))
        .collect::<String>();
    assert!(input.len() > 256 * 1024);
    let expected = Fixture::new().display("aggressive", "rg", &input);
    assert!(expected.contains("more in file") && expected.len() < input.len() / 10);
    for storage in ["off", "counts", "full", "blocked"] {
        let fixture = Fixture::new();
        let mode = if storage == "blocked" {
            let home = fixture.temporary.path().join("home");
            fs::remove_dir(&home).unwrap();
            fs::write(home, "synthetic file").unwrap();
            "full"
        } else {
            storage
        };
        let bytes = fixture.filter("aggressive", "rg", mode, input.as_bytes());
        assert_eq!(bytes, expected.as_bytes());
        if storage == "blocked" {
            continue;
        }
        let gain = fixture.json("aggressive", &["gain", "--project"]);
        assert_eq!(gain["totals"]["runs"], 1);
        assert_eq!(gain["totals"]["inputChars"], input.chars().count());
        assert_eq!(gain["totals"]["outputChars"], expected.chars().count());
        let list = fixture.json("aggressive", &["output", "list"]);
        let identity = list[0]["outputId"].as_str().unwrap();
        let restored = fixture.json("aggressive", &["output", "show", identity, "--full"]);
        assert_eq!(restored["text"], input);
    }
}

#[test]
fn obsolete_profile_names_never_affect_native_runner_or_raw_bypass() {
    let fixture = Fixture::new();
    let source = fixture.temporary.path().join("child.rs");
    let executable = fixture
        .temporary
        .path()
        .join(format!("rg{}", std::env::consts::EXE_SUFFIX));
    fs::write(&source, r#"
use std::fs;
use std::io::{self, Write};
fn main() {
    fs::OpenOptions::new().append(true).create(true).open("calls").unwrap().write_all(b"1").unwrap();
    io::stdout().write_all(&fs::read("input").unwrap()).unwrap();
    io::stderr().write_all(b"warning: repeated\r\nwarning: repeated\r\n").unwrap();
    std::process::exit(43);
}
"#).unwrap();
    let compiled = Command::new("rustc")
        .current_dir(fixture.temporary.path())
        .args(["--edition", "2024"])
        .arg(source)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(compiled.status.success(), "{compiled:?}");
    let input = numbered();
    fs::write(fixture.project.join("input"), &input).unwrap();
    let mut calls = 0;
    let mut run = |profile, flags: &[&str], option| {
        let output = fixture
            .command(profile)
            .args(flags)
            .arg("--")
            .arg(&executable)
            .args([option, "needle", "."])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        calls += 1;
        assert_eq!(
            fs::read(fixture.project.join("calls")).unwrap().len(),
            calls
        );
        assert_eq!(output.status.code(), Some(43));
        let warnings = b"warning: repeated\r\nwarning: repeated\r\n";
        if flags == ["run", "--compact"] && option == "-n" {
            assert!(output.stderr.starts_with(warnings));
            assert!(String::from_utf8_lossy(&output.stderr).contains("keel output show"));
        } else {
            assert_eq!(output.stderr, warnings);
        }
        String::from_utf8(output.stdout).unwrap()
    };
    for profile in PROFILES {
        assert_eq!(
            run(profile, &["run", "--compact"], "-n"),
            fixture.display(profile, "rg", &input)
        );
    }
    for flags in [
        &["run", "--full"][..],
        &["--json", "run", "--compact"],
        &["run"],
    ] {
        assert_eq!(run("aggressive", flags, "-n"), input);
    }
    assert_eq!(run("aggressive", &["run", "--compact"], "--json"), input);
}

#[test]
fn verify_mode_controls_success_evidence_and_the_literal_tail() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.project.join(".keel")).unwrap();
    let config = json!({"verify":{"gates":[{"name":"synthetic", "command":"node sample.cjs", "maxOutputChars":64}]}});
    fs::write(
        fixture.project.join(".keel/config.yaml"),
        config.to_string(),
    )
    .unwrap();
    fs::write(
        fixture.project.join("sample.cjs"),
        "process.stdout.write('ordinary detail\\n'.repeat(10) + 'SKIP sample\\n');",
    )
    .unwrap();
    for profile in PROFILES {
        let report = fixture.json(profile, &["verify", "--full"]);
        let gate = &report["gates"][0];
        assert_eq!(gate["passed"], true);
        assert_eq!(gate["exitCode"], 0);
        let output = gate["output"].as_str().unwrap();
        let raw = format!("{}SKIP sample", "ordinary detail\n".repeat(10));
        assert_eq!(
            output,
            format!("[truncated: omitted 107 chars]\n{}", &raw[107..])
        );
    }
    let report = fixture.json("full", &["verify", "--failures-only"]);
    let gate = &report["gates"][0];
    assert_eq!(gate["passed"], true);
    let output = gate["output"].as_str().unwrap();
    assert!(output.contains("SKIP sample"));
    assert!(!output.contains("ordinary detail"));
}
