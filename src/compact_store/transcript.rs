use super::{
    Credit, Project, Storage, UNAVAILABLE,
    ledger::{Entry, Payload},
    private::{self, Locked, Stage},
    select::{self, Filter},
    storage,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Cursor, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

fn valid(text: &str, after_cr: bool) -> bool {
    (!after_cr || text.starts_with('\n')) && !text.chars().any(|character| {
        (character.is_control() && !matches!(character, '\t' | '\r' | '\n'))
            || matches!(character, '\u{fffd}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
        && !text
            .as_bytes()
            .windows(2)
            .any(|pair| pair[0] == b'\r' && pair[1] != b'\n')
}

#[derive(Default, Debug)]
pub(crate) struct Stream {
    root: Option<PathBuf>,
    stage: Option<Stage>,
    hash: Sha256,
    bytes: u64,
    last: Option<u8>,
    failed: bool,
}

impl Stream {
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self {
            root: Some(std::env::temp_dir()),
            stage: Some(Stage::fixture()),
            ..Self::default()
        }
    }

    pub(crate) fn new(root: Option<&Path>) -> Self {
        let Some(path) = root.filter(|_| storage() == Storage::Output) else {
            return Self::default();
        };
        let root = Project::open(path).ok().map(|project| project.root);
        Self {
            failed: root.is_none(),
            root,
            ..Self::default()
        }
    }

    pub(crate) fn push(&mut self, text: &str) {
        if self.root.is_none() || self.failed || text.is_empty() {
            return;
        }
        if !valid(text, self.last == Some(b'\r')) || self.append(text.as_bytes()).is_err() {
            self.failed = true;
            self.stage = None;
        }
    }

    fn append(&mut self, bytes: &[u8]) -> Result<()> {
        if self.stage.is_none() {
            self.stage = Some(Stage::open(self.root.as_deref().context(UNAVAILABLE)?)?);
        }
        self.stage.as_mut().unwrap().file.write_all(bytes)?;
        self.hash.update(bytes);
        self.bytes += bytes.len() as u64;
        self.last = bytes.last().copied();
        Ok(())
    }

    pub(crate) fn finish(mut self, other: Self) -> Option<Transcript> {
        if self.failed || other.failed || self.last == Some(b'\r') || other.last == Some(b'\r') {
            return None;
        }
        if self.bytes == 0 && other.bytes == 0 {
            return None;
        }
        if self.bytes == 0 {
            self = other;
        } else if other.bytes != 0 {
            let mut second = other.stage?;
            if self.last != Some(b'\n') {
                self.append(b"\n").ok()?;
            }
            second.file.rewind().ok()?;
            let start = self.bytes;
            let mut buffer = [0; 8192];
            loop {
                let count = second.file.read(&mut buffer).ok()?;
                if count == 0 {
                    break;
                }
                self.append(&buffer[..count]).ok()?;
            }
            if self.bytes - start != other.bytes {
                return None;
            }
        }
        Some(Transcript {
            stage: self.stage?,
            payload: Payload {
                bytes: self.bytes,
                sha256: format!("{:x}", self.hash.finalize()),
            },
        })
    }
}

#[derive(Debug)]
pub(crate) struct Transcript {
    stage: Stage,
    payload: Payload,
}

impl Transcript {
    pub(super) fn fits_budget(&self) -> bool {
        self.payload.bytes <= super::ledger::cache_budget()
    }

    pub(super) fn publish(self, store: &Locked) -> Result<(String, Payload)> {
        let id = private::opaque_id()?;
        store.publish(&id, self.stage, self.payload.bytes)?;
        Ok((id, self.payload))
    }

    #[cfg(test)]
    pub(crate) fn text(mut self) -> String {
        self.stage.file.rewind().unwrap();
        let mut text = String::new();
        self.stage.file.read_to_string(&mut text).unwrap();
        text
    }
}

pub(crate) fn chunks(
    mut reader: impl Read,
    mut accept: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<()> {
    let mut buffer = [0; 8192];
    let mut pending = 0;
    loop {
        let size = match reader.read(&mut buffer[pending..]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if size == 0 && pending == 0 {
            return Ok(());
        }
        let end = pending + size;
        let valid = match std::str::from_utf8(&buffer[..end]) {
            Ok(text) => text,
            Err(error) if size > 0 && error.error_len().is_none() => {
                std::str::from_utf8(&buffer[..error.valid_up_to()]).unwrap()
            }
            Err(_) => return Err(io::ErrorKind::InvalidData.into()),
        };
        if !valid.is_empty() {
            accept(valid)?;
        }
        pending = end - valid.len();
        buffer.copy_within(end - pending..end, 0);
    }
}

trait Source: Read + Seek {}
impl<T: Read + Seek> Source for T {}

pub(crate) struct Recovery {
    reader: Box<dyn Source>,
    length: u64,
    credit: Option<Credit>,
    pub(super) filter: Option<Filter>,
    pub(super) partial: bool,
    pub(super) redacted: bool,
    pub(super) preview: bool,
    pub(super) clipped: bool,
}

impl Recovery {
    pub(super) fn open(
        store: Locked,
        project: Project,
        entry: Entry,
        full: bool,
        range: Option<(usize, usize)>,
    ) -> Result<Self> {
        let mut reader: Box<dyn Source> = match &entry.payload {
            Some(payload) => Box::new(
                store
                    .output(&entry.id, payload.bytes)
                    .map_err(|_| anyhow::anyhow!(UNAVAILABLE))?,
            ),
            None => Box::new(Cursor::new(entry.text.as_bytes().to_vec())),
        };
        drop(store);
        let mut hash = Sha256::new();
        let mut position = 0u64;
        let mut last = None;
        let mut lines = 0;
        let mut chars = 0;
        let mut start = 0;
        let mut end = None;
        chunks(&mut reader, |text| {
            if !valid(text, last == Some(b'\r')) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            hash.update(text.as_bytes());
            if let Some((first, final_line)) = range {
                for (offset, _) in text.match_indices('\n') {
                    lines += 1;
                    if lines == first - 1 {
                        start = position + offset as u64 + 1;
                    }
                    if lines == final_line {
                        end = Some(position + offset as u64 + 1);
                    }
                }
            } else if !full && end.is_none() {
                let mut cr = last == Some(b'\r');
                for (offset, character) in text.char_indices() {
                    if chars == 8192 || lines == 80 {
                        end = Some(position + offset as u64 - u64::from(cr));
                        break;
                    }
                    chars += 1;
                    lines += usize::from(character == '\n');
                    cr = character == '\r';
                }
            }
            last = text.as_bytes().last().copied();
            position += text.len() as u64;
            Ok(())
        })
        .map_err(|_| anyhow::anyhow!(UNAVAILABLE))?;
        ensure!(last != Some(b'\r') && position > 0, UNAVAILABLE);
        if let Some(payload) = &entry.payload {
            ensure!(
                position == payload.bytes && format!("{:x}", hash.finalize()) == payload.sha256,
                UNAVAILABLE
            );
        }
        lines += usize::from(last != Some(b'\n'));
        let mut clipped = false;
        if let Some((first, final_line)) = range {
            ensure!(first <= lines, "Requested range is outside retained output");
            clipped = final_line > lines;
        }
        reader.seek(SeekFrom::Start(start))?;
        Ok(Self {
            reader,
            length: end.unwrap_or(position) - start,
            filter: None,
            partial: entry.partial,
            redacted: entry.redacted,
            preview: range.is_none() && end.is_some(),
            clipped,
            // A repeat delivery refreshes recency without earning another recovery.
            credit: Some(Credit { project, entry }),
        })
    }

    pub(crate) fn print(self, json: Option<&crate::paths::RootSelection>) -> Result<()> {
        self.deliver(json, io::stdout().lock(), io::stderr().lock())
    }

    pub(super) fn deliver(
        mut self,
        json: Option<&crate::paths::RootSelection>,
        sink: impl Write,
        notices: impl Write,
    ) -> Result<()> {
        let credit = self.credit.take();
        let mut output = io::BufWriter::new(sink);
        let result = self.write_to(json, &mut output, notices);
        drop(output.into_parts());
        if result? && let Some(credit) = credit {
            credit.commit(true).map_err(|_| {
                anyhow::anyhow!("Output delivered, but recovery accounting could not be confirmed")
            })?;
        }
        Ok(())
    }

    fn visit(&mut self, mut emit: impl FnMut(&str) -> io::Result<()>) -> Result<bool> {
        let mut delivered = false;
        let mut accept = |part: &str| {
            delivered |= !part.is_empty();
            emit(part)
        };
        if let Some(filter) = self.filter.take() {
            select::scan(&mut self.reader, self.length, filter, &mut accept)?;
        } else {
            let mut source = self.reader.by_ref().take(self.length);
            chunks(&mut source, &mut accept)?;
            ensure!(source.limit() == 0, UNAVAILABLE);
        }
        Ok(delivered)
    }

    pub(crate) fn bounded(mut self, budget: usize) -> Result<(serde_json::Value, Option<Credit>)> {
        let mut text = String::new();
        let mut remaining = budget;
        let mut clipped = self.preview || self.clipped;
        let delivered = self.visit(|part| {
            for character in part.chars() {
                let cost = match character {
                    '\n' | '\r' | '\t' | '"' | '\\' => 2,
                    _ => 1,
                };
                if cost > remaining {
                    remaining = 0;
                    clipped = true;
                    if text.ends_with('\r') {
                        text.pop();
                    }
                    break;
                }
                text.push(character);
                remaining -= cost;
            }
            Ok(())
        })?;
        let result = serde_json::json!({
            "text": text, "partial": self.partial, "redacted": self.redacted,
            "preview": self.preview, "clipped": clipped
        });
        Ok((
            result,
            self.credit.filter(|_| delivered && !text.is_empty()),
        ))
    }

    fn write_to(
        mut self,
        json: Option<&crate::paths::RootSelection>,
        output: &mut impl Write,
        mut notices: impl Write,
    ) -> Result<bool> {
        let delivered;
        if let Some(root) = json {
            let flags = serde_json::json!({
                "partial":self.partial, "redacted":self.redacted,
                "preview":self.preview, "clipped":self.clipped
            });
            let mut fields = serde_json::to_vec(&crate::mcp::with_root(flags, root))?;
            fields.pop();
            output.write_all(&fields)?;
            output.write_all(b",\"text\":\"")?;
            delivered = self.visit(|part| {
                let encoded = serde_json::to_string(part)?;
                output.write_all(&encoded.as_bytes()[1..encoded.len() - 1])
            })?;
            output.write_all(b"\"}\n")?;
        } else {
            if self.partial {
                writeln!(
                    notices,
                    "keel: partial capture; only retained text is available"
                )?;
            }
            if self.preview {
                writeln!(
                    notices,
                    "keel: truncated preview; use --full or --lines A:B for retained text"
                )?;
            }
            if self.clipped {
                writeln!(notices, "keel: requested range exceeds retained lines")?;
            }
            notices.flush()?;
            delivered = self.visit(|part| output.write_all(part.as_bytes()))?;
        }
        output.flush()?;
        Ok(delivered)
    }

    #[cfg(test)]
    pub(super) fn text(self) -> String {
        let mut bytes = Vec::new();
        self.deliver(None, &mut bytes, io::sink()).unwrap();
        String::from_utf8(bytes).unwrap()
    }
}
