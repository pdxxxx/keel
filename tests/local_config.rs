use serde_json::{Value, json};
use std::{fs, path::Path, process::{Command, Output}};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_keel");

fn fixture() -> TempDir {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("home")).unwrap();
    temp
}

fn run(temp: &TempDir, root: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .current_dir(root)
        .env("HOME", temp.path().join("home"))
        .env("USERPROFILE", temp.path().join("home"))
        .env("KEEL_CEILING_DIRS", temp.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", temp.path().join("missing-git-config"))
        .arg("--json")
        .args(args)
        .output()
        .unwrap()
}

fn json_success(output: Output) -> Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn config(root: &Path, yaml: Value) {
    let keel = root.join(".keel");
    fs::create_dir_all(&keel).unwrap();
    fs::write(keel.join("config.yaml"), yaml_serde::to_string(&yaml).unwrap()).unwrap();
}

#[test]
fn gate_environment_and_platform_filters_apply_to_single_and_linked_verification() {
    let temp = fixture();
    let base = temp.path().join("base");
    let extra = temp.path().join("extra");
    let (shell, platform) = if cfg!(windows) {
        ("echo %KEEL_TEST_LOCAL_VALUE%", "windows")
    } else {
        ("printf '%s\\n' \"$KEEL_TEST_LOCAL_VALUE\"", "unix")
    };
    let gates = |value: &str| json!([
        {"name":"include", "command": shell, "env":{"KEEL_TEST_LOCAL_VALUE":value}, "os":[platform]},
        {"name":"skip", "command":"command-that-cannot-be-executed", "os":[]}
    ]);
    config(&base, json!({"version":1, "repos":[{"name":"extra", "path":"../extra"}],
        "verify":{"jobs":8,"gates":gates("base-value")}}));
    config(&extra, json!({"version":1, "verify":{"gates":gates("extra-value")}}));
    fs::write(base.join(".keel/config.local.yaml"), "verify: {jobs: 1}").unwrap();

    let single = json_success(run(&temp, &base, &["verify"]));
    assert_eq!(single["gates"][0]["output"], "base-value");
    assert_eq!(single["jobs"], 1);
    assert_eq!(single["skipped"], json!(["skip"]));
    assert_eq!(single["passed"], true);
    let linked = json_success(run(&temp, &base, &["verify", "--linked"]));
    assert_eq!(linked["passed"], true);
    for (repo, expected) in linked["repos"].as_array().unwrap().iter().zip(["base-value", "extra-value"]) {
        assert_eq!(repo["gates"][0]["output"], expected);
        assert_eq!(repo["skipped"], json!(["skip"]));
    }
    assert_eq!(linked["repos"].as_array().unwrap().len(), 2);
}

#[test]
fn private_local_configuration_stays_byte_identical_through_ablation_and_restore() {
    let temp = fixture();
    let root = temp.path().join("repo");
    let state = temp.path().join("snapshots");
    config(&root, json!({"version":1}));
    assert!(Command::new("git")
        .current_dir(&root)
        .env("HOME", temp.path().join("home"))
        .env("USERPROFILE", temp.path().join("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", temp.path().join("missing-git-config"))
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    let local = root.join(".keel/config.local.yaml");
    let bytes = b"# synthetic local override\r\nverify: {jobs: 1}\r\n";
    fs::write(&local, bytes).unwrap();
    let state = state.to_str().unwrap();
    let report = json_success(run(&temp, &root, &["ablate", "--state-dir", state]));
    assert!(!report.to_string().contains("config.local.yaml"));
    assert_eq!(fs::read(&local).unwrap(), bytes);
    assert!(!root.join(".keel/config.yaml").exists());
    let _ = json_success(run(&temp, &root, &["restore", "--state-dir", state]));
    assert_eq!(fs::read(&local).unwrap(), bytes);
    assert!(root.join(".keel/config.yaml").is_file());
}

#[test]
fn local_configuration_alone_does_not_select_a_repository_or_enable_a_write() {
    let temp = fixture();
    let root = temp.path().join("unmarked");
    fs::create_dir_all(root.join(".keel")).unwrap();
    fs::write(root.join(".keel/config.local.yaml"), "verify: {jobs: 1}").unwrap();
    assert_eq!(json_success(run(&temp, &root, &["rules", "list"]))["rootFallback"], true);
    let output = run(&temp, &root, &["task", "create", "must not write"]);
    assert!(!output.status.success());
    assert!(!root.join(".keel/tasks").exists());
}