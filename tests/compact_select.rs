use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

struct Project {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}

impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let base = dunce::canonicalize(temp.path()).unwrap();
        #[cfg(not(windows))]
        let base = fs::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir(&home).unwrap();
        Self {
            _temp: temp,
            root,
            home,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command
            .current_dir(&self.root)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", self.home.join("local"))
            .env("APPDATA", self.home.join("config"))
            .env("XDG_STATE_HOME", self.home.join("local"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("KEEL_CEILING_DIRS", self.root.parent().unwrap())
            .env("KEEL_COMPACT_STORAGE", "full")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env_remove("KEEL_CONTEXT_KEY")
            .env_remove("KEEL_CONTEXT_URL");
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let result = self.command().args(args).arg("--json").output().unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn save(&self, family: &str, input: &str) -> String {
        let mut child = self
            .command()
            .args(["compact", "--format", family])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        self.json(&["output", "list"])[0]["outputId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn show(&self, id: &str, selector: &[&str]) -> Output {
        self.command()
            .args(["output", "show", id])
            .args(selector)
            .output()
            .unwrap()
    }

    fn check(&self, id: &str, selector: &[&str], expected: &str) {
        let plain = self.show(id, selector);
        assert!(plain.status.success(), "{:?}", plain.stderr);
        assert_eq!(plain.stdout, expected.as_bytes());
        let json = self.json(&[&["output", "show", id][..], selector].concat());
        assert_eq!(json["text"], expected);
        for key in ["preview", "partial", "clipped", "redacted"] {
            assert_eq!(json[key], false);
        }
    }

    fn recovered(&self) -> u64 {
        self.json(&["gain", "--project"])["totals"]["recoveredRuns"]
            .as_u64()
            .unwrap()
    }
}

#[test]
fn exact_paths_never_read_the_named_file_or_other_records() {
    let project = Project::new();
    fs::create_dir(project.root.join("src")).unwrap();
    fs::write(project.root.join("src/name.rs"), "disk only").unwrap();
    let selector = ["--file", "src/name.rs"];
    let hits = "src/name.rs:1:3:needle\r\nsrc/name.rs.bak:2:other\nother:2:src/name.rs\nname.rs:1:other\nsrc/name.rs:3:last";
    let id = project.save("rg", hits);
    project.check(&id, &["--file", "src/name"], "");
    assert_eq!(project.recovered(), 0);
    project.check(
        &id,
        &selector,
        "src/name.rs:1:3:needle\r\nsrc/name.rs:3:last",
    );
    let status = " M src/name.rs\r\n?? src/name.rs.bak\nR  other -> src/name.rs\n?? src/name.rs\n M other/src/name.rs\n";
    let id = project.save("git-status", status);
    project.check(&id, &selector, " M src/name.rs\r\n?? src/name.rs\n");
    let patch = "diff --git a/src/name.rs b/src/name.rs\r\nindex 1234567..7654321 100644\r\n--- a/src/name.rs\r\n+++ b/src/name.rs\r\n@@ -1 +1 @@\r\n-before\r\n+after\r\n";
    let another = "diff --git a/other b/other\n--- a/other\n+++ b/other\n@@ -1 +1 @@\n-src/name.rs\n+neighbor\n";
    let id = project.save("git-diff", &format!("{another}{patch}unrelated\n{another}--- a/src/name.rs\n+++ b/wrong\n@@ -1 +1 @@\n-wrong\n+wrong"));
    project.check(&id, &selector, patch);
    assert_eq!(project.recovered(), 3);
    let ambiguous = "--- a/other\n+++ b/other\n@@ -1 +1 @@\n--- a/src/name.rs\n+++ b/src/name.rs\n@@ -1 +1 @@\n-hidden\n+neighbor\n";
    let id = project.save("git-diff", ambiguous);
    project.check(&id, &selector, "");
    assert_eq!(project.recovered(), 3);
}

#[test]
fn file_ranges_use_printed_source_numbers_and_only_the_captured_file() {
    let project = Project::new();
    let raw = concat!(
        "./src/a.rs\r\n7 fn start() {\r\n101     captured();\r\n300 }\r\n",
        "src/a.rs.bak\r\n101 adjacent\r\n",
        "=== src/b.rs ===\r\n101 other\r\n",
        "--- src/a.rs ---\r\n0101:second\r\n104:last",
    );
    let id = project.save("numbered-source", raw);
    project.check(&id, &["--file", "src/a.rs", "--lines", "8:100"], "");
    assert_eq!(project.recovered(), 0);
    project.check(
        &id,
        &["--file", "src/a.rs", "--lines", "100:103"],
        "101     captured();\r\n0101:second\r\n",
    );
    project.check(&id, &["--lines", "3:3"], "101     captured();\r\n");
    project.check(
        &id,
        &["--file", "./src/a.rs", "--lines", "7:7"],
        "7 fn start() {\r\n",
    );
    project.check(
        &id,
        &["--lines", "104:104", "--file", "src/a.rs"],
        "104:last",
    );
    project.check(&id, &["--full"], raw);
    assert_eq!(project.recovered(), 1);
    for range in ["0:1", "2:1", "1:2:3"] {
        assert!(
            !project
                .show(&id, &["--file", "src/a.rs", "--lines", range])
                .status
                .success()
        );
    }
    let hits = "src/a.rs:4:3:old\nsrc/b.rs:7:foreign\nsrc/a.rs:7:1:match\n";
    let id = project.save("rg", hits);
    project.check(
        &id,
        &["--file", "src/a.rs", "--lines", "7:8"],
        "src/a.rs:7:1:match\n",
    );
}

#[test]
fn counted_header_lookalikes_belong_to_the_current_file() {
    let project = Project::new();
    let patch = concat!(
        "diff --git a/src/yes.rs b/src/yes.rs\n",
        "index 1234567..7654321 100644\n",
        "--- a/src/yes.rs\n+++ b/src/yes.rs\n",
        "@@ -1 +1 @@\n--- a/src/no.rs\n+++ b/src/no.rs\n",
    );
    let id = project.save("git-diff", patch);
    project.check(&id, &["--file", "src/no.rs"], "");
    assert_eq!(project.recovered(), 0);
    project.check(&id, &["--file", "src/yes.rs"], patch);
    assert_eq!(project.recovered(), 1);
}

#[test]
fn counted_rows_preserve_markers_hunk_boundaries_and_adjacent_patches() {
    let project = Project::new();
    let first = concat!(
        "--- a/src/first.rs\r\n+++ b/src/first.rs\r\n",
        "@@ -2,3 +2,3 @@ section\r\n context\r\n",
        "--- a/src/next.rs\r\n+++ b/src/next.rs\r\n trailing\r\n",
        "@@ -10 +10,0 @@\r\n--- a/src/other.rs\r\n",
        "\\ No newline at end of file\r\n",
    );
    let next = concat!(
        "--- a/src/next.rs\r\n+++ b/src/next.rs\r\n",
        "@@ -1 +1 @@\r\n--- a/src/first.rs\r\n",
        "\\ No newline at end of file\r\n+++ b/src/first.rs",
    );
    let input = format!("{first}{next}");
    let id = project.save("git-diff", &input);
    project.check(&id, &["--file", "src/other.rs"], "");
    assert_eq!(project.recovered(), 0);
    project.check(&id, &["--file", "src/first.rs"], first);
    project.check(&id, &["--file", "src/next.rs"], next);
    project.check(&id, &["--full"], &input);
    assert_eq!(project.recovered(), 1);
}

#[test]
fn invalid_and_empty_selectors_cannot_earn_credit() {
    let project = Project::new();
    let id = project.save("log", "safe [x].*\ninfo: ok");
    for path in [
        "../file",
        "/absolute",
        "C:\\temp",
        r"\\host\file",
        "./a",
        "a//b",
        "a\nb",
        "a -> b",
        "a:2",
    ] {
        assert!(!project.show(&id, &["--file", path]).status.success());
    }
    for selectors in [
        vec!["--match", ""],
        vec!["--match", "a\nb"],
        vec!["--errors", "--full"],
        vec!["--file", "a", "--errors"],
        vec!["--lines", "1:1", "--match", "ok"],
        vec!["--match", "ok", "--file", "a"],
        vec!["--full", "--lines", "1:1"],
    ] {
        assert!(!project.show(&id, &selectors).status.success());
    }
    project.check(&id, &["--match", "[X].*"], "");
    project.check(&id, &["--errors"], "");
    assert_eq!(project.recovered(), 0);
    project.check(&id, &["--match", "[x].*"], "safe [x].*\n");
    let legacy = project
        .command()
        .args(["output", "show", &id, "--full"])
        .output()
        .unwrap();
    assert!(legacy.status.success());
    assert_eq!(legacy.stdout, b"safe [x].*\ninfo: ok");
    assert_eq!(project.recovered(), 1);
}

#[test]
fn split_utf8_and_long_records_are_complete_even_after_a_broken_pipe() {
    let project = Project::new();
    let record = format!("{}🦀[x].*{}\r\n", "z".repeat(16_383), "界".repeat(400_000));
    let input = format!("{record}not selected\n🦀[x].*tail");
    let id = project.save("log", &input);
    let mut child = project
        .command()
        .args(["output", "show", &id, "--match", "🦀[x].*"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    child.wait().unwrap();
    assert_eq!(project.recovered(), 0);
    project.check(
        &id,
        &["--match", "🦀[x].*"],
        &format!("{record}🦀[x].*tail"),
    );
    project.check(&id, &["--full"], &input);
    assert_eq!(project.recovered(), 1);
}

#[test]
fn diagnostic_duplicates_and_contiguous_stack_frames_are_bounded() {
    let project = Project::new();
    let first = "error[E0123]: bad\r\n  --> src/name.rs:1:2\r\n";
    let frame = "    at method (sample.js:1:2)\n";
    let input = format!(
        "noise\n{first}{first}{}info: ignore\n{frame}ValueError: final",
        frame.repeat(12)
    );
    let id = project.save("log", &input);
    project.check(
        &id,
        &["--errors"],
        &format!("{first}{first}{}ValueError: final", frame.repeat(8)),
    );
    assert_eq!(project.recovered(), 1);
}
