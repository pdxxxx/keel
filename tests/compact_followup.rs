use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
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

    fn keel(&self, profile: Option<&str>, storage: &str) -> Command {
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
        if let Some(profile) = profile {
            command.env("KEEL_COMPACT_PROFILE", profile);
        }
        command
            .env("KEEL_CEILING_DIRS", self.root.path())
            .env("KEEL_COMPACT_STORAGE", storage)
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.join("global.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.home.join("system.gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0");
        command
    }

    fn read(&self, args: &[&str]) -> Vec<u8> {
        let result = self.keel(None, "full").args(args).output().unwrap();
        assert!(
            result.status.success()
                && (result.stderr.is_empty() || result.stderr.starts_with(b"[keel: ")),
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

    fn filter(&self, profile: Option<&str>, storage: &str, format: &str, input: &[u8]) -> Vec<u8> {
        let mut child = self
            .keel(profile, storage)
            .args(["compact", "--format", format])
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
            result.status.success()
                && (result.stderr.is_empty() || result.stderr.starts_with(b"[keel: ")),
            "{format}: {} {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }
}

const WARNING: &str = "warning: CRLF will be replaced by LF in src/entry.rs\n";
const CREATED: &str = "src/implementation/component/group-1.rs";
const MODIFIED: &str = "src/implementation/component/nested/group-2.rs";
const DELETED: &str = "src/implementation/component/group-3.rs";
const NAMES: [&str; 16] = [
    "atlas",
    "brook",
    "crane",
    "data",
    "engine",
    "fjord",
    "grid",
    "handler",
    "inbox",
    "jet",
    "kernel",
    "ledger",
    "mapper",
    "node",
    "队列",
    "Δοκιμή",
];
const CALL: &str = ".finish_request(&workspace, options);";

fn patch() -> String {
    format!(
        "{WARNING}{WARNING}\
         diff --git a/{CREATED} b/{CREATED}\n\
         new file mode 100644\n\
         index 0000000..abcdef1\n\
         --- /dev/null\n\
         +++ b/{CREATED}\n\
         @@ -0,0 +1,3 @@\n\
         +fn start() {{\n\
         +    print!(\"初期 🦀\");  \n\
         +}}\n\
         \\ No newline at end of file\n\
         {WARNING}{WARNING}\
         diff --git a/{MODIFIED} b/{MODIFIED}\n\
         index 1abc123..2def456 100644\n\
         --- a/{MODIFIED}\n\
         +++ b/{MODIFIED}\n\
         @@ -25,3 +25,3 @@ fn progress() {{\n\
         \x20    let current = read();\n\
         -    update(old);\n\
         +    update(new);\n\
         \x20}}\n\
         diff --git a/{DELETED} b/{DELETED}\n\
         deleted file mode 100755\n\
         index abcdef1..0000000\n\
         --- a/{DELETED}\n\
         +++ /dev/null\n\
         @@ -1,3 +0,0 @@\n\
         --- a/literal-path.rs\n\
         -    remove(\"旧\");  \n\
         -}}\n\
         \\ No newline at end of file\n\
         {WARNING}{WARNING}"
    )
}

fn numbered(suffix: &str) -> String {
    let mut input = String::new();
    let short = [
        "left", "right", "idle", "zoom", "join", "one", "blue", "task", "path", "oak", "gray",
        "nine", "up", "text", "slow", "元",
    ];
    for (index, name) in NAMES.iter().enumerate() {
        let line = 7 + index * 5;
        let ending = if index == NAMES.len() - 1 { "" } else { "\r\n" };
        write!(
            input,
            "{line:04}:09:{name}{suffix}\r\n{}:{}{ending}",
            line + 2,
            short[index]
        )
        .unwrap();
    }
    input
}

fn cases() -> [(&'static str, String); 2] {
    [("git-diff", patch()), ("rg", numbered(CALL))]
}

#[test]
fn profiles_and_machine_streams_keep_their_public_behavior() {
    for (format, input) in cases() {
        let safe = Project::new().filter(None, "full", format, input.as_bytes());
        for old in ["safe", "balanced", "aggressive", "full", "unknown"] {
            assert_eq!(
                Project::new().filter(Some(old), "full", format, input.as_bytes()),
                safe
            );
        }
        for machine in [json!({"data":input}).to_string(), input.replace('\n', "\0")] {
            for profile in ["balanced", "aggressive"] {
                let project = Project::new();
                let result = project.filter(Some(profile), "full", format, machine.as_bytes());
                assert!(result == machine.as_bytes());
                assert_eq!(project.json(&["output", "list"]), json!([]));
                assert_eq!(project.json(&["gain", "--project"])["totals"]["runs"], 0);
            }
        }
    }
}

#[test]
fn retention_is_independent_of_display_and_credit_is_exactly_once() {
    for (format, input) in cases() {
        for profile in ["balanced", "aggressive"] {
            let mut displays = Vec::new();
            for storage in ["off", "counts", "full"] {
                let project = Project::new();
                let bytes = project.filter(Some(profile), storage, format, input.as_bytes());
                let display = String::from_utf8(bytes).unwrap();
                let items = project.json(&["output", "list"]);
                let gain = project.json(&["gain", "--project"]);
                let counts = &gain["totals"];
                assert_eq!(counts["recoveredRuns"], 0);
                assert_eq!(counts["runs"], 1);
                assert_eq!(counts["inputChars"], input.chars().count());
                assert_eq!(counts["outputChars"], display.chars().count());
                assert_eq!(items.as_array().unwrap().len(), 1);
                assert_eq!(items[0]["partial"], false);
                assert_eq!(items[0]["redacted"], false);
                let id = items[0]["outputId"].as_str().unwrap();
                for _ in 0..2 {
                    let original = project.read(&["output", "show", id, "--full"]);
                    assert!(original == input.as_bytes());
                    assert_eq!(project.recovered(), 1);
                }
                displays.push(display);
            }
            assert!(displays.windows(2).all(|pair| pair[0] == pair[1]));
        }
    }
}
