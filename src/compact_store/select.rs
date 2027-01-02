use super::{UNAVAILABLE, chunks};
use crate::compact::filters::numbered;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    sync::LazyLock,
};

const BLOCK: usize = 16 * 1024;
const INVALID: &str = "Expected one valid --file PATH, --match LITERAL or --errors selector";

fn relative_spelling(mut path: &str) -> &str {
    while let Some(rest) = path.strip_prefix("./").or_else(|| path.strip_prefix(".\\")) {
        path = rest;
    }
    path
}

pub(super) enum Filter {
    File(FileRecords),
    Literal(String),
    Errors(usize),
}

impl Filter {
    pub(super) fn new(
        file: Option<&str>,
        literal: Option<&str>,
        errors: bool,
        range: Option<(usize, usize)>,
    ) -> Result<Self> {
        ensure!(range.is_none() || file.is_some(), INVALID);
        match (file, literal, errors) {
            (Some(path), None, false) => {
                ensure!(path.len() <= 4096, INVALID);
                let path = if range.is_some() {
                    relative_spelling(path)
                } else {
                    path
                };
                ensure!(
                    path.trim() == path
                        && !path.contains([':', '"'])
                        && !path.contains(" -> ")
                        && !path.chars().any(char::is_control)
                        && path
                            .split(['/', '\\'])
                            .all(|part| !matches!(part, "" | "." | "..")),
                    INVALID
                );
                Ok(Self::File(FileRecords {
                    path: path.to_owned(),
                    range,
                    ..FileRecords::default()
                }))
            }
            (None, Some(value), false) => {
                ensure!(
                    !value.is_empty() && value.len() <= 4096 && !value.contains(['\n', '\r', '\0']),
                    INVALID
                );
                Ok(Self::Literal(value.to_owned()))
            }
            (None, None, true) => Ok(Self::Errors(0)),
            _ => anyhow::bail!(INVALID),
        }
    }
}

fn diagnostic(line: &str, remaining: &mut usize) -> bool {
    static ERROR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i-u)(?:^[ \t]*|\[|: +)(?:error(?:\[[a-z0-9]+\])?|fatal|panic(?:ked)?|fail(?:ed|ure)?|exception|traceback)(?:$|[:!\] \t(])",
            r"|^[ \t]*[a-z_][a-z0-9_.]*(?:error|exception):|^thread (?u:.*) panicked|\.\.\. FAILED$",
            r"|[ \t](?-i:ERROR|FATAL|PANIC|FAIL)(?:[: \t]|$)",
        ))
        .unwrap()
    });
    static FRAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"^(?:[ \t]+(?:at |File "|[0-9]+: |--> |\||[0-9]+ \|)|Caused by:|stack backtrace:)"#,
        )
        .unwrap()
    });
    if ERROR.is_match(line) {
        *remaining = 9;
        return true;
    }
    if *remaining == 9 && !line.trim_start().starts_with("--> ") {
        *remaining = 8;
    }
    if *remaining > 0 && FRAME.is_match(line) {
        *remaining -= 1;
        return true;
    }
    *remaining = 0;
    false
}

fn hit_number(line: &str, path: &str) -> Option<usize> {
    let (number, _) = line
        .strip_prefix(path)
        .and_then(|tail| tail.strip_prefix(':'))
        .and_then(|tail| tail.split_once(':'))?;
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse().ok().filter(|n| *n > 0)
}

fn status_record(line: &str, path: &str) -> bool {
    if let Some(columns) = line
        .strip_suffix(path)
        .and_then(|prefix| prefix.strip_suffix(' '))
    {
        return matches!(
            columns.as_bytes(),
            b"??"
                | b"!!"
                | b"AU"
                | b"UD"
                | b"UA"
                | b"DU"
                | b"UU"
                | b"DD"
                | b"AA"
                | [b' ', b'M' | b'A' | b'D' | b'T' | b'm' | b'?']
                | [b'M' | b'A' | b'T', b' ' | b'M' | b'T' | b'D' | b'm' | b'?']
                | b"D "
                | b"\tmodified:  "
                | b"\tdeleted:   "
                | b"\tnew file:  "
        );
    }
    false
}

#[derive(Default)]
pub(super) struct FileRecords {
    path: String,
    range: Option<(usize, usize)>,
    in_source: bool,
    prefix: String,
    git: Option<bool>,
    old: Option<String>,
    selected: bool,
    hunk: Option<(usize, usize)>,
}

fn counts(line: &str) -> Option<(usize, usize)> {
    fn count(range: &str) -> Option<usize> {
        let (start, length) = range.split_once(',').unwrap_or((range, "1"));
        start.parse::<usize>().ok()?;
        length.parse().ok()
    }
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    Some((count(old)?, count(new)?))
}

fn preamble(line: &str) -> bool {
    static META: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:index [0-9a-f]{1,64}\.\.[0-9a-f]{1,64}(?: [0-7]{6})?|(?:new|deleted) file mode [0-7]{6})$").unwrap()
    });
    META.is_match(line)
}

impl FileRecords {
    fn source_record(&mut self, line: &str, complete: bool) -> Option<usize> {
        if self.in_source
            && let Some((number, _)) = numbered::numbered_line(line)
        {
            return Some(number);
        }
        self.in_source =
            complete && numbered::header(line).map(relative_spelling) == Some(&self.path);
        hit_number(line, &self.path)
    }

    fn record(
        &mut self,
        raw: &str,
        complete: bool,
        emit: &mut impl FnMut(&str) -> io::Result<()>,
    ) -> io::Result<bool> {
        let line = raw.trim_end_matches(['\r', '\n']);
        // A range combined with --file refers to printed source numbers, not
        // transcript offsets. Missing lines are never read from the working tree.
        if let Some((first, last)) = self.range {
            return Ok(self
                .source_record(line, complete)
                .is_some_and(|n| (first..=last).contains(&n)));
        }
        if let Some(header) = line.strip_prefix("diff --git ") {
            self.in_source = false;
            self.prefix.clear();
            self.hunk = None;
            self.selected = false;
            self.old = None;
            let matches = complete && header == format!("a/{} b/{}", self.path, self.path);
            self.git = Some(matches);
            if matches {
                self.prefix.push_str(raw);
            }
            return Ok(false);
        }
        if let Some(old) = line.strip_prefix("--- ")
            && !line.ends_with(" ---")
            && self
                .hunk
                .is_none_or(|(old_remaining, _)| old_remaining == 0)
        {
            self.in_source = false;
            let unfinished = self.hunk.is_some_and(|counts| counts != (0, 0));
            self.hunk = None;
            self.selected = false;
            if !complete || unfinished || self.old.is_some() {
                self.prefix.clear();
                self.git = Some(false);
                self.old = None;
                return Ok(false);
            }
            self.old = Some(old.to_owned());
            self.prefix.push_str(raw);
            return Ok(false);
        }
        if let Some(old) = self.old.take() {
            let new = line.strip_prefix("+++ ");
            let plain = self.git.is_none() && old == self.path && new == Some(&self.path);
            let old_path = old.strip_prefix("a/") == Some(&self.path);
            let new_path = new.and_then(|value| value.strip_prefix("b/")) == Some(&self.path);
            self.selected = complete
                && self.git != Some(false)
                && (plain
                    || old_path && (new_path || new == Some("/dev/null"))
                    || old == "/dev/null" && new_path);
            if self.selected {
                emit(&self.prefix)?;
            }
            self.prefix.clear();
            self.git = None;
            return Ok(self.selected);
        }
        if let Some(matches) = self.git {
            if matches && complete && self.prefix.len() + raw.len() <= BLOCK && preamble(line) {
                self.prefix.push_str(raw);
            } else {
                self.git = Some(false);
            }
            return Ok(false);
        }
        if line.starts_with("@@ ") {
            self.hunk = counts(line);
            self.selected &= self.hunk.is_some();
            return Ok(self.selected);
        }
        if let Some((old, new)) = self.hunk.as_mut() {
            match line.as_bytes().first() {
                Some(b' ') if *old > 0 && *new > 0 => {
                    *old -= 1;
                    *new -= 1;
                }
                Some(b'-') if *old > 0 => *old -= 1,
                Some(b'+') if *new > 0 => *new -= 1,
                _ if complete && line == r"\ No newline at end of file" => {}
                _ => {
                    self.hunk = None;
                    self.selected = false;
                    return Ok(false);
                }
            }
            return Ok(self.selected);
        }
        if self.selected {
            self.selected = false;
            return Ok(false);
        }
        Ok(self.source_record(line, complete).is_some() || status_record(line, &self.path))
    }
}

pub(super) fn scan(
    reader: impl Read + Seek,
    length: u64,
    mut filter: Filter,
    mut emit: impl FnMut(&str) -> io::Result<()>,
) -> Result<()> {
    let mut source = BufReader::new(reader);
    let mut position = 0;
    let mut buffer = Vec::with_capacity(BLOCK);
    'records: while position < length {
        let start = position;
        buffer.clear();
        let mut selected = false;
        loop {
            let amount = (length - position).min(BLOCK as u64);
            let read = source
                .by_ref()
                .take(amount)
                .read_until(b'\n', &mut buffer)?;
            ensure!(read != 0, UNAVAILABLE);
            position += read as u64;
            let complete = position == length || buffer.ends_with(b"\n");
            if start + read as u64 == position {
                let prefix = buffer.utf8_chunks().next().context(UNAVAILABLE)?.valid();
                selected = match &mut filter {
                    Filter::File(records) => records.record(prefix, complete, &mut emit)?,
                    Filter::Errors(remaining) => {
                        diagnostic(prefix.trim_end_matches(['\n', '\r']), remaining)
                    }
                    Filter::Literal(literal) => prefix.contains(literal.as_str()),
                };
                if complete {
                    ensure!(prefix.len() == buffer.len(), UNAVAILABLE);
                    if selected {
                        emit(prefix)?;
                    }
                    continue 'records;
                }
            } else if let Filter::Literal(literal) = &filter {
                selected |= buffer
                    .utf8_chunks()
                    .any(|part| part.valid().contains(literal.as_str()));
            }
            if complete {
                break;
            }
            if let Filter::Literal(literal) = &filter {
                let overlap = buffer.len().saturating_sub(literal.len());
                buffer.drain(..overlap);
            } else {
                buffer.clear();
            }
        }
        if selected {
            source.seek(SeekFrom::Start(start))?;
            let mut record = source.by_ref().take(position - start);
            chunks(&mut record, &mut emit)?;
            ensure!(record.limit() == 0, UNAVAILABLE);
        }
    }
    Ok(())
}
