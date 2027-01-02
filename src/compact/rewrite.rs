//! Offline shell rewriting. Inspect cooked words, but insert only into the original
//! string. In particular, never reproduce shell quoting from a parsed argv.

mod display;
mod numbered;

pub(crate) use display::powershell::filter as powershell_filter;

/// Some Windows hosts use "Bash" for the system shell. An alias alone
/// cannot tell us whether a PowerShell-only stage will parse there.
pub(crate) fn has_powershell_stage(command: &str) -> bool {
    lex(command).segments.iter().any(|segment| {
        segment.words.first().is_some_and(|word| {
            display::powershell::canonical(&word.text)
                .is_some_and(|name| word.text.eq_ignore_ascii_case(name))
        })
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RewriteOutcome {
    Rewritten(String),
    Passthrough,
    Denied,
}

const WRAPPER: &str = "keel run --compact -- ";

#[derive(Default)]
struct Word {
    start: usize,
    text: String,
}

#[derive(Default)]
struct Segment {
    words: Vec<Word>,
    redirect: Option<Redirect>,
    skip: bool,
    piped: bool,
    producer: bool,
    end: usize,
}

enum Redirect {
    Input,
    Output,
    Stderr,
}

impl Segment {
    fn push(&mut self, word: &mut Option<Word>) {
        if let Some(word) = word.take() {
            if let Some(redirect) = self.redirect.take() {
                self.skip |= match redirect {
                    Redirect::Input => false,
                    Redirect::Output => true,
                    Redirect::Stderr => !matches!(word.text.as_str(), "/dev/null" | "$null"),
                };
            } else {
                self.words.push(word);
            }
        }
    }
}

#[derive(Default)]
struct Script {
    segments: Vec<Segment>,
    unsupported: bool,
    redirected: bool,
    stderr_merge: Option<usize>,
    predicate: bool,
}

fn lex(command: &str) -> Script {
    let mut script = Script {
        unsupported: command.contains(['\n', '\r', '\0']),
        ..Script::default()
    };
    let mut part = Segment::default();
    let mut word: Option<Word> = None;
    let mut quote = None;
    let mut nested = Vec::new();
    let mut heredocs = Vec::new();
    let mut chars = command.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        let next = chars.peek().map(|&(_, c)| c);
        let start = || Word {
            start: i,
            text: String::new(),
        };
        if quote != Some('\'') && ch == '\\' {
            let token = word.get_or_insert_with(start);
            if let Some(c) = next
                && (c.is_whitespace() || "'\"\\;|&<>()$`#".contains(c))
            {
                chars.next();
                token.text.push(c);
            } else {
                // Preserve Windows path separators when inspecting the basename.
                token.text.push(ch);
                script.unsupported |= next.is_none();
            }
            continue;
        }
        if quote == Some(ch) {
            quote = None;
            continue;
        }
        if quote.is_none() && matches!(ch, '\'' | '"') {
            word.get_or_insert_with(start);
            quote = Some(ch);
            continue;
        }
        // Unsupported scopes still participate in the denial pass. Save the
        // outer quote so that "$(tool ...)" cannot swallow a following command.
        let substitution = quote != Some('\'') && ch == '$' && next == Some('(');
        let tick = quote != Some('\'') && ch == '`';
        let paren = quote.is_none() && matches!(ch, '(' | ')');
        if substitution || tick || paren {
            script.unsupported = true;
            if substitution {
                chars.next();
            }
            if ch == ')' || (tick && nested.last().is_some_and(|&(end, _, _, _)| end == '`')) {
                part.push(&mut word);
                script.segments.push(std::mem::take(&mut part));
                if let Some((_, outer_quote, outer_part, outer_word)) = nested.pop() {
                    (quote, part, word) = (outer_quote, outer_part, outer_word);
                }
            } else {
                word.get_or_insert_with(start).text.push('$');
                nested.push((
                    if tick { '`' } else { ')' },
                    quote.take(),
                    std::mem::take(&mut part),
                    word.take(),
                ));
            }
            continue;
        }
        if quote.is_some() {
            word.get_or_insert_with(start).text.push(ch);
            continue;
        }
        // Semicolons in PowerShell hashtables and script blocks need a parser
        // that understands their scope. Keep scanning for denials only.
        if ch == '{'
            && word.as_ref().is_none_or(|w| {
                matches!(w.text.as_str(), "@" | "%" | "?")
                    || w.text.trim_end_matches('@').ends_with(['=', ',', ':', ']'])
            })
        {
            if part.piped
                && part.words.len() == 1
                && display::powershell::is_where(&part.words[0].text)
            {
                // Only the full display recognizer may validate this block.
                script.predicate = true;
            } else {
                script.unsupported = true;
            }
        }
        match ch {
            '#' if word.is_none() => while chars.next_if(|&(_, c)| c != '\n').is_some() {},
            '<' | '>' => {
                let fd = word
                    .as_ref()
                    .filter(|w| !w.text.is_empty() && w.text.bytes().all(|b| b.is_ascii_digit()));
                let stderr = fd.is_some_and(|w| w.text == "2");
                // Keep the exact byte position of a sole, unquoted merge.
                // A second redirect anywhere invalidates the exception.
                script.stderr_merge = fd
                    .filter(|w| {
                        !script.redirected
                            && script.segments.is_empty()
                            && !part.words.is_empty()
                            && command[w.start..].starts_with("2>&1")
                    })
                    .map(|w| w.start);
                script.redirected = true;
                if fd.is_some() {
                    word = None;
                } else {
                    part.push(&mut word);
                }
                if ch == '<' && next == Some('<') {
                    script.unsupported = true;
                    let tail = &command[i + 2..];
                    let delimiter = tail
                        .strip_prefix('-')
                        .unwrap_or(tail)
                        .trim_start_matches([' ', '\t'])
                        .split([' ', '\t', '\r', '\n', '|', ';', '&', '<', '>'])
                        .next()
                        .unwrap_or("")
                        .trim_matches(['\'', '"']);
                    if !delimiter.is_empty() {
                        heredocs.push((delimiter, tail.starts_with('-')));
                    }
                }
                if next == Some('&') {
                    chars.next();
                    let dest = chars.next();
                    part.skip |= !stderr
                        || ch != '>'
                        || !matches!(dest, Some((_, '1')))
                        || chars
                            .peek()
                            .is_some_and(|(_, c)| !c.is_whitespace() && !";&|".contains(*c));
                } else {
                    if next == Some(ch) {
                        chars.next();
                    }
                    part.skip |= part.redirect.is_some();
                    part.redirect = Some(match (ch, next) {
                        ('<', _) => Redirect::Input,
                        ('>', Some('>')) => Redirect::Output,
                        _ if stderr => Redirect::Stderr,
                        _ => Redirect::Output,
                    });
                }
            }
            ';' | '\n' | '&' | '|' => {
                part.push(&mut word);
                let double = matches!(ch, '&' | '|') && next == Some(ch);
                if double {
                    chars.next();
                }
                script.unsupported |= (ch == '&' && !double) || part.words.is_empty();
                let pipe = ch == '|' && !double;
                part.producer = pipe;
                part.end = i;
                script.segments.push(std::mem::take(&mut part));
                part.piped = pipe;
                if ch == '\n' {
                    // A quoted heredoc may contain command-looking data. Resume
                    // denial checks after its closing delimiter.
                    for (delimiter, tabs) in heredocs.drain(..) {
                        while let Some(&(start, _)) = chars.peek() {
                            let line = command[start..]
                                .split_once('\n')
                                .map_or(&command[start..], |(line, _)| line);
                            while chars.next_if(|&(_, c)| c != '\n').is_some() {}
                            chars.next();
                            let line = line.trim_end_matches('\r');
                            if (if tabs {
                                line.trim_start_matches('\t')
                            } else {
                                line
                            }) == delimiter
                            {
                                break;
                            }
                        }
                    }
                }
            }
            c if c.is_whitespace() => part.push(&mut word),
            _ => word.get_or_insert_with(start).text.push(ch),
        }
    }
    part.push(&mut word);
    part.end = command.len();
    script.unsupported |=
        quote.is_some() || (part.words.is_empty() && command.trim_end().ends_with(['|', '&']));
    script.segments.push(part);
    for (_, _, mut outer, mut token) in nested {
        outer.push(&mut token);
        script.segments.push(outer);
    }
    script
}

fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(key, _)| {
        key.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
            && key.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
    })
}

pub(super) fn basename(program: &str) -> String {
    let mut name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.ends_with(".exe")
        || name.ends_with(".bat")
        || name.ends_with(".cmd")
        || name.ends_with(".com")
    {
        name.truncate(name.len() - 4);
    }
    name
}

enum Rule<'a> {
    Prefix(&'a str),
    Glob(globset::GlobMatcher, &'a str),
}

impl<'a> Rule<'a> {
    fn parse(pattern: &'a str) -> Option<Self> {
        let pattern = pattern.trim();
        let pattern = pattern
            .strip_prefix("Bash(")
            .or_else(|| pattern.strip_prefix("PowerShell("))
            .and_then(|p| p.strip_suffix(')'))
            .unwrap_or(pattern)
            .trim();
        if pattern.is_empty() {
            return None;
        }
        let prefix = pattern
            .strip_suffix(":*")
            .or_else(|| pattern.strip_suffix(" *"))
            .unwrap_or(pattern);
        if !prefix.contains(['*', '?', '[', '{']) || prefix == "?" && pattern.ends_with(":*") {
            return Some(Self::Prefix(prefix));
        }
        Some(
            globset::GlobBuilder::new(pattern)
                .case_insensitive(true)
                .backslash_escape(false)
                .build()
                .map_or(Self::Prefix(pattern), |glob| {
                    Self::Glob(glob.compile_matcher(), pattern)
                }),
        )
    }

    fn matches(&self, text: &str) -> bool {
        match self {
            Self::Prefix(prefix) => text
                .get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix)),
            // A literal PowerShell predicate can also look like glob syntax.
            Self::Glob(glob, pattern) => glob.is_match(text) || pattern.eq_ignore_ascii_case(text),
        }
    }
}

fn short(arg: &str, flag: char) -> bool {
    arg.strip_prefix('-')
        .is_some_and(|flags| !flags.starts_with('-') && flags.contains(flag))
}

fn destructive(name: &str, args: &[&str]) -> bool {
    let flags = &args[..args.iter().position(|s| *s == "--").unwrap_or(args.len())];
    let has = |arg: &str| flags.contains(&arg);
    let flag = |c| flags.iter().any(|a| short(a, c));
    match name {
        "sudo" | "su" | "doas" | "dd" | "mkfs" | "fdisk" | "shutdown" | "reboot" => true,
        name if name.starts_with("mkfs.") => true,
        "rm" | "remove-item" | "ri" | "del" | "erase" | "rmdir" | "rd" => {
            let ps = |key: &str| flags.iter().any(|s| s.eq_ignore_ascii_case(key));
            let recursive = flags.iter().any(|arg| {
                !arg.eq_ignore_ascii_case("-force") && (short(arg, 'r') || short(arg, 'R'))
            });
            (recursive || has("--recursive") || ps("-recurse"))
                && (flag('f') || has("--force") || ps("-force"))
        }
        "chmod" | "chown" => flag('R') || has("--recursive"),
        "git" => {
            let mut words = flags.iter();
            let sub = loop {
                match words.next().copied() {
                    Some(
                        "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env",
                    ) => {
                        words.next();
                    }
                    Some(arg) if arg.starts_with('-') => continue,
                    other => break other,
                }
            };
            let options = words.as_slice();
            match sub {
                Some("push") => options.iter().any(|s| {
                    short(s, 'f')
                        || matches!(*s, "--force" | "--force-with-lease")
                        || s.starts_with("--force-with-lease=")
                }),
                Some("reset") => options.contains(&"--hard"),
                Some("clean") => {
                    options.iter().any(|s| short(s, 'f') || *s == "--force")
                        && options.iter().any(|s| short(s, 'd'))
                }
                _ => false,
            }
        }
        "kubectl" | "oc" => has("delete"),
        "docker" | "podman" => flags.windows(2).any(|pair| pair == ["system", "prune"]),
        "terraform" => has("destroy") || has("apply"),
        "drop" => args
            .first()
            .is_some_and(|s| s.eq_ignore_ascii_case("table") || s.eq_ignore_ascii_case("database")),
        "mysql" | "psql" | "sqlite3" | "sqlcmd" | "mariadb" => {
            let mut prev_drop = false;
            for word in args.iter().flat_map(|s| s.split_ascii_whitespace()) {
                if prev_drop
                    && (word.eq_ignore_ascii_case("table") || word.eq_ignore_ascii_case("database"))
                {
                    return true;
                }
                prev_drop = word.eq_ignore_ascii_case("drop");
            }
            false
        }
        _ => false,
    }
}

pub(super) fn machine_output(args: &[&str]) -> bool {
    args.iter().enumerate().any(|(i, arg)| {
        let (key, value) = arg
            .split_once('=')
            .map_or((*arg, args.get(i + 1).copied()), |(k, v)| (k, Some(v)));
        match key {
            "--json" | "--porcelain" | "--machine" | "--raw" | "-z" | "-0" | "--null"
            | "--null-data" | "--print0" => true,
            "--format" | "-o" | "--output" | "--output-format" | "--message-format"
            | "--test-reporter" => value.is_some_and(|v| {
                matches!(v, "json" | "yaml" | "jsonl" | "ndjson") || v.starts_with("json-")
            }),
            _ => false,
        }
    })
}

fn streaming(name: &str, args: &[&str]) -> bool {
    let follow = matches!(name, "tail" | "journalctl")
        || matches!(
            name,
            "docker" | "kubectl" | "oc" | "podman" | "docker-compose"
        ) && args.contains(&"logs");
    let watch = matches!(name, "vitest" | "jest" | "tsc" | "nodemon");
    args.iter().any(|arg| {
        if matches!(*arg, "--watch=false" | "--follow=false") {
            return false;
        }
        matches!(
            arg.split('=').next(),
            Some("--follow" | "--watch" | "--serve")
        ) || (follow && (*arg == "-f" || *arg == "-F"))
            || (watch && *arg == "-w")
    }) || match name {
        "npm" | "pnpm" | "yarn" | "bun" => {
            matches!(args, ["dev", ..] | ["run" | "run-script", "dev", ..])
        }
        "vite" => !matches!(
            args.first(),
            Some(&"build" | &"optimize" | &"--version" | &"--help")
        ),
        "next" | "nuxi" => args.first() == Some(&"dev"),
        _ => false,
    }
}

fn interactive(name: &str, args: &[&str]) -> bool {
    match name {
        "git" if args.first() == Some(&"add") => args
            .iter()
            .take_while(|arg| **arg != "--")
            .any(|arg| matches!(*arg, "-p" | "--patch" | "-i" | "--interactive")),
        "vim" | "vi" | "nvim" | "nano" | "emacs" | "less" | "more" | "man" | "top" | "htop"
        | "btop" | "ssh" | "scp" | "sftp" | "telnet" | "tmux" | "screen" | "fzf" | "watch"
        | "gdb" | "lldb" | "psql" | "mysql" | "sqlite3" | "redis-cli" | "mongosh" => true,
        "python" | "python3" | "node" | "irb" | "ghci" | "bash" | "sh" | "zsh" | "pwsh"
        | "powershell" => !args.iter().any(|arg| {
            !arg.starts_with('-')
                || matches!(
                    *arg,
                    "-c" | "-m"
                        | "-e"
                        | "-p"
                        | "-lc"
                        | "--eval"
                        | "--test"
                        | "--help"
                        | "--version"
                        | "-V"
                )
                || arg.eq_ignore_ascii_case("-command")
                || arg.eq_ignore_ascii_case("-file")
        }),
        _ => false,
    }
}

fn shell_only(name: &str, program: &str) -> bool {
    // PowerShell resolves these aliases before PATH. An explicit path or
    // executable suffix still selects the external program.
    if program.eq_ignore_ascii_case(name)
        && (cfg!(windows) && matches!(name, "cat" | "ls" | "dir" | "sort")
            || matches!(name, "gps" | "select" | "group" | "ft" | "?"))
    {
        return true;
    }
    matches!(
        name,
        "" | "keel"
            | "rtk"
            | "cd"
            | "pushd"
            | "popd"
            | "export"
            | "unset"
            | "set"
            | "alias"
            | "unalias"
            | "source"
            | "."
            | "true"
            | "false"
            | "exit"
            | "pwd"
            | "echo"
            | "printf"
            | "sl"
            | "cls"
            | "clear-host"
            | "exec"
            | "command"
            | "type"
            | "builtin"
            | "read"
            | "return"
            | "break"
            | "continue"
            | "local"
            | "declare"
            | "eval"
            | "trap"
            | "wait"
            | "jobs"
            | "fg"
            | "bg"
            | "test"
            | "["
            | "[["
            | "!"
            | "time"
            | "where"
            | "foreach"
            | "gci"
            | "gc"
            | "sls"
            | "iex"
    ) || name.starts_with(['$', '@', '{', '}'])
        || name.ends_with(".ps1")
        || name.split_once('-').is_some_and(|(verb, _)| {
            matches!(
                verb,
                "get"
                    | "set"
                    | "select"
                    | "out"
                    | "format"
                    | "write"
                    | "invoke"
                    | "test"
                    | "new"
                    | "remove"
                    | "add"
                    | "clear"
                    | "copy"
                    | "move"
                    | "rename"
                    | "start"
                    | "stop"
                    | "read"
                    | "convert"
                    | "convertto"
                    | "convertfrom"
                    | "import"
                    | "export"
                    | "join"
                    | "split"
                    | "resolve"
                    | "where"
                    | "foreach"
                    | "sort"
                    | "measure"
                    | "group"
                    | "filter"
                    | "compare"
                    | "push"
                    | "pop"
            )
        })
}

fn inspect(command: &str, rules: &[Rule<'_>], extra: &[String], depth: u8) -> RewriteOutcome {
    use RewriteOutcome::*;
    if let Some(outcome) = numbered::rewrite(command, rules, extra) {
        return outcome;
    }
    let mut script = lex(command);
    let mut positions = Vec::new();
    if rules.iter().any(|rule| rule.matches(command.trim())) {
        return Denied;
    }
    for segment in &script.segments {
        let offset = segment
            .words
            .iter()
            .take_while(|w| assignment(&w.text))
            .count();
        let words: Vec<_> = segment.words.iter().map(|w| w.text.as_str()).collect();
        if !rules.is_empty() {
            let text = words.join(" ");
            let raw = segment
                .words
                .first()
                .and_then(|word| command.get(word.start..segment.end));
            if !text.is_empty()
                && rules.iter().any(|rule| {
                    rule.matches(&text) || raw.is_some_and(|s| rule.matches(s.trim_end()))
                })
            {
                return Denied;
            }
        }
        let Some(program) = segment.words.get(offset) else {
            continue;
        };
        let mut name = basename(&program.text);
        let args = &words[offset + 1..];
        if !rules.is_empty() {
            let normalized = std::iter::once(name.as_str())
                .chain(args.iter().copied())
                .collect::<Vec<_>>()
                .join(" ");
            if rules.iter().any(|r| r.matches(&normalized)) {
                return Denied;
            }
            if display::powershell::alias_denied(
                &name,
                args,
                command.get(program.start..segment.end),
                rules,
            ) {
                return Denied;
            }
        }
        if matches!(
            name.as_str(),
            "for"
                | "while"
                | "until"
                | "if"
                | "then"
                | "else"
                | "elif"
                | "fi"
                | "case"
                | "esac"
                | "function"
                | "do"
                | "done"
                | "switch"
                | "try"
                | "catch"
                | "{"
                | "}"
        ) {
            script.unsupported = true;
        }
        let mut effective = args;
        let wrapped = matches!(
            name.as_str(),
            "env"
                | "exec"
                | "command"
                | "time"
                | "nohup"
                | "!"
                | "if"
                | "then"
                | "else"
                | "do"
                | "while"
        );
        if wrapped
            && let Some(n) = args
                .iter()
                .position(|s| !assignment(s) && !s.starts_with('-'))
        {
            name = basename(args[n]);
            effective = &args[n + 1..];
            if !rules.is_empty() {
                let inner = args[n..].join(" ");
                if rules.iter().any(|r| r.matches(&inner)) {
                    return Denied;
                }
            }
        }
        if destructive(&name, effective) {
            return Denied;
        }
        if matches!(
            name.as_str(),
            "sh" | "bash" | "zsh" | "pwsh" | "powershell" | "cmd"
        ) && let Some([_, body]) = effective.windows(2).find(|pair| {
            matches!(pair[0], "-c" | "-lc")
                || pair[0].eq_ignore_ascii_case("-command")
                || pair[0].eq_ignore_ascii_case("/c")
        }) {
            if depth >= 8 {
                script.unsupported = true;
            } else if inspect(body, rules, extra, depth + 1) == Denied {
                return Denied;
            }
        }
        // A pipeline is one unit. Even an unknown last command may consume or
        // produce data for another command, so don't wrap any of its stages.
        if wrapped
            || segment.skip
            || segment.redirect.is_some()
            || script.stderr_merge.is_some_and(|at| {
                program.start < at
                    && command
                        .get(at..segment.end)
                        .is_none_or(|s| s.trim_end() != "2>&1")
            })
            || segment.producer
            || segment.piped
            || shell_only(&name, &program.text)
            || interactive(&name, args)
            || streaming(&name, args)
            || machine_output(args)
            || name == "node"
                && super::developer::may_emit_node_test_output(args)
                && !super::developer::native_node_test(args)
            || name == "gh" && !display::github_command(command, segment, args)
            || name == "git" && args.contains(&"--numstat")
            || extra.iter().any(|item| basename(item) == name)
        {
            continue;
        }
        // A host can explicitly deny the wrapper itself, including a single
        // segment of a compound command or a command after env assignments.
        if !rules.is_empty() {
            let wrapped = format!("{WRAPPER}{}", words[offset..].join(" "));
            if rules.iter().any(|rule| rule.matches(&wrapped)) {
                return Denied;
            }
        }
        positions.push(program.start);
    }
    if script.unsupported || script.predicate && !positions.is_empty() {
        return Passthrough;
    }
    if positions.is_empty() {
        return display::rewrite(command, &script, rules, extra);
    }
    let mut result = String::with_capacity(command.len() + WRAPPER.len() * positions.len());
    let mut copied = 0;
    for start in positions {
        result.push_str(&command[copied..start]);
        result.push_str(WRAPPER);
        copied = start;
    }
    result.push_str(&command[copied..]);
    Rewritten(result)
}

/// Classify every segment before applying any edits. No shell, file or PATH lookup.
pub fn rewrite_command(
    command: &str,
    deny_patterns: &[String],
    extra_passthrough: &[String],
) -> RewriteOutcome {
    let rules: Vec<_> = deny_patterns
        .iter()
        .filter_map(|p| Rule::parse(p))
        .collect();
    inspect(command, &rules, extra_passthrough, 0)
}

#[cfg(test)]
mod tests {
    use super::{RewriteOutcome::*, *};

    fn check(input: &str, expected: RewriteOutcome) {
        assert_eq!(rewrite_command(input, &[], &[]), expected, "{input}");
    }

    #[test]
    fn inserts_without_requoting_or_normalizing_whitespace() {
        for (input, output) in [
            ("git status", "@git status"),
            ("rg needle < input.txt", "@rg needle < input.txt"),
            (
                "  RUST_LOG=debug A='hi && 🦀'\tcargo test 2>&1 ",
                "  RUST_LOG=debug A='hi && 🦀'\t@cargo test 2>&1 ",
            ),
            (
                "cd packages/web && pnpm test",
                "cd packages/web && @pnpm test",
            ),
            (
                "export A=b;tool-a   'x;y'||cargo test &&echo ok; git log",
                "export A=b;@tool-a   'x;y'||@cargo test &&echo ok; @git log",
            ),
            (
                r#"rg 'foo|bar' "a; b" a\&\&b \>c"#,
                r#"@rg 'foo|bar' "a; b" a\&\&b \>c"#,
            ),
            ("rg 'hello' 2>/dev/null", "@rg 'hello' 2>/dev/null"),
            ("git log 2> $null", "@git log 2> $null"),
            (
                "perl script.pl # echo x && git log",
                "@perl script.pl # echo x && git log",
            ),
            (
                "cargo t 2>&1&& tsc --noEmit",
                "@cargo t 2>&1&& @tsc --noEmit",
            ),
            (
                "git status --porcelain; yarn build",
                "git status --porcelain; @yarn build",
            ),
            (
                "echo 'no' && git log >out; dotnet build",
                "echo 'no' && git log >out; @dotnet build",
            ),
            ("tool 2>&1 | jq . && pytest", "tool 2>&1 | jq . && @pytest"),
            (
                "keel run --compact -- git status; make",
                "keel run --compact -- git status; @make",
            ),
        ] {
            let expected = output.replace('@', WRAPPER);
            check(input, Rewritten(expected.clone()));
            check(&expected, Passthrough);
        }
    }

    #[test]
    fn powershell_assignments_paths_and_cmdlets() {
        for (input, output) in [
            (
                "$env:VAR='a;b'; Set-Location dir; npm test; Get-Content log",
                "$env:VAR='a;b'; Set-Location dir; @npm test; Get-Content log",
            ),
            (
                r#"$env:FOO = "hi"; sl C:\dir; C:\tools\git.exe status 2>$null"#,
                r#"$env:FOO = "hi"; sl C:\dir; @C:\tools\git.exe status 2>$null"#,
            ),
            (
                "Get-ChildItem | Select-Object Name; go test ./...",
                "Get-ChildItem | Select-Object Name; @go test ./...",
            ),
            (
                "Write-Host 'a && b'; PnPm.CMD build",
                "Write-Host 'a && b'; @PnPm.CMD build",
            ),
        ] {
            check(input, Rewritten(output.replace('@', WRAPPER)));
        }
        for cmd in [
            "Get-Item",
            "Set-Location",
            "Select-Object",
            "Out-File",
            "Format-Table",
            "Write-Host",
            "Invoke-Expression",
            "Test-Path",
            "New-Item",
            "Remove-Item",
            "Clear-Host",
            "sl",
            "cls",
        ] {
            check(&format!("{cmd} x"), Passthrough);
        }
    }

    #[test]
    fn powershell_blocks_are_not_command_lists() {
        for command in [
            "Get-ChildItem src | Select-Object Name,@{n='isRust';e={$_.Name -match 'rs$'}}",
            "$table = @{name='test'; count = 123}; git status",
            "$table = [ordered]@{name='test'; count = 123}; git status",
            "Get-ChildItem | ForEach-Object { $_.Name; git status }",
            "Get-ChildItem | %{$_.Name; git status}",
        ] {
            check(command, Passthrough);
            check(&format!("{command}; git reset --hard"), Denied);
        }
        for command in ["rg '@{a;b}' src", "git show stash@{0}"] {
            check(command, Rewritten(format!("{WRAPPER}{command}")));
        }
    }

    #[test]
    fn windows_aliases_stay_in_the_shell_but_explicit_executables_can_run() {
        for command in ["ls src", "CAT src/compact.rs", "Dir ."] {
            if cfg!(windows) {
                check(command, Passthrough);
            } else {
                check(command, Rewritten(format!("{WRAPPER}{command}")));
            }
        }
        for command in ["ls.exe -l", "./cat src/compact.rs", r"C:\bin\cat.exe file"] {
            check(command, Rewritten(format!("{WRAPPER}{command}")));
        }
    }

    #[test]
    fn denial_wins_even_in_an_unsupported_or_mixed_script() {
        check("cat <<-EOF\n\thello\n\tEOF\ngit reset --hard", Denied);
        for input in [
            "git push $(git remote) --force",
            "git reset \"$(git rev-parse HEAD)\" --hard",
            "rm -rf out",
            "rm -fr out",
            "rm -R -f x",
            "/usr/bin/rm --force --recursive x",
            "Remove-Item -Force path -Recurse",
            "git push --force",
            "git -C repo push origin main -f",
            "git push --force-with-lease",
            "git push --force-with-lease=branch",
            "git reset --hard",
            "git clean -fd",
            "git clean -dfx",
            "git clean -f -d",
            "sudo git status",
            "su me",
            "doas make",
            "dd if=x",
            "mkfs.ext4 disk",
            "fdisk /dev/foo",
            "shutdown /s",
            "reboot",
            "chmod -R 777 foo",
            "chown -R name dir",
            "kubectl -n stage delete pod name",
            "docker system prune",
            "terraform destroy",
            "terraform apply",
            "DROP table sample",
            "drop DATABASE name",
            "psql -c 'DROP TABLE x'",
            "env X=a git reset --hard",
            "X='a b' git push -f 2>&1",
            "echo $(rm -fr x)",
            "bash -lc 'git status; git reset --hard'",
            "(rm -rf x)",
            "tool | sudo tee file",
            r#"echo "$(git clean -fd)""#,
            "rm -rf x > log",
            "rm -rf x &",
            "echo hi `sudo cmd`",
        ] {
            check(input, Denied);
            check(
                &format!("echo ok; git status && {input} || echo done"),
                Denied,
            );
        }
        for cmd in [
            "rm -f file",
            "git push origin main",
            "git clean -nd",
            "chmod -r file",
            "rg 'rm -rf' .",
            "git log -- 'git push -f'",
        ] {
            check(cmd, Rewritten(format!("{WRAPPER}{cmd}")));
        }
    }

    #[test]
    fn caller_rules_apply_to_every_command_and_extra_names_are_exact() {
        for (rule, input) in [
            ("Bash(*)", "git status"),
            ("Bash(rg *)", "rg x"),
            ("KEY=", "KEY=value"),
        ] {
            assert_eq!(rewrite_command(input, &[rule.into()], &[]), Denied);
        }
        for (rule, input) in [
            ("Bash(git push *)", "cd repo && git push origin main"),
            ("Bash(git push:*)", "git push"),
            ("Bash(cargo publish *)", "ENV=1 cargo publish"),
            ("git * --mirror", "git push --mirror"),
            ("*publish*", "npm publish"),
            ("denied prefix", "git status; denied prefix-value"),
            ("PowerShell(Get-Secret *)", "Get-Secret key"),
            ("npm publish", "npm.cmd publish"),
            ("Bash(tool ?)", "tool x"),
            ("git push", "env A=b git push origin"),
        ] {
            assert_eq!(
                rewrite_command(input, &[rule.into()], &[]),
                Denied,
                "{rule} {input}"
            );
        }
        let extra = ["tool".to_owned()];
        assert_eq!(rewrite_command("TOOL.exe test", &[], &extra), Passthrough);
        assert_eq!(
            rewrite_command("tool a; tool2 x", &[], &extra),
            Rewritten(format!("tool a; {WRAPPER}tool2 x"))
        );
    }

    #[test]
    fn only_the_final_display_is_filtered_once() {
        for (input, format, render) in [
            (
                "rg -n '^(fn |struct )' src -g '*.rs' | rg -i 'one|two' | Select-Object -First 6",
                "rg",
                false,
            ),
            (
                "  rg -n -i 'fn (one|two)[(]|a\\s*=' src src -g '!**/*test.rs' | Select-Object -First 12 ",
                "rg",
                false,
            ),
            (
                r#"rg -n -A37 "foo.*(one|two)" src/ws*go | Select-Object -Skip 10 -First 50"#,
                "rg",
                false,
            ),
            (
                "rg -C 4 '^(one|two)$' 'dir with spaces' | select-object -last 8 | Out-String",
                "rg",
                false,
            ),
            (
                "rg --files -g '*.rs' src | Select-Object -First 10",
                "file-list",
                false,
            ),
            (
                "git ls-files --others --exclude-standard | Out-String -Stream",
                "file-list",
                false,
            ),
            (
                "git diff --unified=2 --no-ext-diff -- 'a b' | Out-String",
                "git-diff",
                false,
            ),
            ("git diff --check | Out-String", "git-diff", false),
            (
                "git diff --numstat -- backend | Out-String",
                "git-diff",
                false,
            ),
            ("git diff --numstat | Out-String", "git-diff", false),
            (
                "Get-Content -LiteralPath 'C:\\a b\\文.rs' -Encoding UTF8",
                "file-read",
                false,
            ),
            (
                "Get-Content -Encoding UTF8 ./one.rs | Select-Object -Skip 10 -First 50",
                "file-read",
                false,
            ),
            (
                "Get-Process -Name go,compile,postgres -ErrorAction SilentlyContinue | Group-Object Name | Select-Object Name,Count",
                "ops-table",
                true,
            ),
            (
                "Get-Process | Sort-Object CPU -Descending | Select-Object -First 8 | Format-Table Name, Id, CPU -AutoSize",
                "ops-table",
                true,
            ),
            (
                "Get-Process | Format-Table | Out-String -Stream -Width 240",
                "ops-table",
                false,
            ),
            ("Get-Process", "ops-table", true),
        ] {
            let Rewritten(output) = rewrite_command(input, &[], &[]) else {
                panic!("{input}")
            };
            let tail = output.strip_prefix(input).unwrap();
            assert_eq!(tail.starts_with(" | Out-String -Stream"), render, "{input}");
            assert!(
                tail.contains(&format!("{{ keel compact --format {format} }}")),
                "{input}"
            );
            assert_eq!(tail.matches("keel ").count(), 1);
            assert!(!tail.contains("exit ") && !tail.contains("$input"));
            check(&output, Passthrough);
        }
        for (input, format) in [
            ("rg -n x src | head", "rg"),
            ("git diff | tail", "git-diff"),
            ("rg -n x src | head -n 3 | tail -2", "rg"),
            ("git log --oneline | head.exe -n 5 | cat.exe", "git-log"),
            ("git status --short | tail.exe -15", "git-status"),
            (
                "git ls-files --others --exclude-standard | head -n 3",
                "file-list",
            ),
            ("cat.exe 'a b' | head -n 8", "file-read"),
            ("tail -30 demo.txt | head -n 4", "file-read"),
            #[cfg(not(windows))]
            ("cat foo.rs | tail -n 10 | cat", "file-read"),
        ] {
            let output = format!("{input} | keel compact --format {format}");
            check(input, Rewritten(output.clone()));
            check(&output, Passthrough);
        }
    }

    #[test]
    fn bounded_powershell_views_keep_every_original_byte() {
        for (input, format, render) in [
            (
                "  GC -First 25 -LiteralPath '文 件.rs','b.rs'  ",
                "file-read",
                false,
            ),
            ("Get-Content x.rs, y.rs -Last 1", "file-read", false),
            ("Get-Content -Raw demo.txt | Out-String", "file-read", false),
            (
                "gc -Raw a.txt | Out-String -Stream -Width 120",
                "file-read",
                false,
            ),
            (
                "gc x.rs | Where-Object { $_ -notmatch '^(//|#)' } | select -First 12",
                "file-read",
                false,
            ),
            (
                "gc x.rs | ? {$_ -MATCH '中文|🦀'} | sort -Unique",
                "file-read",
                false,
            ),
            ("Get-ChildItem", "file-table", true),
            (
                "gci -File -Recurse -Force -Filter '*.rs' | where Extension -eq '.rs' | sort Length -Descending | select -First 8 Name, Length",
                "file-table",
                true,
            ),
            (
                "Get-ChildItem -File src | Sort-Object Length -Descending | Select-Object -First 45 Name,Length | Out-String -Width 240",
                "file-table",
                false,
            ),
            ("gci | select -ExpandProperty Length", "file-table", true),
            (
                "gci | select -ExpandProperty LastWriteTime | Out-String -Stream",
                "file-table",
                false,
            ),
            (
                "gci | select -ExpandProperty Name | Out-String",
                "file-list",
                false,
            ),
            (
                "gci src -Directory | where { $_.Name -notlike '*test*' } | select -ExpandProperty FullName | Sort-Object -Unique",
                "file-list",
                false,
            ),
            (
                "gci -Path src -Name | where { $_ -like '*.rs' }",
                "file-list",
                false,
            ),
            (
                "Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne 0 } | Sort-Object -Property WorkingSetSize -Descending | Select-Object Name, ProcessId, ParentProcessId -First 10",
                "ops-table",
                true,
            ),
            (
                "Get-CimInstance -ClassName Win32_Process | select -ExpandProperty Name | sort -Unique",
                "ops-table",
                false,
            ),
            (
                "gps -Id 3, 4 | group Name | sort Count -Descending | ft Name, Count",
                "ops-table",
                true,
            ),
            (
                "Select-String -Path 'src/a.rs', 'src/b.rs' -SimpleMatch -Pattern '中文' -Context 2, 3",
                "select-string",
                true,
            ),
            (
                "sls -Pattern 'foo|bar' -LiteralPath src/a.rs | select Path, LineNumber, Line",
                "select-string",
                true,
            ),
            (
                "gc notes.txt | sls 'x' -SimpleMatch -Context 1 | Out-String",
                "select-string",
                false,
            ),
            (
                "gci -File -Filter '*.rs' | sls 'foo' | Select-Object -ExpandProperty Line",
                "select-string",
                false,
            ),
            (
                "rg --files | rg 'src/.*\\.rs$' | select -First 20",
                "file-list",
                false,
            ),
            (
                "rg --files -g '*.rs' | rg -i foo | Select-Object -Last 10",
                "file-list",
                false,
            ),
            (
                "rg --files src | rg -F absent | Out-String",
                "file-list",
                false,
            ),
            ("rg --files | sort -Unique", "file-list", false),
            (
                "cargo test 2>&1 | Select-Object -Last 40",
                "cargo-test",
                false,
            ),
            (
                "cargo check 2>&1| where { $_ -match 'error' } | select -First 3",
                "cargo-build",
                false,
            ),
            ("node --test 2>&1 | select -Last 2", "node-test", false),
            ("pytest 2>&1 | select -Last 3", "pytest", false),
        ] {
            let Rewritten(proposal) = rewrite_command(input, &[], &[]) else {
                panic!("{input}")
            };
            let tail = proposal.strip_prefix(input).unwrap();
            assert_eq!(tail.starts_with(" | Out-String -Stream"), render, "{input}");
            assert!(
                tail.contains(&format!("{{ keel compact --format {format} }}")),
                "{input} {tail}"
            );
            assert_eq!(tail.matches("keel compact ").count(), 1);
            check(&proposal, Passthrough);
        }
    }

    #[test]
    fn powershell_rejects_incomplete_or_ambiguous_views_and_redirects() {
        for input in [
            "gc -First 0 x",
            "gc -Last -1 x",
            "gc -First 1 -TotalCount 2 x",
            "gc x -Raw -Last 2 | Out-String",
            "gc -Path a.rs,b.json",
            "gc 'a.rs', '$env:HOME/x'",
            "gc 'a.rs' 'b.rs'",
            "gc a.rs,",
            "gc a.rs,,b.rs",
            "gc a.rs, -Wait",
            "gc -Path x -LiteralPath y",
            "gc -LiteralPath env:Path",
            "gc CON",
            "gc '\\\\.\\pipe\\name'",
            "gc /dev/stdin",
            "gc file.txt -Wait",
            "gc $path",
            "gc -Raw foo.rs | where { $_ -match 'a' } | Out-String",
            "gci -LiteralPath *.rs",
            "gci -Path HKCU:\\Software",
            "gci -FollowSymlink",
            "gci -File -Directory",
            "gci | where { $_.Name.ToLower() -eq 'a' }",
            "gci | where { $_.Name -like $pattern }",
            "gc x | where { $_ -match 'x'; Write-Host x }",
            "gc x | where { $_ -match 'x' -or $_ -ne 'y' }",
            "gc x | where { $_ -match \"hello $env:USER\" }",
            "gc x | ? { Invoke-Expression $_ }",
            "gc x | Where-Object { $_ -eq 'q' } # hidden",
            "gc x | where { $_ -match 'x' } | Set-Content o",
            "gc x | where { $_ -match 'x' } ; git status",
            "gc x | sort -Unique -Unique",
            "Get-CimInstance Win32_Process",
            "Get-CimInstance Win32_Process | Out-String",
            "Get-CimInstance Win32_Process | select -First 1",
            "Get-CimInstance Win32_Process | select CommandLine",
            "Get-CimInstance Win32_Process | select -ExpandProperty ExecutablePath",
            "Get-CimInstance Win32_Service | select Name",
            "Get-CimInstance Win32_Process -ComputerName host | select Name",
            "Get-CimInstance -Query query | select Name",
            "Get-CimInstance Win32_Process | sort CommandLine | select Name",
            "gci | select -ExpandProperty Unknown",
            "gci | select -ExpandProperty Name,Length",
            "sls -Pattern needle",
            "sls -Path x",
            "sls -Quiet needle x",
            "sls needle x -Context 1,2,3",
            "sls needle x -Context -1",
            "gc x | sls y -Path z",
            "gci | ConvertTo-Json",
            "rg --files | rg --files | select -First 5",
            "rg --files | rg x path | select -First 5",
            "rg --files | rg --json x | select -First 5",
            "rg x 2>&1 | select -Last 2",
            "gc x 2>&1 | select -First 1",
            "git status 2>&1 | select -Last 4",
            "cargo test | select -First 2 2>&1",
            "cargo test 2>&1 | select -First 2 >file",
            "cargo test 2>&1 | unknown",
            "cargo test 2>&1 | select -First 2 | tee out",
            "cargo test --message-format=json 2>&1 | select -Last 2",
        ] {
            check(input, Passthrough);
        }
        for redirect in [
            "2>&10",
            "2>&01",
            "2>&",
            "2>&2",
            "2> &1",
            "2 >&1",
            "2>& 1",
            "2>&1x",
            "2>&1 3>&1",
            "2>&1 2>&1",
            "2>&1 >out",
            "2>$null 2>&1",
            "2>log",
            "2>>file",
            "2>&1 <in",
            "2>&1 --quiet",
            "2>&1 # ignore",
            "*>&1",
            ">&1",
            "1>&2",
            "'2'>&1",
            "2>&'1'",
            "2>&1.0",
            "2>&1,",
        ] {
            check(
                &format!("cargo test {redirect} | select -Last 2"),
                Passthrough,
            );
        }
    }

    #[test]
    fn local_process_filters_and_raw_github_search_stay_measurement_only() {
        for input in [
            r#"Get-CimInstance Win32_Process -Filter "Name = 'app.exe' OR ProcessId=42" | select Name, ProcessId, ParentProcessId, CreationDate"#,
            r#"Get-CimInstance -Filter 'Name="工具.exe" or Name="demo.exe"' -ClassName Win32_Process | sort ProcessId | select Name,ProcessId"#,
            "Get-CimInstance Win32_Process -Filter 'ProcessId = 13 OR ParentProcessId=27' | ft Name,ProcessId",
        ] {
            let Rewritten(proposal) = rewrite_command(input, &[], &[]) else {
                panic!("{input}")
            };
            assert!(
                proposal.starts_with(input) && proposal.contains("keel compact --format ops-table")
            );
        }
        for predicate in [
            "CommandLine='x'",
            "Name like '%'",
            "Name='a' and Name='b'",
            "Name='$var'",
            "ProcessId=1;drop",
            "ProcessId=-1",
            "ProcessId=4294967296",
            "Name='a' OR 1=1",
            "Name='a' OR",
            "ParentProcessId='2'",
        ] {
            check(
                &format!("Get-CimInstance Win32_Process -Filter \"{predicate}\" | select Name"),
                Passthrough,
            );
        }
        for program in ["gh", "gh.exe"] {
            let request = format!(
                "{program} api 'repos/org/repo/contents/src/lib.rs?ref=release/v2' -H 'Accept: application/vnd.github.raw+json'"
            );
            let input = format!(
                "{request} | Select-String -Pattern 'fn ' | Select-Object -First 20 | Out-String"
            );
            let Rewritten(proposal) = rewrite_command(&input, &[], &[]) else {
                panic!("{input}")
            };
            assert!(
                proposal.starts_with(&input)
                    && proposal.contains("keel compact --format gh-source")
            );
            assert_eq!(rewrite_command(&input, &["sls *".into()], &[]), Denied);
            assert_eq!(
                rewrite_command(&input, &["keel compact --format gh-source".into()], &[]),
                Denied
            );
            check(&request, Rewritten(format!("{WRAPPER}{request}")));
            for original in [request, input] {
                check(
                    &original.replace("'repos", "repos").replace("v2'", "v2"),
                    Passthrough,
                );
                check(
                    &original.replace("?ref=release/v2", "?other=1"),
                    Passthrough,
                );
                check(&original.replace("?ref=release/v2", "?ref=.."), Passthrough);
            }
        }
    }

    #[test]
    fn aliases_and_original_spellings_both_veto_proposals() {
        for (input, patterns) in [
            (
                "gc a | select -First 1",
                &[
                    "Get-Content a | select -First 1",
                    "gc a | Select-Object -First 1",
                    "Get-Content a | select -First 1 | *keel compact --format file-read*",
                ][..],
            ),
            (
                "gci 'a b' | where Name -eq 'x' | select Name",
                &[
                    "Get-ChildItem 'a b' | ? Name -eq 'x' | select Name",
                    "gci 'a b' | ? Name -eq 'x' | Select-Object Name | Out-String -Stream | *keel compact*",
                ],
            ),
            (
                "gci -File | where { $_.Name -match 'foo' } | sort Name | select Name",
                &[
                    "Get-ChildItem *",
                    "Where-Object *",
                    "Where-Object { $_.Name -match 'foo' }",
                    "?:*",
                    "Sort-Object Name",
                    "Select-Object Name",
                    "Out-String -Stream",
                    "keel compact --format file-table",
                    "Get-ChildItem *Sort-Object Name*Select-Object Name",
                    "Get-ChildItem *Select-Object Name*keel compact*",
                ][..],
            ),
            (
                "Get-Content 'a b' | Select-String -Pattern 'needle' | Select-Object -First 4",
                &[
                    "gc 'a b'",
                    "gc a b",
                    "sls -Pattern 'needle'",
                    "select -First 4",
                    "keel compact --format select-string",
                ],
            ),
            (
                "cargo test 2>&1 | select -Last 10",
                &[
                    "cargo test",
                    "Select-Object -Last 10",
                    "keel compact --format cargo-test",
                ],
            ),
            (
                "rg --files | rg needle | select -First 3",
                &["rg needle", "Select-Object *", "keel compact *"],
            ),
        ] {
            for p in patterns {
                assert_eq!(
                    rewrite_command(input, &[format!("PowerShell({p})")], &[]),
                    Denied,
                    "{p}: {input}"
                );
            }
        }
        for extra in [
            "get-childitem",
            "Where-Object",
            "sort-object",
            "select-object",
            "out-string",
            "keel",
        ] {
            let input = "gci | where { $_.Name -eq 'x' } | sort Name | select Name";
            assert_eq!(rewrite_command(input, &[], &[extra.into()]), Passthrough);
        }
    }

    #[test]
    fn alias_combinations_are_bounded_only_when_checking_rules() {
        let rules = ["PowerShell(unrelated:*)".into()];
        let at_limit = format!("gc a{}", " | select -First 1".repeat(5));
        let over_limit = format!("{at_limit} | select -First 1");
        assert!(matches!(
            rewrite_command(&at_limit, &rules, &[]),
            Rewritten(_)
        ));
        assert!(matches!(
            rewrite_command(&over_limit, &[], &[]),
            Rewritten(_)
        ));
        assert_eq!(rewrite_command(&over_limit, &rules, &[]), Passthrough);
    }

    #[test]
    fn ambiguous_pipeline_stages_and_non_display_consumers_are_untouched() {
        for input in [
            "unknown | head -n 10",
            "rg x | head -n 2 | unknown",
            "git log | grep x | head -n 2",
            "rg --files src | rg -i absent",
            "rg --files | rg needle",
            "rg.exe --files src | rg.exe -F absent",
            "rg --files src | rg -i absent | head -n 1",
            "rg --files src | rg -i absent | sort",
            "rg -n x src | rg -i text",
            "rg -n x src | rg -i text src | Select-Object -First 6",
            "rg -n x src | rg -i text* | Select-Object -First 6",
            "rg -n x src | rg -n y | Select-Object -First 6",
            "rg -n x src | rg -o y | Select-Object -First 6",
            "rg -n x src | rg -f path | Select-Object -First 6",
            "rg -n x src | rg -i --json | Select-Object -First 6",
            "rg -n x src | rg -i x | unknown | Select-Object -First 6",
            "rg x | head -n 2 | jq .",
            "rg x | cat.exe file",
            "rg x | head file",
            "git diff | tail file",
            "rg x | head -n 10 more.txt",
            "rg x | tail -f",
            "tail -F log | head -n 3",
            "git diff --numstat",
            "git diff --numstat | head -n 1",
            "git diff --numstat | Select-Object -First 1 | Out-String",
            "git diff --numstat -z | Out-String",
            "git diff --numstat | Out-String > stats",
            "git diff --binary | Out-String",
            "git diff --output=patch | Out-String",
            "git ls-files --others -z | Out-String",
            "git status --porcelain=v2 | Out-String",
            "git log --format=%H | head -n 10",
            "git log | tail -n +5",
            "rg --pre tool x src | head -n 2",
            "rg -n --json x src | Select-Object -First 12",
            "rg -n --binary x src | Select-Object -First 12",
            "rg -n x | Select-Object -First 0",
            "rg -n x | Select-Object -First 999999999",
            "rg -n x | Select-Object -ExpandProperty Path",
            "rg -n x | Select-Object -First $count",
            "rg -n x | Select-Object -First 12 # comment",
            "rg -n x | Select-Object -First 12; echo end",
            "cd src && rg x | head -n 3",
            "rg $pattern src | Select-Object -First 12",
            "rg \"a$env:VALUE\" src | Select-Object -First 12",
            "rg 'x’ ; other; ‘' src | Select-Object -First 12",
            "rg @args | Select-Object -First 12",
            "rg x $(pwd) | head -n 2",
            "rg x <file | head -n 3",
            "rg x 2>&1 | Select-Object -First 2",
            "rg x | Select-Object -First 2 2>$null",
            "rg x | keel compact --format rg",
            "keel run --compact -- rg x | head -n 2",
            "rtk rg x | head -n 2",
            "Get-Content env:PATH",
            "Get-Content -LiteralPath data.json",
            "Get-Content trace.log -Wait | Select-Object -Last 5",
            "Get-Content -AsByteStream demo.txt",
            "Get-Content -Raw demo.txt",
            "Get-Content -Raw demo.txt | Select-Object -First 2",
            "Get-Content demo.txt | ForEach-Object { $_ }",
            "Get-Process | ConvertTo-Json",
            "Get-Process | Select-Object @{n='Name';e={$_.Name}}",
            "Get-Process | Format-Table | Select-Object -First 2",
            "Get-Process | head -n 2",
            #[cfg(windows)]
            "git status | cat",
            #[cfg(windows)]
            "cat foo | head -n 2",
        ] {
            check(input, Passthrough);
        }
    }

    #[test]
    fn original_rendering_and_filter_denials_veto_the_whole_pipeline() {
        let input = "Get-Process | Group-Object Name | Select-Object Name,Count";
        for rule in [
            "PowerShell(Get-Process:*)",
            "Group-Object *",
            "Select-Object Name,Count",
            "*Group-Object*Select-Object*",
            "PowerShell(Out-String -Stream)",
            "keel:*",
            "keel compact --format ops-table",
            "*keel compact*",
        ] {
            assert_eq!(
                rewrite_command(input, &[rule.into()], &[]),
                Denied,
                "{rule}"
            );
        }
        for extra in ["keel.exe", "select-object", "out-string", "Get-Process"] {
            assert_eq!(rewrite_command(input, &[], &[extra.into()]), Passthrough);
        }
        check("rg x | head -n 2; git reset --hard", Denied);
        check("rg x | sudo tool | head -n 2", Denied);
        assert_eq!(
            rewrite_command("pytest; rg 'x' src | head", &["rg 'x'".into()], &[]),
            Denied
        );
    }

    #[test]
    fn preserves_shell_constructs_and_interactive_sessions() {
        check("Remove-Item -Force sample", Passthrough);
        check("Remove-Item -Recurse dir", Passthrough);
        for input in [
            "",
            "  \t",
            "cat <<EOF\ntext\nEOF",
            "(git status)",
            "git log &",
            "git status &&",
            "git status $(echo hi)",
            "git status `pwd`",
            "rg 'unfinished",
            "for x in a; do git log; done",
            "while true; do git log; done",
            "if true; then rg x; fi",
            "case $x in a) cmd;; esac",
            "function f() { cmd; }",
            "X=1",
            "rtk.exe git log",
            "keel.exe run -- x",
            "rtk git status",
            "A=1 bash",
            "python -i",
            "pwsh -NoProfile",
            "node",
            "git log > out",
            "git log>>out",
            "git status 1>out",
            "git status &>out",
            "git log 2>log",
            "cat <<'EOF'\nrm -rf example\nEOF",
            "foo 1>&2",
            "git log # x\ncmd",
        ] {
            check(input, Passthrough);
        }
        for name in "cd pushd popd export unset set alias unalias source . true false exit pwd echo printf vim vi nvim nano emacs less more man top htop btop ssh scp sftp telnet tmux screen fzf watch gdb lldb psql mysql sqlite3 redis-cli mongosh python python3 node irb ghci bash sh zsh pwsh powershell".split_whitespace() {
            check(name, Passthrough);
        }
        for input in [
            "python3 -m pytest",
            "python script.py",
            "node -e 'console.log(1)'",
            "bash -c 'git status'",
            "pwsh -Command 'Get-Item .'",
            "node --test",
        ] {
            check(input, Rewritten(format!("{WRAPPER}{input}")));
        }
    }

    #[test]
    fn preserves_streaming_machine_output_and_data_pipelines() {
        for input in [
            "tail -f x",
            "docker logs -f web",
            "podman logs -f web",
            "oc logs -f web",
            "kubectl logs -f pod",
            "journalctl -f",
            "vitest -w",
            "tsc -w",
            "jest -w",
            "nodemon -w",
            "tool --watch",
            "tool --follow",
            "tool --serve",
            "npm run dev",
            "pnpm dev",
            "vite",
            "next dev",
        ] {
            check(input, Passthrough);
        }
        for flag in [
            "--json",
            "--porcelain",
            "--porcelain=v2",
            "--format=json",
            "--format json",
            "-o json",
            "-o yaml",
            "--output json",
            "--output=json",
            "--output-format json",
            "--machine",
            "--raw",
            "-z",
            "--null",
            "--null-data",
        ] {
            check(&format!("tool {flag}"), Passthrough);
        }
        for tool in "jq awk sed cut sort uniq wc xargs tee clip pbcopy python node sh bash"
            .split_whitespace()
        {
            check(&format!("git log 2>&1 | {tool} file"), Passthrough);
        }
        for input in [
            "rg -w word",
            "make -f Makefile",
            "vite build",
            "npm run build",
            #[cfg(not(windows))]
            "ls -l",
            "unknown-cli --flag",
        ] {
            check(input, Rewritten(format!("{WRAPPER}{input}")));
        }
    }
}
