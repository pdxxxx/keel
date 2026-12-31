use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[path = "support/compact_temp.rs"]
mod compact_temp;

struct Project {
    root: tempfile::TempDir,
    repo: PathBuf,
    home: PathBuf,
}

impl Project {
    fn new() -> Self {
        let root = compact_temp::tempdir();
        let repo = root.path().join("repo");
        let home = root.path().join("home");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir(&home).unwrap();
        Self { root, repo, home }
    }

    fn keel(&self, profile: Option<&str>, storage: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command.env_clear().current_dir(&self.repo);
        for name in ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        for name in [
            "HOME",
            "USERPROFILE",
            "TEMP",
            "TMP",
            "TMPDIR",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "GEMINI_CLI_HOME",
        ] {
            command.env(name, &self.home);
        }
        if let Some(profile) = profile {
            command.env("KEEL_COMPACT_PROFILE", profile);
        }
        command
            .env("KEEL_CEILING_DIRS", self.root.path())
            .env("KEEL_COMPACT_STORAGE", storage)
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.join("global.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.home.join("system.gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0");
        command
    }

    fn read(&self, args: &[&str]) -> Vec<u8> {
        let result = self.keel(None, "full").args(args).output().unwrap();
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "keel {}: {} {}",
            args[0],
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.read(&[args, &["--json"]].concat())).unwrap()
    }

    fn recovered(&self) -> Value {
        self.json(&["gain", "--project"])["totals"]["recoveredRuns"].take()
    }

    fn filter(&self, profile: Option<&str>, storage: &str, format: &str, input: &[u8]) -> Vec<u8> {
        let mut child = self
            .keel(profile, storage)
            .args(["compact", "--format", format])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        let result = std::thread::scope(|scope| {
            scope.spawn(move || {
                for piece in input.chunks(8192) {
                    pipe.write_all(piece).unwrap();
                }
            });
            child.wait_with_output().unwrap()
        });
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{format}: {} {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }
}

const PATCH: &str = "[compact diff: not a patch, a=b; new/deleted use /dev/null]";
const SUFFIX: &str = "[rg ~ appends ";
const WARNING: &str = "warning: CRLF will be replaced by LF in src/entry.rs\n";
const CREATED: &str = "src/implementation/component/group-1.rs";
const MODIFIED: &str = "src/implementation/component/nested/group-2.rs";
const DELETED: &str = "src/implementation/component/group-3.rs";
const NAMES: [&str; 16] = [
    "atlas",
    "brook",
    "crane",
    "data",
    "engine",
    "fjord",
    "grid",
    "handler",
    "inbox",
    "jet",
    "kernel",
    "ledger",
    "mapper",
    "node",
    "队列",
    "Δοκιμή",
];
const CALL: &str = ".finish_request(&workspace, options);";

fn patch() -> String {
    format!(
        "{WARNING}{WARNING}\
         diff --git a/{CREATED} b/{CREATED}\n\
         new file mode 100644\n\
         index 0000000..abcdef1\n\
         --- /dev/null\n\
         +++ b/{CREATED}\n\
         @@ -0,0 +1,3 @@\n\
         +fn start() {{\n\
         +    print!(\"初期 🦀\");  \n\
         +}}\n\
         \\ No newline at end of file\n\
         {WARNING}{WARNING}\
         diff --git a/{MODIFIED} b/{MODIFIED}\n\
         index 1abc123..2def456 100644\n\
         --- a/{MODIFIED}\n\
         +++ b/{MODIFIED}\n\
         @@ -25,3 +25,3 @@ fn progress() {{\n\
         \x20    let current = read();\n\
         -    update(old);\n\
         +    update(new);\n\
         \x20}}\n\
         diff --git a/{DELETED} b/{DELETED}\n\
         deleted file mode 100755\n\
         index abcdef1..0000000\n\
         --- a/{DELETED}\n\
         +++ /dev/null\n\
         @@ -1,3 +0,0 @@\n\
         --- a/literal-path.rs\n\
         -    remove(\"旧\");  \n\
         -}}\n\
         \\ No newline at end of file\n\
         {WARNING}{WARNING}"
    )
}

fn numbered(suffix: &str) -> String {
    let mut input = String::new();
    let short = [
        "left", "right", "idle", "zoom", "join", "one", "blue", "task", "path", "oak", "gray",
        "nine", "up", "text", "slow", "元",
    ];
    for (index, name) in NAMES.iter().enumerate() {
        let line = 7 + index * 5;
        let ending = if index == NAMES.len() - 1 { "" } else { "\r\n" };
        write!(
            input,
            "{line:04}:09:{name}{suffix}\r\n{}:{}{ending}",
            line + 2,
            short[index]
        )
        .unwrap();
    }
    input
}

fn parts(record: &str) -> (&str, &str) {
    let body = record
        .strip_suffix("\r\n")
        .or_else(|| record.strip_suffix('\n'))
        .unwrap_or(record);
    (body, &record[body.len()..])
}

fn decode_patch(display: &str) -> Option<String> {
    let mut rows = display.split_inclusive('\n').peekable();
    let (legend, ending) = parts(rows.next()?);
    if legend != PATCH || ending.is_empty() {
        return None;
    }
    let mut original = String::new();
    let mut has_null = false;
    while let Some(record) = rows.next() {
        let (text, separator) = parts(record);
        let Some(path) = text.strip_prefix("[a=b] ") else {
            original.push_str(record);
            continue;
        };
        if path.is_empty() || separator != ending {
            return None;
        }
        write!(original, "diff --git a/{path} b/{path}{ending}").ok()?;
        let mode = parts(rows.peek()?).0;
        let added = matches!(mode, "new file mode 100644" | "new file mode 100755");
        let deleted = matches!(
            mode,
            "deleted file mode 100644" | "deleted file mode 100755"
        );
        if added || deleted {
            original.push_str(rows.next()?);
            has_null = true;
        }
        if rows.peek()?.starts_with("index ") {
            original.push_str(rows.next()?);
        }
        if !rows.peek()?.starts_with("@@ ") {
            return None;
        }
        if added {
            write!(original, "--- /dev/null{ending}+++ b/{path}{ending}").ok()?;
        } else if deleted {
            write!(original, "--- a/{path}{ending}+++ /dev/null{ending}").ok()?;
        } else {
            write!(original, "--- a/{path}{ending}+++ b/{path}{ending}").ok()?;
        }
    }
    has_null.then_some(original)
}

fn decimal(field: &str) -> bool {
    !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit())
}

fn decode_suffix(display: &str) -> Option<String> {
    let mut rows = display.split_inclusive('\n');
    let (legend, ending) = parts(rows.next()?);
    let (quoted, count) = legend
        .strip_prefix(SUFFIX)?
        .strip_suffix(" hits]")?
        .rsplit_once(" to ")?;
    let suffix: String = serde_json::from_str(quoted).ok()?;
    if suffix.len() < 16 || !suffix.bytes().all(|byte| (32..=126).contains(&byte)) {
        return None;
    }
    let mut original = String::new();
    let mut prefixes = BTreeSet::new();
    let mut hits = 0;
    for (index, row) in rows.enumerate() {
        let (text, separator) = parts(row);
        let (line, rest) = text.split_once(':')?;
        if !decimal(line) || (index == 0 && separator != ending) {
            return None;
        }
        let body = match rest.split_once(':') {
            Some((column, value)) if decimal(column) => value,
            _ => rest,
        };
        if let Some(prefix) = body.strip_suffix('~') {
            if prefix.is_empty() || prefix.ends_with('~') {
                return None;
            }
            prefixes.insert(prefix);
            hits += 1;
            original.push_str(text.strip_suffix('~')?);
            original.push_str(&suffix);
            original.push_str(separator);
        } else {
            original.push_str(row);
        }
    }
    (prefixes.len() >= 3 && count == hits.to_string()).then_some(original)
}

fn render(format: &str, input: &str, profile: Option<&str>) -> String {
    let bytes = Project::new().filter(profile, "off", format, input.as_bytes());
    String::from_utf8(bytes).unwrap()
}

fn cases() -> [(&'static str, String); 2] {
    [("git-diff", patch()), ("rg", numbered(CALL))]
}

fn restored(format: &str, display: &str) -> Option<String> {
    match format {
        "git-diff" => decode_patch(display),
        "rg" => decode_suffix(display),
        _ => unreachable!(),
    }
}

fn preserves_numbered_locations(input: &str, display: &str) -> bool {
    let mut rows = display.split_inclusive('\n').skip(1);
    for (index, original) in input.split_inclusive('\n').enumerate() {
        let Some(row) = rows.next() else {
            return false;
        };
        if index % 2 == 0 {
            let Some(prefix) = parts(original).0.strip_suffix(CALL) else {
                return false;
            };
            if !row.starts_with(prefix) {
                return false;
            }
        } else if row != original {
            return false;
        }
    }
    rows.next().is_none()
}

#[test]
fn measured_round_trips_include_the_complete_legends() {
    let samples = cases();
    let mut failures = Vec::new();
    for profile in ["balanced", "aggressive"] {
        let mut input_chars = 0;
        let mut input_bytes = 0;
        let mut output_chars = 0;
        let mut output_bytes = 0;
        let mut results = Vec::new();
        for (format, input) in &samples {
            let display = render(format, input, Some(profile));
            let recovered = restored(format, &display).as_ref() == Some(input);
            if recovered && *format == "rg" {
                assert!(preserves_numbered_locations(input, &display));
            }
            let smaller =
                display.len() < input.len() && display.chars().count() < input.chars().count();
            if !recovered || !smaller {
                failures.push(format!(
                    "{profile}/{format} restored={recovered} smaller={smaller} unchanged={}",
                    display == *input
                ));
            }
            input_chars += input.chars().count();
            input_bytes += input.len();
            output_chars += display.chars().count();
            output_bytes += display.len();
            results.push(json!({
                "format": format, "inputChars": input.chars().count(), "inputBytes": input.len(),
                "outputChars": display.chars().count(), "outputBytes": display.len(),
                "restored": recovered, "smaller": smaller, "unchanged": display == *input
            }));
        }
        assert_eq!((input_chars, input_bytes), (2204, 2225));
        println!(
            "{}",
            json!({
                "suite": "compact_followup", "profile": profile, "samples": results,
                "inputChars": input_chars, "inputBytes": input_bytes,
                "outputChars": output_chars, "outputBytes": output_bytes,
                "reduction": 1.0 - output_chars as f64 / input_chars as f64,
                "byteReduction": 1.0 - output_bytes as f64 / input_bytes as f64
            })
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn patch_decoder_controls_keep_header_like_rows_and_mode_bytes() {
    let encoded = format!(
        "{PATCH}\n{WARNING}[a=b] src/drop.rs\ndeleted file mode 100644\n\
         index 123abcd..0000000\n@@ -1 +0,0 @@\n--- a/literal.rs\n\
         [a=b] src/add.rs\nnew file mode 100755\n@@ -0,0 +1 @@\n+++ value  "
    );
    let expected = format!(
        "{WARNING}diff --git a/src/drop.rs b/src/drop.rs\ndeleted file mode 100644\n\
         index 123abcd..0000000\n--- a/src/drop.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n\
         --- a/literal.rs\ndiff --git a/src/add.rs b/src/add.rs\nnew file mode 100755\n\
         --- /dev/null\n+++ b/src/add.rs\n@@ -0,0 +1 @@\n+++ value  "
    );
    assert_eq!(decode_patch(&encoded), Some(expected.clone()));
    for damaged in [
        encoded.replace(PATCH, "[compact diff: not a patch, a=b]"),
        encoded.replace("100755", "120000"),
        encoded.replace("123abcd", "123abce"),
        encoded.replace(WARNING, ""),
        encoded.replace("--- a/literal.rs", "---"),
        format!("{encoded}\n"),
    ] {
        assert_ne!(decode_patch(&damaged).as_ref(), Some(&expected));
    }
}

#[test]
fn suffix_decoder_controls_check_escaped_json_count_and_line_endings() {
    let suffix = r#".render("dir\\file", "first to last");"#;
    let encoded = format!(
        "{SUFFIX}{} to 3 hits]\r\n001:08:甲~\r\n3:unchanged\n05:beta~\n9:19:delta~",
        json!(suffix)
    );
    let expected = format!("001:08:甲{suffix}\r\n3:unchanged\n05:beta{suffix}\n9:19:delta{suffix}");
    assert_eq!(decode_suffix(&encoded), Some(expected.clone()));
    for damaged in [
        encoded.replace("3 hits]", "4 hits]"),
        encoded.replace("甲~", "~"),
        encoded.replace("beta~", "甲~"),
        encoded.replace("08:", "8:"),
        encoded.replace("delta~", "delta~~"),
        encoded.replacen("\r\n", "\n", 1),
        encoded.replace("~\r\n", "~\n"),
        format!("{encoded}\n"),
    ] {
        assert_ne!(decode_suffix(&damaged).as_ref(), Some(&expected));
    }
}

#[test]
fn mixed_patch_keeps_all_warnings_modes_and_literal_changed_rows_in_order() {
    for profile in ["balanced", "aggressive"] {
        let input = patch();
        let display = render("git-diff", &input, Some(profile));
        assert_eq!(display.matches(WARNING).count(), 6);
        assert_eq!(display.matches("\\ No newline at end of file\n").count(), 2);
        let evidence = |line: &&str| {
            line.starts_with(['+', '-'])
                && !line.starts_with("--- /dev/null")
                && !line.starts_with("+++ /dev/null")
                && !line.starts_with("+++ b/src/implementation/")
                && !line.starts_with("--- a/src/implementation/")
                || line.starts_with("warning:")
                || line.starts_with("index ")
                || line.contains("file mode ")
                || line.starts_with("@@ ")
        };
        assert!(
            input
                .split_inclusive('\n')
                .filter(evidence)
                .eq(display.split_inclusive('\n').filter(evidence))
        );
        assert!(display == input || decode_patch(&display).as_ref() == Some(&input));
    }
}

#[test]
fn executable_add_and_plain_delete_keep_crlf_and_an_unterminated_warning() {
    let input = patch()
        .replace("new file mode 100644", "new file mode 100755")
        .replace("deleted file mode 100755", "deleted file mode 100644")
        .replace("+fn start() {", "+++ b/literal-path.rs")
        .replace("index 0000000..abcdef1\n", "")
        .trim_end_matches('\n')
        .replace('\n', "\r\n");
    for profile in ["balanced", "aggressive"] {
        let display = render("git-diff", &input, Some(profile));
        assert!(display.contains("+++ b/literal-path.rs\r\n"));
        assert!(display.ends_with(WARNING.trim_end()));
        assert!(display == input || decode_patch(&display).as_ref() == Some(&input));
    }
}

#[test]
fn malformed_file_or_hunk_prevents_partial_patch_sharing() {
    let input = patch();
    let changes = [
        ("new file mode 100644\n", ""),
        ("deleted file mode 100755", "deleted file mode 120000"),
        ("new file mode 100644", "new file mode 160000"),
        ("0000000..abcdef1", "1111111..abcdef1"),
        ("0000000..abcdef1", "0000000..0000000"),
        ("abcdef1..0000000", "abcdef1..abcdef1"),
        ("abcdef1..0000000", "0000000..0000000"),
        ("--- /dev/null\n", "--- a/not-null.rs\n"),
        ("+++ /dev/null\n", "+++ b/wrong.rs\n"),
        ("@@ -0,0 +1,3 @@", "@@ -1,0 +1,3 @@"),
        ("@@ -0,0 +1,3 @@", "@@ -0,0 +1,4 @@"),
        ("@@ -1,3 +0,0 @@", "@@ -1,3 +0,1 @@"),
        ("+fn start()", "-fn start()"),
        ("-    remove", "+    remove"),
        ("--- a/literal-path.rs", " unchanged context"),
        ("new file mode 100644\n", "new file mode 100644\r\n"),
        ("+fn start()", "[a=b] marker.rs\n+fn start()"),
        ("\\ No newline at end of file", "\\ No newline here"),
        (
            "index abcdef1",
            "rename from old.rs\nrename to new.rs\nindex abcdef1",
        ),
        (
            "index abcdef1",
            "copy from old.rs\ncopy to new.rs\nindex abcdef1",
        ),
        ("@@ -1,3 +0,0 @@", "GIT binary patch"),
    ];
    let mut invalid = changes
        .iter()
        .map(|(old, new)| input.replacen(old, new, 1))
        .collect::<Vec<_>>();
    invalid.extend([
        input.split_once("-    remove").unwrap().0.to_owned(),
        input.replacen(&format!("b/{CREATED}"), "b/wrong.rs", 1),
        input.replace(DELETED, "../escape.rs"),
        input.replace(CREATED, ""),
        input.replace(&format!("a/{CREATED}"), &format!("\"a/{CREATED}\"")),
    ]);
    for (index, sample) in invalid.iter().enumerate() {
        assert!(sample != &input, "ineffective mutation {index}");
        for profile in ["balanced", "aggressive"] {
            assert!(
                render("git-diff", sample, Some(profile)) == *sample,
                "{profile} mutation {index}"
            );
        }
    }
}

#[test]
fn suffix_keeps_repeated_diagnostics_unmarked_in_original_order() {
    let mut input = numbered(CALL);
    input.push_str("\r\n");
    let mut evidence = String::new();
    for (index, detail) in [
        "warning: retry",
        "error: cannot open",
        "HTTP 503 Service Unavailable",
        "[command exited with code 43]",
        "test result: FAILED. 3 passed; 1 failed",
        "SKIP synthetic target",
        "EXECUTED synthetic checks",
        "api | 2026-12-27T12:00:17Z ERROR request failed",
    ]
    .iter()
    .enumerate()
    {
        for repeat in 0..3 {
            let line = 111 + index * 3 + repeat;
            write!(evidence, "{line}:09:{detail}{CALL}\r\n").unwrap();
        }
    }
    for second in 31..=34 {
        let line = 80 + second * 2;
        write!(
            evidence,
            "{line}:09:api | 2026-12-27T12:00:{second}Z INFO request completed{CALL}\r\n\
             {}:warning: synthetic gap {line}\r\n",
            line + 1
        )
        .unwrap();
    }
    for line in [161, 164, 167] {
        write!(
            evidence,
            "{line}:09:api | 2026-12-27T12:00:17Z INFO request completed{CALL}\r\n\
             {}:warning: synthetic retry {line}\r\n",
            line + 1
        )
        .unwrap();
    }
    input.push_str(&evidence);
    for profile in ["balanced", "aggressive"] {
        let display = render("rg", &input, Some(profile));
        let missing = evidence
            .split_inclusive('\n')
            .enumerate()
            .filter_map(|(index, row)| (!display.contains(row)).then_some(index))
            .collect::<Vec<_>>();
        let markers = display
            .lines()
            .filter(|row| row.starts_with('['))
            .collect::<Vec<_>>();
        assert!(
            display.ends_with(&evidence),
            "{profile} diagnostic rows changed {missing:?}, legends {markers:?}"
        );
        assert!(display == input || decode_suffix(&display).as_ref() == Some(&input));
    }
}

#[test]
fn suffix_declines_literal_collisions_mixed_syntax_and_small_gains() {
    let hits = numbered(CALL);
    let marginal = "1:blue.small_operation\n2:gold.small_operation\n3:jade.small_operation\n";
    let smallest = format!("{SUFFIX}\".small_operation\" to 3 hits]\n1:blue~\n2:gold~\n3:jade~\n");
    assert_eq!(marginal.len(), smallest.len() + 1);
    let tie = marginal.replace('\n', "\r\n");
    assert_eq!(tie.len(), smallest.replace('\n', "\r\n").len());
    let empty = format!("{hits}\r\n146:\r\n");
    for profile in ["balanced", "aggressive"] {
        let display = render("rg", marginal, Some(profile));
        assert!(display == marginal || display == smallest);
        let display = render("rg", &empty, Some(profile));
        assert!(display.ends_with("146:\r\n"));
        assert!(display == empty || decode_suffix(&display).as_ref() == Some(&empty));
    }
    let mut samples = vec![
        numbered(".done();"),
        numbered("singlelongunbrokenidentifier"),
        format!("1:blue{CALL}\n2:gold{CALL}\n"),
        format!("1:blue{CALL}\n2:gold{CALL}\n3:blue{CALL}\n"),
        tie,
    ];
    for tail in [
        "141:09:literal~",
        "142:[rg ~ appends text]",
        "143:09:[rg literal",
        "144-keep context",
        "--",
        "src/lib.rs:145:09:hit",
        "src/heading.rs",
        "147",
    ] {
        samples.push(format!("{hits}\r\n{tail}\r\n"));
    }
    let mut failures = Vec::new();
    for (index, sample) in samples.iter().enumerate() {
        for profile in ["balanced", "aggressive"] {
            let display = render("rg", sample, Some(profile));
            if display.starts_with(SUFFIX) || display != *sample {
                failures.push(format!("{profile} mutation {index}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_more_profitable_adjacent_prefix_stays_ahead_of_the_suffix() {
    let prefix = "let stored_message = current_workspace.lookup_in_active_document().session.";
    let input = NAMES
        .iter()
        .enumerate()
        .map(|(index, name)| format!("{}:09:{prefix}{name}{CALL}\n", 501 + index))
        .collect::<String>();
    for profile in ["balanced", "aggressive"] {
        let display = render("rg", &input, Some(profile));
        assert!(!display.contains(SUFFIX));
        assert!(display.contains(prefix));
        let suffix_only = input.replace(CALL, "");
        assert!(display.len() < suffix_only.len());
        assert!(display.chars().count() < suffix_only.chars().count());
        let mut rows = display.lines();
        for (index, name) in NAMES.iter().enumerate() {
            let location = format!("{}:09:", 501 + index);
            let end = format!("{name}{CALL}");
            assert!(rows.any(|row| row.starts_with(&location) && row.ends_with(&end)));
        }
    }
}

#[test]
fn profiles_and_machine_streams_keep_their_public_behavior() {
    for (format, input) in cases() {
        let safe = render(format, &input, Some("safe"));
        assert!(safe == input);
        assert!(render(format, &input, Some("unknown")) == safe);
        assert!(render(format, &input, Some("full")) == input);
        assert!(render(format, &input, None) == render(format, &input, Some("balanced")));
        for machine in [json!({"data":input}).to_string(), input.replace('\n', "\0")] {
            for profile in ["balanced", "aggressive"] {
                let project = Project::new();
                let result = project.filter(Some(profile), "full", format, machine.as_bytes());
                assert!(result == machine.as_bytes());
                assert_eq!(project.json(&["output", "list"]), json!([]));
                assert_eq!(project.json(&["gain", "--project"])["totals"]["runs"], 0);
            }
        }
    }
}

#[test]
fn retention_is_independent_of_display_and_credit_is_exactly_once() {
    for (format, input) in cases() {
        for profile in ["balanced", "aggressive"] {
            let mut displays = Vec::new();
            for storage in ["off", "counts", "full"] {
                let project = Project::new();
                let bytes = project.filter(Some(profile), storage, format, input.as_bytes());
                let display = String::from_utf8(bytes).unwrap();
                let items = project.json(&["output", "list"]);
                let gain = project.json(&["gain", "--project"]);
                let counts = &gain["totals"];
                assert_eq!(counts["recoveredRuns"], 0);
                assert_eq!(counts["runs"], usize::from(storage != "off"));
                if storage != "off" {
                    assert_eq!(counts["inputChars"], input.chars().count());
                    assert_eq!(counts["outputChars"], display.chars().count());
                }
                if storage == "full" {
                    assert_eq!(items.as_array().unwrap().len(), 1);
                    assert_eq!(items[0]["partial"], false);
                    assert_eq!(items[0]["redacted"], false);
                    let id = items[0]["outputId"].as_str().unwrap();
                    for _ in 0..2 {
                        let original = project.read(&["output", "show", id, "--full"]);
                        assert!(original == input.as_bytes());
                        assert_eq!(project.recovered(), 1);
                    }
                } else {
                    assert_eq!(items, json!([]));
                }
                displays.push(display);
            }
            assert!(displays.windows(2).all(|pair| pair[0] == pair[1]));
        }
    }
}
