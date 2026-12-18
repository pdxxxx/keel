use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_keel");

fn fixture() -> TempDir {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("home")).unwrap();
    temp
}

fn real(path: &Path) -> PathBuf {
    #[cfg(windows)]
    return dunce::canonicalize(path).unwrap();
    #[cfg(not(windows))]
    return fs::canonicalize(path).unwrap();
}

fn root_text(path: &Path) -> String {
    real(path).to_string_lossy().replace('\\', "/")
}

fn marker(root: &Path) {
    fs::create_dir_all(root.join(".keel")).unwrap();
    fs::write(root.join(".keel/config.yaml"), "version: 1\n").unwrap();
}

fn link_dir(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "New-Item -ItemType Junction -Path $env:KEEL_LINK -Target $env:KEEL_TARGET -ErrorAction Stop | Out-Null",
            ])
            .env("KEEL_LINK", link)
            .env("KEEL_TARGET", target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn command(temp: &TempDir, cwd: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .current_dir(cwd)
        .env("HOME", temp.path().join("home"))
        .env("USERPROFILE", temp.path().join("home"))
        .env("KEEL_CEILING_DIRS", temp.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", temp.path().join("missing-git-config"));
    command
}

fn cli_value(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn explicit_dotfiles_repository_never_ablates_global_reminders() {
    let temp = fixture();
    let home = temp.path().join("home");
    fs::create_dir(home.join(".git")).unwrap();
    let run = |args: &[&str]| {
        command(&temp, &home)
            .arg("-C")
            .arg(&home)
            .arg("--json")
            .args(args)
            .output()
            .unwrap()
    };
    cli_value(run(&["init", "--no-detect"]));
    assert!(
        !run(&["hook", "install", "--target", "codex"])
            .status
            .success()
    );
    cli_value(run(&["hook", "install", "--target", "codex", "--global"]));
    let settings = home.join(".codex/hooks.json");
    let before = fs::read(&settings).unwrap();
    let state = temp.path().join("state");
    cli_value(run(&["ablate", "--state-dir", state.to_str().unwrap()]));
    assert_eq!(fs::read(settings).unwrap(), before);
}

#[test]
fn hook_edits_refuse_linked_settings_before_writing_any_host() {
    let temp = fixture();
    let root = temp.path().join("repo");
    fs::create_dir_all(root.join(".git")).unwrap();
    cli_value(
        command(&temp, &root)
            .args(["init", "--no-detect", "--json"])
            .output()
            .unwrap(),
    );
    let home = temp.path().join("home");
    link_dir(&root.join(".cursor"), &home);
    let original =
        r#"{"version":1,"hooks":{"sessionStart":[{"command":"keel hook emit --host cursor"}]}}"#;
    fs::write(home.join("hooks.json"), original).unwrap();
    let doctor = cli_value(
        command(&temp, &root)
            .args(["doctor", "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(doctor["errors"], json!([]));
    assert!(doctor.get("hooks").is_none());
    let warnings = doctor["warnings"].to_string();
    assert!(
        warnings.contains(".cursor/hooks.json") && warnings.contains("symbolic link"),
        "{warnings}"
    );
    for action in ["install", "uninstall"] {
        let output = command(&temp, &root)
            .args(["hook", action, "--target", "all"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("symbolic link"));
        assert!(!root.join(".claude").exists());
        assert_eq!(
            fs::read_to_string(home.join("hooks.json")).unwrap(),
            original
        );
    }
    let out = command(&temp, &root)
        .args(["ablate", "--state-dir"])
        .arg(temp.path().join("state"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("symbolic link"));
    assert!(root.join(".keel/config.yaml").is_file());
    assert_eq!(
        fs::read_to_string(home.join("hooks.json")).unwrap(),
        original
    );
}

struct Server {
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    child: Child,
    next_id: u32,
}

impl Server {
    fn start(temp: &TempDir, cwd: &Path, args: &[&str]) -> Self {
        let mut child = command(temp, cwd)
            .arg("mcp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            next_id: 0,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let request = json!({
            "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params,
        });
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert!(self.output.read_line(&mut line).unwrap() > 0);
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], self.next_id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    fn initialize(&mut self, workspace: &Path) {
        self.request(
            "initialize",
            json!({"rootUri": url::Url::from_directory_path(workspace).unwrap().to_string()}),
        );
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": arguments}))
    }

    fn finish(mut self) {
        drop(self.input.take());
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn tool_value(result: Value) -> Value {
    assert_ne!(result["isError"], true, "{result}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn tool_error(result: Value, message: &str) {
    assert_eq!(result["isError"], true, "{result}");
    assert!(
        result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(message),
        "{result}"
    );
    assert_eq!(result["_meta"]["root"], Value::Null);
}

#[test]
fn cli_selects_the_repository_of_a_linked_subdirectory() {
    let temp = fixture();
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    marker(&a);
    marker(&b);
    let child = b.join("subdir");
    fs::create_dir(&child).unwrap();
    let link = a.join("linked-subdir");
    link_dir(&link, &child);

    let explicit = cli_value(
        command(&temp, temp.path())
            .args(["--json", "-C"])
            .arg(&link)
            .args(["task", "create", "explicit linked directory"])
            .output()
            .unwrap(),
    );
    let implicit = cli_value(
        command(&temp, &link)
            .args(["--json", "task", "create", "implicit linked directory"])
            .output()
            .unwrap(),
    );
    for task in [explicit, implicit] {
        assert_eq!(task["root"], root_text(&b));
        assert!(b.join(task["specFile"].as_str().unwrap()).is_file());
    }
    assert!(!a.join(".keel/tasks").exists());
}

#[cfg(windows)]
#[test]
fn cli_home_and_ceiling_boundaries_ignore_path_case() {
    for home_boundary in [true, false] {
        let temp = fixture();
        let boundary = if home_boundary {
            temp.path().join("home")
        } else {
            temp.path().join("ceiling")
        };
        marker(&boundary);
        let child = boundary.join("nested");
        fs::create_dir(&child).unwrap();
        let differently_cased = PathBuf::from(child.to_string_lossy().to_uppercase());
        let invoke = |args: &[&str]| {
            let mut command = command(&temp, &differently_cased);
            if !home_boundary {
                command.env("KEEL_CEILING_DIRS", &boundary);
            }
            command.arg("--json").args(args).output().unwrap()
        };
        let output = invoke(&["task", "create", "must not write"]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("repository"));
        let fallback = cli_value(invoke(&["rules", "list"]));
        assert_eq!(fallback["root"], root_text(&child));
        assert_eq!(fallback["rootFallback"], true);
        assert!(!boundary.join(".keel/tasks").exists());
    }
}

#[cfg(unix)]
#[test]
fn parent_components_follow_links_for_roots_and_boundaries() {
    let temp = fixture();
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    marker(&a);
    marker(&b);
    let child = b.join("subdir");
    fs::create_dir(&child).unwrap();
    let link = a.join("linked-subdir");
    link_dir(&link, &child);
    let parent = link.join("..");
    let selected = cli_value(
        command(&temp, temp.path())
            .args(["--json", "-C"])
            .arg(&parent)
            .args(["rules", "list"])
            .output()
            .unwrap(),
    );
    assert_eq!(selected["root"], root_text(&b));

    let mut server = Server::start(&temp, &a, &["--root", a.to_str().unwrap()]);
    let selected = tool_value(server.call("keel_rules_list", json!({"root": "linked-subdir/.."})));
    assert_eq!(selected["root"], root_text(&b));
    server.finish();

    for boundary in ["HOME", "KEEL_CEILING_DIRS"] {
        let output = command(&temp, &child)
            .env(boundary, &parent)
            .args(["task", "create", "must not cross linked boundary"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("repository"));
    }
    assert!(!b.join(".keel/tasks").exists());
}

#[test]
fn cached_workspace_keeps_its_marker_and_rejects_marker_removal() {
    for git_only in [false, true] {
        let temp = fixture();
        let parent = temp.path().join("parent");
        let workspace = parent.join("workspace");
        marker(&parent);
        fs::create_dir(&workspace).unwrap();
        let marker_path = if git_only {
            assert!(
                Command::new("git")
                    .current_dir(&workspace)
                    .args(["init", "-q"])
                    .status()
                    .unwrap()
                    .success()
            );
            workspace.join(".git")
        } else {
            marker(&workspace);
            workspace.join(".keel/config.yaml")
        };
        let mut server = Server::start(&temp, temp.path(), &[]);
        server.initialize(&workspace);
        let task = tool_value(server.call("keel_task_create", json!({"title": "before removal"})));
        assert_eq!(task["root"], root_text(&workspace));
        fs::rename(&marker_path, workspace.join("saved-marker")).unwrap();

        for (name, args) in [
            ("keel_task_create", json!({"title": "after removal"})),
            (
                "keel_rules_add",
                json!({"id": "after-removal", "summary": "Must refuse"}),
            ),
            (
                "keel_task_update",
                json!({"id": task["id"], "action": "done"}),
            ),
            ("keel_verify", json!({})),
            ("keel_rules_list", json!({})),
        ] {
            tool_error(server.call(name, args), "repository marker");
        }
        let meta: Value = serde_json::from_slice(
            &fs::read(
                workspace
                    .join(task["dir"].as_str().unwrap())
                    .join("meta.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(meta["status"], "open");
        assert_eq!(
            fs::read_dir(workspace.join(".keel/tasks")).unwrap().count(),
            1
        );
        assert!(!workspace.join(".keel/rules").exists());
        assert!(!parent.join(".keel/tasks").exists());
        server.finish();
    }
}

#[test]
fn cached_workspace_cannot_redirect_outside_the_locked_root() {
    let temp = fixture();
    let anchor = temp.path().join("anchor");
    let workspace = anchor.join("workspace");
    let outside = temp.path().join("outside");
    marker(&anchor);
    marker(&workspace);
    marker(&outside);
    let mut server = Server::start(&temp, &anchor, &["--lock-root"]);
    server.initialize(&workspace);
    let before = tool_value(server.call("keel_rules_list", json!({})));
    assert_eq!(before["root"], root_text(&workspace));
    fs::rename(&workspace, anchor.join("saved-workspace")).unwrap();
    link_dir(&workspace, &outside);

    for (name, args) in [
        (
            "keel_task_create",
            json!({"title": "must remain inside lock"}),
        ),
        (
            "keel_rules_add",
            json!({"id": "outside", "summary": "Must refuse"}),
        ),
        ("keel_verify", json!({})),
        ("keel_verify", json!({"linked": true})),
        ("keel_rules_list", json!({})),
        (
            "keel_task_create",
            json!({"root": workspace, "title": "explicit redirect"}),
        ),
    ] {
        tool_error(server.call(name, args), "locked root");
    }
    assert!(!outside.join(".keel/tasks").exists());
    assert!(!outside.join(".keel/rules").exists());
    server.finish();
}
