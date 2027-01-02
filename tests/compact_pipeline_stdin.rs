use serde_json::Value;
use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
};

#[path = "support/compact_temp.rs"]
mod compact_temp;

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let dir = compact_temp::tempdir();
        fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
        fs::create_dir_all(dir.path().join("home/.keel")).unwrap();
        Self(dir)
    }

    fn cli(&self) -> Command {
        let base = self.0.path();
        let home = base.join("home");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_keel"));
        cmd.current_dir(base.join("repo"))
            .env("KEEL_CEILING_DIRS", base)
            .envs(
                [
                    "HOME",
                    "USERPROFILE",
                    "LOCALAPPDATA",
                    "APPDATA",
                    "XDG_CONFIG_HOME",
                    "XDG_CACHE_HOME",
                    "XDG_STATE_HOME",
                ]
                .map(|key| (key, &home)),
            )
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY");
        cmd
    }

    fn filter(&self, format: &str, input: &[u8]) -> Output {
        let mut child = self
            .cli()
            .args(["compact", "--format", format])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let result = std::thread::scope(|scope| {
            scope.spawn(move || stdin.write_all(input).unwrap());
            child.wait_with_output().unwrap()
        });
        assert!(
            result.status.success(),
            "{format}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        result
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.cli().args(args).arg("--json").output().unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{args:?} {out:?}"
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn measured_once(&self, input: &str, display: &str) {
        let gain = self.json(&["gain", "--project"]);
        assert_eq!(gain["totals"]["runs"], 1);
        assert_eq!(gain["families"]["log"]["runs"], 1);
        assert_eq!(gain["totals"]["inputChars"], input.chars().count());
        assert_eq!(gain["totals"]["outputChars"], display.chars().count());
    }
}

#[test]
fn file_formats_use_the_existing_budgets_and_recover_literal_crlf() {
    let read = (1..=100)
        .map(|i| {
            if i == 47 {
                "EXECUTED 测试 🐳\r\n".to_owned()
            } else {
                format!("literal $value {i}\r\n")
            }
        })
        .collect::<String>();
    let list = (1..=75)
        .map(|i| format!("src\\views\\中文 {i}.rs\r\n"))
        .collect::<String>();
    for (format, input, first, last) in [
        (
            "file-read",
            read,
            "literal $value 1\r\n",
            "lines 33-46 omitted ...]\r\nEXECUTED 测试 🐳\r\n",
        ),
        (
            "file-list",
            list,
            "src/views/: 中文 1.rs, 中文 2.rs",
            "(+43 more entries)\r\n",
        ),
    ] {
        let f = Fixture::new();
        let out = f.filter(format, input.as_bytes());
        let display = String::from_utf8(out.stdout).unwrap();
        assert!(
            display.len() < input.len() && display.starts_with(first) && display.contains(last),
            "{display}"
        );
        assert!(!display.replace("\r\n", "").contains(['\n', '\r']));
        f.measured_once(&input, &display);
        let saved = f.json(&["output", "list"]);
        assert_eq!(saved.as_array().unwrap().len(), 1);
        let id = saved[0]["outputId"].as_str().unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 1);
        assert!(stderr.ends_with(&format!("keel output show {}]\n", &id[..8])));
        let full = f
            .cli()
            .args(["output", "show", id, "--full"])
            .output()
            .unwrap();
        assert!(full.status.success() && full.stderr.is_empty());
        assert_eq!(full.stdout, input.as_bytes());
    }
}

#[test]
fn out_string_framing_does_not_disable_lf_source_reduction() {
    let f = Fixture::new();
    let source = "do_work();\n".repeat(150);
    let input = format!("{source}\r\n\r\n");
    let out = f.filter("file-read", input.as_bytes());
    assert!(out.stdout.ends_with(b"do_work();\n\r\n\r\n"));
    assert!(out.stdout.len() + out.stderr.len() < input.len());
    let saved = f.json(&["output", "list"]);
    let id = saved[0]["outputId"].as_str().unwrap();
    assert_eq!(f.json(&["output", "show", id, "--full"])["text"], input);
    let mixed = format!("{source}mixed\r\nend\n\r\n\r\n");
    assert_eq!(
        f.filter("file-read", mixed.as_bytes()).stdout,
        mixed.as_bytes()
    );
}

#[test]
fn avoid_losing_more_to_the_recovery_hint_than_the_display_saves() {
    let f = Fixture::new();
    let text = "first\r\n\r\n\r\nlast\r\n";
    let out = f.filter("file-read", text.as_bytes());
    assert_eq!(out.stdout, text.as_bytes());
    assert!(out.stderr.is_empty());
    f.measured_once(text, text);

    let input = format!("first\r\n{}last\r\n", "\r\n".repeat(120));
    let out = f.filter("file-read", input.as_bytes());
    assert!(out.stderr.starts_with(b"[keel: "));
    assert!(out.stdout.len() + out.stderr.len() < input.len());
    let saved = f.json(&["output", "list"]);
    let id = saved[0]["outputId"].as_str().unwrap();
    assert_eq!(f.json(&["output", "show", id, "--full"])["text"], input);
}

#[test]
fn operations_preserve_each_cell_and_row_without_retaining_a_transcript() {
    let mut input = String::from(
        "\r\n   Id Name             CPU State\r\n   -- ----             --- -----\r\n",
    );
    let mut want = String::from("Id\tName\tCPU\tState\r\n");
    let long_id = "abcdef0123456789".repeat(4);
    for i in 0..80 {
        let pid = if i == 0 { String::new() } else { i.to_string() };
        let name = if i == 1 { "worker-main" } else { "same  name" };
        let cpu = if i % 2 == 0 { "" } else { "0.25" };
        let state = match i {
            0 => "运行中",
            46 => "NotResponding",
            67 => "Error",
            77 => &long_id,
            _ => "",
        };
        input.push_str(&format!("{pid:>5} {name:<14} {cpu:>5} {state}\r\n"));
        want.push_str(&format!("{pid}\t{name}\t{cpu}\t{state}\r\n"));
    }
    for line in [
        "Get-Process: unknown process",
        "ERROR:  keep  spaces",
        "警告：无法读取",
        "错误: 不可用",
    ] {
        input.push_str(&format!("{line}\r\n"));
        want.push_str(&format!("{line}\r\n"));
    }
    let f = Fixture::new();
    let out = f.filter("ops-table", input.as_bytes());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), want);
    assert!(out.stderr.is_empty());
    f.measured_once(&input, &want);
    assert_eq!(f.json(&["output", "list"]), serde_json::json!([]));
}

#[test]
fn properties_and_ambiguous_tables_never_guess_which_value_belongs_to_a_row() {
    let f = Fixture::new();
    let raw = "Id   : 8\nName : 混  合\nCPU  : \n\nId   : 9\nName : 混  合\nCPU  : 2\n";
    let out = f.filter("ops-table", raw.as_bytes());
    assert_eq!(
        out.stdout,
        "Id\tName\tCPU\n8\t混  合\t\n9\t混  合\t2\n".as_bytes()
    );
    for raw in [
        "Id   : 1\nName : abc\n\nName : abc\nId   : 2\n",
        "Name   Status\n----   ------\nambiguous  row\n",
        "Name             CPU\n----             ---\nsame  name      0.25\nsame  name      0.50\n",
        "Name\tStatus\tId\nsvc\t\t7\n",
        "Name   Id\n----   --\nalpha   1\n\nName   Id\n----   --\nbeta    2\n",
        "Get-Process: Cannot find a process with the name 'no such process'.\r\n",
    ] {
        assert_eq!(f.filter("ops-table", raw.as_bytes()).stdout, raw.as_bytes());
    }
    assert_eq!(f.json(&["output", "list"]), serde_json::json!([]));
}

#[test]
fn file_errors_and_short_output_remain_exact_in_both_languages() {
    let f = Fixture::new();
    for (format, text) in [
        ("file-list", "file.txt\n"),
        ("file-read", "短文本 🦀\r\n"),
        (
            "file-list",
            "Get-ChildItem: Cannot find path 'missing'.\r\n    + CategoryInfo : ObjectNotFound\r\n",
        ),
        (
            "file-list",
            "错误：找不到路径 C:\\不存在\\中文.txt\r\n所在位置 行:1 字符:1\r\n",
        ),
        (
            "file-read",
            "Get-Content: Cannot find path.\n    + FullyQualifiedErrorId : PathNotFound\n",
        ),
        ("ops-table", ""),
    ] {
        let out = f.filter(format, text.as_bytes());
        assert_eq!(out.stdout, text.as_bytes());
        assert!(out.stderr.is_empty());
    }
}

#[test]
fn unknown_machine_and_binary_input_bypass_measurement_and_recovery() {
    let f = Fixture::new();
    for format in ["file-read", "file-list", "ops-table"] {
        for raw in [
            b"first\r\n\xffsecond".as_slice(),
            b"first\r\n\0second",
            b" [\r\n true, false]\r\n",
            b"{\"name\":\"one\"}\r\n{\"name\":\"two\"}\r\n",
            b"\xef\xbb\xbf{\"data\":42}\n",
            "broken \u{fffd}\n".as_bytes(),
            "first\u{009b}31msecond\n".as_bytes(),
        ] {
            let out = f.filter(format, raw);
            assert_eq!(out.stdout, raw);
            assert!(out.stderr.is_empty());
        }
    }
    let text = "src/ordinary.txt\n".repeat(200);
    for format in ["file-list --path src", "File-Read", "unknown", "generic"] {
        let out = f.filter(format, text.as_bytes());
        assert_eq!(out.stdout, text.as_bytes());
        assert!(out.stderr.is_empty());
    }
    assert_eq!(f.json(&["gain", "--project"])["totals"]["runs"], 0);
    assert_eq!(f.json(&["output", "list"]), serde_json::json!([]));
}
