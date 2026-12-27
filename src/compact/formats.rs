use serde_json::Value;
use std::ffi::OsString;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Copy, Default)]
pub(super) enum TerminalText {
    #[default]
    Plain,
    Escape,
    Color,
}

impl TerminalText {
    pub(super) fn accept(&mut self, text: &str) -> bool {
        for byte in text.bytes() {
            *self = match (*self, byte) {
                (Self::Plain, 27) => Self::Escape,
                (Self::Plain, b'\n' | b'\r' | b'\t') => Self::Plain,
                (Self::Plain, byte) if !byte.is_ascii_control() => Self::Plain,
                (Self::Escape, b'[') => Self::Color,
                (Self::Color, b'0'..=b'9' | b';' | b':') => Self::Color,
                (Self::Color, b'm') => Self::Plain,
                _ => return false,
            };
        }
        true
    }

    pub(super) fn complete(self) -> bool {
        matches!(self, Self::Plain)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum JsonPrefix {
    #[default]
    Leading,
    Array,
    Literal(&'static [u8]),
    Minus,
    Zero,
    Integer,
    Point,
    Fraction,
    Exponent,
    ExponentSign,
    ExponentDigits,
    Delimiter,
    Closed,
    Machine,
    Human,
}

impl JsonPrefix {
    pub(super) fn advance(mut self, text: &str) -> Self {
        use JsonPrefix::*;
        let text = if self == Leading {
            text.trim_start()
        } else {
            text
        };
        for byte in text.bytes() {
            self = match (self, byte) {
                (Machine | Human, _) => return self,
                (Leading, b'[') => Array,
                (Leading, b'{') | (Array, b'{' | b'[' | b'"') => return Machine,
                (Array, b' ' | b'\r' | b'\n' | b'\t') => Array,
                (Array, b'f') => Literal(b"alse"),
                (Array, b't') => Literal(b"rue"),
                (Array, b'n') => Literal(b"ull"),
                (Literal([next, rest @ ..]), value) if value == *next => {
                    if rest.is_empty() {
                        Delimiter
                    } else {
                        Literal(rest)
                    }
                }
                (Array, b'-') => Minus,
                (Array | Minus, b'0') => Zero,
                (Array | Minus, b'1'..=b'9') | (Integer, b'0'..=b'9') => Integer,
                (Zero | Integer, b'.') => Point,
                (Point | Fraction, b'0'..=b'9') => Fraction,
                (Zero | Integer | Fraction, b'e' | b'E') => Exponent,
                (Exponent, b'+' | b'-') => ExponentSign,
                (Exponent | ExponentSign | ExponentDigits, b'0'..=b'9') => ExponentDigits,
                (
                    Zero | Integer | Fraction | ExponentDigits | Delimiter,
                    b' ' | b'\r' | b'\n' | b'\t',
                ) => Delimiter,
                (Zero | Integer | Fraction | ExponentDigits | Delimiter, b',') => return Machine,
                (Array | Zero | Integer | Fraction | ExponentDigits | Delimiter, b']') => Closed,
                (Closed, b' ' | b'\t') => Closed,
                (Closed, b'\n' | b'\r') => return Machine,
                _ => return Human,
            };
        }
        self
    }

    pub(super) fn machine_or_incomplete(self) -> bool {
        !matches!(self, Self::Leading | Self::Human)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Family {
    CargoTest,
    CargoBuild,
    GitStatus,
    GitDiff,
    GitLog,
    Pytest,
    NodeTest,
    Rg,
    Json,
    Log,
    Developer,
    OpsTable,
    OpsLog,
    #[default]
    Generic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Passed,
    Proof,
    Total,
    Diagnostic,
    Signal,
    Routine,
    Ordinary,
}

impl Family {
    pub fn id(self) -> &'static str {
        match self {
            Self::CargoTest => "cargo-test",
            Self::CargoBuild => "cargo-build",
            Self::GitStatus => "git-status",
            Self::GitDiff => "git-diff",
            Self::GitLog => "git-log",
            Self::Pytest => "pytest",
            Self::NodeTest => "node-test",
            Self::Rg => "rg",
            Self::Json => "json",
            Self::Log | Self::Developer | Self::OpsTable | Self::OpsLog => "log",
            Self::Generic => "generic",
        }
    }

    pub fn named(name: &str) -> Self {
        match name {
            "cargo-test" => Self::CargoTest,
            "cargo-build" | "cargo-check" | "cargo-clippy" => Self::CargoBuild,
            "git-status" => Self::GitStatus,
            "git-diff" => Self::GitDiff,
            "git-log" => Self::GitLog,
            "pytest" => Self::Pytest,
            "node-test" => Self::NodeTest,
            "rg" => Self::Rg,
            "json" => Self::Json,
            "log" => Self::Log,
            _ => Self::Generic,
        }
    }

    pub fn for_gate(command: &str) -> Self {
        if let Some(family) = super::developer::shell_family(command) {
            return family;
        }
        if command.contains(['|', '&', ';', '<', '>', '`', '$', '\r', '\n']) {
            return Self::Generic;
        }
        let argv = command
            .split_whitespace()
            .map(OsString::from)
            .collect::<Vec<_>>();
        let family = Self::from_argv(&argv);
        if family.can_filter(&argv, false) {
            family
        } else {
            Self::Generic
        }
    }

    fn program(argv: &[OsString]) -> Option<(&str, &[OsString])> {
        let (program, args) = argv.split_first()?;
        let name = Path::new(program).file_name()?.to_str()?;
        Some((name.strip_suffix(".exe").unwrap_or(name), args))
    }

    fn validated(argv: &[OsString]) -> Option<Self> {
        let (name, args) = Self::program(argv)?;
        let mut words = Vec::with_capacity(argv.len());
        words.push(name);
        for arg in args {
            words.push(arg.to_str()?);
        }
        super::developer::family(&words)
    }

    pub fn from_argv(argv: &[OsString]) -> Self {
        let Some((name, args)) = Self::program(argv) else {
            return Self::Generic;
        };
        let first = args.first().and_then(|arg| arg.to_str());
        let family = match name {
            "cargo" => match first {
                Some("test" | "t") => Self::CargoTest,
                Some("build" | "b" | "check" | "c" | "clippy") => Self::CargoBuild,
                _ => Self::Generic,
            },
            "git" => {
                let subcommand = if first == Some("--no-pager") {
                    args.get(1).and_then(|arg| arg.to_str())
                } else {
                    first
                };
                match subcommand {
                    Some("status") => Self::GitStatus,
                    Some("diff") => Self::GitDiff,
                    Some("log" | "show") => Self::GitLog,
                    Some("grep") => Self::Rg,
                    _ => Self::Generic,
                }
            }
            "pytest" | "py.test" => Self::Pytest,
            "python" | "python3"
                if first == Some("-m") && args.get(1).is_some_and(|arg| arg == "pytest") =>
            {
                Self::Pytest
            }
            "node" if first == Some("--test") => Self::NodeTest,
            "rg" => Self::Rg,
            _ => Self::Generic,
        };
        match family {
            Self::Generic => Self::validated(argv).unwrap_or(Self::Generic),
            _ => family,
        }
    }

    pub(super) fn can_filter(self, argv: &[OsString], terminal: bool) -> bool {
        if self == Self::Generic {
            return false;
        }
        if self == Self::Developer {
            return true;
        }
        if matches!(self, Self::OpsTable | Self::OpsLog) {
            return !terminal;
        }
        let pager_index = if argv.get(1).is_some_and(|arg| arg == "-C") {
            3
        } else {
            1
        };
        if matches!(self, Self::GitDiff | Self::GitLog)
            && terminal
            && argv.get(pager_index).is_none_or(|arg| arg != "--no-pager")
        {
            return false;
        }
        argv[1..].iter().all(|arg| {
            let Some(arg) = arg.to_str() else {
                return false;
            };
            if !arg.starts_with('-') {
                return true;
            }
            match self {
                Self::CargoTest | Self::CargoBuild => {
                    matches!(
                        arg,
                        "--locked"
                            | "--offline"
                            | "--frozen"
                            | "--release"
                            | "--workspace"
                            | "--all"
                            | "--all-features"
                            | "--all-targets"
                            | "--no-default-features"
                            | "--lib"
                            | "--bins"
                            | "--tests"
                            | "--examples"
                            | "--benches"
                            | "--doc"
                            | "-p"
                            | "--package"
                            | "--manifest-path"
                            | "--bin"
                            | "--test"
                            | "--features"
                            | "--no-run"
                            | "--no-fail-fast"
                            | "--jobs"
                            | "-j"
                            | "--exact"
                            | "--"
                            | "--nocapture"
                            | "--show-output"
                            | "-D"
                            | "-W"
                            | "-A"
                            | "--quiet"
                            | "-q"
                    ) || arg
                        .strip_prefix("--test-threads=")
                        .is_some_and(|value| value.parse::<u16>().is_ok())
                }
                Self::GitStatus | Self::GitDiff | Self::GitLog => matches!(
                    arg,
                    "--no-pager"
                        | "--cached"
                        | "--staged"
                        | "--no-color"
                        | "--no-ext-diff"
                        | "--no-renames"
                        | "--oneline"
                        | "--no-merges"
                        | "--stat"
                        | "--all"
                        | "-n"
                        | "--"
                ),
                Self::Pytest => matches!(
                    arg,
                    "-q" | "-v" | "-vv" | "-m" | "-k" | "-x" | "--" | "--disable-warnings"
                ),
                Self::NodeTest => arg == "--test",
                Self::Rg => matches!(
                    arg,
                    "-n" | "-i"
                        | "-F"
                        | "-g"
                        | "-w"
                        | "-l"
                        | "--hidden"
                        | "--line-number"
                        | "--ignore-case"
                        | "--fixed-strings"
                        | "--no-pager"
                        | "--"
                ),
                _ => false,
            }
        }) || Self::validated(argv) == Some(self)
    }

    pub(super) fn human_text(self, text: &str) -> bool {
        let mut terminal = TerminalText::default();
        terminal.accept(text) && terminal.complete() && !self.machine_like(text)
    }

    pub(super) fn machine_like(self, text: &str) -> bool {
        self != Self::Json && JsonPrefix::Leading.advance(text).machine_or_incomplete()
    }

    fn passed(self, line: &str) -> bool {
        match self {
            Self::CargoTest => line
                .strip_prefix("test ")
                .and_then(|rest| rest.strip_suffix(" ... ok"))
                .is_some_and(|name| !name.is_empty() && !name.contains(char::is_whitespace)),
            Self::Pytest => line.split_once(" PASSED").is_some_and(|(name, rest)| {
                name.contains("::")
                    && !name.contains("SKIP ")
                    && !name.contains("EXECUTED ")
                    && (rest.is_empty() || progress(rest))
            }),
            Self::NodeTest => {
                !line.contains('#')
                    && !line.contains("SKIP")
                    && !line.contains("EXECUTED")
                    && (line
                        .strip_prefix("ok ")
                        .and_then(|rest| rest.split_once(" - "))
                        .is_some_and(|(number, _)| number.parse::<u64>().is_ok())
                        || line.starts_with("✔ ") && line.ends_with("ms)"))
            }
            _ => false,
        }
    }

    fn routine(self, line: &str) -> bool {
        match self {
            Self::Developer => {
                static PROGRESS: LazyLock<regex::Regex> = LazyLock::new(|| {
                    regex::Regex::new(concat!(
                        r"^(?:\[ *(?:[0-9]{1,3}%|[0-9]+/[0-9]+)\] Building (?:C|CXX|ASM|CUDA) object [^ \t]+",
                        r"|[0-9]+/[0-9]+ Test +#[0-9]+: .+ \.{2,} +Passed +[0-9]+(?:\.[0-9]+)? sec",
                        r"|> Task :[a-zA-Z0-9:_-]+ UP-TO-DATE",
                        r"|✓ .+ \([0-9]+ tests?\) [0-9]+ms)$"
                    )).expect("valid developer progress patterns")
                });
                line.starts_with("--- PASS: ") && line.ends_with("s)")
                    || line.starts_with("(pass) ") && line.ends_with("ms]")
                    || line.starts_with("test") && line.contains(" (") && line.ends_with(") ... ok")
                    || line.starts_with("Passed ") && line.ends_with(" ms]")
                    || PROGRESS.is_match(line)
            }
            Self::CargoTest | Self::CargoBuild => {
                let mut words = line.split_ascii_whitespace();
                matches!(
                    words.next(),
                    Some("Compiling" | "Checking" | "Fresh" | "Downloaded")
                ) && words.next().is_some()
                    && words.next().is_some_and(|version| {
                        version.strip_prefix('v').is_some_and(|version| {
                            version.starts_with(|ch: char| ch.is_ascii_digit())
                                && version.contains('.')
                        })
                    })
                    && words.next().is_none()
            }
            Self::Pytest => line.find('[').is_some_and(|position| {
                let dots = line[..position].trim_end();
                !dots.is_empty()
                    && dots.bytes().all(|byte| byte == b'.')
                    && progress(&line[position..])
            }),
            _ => false,
        }
    }

    pub(super) fn kind(self, text: &str) -> Kind {
        let line = text.trim();
        if self.passed(line) {
            return Kind::Passed;
        }
        if self == Self::Generic
            && let Some(name) = line
                .strip_prefix("test ")
                .and_then(|rest| rest.strip_suffix(" ... ok"))
            && name.contains("::")
            && name.split("::").all(|part| {
                !part.is_empty()
                    && part.chars().all(|ch| {
                        ch.is_alphanumeric()
                            || ch == '_'
                            || (!ch.is_ascii() && !ch.is_control() && !ch.is_whitespace())
                    })
            })
        {
            return if name
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | ':'))
            {
                Kind::Passed
            } else {
                Kind::Ordinary
            };
        }
        if self == Self::NodeTest && line.starts_with("# Subtest: ") {
            return Kind::Ordinary;
        }
        let lower = line.to_ascii_lowercase();
        if matches!(self, Self::OpsTable | Self::OpsLog)
            && ["错误", "异常", "失败", "警告", "告警", "超时", "拒绝"]
                .iter()
                .any(|needle| line.contains(needle))
        {
            return Kind::Diagnostic;
        }
        if lower.starts_with("[truncated")
            || lower.starts_with("[timed out")
            || lower.starts_with("[cancelled")
        {
            return Kind::Proof;
        }
        let mut signal = lower.contains("timed out") || lower.contains("warning");
        let mut diagnostic = lower.starts_with("--> ")
            || lower.starts_with("not ok ")
            || lower.starts_with("✖ ")
            || lower.starts_with("e   ");
        for word in lower.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_') {
            match word {
                "err" | "crit" | "critical" | "alert" | "emerg" | "crashloopbackoff"
                | "imagepullbackoff" | "errimagepull" | "oomkilled" | "evicted" | "unhealthy"
                | "denied" | "unavailable"
                    if matches!(self, Self::OpsTable | Self::OpsLog) =>
                {
                    diagnostic = true
                }
                _ if self == Self::OpsLog
                    && matches!(word.as_bytes(), [b'4' | b'5', b'0'..=b'9', b'0'..=b'9']) =>
                {
                    diagnostic = true
                }
                "warn" | "degraded" | "pending" | "restarting" | "blocked" | "notready"
                    if matches!(self, Self::OpsTable | Self::OpsLog) =>
                {
                    signal = true
                }
                "skip" | "executed" => return Kind::Proof,
                "skipped" if lower.starts_with("skipped ") => return Kind::Proof,
                "skipped" | "ignored" | "truncated" | "truncation" | "coverage" | "gap"
                | "gaps" | "cancelled" | "canceled" | "timeout" => signal = true,
                "error" | "errors" | "fail" | "failed" | "failure" | "failures" | "panic"
                | "panicked" | "assert" | "assertion" | "traceback" | "exception" | "fatal"
                | "assertionerror" => diagnostic = true,
                _ => {}
            }
        }
        if lower.starts_with("test result:")
            || self == Self::Developer && lower.contains("% tests passed,")
            || lower.starts_with("finished ")
            || lower.starts_with("tests:")
            || lower.contains(" passed in ")
            || lower.contains(" failed in ")
            || lower.contains(" skipped in ")
            || (lower.starts_with("# ") || lower.starts_with("ℹ "))
                && lower.ends_with(|ch: char| ch.is_ascii_digit())
        {
            Kind::Total
        } else if diagnostic {
            Kind::Diagnostic
        } else if signal {
            Kind::Signal
        } else if self.routine(line) {
            Kind::Routine
        } else {
            Kind::Ordinary
        }
    }

    pub(super) fn structured(self, raw: &str) -> Option<String> {
        match self {
            Self::OpsTable => super::operations::table(raw),
            Self::OpsLog => super::operations::logs(raw),
            Self::GitStatus
                if raw.lines().any(|line| {
                    matches!(
                        line,
                        "Changes to be committed:"
                            | "Changes not staged for commit:"
                            | "Unmerged paths:"
                    )
                }) =>
            {
                let mut result = String::new();
                let mut tracked = false;
                for line in raw.lines() {
                    let mut display = line;
                    if !line.starts_with(char::is_whitespace) && !line.is_empty() {
                        tracked = matches!(
                            line,
                            "Changes to be committed:"
                                | "Changes not staged for commit:"
                                | "Unmerged paths:"
                        );
                    } else if tracked {
                        for (label, short) in [
                            ("modified:", "M "),
                            ("new file:", "A "),
                            ("deleted:", "D "),
                            ("renamed:", "R "),
                            ("typechange:", "T "),
                            ("both modified:", "UU "),
                        ] {
                            if let Some(path) = line.trim_start().strip_prefix(label) {
                                result.push_str(short);
                                display = path.trim_start();
                                break;
                            }
                        }
                    }
                    result.push_str(display);
                    result.push('\n');
                }
                Some(result)
            }
            Self::GitDiff if raw.starts_with("diff --git ") && raw.contains("\n@@ ") => {
                let mut body = String::new();
                let mut hunk = false;
                let mut omitted = 0;
                let mut previous_context = false;
                let mut lines = raw.lines().peekable();
                while let Some(line) = lines.next() {
                    if line.starts_with("diff --git ") {
                        hunk = false;
                    } else if line.starts_with("@@ ") {
                        hunk = true;
                    }
                    let context = hunk && line.starts_with(' ');
                    if context
                        && previous_context
                        && lines.peek().is_some_and(|next| next.starts_with(' '))
                        && self.kind(line) == Kind::Ordinary
                    {
                        omitted += 1;
                    } else {
                        body.push_str(line);
                        body.push('\n');
                    }
                    previous_context = context;
                }
                (omitted > 0).then(|| {
                    format!("[compact diff: {omitted} context lines omitted; not a patch]\n{body}")
                })
            }
            Self::GitLog if raw.starts_with("commit ") && raw.contains("\nAuthor: ") => {
                let mut last_author = "";
                let mut body = String::new();
                let mut count = 0;
                for line in raw.lines() {
                    if line.starts_with("Author: ") && line == last_author {
                        count += 1;
                        continue;
                    }
                    if line.starts_with("Author: ") {
                        last_author = line;
                    }
                    body.push_str(line);
                    body.push('\n');
                }
                (count > 0).then(|| {
                    format!("[compact log: {count} repeated author lines omitted]\n{body}")
                })
            }
            Self::Rg => group_matches(raw),
            Self::Json => summarize_json(raw),
            _ => None,
        }
    }
}

fn progress(text: &str) -> bool {
    text.trim()
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix("%]"))
        .is_some_and(|percent| percent.trim().parse::<u8>().is_ok_and(|value| value <= 100))
}

fn group_matches(raw: &str) -> Option<String> {
    let mut body = String::new();
    let mut last = "";
    let mut grouped = false;
    for line in raw.lines() {
        let offset = if matches!(
            line.as_bytes(),
            [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
        ) {
            2
        } else {
            0
        };
        let location = line[offset..].find(':').map(|index| index + offset);
        let path = location.and_then(|position| {
            let (number, _) = line[position + 1..].split_once(':')?;
            (number.parse::<u64>().is_ok() && position > offset).then_some(&line[..position])
        });
        if let Some(path) = path
            && path == last
        {
            grouped = true;
            body.push_str(&line[path.len()..]);
        } else {
            body.push_str(line);
        }
        last = path.unwrap_or_default();
        body.push('\n');
    }
    grouped.then(|| format!("[compact rg: :line continues the same path]\n{body}"))
}

fn summarize_json(raw: &str) -> Option<String> {
    let mut value = crate::hook::strict::decode(raw.as_bytes()).ok()?;
    let shape = match &value {
        Value::Object(entries) => format!("object, {} keys", entries.len()),
        Value::Array(items) => format!("array, {} items", items.len()),
        _ => return None,
    };
    let mut omitted = 0;
    match &mut value {
        Value::Object(entries) => {
            for (key, item) in entries.iter_mut() {
                if let Value::Array(items) = item
                    && !protected_key(key)
                {
                    omitted += sample(items);
                }
            }
        }
        Value::Array(items) => omitted = sample(items),
        _ => unreachable!(),
    }
    Some(format!(
        "[json: {shape}; {omitted} array entries omitted]\n{value}\n"
    ))
}

fn json_signal(text: &str) -> bool {
    static SOURCE: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
        regex::bytes::Regex::new(r"(?-u:-->[ \t]+|[^: \t\r\n]+:[0-9]+:[0-9]+)").unwrap()
    });
    SOURCE.is_match(text.as_bytes())
        || text
            .split(['\n', '\r', '\t'])
            .any(|line| Family::Json.kind(line) != Kind::Ordinary)
}

fn protected_key(key: &str) -> bool {
    matches!(key, "diagnostics" | "locations" | "stack" | "context") || json_signal(key)
}

fn json_evidence(value: &Value) -> bool {
    match value {
        Value::String(text) => json_signal(text),
        Value::Array(items) => items.iter().any(json_evidence),
        Value::Object(fields) => {
            let location = fields
                .get("file")
                .and_then(Value::as_str)
                .is_some_and(|path| !path.is_empty())
                && fields.get("line").is_some_and(Value::is_u64)
                && fields.get("column").is_some_and(Value::is_u64);
            location
                || fields
                    .iter()
                    .any(|(key, value)| protected_key(key) || json_evidence(value))
        }
        _ => false,
    }
}

fn sample(items: &mut Vec<Value>) -> usize {
    let total = items.len();
    let mut index = 0;
    items.retain(|item| {
        index += 1;
        index <= 2 || index == total || json_evidence(item)
    });
    total - items.len()
}
