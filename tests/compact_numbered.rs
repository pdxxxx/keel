//! Only feed literal fixtures to Keel. Never invoke the commands in them.
use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
};

#[path = "support/compact_temp.rs"]
mod compact_temp;

struct Project(tempfile::TempDir);

impl Project {
    fn new() -> Self {
        let dir = compact_temp::tempdir();
        for path in ["repo/.git", "home/.keel", "tmp"] {
            fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        Self(dir)
    }

    fn invoke(&self, args: &[&str], bytes: &[u8]) -> Output {
        let base = self.0.path();
        let home = base.join("home");
        let mut child = Command::new(env!("CARGO_BIN_EXE_keel"))
            .current_dir(base.join("repo"))
            .env("KEEL_CEILING_DIRS", base)
            .env("KEEL_COMPACT_STORAGE", "full")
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
            .envs(["TEMP", "TMP", "TMPDIR"].map(|key| (key, base.join("tmp"))))
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let out = std::thread::scope(|scope| {
            scope.spawn(move || stdin.write_all(bytes).unwrap());
            child.wait_with_output().unwrap()
        });
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }
}

const FILTER: &[&str] = &["compact", "--format", "numbered-source"];

#[test]
fn numbered_source_keeps_paths_and_original_line_numbers_for_recovery() {
    let project = Project::new();
    let mut input = String::new();
    for (head, label) in [("src/main.rs", "first"), ("=== src/lib.rs ===", "second")] {
        input.push_str(&format!("{head}\r\n"));
        for i in (15..=95).chain(155..=220) {
            let body = match i {
                58 => "pub async fn handle() {",
                190 => "// warning: 测试 🐳",
                _ => "    visit(item);",
            };
            input.push_str(&format!("{i:04}: {body} // {label}\r\n"));
        }
    }
    let result = project.invoke(FILTER, input.as_bytes());
    let display = String::from_utf8(result.stdout).unwrap();
    assert!(display.len() + result.stderr.len() < input.len() / 2);
    for expected in [
        "src/main.rs\r\n",
        "=== src/lib.rs ===\r\n",
        "0015:     visit(item); // first",
        "0095:     visit(item); // first",
        "0155:     visit(item); // second",
        "0220:     visit(item); // second",
        "0058: pub async fn handle() {",
        "0190: // warning: 测试 🐳",
        "lines omitted",
    ] {
        assert!(display.contains(expected), "{expected}");
    }
    assert!(!display.contains("0040:"));
    let list = project.invoke(&["output", "list", "--json"], &[]);
    let saved: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(saved.as_array().unwrap().len(), 1);
    let id = saved[0]["outputId"].as_str().unwrap();
    let selected = project.invoke(
        &[
            "output",
            "show",
            id,
            "--file",
            "src/lib.rs",
            "--lines",
            "40:41",
        ],
        &[],
    );
    assert_eq!(
        selected.stdout,
        b"0040:     visit(item); // second\r\n0041:     visit(item); // second\r\n"
    );
    let full = project.invoke(&["output", "show", id, "--full"], &[]);
    assert_eq!(full.stdout, input.as_bytes());
}

#[test]
fn numbered_source_forwards_machine_data_and_malformed_streams() {
    let project = Project::new();
    let mut block = b"src/a.py\n".to_vec();
    for n in 1..120 {
        block.extend_from_slice(format!("{n}     print('row')\n").as_bytes());
    }
    for bad in [
        b"\x00".as_slice(),
        b"\xff",
        b"120 unclosed\rprogress\n",
        b"{\"record\":true}\n",
        b"120 mixed\r\n",
        b"118 duplicate\n",
        b"file.csv\n",
    ] {
        let input = [block.as_slice(), bad].concat();
        let out = project.invoke(FILTER, &input);
        assert_eq!(out.stdout, input);
        assert!(out.stderr.is_empty());
    }
    let json = b"{\"ok\":true,\"path\":\"src/a.py\"}\r\n".repeat(100);
    assert_eq!(project.invoke(FILTER, &json).stdout, json);
}
