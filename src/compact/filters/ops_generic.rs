use super::{CompactConfig, Output, is_proof_or_critical, truncate_line};
use regex::{
    Regex,
    bytes::{RegexSet, RegexSetBuilder},
};
use serde_json::Value;
use std::sync::LazyLock;

fn patterns(expressions: &[String]) -> Result<RegexSet, regex::Error> {
    // Keel builds regex without Unicode character tables. Fall back to
    // ASCII character classes for user patterns containing \s, \d, \b, etc.
    RegexSet::new(expressions).or_else(|_| RegexSetBuilder::new(expressions).unicode(false).build())
}

pub(super) fn custom(hint: &str, text: &str, c: &CompactConfig) -> Option<Output> {
    if hint.is_empty() {
        return None;
    }
    for filter in &c.custom_filters {
        if filter.match_command.is_empty()
            || !patterns(std::slice::from_ref(&filter.match_command))
                .is_ok_and(|r| r.is_match(hint.as_bytes()))
        {
            continue;
        }
        let (Ok(strip), Ok(keep)) = (patterns(&filter.strip_lines), patterns(&filter.keep_lines))
        else {
            // An invalid allowlist must not be treated as an empty selection.
            return Some(Output::default());
        };
        let mut out = Output::default();
        for line in text.lines() {
            if !is_proof_or_critical(line)
                && (strip.is_match(line.as_bytes())
                    || !keep.is_empty() && !keep.is_match(line.as_bytes()))
            {
                out.omitted += 1;
            } else {
                out.line(line, filter.max_line_chars.unwrap_or(c.max_line_chars));
            }
        }
        if filter.max_lines.is_some() || filter.head_lines.is_some() || filter.tail_lines.is_some()
        {
            let max = filter.max_lines.unwrap_or(usize::MAX);
            let tail = filter.tail_lines.unwrap_or(0).min(max);
            let head = filter
                .head_lines
                .unwrap_or_else(|| {
                    if filter.max_lines.is_some() {
                        max - tail
                    } else {
                        0
                    }
                })
                .min(max - tail);
            out.window(head, tail);
        }
        return Some(out);
    }
    None
}

pub(super) fn ops(
    program: &str,
    args: &[&str],
    text: &str,
    code: Option<i32>,
    c: &CompactConfig,
) -> Output {
    match program {
        "gh" | "glab" => markdown(text, c),
        "journalctl" => generic(text, c),
        _ if args.contains(&"logs") => generic(text, c),
        "docker" if args.contains(&"build") || args.contains(&"buildx") => docker_build(text, code),
        _ if args.iter().any(|v| {
            matches!(
                *v,
                "ps" | "images" | "stats" | "get" | "top" | "events" | "list" | "ls"
            )
        }) =>
        {
            table(text, c)
        }
        _ => generic(text, c),
    }
}

pub(super) fn table(text: &str, c: &CompactConfig) -> Output {
    static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" {2,}|[ \t]*\t[ \t]*").unwrap());
    static SHA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u)\b(?:sha256:)?([0-9a-fA-F]{12})[0-9a-fA-F]{52}\b").unwrap()
    });
    let mut out = Output::default();
    let mut more = 0;
    for row in text.lines() {
        if row.trim().is_empty() {
            out.omitted += 1;
        } else if is_proof_or_critical(row) {
            out.push(row);
        } else if out.lines.len() > c.max_fs_entries {
            more += 1;
        } else {
            let tight = SPACE.replace_all(row.trim(), "\t");
            let short = SHA.replace_all(&tight, "$1");
            out.clipped |= short.len() < tight.len();
            out.push(short.into_owned());
        }
    }
    if more > 0 {
        out.push(format!("(+{more} more rows)"));
        out.omitted += more;
    }
    out
}

fn docker_build(text: &str, code: Option<i32>) -> Output {
    let mut out = Output::default();
    let failed = code.is_some_and(|v| v != 0) || text.lines().any(is_proof_or_critical);
    // BuildKit interleaves progress from independent stages. Match the
    // failing step by its #id, even if a different stage just completed.
    let mut steps = std::collections::HashMap::new();
    for row in text.lines() {
        let line = row.trim();
        let id = line.split_whitespace().next().unwrap_or_default();
        let step = line.starts_with("Step ") || line.starts_with('#') && line.contains(" [");
        if is_proof_or_critical(row) {
            if let Some(step) = steps.remove(if id.starts_with('#') { id } else { "Step" }) {
                out.push(step);
                out.omitted -= 1;
            }
            out.push(row);
        } else if step {
            steps.insert(id, row);
            out.omitted += 1;
        } else if line.contains("naming to ")
            || line.contains("Successfully tagged")
            || line.contains("writing image")
            || line.starts_with("Successfully built")
        {
            out.push(row);
        } else if line.contains("CACHED")
            || line.contains("transferring ")
            || line.starts_with("--->")
            || line.contains("sha256:")
            || line.contains(" DONE")
            || !failed && line.starts_with('#')
            || line.is_empty()
        {
            if line.ends_with("CACHED") || line.contains(" DONE") {
                steps.remove(id);
            }
            out.omitted += 1;
        } else {
            out.push(row);
        }
    }
    out
}

fn markdown(text: &str, c: &CompactConfig) -> Output {
    static BADGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:\[)?!\[[^]]*\]\([^)]+\)(?:\]\([^)]+\))?").unwrap());
    let mut out = Output::default();
    let mut comment = false;
    let mut heading = None;
    let mut table_rows = 0;
    for row in text.lines() {
        let mut rest = row;
        let mut visible = String::new();
        while !rest.is_empty() {
            if comment {
                if let Some((_, after)) = rest.split_once("-->") {
                    comment = false;
                    rest = after;
                } else {
                    break;
                }
            } else if let Some((before, after)) = rest.split_once("<!--") {
                visible.push_str(before);
                rest = after;
                comment = true;
            } else {
                visible.push_str(rest);
                break;
            }
        }
        let pinned = is_proof_or_critical(row);
        let body = BADGE.replace_all(visible.trim(), "");
        if !pinned {
            if body.trim().is_empty() {
                out.omitted += 1;
                continue;
            }
            if body.starts_with('#') {
                if heading.replace(body.into_owned()).is_some() {
                    out.omitted += 1;
                }
                continue;
            }
            if body.starts_with('|') {
                table_rows += 1;
                if table_rows > 4 {
                    out.omitted += 1;
                    continue;
                }
            } else {
                table_rows = 0;
            }
        }
        if let Some(h) = heading.take() {
            out.push(h);
        }
        if pinned {
            out.push(row);
        } else {
            out.line(&body, c.max_line_chars);
        }
    }
    if heading.is_some() {
        out.omitted += 1;
    }
    out
}

fn contains_signal(value: &Value) -> bool {
    match value {
        Value::String(s) => is_proof_or_critical(s),
        Value::Array(a) => a.iter().any(contains_signal),
        Value::Object(obj) => obj
            .iter()
            .any(|(k, v)| is_proof_or_critical(k) || contains_signal(v)),
        _ => false,
    }
}

fn sample(value: &mut Value, width: usize) -> bool {
    let mut changed = false;
    match value {
        Value::Array(items) => {
            let n = items.len();
            let mut dropped = 0;
            let mut kept = Vec::new();
            for (i, mut item) in items.drain(..).enumerate() {
                if i >= 3 && i + 1 < n && !contains_signal(&item) {
                    dropped += 1;
                } else {
                    changed |= sample(&mut item, width);
                    kept.push(item);
                }
            }
            if dropped > 0 {
                kept.insert(3, Value::String(format!("... (+{dropped} items)")));
                changed = true;
            }
            *items = kept;
        }
        Value::Object(obj) => {
            let n = obj.len();
            let mut seen = 0;
            obj.retain(|k, v| {
                seen += 1;
                if is_proof_or_critical(k) {
                    return true;
                }
                if seen > 16 && !contains_signal(v) {
                    return false;
                }
                changed |= sample(v, width);
                true
            });
            if obj.len() < n {
                let mut key = "...".to_string();
                while obj.contains_key(&key) {
                    key.push('.');
                }
                obj.insert(key, Value::String(format!("(+{} fields)", n - obj.len())));
                changed = true;
            }
        }
        Value::String(s) if !is_proof_or_critical(s) => {
            let clipped = truncate_line(s, width);
            if let std::borrow::Cow::Owned(short) = clipped {
                *s = short;
                changed = true;
            }
        }
        _ => {}
    }
    changed
}

fn json(text: &str, c: &CompactConfig) -> Option<Output> {
    if !text.trim_start().starts_with(['[', '{', '"']) {
        return None;
    }
    // Duplicate keys can hide a diagnostic when parsing directly to Value.
    let mut value = crate::hook::strict::decode(text.as_bytes()).ok()?;
    if text.chars().nth(1500).is_none() {
        return Some(Output::default());
    }
    let label = match &value {
        Value::Array(items) => {
            let keys = items
                .first()
                .and_then(Value::as_object)
                .map(|o| o.keys().take(12).cloned().collect::<Vec<_>>().join(", "));
            format!(
                "{} items{}",
                items.len(),
                keys.map(|s| format!(", fields: {s}")).unwrap_or_default()
            )
        }
        Value::Object(obj) => format!("{} fields", obj.len()),
        _ => "string".to_owned(),
    };
    let clipped = sample(&mut value, c.max_line_chars);
    Some(Output {
        lines: vec![format!("[json: {label}]"), value.to_string()],
        clipped,
        omitted: text.lines().count().saturating_sub(1),
    })
}

// Keep HTTP status codes, paths and message text in the key. Only volatile
// timestamp, PID and explicit request identifiers can vary between repeats.
fn log_parts(row: &str) -> (&str, &str) {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^\[?((?:[0-9]{4}-[0-9]{2}-[0-9]{2}[T ]|[A-Z][a-z]{2} +[0-9]{1,2} )?",
            r"[0-9]{2}:[0-9]{2}:[0-9]{2}(?:[.,][0-9]+)?(?:Z|[-+][0-9]{2}:?[0-9]{2})?)\]?[ \t]+"
        ))
        .unwrap()
    });
    if let Some(cap) = STAMP.captures(row) {
        (
            cap.get(1).unwrap().as_str(),
            &row[cap.get(0).unwrap().end()..],
        )
    } else {
        ("", row)
    }
}

pub(super) fn generic(text: &str, c: &CompactConfig) -> Output {
    static VOLATILE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u)\b(pid|request_id|requestId|trace_id|req)[=:][a-zA-Z0-9-]+|\[[0-9]+\]:")
            .unwrap()
    });
    if let Some(out) = json(text, c) {
        return out;
    }
    let mut out = Output::default();
    let mut rows = text.lines().peekable();
    while let Some(row) = rows.next() {
        if is_proof_or_critical(row) {
            out.push(row);
            continue;
        }
        let (first, body) = log_parts(row);
        let key = VOLATILE.replace_all(body, "$1=#");
        let mut last = first;
        let mut n = 1;
        while let Some(&next) = rows.peek() {
            if is_proof_or_critical(next) {
                break;
            }
            let (stamp, msg) = log_parts(next);
            if !(body.trim().is_empty() && msg.trim().is_empty())
                && (first.is_empty() != stamp.is_empty()
                    || VOLATILE.replace_all(msg, "$1=#") != key)
            {
                break;
            }
            rows.next();
            last = stamp;
            n += 1;
        }
        out.omitted += n - 1;
        if n == 1 || body.trim().is_empty() {
            out.line(row, c.max_line_chars);
        } else {
            let range = if first.is_empty() {
                String::new()
            } else {
                format!(" [{first}..{last}]")
            };
            out.push(format!(
                "{} ×{n}{range}",
                truncate_line(body, c.max_line_chars)
            ));
        }
    }
    if out.lines.len() > c.max_generic_lines {
        out.cluster();
        let head = (c.max_generic_lines / 2).min(20);
        let tail = (c.max_generic_lines - head).min(25);
        out.window(head, tail);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{Family, compress, fixture, measure};
    use super::*;

    #[test]
    fn tables_keep_abnormal_rows_outside_the_sample() {
        let mut pods="NAME                                      READY   STATUS           RESTARTS         AGE\n".to_owned();
        let mut docker="CONTAINER ID                                                          IMAGE                       STATUS                NAMES\n".to_owned();
        for i in 0..250 {
            pods.push_str(&format!("api-worker-{i:04}-f7a9b                       1/1     Running          0                3h\n"));
            docker.push_str(&format!(
                "sha256:{i:012x}{i:052x}      example/server:v3           Up 3 hours            api-{i}\n"
            ));
        }
        pods.push_str("auth-service                              0/1     CrashLoopBackOff  27               7m\n");
        docker.push_str("bad-container     app:latest      Exited (43)     frontend\n");
        for cmd in [
            "docker ps",
            "docker compose ps",
            "docker images",
            "docker stats --no-stream",
        ] {
            let display = fixture(
                Family::OpsTable,
                cmd,
                &docker,
                0,
                70,
                &[
                    "000000000000\texample/server:v3",
                    "Exited (43)",
                    "(+190 more rows)",
                ],
            );
            assert!(!display.contains("sha256:"));
        }
        for cmd in [
            "kubectl get pods",
            "kubectl top pods",
            "kubectl events",
            "helm list",
        ] {
            fixture(
                Family::OpsTable,
                cmd,
                &pods,
                0,
                70,
                &[
                    "NAME\tREADY\tSTATUS",
                    "api-worker-0001",
                    "(+190 more rows)",
                    "auth-service",
                    "CrashLoopBackOff",
                ],
            );
        }
    }

    #[test]
    fn docker_build_preserves_tags_and_failed_steps() {
        let interleaved = "#5 [build 2/4] RUN make check\n#8 [runtime 1/3] COPY app /app\n#8 CACHED\n#5 ERROR: exit 2\n";
        assert_eq!(
            docker_build(interleaved, Some(1)).lines,
            ["#5 [build 2/4] RUN make check", "#5 ERROR: exit 2"]
        );
        let mut raw = String::new();
        for i in 0..100 {
            raw.push_str(&format!("#{i} [builder {i}/100] COPY lib/{i} ./lib/\n#{i} transferring context: 12.10kB done\n#{i} CACHED\n"));
        }
        let tag = "#101 naming to docker.io/example/server:dev done";
        fixture(
            Family::Generic,
            "docker build .",
            &format!("{raw}{tag}\n"),
            0,
            75,
            &[tag],
        );
        let fail = "#101 [builder 100/100] RUN make check\n#101 ERROR: process exited with code 2\nerror: package not found";
        fixture(
            Family::Generic,
            "docker buildx build .",
            &format!("{raw}{fail}\n"),
            1,
            75,
            &[fail],
        );
    }

    #[test]
    fn logs_preserve_ranges_http_failures_and_stack_frames() {
        let mut raw = String::new();
        for i in 0..400 {
            raw.push_str(&format!(
                "2026-12-18T12:{:02}:{:02}Z INFO request_id={i} GET /health 200\n",
                i / 60,
                i % 60
            ));
        }
        let errors = "2026-12-18T12:07:00Z WARN high latency\nGET /health 503\nERROR checkout rejected\n    at checkout (src/api.js:15:7)\nFATAL database unavailable\nSKIP replicas\nEXECUTED health\n";
        raw.push_str(errors);
        for cmd in [
            "docker logs api",
            "kubectl logs service",
            "journalctl -u api",
            "other",
        ] {
            fixture(
                Family::Log,
                cmd,
                &raw,
                1,
                80,
                &[
                    "GET /health 200 ×400 [2026-12-18T12:00:00Z..2026-12-18T12:06:39Z]",
                    errors,
                ],
            );
        }
    }

    #[test]
    fn pr_view_strips_bot_markup_but_preserves_findings() {
        let mut raw="title: Fix parser\n<!-- generated by build bot\nplease edit in CI\n-->\n## Empty\n\n## Changes\nFix array handling.\n[![CI](https://img.shields.io/badge/ci-ok)](https://example.org/runs)\n".to_owned();
        for i in 0..230 {
            raw.push_str(&format!(
                "| Bot package {i} | unchanged | https://example.org/check/{i} |\n"
            ));
        }
        raw.push_str("| frontend | FAILED | lint TS2222 |\nEXECUTED smoke check\n");
        let display = fixture(
            Family::Generic,
            "gh pr view",
            &raw,
            0,
            75,
            &[
                "title: Fix parser",
                "## Changes",
                "Fix array handling.",
                "FAILED | lint TS2222",
                "EXECUTED smoke check",
            ],
        );
        assert!(
            !display.contains("shields.io")
                && !display.contains("generated by")
                && !display.contains("Empty")
        );
    }

    #[test]
    fn generic_window_preserves_order_and_exact_omission_count() {
        let mut raw = String::new();
        for i in 0..320 {
            if i == 175 {
                raw.push_str("ERROR bad configuration\nSKIP auth\nEXECUTED db\n");
            }
            raw.push_str(&format!("unique ordinary output for worker {i}\n"));
        }
        raw.push_str(&"same row\n".repeat(120));
        let result = compress(Family::Generic, None, &raw, Some(1), &Default::default());
        measure(
            "generic noisy log",
            &raw,
            &result,
            60,
            &[
                "worker 19\n[... 155 lines omitted ...]\nERROR bad configuration\nSKIP auth\nEXECUTED db",
                "worker 319",
                "same row ×120",
            ],
        );
        assert_eq!(result.omitted_lines, 395);
        assert!(result.truncated);
        let raw = format!("{}\n", "🦀".repeat(10_000));
        let result = compress(Family::Generic, None, &raw, None, &Default::default());
        assert!(
            result.truncated && result.omitted_lines == 0 && result.display.chars().count() == 201
        );
    }

    #[test]
    fn json_samples_arrays_even_when_diagnostics_occur_in_the_middle() {
        let mut data: Vec<_> = (0..250)
            .map(|i| serde_json::json!({"id":i,"name":format!("item-{i}"),"tags":["tag1","tag2"]}))
            .collect();
        data[70] = serde_json::json!({"error":"failed to load item"});
        data[81] = serde_json::json!({"proof":"EXECUTED payments"});
        data[82] = serde_json::json!({"proof":"SKIP database"});
        let raw = serde_json::to_string(&data).unwrap();
        let result = fixture(
            Family::Generic,
            "read-records",
            &raw,
            0,
            80,
            &[
                "250 items, fields: id, name, tags",
                "item-0",
                "item-1",
                "item-2",
                "item-249",
                "... (+243 items)",
                "failed to load item",
                "EXECUTED payments",
                "SKIP database",
            ],
        );
        assert!(!result.contains("item-88"));
        let small = serde_json::json!({"input":"long text ".repeat(120)}).to_string();
        assert!(!compress(Family::Json, None, &small, None, &Default::default()).applied);
        let nested = serde_json::json!({"rows":data,"code":"abc".repeat(1000)}).to_string();
        fixture(
            Family::Json,
            "json",
            &nested,
            0,
            80,
            &["item-249", "failed to load item", "EXECUTED payments"],
        );
    }

    #[test]
    fn toml_custom_filters_are_scoped_and_cannot_suppress_proofs() {
        let config: CompactConfig = toml::from_str(
            r#"
            [[custom_filters]]
            name = "pipeline"
            match_command = '^my-tool\s+build\b'
            strip_lines = ['^DEBUG','^result: ignore','^ERROR']
            keep_lines = ['^result:']
            max_lines = 4
            head_lines = 2
            tail_lines = 2
            max_line_chars = 24
        "#,
        )
        .unwrap();
        let mut raw = String::new();
        for i in 0..200 {
            raw.push_str(&format!(
                "DEBUG chunk {i}\ntrace: loading {i}\nresult: ignore {i}\nresult: row-{i} {}\n",
                "x".repeat(50)
            ));
            if i == 90 {
                raw.push_str(
                    "ERROR full diagnostic beyond the width limit\nSKIP auth\nEXECUTED cleanup\n",
                );
            }
        }
        let result = compress(
            Family::Generic,
            Some("my-tool build --fast"),
            &raw,
            Some(1),
            &config,
        );
        measure(
            "custom TOML",
            &raw,
            &result,
            85,
            &[
                "row-0 ",
                "row-1 ",
                "row-198 ",
                "row-199 ",
                "ERROR full diagnostic beyond the width limit",
                "SKIP auth",
                "EXECUTED cleanup",
            ],
        );
        assert!(
            !result.display.contains("ignore")
                && !result.display.contains("DEBUG")
                && !result.display.contains("trace:")
        );
        assert_eq!(result.display.lines().next().unwrap().chars().count(), 24);
        let mut invalid = config;
        invalid.custom_filters[0].keep_lines.push("[".into());
        assert!(!compress(Family::Generic, Some("my-tool build"), &raw, None, &invalid).applied);
        assert!(
            compress(Family::Generic, Some("other"), &raw, None, &invalid)
                .display
                .contains("DEBUG")
        );
    }
}
