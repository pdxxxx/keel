use super::*;
use chrono::TimeDelta;
use serde_json::{Value, json};
use std::env;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn record(
    root: &Path,
    family: &str,
    input: u64,
    output: u64,
    text: Option<&str>,
    complete: bool,
) -> Result<Option<String>> {
    let mut stream = Stream::new(Some(root));
    if let Some(text) = text {
        assert!(complete);
        stream.push(text);
    }
    super::record(
        root,
        family,
        input,
        output,
        stream.finish(Stream::default()),
    )
}

fn child(root: &Path, test: &str) -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    let home = root.parent().unwrap().join("home");
    command
        .current_dir(root)
        .args([
            "--exact",
            &format!("compact_store::tests::{test}"),
            "--nocapture",
        ])
        .env("KEEL_COMPACT_FIXTURE", test)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("APPDATA", home.join("appdata"))
        .env("LOCALAPPDATA", home.join("state"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CACHE_HOME", home.join("cache"));
    for name in [
        "KEEL_CONTEXT_URL",
        "KEEL_CONTEXT_KEY",
        "KEEL_CONTEXT_CONFIG",
        "KEEL_CEILING_DIRS",
        "KEEL_COMPACT_STORAGE",
        "KEEL_COMPACT_AUTO_SYNC",
        "KEEL_LEDGER_MODE",
        "KEEL_LEDGER_RACE_ID",
        "KEEL_LEDGER_REPLAY",
    ] {
        command.env_remove(name);
    }
    command
}

fn check_child(output: std::process::Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn isolated(test: &str, run: impl FnOnce(&Path)) {
    if env::var("KEEL_COMPACT_FIXTURE").as_deref() == Ok(test) {
        let root = paths::canonicalize(env::current_dir().unwrap()).unwrap();
        assert!(root.ends_with("compact-test-repo"));
        assert_eq!(
            root.parent().unwrap().join("home"),
            paths::home_dir().unwrap()
        );
        run(&root);
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let base = paths::canonicalize(temp.path()).unwrap();
    let root = base.join("compact-test-repo");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(base.join("home")).unwrap();
    check_child(child(&root, test).output().unwrap());
}

fn state() -> PathBuf {
    let home = paths::home_dir().unwrap();
    #[cfg(target_os = "macos")]
    let base = home.join("Library/Application Support");
    #[cfg(not(target_os = "macos"))]
    let base = home.join("state");
    base.join("keel-compact-v1")
}

fn peek(root: &Path, id: &str) -> Vec<u8> {
    let (lock, ledger) = Ledger::open(root, false).unwrap();
    let entry = ledger.entries.iter().find(|e| e.id == id).unwrap();
    let mut bytes = Vec::new();
    lock.unwrap()
        .output(id, entry.payload.as_ref().unwrap().bytes)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

fn metadata_text(root: &Path) -> String {
    let store = private::Locked::open(root, false).unwrap().unwrap();
    String::from_utf8(store.read().unwrap().unwrap()).unwrap()
}

fn stats(root: &Path) -> Value {
    serde_json::to_value(gain(root, true, true, false, false).unwrap()).unwrap()
}

#[derive(Default)]
struct Sink {
    bytes: Vec<u8>,
    fail_after: Option<usize>,
    fail_flush: bool,
    flushes: usize,
}

impl Write for Sink {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let mut count = buffer.len();
        if let Some(remaining) = self.fail_after {
            if remaining == 0 {
                self.fail_after = None;
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            count = count.min(remaining);
            self.fail_after = Some(remaining - count);
        }
        self.bytes.extend_from_slice(&buffer[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        if self.fail_flush {
            return Err(io::Error::other("synthetic flush failure"));
        }
        Ok(())
    }
}

#[test]
fn only_flushed_recoveries_count() {
    isolated("only_flushed_recoveries_count", |root| {
        let selection = paths::RootSelection {
            path: root.to_owned(),
            fallback: false,
        };
        for json in [None, Some(&selection)] {
            for (full, range, rows) in [
                (true, None, 1024),
                (false, None, 90),
                (false, Some("2:3"), 4),
            ] {
                let text = "sample 🦀\r\n".repeat(rows);
                let count = text.chars().count() as u64;
                let id = record(root, "log", count, 30, Some(&text), true)
                    .unwrap()
                    .unwrap();
                let read = || show(root, &id, full, range).unwrap();
                let index = || fs::read(state().join("ledger")).unwrap();
                let before = index();
                let credits = stats(root)["totals"]["recoveredRuns"].as_u64().unwrap();
                drop(read());
                assert_eq!(index(), before);
                for limit in [Some(0), Some(7), None] {
                    let mut sink = Sink {
                        fail_after: limit,
                        fail_flush: limit.is_none(),
                        ..Sink::default()
                    };
                    let error = read().deliver(json, &mut sink, io::sink()).unwrap_err();
                    if let Some(limit) = limit {
                        assert_eq!(sink.bytes.len(), limit);
                        assert_eq!(
                            error.downcast_ref::<io::Error>().unwrap().kind(),
                            io::ErrorKind::BrokenPipe
                        );
                    } else {
                        assert!(!sink.bytes.is_empty());
                        assert_eq!(sink.flushes, 1);
                    }
                    assert_eq!(index(), before);
                    assert_eq!(stats(root)["totals"]["recoveredRuns"], credits);
                }
                let mut delivered = Sink::default();
                read().deliver(json, &mut delivered, io::sink()).unwrap();
                assert_eq!(delivered.flushes, 1);
                let expected = "sample 🦀\r\n".repeat(if full {
                    rows
                } else if range.is_some() {
                    2
                } else {
                    80
                });
                if json.is_some() {
                    let result: Value = serde_json::from_slice(&delivered.bytes).unwrap();
                    assert_eq!(result["text"], expected);
                } else {
                    assert_eq!(delivered.bytes, expected.as_bytes());
                }
                let after = index();
                read().deliver(json, io::sink(), io::sink()).unwrap();
                assert_eq!(index(), after);
                assert_eq!(stats(root)["totals"]["recoveredRuns"], credits + 1);
            }
        }
    });
}

#[test]
fn a_slow_flush_does_not_lock_the_store() {
    isolated("a_slow_flush_does_not_lock_the_store", |root| {
        use std::sync::mpsc;
        struct Waiting(mpsc::Sender<()>, mpsc::Receiver<()>);
        impl Write for Waiting {
            fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
                Ok(buffer.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.send(()).unwrap();
                self.1.recv_timeout(Duration::from_secs(30)).unwrap();
                Ok(())
            }
        }
        let id = record(root, "log", 4, 4, Some("data"), true)
            .unwrap()
            .unwrap();
        let (started, blocked) = mpsc::channel();
        let (resume, waiting) = mpsc::channel();
        thread::scope(|scope| {
            let key = &id;
            let slow = scope.spawn(move || {
                show(root, key, true, None).unwrap().deliver(
                    None,
                    Waiting(started, waiting),
                    io::sink(),
                )
            });
            blocked.recv_timeout(Duration::from_secs(30)).unwrap();
            assert_eq!(stats(root)["totals"]["recoveredRuns"], 0);
            record(root, "log", 7, 7, Some("another"), true).unwrap();
            assert_eq!(show(root, &id, false, None).unwrap().text(), "data");
            resume.send(()).unwrap();
            slow.join().unwrap().unwrap();
        });
        let ledger = Ledger::open(root, false).unwrap().1;
        assert_eq!(ledger.entries.len(), 2);
        assert_eq!(ledger.buckets[0].snapshot.revision, 3);
        assert_eq!(ledger.buckets[0].snapshot.recovered_runs, 1);
    });
}

#[test]
fn delivery_does_not_revive_a_stale_id() {
    isolated("delivery_does_not_revive_a_stale_id", |root| {
        let id = record(root, "log", 4, 4, Some("data"), true)
            .unwrap()
            .unwrap();
        let pending = show(root, &id, true, None).unwrap();
        let (lock, mut ledger) = Ledger::open(root, false).unwrap();
        let old = Utc::now() - TimeDelta::hours(25);
        ledger.entries[0].created = old.timestamp();
        ledger.buckets[0].snapshot.day = old.date_naive().to_string();
        ledger.save(&lock).unwrap();
        drop(lock);
        let before = fs::read(state().join("ledger")).unwrap();
        let mut output = Vec::new();
        let error = pending.deliver(None, &mut output, io::sink()).unwrap_err();
        assert!(error.to_string().contains("Output delivered"));
        assert_eq!(output, b"data");
        assert_eq!(fs::read(state().join("ledger")).unwrap(), before);
        assert_eq!(stats(root)["totals"]["recoveredRuns"], 0);
    });
}

#[test]
fn recovery_counts_only_successful_distinct_reads() {
    isolated("recovery_counts_only_successful_distinct_reads", |root| {
        let text = "one\r\n中文 😀\nlast";
        let id = record(
            root,
            "cargo-test",
            text.chars().count() as u64,
            2,
            Some(text),
            true,
        )
        .unwrap()
        .unwrap();
        assert!(ledger::hex(&id, 32));
        assert!(state().join("ledger").is_file());
        let other = root.parent().unwrap().join("different-private-project");
        fs::create_dir_all(other.join(".git")).unwrap();
        let missing = show(root, &"0".repeat(32), true, None)
            .err()
            .unwrap()
            .to_string();
        for bad in [
            "../../target",
            "C:/device",
            "x:y",
            "AABB",
            "custom-private-label",
        ] {
            assert_eq!(
                show(root, bad, true, None).err().unwrap().to_string(),
                missing
            );
        }
        assert_eq!(
            show(&other, &id, true, None).err().unwrap().to_string(),
            missing
        );
        for range in [
            "0:1",
            "3:2",
            "4:7",
            "-1:3",
            "2:foo",
            "2:3:4",
            "1:99999999999999999999999999",
        ] {
            assert!(show(root, &id, false, Some(range)).is_err());
        }
        assert_eq!(stats(root)["totals"]["recoveredRuns"], 0);
        assert_eq!(
            show(root, &id, false, Some("2:3")).unwrap().text(),
            "中文 😀\nlast"
        );
        assert!(show(root, &id, false, Some("3:8")).unwrap().clipped);
        assert_eq!(show(root, &id, true, None).unwrap().text(), text);
        assert_eq!(show(root, &id, false, None).unwrap().text(), text);
        let current = stats(root);
        assert_eq!(current["totals"]["inputChars"], text.chars().count());
        assert_eq!(current["totals"]["recoveredRuns"], 1);
        assert_eq!(current["totals"]["recoveryRate"], 1.0);
        assert_eq!(current["families"]["cargo-test"], current["totals"]);
        assert_eq!(current["daily"].as_object().unwrap().len(), 1);
        assert_eq!(
            Ledger::open(root, false).unwrap().1.buckets[0]
                .snapshot
                .revision,
            2
        );
        assert!(
            record(root, "private-command-label", 2, 11, None, false)
                .unwrap()
                .is_none()
        );
        record(&other, "pytest", 4, 2, None, true).unwrap();
        let local = stats(root);
        assert_eq!(local["totals"]["runs"], 2);
        assert_eq!(local["totals"]["recoveryRate"], 0.5);
        assert_eq!(local["totals"]["expansionChars"], 9);
        assert_eq!(local["families"]["generic"]["netOverheadChars"], 9);
        assert_eq!(local["families"]["generic"]["estimatedTokensSaved"], -2.25);
        let all = serde_json::to_value(gain(root, false, false, false, false).unwrap()).unwrap();
        assert_eq!(all["totals"]["runs"], 3);
        assert!(all.get("daily").is_none());
        assert!(!all.to_string().contains("private"));
        assert!(!metadata_text(root).contains("private-command-label"));
    });
}

#[test]
fn literal_text_and_terminal_safety() {
    isolated("literal_text_and_terminal_safety", |root| {
        for line in [
            "Authorization: Bearer CANARY",
            "PROXY-AUTHORI\nZATION:\nBasic\nCANARY",
            "X-API-K\nEY: CANARY",
            "token:\r\nCANARY",
            "password=CANARY",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nCANARY",
            "ghp_CANARY",
            "sk-testCANARY",
            "https://user:CANARY@host.invalid/",
            "postgres://me:CAN\nARY@localhost/db",
            "Cookie: sid=CANARY",
            "secret: |\n  CANARY\n  more",
            "argv: executable --flag CANARY",
            "MY_OTHER_VAR=CANARY",
            " {\"access_token\":\"CANARY\"}",
            "Bearer abc\nCANARY",
            "GITHUB_TOKEN=CANARY",
            "Access Key ID: CANARY",
            "env['PASSWORD'] = 'CANARY'",
            "token CANARY",
        ] {
            let text = format!("evidence!\n{line}\nCANARY-tail");
            let count = text.chars().count() as u64;
            let id = record(root, "log", count, 33, Some(&text), true)
                .unwrap()
                .unwrap();
            let found = show(root, &id, true, None).unwrap();
            assert!(!found.redacted && !found.partial);
            assert_eq!(found.text(), text);
            assert_eq!(show(root, &id, false, None).unwrap().text(), text);
        }
        for text in [
            "\0CANARY",
            "\x1b[2JCANARY",
            "CANARY\u{fffd}",
            "\rCANARY",
            "CANARY\u{202e}",
            "",
        ] {
            assert!(
                record(root, "log", 20, 10, Some(text), true)
                    .unwrap()
                    .is_none()
            );
        }
        let tail = "line of output\n".repeat(4400) + "omitted_tail";
        let id = record(root, "log", 70_000, 10, Some(&tail), true)
            .unwrap()
            .unwrap();
        let saved = show(root, &id, true, None).unwrap();
        assert!(!saved.partial && !saved.redacted);
        assert_eq!(saved.text(), tail);
        let raw = metadata_text(root);
        assert!(!raw.contains("CANARY"));
        assert!(!raw.contains("omitted_tail"));
        assert!(!raw.contains("compact-test-repo"));
        let metadata = serde_json::to_string(&list(root).unwrap()).unwrap();
        assert!(!metadata.contains("CANARY"));
        assert!(!stats(root).to_string().contains("CANARY"));
    });
}

#[test]
fn former_limits_preserve_scalar_and_crlf() {
    isolated("former_limits_preserve_scalar_and_crlf", |root| {
        for size in [65_535, 65_536, 65_537, 262_143, 262_144, 262_145] {
            let prefix = "a".repeat(size);
            let suffix = "🦀\r\nfinal\n";
            let text = format!("{prefix}{suffix}");
            let count = text.chars().count() as u64;
            let id = record(root, "log", count, 1, Some(&text), true)
                .unwrap()
                .unwrap();
            let stored = show(root, &id, true, None).unwrap();
            assert!(!stored.partial && !stored.redacted);
            assert_eq!(stored.text(), text);
        }
    });
}

#[test]
fn unsafe_reads_do_not_get_credit() {
    isolated("unsafe_reads_do_not_get_credit", |root| {
        let id = record(root, "log", 10, 5, Some("valid text"), true)
            .unwrap()
            .unwrap();
        let file = state().join("ledger");
        let bytes = fs::read(&file).unwrap();
        let external = root.join("linked");
        fs::hard_link(&file, &external).unwrap();
        assert!(show(root, &id, true, None).is_err());
        assert!(list(root).is_err());
        assert_eq!(fs::read(&external).unwrap(), bytes);
        fs::remove_file(&external).unwrap();
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute("UPDATE outputs SET zlib=zeroblob(length(zlib))", [])
            .unwrap();
        drop(db);
        assert!(show(root, &id, true, None).is_err());
        assert_eq!(stats(root)["totals"]["recoveredRuns"], 0);
    });
}

#[test]
fn payload_expiry_and_revision_retention() {
    isolated("payload_expiry_and_revision_retention", |root| {
        let text = "中文 evidence\n".repeat(6000);
        let id = record(root, "log", 100_000, 3, Some(&text), true)
            .unwrap()
            .unwrap();
        let preview = show(root, &id, false, None).unwrap();
        assert!(preview.preview && !preview.partial);
        assert_eq!(preview.text().lines().count(), 80);
        let full = show(root, &id, true, None).unwrap();
        assert!(!full.partial && !full.preview);
        assert_eq!(full.text(), text);
        for _ in 1..17 {
            assert!(
                record(root, "log", 70_000, 10, Some(&text), true)
                    .unwrap()
                    .is_some()
            );
        }
        let now = Utc::now();
        let (lock, mut ledger) = Ledger::open(root, false).unwrap();
        let old_source = ledger.buckets[0].snapshot.source_id.clone();
        let project = Project::open(root).unwrap();
        let add = |ledger: &mut Ledger, date| {
            ledger
                .record(
                    Run {
                        workspace: &project.key,
                        destination: None,
                        family: "log",
                        input_chars: 70_000,
                        output_chars: 42,
                        transcript: None,
                    },
                    date,
                )
                .unwrap()
        };
        assert_eq!(ledger.entries.len(), 17);
        assert_eq!(ledger.buckets[0].snapshot.runs, 17);
        assert_eq!(ledger.buckets[0].snapshot.revision, 18);
        let yesterday = now - TimeDelta::hours(25);
        ledger.buckets[0].snapshot.day = yesterday.date_naive().to_string();
        for entry in &mut ledger.entries {
            entry.created = yesterday.timestamp();
        }
        ledger.save(&lock).unwrap();
        drop(lock);
        let stored = || {
            let db = rusqlite::Connection::open(state().join("ledger")).unwrap();
            db.query_row("SELECT count(*) FROM outputs", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(stored(), 17);
        fs::write(state().join("unowned"), "untouched").unwrap();
        assert!(
            show(root, &id, true, None)
                .err()
                .unwrap()
                .to_string()
                .contains("expired")
        );
        assert_eq!(stored(), 0);
        assert!(
            record(root, "log", 12, 6, Some("new evidence"), true)
                .unwrap()
                .is_some()
        );
        assert_eq!(stats(root)["totals"]["runs"], 18);
        let mut ledger = Ledger::open(root, false).unwrap().1;
        assert_eq!(ledger.entries.len(), 1);
        assert_eq!(
            fs::read_to_string(state().join("unowned")).unwrap(),
            "untouched"
        );
        add(&mut ledger, now + TimeDelta::days(90));
        assert_eq!(ledger.buckets.len(), 1);
        assert_ne!(ledger.buckets[0].snapshot.source_id, old_source);
    });
}

#[test]
fn hardlinks_corruption_and_foreign_files_are_refused() {
    isolated(
        "hardlinks_corruption_and_foreign_files_are_refused",
        |root| {
            record(root, "log", 10, 2, Some("safe"), true).unwrap();
            let location = state().join("ledger");
            let outside = root.join("external-private-name");
            for name in ["lock", "ledger"] {
                let file = state().join(name);
                let bytes = fs::read(&file).unwrap();
                fs::hard_link(&file, &outside).unwrap();
                let error = record(root, "log", 3, 1, None, true)
                    .unwrap_err()
                    .to_string();
                assert!(!error.contains("private-name") && !error.contains("compact-test-repo"));
                assert!(gain(root, false, true, false, false).is_err());
                assert_eq!(fs::read(&outside).unwrap(), bytes);
                fs::remove_file(&outside).unwrap();
            }
            let db = rusqlite::Connection::open(&location).unwrap();
            db.execute("UPDATE state SET snapshot = zeroblob(length(snapshot))", [])
                .unwrap();
            drop(db);
            let bytes = fs::read(&location).unwrap();
            fs::write(&location, &bytes).unwrap();
            assert!(gain(root, false, true, false, false).is_err());
            assert!(record(root, "log", 3, 1, None, true).is_err());
            assert_eq!(fs::read(&location).unwrap(), bytes);
            fs::write(&location, b"foreign file").unwrap();
            assert!(record(root, "log", 3, 1, None, true).is_err());
            assert_eq!(fs::read(&location).unwrap(), b"foreign file");
        },
    );
}

#[test]
fn lock_precedes_ledger_validation() {
    isolated("lock_precedes_ledger_validation", |root| {
        let directory = state();
        let index = directory.join("ledger");
        let lock = directory.join("lock");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&index, b"orphan").unwrap();
        for create in [false, true] {
            assert!(private::Locked::open(root, create).is_err());
            assert!(!lock.exists());
        }
        fs::write(lock, b"").unwrap();
        fs::rename(&index, directory.join("original")).unwrap();
        fs::create_dir(&index).unwrap();
        for create in [false, true] {
            let guard = private::Locked::open(root, create).unwrap().unwrap();
            assert!(guard.read().is_err());
            drop(guard);
            assert!(Ledger::open(root, create).is_err());
        }
    });
}

#[test]
fn concurrent_process_and_thread_updates() {
    isolated("concurrent_process_and_thread_updates", |root| {
        if let Ok(id) = env::var("KEEL_LEDGER_RACE_ID") {
            assert_eq!(show(root, &id, true, None).unwrap().text(), "distinct");
            thread::scope(|scope| {
                for _ in 0..3 {
                    scope.spawn(|| {
                        record(root, "rg", 10, 2, Some("evidence"), true)
                            .unwrap()
                            .unwrap();
                    });
                }
            });
            return;
        }
        let id = record(root, "rg", 10, 2, Some("distinct"), true)
            .unwrap()
            .unwrap();
        let workers: Vec<_> = (0..5)
            .map(|_| {
                child(root, "concurrent_process_and_thread_updates")
                    .env("KEEL_LEDGER_RACE_ID", &id)
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for worker in workers {
            check_child(worker.wait_with_output().unwrap());
        }
        let totals = &stats(root)["totals"];
        assert_eq!(totals["runs"], 16);
        assert_eq!(totals["recoveredRuns"], 1);
        assert_eq!(totals["inputChars"], 160);
        assert_eq!(Ledger::open(root, false).unwrap().1.entries.len(), 16);
    });
}

#[test]
fn unsafe_locations_are_declined() {
    isolated("unsafe_locations_are_declined", |root| {
        if env::var_os("KEEL_LEDGER_MODE").is_some() {
            assert!(record(root, "log", 12, 6, Some("withheld"), true).is_err());
            return;
        }
        #[cfg(not(target_os = "macos"))]
        for base in [
            PathBuf::from("relative"),
            root.join("subdir"),
            root.join("..").join("escape"),
        ] {
            check_child(
                child(root, "unsafe_locations_are_declined")
                    .env("KEEL_LEDGER_MODE", "unsafe")
                    .env("XDG_STATE_HOME", &base)
                    .env("LOCALAPPDATA", &base)
                    .output()
                    .unwrap(),
            );
        }
        assert!(!root.join("relative").exists() && !root.join("subdir").exists());
        assert!(record(root.parent().unwrap(), "log", 1, 2, None, true).is_err());
        assert!(record(Path::new("."), "log", 1, 2, None, true).is_err());
    });
}

#[test]
fn aliases_are_refused_but_inherited_permissions_work() {
    isolated(
        "aliases_are_refused_but_inherited_permissions_work",
        |root| {
            let private = state();
            fs::create_dir_all(private.parent().unwrap()).unwrap();
            let target = root.parent().unwrap().join("foreign");
            fs::create_dir(&target).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &private).unwrap();
            #[cfg(windows)]
            if std::os::windows::fs::symlink_dir(&target, &private).is_err() {
                assert!(
                    Command::new("cmd")
                        .args(["/D", "/C", "mklink", "/J"])
                        .arg(&private)
                        .arg(&target)
                        .output()
                        .unwrap()
                        .status
                        .success()
                );
            }
            assert!(record(root, "log", 1, 1, None, true).is_err());
            assert!(fs::read_dir(&target).unwrap().next().is_none());
            #[cfg(unix)]
            fs::remove_file(&private).unwrap();
            #[cfg(windows)]
            fs::remove_dir(&private).unwrap();
            fs::create_dir(&private).unwrap();
            let id = record(root, "log", 5, 5, Some("hello"), true)
                .unwrap()
                .unwrap();
            assert_eq!(show(root, &id, true, None).unwrap().text(), "hello");
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let reference = private.join("reference");
                fs::write(&reference, "normal").unwrap();
                let inherited = fs::metadata(reference).unwrap().mode();
                for name in ["ledger", "lock"] {
                    assert_eq!(fs::metadata(private.join(name)).unwrap().mode(), inherited);
                }
            }
        },
    );
}

const DEVICE: &str = "synthetic-private-bearer";

fn configure(root: &Path, listener: &TcpListener, key: &str) {
    fs::create_dir_all(root.join(".keel")).unwrap();
    fs::write(
        root.join(".keel/config.local.yaml"),
        format!(
            "context:\n  url: http://{}\n  key: {key}\n  timeoutMs: 10000\n",
            listener.local_addr().unwrap()
        ),
    )
    .unwrap();
}

fn no_contact(listener: &TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

fn respond(
    listener: &TcpListener,
    key: &str,
    response: impl FnOnce(&Value) -> Option<(u16, String)> + Send + 'static,
) -> thread::JoinHandle<Value> {
    let listener = listener.try_clone().unwrap();
    let expected = format!("Authorization: Bearer {key}");
    thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let timeout = Instant::now() + Duration::from_secs(30);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < timeout =>
                {
                    thread::sleep(Duration::from_millis(2));
                }
                _ => panic!("missing compact usage POST"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            headers.push(line.trim().to_owned());
        }
        assert_eq!(headers[0], "POST /v1/compact/usage HTTP/1.1");
        assert_eq!(
            headers
                .iter()
                .filter(|line| line.eq_ignore_ascii_case(&expected))
                .count(),
            1
        );
        assert!(
            headers
                .iter()
                .any(|line| line.eq_ignore_ascii_case("Content-Type: application/json"))
        );
        assert!(
            !headers
                .join("\n")
                .to_lowercase()
                .contains("content-encoding")
        );
        let size = headers
            .iter()
            .find_map(|line| {
                line.to_lowercase()
                    .strip_prefix("content-length: ")?
                    .parse::<usize>()
                    .ok()
            })
            .unwrap();
        assert!(size < 512);
        let mut bytes = vec![0; size];
        reader.read_exact(&mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        for forbidden in [
            "CANARY",
            "compact-test-repo",
            "http:",
            "synthetic",
            "device",
            "credential",
            "label",
            "outputText",
            "command",
        ] {
            assert!(!text.contains(forbidden));
        }
        let snapshot: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(snapshot.as_object().unwrap().len(), 9);
        assert!(ledger::hex(snapshot["sourceId"].as_str().unwrap(), 32));
        assert!(ledger::hex(snapshot["workspaceKey"].as_str().unwrap(), 64));
        if let Some((status, body)) = response(&snapshot) {
            let location = if status == 302 {
                "Location: http://127.0.0.1:1/forbidden\r\n"
            } else {
                ""
            };
            write!(stream, "HTTP/1.1 {status} Fixture\r\n{location}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        }
        snapshot
    })
}

fn sync_result(root: &Path, dry: bool, success: bool) -> Value {
    let report = gain(root, false, false, true, dry).unwrap();
    assert_eq!(report.check().is_ok(), success);
    let value = serde_json::to_value(&report).unwrap();
    let text = value.to_string();
    for forbidden in [
        "CANARY",
        DEVICE,
        "compact-test-repo",
        "http:",
        "sourceId",
        "workspaceKey",
    ] {
        assert!(!text.contains(forbidden));
    }
    assert_eq!(value["scope"], "current project");
    value["sync"].clone()
}

#[test]
fn automatic_reporting_requires_user_trust_and_respects_global_disable() {
    isolated(
        "automatic_reporting_requires_user_trust_and_respects_global_disable",
        |root| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            configure(root, &listener, DEVICE);
            assert_eq!(stats(root)["autoSyncEnabled"], false);
            let user = paths::home_dir().unwrap().join(".config/keel");
            fs::create_dir_all(&user).unwrap();
            let local = root.join(".keel/config.local.yaml");
            let config = fs::read_to_string(&local).unwrap();
            fs::write(
                user.join("context.yaml"),
                format!("{config}  compactAutoSync: false\n"),
            )
            .unwrap();
            fs::write(&local, "context:\n  compactAutoSync: true\n").unwrap();
            record(root, "rg", 100, 50, None, true).unwrap();
            assert_eq!(stats(root)["autoSyncEnabled"], false);
            assert_eq!(sync_result(root, true, true)["pendingRuns"], 1);
            assert_eq!(fs::read_dir(state()).unwrap().count(), 2);
            no_contact(&listener);
            let reply = respond(&listener, DEVICE, |_| {
                Some((200, r#"{"status":"applied","revision":1}"#.to_owned()))
            });
            assert_eq!(sync_result(root, false, true)["acknowledged"], 1);
            assert_eq!(reply.join().unwrap()["family"], "rg");
        },
    );
}

#[test]
fn dropped_response_restart_replay_and_inflight_updates() {
    isolated(
        "dropped_response_restart_replay_and_inflight_updates",
        |root| {
            if env::var_os("KEEL_LEDGER_REPLAY").is_some() {
                assert_eq!(sync_result(root, false, true)["acknowledged"], 1);
                return;
            }
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            configure(root, &listener, DEVICE);
            assert_eq!(sync_result(root, true, true)["pendingBuckets"], 0);
            assert!(!state().exists());
            let id = record(
                root,
                "cargo-test",
                2804,
                39,
                Some("safe!\nTOKEN=CANARY"),
                true,
            )
            .unwrap()
            .unwrap();
            let before = fs::read(state().join("ledger")).unwrap();
            assert!(!String::from_utf8_lossy(&before).contains("TOKEN=CANARY"));
            assert_eq!(peek(root, &id), b"safe!\nTOKEN=CANARY");
            assert_eq!(sync_result(root, true, true)["pendingBuckets"], 1);
            assert_eq!(fs::read(state().join("ledger")).unwrap(), before);
            assert_eq!(stats(root)["totals"]["runs"], 1);
            no_contact(&listener);
            let dropped = respond(&listener, DEVICE, |_| None);
            assert_eq!(sync_result(root, false, false)["remainingBuckets"], 1);
            let wire = dropped.join().unwrap();
            assert_eq!(
                wire,
                json!({
                    "workspaceKey":context_client::workspace(root).unwrap().1,
                    "sourceId":wire["sourceId"],"day":Utc::now().date_naive().to_string(),
                    "family":"cargo-test","revision":1,"runs":1,"inputChars":2804,
                    "outputChars":39,"recoveredRuns":0
                })
            );
            assert_eq!(fs::read(state().join("ledger")).unwrap(), before);
            let replay = respond(&listener, DEVICE, |_| {
                Some((200, r#"{"status":"unchanged","revision":1}"#.to_owned()))
            });
            check_child(
                child(root, "dropped_response_restart_replay_and_inflight_updates")
                    .env("KEEL_LEDGER_REPLAY", "1")
                    .output()
                    .unwrap(),
            );
            assert_eq!(replay.join().unwrap(), wire);
            assert_eq!(sync_result(root, false, true)["attempted"], 0);
            assert_eq!(
                show(root, &id, true, None).unwrap().text(),
                "safe!\nTOKEN=CANARY"
            );
            show(root, &id, false, None).unwrap();
            no_contact(&listener);
            let current = root.to_path_buf();
            let inflight = respond(&listener, DEVICE, move |_| {
                record(&current, "cargo-test", 20, 28, None, false).unwrap();
                Some((200, r#"{"status":"applied","revision":2}"#.to_owned()))
            });
            let report = sync_result(root, false, true);
            assert_eq!(report["acknowledged"], 1);
            assert_eq!(report["remainingBuckets"], 1);
            let during = inflight.join().unwrap();
            assert_eq!(during["revision"], 2);
            assert_eq!(during["recoveredRuns"], 1);
            let latest = respond(&listener, DEVICE, |_| {
                Some((200, r#"{"status":"applied","revision":3}"#.to_owned()))
            });
            assert_eq!(sync_result(root, false, true)["remainingBuckets"], 0);
            let sent = latest.join().unwrap();
            assert_eq!(sent["sourceId"], wire["sourceId"]);
            assert_eq!(sent["runs"], 2);
            assert_eq!(sent["inputChars"], 2824);
            assert_eq!(sent["outputChars"], 67);
            assert_eq!(sent["recoveredRuns"], 1);
            assert_eq!(sent["revision"], 3);
            no_contact(&listener);
        },
    );
}

#[test]
fn unsupported_rejected_or_corrupt_ack_never_clears_pending() {
    isolated(
        "unsupported_rejected_or_corrupt_ack_never_clears_pending",
        |root| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            configure(root, &listener, DEVICE);
            record(
                root,
                "CANARY-private-command",
                10,
                20,
                Some("CANARY safe"),
                true,
            )
            .unwrap();
            let before = fs::read(state().join("ledger")).unwrap();
            let cases = [
                (404, "CANARY older service"),
                (409, "CANARY conflict"),
                (403, "CANARY rejected"),
                (302, "CANARY redirect"),
                (201, r#"{"status":"applied","revision":1}"#),
                (200, r#"{"status":"stale","revision":3}"#),
                (200, r#"{"status":"applied","revision":2}"#),
                (200, r#"{"status":"unchanged","revision":0}"#),
                (200, r#"{"status":"unknown","revision":1}"#),
                (200, r#"{"status":"applied","revision":"1"}"#),
                (200, r#"{"status":"applied","revision":1,"CANARY":"value"}"#),
                (200, r#"{"status":"applied","revision":1,"revision":1}"#),
                (200, "CANARY invalid JSON"),
            ];
            for (status, body) in cases {
                let request = respond(&listener, DEVICE, move |_| Some((status, body.to_owned())));
                let failed = sync_result(root, false, false);
                assert_eq!(failed["remainingBuckets"], 1);
                assert_eq!(failed["rejected"].as_array().unwrap().len(), 1);
                let sent = request.join().unwrap();
                assert_eq!(sent["family"], "generic");
                assert_eq!(sent["revision"], 1);
                assert_eq!(fs::read(state().join("ledger")).unwrap(), before);
            }
            no_contact(&listener);
        },
    );
}

#[test]
fn unavailable_config_rotation_and_workspace_isolation() {
    isolated(
        "unavailable_config_rotation_and_workspace_isolation",
        |root| {
            let first = TcpListener::bind("127.0.0.1:0").unwrap();
            let second = TcpListener::bind("127.0.0.1:0").unwrap();
            record(root, "pytest", 100, 50, None, false).unwrap();
            assert_eq!(sync_result(root, false, false)["configured"], false);
            configure(root, &first, DEVICE);
            assert_eq!(sync_result(root, false, true)["localOnlyBuckets"], 1);
            record(root, "pytest", 10, 5, None, false).unwrap();
            let other = root.parent().unwrap().join("other");
            fs::create_dir_all(other.join(".git")).unwrap();
            configure(&other, &first, DEVICE);
            record(&other, "pytest", 1000, 500, None, false).unwrap();
            let config = root.join(".keel/config.local.yaml");
            fs::write(&config, "context:\n  enabled: false\n").unwrap();
            assert_eq!(
                sync_result(root, false, false)["otherDestinationBuckets"],
                1
            );
            fs::write(&config, "context: CANARY-invalid").unwrap();
            assert_eq!(sync_result(root, false, false)["configured"], false);
            assert_eq!(stats(root)["totals"]["runs"], 2);
            configure(root, &second, DEVICE);
            assert_eq!(sync_result(root, false, true)["otherDestinationBuckets"], 1);
            configure(root, &first, "second-key");
            assert_eq!(sync_result(root, false, true)["otherDestinationBuckets"], 1);
            no_contact(&first);
            no_contact(&second);
            record(root, "pytest", 777, 77, None, true).unwrap();
            let changed = respond(&first, "second-key", |_| {
                Some((200, r#"{"status":"applied","revision":1}"#.to_owned()))
            });
            assert_eq!(sync_result(root, false, true)["acknowledged"], 1);
            let changed = changed.join().unwrap();
            assert_eq!(changed["inputChars"], 777);
            configure(root, &first, DEVICE);
            let original = respond(&first, DEVICE, |_| {
                Some((200, r#"{"status":"applied","revision":1}"#.to_owned()))
            });
            assert_eq!(sync_result(root, false, true)["acknowledged"], 1);
            let original = original.join().unwrap();
            assert_ne!(original["sourceId"], changed["sourceId"]);
            assert_eq!(original["inputChars"], 10);
            assert_eq!(sync_result(&other, true, true)["pendingBuckets"], 1);
            assert_eq!(sync_result(root, true, true)["pendingBuckets"], 0);
            let bytes = metadata_text(root);
            assert!(
                !bytes.contains(DEVICE)
                    && !bytes.contains("second-key")
                    && !bytes.contains("127.0.0.1")
            );
            no_contact(&first);
            no_contact(&second);
        },
    );
}

#[test]
fn batch_cap_and_window_are_enforced() {
    isolated("batch_cap_and_window_are_enforced", |root| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        configure(root, &listener, DEVICE);
        let (lock, mut ledger) = Ledger::open(root, true).unwrap();
        let project = Project::open(root).unwrap();
        let destination = context_client::usage::destination(root);
        let now = Utc::now();
        for ago in [-1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 89, 90] {
            ledger
                .record(
                    Run {
                        workspace: &project.key,
                        destination: destination.clone(),
                        family: "cargo-build",
                        input_chars: 10,
                        output_chars: 2,
                        transcript: None,
                    },
                    now - TimeDelta::days(ago),
                )
                .unwrap();
        }
        ledger.save(&lock).unwrap();
        drop(lock);
        let preview = sync_result(root, true, true);
        assert_eq!(preview["pendingBuckets"], 16);
        assert_eq!(preview["outsideWindowBuckets"], 2);
        assert_eq!(preview["pendingInputChars"], 160);
        record(root, "json", 24, 38, None, false).unwrap();
        assert_eq!(sync_result(root, true, true)["pendingBuckets"], 17);
        no_contact(&listener);
        let replies: Vec<_> = (0..16)
            .map(|_| {
                respond(&listener, DEVICE, |_| {
                    Some((200, r#"{"status":"applied","revision":1}"#.to_owned()))
                })
            })
            .collect();
        let report = sync_result(root, false, true);
        assert_eq!(report["attempted"], 16);
        assert_eq!(report["remainingBuckets"], 1);
        for reply in replies {
            assert_eq!(reply.join().unwrap()["family"], "cargo-build");
        }
        no_contact(&listener);
    });
}

#[test]
fn reject_inherited_key_for_local_destination_and_tampered_counts() {
    isolated(
        "reject_inherited_key_for_local_destination_and_tampered_counts",
        |root| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let user = paths::home_dir().unwrap().join(".config/keel");
            fs::create_dir_all(&user).unwrap();
            fs::write(
                user.join("context.yaml"),
                format!("context:\n  key: {DEVICE}\n"),
            )
            .unwrap();
            fs::create_dir_all(root.join(".keel")).unwrap();
            let local = root.join(".keel/config.local.yaml");
            fs::write(
                &local,
                format!(
                    "context:\n  url: http://{}\n",
                    listener.local_addr().unwrap()
                ),
            )
            .unwrap();
            assert_eq!(sync_result(root, false, false)["configured"], false);
            fs::write(
                &local,
                "context:\n  url: http://example.invalid\n  key: synthetic\n",
            )
            .unwrap();
            assert!(context_client::usage::destination(root).is_none());
            configure(root, &listener, DEVICE);
            assert!(record(root, "node-test", 9_007_199_254_740_992, 1, None, true).is_err());
            assert_eq!(stats(root)["totals"]["runs"], 0);
            record(root, "node-test", 3, 1, None, true).unwrap();
            let (locked, mut ledger) = Ledger::open(root, false).unwrap();
            let sent = ledger.buckets[0].snapshot.clone();
            ledger.buckets[0].snapshot.input_chars += 1;
            assert!(!ledger.buckets[0].snapshot.includes(&sent));
            ledger.buckets[0].snapshot.recovered_runs = 2;
            assert!(ledger.save(&locked).is_err());
            ledger.buckets[0].snapshot = sent;
            ledger.buckets[0].snapshot.family = "CANARY-unknown".to_owned();
            assert!(ledger.save(&locked).is_err());
            drop(locked);
            assert_eq!(sync_result(root, true, true)["pendingInputChars"], 3);
            no_contact(&listener);
        },
    );
}

#[test]
fn sqlite_migrates_checked_payloads_and_inline_entries_atomically() {
    isolated(
        "sqlite_migrates_checked_payloads_and_inline_entries_atomically",
        |root| {
            let project = Project::open(root).unwrap();
            let now = Utc::now();
            let mut ledger = Ledger::default();
            let text = "queue processed\r\n".repeat(8000);
            let id = private::opaque_id().unwrap();
            let payload = ledger::Payload {
                bytes: text.len() as u64,
                sha256: crate::context_client::hash(text.as_bytes()),
            };
            for _ in 0..2 {
                ledger
                    .record(
                        Run {
                            workspace: &project.key,
                            destination: None,
                            family: "log",
                            input_chars: 10,
                            output_chars: 2,
                            transcript: Some((private::opaque_id().unwrap(), payload.clone())),
                        },
                        now,
                    )
                    .unwrap();
            }
            ledger.entries[0].id = id.clone();
            let old = &mut ledger.entries[1];
            let inline_id = old.id.clone();
            old.payload = None;
            old.text = "older evidence".to_owned();
            old.partial = true;
            old.redacted = true;
            fs::create_dir_all(state()).unwrap();
            fs::write(state().join("lock"), []).unwrap();
            let path = state().join("ledger");
            let original = ledger.encode().unwrap();
            fs::write(&path, &original).unwrap();
            let file = state().join(format!("output-{id}.txt"));
            fs::write(&file, "x".repeat(text.len())).unwrap();
            assert!(record(root, "log", 5, 2, Some("new"), true).is_err());
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(fs::metadata(&file).unwrap().len(), payload.bytes);
            fs::write(&file, &text).unwrap();
            assert_eq!(list(root).unwrap().len(), 2);
            assert_eq!(fs::read(&path).unwrap(), original);
            record(root, "log", 5, 2, Some("new"), true)
                .unwrap()
                .unwrap();
            assert!(!file.exists());
            let db = rusqlite::Connection::open(&path).unwrap();
            assert_eq!(
                db.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                1
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM outputs", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                3
            );
            let size: i64 = db
                .query_row("SELECT length(zlib) FROM outputs WHERE id=?1", [&id], |r| {
                    r.get(0)
                })
                .unwrap();
            assert!(size < (text.len() / 10) as i64);
            drop(db);
            assert_eq!(show(root, &id[..8], true, None).unwrap().text(), text);
            let recovered = show(root, &inline_id, true, None).unwrap();
            assert!(recovered.partial && recovered.redacted);
            assert_eq!(recovered.text(), "older evidence");
            assert_eq!(stats(root)["totals"]["runs"], 3);
            assert_eq!(stats(root)["totals"]["recoveredRuns"], 2);
        },
    );
}
