use super::formats::Kind;
use super::{Family, Profile};
use crate::compact_store::{Stream, Transcript};
use std::collections::VecDeque;

pub(super) const BLOCK_BYTES: usize = 256 * 1024;
const DISPLAY_LIMIT: usize = 64 * 1024;
const LINE_LIMIT: usize = 4096;
const WINDOW_BYTES: usize = 24 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub exit_code: i32,
    pub timed_out_ms: Option<u64>,
    pub cancelled: bool,
}

#[derive(Debug)]
pub struct Summary {
    pub family: &'static str,
    pub output: String,
    pub input_chars: u64,
    pub output_chars: u64,
    pub(crate) retained: Option<Transcript>,
    pub outcome: Outcome,
}

struct Line {
    index: u64,
    text: String,
}

impl Line {
    fn cost(&self) -> usize {
        self.text.len() + size_of::<Self>()
    }
}

#[derive(Default)]
struct Window {
    head: Vec<Line>,
    head_bytes: usize,
    tail: VecDeque<Line>,
    tail_bytes: usize,
    overflow: bool,
}

impl Window {
    fn push(&mut self, line: Line) {
        let cost = line.cost();
        if self.head_bytes + cost <= WINDOW_BYTES && self.tail.is_empty() {
            self.head_bytes += cost;
            self.head.push(line);
            return;
        }
        while self.tail_bytes + cost > WINDOW_BYTES {
            let Some(old) = self.tail.pop_front() else {
                break;
            };
            self.overflow = true;
            self.tail_bytes -= old.cost();
        }
        self.tail_bytes += cost;
        self.tail.push_back(line);
    }

    fn take(self, newest_first: bool) -> impl Iterator<Item = Line> {
        let mut lines = self.head.into_iter().chain(self.tail);
        let mut last = newest_first;
        std::iter::from_fn(move || {
            last = !last;
            if last {
                lines.next()
            } else {
                lines.next_back()
            }
        })
    }
}

#[derive(Default)]
pub struct Reducer {
    family: Family,
    original: Stream,
    raw: Vec<u8>,
    partial: bool,
    invalid: bool,
    pending: Vec<u8>,
    chars: u64,
    line: String,
    long: bool,
    line_tail: String,
    clipped: bool,
    lines: u64,
    proof: Window,
    signals: Window,
    diagnostics: Window,
    totals: Window,
    ordinary: Window,
    preceding: VecDeque<Line>,
    routine: u64,
    repeats: u64,
    previous: String,
    context: usize,
}

impl Reducer {
    pub fn new(family: Family) -> Self {
        Self {
            family,
            ..Self::default()
        }
    }

    pub(crate) fn with_stream(family: Family, original: Stream) -> Self {
        Self {
            original: family.transcript_stream(original),
            ..Self::new(family)
        }
    }

    #[cfg(test)]
    pub(super) fn block(family: Family, raw: &str) -> String {
        Self::block_with_profile(family, raw, Profile::current())
    }

    pub(super) fn block_with_profile(family: Family, raw: &str, profile: Profile) -> String {
        if matches!(
            family,
            Family::Rg | Family::GitStatus | Family::GitDiff | Family::GitLog
        ) || matches!(profile, Profile::Safe | Profile::Full)
        {
            if raw.len() <= BLOCK_BYTES
                && family.human_text(raw)
                && let Some(display) = family.structured(raw, profile)
                && shorter(&display, raw)
            {
                return display;
            }
            return raw.to_owned();
        }
        let mut stream = Self::new(family);
        stream.push(raw.as_bytes());
        stream.close();
        stream.render(BLOCK_BYTES, profile)
    }

    pub fn push(&mut self, bytes: &[u8]) {
        let keep = bytes.len().min(BLOCK_BYTES - self.raw.len());
        self.raw.extend_from_slice(&bytes[..keep]);
        self.partial |= keep != bytes.len();
        let mut buffer = std::mem::take(&mut self.pending);
        for chunk in bytes.chunks(8192) {
            buffer.extend_from_slice(chunk);
            let mut rest = &buffer[..];
            while !rest.is_empty() {
                match std::str::from_utf8(rest) {
                    Ok(text) => {
                        self.accept(text);
                        rest = &[];
                    }
                    Err(error) => {
                        let (valid, remaining) = rest.split_at(error.valid_up_to());
                        self.accept(std::str::from_utf8(valid).unwrap());
                        rest = remaining;
                        let Some(length) = error.error_len() else {
                            break;
                        };
                        self.invalid = true;
                        self.accept("�");
                        rest = &rest[length..];
                    }
                }
            }
            let consumed = buffer.len() - rest.len();
            buffer.drain(..consumed);
        }
        self.pending = buffer;
    }

    fn accept(&mut self, text: &str) {
        self.original.push(text);
        self.chars += text.chars().count() as u64;
        self.invalid |= text.contains('\0');
        for part in text.split_inclusive('\n') {
            let body = part.strip_suffix('\n').unwrap_or(part);
            let before = if self.long {
                ""
            } else {
                prefix(body, LINE_LIMIT - self.line.len())
            };
            self.line.push_str(before);
            if before.len() < body.len() {
                self.long = true;
                self.line_tail.push_str(&body[before.len()..]);
                if self.line_tail.len() > 512 {
                    let mut start = self.line_tail.len() - 512;
                    while !self.line_tail.is_char_boundary(start) {
                        start += 1;
                    }
                    self.line_tail.drain(..start);
                }
            }
            if part.ends_with('\n') {
                self.end_line();
            }
        }
    }

    fn end_line(&mut self) {
        let mut text = std::mem::take(&mut self.line);
        if self.long {
            text.push_str(" [truncated line] ");
            text.push_str(&self.line_tail);
            self.line_tail.clear();
            self.long = false;
            self.clipped = true;
        }
        if text.ends_with('\r') {
            text.pop();
        }
        self.lines += 1;
        let text = plain(text);
        let kind = self.family.kind(&text);
        if kind != Kind::Ordinary {
            self.flush_preceding(kind == Kind::Diagnostic);
        }
        let window = match kind {
            Kind::Proof => &mut self.proof,
            Kind::Total => &mut self.totals,
            Kind::Diagnostic => {
                self.context = 5;
                &mut self.diagnostics
            }
            Kind::Signal => &mut self.signals,
            Kind::Ordinary if self.context != 0 => {
                self.context -= 1;
                &mut self.diagnostics
            }
            Kind::Passed | Kind::Routine => {
                self.routine += 1;
                self.previous.clear();
                self.context = 0;
                return;
            }
            Kind::Ordinary
                if matches!(self.family, Family::Log | Family::Developer)
                    && !text.is_empty()
                    && Family::OpsLog.kind(&text) == Kind::Ordinary
                    && text == self.previous =>
            {
                self.repeats += 1;
                return;
            }
            Kind::Ordinary => {
                if matches!(self.family, Family::Log | Family::Developer) {
                    self.previous.clone_from(&text);
                }
                if self.preceding.len() == 2 {
                    self.ordinary.push(self.preceding.pop_front().unwrap());
                }
                self.preceding.push_back(Line {
                    index: self.lines,
                    text,
                });
                return;
            }
        };
        if matches!(self.family, Family::Log | Family::Developer) {
            self.previous.clone_from(&text);
        }
        window.push(Line {
            index: self.lines,
            text,
        });
    }

    fn flush_preceding(&mut self, diagnostic: bool) {
        let target = if diagnostic {
            &mut self.diagnostics
        } else {
            &mut self.ordinary
        };
        for line in self.preceding.drain(..) {
            target.push(line);
        }
    }

    fn close(&mut self) {
        if !self.pending.is_empty() {
            self.invalid = true;
            self.accept("�");
        }
        if !self.line.is_empty() {
            self.end_line();
        }
        self.flush_preceding(false);
    }

    fn original(&self) -> Option<&str> {
        if self.invalid {
            return None;
        }
        match std::str::from_utf8(&self.raw) {
            Ok(raw) => Some(raw),
            Err(error) => std::str::from_utf8(&self.raw[..error.valid_up_to()]).ok(),
        }
    }

    fn render(self, limit: usize, profile: Profile) -> String {
        let fits = !self.partial && self.chars <= limit as u64;
        let raw = self.original().unwrap_or_default();
        let mut structured = None;
        if !self.partial && !self.invalid {
            if !self.family.human_text(raw) {
                if fits {
                    return raw.to_owned();
                }
            } else if let Some(display) = self.family.structured(raw, profile) {
                let length = display.chars().count();
                if length <= limit && shorter(&display, raw) {
                    if matches!(self.family, Family::Log | Family::Developer)
                        && self.routine == 0
                        && self.repeats > 0
                    {
                        structured = Some(display);
                    } else {
                        return display;
                    }
                }
            }
        }
        if fits
            && !self.invalid
            && (self.routine + self.repeats == 0
                || self.clipped
                || matches!(profile, Profile::Safe | Profile::Full))
        {
            return structured.unwrap_or_else(|| raw.to_owned());
        }
        let original = (fits && !self.invalid).then(|| raw.to_owned());
        let mut truncated = self.clipped || self.invalid;
        let mut selected = Vec::new();
        let note = match (self.routine, self.repeats) {
            (0, 0) => String::new(),
            _ if limit < 128 => {
                truncated = true;
                String::new()
            }
            (0, repeated) => format!("[compact: {repeated} repeated lines omitted]\n"),
            (routine, _) => format!("[compact: {routine} routine lines omitted]\n"),
        };
        let warning = if limit < 256 {
            "[truncated]\n"
        } else {
            "[truncated: evidence may be incomplete]\n"
        };
        let mut remaining = limit.saturating_sub(warning.len() + note.len());
        let windows = [
            self.proof,
            self.totals,
            self.diagnostics,
            self.signals,
            self.ordinary,
        ];
        truncated |= windows.iter().any(|window| window.overflow);
        let active = windows
            .iter()
            .filter(|window| !window.head.is_empty())
            .count();
        let mut streams = windows
            .into_iter()
            .enumerate()
            .map(|(rank, window)| window.take(rank == 1))
            .collect::<Vec<_>>();
        let mut first_round = true;
        let reserved = remaining / active.max(1);
        loop {
            let mut consumed = false;
            for stream in &mut streams {
                if let Some(mut line) = stream.next() {
                    consumed = true;
                    let mut cost = line.text.chars().count() + 1;
                    if first_round && cost > reserved && reserved > 2 {
                        line.text = line.text.chars().take(reserved - 2).collect();
                        line.text.push('…');
                        cost = reserved;
                        truncated = true;
                    }
                    if cost <= remaining {
                        remaining -= cost;
                        selected.push(line);
                    } else {
                        truncated = true;
                    }
                }
            }
            if !consumed {
                break;
            }
            first_round = false;
            if remaining == 0 {
                if streams.iter_mut().any(|stream| stream.next().is_some()) {
                    truncated = true;
                }
                break;
            }
        }
        selected.sort_unstable_by_key(|line| line.index);
        let mut output = String::new();
        if truncated {
            output.push_str(warning);
        }
        output.push_str(&note);
        for line in selected {
            output.push_str(&line.text);
            output.push('\n');
        }
        if let Some(structured) = structured
            && (truncated
                || output.len() >= structured.len()
                || output.chars().count() >= structured.chars().count())
        {
            return structured;
        }
        if let Some(original) = original
            && (truncated || !shorter(&output, &original))
        {
            return original;
        }
        output
    }
}

fn shorter(display: &str, raw: &str) -> bool {
    display.len() <= raw.len() && display.chars().count() < raw.chars().count()
}

pub(super) fn prefix(text: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(super) fn plain(text: String) -> String {
    if !text.contains("\x1b[") {
        return text;
    }
    let mut result = String::new();
    let mut rest = text.as_str();
    while let Some((before, after)) = rest.split_once("\x1b[") {
        result.push_str(before);
        rest = after.trim_start_matches(|ch: char| ch.is_ascii_digit() || matches!(ch, ';' | ':'));
        rest = rest.strip_prefix('m').unwrap_or(rest);
    }
    result.push_str(rest);
    result
}

fn join(mut first: String, second: &str) -> String {
    if !first.is_empty() && !second.is_empty() && !first.ends_with('\n') {
        first.push('\n');
    }
    first.push_str(second);
    first
}

pub fn finish(
    mut stdout: Reducer,
    mut stderr: Reducer,
    outcome: Outcome,
    max_chars: usize,
) -> Summary {
    stdout.close();
    stderr.close();
    let limit = if max_chars == 0 {
        DISPLAY_LIMIT
    } else {
        max_chars.min(DISPLAY_LIMIT)
    };
    let family = stdout.family.id();
    let input_chars = stdout.chars + stderr.chars;
    let retained =
        std::mem::take(&mut stdout.original).finish(std::mem::take(&mut stderr.original));
    let mut metadata = String::new();
    if let Some(ms) = outcome.timed_out_ms {
        metadata = format!("[timed out after {ms}ms]");
    }
    if outcome.cancelled {
        metadata = join(metadata, "[cancelled]");
    }
    let separator = usize::from(stdout.chars != 0 && stderr.chars != 0);
    let budget =
        limit.saturating_sub(metadata.len() + usize::from(!metadata.is_empty()) + separator);
    let stdout_limit = budget - stderr.chars.min((budget / 2) as u64) as usize;
    let stderr_limit = budget - stdout.chars.min(stdout_limit as u64) as usize;
    let profile = Profile::current();
    let display = join(
        stdout.render(stdout_limit, profile),
        &stderr.render(stderr_limit, profile),
    );
    let output = join(display, &metadata);
    Summary {
        family,
        input_chars,
        output_chars: output.chars().count() as u64,
        output,
        retained,
        outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn savings_require_fewer_characters_without_more_utf8_bytes() {
        assert!(!shorter("🦀🦀", "abcdef"));
        assert!(!shorter("abc", "abc"));
        assert!(shorter("🦀", "abcdef"));
        assert!(shorter("a", "文件"));
    }

    #[test]
    fn structured_logs_do_not_replace_smaller_exact_repeat_evidence() {
        for line in [
            "waiting for a response\n",
            "long-source-with-important-context | INFO waiting for a response\n",
        ] {
            let raw = line.repeat(200);
            let display = Reducer::block(Family::Log, &raw);
            assert_eq!(
                display,
                format!("[compact: 199 repeated lines omitted]\n{line}")
            );
        }
        for diagnostic in [
            "警告：服务异常",
            "GET /health 503",
            "WARN workers",
            "SKIP check",
        ] {
            let raw = format!("{diagnostic}\n").repeat(20);
            assert_eq!(Reducer::block(Family::Log, &raw), raw);
        }
    }

    #[test]
    fn recovery_has_no_display_gap_or_split_unicode_or_crlf() {
        let before = "line\n".repeat((BLOCK_BYTES - 4) / 5);
        for boundary in ["🦀", "\r\n"] {
            let first = format!("{before}abc{boundary}missing");
            let mut stdout = Reducer::with_stream(Family::Log, Stream::fixture());
            let mut stderr = Reducer::with_stream(Family::Log, Stream::fixture());
            for chunk in first.as_bytes().chunks(BLOCK_BYTES - 1) {
                stdout.push(chunk);
            }
            stderr.push(b"error: still displayed");
            let summary = finish(stdout, stderr, Outcome::default(), 16_000);
            assert_eq!(
                summary.retained.unwrap().text(),
                format!("{first}\nerror: still displayed")
            );
            assert!(summary.output.contains("error: still displayed"));
        }
    }

    #[test]
    fn caps_display_windows_for_both_single_lines_and_competing_evidence() {
        let mut out = Reducer::new(Family::Log);
        let mut err = Reducer::new(Family::Log);
        let bytes = "☁".repeat(4000);
        for _ in 0..1024 {
            err.push(bytes.as_bytes());
        }
        err.push(b" END\n");
        assert!(err.line_tail.len() <= 512);
        for index in 0..20_000 {
            if index == 10_000 {
                out.push(b"SKIP PostgreSQL integration\n");
                out.push(b"[truncated: omitted 9041 chars]\n");
                out.push(b"operation: open\nsrc/db.rs:71:2\nerror: connection refused\nreason: unavailable\n");
                out.push(b"EXECUTED PostgreSQL retry\n");
            }
            out.push(format!("warning: {index}\nprogress {index}\n").as_bytes());
        }
        out.push(b"test result: FAILED. 2 passed; 1 failed; 4 ignored\n");
        for stream in [&out, &err] {
            assert!(stream.pending.len() <= 3);
            assert!(stream.raw.len() <= BLOCK_BYTES);
            assert!(stream.line.len() <= LINE_LIMIT);
            for window in [
                &stream.proof,
                &stream.signals,
                &stream.diagnostics,
                &stream.totals,
                &stream.ordinary,
            ] {
                assert!(window.head_bytes <= WINDOW_BYTES && window.tail_bytes <= WINDOW_BYTES);
            }
        }
        let outcome = Outcome {
            exit_code: 124,
            timed_out_ms: Some(500),
            cancelled: false,
        };
        let summary = finish(out, err, outcome, 16_000);
        assert_eq!(summary.outcome, outcome);
        assert!(summary.output_chars <= 16_000);
        assert!(summary.retained.is_none());
        for detail in [
            "SKIP PostgreSQL",
            "EXECUTED PostgreSQL",
            "[truncated: omitted 9041 chars]",
            "operation: open",
            "src/db.rs:71:2",
            "connection refused",
            "reason: unavailable",
            "2 passed; 1 failed; 4 ignored",
            "[truncated",
            " END",
            "[timed out after 500ms]",
        ] {
            assert!(summary.output.contains(detail), "{detail}");
        }
    }

    #[test]
    fn byte_splits_and_invalid_input_are_deterministic() {
        let mut input = "世界 🦀\r\n".as_bytes().to_vec();
        input.extend_from_slice(b"\xf0\x9f\xff\x80\r\nerror: bad input\n\xf0\x9f");
        let family = Family::Generic;
        let run = |size| {
            let mut stream = Reducer::with_stream(family, Stream::fixture());
            for chunk in input.chunks(size) {
                stream.push(chunk);
            }
            finish(
                stream,
                Reducer::new(family),
                Outcome {
                    exit_code: 130,
                    cancelled: true,
                    ..Outcome::default()
                },
                512,
            )
        };
        let expected = run(input.len());
        assert!(expected.retained.is_none());
        assert_eq!(
            expected.input_chars,
            String::from_utf8_lossy(&input).chars().count() as u64
        );
        assert!(expected.output.contains("世界 🦀"));
        assert!(expected.output.contains("error: bad input"));
        assert!(expected.output.ends_with("[cancelled]"));
        for size in 1..input.len() {
            let summary = run(size);
            assert_eq!(summary.input_chars, expected.input_chars);
            assert_eq!(summary.output, expected.output);
        }
    }
}
