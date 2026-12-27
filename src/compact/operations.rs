use super::Family;
use super::developer::{Validator, count, duration, literal, options, path};
use super::formats::Kind;
use regex::Regex;
use std::sync::LazyLock;

fn name(word: &str) -> bool {
    let word = literal(word);
    word.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn pair(word: &str) -> bool {
    word.split_once('/')
        .is_some_and(|(left, right)| name(left) && name(right))
}

fn selector(word: &str) -> bool {
    literal(word).split(',').all(|part| {
        part.split_once('=')
            .is_some_and(|(key, value)| (name(key) || pair(key)) && name(value))
    })
}

fn limit(value: &str) -> bool {
    value.bytes().all(|byte| byte.is_ascii_digit())
        && value
            .parse::<u16>()
            .is_ok_and(|lines| (1..=10_000).contains(&lines))
}

fn present(args: &[&str], flags: &[&str]) -> bool {
    args.iter()
        .any(|word| flags.contains(&word.split('=').next().unwrap_or_default()))
}

fn parse<'arg>(
    args: &[&'arg str],
    flags: &str,
    values: &[(&str, Validator)],
) -> Option<Vec<&'arg str>> {
    let mut positional = Vec::new();
    options(args, flags, values, |word| {
        if word.starts_with('-') {
            return false;
        }
        positional.push(word);
        true
    })
    .then_some(positional)
}

fn names(args: &[&str]) -> bool {
    args.iter().all(|word| name(word))
}

fn bounded_lines<'arg>(args: &[&'arg str], long: &str, short: bool) -> Option<Vec<&'arg str>> {
    let mut normalized = Vec::with_capacity(args.len() + 1);
    let mut found = false;
    for &word in args {
        if short && let Some(value) = word.strip_prefix("-n") {
            if found {
                return None;
            }
            found = true;
            normalized.push("-n");
            if !value.is_empty() {
                if !limit(value) {
                    return None;
                }
                normalized.push(value);
            }
            continue;
        }
        if word.split('=').next() == Some(long) {
            if found {
                return None;
            }
            found = true;
        }
        normalized.push(word);
    }
    found.then_some(normalized)
}

fn container_logs(args: &[&str], compose: bool) -> Option<Family> {
    let switches = if compose {
        "-t --timestamps --no-color --no-log-prefix"
    } else {
        "-t --timestamps"
    };
    let rest = bounded_lines(args, "--tail", true)?;
    let targets = parse(
        &rest,
        switches,
        &[
            ("-n", limit),
            ("--tail", limit),
            ("--since", duration),
            ("--until", duration),
        ],
    )?;
    ((compose || targets.len() == 1) && names(&targets)).then_some(Family::OpsLog)
}

fn yaml(word: &str) -> bool {
    path(word) && (literal(word).ends_with(".yaml") || literal(word).ends_with(".yml"))
}

fn compose(mut args: &[&str]) -> Option<Family> {
    loop {
        args = match args {
            ["-f" | "--file", file, rest @ ..] if yaml(file) => rest,
            ["-p" | "--project-name", project, rest @ ..] if name(project) => rest,
            ["--profile", profile, rest @ ..] if name(profile) => rest,
            _ => break,
        };
    }
    let allowed = match args {
        ["ps", rest @ ..] => options(rest, "-a --all", &[("--status", name)], name),
        ["stats", rest @ ..] => {
            rest.contains(&"--no-stream") && options(rest, "--no-stream -a --all", &[], name)
        }
        ["images", rest @ ..] => names(rest),
        ["ls", rest @ ..] => options(rest, "-a --all", &[], |_| false),
        ["logs", rest @ ..] => return container_logs(rest, true),
        _ => false,
    };
    allowed.then_some(Family::OpsTable)
}

fn containers(args: &[&str]) -> Option<Family> {
    let filter: Validator = |word| {
        literal(word).split_once('=').is_some_and(|(key, value)| {
            matches!(key, "name" | "status" | "health" | "id") && name(value)
        })
    };
    let allowed = match args {
        ["ps", rest @ ..] | ["container", "ls" | "list" | "ps", rest @ ..] => options(
            rest,
            "-a --all -s --size --latest",
            &[
                ("-f", filter),
                ("--filter", filter),
                ("-n", limit),
                ("--last", limit),
            ],
            |_| false,
        ),
        ["images", rest @ ..] | ["image", "ls" | "list", rest @ ..] => {
            options(rest, "-a --all --digests", &[], name)
        }
        ["volume" | "network", "ls" | "list"] | ["system", "df"] => true,
        ["stats", rest @ ..] | ["container", "stats", rest @ ..] => {
            rest.contains(&"--no-stream") && options(rest, "--no-stream -a --all", &[], name)
        }
        ["logs", rest @ ..] | ["container", "logs", rest @ ..] => {
            return container_logs(rest, false);
        }
        _ => false,
    };
    allowed.then_some(Family::OpsTable)
}

fn workload(kind: &str) -> bool {
    matches!(
        kind,
        "po" | "pod"
            | "pods"
            | "deploy"
            | "deployment"
            | "deployments"
            | "ds"
            | "daemonset"
            | "daemonsets"
            | "sts"
            | "statefulset"
            | "statefulsets"
            | "rs"
            | "replicaset"
            | "replicasets"
            | "job"
            | "jobs"
    )
}

fn resource(kind: &str) -> bool {
    workload(kind)
        || matches!(
            kind,
            "svc"
                | "service"
                | "services"
                | "ing"
                | "ingress"
                | "ingresses"
                | "node"
                | "nodes"
                | "no"
                | "ns"
                | "namespace"
                | "namespaces"
                | "event"
                | "events"
                | "ev"
                | "cronjob"
                | "cronjobs"
                | "cj"
                | "pvc"
                | "pv"
                | "hpa"
                | "endpoints"
                | "ep"
        )
}

fn objects(args: &[&str], allowed: Validator) -> bool {
    match args {
        [kind, rest @ ..] if allowed(kind) => names(rest),
        [types] if types.contains(',') => types.split(',').all(allowed),
        [] => false,
        _ => args.iter().all(|word| {
            word.split_once('/')
                .is_some_and(|(kind, id)| allowed(kind) && name(id))
        }),
    }
}

fn namespace<'arg>(args: &'arg [&'arg str]) -> &'arg [&'arg str] {
    match args {
        ["-n" | "--namespace", value, rest @ ..] if name(value) => rest,
        [flag, rest @ ..] if flag.strip_prefix("--namespace=").is_some_and(name) => rest,
        _ => args,
    }
}

fn kubectl(args: &[&str]) -> Option<Family> {
    let wide: Validator = |word| word == "wide";
    let sort: Validator = |word| {
        matches!(
            word,
            ".metadata.creationTimestamp"
                | ".lastTimestamp"
                | ".metadata.name"
                | ".status.startTime"
                | ".count"
        )
    };
    let allowed = match namespace(args) {
        ["describe", rest @ ..] => {
            let targets = parse(
                rest,
                "--show-events=false",
                &[("-n", name), ("--namespace", name)],
            )?;
            let kind: Validator =
                |kind| matches!(kind, "svc" | "service" | "ing" | "ingress" | "node" | "hpa");
            let valid = match targets.as_slice() {
                [resource, id] => kind(resource) && name(id),
                [object] => object
                    .split_once('/')
                    .is_some_and(|(resource, id)| kind(resource) && name(id)),
                _ => false,
            };
            return valid.then_some(Family::OpsLog);
        }
        ["events", rest @ ..] => options(
            rest,
            "-A --all-namespaces",
            &[
                ("-n", name),
                ("--namespace", name),
                ("--types", |word| matches!(word, "Normal" | "Warning")),
                ("--for", |word| objects(&[word], resource)),
            ],
            |_| false,
        ),
        ["get", rest @ ..] => {
            let targets = parse(
                rest,
                "-A --all-namespaces --show-labels",
                &[
                    ("-n", name),
                    ("--namespace", name),
                    ("-l", selector),
                    ("--selector", selector),
                    ("-o", wide),
                    ("--output", wide),
                    ("--sort-by", sort),
                ],
            )?;
            objects(&targets, resource)
        }
        ["top", rest @ ..] => {
            let targets = parse(
                rest,
                "-A --all-namespaces --containers --sum",
                &[
                    ("-n", name),
                    ("--namespace", name),
                    ("-l", selector),
                    ("--selector", selector),
                    ("--sort-by", |word| matches!(word, "cpu" | "memory")),
                ],
            )?;
            objects(&targets, |kind| {
                matches!(kind, "pods" | "pod" | "po" | "node" | "nodes" | "no")
            })
        }
        ["rollout", "status", rest @ ..] if rest.contains(&"--watch=false") => {
            let targets = parse(
                rest,
                "--watch=false",
                &[("-n", name), ("--namespace", name), ("--revision", count)],
            )?;
            objects(&targets, |kind| {
                matches!(
                    kind,
                    "deployment" | "deploy" | "statefulset" | "sts" | "daemonset" | "ds"
                )
            })
        }
        ["logs", rest @ ..] => {
            let rest = bounded_lines(rest, "--tail", false)?;
            let targets = parse(
                &rest,
                "-p --previous --timestamps --prefix --all-containers --all-containers=true",
                &[
                    ("-n", name),
                    ("--namespace", name),
                    ("--tail", limit),
                    ("--since", duration),
                    ("-c", name),
                    ("--container", name),
                    ("-l", selector),
                    ("--selector", selector),
                ],
            )?;
            let valid = match targets.as_slice() {
                [] => present(&rest, &["-l", "--selector"]),
                [target] => name(target) || objects(&targets, workload),
                _ => false,
            };
            return valid.then_some(Family::OpsLog);
        }
        _ => false,
    };
    allowed.then_some(Family::OpsTable)
}

fn helm(args: &[&str]) -> bool {
    match namespace(args) {
        ["list" | "ls", rest @ ..] => options(
            rest,
            "-A --all-namespaces --deployed --failed --pending --date --reverse",
            &[
                ("-n", name),
                ("--namespace", name),
                ("--max", limit),
                ("-m", limit),
            ],
            |_| false,
        ),
        ["history", release, rest @ ..] if name(release) => options(
            rest,
            "",
            &[("-n", name), ("--namespace", name), ("--max", limit)],
            |_| false,
        ),
        _ => false,
    }
}

fn systemctl(args: &[&str]) -> Option<Family> {
    let words = parse(
        args,
        "--no-pager --user --system --failed --all --full -l --plain --no-legend",
        &[
            ("--type", name),
            ("--state", name),
            ("-n", limit),
            ("--lines", limit),
        ],
    )?;
    match words.as_slice() {
        ["status", units @ ..] if !units.is_empty() && names(units) => Some(Family::OpsLog),
        ["list-units" | "list-unit-files" | "list-timers" | "list-jobs"] => Some(Family::OpsTable),
        [] if args.contains(&"--failed") => Some(Family::OpsTable),
        _ => None,
    }
}

fn github(args: &[&str]) -> bool {
    let args = match args {
        ["-R" | "--repo", repo, rest @ ..] if pair(repo) => rest,
        _ => args,
    };
    let list: &[(&str, Validator)] = &[
        ("-R", pair),
        ("--repo", pair),
        ("-L", limit),
        ("--limit", limit),
    ];
    let repo: &[(&str, Validator)] = &[("-R", pair), ("--repo", pair)];
    match args {
        ["run", "list" | "ls", rest @ ..] => options(
            rest,
            "--all -a",
            &[
                ("-R", pair),
                ("--repo", pair),
                ("-L", limit),
                ("--limit", limit),
                ("-b", path),
                ("--branch", path),
                ("-s", name),
                ("--status", name),
                ("-w", path),
                ("--workflow", path),
                ("--commit", name),
            ],
            |_| false,
        ),
        ["workflow" | "release", "list" | "ls", rest @ ..] => options(rest, "", list, |_| false),
        ["pr", "status", rest @ ..] => options(rest, "", repo, |_| false),
        ["pr" | "issue", "list", rest @ ..] => options(
            rest,
            "",
            &[
                ("-R", pair),
                ("--repo", pair),
                ("-L", limit),
                ("--limit", limit),
                ("-s", name),
                ("--state", name),
                ("-l", name),
                ("--label", name),
            ],
            |_| false,
        ),
        ["run", "view", id, rest @ ..] if id.parse::<u64>().is_ok() => {
            options(rest, "--exit-status", repo, |_| false)
        }
        ["pr", "checks", rest @ ..] => {
            let Some(targets) = parse(rest, "--required", repo) else {
                return false;
            };
            targets.is_empty() || matches!(targets.as_slice(),[id] if id.parse::<u64>().is_ok())
        }
        _ => false,
    }
}

fn pipeline(words: &[&str]) -> bool {
    let table: Validator = |format| format == "table";
    match words {
        ["glab", "ci", "list", args @ ..] => options(
            args,
            "",
            &[
                ("-P", limit),
                ("--per-page", limit),
                ("-r", path),
                ("--ref", path),
                ("-s", name),
                ("--status", name),
            ],
            |_| false,
        ),
        ["glab", "mr" | "issue", "list", args @ ..] => options(
            args,
            "--all --closed",
            &[("-P", limit), ("--per-page", limit)],
            |_| false,
        ),
        [
            "aws",
            "codebuild",
            "list-projects" | "list-builds",
            args @ ..,
        ]
        | ["aws", "codepipeline", "list-pipelines", args @ ..] => {
            args.contains(&"--no-cli-pager")
                && present(args, &["--output"])
                && options(
                    args,
                    "--no-cli-pager --no-cli-auto-prompt",
                    &[
                        ("--max-items", limit),
                        ("--region", name),
                        ("--output", table),
                    ],
                    |_| false,
                )
        }
        ["gcloud", "builds", "list", args @ ..] if !cfg!(windows) => options(
            args,
            "--ongoing",
            &[("--limit", limit), ("--region", name)],
            |_| false,
        ),
        ["az", "pipelines", "runs", "list", args @ ..] if !cfg!(windows) => {
            present(args, &["--output", "-o"])
                && options(
                    args,
                    "",
                    &[
                        ("--output", table),
                        ("-o", table),
                        ("--top", limit),
                        ("--branch", path),
                        ("--result", name),
                        ("--status", name),
                    ],
                    |_| false,
                )
        }
        _ => false,
    }
}

fn infrastructure(words: &[&str]) -> bool {
    match words {
        ["terraform" | "tofu", args @ ..] => terraform(args),
        ["helm", "lint", chart]
        | ["helm", "lint", "--strict", chart]
        | ["helm", "lint", chart, "--strict"] => path(chart),
        ["ansible-playbook", "--syntax-check", file] => yaml(file),
        ["ansible-lint", "--offline", rest @ ..] => rest.iter().all(|word| path(word)),
        ["hadolint", file] => path(file),
        ["yamllint" | "shellcheck", rest @ ..] => {
            !rest.is_empty() && rest.iter().all(|word| path(word))
        }
        ["actionlint", rest @ ..] => rest.iter().all(|word| yaml(word)),
        _ => false,
    }
}

fn terraform(args: &[&str]) -> bool {
    let args = match args {
        [flag, rest @ ..] if flag.strip_prefix("-chdir=").is_some_and(path) => rest,
        _ => args,
    };
    match args {
        ["validate"] | ["validate", "-no-color"] | ["providers"] | ["workspace", "list"] => true,
        ["fmt", rest @ ..] => {
            let (flags, paths) =
                rest.split_at(rest.iter().take_while(|word| word.starts_with('-')).count());
            flags.contains(&"-check")
                && flags
                    .iter()
                    .all(|flag| matches!(*flag, "-check" | "-recursive" | "-no-color"))
                && paths.iter().all(|word| path(word))
        }
        _ => false,
    }
}

fn log_file(word: &str) -> bool {
    let file = literal(word);
    let relative = file.strip_prefix("/var/log/").unwrap_or(file);
    path(relative)
        && (relative.ends_with(".log") || matches!(file, "/var/log/syslog" | "/var/log/messages"))
}

pub(super) fn family(words: &[&str]) -> Option<Family> {
    let (program, args) = words.split_first()?;
    let table = match *program {
        "docker" if args.first() == Some(&"compose") => return compose(&args[1..]),
        "docker-compose" => return compose(args),
        "docker" | "podman" => return containers(args),
        "kubectl" => return kubectl(args),
        "helm" if !args.starts_with(&["lint"]) => helm(args),
        "systemctl" => return systemctl(args),
        "journalctl" => {
            let rest = bounded_lines(args, "--lines", true)?;
            let valid = options(
                &rest,
                "--no-pager --user --system -b --boot -r --reverse",
                &[
                    ("-n", limit),
                    ("--lines", limit),
                    ("-u", name),
                    ("--unit", name),
                    ("-p", name),
                    ("--priority", name),
                ],
                |_| false,
            );
            return valid.then_some(Family::OpsLog);
        }
        "tail" | "head" => {
            let args = bounded_lines(args, "--lines", true)?;
            let files = parse(&args, "", &[("-n", limit), ("--lines", limit)])?;
            return matches!(files.as_slice(),[file] if log_file(file)).then_some(Family::OpsLog);
        }
        "gh" => github(args),
        "glab" | "aws" | "gcloud" | "az" => pipeline(words),
        "df" => options(
            args,
            "-h -H -T -i -hT -Th -ih -hi --human-readable",
            &[],
            |word| word == "/" || path(word),
        ),
        "du" => options(
            args,
            "-h -s -sh -hs --human-readable --summarize",
            &[("-d", count), ("--max-depth", count)],
            path,
        ),
        "free" => options(args, "-h -m -g -t -w --human --wide", &[], |_| false),
        "uptime" => matches!(args, [] | ["-p"]),
        "ps" if !cfg!(windows) => matches!(args, ["-e" | "-A"]),
        "vmstat" if !cfg!(windows) => matches!(args, [] | ["-s"]),
        "iostat" if !cfg!(windows) => options(args, "-c -d -x -h -m -k", &[], |_| false),
        "tasklist" => matches!(args, [] | ["/svc"]),
        "lsblk" => options(args, "-a -f -d --fs --nodeps", &[], |_| false),
        _ => return infrastructure(words).then_some(Family::OpsLog),
    };
    table.then_some(Family::OpsTable)
}

fn ordinary(family: Family, text: &str) -> bool {
    if text.contains("\x1b[") {
        return family.kind(&super::reducer::plain(text.to_owned())) == Kind::Ordinary;
    }
    family.kind(text) == Kind::Ordinary
}

pub(super) fn table(raw: &str) -> Option<String> {
    static PADDING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""[^"\r\n]*"|'[^'\r\n]*'| {2,}"#).unwrap());
    if !raw.contains("   ") {
        return None;
    }
    let mut display = String::new();
    let mut columns = None;
    let mut data_rows = 0;
    for row in raw.split_inclusive('\n') {
        let body = row.trim_start_matches(' ');
        if body.trim().is_empty() {
            columns = None;
            display.push_str(row);
            continue;
        }
        if body.contains('\t')
            || body
                .trim_end()
                .bytes()
                .all(|byte| matches!(byte, b'=' | b'-' | b' '))
            || body.matches('"').count() % 2 != 0
            || body.matches('\'').count() % 2 != 0
            || !ordinary(Family::OpsTable, body)
        {
            display.push_str(row);
            continue;
        }
        display.push_str(&row[..row.len() - body.len()]);
        let content_end = body.trim_end().len();
        let mut offset = 0;
        let mut gaps = 0;
        for field in PADDING.find_iter(body) {
            if field.as_str().starts_with(' ') && field.end() < content_end {
                gaps += 1;
                display.push_str(&body[offset..field.start()]);
                display.push_str("  ");
                offset = field.end();
            }
        }
        if gaps != *columns.get_or_insert(gaps) {
            return None;
        }
        data_rows += 1;
        display.push_str(&body[offset..]);
    }
    (data_rows >= 2 && display.len() < raw.len()).then_some(display)
}

pub(super) fn logs(raw: &str) -> Option<String> {
    let mut rows = raw.split_inclusive('\n').peekable();
    let mut display = String::new();
    let mut folded = false;
    while let Some(first) = rows.next() {
        display.push_str(first);
        if first.trim().is_empty() || !ordinary(Family::OpsLog, first) {
            continue;
        }
        let key = message(first);
        if key.1.trim().is_empty() {
            continue;
        }
        let mut count = 0;
        let mut last = first;
        while let Some(row) =
            rows.next_if(|row| message(row) == key && ordinary(Family::OpsLog, row))
        {
            last = row;
            count += 1;
        }
        if count > 1 {
            display.push_str(&format!(
                "[compact: {} repeated lines omitted]\n",
                count - 1
            ));
            folded = true;
        }
        if count > 0 {
            display.push_str(last);
        }
    }
    folded.then_some(display)
}

fn message(line: &str) -> (&str, &str) {
    static TIME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2}",
            r"(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:[0-9]{2})?",
            r"|(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) +[0-9]{1,2} [0-9]{2}:[0-9]{2}:[0-9]{2}) +"
        )).expect("valid log timestamp")
    });
    let line = line.trim_end_matches(['\r', '\n']);
    let (source, text) = line.split_once(" | ").unwrap_or(("", line));
    (
        source,
        TIME.find(text).map_or(text, |stamp| &text[stamp.end()..]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compact::Reducer;
    use std::ffi::OsString;

    #[test]
    fn tables_keep_fields_quoted_spaces_and_ambiguous_gaps() {
        let rows = "NAME       COMMAND          STATUS\r\napp        \"start   svc\"      Running\r\nweb        'main   job'       Running\r\n";
        let display = Reducer::block(Family::OpsTable, rows);
        assert_eq!(
            display,
            "NAME  COMMAND  STATUS\r\napp  \"start   svc\"  Running\r\nweb  'main   job'  Running\r\n"
        );
        for ambiguous in [
            "NAME        PORTS       IMAGE\napi                     app\n",
            "NAME\tSTATUS\nfoo\tRunning\n",
            "  {\"name\":\"a      b\"}\r\n",
            "NAME        STATUS\napi         Running\napi2        Running     unknown\n",
        ] {
            assert_eq!(Reducer::block(Family::OpsTable, ambiguous), ambiguous);
        }
    }

    #[test]
    fn logs_preserve_sources_time_bounds_and_every_diagnostic() {
        let mut raw = String::new();
        for source in ["web", "api"] {
            for second in 0..20 {
                raw.push_str(&format!(
                    "{source} | 2026-12-27T09:15:{second:02}.123Z INFO ready\n"
                ));
            }
        }
        let important = [
            "WARN not enough workers",
            "\x1b[31mERROR\x1b[0m repeated diagnostic",
            "\x1b[33mWARN\x1b[0m repeated warning",
            "GET /health 503",
            "EXECUTED check",
            "SKIP check",
            "critical: disk full",
            "OOMKilled",
            "警告：服务异常",
            "CrashLoopBackOff",
            "panic: lost connection",
        ];
        for line in important {
            raw.push_str(&(line.to_owned() + "\n").repeat(5));
        }
        raw.push_str("Dec 27 09:16:00 host worker[1]: heartbeat\nDec 27 09:16:01 host worker[1]: heartbeat\nDec 27 09:16:02 host worker[1]: heartbeat");
        let display = Reducer::block(Family::OpsLog, &raw);
        assert!(display.len() < raw.len());
        assert_eq!(display.matches("18 repeated lines omitted").count(), 2);
        for source in ["web", "api"] {
            for second in [0, 19] {
                assert!(display.contains(&format!(
                    "{source} | 2026-12-27T09:15:{second:02}.123Z INFO ready"
                )));
            }
        }
        for line in important {
            assert_eq!(display.matches(line).count(), 5, "{line}");
        }
        assert!(display.contains("Dec 27 09:16:00"));
        assert!(!display.contains("Dec 27 09:16:01"));
        assert!(display.ends_with("Dec 27 09:16:02 host worker[1]: heartbeat"));
        for text in [
            "a\na\na\n",
            "{\"message\":\"hello\"}\n",
            "web | ready\napi | ready\nweb | ready\n",
        ] {
            assert_eq!(Reducer::block(Family::OpsLog, text), text);
        }
    }

    #[test]
    fn hook_gate_and_native_classifier_agree_on_operational_families() {
        for (command, expected) in [
            ("docker compose ps", Family::OpsTable),
            ("kubectl get deploy/web -o wide", Family::OpsTable),
            ("docker logs --tail=60 web", Family::OpsLog),
            ("journalctl --unit=worker --lines=100", Family::OpsLog),
            ("terraform -chdir=infra fmt -check", Family::OpsLog),
            ("gh run list --limit 20", Family::OpsTable),
            ("git worktree list", Family::OpsTable),
        ] {
            let argv = command
                .split_ascii_whitespace()
                .map(OsString::from)
                .collect::<Vec<_>>();
            assert!(crate::compact::codex_command(command));
            assert_eq!(Family::for_gate(command), expected);
            assert_eq!(Family::from_argv(&argv), expected);
            assert!(expected.can_filter(&argv, false));
            assert!(!expected.can_filter(&argv, true));
            assert_eq!(expected.id(), "log");
        }
    }
}
