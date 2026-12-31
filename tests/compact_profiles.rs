use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[path = "support/compact_temp.rs"]
mod compact_temp;

const PROFILES: [&str; 5] = ["safe", "balanced", "aggressive", "full", "unknown"];

struct Fixture {
    temporary: tempfile::TempDir,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = compact_temp::tempdir();
        let project = temporary.path().join("project");
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::create_dir(temporary.path().join("home")).unwrap();
        Self { temporary, project }
    }

    fn command(&self, profile: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command.env_clear().current_dir(&self.project);
        for name in ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let home = self.temporary.path().join("home");
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "XDG_DATA_HOME",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
        ] {
            command.env(name, &home);
        }
        command
            .env("KEEL_CEILING_DIRS", self.temporary.path())
            .env("KEEL_COMPACT_STORAGE", "off")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("GIT_CONFIG_GLOBAL", home.join("global"))
            .env("GIT_CONFIG_SYSTEM", home.join("system"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("CARGO_NET_OFFLINE", "true");
        if profile != "unset" {
            command.env("KEEL_COMPACT_PROFILE", profile);
        }
        command
    }

    fn filter(&self, profile: &str, format: &str, storage: &str, input: &[u8]) -> Vec<u8> {
        let mut child = self
            .command(profile)
            .env("KEEL_COMPACT_STORAGE", storage)
            .args(["compact", "--format", format])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let output = std::thread::scope(|scope| {
            scope.spawn(move || stdin.write_all(input).unwrap());
            child.wait_with_output().unwrap()
        });
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        assert!(output.stdout.len() <= input.len());
        output.stdout
    }

    fn display(&self, profile: &str, format: &str, input: &str) -> String {
        let bytes = self.filter(profile, format, "off", input.as_bytes());
        let display = String::from_utf8(bytes).unwrap();
        assert!(display.chars().count() <= input.chars().count());
        display
    }

    fn json(&self, profile: &str, args: &[&str]) -> Value {
        let mut command = self.command(profile);
        if matches!(args[0], "gain" | "output") {
            command.env("KEEL_COMPACT_STORAGE", "full");
        }
        let output = command.arg("--json").args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn numbered() -> String {
    (101..=140)
        .map(|number| format!("{number}:08:    render_entry(模块, 🦀);  \r\n"))
        .collect()
}

fn context(path: &str) -> String {
    (1..=10)
        .map(|group| {
            let number = group * 10;
            format!(
                "{path}-{number}-before {group}\n{path}:{}:17:hit {group}\n{path}-{}-after {group}\n",
                number + 1,
                number + 2
            )
        })
        .collect::<Vec<_>>()
        .join("--\n")
}

fn patch() -> String {
    (0..8)
        .map(|index| {
            let path = format!("src/engine/compact/structured/search/模块-{index}.rs");
            format!(
                "diff --git a/{path} b/{path}\nold mode 100644\nnew mode 100755\nindex 1234567..7654321\n--- a/{path}\n+++ b/{path}\n@@ -10,2 +10,2 @@ fn render_{index}()\n keep {index}\n--- old {index}\n\\ No newline at end of file\n+++ new {index}\n\\ No newline at end of file\n"
            )
        })
        .collect()
}

#[test]
fn defaults_invalid_settings_and_explicit_summaries() {
    let fixture = Fixture::new();
    let input = (0..100)
        .map(|index| format!("test cases::name_{index} ... ok\n"))
        .collect::<String>();
    let compact = fixture.display("balanced", "cargo-test", &input);
    assert!(compact.contains("100 routine lines omitted"));
    assert_eq!(
        fixture.display("unset", "cargo-test", &input),
        fixture.display("compact", "cargo-test", &input)
    );
    assert_eq!(fixture.display("aggressive", "cargo-test", &input), compact);
    for profile in ["full", "safe", "", "unknown", "Aggressive", "balanced "] {
        assert_eq!(fixture.display(profile, "cargo-test", &input), input);
    }
    let machine = format!("[{}0]\r\n", "{\"item\":\"synthetic\"},".repeat(80));
    let summary = fixture.display("balanced", "json", &machine);
    assert!(summary.contains("array entries omitted"));
    for profile in PROFILES {
        assert_eq!(
            fixture.display(profile, "json", &machine),
            if profile == "full" {
                &machine
            } else {
                &summary
            }
            .as_str()
        );
        assert_eq!(fixture.display(profile, "rg", &machine), machine);
        for bytes in [&b"\xff\n"[..], b"a\0b", b"\x1b[2J\rprogress\n"] {
            assert_eq!(fixture.filter(profile, "log", "off", bytes), bytes);
        }
    }
    let repeated = "working on a synthetic job\n".repeat(80);
    let safe = fixture.display("safe", "log", &repeated);
    assert!(safe.contains("80 times total"));
    assert_eq!(fixture.display("unknown", "log", &repeated), safe);
    assert_eq!(fixture.display("full", "log", &repeated), repeated);
}

#[test]
fn numbered_bodies_keep_all_locations_or_an_explicit_exact_span() {
    let fixture = Fixture::new();
    let input = numbered();
    let text = "    render_entry(模块, 🦀);  ";
    let balanced = fixture.display("balanced", "rg", &input);
    assert_eq!(
        fixture.display("unset", "rg", &input),
        fixture.display("compact", "rg", &input)
    );
    assert_eq!(fixture.display("safe", "rg", &input), input);
    assert_eq!(fixture.display("unknown", "rg", &input), input);
    assert_eq!(fixture.display("full", "rg", &input), input);
    let header = "[rg next 38: = repeats previous text]\r\n";
    assert!(balanced.contains(header));
    assert_eq!(
        balanced
            .replace(header, "")
            .replace(":=\r\n", &format!(":{text}\r\n")),
        input
    );
    let aggressive = fixture.display("aggressive", "rg", &input);
    let marker = "[rg 102..139:08: repeat previous text, inclusive]\r\n";
    let middle = (102..=139)
        .map(|number| format!("{number}:08:{text}\r\n"))
        .collect::<String>();
    assert!(aggressive.contains(marker));
    assert_eq!(aggressive.replace(marker, &middle), input);
    assert!(aggressive.len() < balanced.len() && balanced.len() < input.len());
    let irregular = (1..=40)
        .map(|number| format!("{:04}:{number}:same body in each record\n", number * 2))
        .collect::<String>();
    let display = fixture.display("aggressive", "rg", &irregular);
    assert!(display.contains("[rg next 38:"));
    for number in 1..=40 {
        assert!(display.contains(&format!("{:04}:{number}:", number * 2)));
    }
}

#[test]
fn mixed_numbered_hits_and_context_preserve_indentation_columns_and_last_line() {
    let fixture = Fixture::new();
    let input = (1..=30)
        .map(|index| {
            let location = if index % 2 == 0 {
                format!("{index}:08:")
            } else {
                format!("{index}-")
            };
            format!("{location}        handler.render(数据_{index});  ")
        })
        .collect::<Vec<_>>()
        .join("\n");
    for (profile, marker, prefix) in [
        ("balanced", "[rg next 28: ^ = 8 spaces]\n", "        "),
        (
            "aggressive",
            "[rg next 28: ^ expands to \"        handler.render(\"]\n",
            "        handler.render(",
        ),
    ] {
        let display = fixture.display(profile, "rg", &input);
        assert!(display.contains(marker), "{display}");
        assert_eq!(display.replace(marker, "").replace('^', prefix), input);
        assert!(!display.ends_with('\n'));
    }
}

#[test]
fn separated_windows_reconstruct_with_only_the_last_full_path() {
    let fixture = Fixture::new();
    let path = r"C:\synthetic space\模块-12.rs";
    let input = context(path);
    let safe = fixture.display("safe", "rg", &input);
    assert!(safe.len() < input.len());
    assert_eq!(fixture.display("unknown", "rg", &input), safe);
    for profile in ["balanced", "aggressive"] {
        let display = fixture.display(profile, "rg", &input);
        assert!(display.len() < safe.len());
        assert_eq!(display.matches(path).count(), 2);
        assert_eq!(display.lines().filter(|line| *line == "--").count(), 9);
        let mut expanded = String::new();
        for row in display.split_inclusive('\n').skip(1) {
            if row.starts_with(':') || (row.starts_with('-') && row != "--\n") {
                expanded.push_str(path);
            }
            expanded.push_str(row);
        }
        assert_eq!(expanded, input);
    }
}

#[test]
fn protects_diagnostics_separators_ambiguous_paths_and_marker_collisions() {
    let fixture = Fixture::new();
    let path = "src/shared/very-long-directory/path.rs";
    let diagnostics = [
        "warning: repeated",
        "error: failed",
        "WARN",
        "SKIP target",
        "EXECUTED test",
        "command exited with code 9",
        "警告：异常",
    ]
    .iter()
    .map(|text| format!("{path}:13:08:{text}\n").repeat(15))
    .collect::<String>();
    let boundary = format!("{path}-14-code:20:ambiguous\n--\nrg: error opening file\n");
    let tail = format!("{path}:1000:2:final");
    let input = format!("{}{diagnostics}{boundary}{tail}", context(path));
    for profile in PROFILES {
        let display = fixture.display(profile, "rg", &input);
        assert!(display.ends_with(&format!("{diagnostics}{boundary}{tail}")));
        for collision in [
            "[rg next 5: = repeats previous text]",
            "-123-invalid",
            ":45:raw",
        ] {
            let raw = format!("{input}\n{collision}\n");
            assert_eq!(fixture.display(profile, "rg", &raw), raw);
        }
        let exit = "[command exited with code 43]\n".repeat(20);
        assert_eq!(fixture.display(profile, "log", &exit), exit);
    }
    for raw in [
        "a/path.rs:1:one line\n".to_owned(),
        "123-45-context\n123:17:hit\n123-46-more\n".to_owned(),
        "0:0:repeated invalid location\n".repeat(20),
        "18888888888888888888888:overflow location\n".repeat(20),
        "1:2:short\n2:2:short\n".to_owned(),
    ] {
        assert_eq!(fixture.display("aggressive", "rg", &raw), raw);
    }
}

fn check_source_hits(prefix: &str, input_chars: usize, expected_chars: usize) {
    let fixture = Fixture::new();
    let path = "src/shared/very-long-directory/planner.rs";
    let input = (1..=22)
        .map(|number| format!("{path}:{number}:{prefix}{number};\n"))
        .collect::<String>();
    let expected = format!(
        "[rg :N: -N- = same path]\n{path}{}",
        input.replace(path, "")
    );
    assert_eq!(input.chars().count(), input_chars);
    assert_eq!(expected.chars().count(), expected_chars);
    for profile in ["balanced", "safe", "aggressive", "unknown", "full"] {
        let display = fixture.display(profile, "rg", &input);
        println!(
            "search source {profile} chars {input_chars} {} bytes {} {}",
            display.chars().count(),
            input.len(),
            display.len()
        );
        if profile == "full" {
            assert_eq!(display, input);
        } else {
            assert_eq!(display.chars().count(), expected_chars);
            assert_eq!(display, expected);
        }
    }
}

#[test]
fn search_source_assert_and_timeout_keep_every_body_while_sharing_paths() {
    check_source_hits("    assert!(error.is_some()); let timeout = ", 2028, 1192);
}

#[test]
fn search_source_http_numbers_keep_every_body_while_sharing_paths() {
    check_source_hits("    let status = 404; let key = ", 1764, 928);
}

#[test]
fn search_source_status_codes_and_identifiers_in_paths_context_and_columns() {
    let fixture = Fixture::new();
    for path in [
        "src/error/timeout/404/skip/planner.rs",
        r"C:\workspace\警告\assert\exit\warning.rs",
        "error/shared/very-long-directory/failed.rs",
    ] {
        let context = "    assert!(error.is_some());  ";
        let hit = "\tlet response = 503; // 错误 🦀";
        let input = format!(
            "{path}-001-{context}\r\n{path}-002-{context}\r\n{path}:003:0008:{hit}\n{path}:004:09:{hit}\r\n{path}-005-    return Err(error);\n{path}:006:8:    log::warn!(\"SKIP test\");"
        );
        let expected = format!(
            "[rg :N: -N- = same path]\r\n{path}-001-{context}\r\n-002-{context}\r\n{path}:003:0008:{hit}\n:004:09:{hit}\r\n-005-    return Err(error);\n:006:8:    log::warn!(\"SKIP test\");"
        );
        for profile in ["safe", "balanced", "aggressive"] {
            assert_eq!(fixture.display(profile, "rg", &input), expected);
        }
    }
}

#[test]
fn search_source_mixed_text_shares_only_the_validated_path() {
    let fixture = Fixture::new();
    let path = "docs/operator-guide/timeout/404/error.md";
    let bodies = [
        "| timeout | 503 | see error handling |",
        r#"    "warning: request timeout; exit code 1""#,
        "    response: {status: 404, message: 'error'}",
        "    allowed: [SKIP, EXECUTED]",
        "An error at startup can mean a stale timeout.",
        "Set the retry timeout to 500 milliseconds.",
        "若出现错误，重试前可更改超时时间。",
        "      .filter(|entry| entry.status() == 404)",
        "    (result, error) = await worker.execute()",
        "    $message = $state['error'] ?? 'warning';",
        "        SELECT name FROM jobs WHERE status = 503;",
        "      <span>{error?.message ?? 'timeout'}</span>",
        "    Error::new(kind, message)",
        "    assert!(error.is_some());",
        "    timeout.is_some() && ctx.error == null",
        "    404 => retry,",
        r#"    let summary = "9 passed in 4s";"#,
        r#"    module.report("3 failed in 7s");"#,
        r#"    suite::record("2 skipped in 5s");"#,
        "    pending = state.ready();",
        "    timeout: config.value(),",
        "    blocked: state.is_blocked(),",
        "    retry_delay: 500,",
    ];
    let mut input = format!("{path}:1:07:first\n");
    let mut expected = format!("[rg :N: -N- = same path]\n{input}");
    for (index, body) in bodies.iter().enumerate() {
        for (start, end) in [(":", ":0008:"), ("-", "-")] {
            let record = format!("{start}{:04}{end}{body}  \r\n", index + 2);
            input.push_str(path);
            input.push_str(&record);
            expected.push_str(&record);
        }
    }
    for profile in ["safe", "balanced", "aggressive"] {
        let display = fixture.display(profile, "rg", &input);
        println!(
            "search mixed {profile} chars {} {} bytes {} {}",
            input.chars().count(),
            display.chars().count(),
            input.len(),
            display.len()
        );
        assert_eq!(display, expected);
    }
}

#[test]
fn search_source_actual_diagnostics_interrupt_path_and_text_sharing() {
    let fixture = Fixture::new();
    let path = "src/very-long-directory/planner.rs";
    let mut input = String::new();
    let mut expected = String::from("[rg :N: -N- = same path]\n");
    for text in [
        "    warning: let status = 404;",
        "error[E0308]: assert!(error.is_some());",
        "[WARN] retry timeout = 30",
        "SKIP target: let key = 2;",
        "EXECUTED checks: 12 (offline)",
        "process exited with code 42 (failed)",
        "[command exited with code 9]",
        "exit status: 23",
        "GET /health 503",
        "警告：错误 (代码 404)",
        "HTTP/1.1 404 Not Found",
        "status=502 upstream unavailable",
        "2026-12-31T11:12:13.100Z service ERROR timeout",
        "2026-12-31T11:12:13.100Z service online",
        "12:34:56 ERROR disk unavailable",
        "[INFO] connected",
        "[worker-1] warning: timeout 10s",
        "level=error msg=retry",
        "ts=17 level=warn msg=timeout",
        "service.exe exited with status 2",
        "command 'test' exited with status 2",
        "503 Service Unavailable",
        "runner: SKIP because missing dependency",
        "runner: EXECUTED cases",
        "test result: ok. 9 passed; 0 failed",
        "9 passed in 4s",
        "7 failed in 3s (after retry)",
        "2 skipped in 5s",
        "Finished 2 tests in 1s",
        "tests: 7 passed in 4s",
        "timeout: network unavailable",
        "pending = 2",
        "cargo:warning=retry timeout",
        "执行失败，进程退出，代码 9",
        "跳过：缺少依赖项",
    ] {
        let diagnostic = format!("{path}:3:12:{text}\n{path}-4-{text}\n");
        input.push_str(&format!("{path}:1:normal\n{path}:2:next\n{diagnostic}"));
        expected.push_str(&format!("{path}:1:normal\n:2:next\n{diagnostic}"));
    }
    for profile in ["safe", "balanced", "aggressive"] {
        assert_eq!(fixture.display(profile, "rg", &input), expected);
    }
}

#[test]
fn search_source_bare_log_records_keep_every_number_and_message() {
    let fixture = Fixture::new();
    let mut input = String::new();
    for message in [
        "[INFO] service online",
        "2026-12-31T11:12:13Z scheduler ready",
        "HTTP/1.1 200 OK",
        "GET /health 200",
        "warning: timeout",
        "error: operation failed",
        "SKIP because missing dependency",
        "EXECUTED checks",
        "process exited with code 0",
        "9 passed in 4s",
    ] {
        for number in 1..=24 {
            input.push_str(&format!("{number}:08:{message}\n"));
        }
    }
    for profile in ["balanced", "aggressive"] {
        assert_eq!(fixture.display(profile, "rg", &input), input);
    }
}

#[test]
fn search_source_distinct_bare_assignments_expand_to_exact_rows() {
    let fixture = Fixture::new();
    let prefix = "let current_entry = ";
    let input = (1..=22)
        .map(|number| format!("{number:04}:08:{prefix}模块_{number}();  "))
        .collect::<Vec<_>>()
        .join("\r\n");
    let marker = format!("[rg next 20: ^ expands to {prefix:?}]\r\n");
    for profile in ["balanced", "aggressive"] {
        let display = fixture.display(profile, "rg", &input);
        println!(
            "search bare {profile} chars {} {} bytes {} {}",
            input.chars().count(),
            display.chars().count(),
            input.len(),
            display.len()
        );
        assert!(display.len() < input.len());
        assert!(display.chars().count() < input.chars().count());
        assert!(display.contains(&marker));
        assert_eq!(display.replace(&marker, "").replace('^', prefix), input);
    }
    assert_eq!(fixture.display("safe", "rg", &input), input);
    let unprofitable = input.lines().take(3).collect::<Vec<_>>().join("\n");
    assert_eq!(
        fixture.display("balanced", "rg", &unprofitable),
        unprofitable
    );
}

#[test]
fn patch_headers_reconstruct_in_order_with_exact_metadata_and_changes() {
    let fixture = Fixture::new();
    let input = patch();
    for profile in ["safe", "full", "unknown"] {
        assert_eq!(fixture.display(profile, "git-diff", &input), input);
    }
    for profile in ["balanced", "aggressive"] {
        let display = fixture.display(profile, "git-diff", &input);
        assert!(display.starts_with("[compact diff: not a patch, a=b file headers]\n"));
        assert_eq!(display.matches("[a=b] ").count(), 8);
        let mut expanded = String::new();
        let mut path = "";
        for row in display.lines().skip(1) {
            if let Some(file) = row.strip_prefix("[a=b] ") {
                path = file;
                expanded.push_str(&format!("diff --git a/{path} b/{path}\n"));
                continue;
            }
            if row.starts_with("@@ ") {
                expanded.push_str(&format!("--- a/{path}\n+++ b/{path}\n"));
            }
            expanded.push_str(row);
            expanded.push('\n');
        }
        assert_eq!(expanded, input);
        assert_eq!(
            fixture.display(profile, "git-diff", &input.replace('\n', "\r\n")),
            display.replace('\n', "\r\n")
        );
        for broken in [
            input.replacen('\n', "\r\n", 1),
            input.replacen("index 1234567..7654321", "index ???", 1),
            input.replacen("new mode 100755", "new mode 777bad", 1),
            input.replacen("new mode 100755", "new mode 777777", 1),
            input.replacen("-10,2", "-0,2", 1),
            input.replacen("+10,2", "+10,3", 1),
            input.replacen("--- a/", "--- a/other-", 1),
            input.replacen("@@ -", "@@@ -", 1),
            format!("{input}GIT binary patch\n"),
            format!("{input}rename from a\nrename to b\n"),
        ] {
            assert_eq!(fixture.display(profile, "git-diff", &broken), broken);
        }
    }
}

fn tracked() -> String {
    let mut input = String::from("On branch main\nChanges to be committed:\n");
    for subdirectory in ["core", "cli"] {
        for index in 0..15 {
            input.push_str(&format!(
                "\tmodified:   components/long-repeated-directory/{subdirectory}/module-{index}.rs\n"
            ));
        }
    }
    input.push_str("Untracked files:\n\tmodified:   actual-name.rs\n");
    input
}

#[test]
fn git_log_preserves_missing_or_partial_authorship() {
    let fixture = Fixture::new();
    let author = "Author: Synthetic Person <fixture@example.invalid>\n";
    let records = (1..=8)
        .map(|index| {
            format!(
                "commit {index:040x}\n{author}Date:   Thursday {index}\n\n    subject {index}\n\n"
            )
        })
        .collect::<String>();
    assert!(
        fixture
            .display("balanced", "git-log", &records)
            .contains("7 missing Author lines")
    );
    for malformed in [
        records.replace(&format!("{author}Date:   Thursday 4"), "Date:   Thursday 4"),
        format!("{records}commit {:040x}\n", 9),
        format!("{records}commit {:040x}\n{}", 9, author.trim_end()),
    ] {
        assert_eq!(
            fixture.display("aggressive", "git-log", &malformed),
            malformed
        );
    }
}

fn diffstat() -> String {
    let mut input = (0..20)
        .map(|index| {
            format!(
                " src/compact/a-long-directory/component-{index}.rs | 150 {}{}\n",
                "+".repeat(36),
                "-".repeat(14)
            )
        })
        .collect::<String>();
    input.push_str(" 20 files changed, 2000 insertions(+), 1000 deletions(-)\n");
    input
}

#[test]
fn nested_status_and_diffstats_keep_full_first_path_and_suffix_order() {
    let fixture = Fixture::new();
    let long = tracked();
    assert_eq!(fixture.display("safe", "git-status", &long), long);
    let status = fixture.display("balanced", "git-status", &long);
    assert!(status.contains("M components/long-repeated-directory/core/module-0.rs\n"));
    assert!(status.contains("prepend \"components/long-repeated-directory/cli/\""));
    assert!(status.ends_with("Untracked files:\n\tmodified:   actual-name.rs\n"));
    let prefix = "src/components/shared-name/";
    let start = format!("## main...origin/main [ahead 1]\n M {prefix}first.rs\n");
    let end = "R  before.rs -> after.rs\n?? \"quoted path\"\n## stash 3\n";
    let rows = ["UU", "AA", "DD", " M", "M ", "??", "!!"]
        .iter()
        .enumerate()
        .map(|(index, state)| format!("{state} file-{index}.rs\n"))
        .collect::<String>();
    let short = format!(
        "{start}{}{end}",
        rows.replace(" file-", &format!(" {prefix}file-"))
    );
    let marker = format!("[paths: prepend \"{prefix}\" to next 7 suffixes]\n");
    for profile in ["safe", "balanced", "aggressive"] {
        assert_eq!(
            fixture.display(profile, "git-status", &short),
            format!("{start}{marker}{rows}{end}")
        );
        let malformed = format!("M! {prefix}invalid.rs\n").repeat(20);
        assert_eq!(
            fixture.display(profile, "git-status", &malformed),
            malformed
        );
    }
    let stat = fixture.display("balanced", "git-diff", &diffstat());
    assert!(stat.contains("src/compact/a-long-directory/component-0.rs | 150 +*36 -*14"));
    assert!(stat.contains("prepend \"src/compact/a-long-directory/\""));
    assert_eq!(stat.matches(" | 150 +*36 -*14").count(), 20);
    assert!(stat.ends_with(" 20 files changed, 2000 insertions(+), 1000 deletions(-)\n"));
    for broken in [
        diffstat().replace("2000 insertions", "2000 insertion"),
        diffstat().replace("20 files", "+20 files"),
        diffstat().replace("1000 deletions", "999 deletions"),
        diffstat().replace("150 ", "0 "),
    ] {
        assert_eq!(fixture.display("balanced", "git-diff", &broken), broken);
    }
}

#[test]
fn unchanged_human_runs_are_metered_and_bypasses_are_literal() {
    let fixture = Fixture::new();
    let input = "1:unrelated\r\n2:模块\r\n";
    for profile in ["safe", "balanced", "aggressive", "unknown", "full"] {
        let display = fixture.filter(profile, "rg", "counts", input.as_bytes());
        assert_eq!(display, input.as_bytes());
        let machine = b"{\"file\":\"synthetic\"}\r\n";
        assert_eq!(fixture.filter(profile, "rg", "counts", machine), machine);
    }
    let totals = &fixture.json("balanced", &["gain", "--project"])["totals"];
    assert_eq!(totals["runs"], 4);
    assert_eq!(totals["inputChars"], 4 * input.chars().count());
    assert_eq!(totals["outputChars"], totals["inputChars"]);
    assert_eq!(fixture.json("balanced", &["output", "list"]), json!([]));
}

#[test]
fn large_unique_hits_long_records_and_window_boundaries_stay_exact() {
    let fixture = Fixture::new();
    let path = "src/compact/synthetic/subtree/search.rs";
    let raw = (1..=6000)
        .map(|line| format!("{path}:{line}:7:模块{line}🦀\r\n"))
        .collect::<String>();
    assert!(raw.len() > 256 * 1024);
    for profile in ["safe", "balanced", "aggressive"] {
        let display = fixture.display(profile, "rg", &raw);
        let mut expanded = String::new();
        let mut headers = 0;
        for row in display.split_inclusive('\n') {
            if row == "[rg :N: -N- = same path]\r\n" {
                headers += 1;
                continue;
            }
            if row.starts_with(':') {
                expanded.push_str(path);
            }
            expanded.push_str(row);
        }
        assert!(headers >= 2);
        assert_eq!(expanded, raw);
        let long = format!("10:17:{}\r\n{}", "界".repeat(100_000), numbered());
        assert_eq!(fixture.display(profile, "rg", &long), long);
    }
}

#[test]
fn streamed_spans_preserve_meters_and_never_depend_on_a_saved_original() {
    let input = (1..=12000)
        .map(|line| format!("{line}:08:    render_entry(模块, 🦀);  \r\n"))
        .collect::<String>();
    assert!(input.len() > 256 * 1024);
    let expected = Fixture::new().display("aggressive", "rg", &input);
    assert!(expected.contains("repeat previous text"));
    for storage in ["off", "counts", "full", "blocked"] {
        let fixture = Fixture::new();
        let mode = if storage == "blocked" {
            let home = fixture.temporary.path().join("home");
            fs::remove_dir(&home).unwrap();
            fs::write(home, "synthetic file").unwrap();
            "full"
        } else {
            storage
        };
        let bytes = fixture.filter("aggressive", "rg", mode, input.as_bytes());
        assert_eq!(bytes, expected.as_bytes());
        if storage == "blocked" {
            continue;
        }
        let gain = fixture.json("aggressive", &["gain", "--project"]);
        let runs = usize::from(storage != "off");
        assert_eq!(gain["totals"]["runs"], runs);
        if runs > 0 {
            assert_eq!(gain["totals"]["inputChars"], input.chars().count());
            assert_eq!(gain["totals"]["outputChars"], expected.chars().count());
        }
        let list = fixture.json("aggressive", &["output", "list"]);
        assert_eq!(
            list.as_array().unwrap().len(),
            usize::from(storage == "full")
        );
        if storage == "full" {
            let identity = list[0]["outputId"].as_str().unwrap();
            let restored = fixture.json("aggressive", &["output", "show", identity, "--full"]);
            assert_eq!(restored["text"], input);
        }
    }
}

#[test]
fn native_runner_uses_the_filter_profile_and_inherits_once_on_bypass() {
    let fixture = Fixture::new();
    let source = fixture.temporary.path().join("child.rs");
    let executable = fixture
        .temporary
        .path()
        .join(format!("rg{}", std::env::consts::EXE_SUFFIX));
    fs::write(&source, r#"
use std::fs;
use std::io::{self, Write};
fn main() {
    fs::OpenOptions::new().append(true).create(true).open("calls").unwrap().write_all(b"1").unwrap();
    io::stdout().write_all(&fs::read("input").unwrap()).unwrap();
    io::stderr().write_all(b"warning: repeated\r\nwarning: repeated\r\n").unwrap();
    std::process::exit(43);
}
"#).unwrap();
    let compiled = Command::new("rustc")
        .current_dir(fixture.temporary.path())
        .args(["--edition", "2024"])
        .arg(source)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(compiled.status.success(), "{compiled:?}");
    let input = numbered();
    fs::write(fixture.project.join("input"), &input).unwrap();
    let mut calls = 0;
    let mut run = |profile, flags: &[&str], option| {
        let output = fixture
            .command(profile)
            .args(flags)
            .arg("--")
            .arg(&executable)
            .args([option, "needle", "."])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        calls += 1;
        assert_eq!(
            fs::read(fixture.project.join("calls")).unwrap().len(),
            calls
        );
        assert_eq!(output.status.code(), Some(43));
        assert_eq!(output.stderr, b"warning: repeated\r\nwarning: repeated\r\n");
        String::from_utf8(output.stdout).unwrap()
    };
    for profile in PROFILES {
        assert_eq!(
            run(profile, &["run", "--compact"], "-n"),
            fixture.display(profile, "rg", &input)
        );
    }
    for flags in [
        &["run", "--full"][..],
        &["--json", "run", "--compact"],
        &["run"],
    ] {
        assert_eq!(run("aggressive", flags, "-n"), input);
    }
    assert_eq!(run("aggressive", &["run", "--compact"], "--json"), input);
}

#[test]
fn verify_mode_controls_success_evidence_and_the_literal_tail() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.project.join(".keel")).unwrap();
    let config = json!({"verify":{"gates":[{"name":"synthetic", "command":"node sample.cjs", "maxOutputChars":64}]}});
    fs::write(
        fixture.project.join(".keel/config.yaml"),
        config.to_string(),
    )
    .unwrap();
    fs::write(
        fixture.project.join("sample.cjs"),
        "process.stdout.write('ordinary detail\\n'.repeat(10) + 'SKIP sample\\n');",
    )
    .unwrap();
    for profile in PROFILES {
        let report = fixture.json(profile, &["verify", "--full"]);
        let gate = &report["gates"][0];
        assert_eq!(gate["passed"], true);
        assert_eq!(gate["exitCode"], 0);
        let output = gate["output"].as_str().unwrap();
        let raw = format!("{}SKIP sample", "ordinary detail\n".repeat(10));
        assert_eq!(
            output,
            format!("[truncated: omitted 107 chars]\n{}", &raw[107..])
        );
    }
    let report = fixture.json("full", &["verify", "--failures-only"]);
    let gate = &report["gates"][0];
    assert_eq!(gate["passed"], true);
    let output = gate["output"].as_str().unwrap();
    assert!(output.contains("SKIP sample"));
    assert!(!output.contains("ordinary detail"));
}

#[test]
fn synthetic_profile_measurements_include_all_headers_and_unchanged_cases() {
    let fixture = Fixture::new();
    let samples = [
        ("repeated", "rg", numbered()),
        ("numbered", "rg", (10..55).map(|line| format!("{line}:09:        handler.render(模块_{line});\n")).collect()),
        ("unique", "rg", "1:a\n2:b\n3:c\n".to_owned()),
        ("context", "rg", context("src/compact/structured/模块/search.rs")),
        ("patch", "git-diff", patch()),
        ("binary", "git-diff", "diff --git a/img b/img\nBinary files a/img and b/img differ\n".to_owned()),
        ("status", "git-status", tracked()),
        ("stat", "git-diff", diffstat()),
        ("log", "git-log", (1..=12).map(|index| format!("commit {index:040x}\nAuthor: Synthetic <test@example.invalid>\nDate:   Thursday {index}\n\n    revision {index}\n\n")).collect()),
    ];
    for profile in PROFILES {
        for (label, format, input) in &samples {
            let display = fixture.display(profile, format, input);
            if profile == "full" {
                assert_eq!(display, *input);
            }
            println!(
                "sample {profile} {label} chars {} {} bytes {} {}",
                input.chars().count(),
                display.chars().count(),
                input.len(),
                display.len()
            );
        }
    }
}

const SEARCH_SUFFIX: &str = ".finish_request(&workspace, options);";

#[test]
fn search_suffix_keeps_nonadjacent_numbers_columns_and_original_endings() {
    let fixture = Fixture::new();
    let marker = "[rg ~ appends \".finish_request(&workspace, options);\" to 16 hits]\r\n";
    let mut raw = String::new();
    let mut expected = marker.to_owned();
    for index in 1..=16 {
        let number = index * 2;
        let column = if index % 2 == 0 { "0009:" } else { "" };
        let prefix = format!("{number:04}:{column}  变量_{index}");
        let ending = if index % 3 == 0 { "\n" } else { "\r\n" };
        let tail = format!("{}:different_{index}  ", number + 1);
        let tail_ending = if index == 16 { "" } else { "\r\n" };
        raw.push_str(&format!(
            "{prefix}{SEARCH_SUFFIX}{ending}{tail}{tail_ending}"
        ));
        expected.push_str(&format!("{prefix}~{ending}{tail}{tail_ending}"));
    }
    for profile in ["balanced", "aggressive"] {
        let display = fixture.display(profile, "rg", &raw);
        println!(
            "suffix sample {profile} chars {} {} bytes {} {}",
            raw.chars().count(),
            display.chars().count(),
            raw.len(),
            display.len()
        );
        assert_eq!(display, expected);
        assert_eq!(
            display
                .strip_prefix(marker)
                .unwrap()
                .replace('~', SEARCH_SUFFIX),
            raw
        );
    }
    for profile in ["safe", "unknown", "full"] {
        assert_eq!(fixture.display(profile, "rg", &raw), raw);
    }
}

#[test]
fn search_suffix_escapes_only_the_legend_and_counts_only_ordinary_hits() {
    let fixture = Fixture::new();
    let suffix = r#".write_value("C:\sample\file", options);  "#;
    let protected = [
        "warning: package",
        "error: unavailable",
        "SKIP synthetic fixture",
        "EXECUTED check",
        "process exited with code 1",
        "HTTP/1.1 200 OK",
        "GET /health",
        "200 OK",
        "201 Created",
        "response_code=302",
        "response: payload",
        "test sample ... ok",
        "4 passed in 3s",
        "[INFO] scheduler ready",
        "trace: client",
        "2026-12-31T08:10:12Z worker",
        "退出：命令",
        "+new patch row",
        "-old patch row",
    ];
    let mut raw = String::new();
    let mut expected = format!(
        "[rg ~ appends {} to {} hits]\n",
        serde_json::to_string(suffix).unwrap(),
        protected.len()
    );
    for (index, message) in protected.iter().enumerate() {
        let line = index * 2 + 1;
        let evidence = format!("{line}:03:{message}{suffix}\n");
        let ordinary = format!("{}:receiver_{index}", line + 1);
        raw.push_str(&format!("{evidence}{ordinary}{suffix}\n"));
        expected.push_str(&format!("{evidence}{ordinary}~\n"));
    }
    for profile in ["balanced", "aggressive"] {
        assert_eq!(fixture.display(profile, "rg", &raw), expected);
    }
}

#[test]
fn search_suffix_declines_collisions_ambiguous_locations_and_mixed_blocks() {
    let fixture = Fixture::new();
    let hits = (1..=12)
        .map(|line| format!("{line}:name_{line}{SEARCH_SUFFIX}\n"))
        .collect::<String>();
    for boundary in [
        "13:literal~",
        "13:4:warning: literal~",
        "13:8:[rg next 3: = repeats previous text]",
        "13-ordinary context",
        "13:2:4:ambiguous",
        "13:0:invalid column",
        "0:invalid line",
        "14:999999999999999999999999999:overflow",
        "src/lib.rs:14:hit",
        "src/lib.rs",
        "--",
        "unrelated syntax",
        "14:binary\0row",
    ] {
        let raw = format!("{hits}{boundary}");
        assert_eq!(fixture.display("balanced", "rg", &raw), raw, "{boundary:?}");
    }
    for suffix in [
        ".short",
        ".non_ascii_ending_模块",
        "unbrokenliteralwithoutboundary",
    ] {
        let raw = (1..=12)
            .map(|line| format!("{line}:prefix{line}{suffix}\n"))
            .collect::<String>();
        assert_eq!(fixture.display("aggressive", "rg", &raw), raw);
    }
    let repeated = (1..=16)
        .map(|line| format!("{line}:receiver_{}{SEARCH_SUFFIX}\n", line % 2))
        .collect::<String>();
    assert_eq!(fixture.display("balanced", "rg", &repeated), repeated);
}

#[test]
fn search_suffix_keeps_a_better_prefix_and_pays_for_the_complete_legend() {
    let fixture = Fixture::new();
    let prefix = "let active_entry = workspace.handlers.current().lookup_by_component().get(";
    let raw = (1..=16)
        .map(|line| format!("{line}:{prefix}{line}){SEARCH_SUFFIX}\n"))
        .collect::<String>();
    for profile in ["balanced", "aggressive"] {
        let display = fixture.display(profile, "rg", &raw);
        let marker = format!("[rg next 14: ^ expands to {prefix:?}]\n");
        assert!(display.contains(&marker), "{display}");
        assert_eq!(display.replace(&marker, "").replace('^', prefix), raw);
    }
    let short = "1:first.abcdefghijklmno\n2:other.abcdefghijklmno\n3:last.abcdefghijklmno";
    let expected = "[rg ~ appends \".abcdefghijklmno\" to 3 hits]\n1:first~\n2:other~\n3:last~";
    assert_eq!(short.len(), expected.len() + 1);
    assert_eq!(fixture.display("balanced", "rg", short), expected);
    let tie = short.replace('\n', "\r\n");
    assert_eq!(fixture.display("balanced", "rg", &tie), tie);
    let escaped = short.replace(".abc", ".a\\c");
    assert_eq!(fixture.display("balanced", "rg", &escaped), escaped);
}
