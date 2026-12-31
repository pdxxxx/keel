use super::*;

#[test]
fn budget_defaults_to_256_mib_and_accepts_zero() {
    const TEST: &str = "compact_store::v5_tests::budget_defaults_to_256_mib_and_accepts_zero";
    if env::var("KEEL_COMPACT_FIXTURE").as_deref() == Ok(TEST) {
        let expected = env::var("KEEL_TEST_BYTES").unwrap().parse::<u64>().unwrap();
        assert_eq!(ledger::cache_budget(None), expected);
        return;
    }
    for (mb, expected) in [
        (None, 256 * 1024 * 1024),
        (Some("bad"), 256 * 1024 * 1024),
        (Some("18446744073709551615"), 256 * 1024 * 1024),
        (Some("0"), 0),
        (Some("3"), 3 * 1024 * 1024),
    ] {
        let mut command = std::process::Command::new(env::current_exe().unwrap());
        command.env_remove("KEEL_COMPACT_MAX_CACHE_MB");
        if let Some(value) = mb {
            command.env("KEEL_COMPACT_MAX_CACHE_MB", value);
        }
        let output = command
            .args(["--exact", TEST, "--nocapture"])
            .env("KEEL_COMPACT_FIXTURE", TEST)
            .env("KEEL_TEST_BYTES", expected.to_string())
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "budget {mb:?} {:?}",
            output
        );
    }
}

#[test]
fn new_families_round_trip_through_the_existing_snapshot_contract() {
    let mut ledger = Ledger::default();
    let now = Utc::now();
    for (family, expected) in [
        ("git-action", "git-status"),
        ("cargo-check", "cargo-build"),
        ("cargo-clippy", "cargo-build"),
        ("file-list", "log"),
        ("file-read", "log"),
        ("js-build", "log"),
        ("go-test", "log"),
        ("developer", "log"),
        ("ops-log", "log"),
        ("ops-table", "log"),
        ("unknown-local-family", "generic"),
    ] {
        assert_eq!(ledger::family(family), expected);
        assert_eq!(ledger::family(expected), expected);
        // record checks Snapshot::valid() for each revision.
        ledger
            .record(
                Run {
                    workspace: &"a".repeat(64),
                    destination: Some("b".repeat(64)),
                    family,
                    input_chars: 42,
                    output_chars: 9,
                    transcript: None,
                },
                now,
            )
            .unwrap();
    }
    let counts: Vec<_> = ledger
        .buckets
        .iter()
        .map(|bucket| (bucket.snapshot.family.as_str(), bucket.snapshot.runs))
        .collect();
    assert_eq!(
        counts,
        [
            ("git-status", 1),
            ("cargo-build", 2),
            ("log", 7),
            ("generic", 1)
        ]
    );
}

// Run with a private store and process-local budget, without changing
// the environment seen by other Rust tests or accessing a live ledger.
#[test]
fn prefix_scope_and_cache_eviction() {
    const TEST: &str = "compact_store::v5_tests::prefix_scope_and_cache_eviction";
    if env::var("KEEL_COMPACT_FIXTURE").as_deref() != Ok(TEST) {
        let temp = tempfile::tempdir_in(paths::canonicalize(env::temp_dir()).unwrap()).unwrap();
        let home = temp.path().join("test-home");
        let repo = temp.path().join("cache-test-repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let output = std::process::Command::new(env::current_exe().unwrap())
            .current_dir(&repo)
            .args(["--exact", TEST, "--nocapture"])
            .env("KEEL_COMPACT_FIXTURE", TEST)
            .env("KEEL_COMPACT_MAX_CACHE_MB", "1")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("KEEL_COMPACT_STORAGE", "full")
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("appdata"))
            .env("LOCALAPPDATA", home.join("state"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let root = paths::canonicalize(env::current_dir().unwrap()).unwrap();
    assert!(root.ends_with("cache-test-repo"));
    let add = |text: &str| {
        let mut stream = Stream::new(Some(&root));
        stream.push(text);
        record(
            &root,
            "go-test",
            text.chars().count() as u64,
            1,
            stream.finish(Stream::default()),
        )
        .unwrap()
    };
    let text = "🦀".repeat(128 * 1024);
    let a = add(&text).unwrap();
    let b = add(&text).unwrap();
    assert_eq!(show(&root, &a[..8], true, None).unwrap().text(), text);
    assert_eq!(
        OutputProject::open(&root)
            .unwrap()
            .show(&b[..12], None)
            .unwrap()
            .text()
            .chars()
            .count(),
        8192
    );
    assert_eq!(show(&root, &a, true, None).unwrap().text(), text);
    let c = add("error: sample\n").unwrap();
    let selected = OutputProject::open(&root)
        .unwrap()
        .select(&c[..8], None, Some("sample"), false)
        .unwrap();
    assert!(selected.text().contains("sample"));
    assert!(add(&text.repeat(3)).is_none());
    for bad in [&a[..7], &b, "ABCDEFFF", "00abcdeZ", &format!("{a}a")] {
        assert_eq!(
            show(&root, bad, true, None).err().unwrap().to_string(),
            UNAVAILABLE
        );
    }
    let (lock, mut ledger) = Ledger::open(&root, false).unwrap();
    assert_eq!(ledger.entries.len(), 2);
    assert_eq!(ledger.buckets[0].snapshot.runs, 4);
    assert_eq!(ledger.buckets[0].snapshot.recovered_runs, 3);
    assert_eq!(ledger.buckets[0].snapshot.revision, 7);
    assert_eq!(ledger.buckets[0].snapshot.family, "log");
    assert!(
        lock.as_ref()
            .unwrap()
            .output(&b, text.len() as u64)
            .is_err()
    );
    // Use an inline legacy entry to make a deterministic prefix collision.
    let mut collision = format!("{}{}", &a[..8], "0".repeat(24));
    if collision == a {
        collision.replace_range(8..9, "1");
    }
    let other = &mut ledger.entries[1];
    other.id = collision.clone();
    other.payload = None;
    other.text = "legacy".into();
    ledger.save(&lock).unwrap();
    drop(lock);
    assert_eq!(
        show(&root, &a[..8], true, None).err().unwrap().to_string(),
        "Ambiguous output ID prefix; provide more hex characters"
    );
    assert!(
        OutputProject::open(&root)
            .unwrap()
            .select(&a[..8], None, Some("legacy"), false)
            .err()
            .unwrap()
            .to_string()
            .contains("Ambiguous")
    );
    assert_eq!(
        show(&root, &collision, true, None).unwrap().text(),
        "legacy"
    );
    let (lock, mut ledger) = Ledger::open(&root, false).unwrap();
    // An identical prefix from another project cannot leak a collision.
    let mut foreign =
        serde_json::from_value::<ledger::Bucket>(serde_json::to_value(&ledger.buckets[0]).unwrap())
            .unwrap();
    foreign.snapshot.workspace_key = "f".repeat(64);
    foreign.snapshot.source_id = "e".repeat(32);
    ledger.entries[1]
        .source_id
        .clone_from(&foreign.snapshot.source_id);
    ledger.buckets.push(foreign);
    ledger.save(&lock).unwrap();
    drop(lock);
    assert_eq!(
        show(&root, &a[..8], true, Some("1:1")).unwrap().text(),
        text
    );
    assert!(show(&root, &collision, true, None).is_err());
    let (lock, mut ledger) = Ledger::open(&root, false).unwrap();
    let i = ledger
        .entries
        .iter()
        .position(|e| e.id == collision)
        .unwrap();
    ledger.entries[i].source_id = ledger.buckets[0].snapshot.source_id.clone();
    let old = Utc::now() - chrono::TimeDelta::hours(25);
    let mut bucket =
        serde_json::from_value::<ledger::Bucket>(serde_json::to_value(&ledger.buckets[0]).unwrap())
            .unwrap();
    bucket.snapshot.day = old.date_naive().to_string();
    ledger.buckets.push(bucket);
    ledger.entries[i].created = old.timestamp();
    ledger.save(&lock).unwrap();
    drop(lock);
    assert_eq!(show(&root, &a[..8], true, None).unwrap().text(), text);
}
