use super::{Rule, Segment, file, limit, number};

pub(in crate::compact::rewrite) fn names(name: &str) -> Option<&'static [&'static str]> {
    const COMMANDS: &[&[&str]] = &[
        &["get-content", "gc"],
        &["get-childitem", "gci"],
        &["get-process", "gps"],
        &["get-ciminstance"],
        &["select-string", "sls"],
        &["select-object", "select"],
        &["sort-object", "sort"],
        &["where-object", "where", "?"],
        &["format-table", "ft"],
        &["group-object", "group"],
        &["out-string"],
    ];
    COMMANDS
        .iter()
        .copied()
        .find(|names| names.iter().any(|s| name.eq_ignore_ascii_case(s)))
}

pub(in crate::compact::rewrite) fn canonical(name: &str) -> Option<&'static str> {
    Some(names(name)?[0])
}

pub(in crate::compact::rewrite) fn is_where(name: &str) -> bool {
    canonical(name) == Some("where-object")
}

pub(in crate::compact::rewrite) fn alias_denied(
    name: &str,
    args: &[&str],
    raw: Option<&str>,
    rules: &[Rule<'_>],
) -> bool {
    let Some(names) = names(name) else {
        return false;
    };
    let tail = raw.and_then(|raw| raw.find(char::is_whitespace).map(|at| raw[at..].trim_end()));
    names.iter().any(|&alias| {
        let cooked = std::iter::once(alias)
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ");
        let literal = format!("{alias}{}", tail.unwrap_or_default());
        rules
            .iter()
            .any(|r| r.matches(&cooked) || r.matches(&literal))
    })
}

// A rule can mix aliases across stages and extend into the added filter.
// None means we cannot check every spelling within the budget.
pub(super) fn pipeline_denied(
    command: &str,
    appended: &str,
    segments: &[Segment],
    denied: impl Fn(&str) -> bool,
) -> Option<bool> {
    const MAX_SPELLINGS: usize = 64;
    let mut choices = Vec::new();
    let mut count = 1;
    for segment in segments {
        let program = &segment.words[0];
        if let Some(aliases) = names(&program.text).filter(|names| names.len() > 1) {
            count *= aliases.len();
            if count > MAX_SPELLINGS {
                return None;
            }
            choices.push((program.start..program.start + program.text.len(), aliases));
        }
    }

    // Only substitute command names. Keep arguments, separators and quotes
    // byte-for-byte and reuse a single buffer for the Cartesian product.
    let mut policy = String::with_capacity(command.len() + appended.len());
    for mut spelling in 0..count {
        policy.clear();
        let mut start = 0;
        for (range, aliases) in &choices {
            policy.push_str(&command[start..range.start]);
            policy.push_str(aliases[spelling % aliases.len()]);
            spelling /= aliases.len();
            start = range.end;
        }
        policy.push_str(&command[start..]);
        if denied(policy.trim()) {
            return Some(true);
        }
        policy.push_str(appended);
        if denied(policy.trim()) {
            return Some(true);
        }
    }
    Some(false)
}

// Read comma arrays before dropping quotes. A quoted path containing a
// comma is one operand, and cannot disguise a second path or a switch.
pub(super) fn stage<'a>(name: &'a str, raw: &'a str) -> Option<Vec<&'a str>> {
    let mut tail = raw.strip_prefix(name)?;
    if !tail.is_empty() && !tail.starts_with([' ', '\t']) {
        return None;
    }
    if is_where(name) {
        return Some(vec![name, predicate(tail.trim_start_matches([' ', '\t']))?]);
    }
    let mut words = vec![name];
    while !tail.is_empty() {
        if words.len() >= 128 {
            return None;
        }
        tail = tail.trim_start_matches([' ', '\t']);
        match tail.chars().next()? {
            ',' => {
                words.push(",");
                tail = &tail[1..];
            }
            quote @ ('\'' | '"') => {
                let end = tail[1..].find(quote)? + 1;
                let value = &tail[1..end];
                if !super::literal(&tail[..=end], value, false)
                    || value.starts_with('-')
                    || value == ","
                {
                    return None;
                }
                words.push(value);
                tail = &tail[end + 1..];
                if !tail.is_empty() && !tail.starts_with([' ', '\t', ',']) {
                    return None;
                }
            }
            _ => {
                let end = tail.find([' ', '\t', ',']).unwrap_or(tail.len());
                let value = &tail[..end];
                if !super::literal(value, value, false)
                    && !value
                        .strip_prefix('*')
                        .is_some_and(|s| s.is_empty() || super::literal(s, s, false))
                {
                    return None;
                }
                words.push(value);
                tail = &tail[end..];
            }
        }
    }
    Some(words)
}

// No script evaluation. The entire block must be one comparison against
// a quoted literal or an integer. Return only the field for shape checking.
fn predicate(raw: &str) -> Option<&str> {
    use regex::Regex;
    use std::sync::LazyLock;
    static COMPARISON: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?i-u:(\x24_(?:\.[a-z][a-z0-9]*)?|[a-z][a-z0-9]*)[ \t]+",
            r"-(?:match|notmatch|like|notlike|eq|ne))[ \t]+(.+)$"
        ))
        .unwrap()
    });
    let block = raw.starts_with('{');
    let expr = if block {
        raw[1..].strip_suffix('}')?.trim_matches([' ', '\t'])
    } else {
        raw
    };
    let parts = COMPARISON.captures(expr)?;
    let field = parts.get(1)?.as_str();
    if block != field.starts_with("$_") {
        return None;
    }
    let rhs = parts.get(2)?.as_str();
    if !rhs.bytes().all(|b| b.is_ascii_digit())
        && !(rhs.starts_with(['\'', '"'])
            && rhs.len() >= 3
            && super::literal(rhs, rhs.get(1..rhs.len() - 1)?, false))
    {
        return None;
    }
    Some(field.strip_prefix("$_.").unwrap_or(field))
}

pub(super) fn source(words: &[&str], out_string_only: bool) -> Option<(Shape, &'static str)> {
    let lower = lower(&words[1..]);
    let args: Vec<_> = lower.iter().map(String::as_str).collect();
    match canonical(words[0])? {
        "get-content" => Some((files(&args, Source::Content, out_string_only)?, "file-read")),
        "get-childitem" => {
            let shape = files(&args, Source::Children, false)?;
            Some((
                shape,
                if shape == Shape::Text {
                    "file-list"
                } else {
                    "file-table"
                },
            ))
        }
        "select-string" => Some((files(&args, Source::Search, false)?, "select-string")),
        "get-process" if process(&args) => Some((Shape::Processes, "ops-table")),
        "get-ciminstance" if cim(&args) => Some((Shape::Cim, "ops-table")),
        _ => None,
    }
}

// A small subset of local Win32_Process filters. The caller has already
// folded ASCII case and checked PowerShell quoting and interpolation.
fn cim_filter(filter: &str) -> bool {
    filter.split(" or ").enumerate().all(|(i, term)| {
        let Some((field, value)) = term.split_once('=') else {
            return false;
        };
        let value = value.trim_matches([' ', '\t']);
        i < 16
            && match field.trim_matches([' ', '\t']) {
                "name" => ['\'', '"'].iter().any(|&quote| {
                    value
                        .strip_prefix(quote)
                        .and_then(|v| v.strip_suffix(quote))
                        .is_some_and(|name| {
                            !name.trim().is_empty()
                                && name.len() <= 255
                                && name
                                    .chars()
                                    .all(|c| c.is_alphanumeric() || " ._-()".contains(c))
                        })
                }),
                "processid" | "parentprocessid" => {
                    value.bytes().all(|b| b.is_ascii_digit()) && value.parse::<u32>().is_ok()
                }
                _ => false,
            }
    })
}

fn cim(args: &[&str]) -> bool {
    let mut args = args.iter().copied();
    let (mut class, mut filter, mut silent) = (false, false, false);
    while let Some(word) = args.next() {
        match word {
            "win32_process" if !class => class = true,
            "-classname" if !class && args.next() == Some("win32_process") => class = true,
            "-filter" if !filter && args.next().is_some_and(cim_filter) => filter = true,
            "-erroraction" if !silent && args.next() == Some("silentlycontinue") => silent = true,
            _ => return false,
        }
    }
    class
}

/// This is one fixed, scoped pipeline stage. The only substitution is a built-in
/// Keel filter chosen by the recognizer. Use a steppable pipeline instead of
/// collecting $input in an end block. Finish the native filter *after* observing
/// the upstream exit code, even when no objects arrived. PS 5.1 defaults to ASCII.
/// On Windows PowerShell 5.1, End starts the native process. Its stdin writer
/// takes the preamble from Console.InputEncoding independently of $OutputEncoding.
pub(crate) fn filter(command: &str) -> String {
    format!(
        "& {{ begin {{ $OutputEncoding = [Text.UTF8Encoding]::new($false); \
         $p = {{ {command} }}.GetSteppablePipeline(); $p.Begin($true, $ExecutionContext) }} \
         process {{ $p.Process($_) }} \
         end {{ $c = $ExecutionContext.SessionState.PSVariable.GetValue('global:LASTEXITCODE'); \
         $bom = $PSVersionTable.PSVersion.Major -eq 5 -and \
         [Console]::InputEncoding.CodePage -eq 65001 -and [Console]::InputEncoding.GetPreamble().Length; \
         try {{ if ($bom) {{ $enc = [Console]::InputEncoding; [Console]::InputEncoding = $OutputEncoding }}; \
         $p.End() }} finally {{ if ($bom) {{ [Console]::InputEncoding = $enc }}; $global:LASTEXITCODE = $c }} }} }}"
    )
}

fn lower(words: &[&str]) -> Vec<String> {
    words.iter().map(|s| s.to_ascii_lowercase()).collect()
}

struct Args<'a>(&'a [&'a str]);

impl<'a> Args<'a> {
    fn pop(&mut self) -> Option<&'a str> {
        let (word, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(word)
    }

    fn list(&mut self, first: &'a str, valid: impl Fn(&str) -> bool) -> Option<()> {
        if !valid(first) {
            return None;
        }
        while self.0.first() == Some(&",") {
            self.pop();
            if !valid(self.pop()?) {
                return None;
            }
        }
        Some(())
    }
}

fn once(seen: &mut Vec<&'static str>, key: &'static str) -> Option<()> {
    if seen.contains(&key) {
        return None;
    }
    seen.push(key);
    Some(())
}

fn path(value: &str, wildcard: bool) -> bool {
    // Reject providers, streams, network/device names and path patterns
    // outside the final component. Preserve the existing file type exclusions.
    let value = value.replace('\\', "/");
    let leaf = value.rsplit('/').next().unwrap_or_default();
    let mut target = value.as_str();
    let plain;
    if wildcard && leaf.contains(['*', '?']) {
        plain = format!(
            "{}{}",
            &value[..value.len() - leaf.len()],
            leaf.replace(['*', '?'], "x")
        );
        target = &plain;
    }
    file(target)
        && !value.contains(['[', ']', '|', '<', '>', '"'])
        && !value.split('/').any(|part| {
            let stem = part.split('.').next().unwrap_or_default().trim_end();
            matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
                || matches!(
                    stem.as_bytes(),
                    [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
                )
                || !matches!(part, "." | "..") && part.ends_with([' ', '.'])
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Content,
    Children,
    Search,
    PipeSearch,
}

fn files(args: &[&str], source: Source, out_string_only: bool) -> Option<Shape> {
    use Source::*;
    let search = matches!(source, Search | PipeSearch);
    let mut words = Args(args);
    let mut seen = Vec::new();
    while let Some(word) = words.pop() {
        let key = match word {
            "-encoding"
                if source != Children
                    && matches!(words.pop()?, "utf8" | "utf8bom" | "utf8nobom") =>
            {
                "encoding"
            }
            "-totalcount" | "-head" | "-tail" | "-first" | "-last"
                if source == Content && limit(words.pop()?) =>
            {
                "count"
            }
            "-raw" if source == Content && out_string_only => "count",
            "-erroraction" if words.pop()? == "silentlycontinue" => "error",
            "-recurse" if source == Children => "recurse",
            "-file" | "-directory" if source == Children => "kind",
            "-force" if source == Children => "force",
            "-name" if source == Children => "name",
            "-depth" if source == Children && number(words.pop()?) => "depth",
            "-filter" if source == Children => {
                let pattern = words.pop()?;
                if pattern.contains(['/', '\\']) || !path(pattern, true) {
                    return None;
                }
                "filter"
            }
            "-simplematch" if search => "simple",
            "-casesensitive" if search => "case",
            "-context" if search && number(words.pop()?) => {
                if words.0.first() == Some(&",") {
                    words.pop();
                    if !number(words.pop()?) {
                        return None;
                    }
                }
                "context"
            }
            "-pattern" if search => {
                let value = words.pop()?;
                words.list(value, |s| !s.starts_with('-') && s != ",")?;
                "pattern"
            }
            _ if !word.starts_with('-')
                && search
                && !seen.contains(&"pattern")
                && !args.contains(&"-pattern") =>
            {
                words.list(word, |s| !s.starts_with('-') && s != ",")?;
                "pattern"
            }
            _ if source != PipeSearch => {
                let first = match word {
                    "-literalpath" | "-path" => words.pop()?,
                    _ if !word.starts_with('-') => word,
                    _ => return None,
                };
                words.list(first, |s| {
                    path(s, source != Content && word != "-literalpath")
                })?;
                "path"
            }
            _ => return None,
        };
        once(&mut seen, key)?;
    }
    match source {
        Content if seen.contains(&"path") => Some(Shape::Text),
        Children if seen.contains(&"name") => Some(Shape::Text),
        Children => Some(Shape::Files),
        Search | PipeSearch
            if seen.contains(&"pattern") && (source == PipeSearch || seen.contains(&"path")) =>
        {
            Some(Shape::Matches)
        }
        _ => None,
    }
}

fn process(args: &[&str]) -> bool {
    let mut words = Args(args);
    let mut selected = false;
    let mut error = false;
    while let Some(word) = words.pop() {
        if word == "-erroraction" && !error && words.pop() == Some("silentlycontinue") {
            error = true;
            continue;
        }
        if selected {
            return false;
        }
        selected = true;
        let value = match word {
            "-id" | "-name" => words.pop().unwrap_or_default(),
            _ if !word.starts_with('-') => word,
            _ => return false,
        };
        if words
            .list(value, |s| {
                if word == "-id" {
                    s.parse::<u32>().is_ok()
                } else {
                    !s.is_empty()
                        && !s.starts_with('-')
                        && s.chars().all(|c| c.is_alphanumeric() || "._-*".contains(c))
                }
            })
            .is_none()
        {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Text,
    Matches,
    Cim,
    CimFields,
    Files,
    FileNames,
    Scalar,
    Processes,
    Groups,
    Table,
    Rendered,
}

impl Shape {
    pub(super) fn needs_render(self) -> bool {
        !matches!(self, Self::Text | Self::Rendered)
    }

    fn field(self, s: &str) -> bool {
        match self {
            Self::Files => matches!(
                s,
                "name"
                    | "fullname"
                    | "length"
                    | "extension"
                    | "lastwritetime"
                    | "creationtime"
                    | "mode"
                    | "directoryname"
                    | "psiscontainer"
                    | "attributes"
            ),
            Self::Matches => matches!(s, "path" | "filename" | "linenumber" | "line" | "pattern"),
            Self::Cim | Self::CimFields => matches!(
                s,
                "name"
                    | "processid"
                    | "parentprocessid"
                    | "creationdate"
                    | "sessionid"
                    | "threadcount"
                    | "handlecount"
                    | "workingsetsize"
                    | "kernelmodetime"
                    | "usermodetime"
                    | "virtualsize"
                    | "privatepagecount"
            ),
            Self::Groups => matches!(s, "name" | "count"),
            Self::Processes => matches!(
                s,
                "name"
                    | "processname"
                    | "id"
                    | "cpu"
                    | "handles"
                    | "handlecount"
                    | "si"
                    | "sessionid"
                    | "ws"
                    | "workingset"
                    | "workingset64"
                    | "pm"
                    | "npm"
                    | "starttime"
                    | "responding"
                    | "path"
                    | "mainwindowtitle"
                    | "company"
                    | "privatememorysize64"
                    | "physicalmemory"
                    | "totalprocessortime"
            ),
            _ => false,
        }
    }

    fn projection(self, args: &[&str], table: bool) -> Option<Self> {
        let mut words = Args(args);
        let mut seen = Vec::new();
        let mut result = self;
        while let Some(word) = words.pop() {
            let key = match word {
                "-first" if !table && limit(words.pop()?) => "first",
                "-last" if !table && limit(words.pop()?) => "last",
                "-skip" if !table && number(words.pop()?) => "skip",
                "-autosize" if table => "auto",
                "-wrap" if table => "wrap",
                "-hidetableheaders" if table => "hide",
                "-expandproperty" if !table => {
                    let field = words.pop()?;
                    if !self.field(field) {
                        return None;
                    }
                    result = match field {
                        "name" | "fullname" if self == Self::Files => Self::FileNames,
                        "name" | "processname" | "path" | "line" | "filename" | "pattern"
                        | "extension" | "directoryname" | "mode" | "company"
                        | "mainwindowtitle" => Self::Text,
                        _ => Self::Scalar,
                    };
                    "fields"
                }
                _ => {
                    let first = if word == "-property" {
                        words.pop()?
                    } else {
                        word
                    };
                    words.list(first, |s| self.field(s))?;
                    if self == Self::Cim {
                        result = Self::CimFields;
                    }
                    "fields"
                }
            };
            once(&mut seen, key)?;
        }
        if table {
            (result != Self::Cim).then_some(Self::Table)
        } else {
            (!seen.is_empty()).then_some(result)
        }
    }

    fn sort(self, args: &[&str]) -> Option<Self> {
        let mut words = Args(args);
        let mut seen = Vec::new();
        while let Some(word) = words.pop() {
            let key = match word {
                "-descending" => "desc",
                "-unique" => "unique",
                _ => {
                    let first = if word == "-property" {
                        words.pop()?
                    } else {
                        word
                    };
                    words.list(first, |s| self.field(s))?;
                    "fields"
                }
            };
            once(&mut seen, key)?;
        }
        (seen.contains(&"fields")
            || seen.contains(&"unique")
            || matches!(self, Self::Text | Self::Scalar))
        .then_some(self)
    }

    pub(super) fn next(self, stage: &[&str]) -> Option<Self> {
        let lower = lower(&stage[1..]);
        let args: Vec<_> = lower.iter().map(String::as_str).collect();
        let args = args.as_slice();
        let objects = self.needs_render() && self != Self::Table;
        match canonical(stage[0])? {
            "out-string" if !matches!(self, Self::Rendered | Self::Cim) => match args {
                [] => Some(Self::Rendered),
                ["-width", width] if limit(width) => Some(Self::Rendered),
                ["-stream"] => Some(Self::Text),
                ["-stream", "-width", width] | ["-width", width, "-stream"] if limit(width) => {
                    Some(Self::Text)
                }
                _ => None,
            },
            "group-object" if self == Self::Processes => {
                let args = args.strip_prefix(&["-property"]).unwrap_or(args);
                matches!(
                    args,
                    ["name" | "processname"] | ["name" | "processname", "-noelement"]
                )
                .then_some(Self::Groups)
            }
            "where-object" if objects || self == Self::Text => {
                matches!(args, [field] if *field == "$_" || self.field(field)).then_some(self)
            }
            "select-string" if matches!(self, Self::Text | Self::Files) => {
                files(args, Source::PipeSearch, false)
            }
            "sort-object" if objects || self == Self::Text => self.sort(args),
            "select-object" if objects || self == Self::Text => self.projection(args, false),
            "format-table" if objects => self.projection(args, true),
            _ => None,
        }
    }
}
