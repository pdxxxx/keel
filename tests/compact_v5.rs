use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

#[path = "support/compact_temp.rs"]
mod compact_temp;

fn keel(dir: &Path) -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_keel"));
    let home = dir.parent().unwrap().join("home");
    fs::create_dir_all(&home).unwrap();
    cli.current_dir(dir)
        .env("KEEL_CEILING_DIRS", dir.parent().unwrap())
        .env("KEEL_COMPACT_AUTO_SYNC", "off")
        .envs(
            [
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "LOCALAPPDATA",
                "XDG_STATE_HOME",
                "XDG_CACHE_HOME",
                "XDG_CONFIG_HOME",
            ]
            .map(|name| (name, &home)),
        );
    for key in [
        "KEEL_COMPACT_PROFILE",
        "KEEL_COMPACT_CONFIG",
        "KEEL_COMPACT_STORAGE",
        "KEEL_COMPACT_MAX_CACHE_MB",
        "KEEL_CONTEXT_CONFIG",
        "KEEL_CONTEXT_URL",
        "KEEL_CONTEXT_KEY",
    ] {
        cli.env_remove(key);
    }
    cli
}

fn feed(cli: &mut Command, input: &[u8]) -> Output {
    let mut child = cli
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(input).unwrap());
        child.wait_with_output().unwrap()
    })
}

fn read(dir: &Path, args: &[&str]) -> Vec<u8> {
    let result = keel(dir).args(args).output().unwrap();
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{args:?} {result:?}"
    );
    result.stdout
}

fn metadata(dir: &Path, args: &[&str]) -> Value {
    serde_json::from_slice(&read(dir, &[&["--json"], args].concat())).unwrap()
}

#[test]
fn rewrite_is_offline_and_works_outside_a_repository() {
    let temp = compact_temp::tempdir();
    let dir = temp.path().join("unmarked");
    fs::create_dir(&dir).unwrap();
    assert_eq!(
        read(&dir, &["--version"]),
        concat!("keel ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
    assert_eq!(
        read(&dir, &["rewrite", "cargo", "test", "--locked"]),
        b"keel run --compact -- cargo test --locked\n"
    );
    let result = feed(
        keel(&dir).args(["rewrite", "--stdin"]),
        b"cd web && NODE_ENV=test npm test && git diff\r\n",
    );
    assert!(result.status.success() && result.stderr.is_empty());
    assert_eq!(result.stdout,b"cd web && NODE_ENV=test keel run --compact -- npm test && keel run --compact -- git diff\n");
    for (input, outcome, command) in [
        (
            "CI=1 cargo test",
            "rewritten",
            Some("CI=1 keel run --compact -- cargo test"),
        ),
        ("git status --porcelain", "passthrough", None),
        ("cd web && git reset --hard", "denied", None),
    ] {
        assert_eq!(
            metadata(&dir, &["rewrite", input]),
            json!({"outcome":outcome,"command":command})
        );
        if command.is_none() {
            assert!(read(&dir, &["rewrite", input]).is_empty());
        }
    }
    for input in [b"git status\xff".as_slice(), &vec![b'x'; 65537]] {
        let result = feed(keel(&dir).args(["rewrite", "--stdin"]), input);
        assert!(result.status.success() && result.stdout.is_empty() && result.stderr.is_empty());
    }
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::create_dir(dir.join(".git")).unwrap();
    fs::create_dir(dir.join(".keel")).unwrap();
    fs::write(
        dir.join(".keel/compact.toml"),
        "passthrough_commands=['cargo']",
    )
    .unwrap();
    assert_eq!(
        read(&dir, &["rewrite", "cargo", "test"]),
        b"keel run --compact -- cargo test\n"
    );
}

fn footer(stderr: &[u8], prefix: &str, reason: &str) -> String {
    let text = std::str::from_utf8(stderr).unwrap();
    let id = text
        .strip_prefix(&format!(
            "{prefix}[keel: {reason} | full: keel output show "
        ))
        .and_then(|s| s.strip_suffix("]\n"))
        .unwrap_or_else(|| panic!("{text:?}"));
    assert_eq!(id.len(), 8);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    id.to_owned()
}

// A synthetic git executable checks literal argv and emits independently
// controlled pipes and exit codes. Never contact a remote or invoke real Git.
#[test]
fn compact_filters_both_pipes_after_exit_and_recovers_the_unmodified_transcript() {
    let temp = compact_temp::tempdir();
    let dir = temp.path().join("repo");
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::create_dir(dir.join(".keel")).unwrap();
    let config = dir.join(".keel/compact.toml");
    let program = format!("./git{}", std::env::consts::EXE_SUFFIX);
    fs::write(dir.join("child.rs"),r#"
        use std::{env, fs, io::{self, Write}};
        fn main() {
            assert_eq!(env::args().nth(1).unwrap(), "push");
            fs::OpenOptions::new().create(true).append(true).open("calls").unwrap().write_all(b"x").unwrap();
            io::stdout().write_all(&fs::read("out").unwrap()).unwrap();
            io::stdout().flush().unwrap();
            io::stderr().write_all(&fs::read("err").unwrap()).unwrap();
            std::process::exit(env::var("CODE").unwrap().parse().unwrap());
        }
    "#).unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(&dir)
            .args(["child.rs", "-o", &program])
            .status()
            .unwrap()
            .success()
    );
    let run = |mode: &str, code: i32, out: &str, err: &str| {
        fs::write(dir.join("out"), out).unwrap();
        fs::write(dir.join("err"), err).unwrap();
        let result = keel(&dir)
            .args(["run", "--compact", "--", &program, "push", mode])
            .env("CODE", code.to_string())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        result
    };
    let noise = "Counting objects: 50% (10/20)\r\n".repeat(5000);
    let out = format!("{noise}EXECUTED fixture 🦀\n");
    let err = format!("{noise}warning: keep me\n");
    let result = run("custom", 1, &out, &err);
    assert_eq!(result.stdout, "EXECUTED fixture 🦀\n".as_bytes());
    let id = footer(&result.stderr, "warning: keep me\n", "10000 lines omitted");
    let raw = format!("{out}{err}");
    let totals = &metadata(&dir, &["gain", "--project"])["totals"];
    assert_eq!(totals["inputChars"], raw.chars().count());
    assert_eq!(
        totals["outputChars"],
        "EXECUTED fixture 🦀\nwarning: keep me\n".chars().count()
    );
    assert!(read(&dir, &["output", "show", &id, "--full"]) == raw.as_bytes());
    let failed = run("origin", 17, "", "fatal: fixture");
    let id = footer(&failed.stderr, "fatal: fixture\n", "command failed");
    assert_eq!(read(&dir, &["output", "show", &id]), b"fatal: fixture");
    let progress = "Counting objects: 100% (20/20)\n".repeat(100);
    for code in [0, 23] {
        let result = run("origin", code, "", &format!("{progress}branch updated\n"));
        let expected = if code == 0 {
            "ok: branch updated\n"
        } else {
            "branch updated\n"
        };
        footer(&result.stderr, expected, "100 lines omitted");
        assert!(result.stdout.is_empty());
    }
    let success = run("origin", 0, "unchanged\n", "");
    assert_eq!(success.stdout, b"unchanged\n");
    assert!(success.stderr.is_empty());
    fs::write(&config, "footer=false").unwrap();
    footer(
        &run("origin", 9, "example\n", "").stderr,
        "",
        "command failed",
    );
    assert_eq!(fs::read(dir.join("calls")).unwrap(), b"xxxxxx");
}

#[test]
fn obsolete_configuration_cannot_change_the_builtin_policy() {
    let temp = compact_temp::tempdir();
    let dir = temp.path().join("repo");
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::create_dir(dir.join(".keel")).unwrap();
    let config = dir.join(".keel/compact.toml");
    fs::write(&config, "profile='full'\nmax_cache_mb=0\nfooter=false\n").unwrap();
    let raw = "ordinary line\n".repeat(200);
    for value in ["safe", "balanced", "aggressive", "full", "invalid"] {
        let result = feed(
            keel(&dir)
                .args(["compact", "--format", "log"])
                .env("KEEL_COMPACT_PROFILE", value)
                .env("KEEL_COMPACT_CONFIG", &config)
                .env("KEEL_COMPACT_MAX_CACHE_MB", "0")
                .env("KEEL_COMPACT_STORAGE", "off"),
            raw.as_bytes(),
        );
        assert!(result.status.success());
        assert_eq!(result.stdout, "ordinary line ×200\n".as_bytes());
        let id = footer(&result.stderr, "", "199 lines omitted");
        assert_eq!(
            read(&dir, &["output", "show", &id, "--full"]),
            raw.as_bytes()
        );
    }
}
