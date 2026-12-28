use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

#[path = "support/compact_temp.rs"]
mod compact_temp;
#[path = "support/wait.rs"]
mod wait;

struct Fixture {
    temp: TempDir,
    root: PathBuf,
}

fn put(path: &Path, data: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

impl Fixture {
    fn new(config: Value) -> Self {
        let temp = compact_temp::tempdir();
        let root = temp.path().join("repo 文");
        put(&root.join(".keel/config.yaml"), config.to_string());
        fs::create_dir(temp.path().join("home")).unwrap();
        Self { temp, root }
    }

    fn command(&self) -> Command {
        let home = self.temp.path().join("home");
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command
            .arg("-C")
            .arg(&self.root)
            .current_dir(&home)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("appdata"))
            .env("LOCALAPPDATA", home.join("local"))
            .env("XDG_STATE_HOME", home.join("local"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("KEEL_CEILING_DIRS", self.temp.path())
            .env_remove("KEEL_COMPACT_STORAGE")
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY")
            .env_remove("KEEL_CONTEXT_CONFIG");
        command
    }

    fn gain(&self) -> Value {
        self.cli(&["gain", "--project", "--daily"], true)
    }

    fn list(&self) -> Value {
        self.cli(&["output", "list"], true)
    }

    fn cli(&self, args: &[&str], success: bool) -> Value {
        let output = self.command().arg("--json").args(args).output().unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if success {
            assert!(output.stderr.is_empty());
        }
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|err| panic!("{err}: {}", String::from_utf8_lossy(&output.stderr)))
    }

    fn stdio(&self, arguments: Value, success: bool, cancel: bool) -> Value {
        let mut child = self
            .command()
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({"jsonrpc":"2.0","id":17,"method":"tools/call",
            "params":{"name":"keel_verify","arguments":arguments}});
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "{request}").unwrap();
        if cancel {
            wait::for_file(&self.root.join("ready"));
            let notification = json!({"jsonrpc":"2.0","method":"notifications/cancelled",
                "params":{"requestId":17}});
            writeln!(stdin, "{notification}").unwrap();
        }
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success() && output.stderr.is_empty());
        assert_eq!(
            output.stdout.iter().filter(|&&byte| byte == b'\n').count(),
            1
        );
        let frame: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(frame["jsonrpc"], "2.0");
        assert_eq!(frame["id"], 17);
        let result = &frame["result"];
        assert_eq!(result["isError"] != true, success, "{frame}");
        assert_eq!(result["content"].as_array().unwrap().len(), 1);
        assert_eq!(result["content"][0]["type"], "text");
        assert_eq!(result["_meta"]["rootFallback"], false);
        let text = result["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap_or_else(|_| json!(text))
    }

    fn both(&self, mode: &str, success: bool) -> [Value; 2] {
        let mut args = vec!["verify"];
        let flag = format!("--{mode}");
        let mut params = json!({});
        if !mode.is_empty() {
            args.push(&flag);
            params["outputMode"] = json!(mode);
        }
        [self.cli(&args, success), self.stdio(params, success, false)]
    }
}

fn output(gate: &Value) -> &str {
    gate["output"].as_str().unwrap()
}

#[test]
fn cargo_markers_and_totals_survive_adverse_names_and_busy_pipes_on_cli_and_stdio() {
    let shim = if cfg!(windows) {
        r".\shim\cargo"
    } else {
        "./shim/cargo"
    };
    let mut gates = Vec::new();
    for load in ["single", "dual"] {
        for name in [
            "ordinary",
            "timeout_case",
            "skips_duplicate",
            "failed_assertion",
            "panic_on_error",
        ] {
            for proof in ["skip", "execute"] {
                gates.push(json!({
                    "name":format!("{load}-{name}-{proof}"),
                    "command":format!("{shim} test {load} {name} {proof}"),
                    "timeoutMs":30000
                }));
            }
        }
    }
    let fixture = Fixture::new(json!({"verify":{"jobs":3,"gates":gates}}));
    #[cfg(windows)]
    put(
        &fixture.root.join("shim/cargo.cmd"),
        "@echo off\r\nnode fixture.cjs %*\r\nexit /b %errorlevel%\r\n",
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = fixture.root.join("shim/cargo");
        put(&script, "#!/bin/sh\nexec node fixture.cjs \"$@\"\n");
        fs::set_permissions(script, fs::Permissions::from_mode(0o700)).unwrap();
    }
    put(
        &fixture.root.join("fixture.cjs"),
        r#"const fs = require('node:fs');
const [verb, load, name, proof] = process.argv.slice(2);
if (verb !== 'test') throw Error(verb);
fs.appendFileSync(`${load}-${name}-${proof}.runs`, 'x');
const dual = load === 'dual';
if (dual) process.stderr.write('error[E0425]: early 变量 🦀\r\n   --> src/queue.rs:42:5\r\n');
for (let index = 0; index < 4000; index++) {
    if (index === 2000) {
        const marker = proof === 'skip' ? 'SKIP PostgreSQL integration: DATABASE_URL is unset' :
            'EXECUTED PostgreSQL integration: body ran';
        process.stdout.write(dual ? `test database::migration ... ${marker}\r\nok\r\n` : `${marker}\n`);
    }
    process.stdout.write(`test tests::${name}_${index} ... ok\n`);
    if (dual) process.stderr.write(`background text ${index} 中文🦀\n`);
}
process.stdout.write('test result: ok. 4000 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n');
if (dual) process.exitCode = 101;
"#,
    );
    let mut displayed = 0;
    let mut stored = Vec::new();
    for mode in ["compact", "failures-only"] {
        for report in fixture.both(mode, false) {
            assert_eq!(report["coverage"], "complete");
            assert_eq!(report["executed"], gates.len());
            assert_eq!(report["jobs"], 3);
            let rows = report["gates"].as_array().unwrap();
            assert_eq!(rows.len(), gates.len());
            for (index, row) in rows.iter().enumerate() {
                let dual = index >= 10;
                assert_eq!(row["name"], gates[index]["name"]);
                assert_eq!(row["passed"], !dual);
                assert_eq!(row["exitCode"], if dual { 101 } else { 0 });
                assert!(row["startedAtMs"].is_u64() && row["durationMs"].is_u64());
                let text = output(row);
                displayed += text.chars().count();
                stored.push(row["outputId"].as_str().unwrap().to_owned());
                assert!(text.contains("4000 passed; 0 failed; 0 ignored"), "{row}");
                assert_eq!(text.matches("SKIP PostgreSQL").count(), 1 - index % 2);
                assert_eq!(text.matches("EXECUTED PostgreSQL").count(), index % 2);
                assert!(!text.contains('�'));
                if dual {
                    assert!(text.contains("error[E0425]: early 变量 🦀"));
                    assert!(text.contains("src/queue.rs:42:5"));
                    assert!(text.contains("[truncated"));
                    assert!(text.chars().count() <= 16_000);
                } else {
                    assert!(text.chars().count() < 300);
                }
            }
            for pair in rows.as_chunks::<2>().0 {
                assert_ne!(output(&pair[0]), output(&pair[1]));
            }
        }
    }
    let totals = &fixture.gain()["totals"];
    assert_eq!(totals["runs"], 80);
    assert_eq!(totals["outputChars"], displayed);
    assert_eq!(totals["recoveredRuns"], 0);
    let entries = fixture.list();
    let entries = entries.as_array().unwrap();
    assert_eq!(entries.len(), 80);
    assert_eq!(stored.len(), entries.len());
    let distinct = stored
        .iter()
        .map(String::as_str)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(distinct.len(), 80);
    assert!(
        entries
            .iter()
            .all(|entry| distinct.contains(entry["outputId"].as_str().unwrap()))
    );
    let mut input = 0;
    for (index, id) in stored.iter().enumerate() {
        let saved = fixture.cli(&["output", "show", id, "--full"], true);
        assert_eq!(saved["partial"], false);
        let text = saved["text"].as_str().unwrap();
        assert_eq!(text.matches("test tests::").count(), 4000);
        assert_eq!(text.matches("SKIP PostgreSQL").count(), 1 - index % 2);
        assert_eq!(text.matches("EXECUTED PostgreSQL").count(), index % 2);
        assert!(text.contains("4000 passed; 0 failed; 0 ignored"));
        if index % gates.len() >= 10 {
            assert!(text.contains("src/queue.rs:42:5"));
            assert!(text.ends_with("background text 3999 中文🦀\n"));
        }
        input += text.chars().count();
    }
    assert_eq!(totals["inputChars"], input);
    let after = fixture.gain();
    assert_eq!(after["totals"]["runs"], 80);
    assert_eq!(after["totals"]["recoveredRuns"], 80);
    for gate in gates {
        let name = gate["name"].as_str().unwrap();
        assert_eq!(
            fs::read(fixture.root.join(format!("{name}.runs"))).unwrap(),
            b"xxxx"
        );
    }
}

#[test]
fn generic_gates_preserve_real_proof_amid_namespace_noise() {
    let mut gates = Vec::new();
    for namespace in ["skip", "executed"] {
        for proof in ["SKIP", "EXECUTED"] {
            gates.push(json!({
                "name":format!("{namespace}-{proof}"),
                "command":format!("node emit.cjs {namespace} {proof}"),
                "timeoutMs":30000,
            }));
        }
    }
    let fixture = Fixture::new(json!({"verify":{"jobs":2,"gates":gates}}));
    put(
        &fixture.root.join("emit.cjs"),
        r#"const [namespace, proof] = process.argv.slice(2);
require('node:fs').appendFileSync(`${namespace}-${proof}.runs`, 'x');
const stream = namespace === 'skip' ? process.stdout : process.stderr;
for (let index = 0; index < 4000; index++) {
    if (index === 2000) stream.write(`test db::fixture ... ${proof} PostgreSQL integration\nok\n`);
    stream.write(`test storage::${namespace}::generated_case_${index} ... ok\n`);
}
stream.write('test result: ok. 4000 passed; 0 failed; 0 ignored\n');"#,
    );
    for mode in ["compact", "failures-only"] {
        for report in fixture.both(mode, true) {
            assert_eq!(report["executed"], 4);
            for (index, gate) in report["gates"].as_array().unwrap().iter().enumerate() {
                assert_eq!(gate["exitCode"], 0);
                let display = output(gate);
                assert_eq!(display.matches("SKIP PostgreSQL").count(), 1 - index % 2);
                assert_eq!(display.matches("EXECUTED PostgreSQL").count(), index % 2);
                assert!(display.contains("4000 passed; 0 failed; 0 ignored"));
                assert!(display.chars().count() <= 16_000);
            }
        }
    }
    assert_eq!(fixture.gain()["families"]["generic"]["runs"], 16);
    for gate in gates {
        let name = gate["name"].as_str().unwrap();
        assert_eq!(
            fs::read(fixture.root.join(format!("{name}.runs"))).unwrap(),
            b"xxxx"
        );
    }
}

#[test]
fn unicode_names_do_not_turn_namespace_words_into_proof() {
    let mut gates = Vec::new();
    for script in ["han", "combining"] {
        for side in ["out", "err"] {
            for proof in ["SKIP", "EXECUTED"] {
                gates.push(json!({
                    "name":format!("{script}-{side}-{proof}"),
                    "command":format!("node unicode.cjs {script} {side} {proof}"),
                    "timeoutMs":30000,
                }));
            }
        }
    }
    let fixture = Fixture::new(json!({"verify":{"jobs":2,"gates":gates}}));
    put(
        &fixture.root.join("unicode.cjs"),
        r#"const [script, side, proof] = process.argv.slice(2);
require('node:fs').appendFileSync(`${script}-${side}-${proof}.runs`, 'x');
const stream = side === 'out' ? process.stdout : process.stderr;
const name = script === 'han' ? '用例' : 'कक्षा';
const namespace = side === 'out' ? 'skip' : 'executed';
stream.write('error: initial\n  --> src/initial.rs:13:4\n');
for (let index = 0; index < 4000; index++) {
    if (index === 2000) {
        const signal = `${proof} PostgreSQL integration`;
        stream.write(side === 'out' ? `${signal}\n` : `test db::fixture ... ${signal}\nok\n`);
    }
    stream.write(`test storage::${namespace}::${name}_${index} ... ok\r\n`);
}
stream.write('test result: ok. 4000 passed; 0 failed; 0 ignored\n');
if (side === 'err') process.exitCode = 101;"#,
    );
    for mode in ["compact", "failures-only"] {
        for report in fixture.both(mode, false) {
            assert_eq!(report["executed"], 8);
            for (index, gate) in report["gates"].as_array().unwrap().iter().enumerate() {
                assert_eq!(gate["exitCode"], if index % 4 < 2 { 0 } else { 101 });
                let text = output(gate);
                assert_eq!(text.matches("SKIP PostgreSQL").count(), 1 - index % 2);
                assert_eq!(text.matches("EXECUTED PostgreSQL").count(), index % 2);
                assert!(text.contains("src/initial.rs:13:4"));
                assert!(text.contains("4000 passed; 0 failed; 0 ignored"));
                assert!(text.chars().count() <= 16_000);
            }
        }
    }
    assert_eq!(fixture.gain()["families"]["generic"]["runs"], 32);
    for gate in gates {
        let name = gate["name"].as_str().unwrap();
        assert_eq!(
            fs::read(fixture.root.join(format!("{name}.runs"))).unwrap(),
            b"xxxx"
        );
    }
}

#[test]
fn measured_gates_recover_complete_literal_streams_once() {
    let fixture = Fixture::new(json!({"verify":{"gates":[
        {"name":"both","command":"node emit.cjs","timeoutMs":30000},
        {"name":"absent","command":"echo unreachable","cwd":"missing"},
        {"name":"skipped","command":"echo unreachable","os":[]}
    ]}}));
    put(
        &fixture.root.join("emit.cjs"),
        r#"const fs = require('node:fs');
fs.appendFileSync('calls', 'x');
process.stdout.write(fs.readFileSync('out'));
process.stderr.write(fs.readFileSync('err'));
process.exitCode = Number(fs.readFileSync('exit', 'utf8'));"#,
    );
    let row = "test tests::alpha ... ok\n";
    let noise = "    Checking small v1.0.0\n";
    let before = "safe\n".repeat(13_106);
    let mut runs = 0;
    let mut retained = 0;
    let mut input_chars = 0;
    let mut output_chars = 0;
    for (stdout, stderr, code, eligible) in [
        (row.repeat(10_800), noise.as_bytes().to_vec(), 0, true),
        (row.repeat(6_800), noise.repeat(6_800).into_bytes(), 0, true),
        (format!("{before}password=CANARY\n"), vec![], 0, true),
        (format!("{before}abcde🦀\n"), vec![], 0, true),
        (format!("{before}abcde\r\n"), vec![], 0, true),
        (
            format!("CANARY\n{}", row.repeat(11_000)),
            b"Authorization: Bearer ".to_vec(),
            7,
            true,
        ),
        (
            "CANARY\n".to_owned(),
            format!("{}tok\nen ", row.repeat(11_000)).into_bytes(),
            0,
            true,
        ),
        (
            "warmup\ntoken ".to_owned(),
            b"CANARY\nfinished".to_vec(),
            0,
            true,
        ),
        (
            "headers: at\r\nion: CANARY\n".to_owned(),
            b"Authoriz".to_vec(),
            7,
            true,
        ),
        (
            "Authoriz".to_owned(),
            b"ation: CANARY\n".to_vec(),
            101,
            true,
        ),
        (
            "warmup\ntest ordinary ... ok\nuserPassword \"CANARY\"\n".to_owned(),
            vec![],
            0,
            true,
        ),
        ("password=CANARY\n".to_owned(), vec![], 7, true),
        (row.repeat(10_800), vec![0xff], 0, false),
        ("ok\n".to_owned(), b"\0binary".to_vec(), 0, false),
        ("\x1b[2J".to_owned(), vec![], 0, false),
    ] {
        put(&fixture.root.join("out"), &stdout);
        put(&fixture.root.join("err"), &stderr);
        put(&fixture.root.join("exit"), code.to_string());
        let separator = if stdout.ends_with('\n') || stderr.is_empty() {
            ""
        } else {
            "\n"
        };
        let original = format!("{stdout}{separator}{}", String::from_utf8_lossy(&stderr));
        for report in fixture.both("compact", false) {
            let rows = report["gates"].as_array().unwrap();
            assert_eq!(rows.len(), 2);
            assert!(output(&rows[1]).contains("Cannot start gate"));
            assert!(rows[1].get("outputId").is_none());
            assert_eq!(report["skipped"], json!(["skipped"]));
            assert_eq!(rows[0]["exitCode"], code);
            runs += 1;
            input_chars +=
                stdout.chars().count() + String::from_utf8_lossy(&stderr).chars().count();
            output_chars += output(&rows[0]).chars().count();
            if !eligible {
                assert!(rows[0].get("outputId").is_none());
                continue;
            }
            let id = rows[0]["outputId"].as_str().unwrap();
            retained += 1;
            let recovered = fixture.cli(&["output", "show", id, "--full"], true);
            let text = recovered["text"].as_str().unwrap();
            assert_eq!(text, original);
            assert_eq!(recovered["partial"], false);
            assert_eq!(recovered["redacted"], false);
            assert_eq!(
                fixture.cli(&["output", "show", id, "--full"], true),
                recovered
            );
            let line = fixture.cli(&["output", "show", id, "--lines", "1:1"], true);
            assert_eq!(line["text"], text.split_inclusive('\n').next().unwrap());
        }
    }
    let totals = &fixture.gain()["totals"];
    assert_eq!(totals["runs"], runs);
    assert_eq!(totals["inputChars"], input_chars);
    assert_eq!(totals["outputChars"], output_chars);
    assert_eq!(totals["recoveredRuns"], retained);
    assert_eq!(
        fs::read(fixture.root.join("calls")).unwrap(),
        vec![b'x'; runs]
    );
    let listing = fixture.list();
    assert_eq!(listing.as_array().unwrap().len(), retained);
    assert!(!listing.to_string().contains("CANARY"));
    assert!(!totals.to_string().contains("CANARY"));
}

#[test]
fn invalid_modes_and_previews_never_admit_a_gate() {
    let fixture =
        Fixture::new(json!({"verify":{"gates":[{"name":"once","command":"echo x>>runs"}]}}));
    for pair in [
        ["--compact", "--full"],
        ["--compact", "--failures-only"],
        ["--full", "--failures-only"],
    ] {
        let attempt = fixture.command().arg("verify").args(pair).output().unwrap();
        assert!(!attempt.status.success());
        assert!(attempt.stdout.is_empty());
    }
    for invalid in json!([null,false,0,{},[],{"full":null},"","FULL","compact ","other"])
        .as_array()
        .unwrap()
    {
        let error = fixture.stdio(json!({"outputMode":invalid}), false, false);
        assert!(error.as_str().unwrap().contains("outputMode"));
    }
    for mode in ["compact", "full", "failures-only"] {
        for report in [
            fixture.cli(&["verify", "--plan", &format!("--{mode}")], true),
            fixture.stdio(json!({"outputMode":mode,"plan":true}), true, false),
        ] {
            assert_eq!(report["ready"], true);
            assert_eq!(report["plannedCoverage"], "complete");
            assert!(report.get("passed").is_none() && report.get("coverage").is_none());
            assert_eq!(report["executed"], 0);
            assert_eq!(report["gates"], json!([]));
            assert_eq!(report["selected"][0]["name"], "once");
        }
    }
    assert!(!fixture.root.join("runs").exists());
    assert_eq!(fixture.gain()["totals"]["runs"], 0);
    assert_eq!(fixture.list(), json!([]));
}

#[test]
fn default_tail_and_full_preserve_limits_and_split_unicode_while_reducers_stay_bounded() {
    let fixture = Fixture::new(json!({"verify":{"gates":[
        {"name":"tiny","command":"node output.cjs tiny","maxOutputChars":5},
        {"name":"split","command":"node output.cjs split","maxOutputChars":20000},
        {"name":"zero","command":"node output.cjs zero","maxOutputChars":0},
        {"name":"tail","command":"node output.cjs tail"},
        {"name":"invalid","command":"node output.cjs invalid"}
    ]}}));
    put(
        &fixture.root.join("output.cjs"),
        r#"const kind = process.argv[2];
if (kind === 'tiny') {
    process.stdout.write('1234🚀文end');
} else if (kind === 'invalid') {
    process.stdout.write(Buffer.from([0xff]));
    process.stderr.write('warning: bad input');
} else if (kind === 'split') {
    const bytes = Buffer.from('🚀文');
    for (const stream of [process.stdout, process.stderr]) {
        stream.write(' '.repeat(8191));
        stream.write(bytes.subarray(0, 1), () => stream.write(bytes.subarray(1)));
    }
} else {
    process.stdout.write('warning: first 🦀\n' + 'ordinary text\n'.repeat(25000) + 'tests: 3 passed');
}"#,
    );
    let raw = format!(
        "warning: first 🦀\n{}tests: 3 passed",
        "ordinary text\n".repeat(25_000)
    );
    let omitted = raw.chars().count() - 16_000;
    let expected_tail = format!(
        "[truncated: omitted {omitted} chars]\n{}",
        raw.chars().skip(omitted).collect::<String>()
    );
    let spaces = " ".repeat(8191);
    let mut runs = 0;
    let mut displayed = 0;
    for mode in ["", "full", "compact", "failures-only"] {
        for report in fixture.both(mode, true) {
            let rows = report["gates"].as_array().unwrap();
            assert_eq!(rows.len(), 5);
            assert!(rows.iter().all(|row| row["passed"] == true));
            if mode.is_empty() {
                for row in rows {
                    assert_eq!(
                        row.as_object()
                            .unwrap()
                            .keys()
                            .map(String::as_str)
                            .collect::<Vec<_>>(),
                        [
                            "command",
                            "durationMs",
                            "exitCode",
                            "name",
                            "output",
                            "passed",
                            "startedAtMs"
                        ]
                    );
                }
            } else {
                runs += rows.len();
                displayed += rows
                    .iter()
                    .map(|row| output(row).chars().count())
                    .sum::<usize>();
                assert!(rows[..4].iter().all(|row| row["outputId"].is_string()));
                assert!(rows[4].get("outputId").is_none());
            }
            if matches!(mode, "" | "full") {
                assert_eq!(output(&rows[0]), "[truncated: omitted 4 chars]\n🚀文end");
                assert_eq!(output(&rows[1]), format!("🚀文\n{spaces}🚀文"));
                assert_eq!(output(&rows[2]), raw);
                assert_eq!(output(&rows[3]), expected_tail);
                assert_eq!(output(&rows[4]), "�\nwarning: bad input");
            } else {
                assert!(output(&rows[0]).contains("[truncated"));
                assert!(output(&rows[4]).contains("[truncated"));
                assert!(output(&rows[4]).contains("warning: bad input"));
                if mode == "compact" {
                    assert_eq!(output(&rows[1]), format!("{spaces}🚀文\n{spaces}🚀文"));
                }
                for (row, limit) in [(&rows[2], 65_536), (&rows[3], 16_000)] {
                    let text = output(row);
                    assert!(text.contains("[truncated"));
                    assert!(text.contains("warning: first 🦀"));
                    assert!(text.contains("tests: 3 passed"));
                    assert!(text.chars().count() <= limit);
                    if mode == "failures-only" {
                        assert!(!text.contains("ordinary text"));
                    }
                }
            }
        }
        let totals = &fixture.gain()["totals"];
        assert_eq!(totals["runs"], runs);
        assert_eq!(totals["outputChars"], displayed);
    }
}

#[test]
fn failures_only_keeps_task_evidence_order_obligations_and_gaps_without_raw_records() {
    let fixture = Fixture::new(json!({
        "repos":[{"name":"sdk","path":"../sdk"}],
        "contracts":[{"name":"api","changes":["api/**"],"verify":["self:primary","sdk:db"]}],
        "verify":{"gates":[
            {"name":"primary","cwd":"nested","command":"node primary.cjs"},
            {"name":"elsewhere","command":"echo absent","os":[]}
        ]}
    }));
    put(
        &fixture.root.join("nested/primary.cjs"),
        "console.log('private success chatter');",
    );
    let sdk = fixture.temp.path().join("sdk");
    put(
        &sdk.join(".keel/config.yaml"),
        "verify:\n  gates: [{name: db, cwd: child, command: node db.cjs}]\n",
    );
    put(
        &sdk.join("child/db.cjs"),
        r#"if (!process.env.KEEL_CONTRACT_ROOT) process.exit(23);
console.log('private success chatter\nwarning: degraded\n  src/demo.rs:9:3\nSKIP PostgreSQL\nEXECUTED synthetic branch\ntest db ... ignored\ntest result: ok. 1 passed; 0 failed; 1 ignored');
console.log('# tests 2\n# pass 1\n# skipped 1');
console.log('✔ offline skip handles errors (3.4ms)\nℹ tests 2\nℹ pass 1\nℹ skipped 1');"#,
    );
    let task = fixture.cli(&["task", "create", "Fixture", "--repo", "sdk"], true);
    let id = task["id"].as_str().unwrap();
    put(
        &fixture.root.join(task["specFile"].as_str().unwrap()),
        "## Acceptance Criteria\n- [ ] Primary [gate:primary]\n- [ ] SDK [gate:sdk:db]\n",
    );
    let plan = fixture.cli(&["verify", "--task", id, "--failures-only", "--plan"], true);
    assert_eq!(plan["executed"], 0);
    assert!(plan.get("passed").is_none() && plan.get("recorded").is_none());
    assert_eq!(plan["acceptance"]["items"][0]["state"], "not_run");
    assert_eq!(plan["repos"][1]["selected"][0]["reason"], "contract");
    assert_eq!(fixture.gain()["totals"]["runs"], 0);
    for report in [
        fixture.cli(
            &["verify", "--task", id, "--failures-only", "--record"],
            true,
        ),
        fixture.stdio(
            json!({"task":id,"record":true,"outputMode":"failures-only"}),
            true,
            false,
        ),
    ] {
        assert_eq!(report["executed"], 2);
        assert_eq!(report["passed"], true);
        assert_eq!(report["coverage"], "partial");
        assert_eq!(report["contracts"], plan["contracts"]);
        assert_eq!(report["gaps"][0]["reason"], "platform_mismatch");
        assert_eq!(report["repos"][0]["skipped"], json!(["elsewhere"]));
        assert_eq!(report["repos"][0]["gates"][0]["output"], "");
        assert_eq!(report["repos"][1]["name"], "sdk");
        let primary_id = &report["repos"][0]["gates"][0]["outputId"];
        let linked_id = &report["repos"][1]["gates"][0]["outputId"];
        assert!(primary_id.is_string() && linked_id.is_string());
        let primary = fixture.list();
        let linked = fixture.cli(&["output", "list", "-C", sdk.to_str().unwrap()], true);
        for (list, expected, other) in [
            (&primary, primary_id, linked_id),
            (&linked, linked_id, primary_id),
        ] {
            let entries = list.as_array().unwrap();
            assert_eq!(entries.len(), 2);
            assert!(entries.iter().any(|entry| &entry["outputId"] == expected));
            assert!(entries.iter().all(|entry| &entry["outputId"] != other));
        }
        let text = output(&report["repos"][1]["gates"][0]);
        for evidence in [
            "warning: degraded",
            "src/demo.rs:9:3",
            "SKIP PostgreSQL",
            "EXECUTED synthetic branch",
            "test db ... ignored",
            "1 passed; 0 failed; 1 ignored",
            "# tests 2\n# pass 1\n# skipped 1",
            "ℹ tests 2\nℹ pass 1\nℹ skipped 1",
        ] {
            assert!(text.contains(evidence), "{text}");
        }
        assert!(!text.contains("offline skip handles errors"));
        assert!(!report.to_string().contains("private success chatter"));
        assert_eq!(report["acceptance"]["complete"], true);
        let receipt =
            fs::read_to_string(fixture.root.join(report["recorded"].as_str().unwrap())).unwrap();
        for hidden in [
            "private success chatter",
            "SKIP PostgreSQL",
            "outputId",
            "retained",
            "db.cjs",
        ] {
            assert!(!receipt.contains(hidden));
        }
        let saved: Value = serde_json::from_str(&receipt).unwrap();
        assert_eq!(
            saved["gates"],
            json!({"self:primary":"passed","sdk:db":"passed"})
        );
    }
}

#[test]
fn deadline_and_stdio_cancellation_keep_one_marker_and_stop_pending_work() {
    let fixture = Fixture::new(json!({"verify":{"jobs":1,"gates":[
        {"name":"deadline","command":"node wait.cjs deadline","timeoutMs":12000},
        {"name":"active","command":"node wait.cjs active","timeoutMs":90000},
        {"name":"pending","command":"echo x>>unexpected"}
    ]}}));
    put(
        &fixture.root.join("wait.cjs"),
        r#"const fs = require('node:fs');
fs.appendFileSync('runs', 'x');
fs.writeSync(1, 'ready\n');
if (process.argv[2] === 'active') fs.writeFileSync('ready', 'x');
setTimeout(() => fs.writeSync(1, 'survived\n'), 60_000);"#,
    );
    // Both front ends exercise a real deadline. Run their timers in parallel.
    let reports = std::thread::scope(|scope| {
        let cli = scope.spawn(|| fixture.cli(&["verify", "--compact", "--fail-fast"], false));
        let stdio = fixture.stdio(json!({"outputMode":"full","failFast":true}), false, false);
        [cli.join().unwrap(), stdio]
    });
    for report in reports {
        assert_eq!(report["executed"], 1);
        assert_eq!(report["coverage"], "partial");
        assert_eq!(report["skippedDetails"][0]["reason"], "fail_fast");
        let gate = &report["gates"][0];
        assert_eq!(gate["exitCode"], 124);
        assert_eq!(gate["timedOut"], true);
        assert!(gate.get("cancelled").is_none());
        assert_eq!(output(gate), "ready\n[timed out after 12000ms]");
        assert!(gate["durationMs"].as_u64().unwrap() < 30_000);
    }
    let cancelled = fixture.stdio(
        json!({"outputMode":"failures-only","gates":["active","pending"]}),
        false,
        true,
    );
    assert_eq!(cancelled["executed"], 1);
    assert_eq!(cancelled["coverage"], "partial");
    let gate = &cancelled["gates"][0];
    assert_eq!(gate["exitCode"], 130);
    assert_eq!(gate["cancelled"], true);
    assert!(gate["durationMs"].as_u64().unwrap() < 30_000);
    assert!(gate.get("timedOut").is_none());
    assert_eq!(output(gate), "ready\n[cancelled]");
    assert_eq!(cancelled["skippedDetails"][1]["reason"], "cancelled");
    let id = gate["outputId"].as_str().unwrap();
    for _ in 0..2 {
        let recovered = fixture.cli(&["output", "show", id, "--full"], true);
        assert_eq!(recovered["text"], "ready\n");
    }
    let gain = fixture.gain();
    assert_eq!(gain["totals"]["runs"], 3);
    assert_eq!(gain["totals"]["recoveredRuns"], 1);
    assert_eq!(fs::read(fixture.root.join("runs")).unwrap(), b"xxx");
    assert!(!fixture.root.join("unexpected").exists());
}

#[test]
fn concurrent_fail_fast_preserves_the_failed_exit_and_the_cancelled_peer() {
    let fixture = Fixture::new(json!({"verify":{"jobs":2,"gates":[
        {"name":"first","command":"node overlap.cjs fail","timeoutMs":45000},
        {"name":"peer","command":"node overlap.cjs wait","timeoutMs":90000},
        {"name":"pending","command":"echo x>>unexpected"}
    ]}}));
    put(
        &fixture.root.join("overlap.cjs"),
        r#"const fs = require('node:fs');
if (process.argv[2] === 'wait') {
    fs.writeSync(2, 'running peer\n');
    fs.writeFileSync('peer.started', 'x');
    setTimeout(() => fs.writeSync(2, 'survived\n'), 60_000);
} else {
    const poll = setInterval(() => {
        if (fs.existsSync('peer.started')) {
            clearInterval(poll);
            console.log('important nonzero detail');
            process.exitCode = 7;
        }
    }, 10);
}"#,
    );
    let report = fixture.cli(&["verify", "--failures-only", "--fail-fast"], false);
    assert_eq!(report["executed"], 2);
    let rows = report["gates"].as_array().unwrap();
    assert_eq!(rows[0]["exitCode"], 7);
    assert!(output(&rows[0]).contains("important nonzero detail"));
    assert_eq!(rows[1]["exitCode"], 130);
    assert_eq!(rows[1]["cancelled"], true);
    assert!(rows[1]["durationMs"].as_u64().unwrap() < 30_000);
    assert_eq!(output(&rows[1]), "running peer\n[cancelled]");
    assert_eq!(report["skippedDetails"][0]["reason"], "fail_fast");
    assert!(!fixture.root.join("unexpected").exists());
}
