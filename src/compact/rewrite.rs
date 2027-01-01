//! Offline shell rewriting. Inspect cooked words, but insert only into the original
//! string. In particular, never reproduce shell quoting from a parsed argv.

mod display;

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
            script.unsupported = true;
        }
        match ch {
            '#' if word.is_none() => while chars.next_if(|&(_, c)| c != '\n').is_some() {},
            '<' | '>' => {
                script.redirected = true;
                let fd = word
                    .as_ref()
                    .filter(|w| !w.text.is_empty() && w.text.bytes().all(|b| b.is_ascii_digit()));
                let stderr = fd.is_some_and(|w| w.text == "2");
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

fn basename(program: &str) -> String {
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
    Glob(globset::GlobMatcher),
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
        if !prefix.contains(['*', '?', '[', '{']) {
            return Some(Self::Prefix(prefix));
        }
        Some(
            globset::GlobBuilder::new(pattern)
                .case_insensitive(true)
                .backslash_escape(false)
                .build()
                .map_or(Self::Prefix(pattern), |glob| {
                    Self::Glob(glob.compile_matcher())
                }),
        )
    }

    fn matches(&self, text: &str) -> bool {
        match self {
            Self::Prefix(prefix) => text
                .get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix)),
            Self::Glob(glob) => glob.is_match(text),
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
    if cfg!(windows) && matches!(name, "cat" | "ls" | "dir") && program.eq_ignore_ascii_case(name) {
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
            || segment.producer
            || segment.piped
            || shell_only(&name, &program.text)
            || interactive(&name, args)
            || streaming(&name, args)
            || machine_output(args)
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
    if script.unsupported {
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
    fn ambiguous_pipeline_stages_and_non_display_consumers_are_untouched() {
        for input in [
            "unknown | head -n 10",
            "rg x | head -n 2 | unknown",
            "git log | grep x | head -n 2",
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
            "Get-Content -Raw demo.txt | Out-String",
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
