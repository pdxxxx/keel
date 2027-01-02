//! One literal PowerShell here-string, one bounded source-display template,
//! and one final text renderer. The host alone interprets the original bytes.
use super::{RewriteOutcome, Rule, basename, display::powershell};
use crate::compact::filters::numbered::source_path;

const FILTER: &str = "keel compact --format numbered-source";

pub(super) fn rewrite(
    command: &str,
    rules: &[Rule<'_>],
    extra: &[String],
) -> Option<RewriteOutcome> {
    use RewriteOutcome::*;
    if command.len() > 16 * 1024 || !command.trim_start_matches([' ', '\t']).starts_with("@'") {
        return None;
    }
    let (first, rest) = command.split_once('\n')?;
    if first
        .strip_suffix('\r')
        .unwrap_or(first)
        .trim_matches([' ', '\t'])
        != "@'"
    {
        return None;
    }
    // The first closing delimiter must start in column one. Never search
    // backwards from a plausible-looking pipeline after an earlier terminator.
    let (body, tail) = rest.split_once("\n'@")?;
    let (pipe, stages) = tail.split_once('|')?;
    if !pipe.trim_matches([' ', '\t']).is_empty() || tail.contains(['\n', '\r', '\0']) {
        return None;
    }
    let denied = |text: &str| rules.iter().any(|rule| rule.matches(text));
    let literal = &command[..command.len() - tail.len()];
    if denied(command.trim()) || denied(literal.trim()) || denied(body.trim()) {
        return Some(Denied);
    }
    let mut stages = stages.split('|').map(str::trim);
    let runtime = stages.next()?;
    let render = stages.next()?;
    let interpreter = runtime.split_ascii_whitespace().collect::<Vec<_>>();
    let renderer = render.split_ascii_whitespace().collect::<Vec<_>>();
    let program = basename(interpreter.first()?);
    if denied(runtime)
        || denied(render)
        || denied(&interpreter.join(" "))
        || denied(&renderer.join(" "))
        || denied(&format!("{program} -"))
    {
        return Some(Denied);
    }
    if stages.next().is_some()
        || !tail
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" \t|.-".contains(&b))
        || !matches!(interpreter.as_slice(), [exe, "-"] if matches!(
            exe.to_ascii_lowercase().as_str(), "python" | "python.exe" | "python3" | "python3.exe" | "node" | "node.exe"))
        || !matches!(renderer.as_slice(), [name, args @ ..] if name.eq_ignore_ascii_case("Out-String")
            && (args.is_empty() || matches!(args, [width, n] if width.eq_ignore_ascii_case("-Width")
                && n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u16>().is_ok_and(|v| (1..=10000).contains(&v)))))
    {
        return None;
    }
    let body = body.replace("\r\n", "\n");
    let body = body.strip_suffix('\r').unwrap_or(&body);
    if body.contains("'@")
        || body.contains("@'")
        || body.chars().any(|c| {
            c.is_control() && !matches!(c, '\n' | '\t')
                || matches!(c, '‘' | '’' | '‚' | '‛' | '\u{2028}' | '\u{2029}')
        })
        || !(if program == "node" {
            node(body)
        } else {
            python(body)
        })
    {
        return None;
    }
    let suffix = powershell::filter(FILTER);
    let proposal = format!("{command} | {suffix}");
    if denied(FILTER) || denied(&suffix) || denied(proposal.trim()) {
        return Some(Denied);
    }
    if extra.iter().any(|item| {
        let name = basename(item);
        name == program || matches!(name.as_str(), "out-string" | "keel")
    }) {
        return Some(Passthrough);
    }
    Some(Rewritten(proposal))
}

// Compare whole tokens, including all punctuation. Only horizontal whitespace
// between tokens and the spelling of simple quote delimiters may vary.
#[derive(Clone, Copy)]
struct Cursor<'a>(&'a str);

struct Inputs<'a> {
    name: &'a str,
    looped: bool,
    spans: bool,
}

fn quoted(token: &str) -> Option<&str> {
    let q = token.chars().next()?;
    matches!(q, '\'' | '"').then_some(())?;
    token.strip_prefix(q)?.strip_suffix(q)
}

impl<'a> Cursor<'a> {
    fn token(&mut self) -> Option<&'a str> {
        let s = self.0.trim_start_matches([' ', '\t']);
        let first = s.chars().next()?;
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let n = if matches!(first, '\'' | '"' | '`') {
            s[1..].find(first)? + 2
        } else if ["<=", "=>", "&&", "++"].iter().any(|op| s.starts_with(op)) {
            2
        } else if word(first) {
            s.find(|c| !word(c)).unwrap_or(s.len())
        } else {
            first.len_utf8()
        };
        let (token, rest) = s.split_at(n);
        self.0 = rest;
        Some(token)
    }

    fn eat(&mut self, pattern: &str) -> bool {
        let mut trial = *self;
        let mut expected = Cursor(pattern);
        while let Some(token) = expected.token() {
            let Some(actual) = trial.token() else {
                return false;
            };
            if token != actual && !(quoted(token).is_some() && quoted(token) == quoted(actual)) {
                return false;
            }
        }
        *self = trial;
        true
    }

    fn breaks(&mut self) {
        while self.eat("\n") {}
    }

    fn sep(&mut self) -> bool {
        if !self.eat(";") && !self.eat("\n") {
            return false;
        }
        self.breaks();
        true
    }

    fn end(&mut self) -> bool {
        self.eat(";");
        self.0.trim_matches([' ', '\t', '\n']).is_empty()
    }

    fn path(&mut self) -> bool {
        self.token()
            .and_then(quoted)
            .is_some_and(|p| !p.contains('\\') && source_path(p))
    }

    fn list(&mut self, mut item: impl FnMut(&mut Self) -> bool) -> bool {
        if !self.eat("[") {
            return false;
        }
        self.breaks();
        loop {
            if !item(self) {
                return false;
            }
            self.breaks();
            if !self.eat(",") {
                return self.eat("]");
            }
            self.breaks();
            if self.eat("]") {
                return true;
            }
        }
    }

    fn pair(&mut self, python: bool) -> Option<&'static str> {
        if self.eat("[") {
            Some("]")
        } else if python && self.eat("(") {
            Some(")")
        } else {
            None
        }
    }

    fn files(&mut self, python: bool, spans: bool) -> bool {
        self.list(|s| {
            if !spans {
                return s.path();
            }
            let Some(end) = s.pair(python) else {
                return false;
            };
            s.path()
                && s.eat(",")
                && s.list(|s| {
                    let Some(close) = s.pair(python) else {
                        return false;
                    };
                    let number = |s: &mut Self| s.token()?.parse::<u32>().ok();
                    let Some(a) = number(s) else { return false };
                    a > 0 && s.eat(",") && number(s).is_some_and(|b| b >= a) && s.eat(close)
                })
                && s.eat(end)
        })
    }

    // Both runtimes support a single literal path or a list, either inline
    // in the loop or assigned to "files" immediately before it.
    fn inputs(&mut self, python: bool) -> Option<Inputs<'a>> {
        let assigned = if self.eat(if python { "files =" } else { "const files =" }) {
            let spans = self
                .0
                .trim_start()
                .strip_prefix('[')?
                .trim_start()
                .starts_with(['[', '(']);
            if !self.files(python, spans) || !self.sep() {
                return None;
            }
            Some(spans)
        } else {
            None
        };
        let looped = self.eat(if python { "for" } else { "for (const" });
        let node_pair = !python && looped && self.eat("[");
        if !python && !looped && !self.eat("const") {
            return None;
        }
        let name = self.token()?;
        if !matches!(name, "f" | "p" | "name" | "file" | "path" | "filename") {
            return None;
        }
        if !looped {
            return (assigned.is_none() && self.eat("=") && self.path() && self.sep()).then_some(
                Inputs {
                    name,
                    looped,
                    spans: false,
                },
            );
        }
        let spans = node_pair || python && self.eat(", spans");
        if node_pair && !self.eat(", spans]") || !self.eat(if python { "in" } else { "of" }) {
            return None;
        }
        let valid = match assigned {
            Some(paired) => paired == spans && self.eat("files"),
            None => self.files(python, spans),
        };
        if !valid || !self.eat(if python { ":\n" } else { ") {" }) {
            return None;
        }
        self.breaks();
        Some(Inputs {
            name,
            looped,
            spans,
        })
    }
}

fn encoding(s: &mut Cursor<'_>) -> bool {
    s.eat("encoding='utf-8'") || s.eat("encoding='utf8'")
}

// Only bounded literal keys, never prefixes, escapes or expressions.
fn redactions(s: &mut Cursor<'_>) -> bool {
    if !s.eat("and not any(k in line.lower() for k in (") {
        return false;
    }
    for count in 1..=16 {
        let Some(key) = s.token().and_then(quoted) else {
            return false;
        };
        if !(1..=32).contains(&key.len())
            || !key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b":/=._-".contains(&c))
        {
            return false;
        }
        let comma = s.eat(",");
        if s.eat("))") {
            return count > 1 || comma;
        }
        if !comma {
            return false;
        }
    }
    false
}

fn python(body: &str) -> bool {
    let mut s = Cursor(body);
    s.breaks();
    if s.eat("import sys")
        && !(s.sep()
            && s.eat("sys.stdout.reconfigure(")
            && encoding(&mut s)
            && s.eat(")")
            && s.sep())
    {
        return false;
    }
    if !s.eat("from pathlib import Path") || !s.sep() {
        return false;
    }
    let Some(Inputs { name, spans, .. }) = s.inputs(true) else {
        return false;
    };
    let head = format!("print({name})");
    let printed = s.eat(&head);
    if printed && !s.sep() || !s.eat(&format!("lines = Path({name}).read_text(")) {
        return false;
    }
    if encoding(&mut s) || s.eat("'utf-8'") || s.eat("'utf8'") {
        s.eat(", errors='replace'");
    }
    if !(s.eat(").splitlines()") && s.sep()) || !printed && !(s.eat(&head) && s.sep()) {
        return false;
    }
    if s.eat(r"print('\n'.join(") {
        if !s.eat("f")
            || !py_format(&mut s, "i+1", "line")
            || !s.eat("for i,line in enumerate(lines)")
        {
            return false;
        }
        if spans && !s.eat("if any(a<=i+1<=b for a,b in spans)") {
            return false;
        }
        if s.eat(if spans {
            "and line.strip()"
        } else {
            "if line.strip()"
        }) && s.0.trim_start().starts_with("and")
            && !redactions(&mut s)
        {
            return false;
        }
        return s.eat("))") && s.end();
    }
    if !s.eat("for") {
        return false;
    }
    let Some(i @ ("i" | "n" | "lineno")) = s.token() else {
        return false;
    };
    if !s.eat(",") {
        return false;
    }
    let Some(line @ ("line" | "l" | "s")) = s.token() else {
        return false;
    };
    if !s.eat("in enumerate(lines,") || !(s.eat("1):") || s.eat("start=1):")) {
        return false;
    }
    s.breaks();
    if spans {
        if !s.eat(&format!("if any(a<={i}<=b for a,b in spans)")) {
            return false;
        }
        s.eat(&format!("and {line}.strip()"));
        if !s.eat(":") {
            return false;
        }
    } else {
        s.eat(&format!("if {line}.strip():"));
    }
    s.breaks();
    s.eat("print(")
        && (s.eat(&format!("{i}, {line}")) || s.eat("f") && py_format(&mut s, i, line))
        && s.eat(")")
        && s.end()
}

fn py_format(s: &mut Cursor<'_>, i: &str, line: &str) -> bool {
    let Some(text) = s.token().and_then(quoted) else {
        return false;
    };
    let Some((number, sep)) = text
        .strip_prefix('{')
        .and_then(|v| v.strip_suffix(&format!("{{{line}}}")))
        .and_then(|v| v.split_once('}'))
    else {
        return false;
    };
    let (expr, fmt) = number.split_once(':').unwrap_or((number, ""));
    let width = fmt.strip_prefix('>').unwrap_or(fmt);
    let width = width.strip_suffix('d').unwrap_or(width);
    expr.replace(' ', "") == i
        && (fmt.is_empty()
            || width.len() <= 2
                && width.bytes().all(|b| b.is_ascii_digit())
                && width.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)))
        && matches!(sep, " " | ": " | ":" | "| " | "|" | r"\t")
}

fn node(body: &str) -> bool {
    let mut s = Cursor(body);
    s.breaks();
    if !(s.eat("const fs = require('fs')") || s.eat("const fs = require('node:fs')")) || !s.sep() {
        return false;
    }
    let Some(Inputs {
        name,
        looped,
        spans,
    }) = s.inputs(false)
    else {
        return false;
    };
    let head = format!("console.log({name})");
    let printed = s.eat(&head);
    if printed && !s.sep()
        || !s.eat(&format!("const lines = fs.readFileSync({name},"))
        || !(s.eat("'utf8')") || s.eat("'utf-8')"))
        || !(s.eat(r".split(/\r?\n/)") || s.eat(r".split('\n')"))
        || !s.sep()
        || !printed && !(s.eat(&head) && s.sep())
    {
        return false;
    }
    let mapped = !spans && s.eat("console.log(lines.map((");
    let callback = mapped || s.eat("lines.forEach((");
    let (line, index, block) = if callback {
        let Some(line @ ("line" | "l" | "s")) = s.token() else {
            return false;
        };
        if !s.eat(",") {
            return false;
        }
        let Some(index @ ("i" | "idx" | "index")) = s.token() else {
            return false;
        };
        if !s.eat(") =>") {
            return false;
        }
        (line, index, !mapped && s.eat("{"))
    } else if s.eat("for(let i=0; i<lines.length; i++){") {
        ("lines[i]", "i", true)
    } else {
        return false;
    };
    s.breaks();
    let conditional = block && s.eat("if(");
    if spans {
        if !conditional
            || !s.eat(&format!(
                "spans.some(([a,b]) => a <= {index}+1 && {index}+1 <= b)"
            ))
        {
            return false;
        }
        s.eat(&format!("&& {line}.trim()"));
    } else if conditional && !s.eat(&format!("{line}.trim()")) {
        return false;
    }
    if conditional && !s.eat(")") {
        return false;
    }
    let braced = conditional && s.eat("{");
    s.breaks();
    if !mapped && !s.eat("console.log(") {
        return false;
    }
    if mapped || !s.eat(&format!("{index}+1, {line}")) {
        let Some(template) = s.token() else {
            return false;
        };
        let Some(sep) = template
            .strip_prefix(&format!("`${{{index}+1}}"))
            .or_else(|| template.strip_prefix(&format!("`${{{index} + 1}}")))
            .and_then(|v| v.strip_suffix(&format!("${{{line}}}`")))
        else {
            return false;
        };
        if !matches!(sep, " " | ": " | ":" | "|" | "| " | r"\t") {
            return false;
        }
    }
    if !s.eat(if mapped { r").join('\n')" } else { ")" }) {
        return false;
    }
    for _ in 0..(usize::from(block) + usize::from(braced)) {
        s.sep();
        if !s.eat("}") {
            return false;
        }
    }
    if callback && !s.eat(")") {
        return false;
    }
    if looped {
        s.sep();
        if !s.eat("}") {
            return false;
        }
    }
    s.end()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compact::{RewriteOutcome::*, rewrite_command};

    const BATCH: &str = r#"@'
import sys;sys.stdout.reconfigure(encoding='utf-8')
from pathlib import Path
for f,spans in [["src/main.rs",[[9,60],[67,120]]],["src/lib.rs",[[5,60]]]]:
 lines=Path(f).read_text(encoding='utf8').splitlines();print(f);print('\n'.join(f'{i+1} {line}' for i,line in enumerate(lines) if any(a<=i+1<=b for a,b in spans) and line.strip()))
'@ | python - | Out-String -Width 340"#;

    const TUPLES: &str = r"@'
import sys
sys.stdout.reconfigure(encoding='utf-8')
from pathlib import Path
for f, spans in [('src/main.rs', [(1, 80), (100, 200)]), ('src/lib.rs', [(1, 130)])]:
    lines = Path(f).read_text(encoding='utf8').splitlines()
    print(f)
    print('\n'.join(f'{i+1} {line}' for i,line in enumerate(lines) if any(a<=i+1<=b for a,b in spans) and line.strip()))
'@ | python - | Out-String -Width 300";

    const SIMPLE: &str = r#"@'
from pathlib import Path
files = ["src/main.rs", "src/模块.py"]
for name in files:
    print(name)
    lines = Path(name).read_text(encoding="utf-8", errors="replace").splitlines()
    for i, line in enumerate(lines, 1):
        print(f"{i:04d}: {line}")
'@ | python3.exe - | Out-String"#;

    const NODE: &str = r"@'
const fs = require('fs');
for (const name of ['src/main.js', 'src/client.ts']) {
  const lines = fs.readFileSync(name, 'utf8').split(/\r?\n/);
  console.log(name);
  lines.forEach((line, i) => console.log(`${i+1} ${line}`));
}
'@ | node - | Out-String -Width 300";

    fn check(input: &str) {
        let expected = format!("{input} | {}", powershell::filter(FILTER));
        assert_eq!(
            rewrite_command(input, &[], &[]),
            Rewritten(expected.clone()),
            "{input}"
        );
        assert_eq!(rewrite_command(&expected, &[], &[]), Passthrough);
    }

    #[test]
    fn python_literal_batches_and_enumeration_are_append_only() {
        for input in [BATCH, TUPLES, SIMPLE] {
            check(input);
            check(&input.replace('\n', "\r\n"));
        }
        for (input, key) in [(BATCH, "private="), (TUPLES, "sensitive=")] {
            check(&input.replace(
                "line.strip()",
                &format!(
                    "line.strip() and not any(k in line.lower() for k in ('{key}', 'secret='))"
                ),
            ));
        }
        check(&SIMPLE.replace("print(f\"{i:04d}: {line}\")", "print(i, line)"));
    }

    #[test]
    fn redaction_tuple_accepts_only_bounded_static_ascii_keys() {
        let guarded = |tuple: &str| {
            BATCH.replace(
                "line.strip()",
                &format!("line.strip() and not any(k in line.lower() for k in ({tuple}))"),
            )
        };
        for tuple in [
            "'token=',",
            r#"'private=',"secret=", '://', 'token=', 'api-key:', 'user_name.v1'"#,
            &["'tag:'"; 16].join(","),
        ] {
            check(&guarded(tuple));
        }
        for tuple in [
            "",
            "'',",
            "'token='",
            "r'token=',",
            "f'token=',",
            "dynamic,",
            "'tag:' 'more',",
            "'tag:', call()",
            "'tag:' + user,",
            r"'\x61',",
            "'bad value',",
            "'中文',",
            "'$(id)',",
            "'a;b',",
            &["'tag:'"; 17].join(","),
            &format!("'{}',", "a".repeat(33)),
        ] {
            assert_eq!(
                rewrite_command(&guarded(tuple), &[], &[]),
                Passthrough,
                "{tuple}"
            );
        }
    }

    #[test]
    fn node_literal_batches_are_append_only() {
        check(NODE);
        check(
            &NODE
                .replace(
                    "lines.forEach((line, i) => console.log(",
                    "console.log(lines.map((line, i) => ",
                )
                .replace("`));", r"`).join('\n'));"),
        );
        check(
            &NODE
                .replace('\n', "\r\n")
                .replace(" | node -", "|NODE.EXE\t-"),
        );
        check(
            r#"@'
const fs = require("node:fs");
for (const [f, spans] of [["src/main.js",[[1,80],[99,120]]]]) {
  console.log(f);
  const lines = fs.readFileSync(f, "utf8").split("\n");
  lines.forEach((line, i) => {
    if (spans.some(([a,b]) => a <= i+1 && i+1 <= b) && line.trim()) {
      console.log(`${i + 1}: ${line}`);
    }
  });
}
'@ | node - | Out-String -Width 300"#,
        );
        check(
            r"@'
const fs = require('fs');
const name = 'src/client.ts';
const lines = fs.readFileSync(name, 'utf8').split(/\r?\n/);
console.log(name);
for(let i=0;i<lines.length;i++){console.log(i+1, lines[i]);}
'@ | node - | Out-String -Width 120",
        );
    }

    #[test]
    fn no_arbitrary_scripts_interpolation_or_hidden_shell_stages() {
        for (input, from, to) in [
            (BATCH, "@'", "@\""),
            (BATCH, "import sys", "import os; os.system('id');import sys"),
            (BATCH, "print(f)", "print(f);Path(f).write_text('x')"),
            (BATCH, "print(f)", "print(f);exec(line)"),
            (BATCH, "print(f)", "print(f);__import__('socket').socket()"),
            (BATCH, "src/main.rs", "$(whoami)/main.rs"),
            (BATCH, "src/main.rs", "src/file.jsonl"),
            (BATCH, "src/main.rs", "src/CON.rs"),
            (BATCH, "src/main.rs", "../src/main.rs"),
            (BATCH, "src/main.rs", "//server/file.rs"),
            (BATCH, "src/main.rs", "src/main.rs\n'@ | iex\n@'\n"),
            (BATCH, "src/main.rs", "src/main.rs\r'@ | iex\r@'"),
            (BATCH, "src/main.rs", "x\n’@ | iex\n@‘"),
            (BATCH, "src/main.rs", "x'@ | iex\n@'"),
            (BATCH, "9,60", "9,executor()"),
            (BATCH, "9,60", "60,9"),
            (BATCH, "{line}", "{eval(line)}"),
            (BATCH, "line.strip()", "line.strip() and send(line)"),
            (BATCH, "'@ |", " '@ |"),
            (BATCH, "'@ |", "'@ | node -\n@'\n'@ |"),
            (BATCH, "python -", "$exe -"),
            (BATCH, "python -", "python -i -"),
            (BATCH, "python -", "python - | tee x"),
            (BATCH, "python -", "python - >file"),
            (BATCH, "-Width 340", "-Width $width"),
            (BATCH, "-Width 340", "-Width 340 | ConvertTo-Json"),
            (BATCH, "-Width 340", "-Width 340; echo ok"),
            (BATCH, "-Width 340", "-Stream"),
            (BATCH, "-Width 340", "-Width 0"),
            (NODE, "require('fs')", "require('child_process')"),
            (
                NODE,
                "require('fs')",
                "require('fs'); fetch('https://example.invalid')",
            ),
            (NODE, "console.log(name)", "fs.writeFileSync(name, 'x')"),
            (NODE, "${line}", "${process.exit()}"),
            (
                NODE,
                "console.log(name)",
                "console.log(JSON.stringify(lines))",
            ),
            (NODE, "node -", "node --eval"),
        ] {
            let cmd = input.replacen(from, to, 1);
            assert_ne!(cmd, input);
            assert_eq!(rewrite_command(&cmd, &[], &[]), Passthrough, "{cmd}");
        }
    }

    #[test]
    fn veto_every_stage_and_the_complete_proposal_before_exclusions() {
        for input in [SIMPLE, BATCH, NODE] {
            let program = if input == SIMPLE {
                "python3"
            } else if input == BATCH {
                "python"
            } else {
                "node"
            };
            for rule in [
                "PowerShell(@':*)",
                "Out-String:*",
                "PowerShell(keel:*)",
                FILTER,
                "&:*",
                "*Out-String*keel compact --format numbered-source*",
                &format!("PowerShell({program} -)"),
            ] {
                for extra in [&[][..], &["keel.exe".to_owned()]] {
                    assert_eq!(
                        rewrite_command(input, &[rule.into()], extra),
                        Denied,
                        "{rule}"
                    );
                }
            }
            for item in ["keel.exe", "out-string", program] {
                assert_eq!(
                    rewrite_command(input, &[], &[item.into()]),
                    Passthrough,
                    "{item}"
                );
            }
        }
        let spaced = BATCH
            .replace("python -", "python\t  -")
            .replace("String -", "String\t-");
        for rule in ["python -", "Out-String -Width 340"] {
            assert_eq!(rewrite_command(&spaced, &[rule.into()], &[]), Denied);
        }
        assert_eq!(
            rewrite_command(&format!("{BATCH} | tee file"), &["tee:*".into()], &[]),
            Denied
        );
    }
}
