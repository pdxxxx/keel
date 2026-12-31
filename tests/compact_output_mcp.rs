use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

struct Fixture {
    _temp: tempfile::TempDir,
    repo: PathBuf,
    home: PathBuf,
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":name,"arguments":arguments}})
}

fn catalog() -> Value {
    json!({"jsonrpc":"2.0","method":"tools/list"})
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let base = dunce::canonicalize(temp.path()).unwrap();
        #[cfg(not(windows))]
        let base = fs::canonicalize(temp.path()).unwrap();
        let repo = base.join("repo 文");
        let home = base.join("home");
        let sibling = base.join("sibling");
        fs::create_dir_all(repo.join(".keel")).unwrap();
        fs::write(repo.join(".keel/config.yaml"), "version: 1\n").unwrap();
        fs::create_dir_all(sibling.join(".git")).unwrap();
        fs::create_dir_all(home.join(".keel")).unwrap();
        Self {
            _temp: temp,
            repo,
            home,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("config"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("LOCALAPPDATA", self.home.join("state"))
            .env("XDG_STATE_HOME", self.home.join("state"))
            .env("KEEL_CEILING_DIRS", self.repo.parent().unwrap())
            .env("KEEL_COMPACT_STORAGE", "full")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env_remove("KEEL_CONTEXT_KEY")
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_COMPACT_MCP_OUTPUT");
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let result = self.command().args(args).arg("--json").output().unwrap();
        assert!(result.status.success());
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn save(&self, input: &str) -> String {
        let mut child = self
            .command()
            .args(["compact", "--format", "log"])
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

    fn server(&self) -> Command {
        let mut command = self.command();
        command
            .args(["mcp", "--lock-root", "--root"])
            .arg(&self.repo)
            .env("KEEL_COMPACT_MCP_OUTPUT", "1");
        command
    }
}

fn session(command: &mut Command, requests: Vec<Value>) -> Vec<Value> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut replies = Vec::new();
    for (index, mut request) in requests.into_iter().enumerate() {
        request["id"] = json!(index);
        writeln!(pipe, "{request}").unwrap();
        let mut line = String::new();
        if output.read_line(&mut line).unwrap() == 0 {
            drop(pipe);
            let result = child.wait_with_output().unwrap();
            panic!(
                "MCP closed during {request}: {:?} {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], index);
        replies.push(response["result"].clone());
    }
    drop(pipe);
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{:?}",
        result.stderr
    );
    replies
}

#[test]
fn recovery_is_cli_only_even_with_the_old_mcp_opt_in() {
    let fixture = Fixture::new();
    let id = fixture.save("synthetic private text");
    let mut unlocked = fixture.command();
    unlocked
        .args(["mcp", "--root"])
        .arg(&fixture.repo)
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    let mut implicit = fixture.command();
    implicit
        .args(["mcp", "--lock-root"])
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    let mut unmarked = fixture.command();
    unmarked
        .args(["mcp", "--lock-root", "--root"])
        .arg(&fixture.home)
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    let mut desktop = fixture.command();
    desktop
        .args(["desktop", "serve", "--repo"])
        .arg(&fixture.repo)
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    for server in [
        fixture.server().env_remove("KEEL_COMPACT_MCP_OUTPUT"),
        fixture.server().env("KEEL_COMPACT_MCP_OUTPUT", "true"),
        &mut fixture.server(),
        fixture.server().env("KEEL_COMPACT_STORAGE", "off"),
        &mut unlocked,
        &mut implicit,
        &mut unmarked,
        &mut desktop,
    ] {
        let replies = session(
            server,
            vec![
                catalog(),
                call("keel_output_list", json!({})),
                call("keel_output_show", json!({"id":id})),
                call("keel_output_expand", json!({"id":id,"lines":"1:1"})),
            ],
        );
        assert_eq!(replies[0]["tools"].as_array().unwrap().len(), 17);
        for reply in &replies[1..] {
            assert_eq!(reply["isError"], true);
            assert!(!reply.to_string().contains("synthetic"));
        }
    }
    assert_eq!(
        fixture.json(&["gain", "--project"])["totals"]["recoveredRuns"],
        0
    );
    assert!(
        fixture.json(&["output", "show", &id, "--full"])["text"]
            .as_str()
            .unwrap()
            .contains("private text")
    );
}
