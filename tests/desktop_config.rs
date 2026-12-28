#[cfg(windows)]
use dunce::canonicalize;
use serde_json::{Value, json};
#[cfg(not(windows))]
use std::fs::canonicalize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const BINARY: &str = env!("CARGO_BIN_EXE_keel");
const CONFIG: &str = "claude_desktop_config.json";

struct Profile {
    _temp: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    file: PathBuf,
}

fn put(path: &Path, data: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn run(command: &mut Command, success: bool) -> Value {
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains("PRIVATE") && !stderr.contains("PRIVATE"));
    assert_eq!(output.status.success(), success, "{stdout}\n{stderr}");
    if success {
        serde_json::from_slice(&output.stdout).unwrap()
    } else {
        Value::Null
    }
}

impl Profile {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = canonicalize(temp.path()).unwrap();
        let home = base.join("home");
        let project = base.join("project 文");
        fs::create_dir_all(home.join(".keel")).unwrap();
        put(&project.join(".keel/config.yaml"), "version: 1\n");
        let app = if cfg!(windows) {
            home.join("roaming/Claude")
        } else if cfg!(target_os = "macos") {
            home.join("Library/Application Support/Claude")
        } else {
            home.join("xdg/Claude")
        };
        Self {
            _temp: temp,
            home,
            project,
            file: app.join(CONFIG),
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(BINARY);
        command
            .current_dir(&self.home)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("roaming"))
            .env("LOCALAPPDATA", self.home.join("local"))
            .env("XDG_CONFIG_HOME", self.home.join("xdg"))
            .env("KEEL_CEILING_DIRS", self.home.parent().unwrap())
            .env("CLAUDE_CONFIG_DIR", &self.project)
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("KEEL_COMPACT_STORAGE", "off");
        command
    }

    fn action(&self, action: &str) -> Command {
        let mut command = self.command();
        if action == "install" {
            command.arg("-C").arg(&self.project);
        }
        command.args(["desktop", action, "--json"]);
        if action != "status" {
            command.arg("--global");
        }
        command
    }

    fn ok(&self, action: &str) -> Value {
        run(&mut self.action(action), true)
    }

    fn reject_edits(&self) {
        let before = fs::read(&self.file).unwrap();
        for action in ["install", "uninstall"] {
            run(&mut self.action(action), false);
            assert_eq!(fs::read(&self.file).unwrap(), before);
        }
    }
}

#[test]
fn only_explicit_global_edits_create_settings_and_uninstall_keeps_the_file() {
    let profile = Profile::new();
    let decoy = profile.project.join(CONFIG);
    put(&decoy, "PRIVATE");
    for action in ["install", "uninstall"] {
        run(
            profile
                .command()
                .arg("-C")
                .arg(&profile.project)
                .args(["desktop", action, "--json"]),
            false,
        );
    }
    let status = profile.ok("status");
    assert_eq!(status["configExists"], false);
    assert_eq!(
        Path::new(status["configPath"].as_str().unwrap()),
        profile.file
    );
    assert_eq!(profile.ok("uninstall")["changed"], false);
    let plan = run(profile.action("install").arg("--dry-run"), true);
    assert_eq!(plan["dryRun"], true);
    assert_eq!(plan["wouldChange"], true);
    assert_eq!(plan["changed"], false);
    assert!(!profile.file.parent().unwrap().exists());
    assert_eq!(profile.ok("install")["changed"], true);
    assert_eq!(profile.ok("uninstall")["changed"], true);
    let remaining = fs::read(&profile.file).unwrap();
    let data: Value = serde_json::from_slice(&remaining).unwrap();
    assert!(data.is_object() && data["mcpServers"].get("keel").is_none());
    assert_eq!(fs::read_to_string(decoy).unwrap(), "PRIVATE");
    assert!(!profile.home.join(".claude.json").exists());
}

#[test]
fn exact_stdio_entry_is_reversible_and_never_silently_retargets() {
    let profile = Profile::new();
    let original = json!({
        "preferences": {"other": ["PRIVATE", null]},
        "mcpServers": {"other": {"command":"keep", "env":{"TOKEN":"PRIVATE"}}}
    });
    put(&profile.file, &original.to_string());
    assert_eq!(profile.ok("install")["action"], "install");
    let mut expected = original.clone();
    expected["mcpServers"]["keel"] = json!({
        "command": canonicalize(BINARY).unwrap(),
        "args": ["desktop", "serve", "--repo", profile.project]
    });
    let installed: Value = serde_json::from_slice(&fs::read(&profile.file).unwrap()).unwrap();
    assert_eq!(installed, expected);
    let status = profile.ok("status");
    assert_eq!(status["direct"], true);
    assert_eq!(status["managed"], true);
    assert_eq!(status["disabled"], false);
    let report = run(profile.action("status").arg("--probe"), true);
    assert_eq!(report["probe"]["keelTools"], 17);
    assert_eq!(report["probe"]["projectLocked"], true);
    assert_eq!(report["probe"]["kind"], "in-process-stdio-check");
    let bytes = format!("  {installed}\r\n");
    put(&profile.file, &bytes);
    assert_eq!(profile.ok("install")["changed"], false);
    let other = profile.home.join("second project");
    put(&other.join(".keel/config.yaml"), "version: 1\n");
    run(
        profile
            .command()
            .arg("-C")
            .arg(other)
            .args(["desktop", "install", "--global", "--json"]),
        false,
    );
    run(profile.action("uninstall").arg("--dry-run"), true);
    assert_eq!(fs::read_to_string(&profile.file).unwrap(), bytes);
    assert_eq!(profile.ok("uninstall")["action"], "uninstall");
    let restored: Value = serde_json::from_slice(&fs::read(&profile.file).unwrap()).unwrap();
    assert_eq!(restored, original);
    let bytes = format!("\n{restored}\n");
    put(&profile.file, &bytes);
    assert_eq!(profile.ok("uninstall")["changed"], false);
    assert_eq!(fs::read_to_string(&profile.file).unwrap(), bytes);
}

#[test]
fn modified_or_foreign_keel_entries_never_confer_ownership() {
    let profile = Profile::new();
    let command = canonicalize(BINARY).unwrap();
    let args = json!(["desktop", "serve", "--repo", profile.project]);
    for server in [
        json!({"command": command, "args": ["mcp"]}),
        json!({"command": "keel", "args": args}),
        json!({"command": profile.home.join("keel.exe"), "args": args}),
        json!({"command": command, "args": args, "env": {"TOKEN":"PRIVATE"}}),
        json!({"command": command, "args": args, "enabled": true}),
        json!({"command": command, "args": ["desktop","serve","--repo","relative"]}),
        json!({"command": command, "args": ["desktop","serve","--repo",profile.project,"extra"]}),
        json!({"url": "https://example.invalid/PRIVATE"}),
    ] {
        let settings = json!({"mcpServers":{"keel":server}});
        put(&profile.file, &settings.to_string());
        let report = profile.ok("status");
        assert_eq!(report["managed"], false);
        assert!(report.get("plain_stdio").is_none() && report.get("plainStdio").is_none());
        profile.reject_edits();
    }
}

#[test]
fn aliases_bridges_and_disabled_registrations_block_duplicates_without_leaking_settings() {
    let profile = Profile::new();
    for (flag, servers) in [
        ("direct", json!({"alias":{"command":"keel","args":["mcp"]}})),
        (
            "direct",
            json!({"alias":{"command":r"C:\Tools\KEEL.EXE","args":["mcp"]}}),
        ),
        (
            "disabled",
            json!({"alias":{"command":"keel","disabled":true}}),
        ),
        (
            "magpie",
            json!({"alias":{"command":"/bin/magpie-bridge","args":["PRIVATE"]}}),
        ),
        (
            "magpie",
            json!({"alias":{"command":"magpie.exe","args":["mcp","bridge"]}}),
        ),
        (
            "magpie",
            json!({"magpie":{"url":"http://127.0.0.1/PRIVATE"}}),
        ),
        (
            "disabled",
            json!({"magpie":{"serverUrl":"http://127.0.0.1/PRIVATE","enabled":false}}),
        ),
    ] {
        let bytes = json!({"mcpServers":servers}).to_string();
        put(&profile.file, &bytes);
        let report = profile.ok("status");
        for key in ["direct", "magpie", "disabled"] {
            assert_eq!(report[key], key == flag);
        }
        assert_eq!(report["managed"], false);
        run(&mut profile.action("install"), false);
        assert_eq!(profile.ok("uninstall")["changed"], false);
        assert_eq!(fs::read_to_string(&profile.file).unwrap(), bytes);
    }
}

#[test]
fn only_immediate_binary_keel_manifests_block_installation() {
    for folder in ["local.keel", "user-installed"] {
        let profile = Profile::new();
        let extension = profile
            .file
            .parent()
            .unwrap()
            .join("Claude Extensions")
            .join(folder);
        let manifest = r#"{"name":"keel","server":{"type":"binary","entry_point":"PRIVATE"}}"#;
        put(&extension.join("nested/manifest.json"), manifest);
        put(
            &extension.join("manifest.json"),
            r#"{"name":"keel","server":{"type":"node"}}"#,
        );
        assert_eq!(profile.ok("status")["bundle"], false);
        put(&extension.join("manifest.json"), manifest);
        assert_eq!(profile.ok("status")["bundle"], true);
        run(profile.action("install").arg("--dry-run"), false);
        run(&mut profile.action("install"), false);
        assert!(!profile.file.exists());
    }
}

#[test]
fn invalid_json_duplicate_keys_and_invalid_servers_are_never_repaired() {
    let profile = Profile::new();
    for text in [
        "PRIVATE",
        "[]",
        r#"{"mcpServers":{},"mcpServers":{}}"#,
        r#"{"preferences":{"key":"PRIVATE","key":1}}"#,
        r#"{"mcpServers":null}"#,
        r#"{"mcpServers":{"other":42}}"#,
        r#"{"mcpServers":{"other":{"command":"tool","args":[3]}}}"#,
        r#"{"mcpServers":{"magpie":{"url":"PRIVATE","disabled":"false"}}}"#,
    ] {
        put(&profile.file, text);
        profile.reject_edits();
    }
}

#[test]
fn rejects_relative_user_paths_and_linked_app_directories() {
    let profile = Profile::new();
    let key = if cfg!(windows) {
        "APPDATA"
    } else if cfg!(target_os = "macos") {
        "HOME"
    } else {
        "XDG_CONFIG_HOME"
    };
    run(profile.action("install").env(key, "relative"), false);
    let app = profile.file.parent().unwrap();
    fs::create_dir_all(app.parent().unwrap()).unwrap();
    let victim = profile.project.join(CONFIG);
    put(&victim, "{}");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&profile.project, app).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_dir(&profile.project, app) {
        assert_eq!(error.raw_os_error(), Some(1314));
        return;
    }
    profile.reject_edits();
    assert_eq!(fs::read_to_string(victim).unwrap(), "{}");
}

#[cfg(windows)]
#[test]
fn windows_distinguishes_packaged_local_roaming_and_conflicting_files() {
    let profile = Profile::new();
    let local = profile.home.join("local");
    let package = local.join("Packages/Claude_pzs8sxrjxfjjc");
    let preferred = package.join("LocalCache/Local/Claude").join(CONFIG);
    let roaming = package.join("LocalCache/Roaming/Claude").join(CONFIG);
    let classic = local.join("Claude").join(CONFIG);
    fs::create_dir_all(&package).unwrap();
    let selected = || PathBuf::from(profile.ok("status")["configPath"].as_str().unwrap());
    assert_eq!(selected(), preferred);
    put(&classic, "{}");
    assert_eq!(selected(), classic);
    put(&roaming, "{}");
    assert_eq!(selected(), roaming);
    put(&preferred, "{}");
    assert_eq!(selected(), preferred);
    put(&profile.file, r#"{"preferences":"PRIVATE"}"#);
    assert_eq!(profile.ok("status")["ambiguous"], true);
    profile.reject_edits();
    for path in [preferred, roaming, classic] {
        assert_eq!(fs::read_to_string(path).unwrap(), "{}");
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn missing_xdg_config_home_uses_the_synthetic_home() {
    let profile = Profile::new();
    run(
        profile.action("install").env_remove("XDG_CONFIG_HOME"),
        true,
    );
    assert!(profile.home.join(".config/Claude").join(CONFIG).is_file());
    assert!(!profile.file.exists());
}
