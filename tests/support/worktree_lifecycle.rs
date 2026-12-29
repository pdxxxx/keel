use super::*;

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init(root: &Path) {
    git(root, &["init", "-q"]);
    git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    );
}

fn canonical(path: &Path) -> String {
    #[cfg(windows)]
    let path = dunce::canonicalize(path).unwrap();
    #[cfg(not(windows))]
    let path = fs::canonicalize(path).unwrap();
    path.to_string_lossy().replace('\\', "/")
}

fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn cache(fixture: &Fixture, server: &Server, key: &str) -> PathBuf {
    fixture
        .home
        .join("cache/keel/context")
        .join(digest(&format!("{}\ntest-key", server.url)))
        .join(format!("{key}.json"))
}

fn remote(path: &Path, worktree: bool, common: Option<&str>) -> Value {
    let root = path.to_string_lossy().replace('\\', "/");
    json!({"workspaceKey":digest(&root),"rootPath":root,"isWorktree":worktree,"commonRootHash":common})
}

fn guarded(path: &Path, common: &str) -> Value {
    let mut row = remote(path, true, Some(common));
    row["pruneRevision"] = json!("a".repeat(64));
    row
}

fn watch(fixture: &Fixture, server: &Server, root: &Path, locked: bool) -> hub::Hub {
    fs::create_dir_all(root.join(".keel")).unwrap();
    fs::write(
        root.join(".keel/config.local.yaml"),
        format!(
            "context: {{url: '{}', key: test-key, watch: true, syncMem: off}}\n",
            server.url
        ),
    )
    .unwrap();
    let mut command = fixture.command();
    command
        .current_dir(&fixture.home)
        .args(["mcp", "--root"])
        .arg(root);
    if locked {
        command.arg("--lock-root");
    }
    hub::Hub::launch(command)
}

fn wait_for(server: &Server, label: &str, ready: impl Fn(&[Request]) -> bool) {
    let start = std::time::Instant::now();
    loop {
        {
            let requests = server.requests.lock().unwrap();
            if ready(&requests) {
                return;
            }
            assert!(
                start.elapsed() < WAIT,
                "{label}: {:?}",
                requests
                    .iter()
                    .map(|request| &request.route)
                    .collect::<Vec<_>>()
            );
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn listed(requests: &[Request]) -> bool {
    requests
        .iter()
        .any(|request| request.route.starts_with("/v1/workspaces?"))
}

fn prunes(requests: &[Request]) -> Vec<&Request> {
    assert!(
        !requests
            .iter()
            .any(|request| request.headers.starts_with("DELETE"))
    );
    requests
        .iter()
        .filter(|request| request.route.ends_with("/prune"))
        .collect()
}

#[test]
fn watch_detects_new_then_removed_sibling_even_when_index_sync_fails() {
    let fixture = Fixture::new();
    init(&fixture.root);
    let server = Server::new();
    server
        .diff_responses
        .lock()
        .unwrap()
        .extend(vec![(503, json!({})); 24]);
    let common = digest(&canonical(&fixture.root.join(".git")));
    let sibling = fixture.root.with_file_name("new sibling");
    let mut watcher = watch(&fixture, &server, &fixture.root, false);
    wait_for(&server, "initial check", |requests| {
        listed(requests)
            && requests
                .iter()
                .any(|request| request.route == "/v1/sync/diff")
    });
    server.requests.lock().unwrap().clear();
    git(
        &fixture.root,
        &[
            "worktree",
            "add",
            "--detach",
            sibling.to_str().unwrap(),
            "HEAD",
        ],
    );
    let key = digest(&canonical(&sibling));
    server
        .workspaces
        .lock()
        .unwrap()
        .push(guarded(&sibling, &common));
    wait_for(&server, "new Git registration", listed);
    git(
        &fixture.root,
        &["worktree", "remove", "--force", sibling.to_str().unwrap()],
    );
    wait_for(&server, "conditional deletion", |requests| {
        !prunes(requests).is_empty()
    });
    watcher.finish();
    let requests = server.requests.lock().unwrap();
    let removed = prunes(&requests);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].route, format!("/v1/workspaces/{key}/prune"));
    assert!(
        !requests
            .iter()
            .any(|request| request.body["workspaceKey"] == key)
    );
}

#[test]
fn watch_linked_root_survives_its_removal_and_retries_changed_revision() {
    let fixture = Fixture::new();
    init(&fixture.root);
    let server = Server::new();
    let sibling = fixture.root.with_file_name("linked");
    git(
        &fixture.root,
        &[
            "worktree",
            "add",
            "--detach",
            sibling.to_str().unwrap(),
            "HEAD",
        ],
    );
    let common = digest(&canonical(&fixture.root.join(".git")));
    let key = digest(&canonical(&sibling));
    let state = cache(&fixture, &server, &key);
    server
        .workspaces
        .lock()
        .unwrap()
        .push(guarded(&sibling, &common));
    server.prune_conflict.store(true, Ordering::Relaxed);
    let mut watcher = watch(&fixture, &server, &sibling, false);
    wait_for(&server, "linked root synchronized", |requests| {
        listed(requests) && state.is_file()
    });
    git(
        &fixture.root,
        &["worktree", "remove", "--force", sibling.to_str().unwrap()],
    );
    wait_for(&server, "conflict", |requests| !prunes(requests).is_empty());
    assert!(state.is_file());
    watcher.send(json!({"jsonrpc":"2.0","id":90,"method":"ping"}));
    assert_eq!(watcher.response()["id"], 90);
    wait_for(&server, "retried after conflict", |requests| {
        prunes(requests).len() == 2 && !state.exists()
    });
    watcher.finish();
    let requests = server.requests.lock().unwrap();
    let removed = prunes(&requests);
    assert_eq!(removed[0].body["pruneRevision"], "a".repeat(64));
    assert_eq!(removed[1].body["pruneRevision"], "b".repeat(64));
    assert!(
        requests
            .iter()
            .filter(|request| request.route == "/v1/sync/diff")
            .all(|request| request.body["workspaceKey"] == key)
    );
}

#[test]
fn watch_grace_protects_recreation_existing_directories_and_legacy_views() {
    let fixture = Fixture::new();
    init(&fixture.root);
    let server = Server::new();
    let common = digest(&canonical(&fixture.root.join(".git")));
    let recreated = fixture.root.with_file_name("recreated");
    let existing = fixture.root.with_file_name("no-marker");
    fs::create_dir(&existing).unwrap();
    let locked = fixture.root.with_file_name("locked");
    let missing = fixture.root.with_file_name("gone");
    for path in [&locked, &missing] {
        git(
            &fixture.root,
            &[
                "worktree",
                "add",
                "--detach",
                path.to_str().unwrap(),
                "HEAD",
            ],
        );
        if path == &locked {
            git(&fixture.root, &["worktree", "lock", path.to_str().unwrap()]);
        }
        fs::rename(path, path.with_extension("offline")).unwrap();
    }
    let gone = guarded(&missing, &common);
    let key = gone["workspaceKey"].as_str().unwrap().to_owned();
    #[cfg(windows)]
    {
        let legacy = cache(&fixture, &server, &key);
        let state = json!({
            "root_path":gone["rootPath"],
            "volume":{"root":missing.ancestors().last().unwrap(),"device":0},
            "files":{}, "sessions":{}
        });
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::write(legacy, state.to_string()).unwrap();
    }
    *server.workspaces.lock().unwrap() = vec![
        guarded(&recreated, &common),
        guarded(&locked, &common),
        guarded(&existing, &common),
        remote(&fixture.root.with_file_name("legacy"), true, Some(&common)),
        guarded(&fixture.root.with_file_name("foreign"), &digest("foreign")),
        guarded(&fixture.root, &common),
        gone,
    ];
    let mut watcher = watch(&fixture, &server, &fixture.root, false);
    wait_for(&server, "first list", listed);
    git(
        &fixture.root,
        &[
            "worktree",
            "add",
            "--detach",
            recreated.to_str().unwrap(),
            "HEAD",
        ],
    );
    wait_for(&server, "confirmed missing", |requests| {
        !prunes(requests).is_empty()
    });
    watcher.finish();
    let requests = server.requests.lock().unwrap();
    let removed = prunes(&requests);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].route, format!("/v1/workspaces/{key}/prune"));
    assert!(recreated.join(".git").exists());
}

#[test]
fn watch_locked_scope_and_shutdown_never_prune_pending_worktrees() {
    let fixture = Fixture::new();
    init(&fixture.root);
    let server = Server::new();
    let common = digest(&canonical(&fixture.root.join(".git")));
    server
        .workspaces
        .lock()
        .unwrap()
        .push(guarded(&fixture.root.with_file_name("gone"), &common));
    let mut locked = watch(&fixture, &server, &fixture.root, true);
    let state = cache(&fixture, &server, &digest(&canonical(&fixture.root)));
    wait_for(&server, "locked root sync", |_| state.exists());
    locked.finish();
    assert!(!listed(&server.requests.lock().unwrap()));
    let mut unlocked = watch(&fixture, &server, &fixture.root, false);
    wait_for(&server, "unlocked list", listed);
    unlocked.finish();
    assert!(prunes(&server.requests.lock().unwrap()).is_empty());
}

#[test]
fn real_worktree_identity_memory_isolation_and_main_auto_prune() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "");
    init(&fixture.root);
    let sibling = fixture.root.parent().unwrap().join("linked");
    git(
        &fixture.root,
        &[
            "worktree",
            "add",
            "--detach",
            sibling.to_str().unwrap(),
            "HEAD",
        ],
    );
    fs::create_dir_all(sibling.join(".keel/tasks")).unwrap();
    fs::write(sibling.join(".keel/config.yaml"), "version: 1\n").unwrap();
    fs::copy(
        fixture.root.join(".keel/config.local.yaml"),
        sibling.join(".keel/config.local.yaml"),
    )
    .unwrap();
    fs::write(sibling.join(".keel/tasks/note.md"), "LINKED ARTIFACT").unwrap();
    fixture.codex("main", Some(&fixture.root), "MAIN ONLY PRIVATE");
    fixture.codex("self", Some(&sibling), "LINKED SELF SESSION");
    let foreign = fixture.root.parent().unwrap().join("other");
    fs::create_dir(&foreign).unwrap();
    fixture.codex("foreign", Some(&foreign), "OTHER SIBLING PRIVATE");
    parse(
        fixture
            .command()
            .current_dir(&sibling)
            .args(["index", "sync"])
            .output()
            .unwrap(),
    );
    let common = digest(&canonical(&fixture.root.join(".git")));
    let sibling_key = digest(&canonical(&sibling));
    let main_key = digest(&canonical(&fixture.root));
    {
        let requests = server.requests.lock().unwrap();
        let diff = requests
            .iter()
            .find(|request| request.route == "/v1/sync/diff")
            .unwrap();
        assert_eq!(diff.body["isWorktree"], true);
        assert_eq!(diff.body["commonRootHash"], common);
        let memory = requests
            .iter()
            .filter(|request| request.route == "/v1/sync/mem")
            .collect::<Vec<_>>();
        assert!(!memory.is_empty());
        for request in &memory {
            assert_eq!(request.body["isWorktree"], true);
            assert_eq!(request.body["commonRootHash"], common);
        }
        let text = memory
            .iter()
            .map(|request| request.body.to_string())
            .collect::<String>();
        assert!(text.contains("LINKED ARTIFACT") && text.contains("LINKED SELF SESSION"));
        assert!(!text.contains("MAIN ONLY PRIVATE") && !text.contains("OTHER SIBLING PRIVATE"));
        assert!(
            !requests
                .iter()
                .any(|request| request.route.starts_with("/v1/workspaces"))
        );
    }
    assert!(cache(&fixture, &server, &sibling_key).is_file());
    *server.workspaces.lock().unwrap() = vec![
        remote(&fixture.root, false, Some(&common)),
        remote(&sibling, true, Some(&common)),
    ];
    server.requests.lock().unwrap().clear();
    fixture.run(&["index", "sync"]);
    {
        let requests = server.requests.lock().unwrap();
        let diff = requests
            .iter()
            .find(|request| request.route == "/v1/sync/diff")
            .unwrap();
        assert_eq!(diff.body["isWorktree"], false);
        assert_eq!(diff.body["commonRootHash"], common);
        assert!(
            requests
                .iter()
                .filter(|request| request.route == "/v1/sync/mem")
                .all(|request| request.body["isWorktree"] == false
                    && request.body["commonRootHash"] == common)
        );
        assert!(
            !requests
                .iter()
                .any(|request| request.headers.starts_with("DELETE"))
        );
    }
    git(
        &fixture.root,
        &["worktree", "remove", "--force", sibling.to_str().unwrap()],
    );
    let result = fixture.run(&["index", "sync", "--code-only"]);
    assert_eq!(result["prunedWorktrees"], json!([sibling_key]));
    assert!(!cache(&fixture, &server, &sibling_key).exists());
    assert!(cache(&fixture, &server, &main_key).exists());
    let requests = server.requests.lock().unwrap();
    let deleted = requests
        .iter()
        .filter(|request| request.headers.starts_with("DELETE"))
        .collect::<Vec<_>>();
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].route, format!("/v1/workspaces/{sibling_key}"));
    assert!(requests.iter().any(|request| request.route
        == format!("/v1/workspaces?commonRootHash={common}&worktreesOnly=true")));
}

#[test]
fn explicit_prune_previews_then_removes_only_allowed_missing_entries_and_caches() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fixture.run(&["index", "sync", "--code-only"]);
    let parent = fixture.root.parent().unwrap();
    let missing = parent.join("gone-worktree");
    let missing_main = parent.join("gone-main");
    let existing = parent.join("existing");
    fs::create_dir_all(existing.join(".keel")).unwrap();
    fs::write(existing.join(".keel/config.yaml"), "version: 1\n").unwrap();
    #[cfg(windows)]
    let offline = (b'D'..=b'Z')
        .rev()
        .map(|drive| PathBuf::from(format!("{}:/missing-volume/repo", drive as char)))
        .find(|path| !Path::new(&path.to_string_lossy()[..3]).exists())
        .unwrap();
    #[cfg(not(windows))]
    let offline = parent.join("unmounted-volume/repo");
    let rows = vec![
        remote(&fixture.root, false, None),
        remote(&missing, true, None),
        remote(&missing_main, false, None),
        remote(&existing, true, None),
        remote(&offline, true, None),
    ];
    *server.workspaces.lock().unwrap() = rows.clone();
    let missing_key = rows[1]["workspaceKey"].as_str().unwrap();
    let main_key = rows[2]["workspaceKey"].as_str().unwrap();
    let orphan = digest("orphan");
    for key in [missing_key, main_key, &orphan] {
        fs::write(cache(&fixture, &server, key), "{}").unwrap();
    }
    let result = fixture.run(&["index", "prune", "--dry-run"]);
    assert_eq!(result["dryRun"], true);
    assert_eq!(result["prunedWorkspaces"], json!([missing_key]));
    let caches = result["prunedLocalCaches"].as_array().unwrap();
    assert_eq!(caches.len(), 2);
    assert!(caches.contains(&json!(missing_key)) && caches.contains(&json!(orphan)));
    assert_eq!(result["skippedUnmounted"].as_array().unwrap().len(), 1);
    assert_eq!(*server.workspaces.lock().unwrap(), rows);
    assert!(cache(&fixture, &server, &orphan).exists());
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.headers.starts_with("DELETE"))
    );
    let result = fixture.run(&["index", "prune"]);
    assert_eq!(result["prunedWorkspaces"], json!([missing_key]));
    assert!(!cache(&fixture, &server, missing_key).exists());
    assert!(!cache(&fixture, &server, &orphan).exists());
    assert!(cache(&fixture, &server, main_key).exists());
    let result = fixture.run(&["index", "prune", "--all-missing"]);
    assert_eq!(result["prunedWorkspaces"], json!([main_key]));
    assert!(!cache(&fixture, &server, main_key).exists());
    assert!(
        server
            .workspaces
            .lock()
            .unwrap()
            .iter()
            .any(|item| item["workspaceKey"] == rows[0]["workspaceKey"])
    );
    assert!(
        server
            .workspaces
            .lock()
            .unwrap()
            .iter()
            .any(|item| item["workspaceKey"] == rows[3]["workspaceKey"])
    );
}

#[test]
fn auto_prune_is_best_effort_and_requires_verified_git_family() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    let non_git = fixture.run(&["index", "sync", "--code-only"]);
    assert!(non_git.get("prunedWorktrees").is_none());
    let requests = server.requests.lock().unwrap();
    let diff = requests
        .iter()
        .find(|request| request.route == "/v1/sync/diff")
        .unwrap();
    assert_eq!(diff.body["isWorktree"], false);
    assert!(diff.body.get("commonRootHash").is_none());
    drop(requests);
    init(&fixture.root);
    *server.list_status.lock().unwrap() = 404;
    let report = fixture.run(&["index", "sync", "--code-only"]);
    assert!(report["pruneWarning"].as_str().unwrap().contains("404"));
    *server.list_status.lock().unwrap() = 200;
    let common = digest(&canonical(&fixture.root.join(".git")));
    let gone = fixture.root.parent().unwrap().join("gone");
    let foreign = fixture.root.parent().unwrap().join("foreign-family");
    *server.workspaces.lock().unwrap() = vec![
        remote(&gone, false, Some(&common)),
        remote(&foreign, true, Some("different-family")),
        remote(&fixture.root, true, Some(&common)),
    ];
    let report = fixture.run(&["index", "sync", "--code-only"]);
    assert!(report.get("prunedWorktrees").is_none());
    assert!(report.get("pruneWarning").is_none());
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.headers.starts_with("DELETE"))
    );
    *server.list_status.lock().unwrap() = 404;
    let orphan = digest("preserve on list failure");
    fs::write(cache(&fixture, &server, &orphan), "{}").unwrap();
    assert!(
        !fixture
            .command()
            .args(["index", "prune"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(cache(&fixture, &server, &orphan).exists());
}

#[test]
fn prune_rejects_linked_cache_and_retains_target_bytes() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fixture.run(&["index", "sync", "--code-only"]);
    let key = digest("linked cache");
    let link = cache(&fixture, &server, &key);
    let target = fixture.home.join("keep.json");
    fs::write(&target, "private fixture").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(&target, &link).is_err() {
        return;
    }
    let report = fixture.run(&["index", "prune"]);
    assert!(report["prunedLocalCaches"].as_array().unwrap().is_empty());
    assert!(!report["warnings"].as_array().unwrap().is_empty());
    assert_eq!(fs::read_to_string(target).unwrap(), "private fixture");
    assert!(link.symlink_metadata().unwrap().is_symlink());
}

#[test]
fn pruning_removed_markers_and_orphans_is_scoped_to_current_endpoint() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fixture.run(&["index", "sync", "--code-only"]);
    let invalid = fixture.root.parent().unwrap().join("no-marker");
    fs::create_dir(&invalid).unwrap();
    let row = remote(&invalid, true, None);
    let key = row["workspaceKey"].as_str().unwrap();
    *server.workspaces.lock().unwrap() = vec![row.clone()];
    let target = cache(&fixture, &server, key);
    fs::write(&target, "{}").unwrap();
    let other_endpoint = target
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(digest("other-endpoint"));
    fs::create_dir(&other_endpoint).unwrap();
    fs::write(other_endpoint.join(format!("{key}.json")), "keep").unwrap();
    let report = fixture.run(&["index", "prune"]);
    assert_eq!(report["prunedWorkspaces"], json!([key]));
    assert!(!target.exists());
    assert_eq!(
        fs::read_to_string(other_endpoint.join(format!("{key}.json"))).unwrap(),
        "keep"
    );
    assert!(cache(&fixture, &server, &digest(&canonical(&fixture.root))).exists());
    let output = fixture
        .command_with_json(false)
        .args(["index", "prune", "--dry-run"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for field in [
        "dryRun: true",
        "prunedWorkspaces:",
        "prunedLocalCaches:",
        "skippedUnmounted:",
    ] {
        assert!(text.contains(field));
    }
}

#[test]
fn nested_keel_root_does_not_prune_without_a_live_git_root_match() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    init(&fixture.root);
    let nested = fixture.root.join("nested");
    fs::create_dir_all(nested.join(".keel")).unwrap();
    fs::write(nested.join(".keel/config.yaml"), "version: 1\n").unwrap();
    fs::copy(
        fixture.root.join(".keel/config.local.yaml"),
        nested.join(".keel/config.local.yaml"),
    )
    .unwrap();
    parse(
        fixture
            .command()
            .current_dir(&nested)
            .args(["index", "sync", "--code-only"])
            .output()
            .unwrap(),
    );
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.route.starts_with("/v1/workspaces"))
    );
}

#[test]
fn malformed_server_identity_blocks_prune_and_orphan_cleanup() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fixture.run(&["index", "sync", "--code-only"]);
    let orphan = digest("orphan malformed list");
    fs::write(cache(&fixture, &server, &orphan), "{}").unwrap();
    *server.workspaces.lock().unwrap() =
        vec![json!({"workspaceKey":"../escape","rootPath":"/missing","isWorktree":true})];
    let result = fixture.command().args(["index", "prune"]).output().unwrap();
    assert!(!result.status.success());
    assert!(cache(&fixture, &server, &orphan).exists());
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.headers.starts_with("DELETE"))
    );
}
