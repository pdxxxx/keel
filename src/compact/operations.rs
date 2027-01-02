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

fn github_id(value: &str) -> bool {
    value.bytes().all(|b| b.is_ascii_digit()) && value.parse::<u64>().is_ok_and(|n| n > 0)
}

fn github_file(endpoint: &str) -> bool {
    let endpoint = literal(endpoint);
    if endpoint.contains(['\'', '"']) {
        return false;
    }
    let endpoint = match endpoint.split_once('?') {
        Some((path, query)) => {
            let Some(reference) = query.strip_prefix("ref=") else {
                return false;
            };
            if reference.len() > 255
                || reference.contains("..")
                || !reference
                    .split('/')
                    .all(|part| name(part) && !part.ends_with('.') && !part.ends_with(".lock"))
            {
                return false;
            }
            path
        }
        None => endpoint,
    };
    let endpoint = endpoint.strip_prefix('/').unwrap_or(endpoint);
    let mut parts = endpoint.split('/');
    if !matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some("repos"), Some(owner), Some(repo), Some("contents")) if name(owner) && name(repo)
    ) {
        return false;
    }
    // No placeholders, encoded separators, dotfiles or traversal.
    if !parts.all(name) {
        return false;
    }
    let file = endpoint.rsplit('/').next().unwrap_or_default();
    matches!(file, "README" | "LICENSE" | "Makefile" | "Dockerfile")
        || matches!(
            file.rsplit_once('.').map(|(_, ext)| ext),
            Some(
                "md" | "txt"
                    | "rst"
                    | "rs"
                    | "toml"
                    | "ts"
                    | "tsx"
                    | "js"
                    | "jsx"
                    | "mjs"
                    | "py"
                    | "go"
                    | "java"
                    | "cs"
                    | "c"
                    | "cpp"
                    | "h"
                    | "hpp"
                    | "rb"
                    | "sh"
                    | "ps1"
                    | "css"
                    | "html"
                    | "sql"
            )
        )
}

fn github_raw(args: &[&str]) -> bool {
    let mut endpoint = false;
    let mut accept = false;
    let mut method = false;
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        match arg {
            "-X" | "--method" if !method && args.next() == Some("GET") => method = true,
            "--method=GET" if !method => method = true,
            "-H" | "--header" if !accept => {
                let Some(header) = args.next() else {
                    return false;
                };
                if !matches!(
                    literal(header),
                    "Accept: application/vnd.github.raw"
                        | "Accept: application/vnd.github.raw+json"
                        | "Accept: application/vnd.github.v3.raw"
                ) {
                    return false;
                }
                accept = true;
            }
            path if !endpoint && github_file(path) => endpoint = true,
            _ => return false,
        }
    }
    endpoint && accept
}

// Only this subset may also produce text for a display pipeline. Keep the
// operations family even for source files and diffs: no recoverable transcript.
pub(super) fn github_display(args: &[&str]) -> Option<Family> {
    if let ["api", rest @ ..] = args {
        return github_raw(rest).then_some(Family::OpsLog);
    }
    if args
        .iter()
        .filter(|arg| matches!(arg.split('=').next(), Some("-R" | "--repo")))
        .count()
        > 1
    {
        return None;
    }
    let args = match args {
        ["-R" | "--repo", repo, rest @ ..] if pair(repo) => rest,
        _ => args,
    };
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
        )
        .then_some(Family::OpsTable),
        ["run", "view", rest @ ..] if rest.contains(&"--log-failed") => {
            let targets = parse(
                rest,
                "--log-failed --exit-status",
                &[
                    ("-R", pair),
                    ("--repo", pair),
                    ("--attempt", limit),
                    ("-j", github_id),
                    ("--job", github_id),
                ],
            )?;
            matches!(targets.as_slice(), [id] if github_id(id)).then_some(Family::OpsLog)
        }
        ["pr", "diff", rest @ ..] => {
            let targets = parse(
                rest,
                "",
                &[
                    ("-R", pair),
                    ("--repo", pair),
                    ("--color", |v| v == "never"),
                ],
            )?;
            (targets.is_empty() || matches!(targets.as_slice(), [id] if github_id(id)))
                .then_some(Family::OpsLog)
        }
        [kind @ ("pr" | "issue"), "view", rest @ ..] => {
            let targets = parse(rest, "-c --comments", repo)?;
            (*kind == "pr" && targets.is_empty()
                || matches!(targets.as_slice(), [id] if github_id(id)))
            .then_some(Family::OpsLog)
        }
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
        "kubectl" | "oc" => return kubectl(args),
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
        "gh" => return github_display(args).or_else(|| github(args).then_some(Family::OpsTable)),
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
    if raw.len() > super::reducer::BLOCK_BYTES {
        return None;
    }
    let folded = log_runs(raw);
    let source = folded.as_deref().unwrap_or(raw);
    source_prefixes(source).or(folded)
}

pub(super) fn exact_repeats(raw: &str) -> Option<String> {
    let first = raw.split_inclusive('\n').next()?;
    if first.trim().is_empty()
        || !first.is_ascii()
        || first.contains('\x1b')
        || first.strip_suffix("\r\n").unwrap_or(first).contains('\r')
        || first.starts_with("[compact:")
        || !ordinary(Family::OpsLog, first)
        || raw.len() <= first.len()
        || !raw
            .as_bytes()
            .chunks(first.len())
            .all(|line| line == first.as_bytes())
    {
        return None;
    }
    let count = raw.len() / first.len();
    let display = format!("[compact: next line repeated {count} times total]\n{first}");
    (display.len() < raw.len()).then_some(display)
}

fn log_runs(raw: &str) -> Option<String> {
    let mut rows = raw.split_inclusive('\n').peekable();
    let mut display = String::new();
    let mut folded = false;
    while let Some(first) = rows.next() {
        display.push_str(first);
        if first.trim().is_empty() || !first.is_ascii() || !ordinary(Family::OpsLog, first) {
            continue;
        }
        let key = message(first);
        if key.1.trim().is_empty() {
            continue;
        }
        let mut count = 0;
        let mut repeated_bytes = 0;
        let mut last = first;
        while let Some(row) =
            rows.next_if(|row| message(row) == key && ordinary(Family::OpsLog, row))
        {
            last = row;
            count += 1;
            repeated_bytes += row.len();
        }
        if count > 1 {
            let marker = format!("[compact: {} repeated lines omitted]\n", count - 1);
            if marker.len() >= repeated_bytes - last.len() {
                return None;
            }
            display.push_str(&marker);
            folded = true;
        }
        if count > 0 {
            display.push_str(last);
        }
    }
    folded.then_some(display)
}

fn log_prefix(line: &str) -> Option<&str> {
    if line
        .chars()
        .any(|character| character.is_control() && character != '\n' && character != '\r')
        || !ordinary(Family::OpsLog, line)
    {
        return None;
    }
    let (source, payload, prefix) = if let Some((source, payload)) = line.split_once(" | ") {
        (source, payload, &line[..source.len() + 3])
    } else {
        let (source, payload) = line.split_once(": ")?;
        let separator = source.rfind(['/', '\\'])?;
        let rooted = source.starts_with(['/', '\\'])
            || source.starts_with("./")
            || source.starts_with("../")
            || matches!(source.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
        if !rooted || source.contains("://") {
            return None;
        }
        (source, payload, &line[..separator + 1])
    };
    if prefix.len() < 24
        || source.is_empty()
        || !source.chars().all(|character| {
            character.is_alphanumeric() || matches!(character, '_' | '-' | '.' | '/' | '\\' | ':')
        })
    {
        return None;
    }
    let payload = message(payload).1;
    let text = ["INFO ", "DEBUG ", "TRACE ", "INFO: ", "DEBUG: ", "TRACE: "]
        .iter()
        .find_map(|level| payload.strip_prefix(level))?;
    if text.trim().is_empty() || text.contains(['{', '}', '[', ']', '\t', '\r', '"']) {
        return None;
    }
    Some(prefix)
}

fn go_test_package(row: &str) -> Option<&str> {
    static PACKAGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[A-Za-z0-9_][A-Za-z0-9._~-]*(/[A-Za-z0-9_][A-Za-z0-9._~-]*)+$").unwrap()
    });
    static TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]{3}s$").unwrap());
    let (status, rest) = row.split_once('\t')?;
    let (package, outcome) = rest.split_once('\t')?;
    let valid = match status {
        "ok  " => outcome == "(cached)" || TIME.is_match(outcome),
        "?   " => outcome == "[no test files]",
        _ => false,
    };
    (valid && PACKAGE.is_match(package) && ordinary(Family::OpsLog, row)).then_some(package)
}

fn go_test_prefixes(raw: &str) -> Option<String> {
    let mut rows = raw.lines();
    let mut common = go_test_package(rows.next()?)?;
    let mut count = 1;
    for row in rows {
        let package = go_test_package(row)?;
        let shared = common
            .bytes()
            .zip(package.bytes())
            .take_while(|(left, right)| left == right)
            .count();
        common = &common[..shared];
        count += 1;
    }
    let prefix = &common[..=common.rfind('/')?];
    let newline = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let mut display = format!("[compact go test: {count} packages, ./ = {prefix}]{newline}");
    display.push_str(&raw.replace(&format!("\t{prefix}"), "\t./"));
    (display.len() < raw.len() && display.chars().count() < raw.chars().count()).then_some(display)
}

pub(super) fn log_prefixes(raw: &str) -> Option<String> {
    if raw.len() > super::reducer::BLOCK_BYTES {
        return None;
    }
    go_test_prefixes(raw).or_else(|| source_prefixes(raw))
}

fn source_prefixes(raw: &str) -> Option<String> {
    let rows = raw.split_inclusive('\n').collect::<Vec<_>>();
    let mut protected = vec![false; rows.len()];
    for (index, row) in rows.iter().enumerate() {
        if !ordinary(Family::OpsLog, row) {
            let start = index.saturating_sub(2);
            let end = (index + 6).min(rows.len());
            protected[start..end].fill(true);
        }
    }
    let mut display = String::new();
    let mut index = 0;
    let mut grouped = false;
    while index < rows.len() {
        let prefix = (!protected[index])
            .then(|| log_prefix(rows[index]))
            .flatten();
        let Some(prefix) = prefix else {
            display.push_str(rows[index]);
            index += 1;
            continue;
        };
        let mut end = index + 1;
        while end < rows.len() && !protected[end] && log_prefix(rows[end]) == Some(prefix) {
            end += 1;
        }
        let count = end - index;
        let marker = format!("[compact log: {count} lines; \"> \" expands to {prefix:?}]\n");
        let saved_bytes = count * prefix.len().saturating_sub(2);
        let saved_chars = count * prefix.chars().count().saturating_sub(2);
        if count > 1 && marker.len() < saved_bytes && marker.chars().count() < saved_chars {
            display.push_str(&marker);
            for row in &rows[index..end] {
                display.push_str("> ");
                display.push_str(&row[prefix.len()..]);
            }
            grouped = true;
        } else {
            for row in &rows[index..end] {
                display.push_str(row);
            }
        }
        index = end;
    }
    grouped.then_some(display)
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
    fn go_test_prefixes_keep_every_package_and_outcome_in_order() {
        let developer = Family::from_argv(&["go".into(), "test".into(), "./...".into()]);
        assert_eq!(developer, Family::Developer);
        let prefix = "example.invalid/team/project/internal/";
        let rows = (0..72)
            .map(|index| {
                let package = format!("{prefix}feature{}/pkg{index}", index / 8);
                match index {
                    71 => format!("ok  \t{package}\t(cached)"),
                    _ if index % 6 == 0 => format!("?   \t{package}\t[no test files]"),
                    _ => format!("ok  \t{package}\t0.{index:03}s"),
                }
            })
            .collect::<Vec<_>>();
        for (newline, ending) in [("\n", "\n"), ("\r\n", "")] {
            let raw = rows.join(newline) + ending;
            for family in [developer, Family::Log] {
                let display = Reducer::block(family, &raw);
                assert!(display.len() < raw.len());
                assert!(display.chars().count() < raw.chars().count());
                let (marker, results) = display.split_once(newline).unwrap();
                assert_eq!(
                    marker,
                    format!("[compact go test: 72 packages, ./ = {prefix}]")
                );
                assert_eq!(results.matches("\t./").count(), rows.len());
                assert_eq!(results.replace("\t./", &format!("\t{prefix}")), raw);
            }
            assert_eq!(Reducer::block(Family::OpsLog, &raw), raw);
        }
    }

    #[test]
    fn go_test_prefixes_leave_diagnostics_and_ambiguous_blocks_intact() {
        let prefix = "example.invalid/team/project/internal/feature";
        let rows = (0..24)
            .map(|index| format!("ok  \t{prefix}/pkg{index}\t0.007s\n"))
            .collect::<Vec<_>>();
        for evidence in [
            "FAIL\texample.invalid/team/project/internal/feature/server\t0.021s",
            "--- SKIP: TestNetwork (0.00s)",
            "ok  \texample.invalid/team/project/parser\t0.003s\tcoverage: 86% of statements",
            "ok  \texample.invalid/team/project/parser\t[no test files]",
            "ok  \texample.invalid/team/project/parser\t0.007ms",
            "ok  \texample.invalid/team/../project/parser\t0.007s",
            "ok  \texample.invalid/team/project/timeout\t0.007s",
            "status\tpackage\ttime",
            r#"{"Action":"output","Output":"测试"}"#,
        ] {
            let raw = format!("{}{evidence}\n{}", rows[..12].concat(), rows[12..].concat());
            for family in [Family::Developer, Family::Log] {
                assert_eq!(Reducer::block(family, &raw), raw);
            }
        }
        let machine = format!("{{\"Action\":\"start\"}}\n{}", rows.concat());
        assert_eq!(Reducer::block(Family::Developer, &machine), machine);
        assert_eq!(log_prefixes("ok  \ta/b\t0.123s\nok  \ta/c\t0.456s"), None);
    }

    #[test]
    fn log_prefixes_keep_varying_values_and_source_order() {
        for family in [Family::OpsLog, Family::Log, Family::Developer] {
            let mut raw = String::new();
            for source in [
                "service-with-a-long-distinct-source-name",
                "another-independent-long-source-name",
            ] {
                for second in 0..20 {
                    raw.push_str(&format!(
                        "{source} | 2026-12-31T09:15:{second:02}Z INFO processed item {second}\n"
                    ));
                }
            }
            let display = Reducer::block(family, &raw);
            assert!(display.len() < raw.len());
            assert!(display.chars().count() < raw.chars().count());
            assert!(display.contains("20 lines"));
            let mut offset = 0;
            for source in [
                "service-with-a-long-distinct-source-name",
                "another-independent-long-source-name",
            ] {
                offset += display[offset..].find(source).unwrap() + source.len();
                for second in 0..20 {
                    let suffix =
                        format!("2026-12-31T09:15:{second:02}Z INFO processed item {second}");
                    offset += display[offset..].find(&suffix).unwrap() + suffix.len();
                }
            }
        }
    }

    #[test]
    fn log_directories_keep_every_filename_and_unicode_suffix() {
        for directory in [
            "/workspace/very-long-directory/application/",
            "C:\\workspace\\very-long-directory\\application\\",
        ] {
            let raw = (0..20)
                .map(|index| format!("{directory}worker{index}.rs: INFO processed 文件 {index}\n"))
                .collect::<String>();
            let display = Reducer::block(Family::Log, &raw);
            assert!(display.len() < raw.len());
            assert!(display.chars().count() < raw.chars().count());
            let suffixes = display.lines().skip(1).collect::<Vec<_>>();
            for (index, suffix) in suffixes.iter().enumerate() {
                assert_eq!(
                    *suffix,
                    format!("> worker{index}.rs: INFO processed 文件 {index}")
                );
            }
            assert_eq!(suffixes.len(), 20);
        }
    }

    #[test]
    fn log_prefixes_preserve_diagnostic_neighborhoods_and_short_inputs() {
        let source = "long-source-with-important-context";
        for diagnostic in [
            "WARN repeated warning",
            "错误：无法连接",
            "GET /health 503",
            "SKIP database",
            "EXECUTED database",
            "timeout after 10 seconds",
            "\x1b[31mERROR\x1b[0m details",
        ] {
            let mut rows = (0..30)
                .map(|index| format!("{source} | INFO processed item {index}\n"))
                .collect::<Vec<_>>();
            rows[10] = format!("{source} | {diagnostic}\n");
            let raw = rows.concat();
            let display = Reducer::block(Family::Log, &raw);
            assert!(display.len() < raw.len());
            for row in &rows[8..16] {
                assert!(display.contains(row), "{diagnostic}: {row}");
            }
        }
        for raw in [
            "a | INFO one\nb | INFO two\n",
            "long-source-with-important-context | INFO one\n",
            "long-source-with-important-context | INFO {\"value\":1}\n",
            "long-source-with-important-context | INFO {\"value\":2}\n",
        ] {
            assert_eq!(Reducer::block(Family::Log, raw), raw);
        }
        let repeated = "long-source-with-important-context | INFO value\x1b[2K\n".repeat(20);
        assert_eq!(Reducer::block(Family::Log, &repeated), repeated);
        let diagnostic = "long-source-with-important-context | avertissement détecté\n".repeat(20);
        assert_eq!(Reducer::block(Family::OpsLog, &diagnostic), diagnostic);
    }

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
