use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_keel");

struct Repo {
    temp: TempDir,
    root: PathBuf,
    state: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo with spaces");
        let state = temp.path().join("state");
        fs::create_dir_all(root.join(".git")).unwrap();
        Self { temp, root, state }
    }

    fn put(&self, name: &str, text: &str) {
        let file = self.root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .current_dir(&self.root)
            .env("HOME", self.temp.path())
            .env("USERPROFILE", self.temp.path())
            .env("KEEL_CEILING_DIRS", self.temp.path())
            .env("KEEL_TEST_HOOK_ROOT", &self.root)
            .env("KEEL_TEST_OTHER_ROOT", self.temp.path().join("other"))
            .env("CLAUDE_PROJECT_DIR", &self.root)
            .arg("--json")
            .args(args)
            .args(["--state-dir", self.state.to_str().unwrap()])
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

#[test]
fn migration_matches_hook_identity_and_preserves_foreign_paths() {
    let repo = Repo::new();
    repo.put(".claude/hooks/check.py", "import trellis\n");
    let external = repo.temp.path().join("other/.claude/hooks/check.py");
    fs::create_dir_all(external.parent().unwrap()).unwrap();
    fs::write(&external, "print('team checks')\n").unwrap();
    let absolute = repo.root.join(".claude/hooks/check.py");
    let external = external.to_str().unwrap().replace('\\', "/");
    let absolute = absolute.to_str().unwrap().replace('\\', "/");
    let kept = json!([
        {"command": format!("python \"{external}\"")},
        {"command": "python", "args": [external]},
        {"command": "python vendor/.claude/hooks/check.py"},
        {"command": "python ../other/.claude/hooks/check.py"},
        {"command": "python vendor/hooks/check.py"},
        {"command": "python \"$KEEL_TEST_OTHER_ROOT/.claude/hooks/check.py\""},
        {"command": "python \"${KEEL_TEST_OTHER_ROOT}/.claude/hooks/check.py\""},
        {"command": "python .claude/hooks/check.py.backup"},
        {"command": "echo keep", "description": "Trellis prose is not a command"}
    ]);
    let removed = json!([
        {"command": "python .claude/hooks/check.py"},
        {"command": "python ./.claude/hooks/check.py"},
        {"command": "python .claude/hooks/../hooks/check.py"},
        {"command": "python hooks/check.py"},
        {"command": "python ./hooks/check.py"},
        {"command": format!("python \"{absolute}\"")},
        {"command": "python", "args": [absolute]},
        {"command": ["python", "./.claude/hooks/check.py"]},
        {"script": "./.claude/hooks/check.py"},
        {"path": absolute},
        {"executable": absolute},
        {"command": "python \"$CLAUDE_PROJECT_DIR\"/.claude/hooks/check.py"},
        {"command": "python \"${CLAUDE_PROJECT_DIR}/.claude/hooks/check.py\""},
        {"command": "python \"$KEEL_TEST_HOOK_ROOT/.claude/hooks/check.py\""},
        {"command": "python \"${KEEL_TEST_HOOK_ROOT}/.claude/hooks/check.py\""},
        {"command": "python \"%KEEL_TEST_HOOK_ROOT%/.claude/hooks/check.py\""},
        {"command": "python \"$env:KEEL_TEST_HOOK_ROOT/.claude/hooks/check.py\""},
        {"command": "sh -c 'python .claude/hooks/check.py'"},
        {"command": "sh", "args": ["-c", "python .claude/hooks/check.py"]},
        {"command": "cmd /C \"python .claude/hooks/check.py\""}
    ]);
    let mut hooks = kept.as_array().unwrap().clone();
    hooks.extend(removed.as_array().unwrap().iter().cloned());
    let settings = json!({"theme":"keep","hooks":{"SessionStart":[{"hooks":hooks}]}});
    let original = serde_json::to_string(&settings).unwrap();
    repo.put(".claude/settings.json", &original);

    let preview = repo.ok(&["migrate", "cleanup", "--dry-run"]);
    assert_eq!(preview["entries"].as_array().unwrap().len(), 2);
    assert_eq!(
        fs::read_to_string(repo.root.join(".claude/settings.json")).unwrap(),
        original
    );
    let applied = repo.ok(&["migrate", "cleanup"]);
    let after: Value =
        serde_json::from_slice(&fs::read(repo.root.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(after["hooks"]["SessionStart"][0]["hooks"], kept);
    assert!(!repo.root.join(".claude/hooks/check.py").exists());
    repo.ok(&["migrate", "rollback"]);
    assert_eq!(
        fs::read_to_string(repo.root.join(".claude/settings.json")).unwrap(),
        original
    );
    assert!(!Path::new(applied["snapshotDir"].as_str().unwrap()).exists());
}

#[cfg(windows)]
#[test]
fn migration_removes_windows_case_variants_of_retired_hook_paths() {
    let repo = Repo::new();
    repo.put(".claude/hooks/check.py", "import trellis\n");
    let absolute = repo
        .root
        .join(".claude/hooks/check.py")
        .to_string_lossy()
        .to_uppercase();
    let settings = json!({"theme":"keep","hooks":{"Stop":[{"hooks":[
        {"command":"python .CLAUDE/HOOKS/CHECK.PY"},
        {"command":"python .CLAUDE\\HOOKS\\CHECK.PY"},
        {"command":"python HOOKS/CHECK.PY"},
        {"command":"python", "args":[absolute]},
        {"command":"python \"${CLAUDE_PROJECT_DIR}/.CLAUDE/HOOKS/CHECK.PY\""}
    ]}]}});
    repo.put(".claude/settings.json", &settings.to_string());
    repo.ok(&["migrate", "cleanup"]);
    let after: Value =
        serde_json::from_slice(&fs::read(repo.root.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(after, json!({"theme":"keep"}));
}

#[test]
fn restore_creates_missing_parents_of_empty_directories_and_checks_conflicts_first() {
    let repo = Repo::new();
    repo.put(".keel/config.yaml", "version: 1\n");
    fs::create_dir_all(repo.root.join(".agents/skills/keel-empty/nested")).unwrap();
    let applied = repo.ok(&["ablate"]);
    fs::remove_dir(repo.root.join(".agents/skills")).unwrap();
    fs::remove_dir(repo.root.join(".agents")).unwrap();
    repo.ok(&["restore", "--dry-run"]);
    assert!(!repo.root.join(".agents").exists());

    repo.put(
        ".keel/config.yaml",
        "version: 1\n# changed after ablation\n",
    );
    let failed = repo.run(&["restore"]);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("managed paths changed"));
    assert!(!repo.root.join(".agents").exists());
    repo.ok(&["restore", "--force"]);
    assert!(repo.root.join(".agents/skills/keel-empty/nested").is_dir());
    assert_eq!(
        fs::read_to_string(repo.root.join(".keel/config.yaml")).unwrap(),
        "version: 1\n"
    );
    assert!(!Path::new(applied["snapshotDir"].as_str().unwrap()).exists());
}

#[cfg(windows)]
#[test]
fn failed_restore_removes_new_empty_directory_parents_and_retains_snapshot() {
    let repo = Repo::new();
    repo.put(".keel/config.yaml", "version: 1\n");
    fs::create_dir_all(repo.root.join(".agents/skills/keel-empty")).unwrap();
    let applied = repo.ok(&["ablate"]);
    fs::remove_dir(repo.root.join(".agents/skills")).unwrap();
    fs::remove_dir(repo.root.join(".agents")).unwrap();
    repo.put(".keel/config.yaml", "version: 1\n# user edit\n");
    let config = repo.root.join(".keel/config.yaml");
    let before = fs::metadata(&config).unwrap().permissions();
    let mut read_only = before.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&config, read_only).unwrap();
    let failed = repo.run(&["restore", "--force"]);
    fs::set_permissions(&config, before).unwrap();
    assert!(!failed.status.success());
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("Restore rolled back; snapshot retained")
    );
    assert!(!repo.root.join(".agents").exists());
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "version: 1\n# user edit\n"
    );
    assert!(Path::new(applied["snapshotDir"].as_str().unwrap()).is_dir());
}
