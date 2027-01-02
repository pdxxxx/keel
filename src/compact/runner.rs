use super::developer::{self, SearchInput, SearchOutput};
use super::formats::{JsonPrefix, TerminalText};
use super::reducer::BLOCK_BYTES;
use super::{Family, Profile, Reducer, rewrite, win_exec};
use super::{config::CompactConfig, filters};
use crate::compact_store::{Stream, Transcript, chunks};
use command_group::CommandGroup;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::thread;

const CAPTURE_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub struct Completion {
    pub family: &'static str,
    pub input_chars: u64,
    pub output_chars: u64,
    /// Source lines removed, excluding summary notices inserted in their place.
    pub omitted_lines: usize,
    /// Evidence was cut short, as distinct from routine lines being folded.
    pub truncated: bool,
    pub(crate) stderr_unterminated: bool,
    pub(crate) retained: Option<Transcript>,
}

#[derive(Default)]
struct Meter {
    input: u64,
    output: u64,
    omitted_lines: usize,
    truncated: bool,
    unterminated: bool,
    original: Stream,
}

impl Meter {
    fn add(&mut self, original: &str, display: &str) {
        if !display.is_empty() {
            self.unterminated = !display.ends_with('\n');
        }
        self.input += original.chars().count() as u64;
        self.output += display.chars().count() as u64;
        self.original.push(original);
        if original != display {
            // Reducer::block returns the rendered block, including notices.
            let mut kept = 0;
            for line in display.lines() {
                if matches!(
                    line,
                    "[truncated]" | "[truncated: evidence may be incomplete]"
                ) {
                    self.truncated = true;
                } else if !(line.starts_with("[compact: ") && line.ends_with(" lines omitted]")
                    || line.starts_with("[compact log: ")
                    || line.starts_with("[compact diff: ")
                    || line.ends_with(" identical context lines omitted here]"))
                {
                    kept += 1;
                }
            }
            self.omitted_lines += original.lines().count().saturating_sub(kept);
        }
    }

    fn finish(self, other: Self, family: Family) -> Completion {
        Completion {
            family: family.id(),
            stderr_unterminated: other.unterminated,
            input_chars: self.input + other.input,
            output_chars: self.output + other.output,
            omitted_lines: self.omitted_lines + other.omitted_lines,
            truncated: self.truncated || other.truncated,
            retained: self.original.finish(other.original),
        }
    }
}

fn read_chunk(source: &mut impl Read, chunk: &mut [u8]) -> io::Result<usize> {
    loop {
        match source.read(chunk) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

fn passthrough(
    buffered: &[u8],
    mut source: impl Read,
    mut target: impl Write,
) -> io::Result<Option<Meter>> {
    target.write_all(buffered)?;
    let mut chunk = [0; 8192];
    loop {
        // The child may be waiting for input after any short write, including
        // a second prompt without a newline on a line-buffered terminal.
        target.flush()?;
        let size = read_chunk(&mut source, &mut chunk)?;
        if size == 0 {
            return Ok(None);
        }
        target.write_all(&chunk[..size])?;
    }
}

struct Echo<'a, Input, Output>(&'a mut Input, &'a mut Output);

impl<Input: Read, Output: Write> Read for Echo<'_, Input, Output> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.0.read(buffer)?;
        self.1.write_all(&buffer[..count])?;
        Ok(count)
    }
}

fn forward(
    buffered: &[u8],
    source: impl Read,
    mut target: impl Write,
    mut meter: Meter,
) -> io::Result<Option<Meter>> {
    let mut remaining = buffered.chain(source);
    let mut terminal = TerminalText::default();
    let result = chunks(Echo(&mut remaining, &mut target), |text| {
        if !terminal.accept(text) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        meter.add(text, text);
        Ok(())
    });
    if result
        .as_ref()
        .is_err_and(|error| error.kind() == io::ErrorKind::InvalidData)
    {
        return passthrough(&[], remaining, target);
    }
    result?;
    target.flush()?;
    Ok(terminal.complete().then_some(meter))
}

// Never hold a prompt while the child is waiting for input. Progress frames
// can span several short reads, ending at the next newline.
fn prompt(progress: &mut bool, bytes: &[u8], capacity: usize) -> bool {
    if let Some(i) = bytes.iter().rposition(|b| *b == b'\n') {
        *progress = bytes[i + 1..].contains(&b'\r');
    } else {
        *progress |= bytes.contains(&b'\r');
    }
    !bytes.is_empty() && bytes.len() < capacity && !*progress && !bytes.ends_with(b"\n")
}

enum Capture {
    Streamed(Option<Meter>),
    Buffered(String, Stream),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    Standard,
    Interactive,
    Pipeline,
}

impl Capture {
    fn display(
        self,
        mut target: impl Write,
        show_hint: bool,
        filter: impl FnOnce(&str) -> filters::FilterOutcome,
    ) -> io::Result<Option<Meter>> {
        match self {
            Self::Streamed(meter) => Ok(meter),
            Self::Buffered(raw, mut original) => {
                let result = filter(&raw);
                // Each native pipe can be written independently. Reserve a full
                // hint on a lossy reduction, even if both pipes share one ID.
                let notice = if show_hint && result.truncated && original.enabled() {
                    super::recovery_hint("00000000", result.omitted_lines, true, true).len()
                } else {
                    0
                };
                let input = raw.chars().count();
                let output = result.display.chars().count();
                let keep = result.applied
                    && result.display.len() + notice < raw.len()
                    && output + notice < input;
                let display = if keep { &result.display } else { &raw };
                target.write_all(display.as_bytes())?;
                target.flush()?;
                original.push(&raw);
                Ok(Some(Meter {
                    input: input as u64,
                    output: if keep { output } else { input } as u64,
                    omitted_lines: if keep { result.omitted_lines } else { 0 },
                    truncated: keep && result.truncated,
                    unterminated: !display.is_empty() && !display.ends_with('\n'),
                    original,
                }))
            }
        }
    }
}

fn drain(
    mut source: impl Read,
    target: impl Write,
    family: Family,
    input: Input,
    original: Stream,
) -> io::Result<Capture> {
    let interactive = input == Input::Interactive;
    let mut chunk = [0; 8192];
    let mut buffer = Vec::with_capacity(chunk.len());
    let mut progress = false;
    let mut validated = 0;
    let mut prefix = if family == Family::Json {
        JsonPrefix::Human
    } else {
        JsonPrefix::Leading
    };
    loop {
        let size = read_chunk(&mut source, &mut chunk)?;
        if size == 0 {
            break;
        }
        let bytes = &chunk[..size];
        if bytes.contains(&0) || (interactive && prompt(&mut progress, bytes, chunk.len())) {
            return passthrough(&buffer, bytes.chain(source), target).map(Capture::Streamed);
        }
        if buffer.len() + size > CAPTURE_LIMIT {
            // A block has neither the table's column boundaries nor the full
            // file's line numbers. Forward whole-text formats without applying
            // the unrelated block log reducer or losing the original stream.
            if input == Input::Pipeline {
                if prefix != JsonPrefix::Human {
                    return passthrough(&buffer, bytes.chain(source), target)
                        .map(Capture::Streamed);
                }
                let meter = Meter {
                    original: family.transcript_stream(original),
                    ..Meter::default()
                };
                return forward(&buffer, bytes.chain(source), target, meter).map(Capture::Streamed);
            }
            // Replay the prefix exactly once through the bounded block reader,
            // including any partial UTF-8 character at the capture boundary.
            return transfer(
                buffer.as_slice().chain(bytes).chain(source),
                target,
                family,
                interactive,
                original,
                Profile::current(),
            )
            .map(Capture::Streamed);
        }
        buffer.extend_from_slice(bytes);
        // Recognize machine streams immediately and never send a known
        // non-UTF-8 prefix through the fallback reducer. A trailing partial
        // character is checked with the next read.
        let pending = &buffer[validated..];
        let text = match std::str::from_utf8(pending) {
            Ok(text) => text,
            Err(error) if error.error_len().is_none() => {
                std::str::from_utf8(&pending[..error.valid_up_to()]).unwrap()
            }
            Err(_) => return passthrough(&buffer, source, target).map(Capture::Streamed),
        };
        validated += text.len();
        // A BOM can hide a JSON prefix. Don't collapse literal file data
        // containing replacement characters or C1 terminal controls.
        if input == Input::Pipeline
            && (prefix == JsonPrefix::Leading && text.trim_start().starts_with(['\u{feff}', '"'])
                || text.contains(['\u{fffd}', '\u{009b}', '\u{009d}']))
        {
            return passthrough(&buffer, source, target).map(Capture::Streamed);
        }
        prefix = prefix.advance(text);
        if prefix == JsonPrefix::Machine {
            return passthrough(&buffer, source, target).map(Capture::Streamed);
        }
    }
    match String::from_utf8(buffer) {
        Ok(text) if family.human_text(&text) => {
            Ok(Capture::Buffered(text, family.transcript_stream(original)))
        }
        Ok(text) => passthrough(text.as_bytes(), io::empty(), target).map(Capture::Streamed),
        Err(error) => passthrough(error.as_bytes(), io::empty(), target).map(Capture::Streamed),
    }
}

fn transfer(
    mut source: impl Read,
    mut target: impl Write,
    family: Family,
    interactive: bool,
    original: Stream,
    profile: Profile,
) -> io::Result<Option<Meter>> {
    let mut meter = Meter {
        original: family.transcript_stream(original),
        ..Meter::default()
    };
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 8192];
    let mut progress = false;
    let mut prefix = if family == Family::Json {
        JsonPrefix::Human
    } else {
        JsonPrefix::Leading
    };
    loop {
        let size = read_chunk(&mut source, &mut chunk)?;
        let bytes = &chunk[..size];
        buffer.extend_from_slice(bytes);
        if bytes.contains(&0) || (interactive && prompt(&mut progress, bytes, chunk.len())) {
            return passthrough(&buffer, source, target);
        }
        if size != 0 && buffer.len() <= BLOCK_BYTES {
            continue;
        }
        let boundary = if size == 0 {
            Some(buffer.len())
        } else if family != Family::Json {
            buffer[..BLOCK_BYTES]
                .iter()
                .rposition(|byte| *byte == b'\n')
                .or_else(|| {
                    buffer[..BLOCK_BYTES]
                        .iter()
                        .rposition(|byte| *byte == b'\r')
                })
                .map(|index| index + 1)
        } else {
            None
        };
        if boundary.is_none() && interactive {
            return passthrough(&buffer, source, target);
        }
        let text = match std::str::from_utf8(&buffer[..boundary.unwrap_or(buffer.len())]) {
            Ok(text) => text,
            Err(error) if boundary.is_none() && error.error_len().is_none() => {
                std::str::from_utf8(&buffer[..error.valid_up_to()]).unwrap()
            }
            Err(_) => return passthrough(&buffer, source, target),
        };
        let initial = prefix;
        if prefix != JsonPrefix::Human {
            prefix = prefix.advance(text);
            if prefix == JsonPrefix::Machine || (size == 0 && prefix.machine_or_incomplete()) {
                drop(meter);
                return passthrough(&buffer, source, target);
            }
        } else if family.machine_like(text) {
            if interactive {
                return passthrough(&buffer, source, target);
            }
            return forward(&buffer, source, target, meter);
        }
        if prefix == JsonPrefix::Human && (boundary.is_none() || initial.machine_or_incomplete()) {
            return forward(&buffer, source, target, meter);
        }
        let mut terminal = TerminalText::default();
        if !terminal.accept(text) || !terminal.complete() {
            return passthrough(&buffer, source, target);
        }
        let unchanged = if prefix != JsonPrefix::Human {
            text.len()
        } else if initial == JsonPrefix::Leading {
            text[..text.len() - text.trim_start().len()]
                .rfind('\n')
                .map_or(0, |index| index + 1)
        } else {
            0
        };
        let (raw, body) = text.split_at(unchanged);
        if !raw.is_empty() {
            target.write_all(raw.as_bytes())?;
            meter.add(raw, raw);
        }
        if !body.is_empty() {
            let display = Reducer::block_with_profile(family, body, profile);
            // Generic retains its own success-line recognition. For otherwise
            // unclassified logs, also fold repeated ordinary lines.
            let display = if family == Family::Generic && display == body && body.contains('\n') {
                Reducer::block_with_profile(Family::Log, body, profile)
            } else {
                display
            };
            target.write_all(display.as_bytes())?;
            meter.add(body, &display);
        }
        target.flush()?;
        if size == 0 {
            return Ok(Some(meter));
        }
        buffer.drain(..text.len());
    }
}

pub fn filter(
    format: &str,
    root: Option<&Path>,
    show_hint: bool,
) -> io::Result<Option<Completion>> {
    // These hints select a renderer only. Never accept an argv or a path here.
    let (family, hint) = match format {
        "file-read" => (Family::Log, Some("get-content")),
        "file-list" => (Family::Log, Some("get-childitem")),
        "file-table" => (Family::Log, Some("format-table")),
        "numbered-source" => (Family::Log, Some("numbered-source")),
        "select-string" => (Family::Log, Some("select-string")),
        "developer" => (Family::Developer, Some("cargo")),
        "gh-view" => (Family::OpsLog, Some("gh")),
        "gh-source" => (Family::OpsLog, Some("gh api")),
        "ops-table" => (Family::OpsTable, Some("format-table")),
        _ => (Family::named(format), None),
    };
    // Unknown stdin formats still require exact forwarding. Generic reduction
    // is enabled only by an explicit run --compact.
    let config = CompactConfig::default();
    if family == Family::Generic {
        io::copy(&mut io::stdin().lock(), &mut io::stdout().lock())?;
        return Ok(None);
    }
    let mut output = io::stdout().lock();
    let stream = drain(
        io::stdin().lock(),
        &mut output,
        family,
        if hint.is_some() {
            Input::Pipeline
        } else {
            Input::Standard
        },
        Stream::new(root),
    )?
    .display(output, show_hint, |raw| match hint {
        Some(hint) => filters::pipeline(family, hint, raw, &config),
        None => filters::compress(family, None, raw, None, &config),
    })?;
    Ok(stream.map(|meter| meter.finish(Meter::default(), family)))
}

#[cfg(unix)]
fn inherit(command: &mut Command) -> io::Result<ExitStatus> {
    use std::os::unix::process::CommandExt;
    Err(command.exec())
}

#[cfg(windows)]
fn inherit(command: &mut Command) -> io::Result<ExitStatus> {
    command.status()
}

pub fn run(
    argv: &[OsString],
    full: bool,
    compact: bool,
    root: Option<&Path>,
) -> io::Result<(ExitStatus, Option<Completion>)> {
    let Some((program, args)) = argv.split_first() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing executable",
        ));
    };
    let mut command = win_exec::prepare_command(program, args)?;
    let terminal = io::stdout().is_terminal() && io::stderr().is_terminal();
    let family = Family::from_argv(argv);
    let config = CompactConfig::default();
    if full || (!compact && !terminal) || !can_filter(family, argv, compact, terminal) {
        return inherit(&mut command).map(|status| (status, None));
    }

    // Preserve argv boundaries and the case of short options. A lowercase
    // -l requests paths even inside a cluster, while -L means follow links.
    let command_hint = if family == Family::Rg {
        let names_only = Path::new(program).file_stem() == Some("rg".as_ref())
            && args
                .iter()
                .map(|arg| arg.to_str())
                .collect::<Option<Vec<_>>>()
                .and_then(|words| developer::ripgrep(&words, SearchInput::Native))
                == Some(SearchOutput::Files);
        if names_only { "rg --files" } else { "rg" }.to_owned()
    } else {
        argv.iter()
            .map(|word| word.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let input = if io::stdin().is_terminal() {
        Input::Interactive
    } else {
        Input::Standard
    };
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    let mut group = command.group().kill_on_drop(true).spawn()?;
    #[cfg(windows)]
    let child = group.inner();
    #[cfg(unix)]
    let _signals = signals::Guard::install()?;
    #[cfg(unix)]
    let mut process = if input == Input::Interactive {
        command_group::stdlib::ErasedChild::Ungrouped(command.spawn()?)
    } else {
        command_group::stdlib::ErasedChild::Grouped(command.group_spawn()?)
    };
    #[cfg(unix)]
    let child = match &mut process {
        command_group::stdlib::ErasedChild::Grouped(group) => group.inner(),
        command_group::stdlib::ErasedChild::Ungrouped(child) => child,
    };
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let out_stream = Stream::new(root);
    let err_stream = Stream::new(root);
    let out = thread::spawn(move || drain(stdout, io::stdout().lock(), family, input, out_stream));
    let err = thread::spawn(move || drain(stderr, io::stderr().lock(), family, input, err_stream));
    #[cfg(windows)]
    let status = child.wait()?;
    #[cfg(windows)]
    drop(group);
    #[cfg(unix)]
    let status = signals::wait(&mut process, || out.is_finished() && err.is_finished())?;
    let stdout = out.join();
    let stderr = err.join();
    // If either pipe contains machine data, leave its buffered companion
    // byte-exact too. No measurement or recovery hint for a partial pair.
    let bypass = matches!(stdout, Ok(Ok(Capture::Streamed(None))))
        || matches!(stderr, Ok(Ok(Capture::Streamed(None))));
    let display = |capture: thread::Result<io::Result<Capture>>, target: &mut dyn Write| {
        let capture = capture.map_err(|_| io::Error::other("stream reader panicked"))??;
        if bypass && let Capture::Buffered(raw, _) = capture {
            return passthrough(raw.as_bytes(), io::empty(), target);
        }
        capture.display(target, true, |raw| {
            filters::compress(family, Some(&command_hint), raw, status.code(), &config)
        })
    };
    let stdout = display(stdout, &mut io::stdout().lock());
    let stderr = display(stderr, &mut io::stderr().lock());
    let completion = match (stdout, stderr) {
        (Ok(stdout), Ok(stderr)) => stdout
            .zip(stderr)
            .map(|(stdout, stderr)| stdout.finish(stderr, family)),
        _ => {
            let _ = writeln!(
                io::stderr(),
                "keel: incomplete stream; command was not retried"
            );
            None
        }
    };
    Ok((status, completion))
}

fn can_filter(family: Family, argv: &[OsString], compact: bool, terminal: bool) -> bool {
    if family != Family::Generic {
        return family.can_filter(argv, terminal);
    }
    // Never archive unclassified API responses, credentials or custom reports.
    let name = argv.first().and_then(|s| s.to_str()).map(rewrite::basename);
    compact
        && name.as_deref() != Some("gh")
        && argv[1..]
            .iter()
            .map(|s| s.to_str())
            .collect::<Option<Vec<_>>>()
            .is_some_and(|args| {
                !(rewrite::machine_output(&args)
                    || name.as_deref() == Some("node")
                        && developer::may_emit_node_test_output(&args))
            })
}

#[cfg(unix)]
mod signals {
    use command_group::{Signal, stdlib::ErasedChild};
    use std::io;
    use std::process::ExitStatus;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::Duration;

    static PENDING: AtomicI32 = AtomicI32::new(0);

    unsafe extern "C" {
        fn signal(number: i32, disposition: usize) -> usize;
    }

    extern "C" fn notify(number: i32) {
        PENDING.store(number, Ordering::Relaxed);
    }

    pub(super) struct Guard(Vec<(i32, usize)>);

    impl Guard {
        pub fn install() -> io::Result<Self> {
            let mut guard = Self(Vec::new());
            for sig in [
                Signal::SIGINT,
                Signal::SIGTERM,
                Signal::SIGHUP,
                Signal::SIGQUIT,
            ] {
                let number = sig as i32;
                let previous = unsafe { signal(number, notify as *const () as usize) };
                if previous == usize::MAX {
                    return Err(io::Error::last_os_error());
                }
                guard.0.push((number, previous));
            }
            Ok(guard)
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            for &(number, previous) in &self.0 {
                unsafe { signal(number, previous) };
            }
        }
    }

    pub(super) fn wait(
        child: &mut ErasedChild,
        drained: impl Fn() -> bool,
    ) -> io::Result<ExitStatus> {
        loop {
            if drained()
                && let Some(status) = child.try_wait()?
            {
                return Ok(status);
            }
            if let Ok(sig) = Signal::try_from(PENDING.swap(0, Ordering::Relaxed)) {
                let _ = child.signal(sig);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transfer(
        source: impl Read,
        target: impl Write,
        family: Family,
        interactive: bool,
        original: Stream,
    ) -> io::Result<Option<Meter>> {
        super::transfer(
            source,
            target,
            family,
            interactive,
            original,
            Profile::Balanced,
        )
    }

    #[test]
    fn compact_bypasses_prompts_binary_and_split_machine_prefixes() {
        for (input, interactive) in [
            (b"human line\nPassword: ".as_slice(), true),
            (b"test example ... ok\n\xff", false),
            (b"test example ... ok\n\0more", false),
            (b" \r\n[ \ntrue, false]\n", false),
            (b"\n[ \n-2.4e", false),
        ] {
            let mut output = io::BufWriter::new(Vec::new());
            let capture = drain(
                ShortReads {
                    input,
                    sizes: &[11, 1, 2],
                    index: 0,
                },
                &mut output,
                Family::Log,
                if interactive {
                    Input::Interactive
                } else {
                    Input::Standard
                },
                Stream::fixture(),
            )
            .unwrap();
            assert!(matches!(capture, Capture::Streamed(None)));
            assert_eq!(output.get_ref(), input);
        }
    }

    #[test]
    fn capture_limit_replays_the_prefix_once_even_across_a_unicode_boundary() {
        let line = "repeated log row\n";
        let mut raw = line.repeat((CAPTURE_LIMIT - 1) / line.len());
        raw.push_str(&".".repeat(CAPTURE_LIMIT - 1 - raw.len()));
        raw.push_str("🦀\nerror: last line\n");
        let mut output = Vec::new();
        let capture = drain(
            raw.as_bytes(),
            &mut output,
            Family::Log,
            Input::Standard,
            Stream::fixture(),
        )
        .unwrap();
        let Capture::Streamed(Some(meter)) = capture else {
            panic!("expected block transfer")
        };
        assert!(output.len() < raw.len() / 10);
        assert!(output.ends_with("🦀\nerror: last line\n".as_bytes()));
        assert_eq!(meter.input, raw.chars().count() as u64);
        assert_eq!(
            meter.output,
            std::str::from_utf8(&output).unwrap().chars().count() as u64
        );
        assert!(meter.original.finish(Stream::default()).unwrap().text() == raw);
    }

    #[test]
    fn oversized_pipeline_forwards_unsplit_rows_across_the_unicode_boundary() {
        let row = "same row\n";
        let mut raw = row.repeat(CAPTURE_LIMIT.div_ceil(row.len()));
        raw.truncate(CAPTURE_LIMIT - 1);
        raw.push_str("🦀\r\nerror: last line\r\n");
        for family in [Family::Log, Family::OpsTable] {
            let mut output = Vec::new();
            let capture = drain(
                raw.as_bytes(),
                &mut output,
                family,
                Input::Pipeline,
                Stream::fixture(),
            )
            .unwrap();
            let Capture::Streamed(Some(meter)) = capture else {
                panic!("expected one streamed measurement")
            };
            assert!(output == raw.as_bytes());
            assert_eq!(meter.input, raw.chars().count() as u64);
            assert_eq!(meter.input, meter.output);
            let saved = meter.finish(Meter::default(), family).retained;
            if family == Family::OpsTable {
                assert!(saved.is_none());
            } else {
                assert!(saved.unwrap().text() == raw);
            }
        }
    }

    #[test]
    fn generic_is_opt_in_and_preserves_machine_data() {
        for (arg, compact, expected) in [
            ("test", true, true),
            ("test", false, false),
            ("--json", true, false),
            ("--format=json", true, false),
            ("--null", true, false),
        ] {
            let argv = ["tool".into(), arg.into()];
            for terminal in [true, false] {
                assert_eq!(
                    can_filter(Family::Generic, &argv, compact, terminal),
                    expected
                );
            }
        }
        for raw in [
            b"{\"items\":[]}\r\n".as_slice(),
            b"[ 1,2 ]\n",
            b"hello\0world",
            b"\xff\xfe",
        ] {
            let mut display = Vec::new();
            assert!(
                transfer(raw, &mut display, Family::Generic, false, Stream::default())
                    .unwrap()
                    .is_none()
            );
            assert_eq!(display, raw);
        }
    }

    #[test]
    fn progress_across_short_reads_keeps_filtering_and_combines_metrics() {
        let text = format!(
            "\r10%\r20%\n{}warn: important\n",
            "test mod::case ... ok\n".repeat(100)
        );
        let reader = ShortReads {
            input: text.as_bytes(),
            sizes: &[1, 2, 3, 8192],
            index: 0,
        };
        let mut display = Vec::new();
        let out = transfer(
            reader,
            &mut display,
            Family::Generic,
            true,
            Stream::default(),
        )
        .unwrap()
        .unwrap();
        let log = "another ordinary line\n".repeat(70);
        let err = transfer(
            log.as_bytes(),
            &mut display,
            Family::Generic,
            true,
            Stream::default(),
        )
        .unwrap()
        .unwrap();
        let completion = out.finish(err, Family::Generic);
        let display = String::from_utf8(display).unwrap();
        assert!(display.contains("warn: important"));
        assert!(display.contains("100 routine lines omitted"));
        assert!(display.contains("69 repeated lines omitted"));
        assert_eq!(completion.omitted_lines, 169);
        assert!(!completion.truncated);
        assert_eq!(completion.input_chars, (text.len() + log.len()) as u64);
        assert_eq!(completion.output_chars, display.len() as u64);
    }

    #[test]
    fn repeated_carriage_return_frames_do_not_overflow_the_block() {
        let raw = "\rprogress".repeat(BLOCK_BYTES / 8);
        let mut display = Vec::new();
        let result = transfer(
            raw.as_bytes(),
            &mut display,
            Family::Generic,
            true,
            Stream::default(),
        );
        assert!(result.unwrap().is_some());
        assert_eq!(display, raw.as_bytes());
    }

    struct ShortReads<'a> {
        input: &'a [u8],
        sizes: &'a [usize],
        index: usize,
    }

    impl Read for ShortReads<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.sizes[self.index % self.sizes.len()].min(buffer.len());
            self.index += 1;
            self.input.read(&mut buffer[..count])
        }
    }

    #[test]
    fn machine_prefixes_survive_short_reads_and_blank_blocks() {
        let check = |input: &str, sizes: &[usize]| {
            let mut display = Vec::new();
            let reader = ShortReads {
                input: input.as_bytes(),
                sizes,
                index: 0,
            };
            let result = transfer(reader, &mut display, Family::Log, false, Stream::fixture());
            assert!(result.unwrap().is_none(), "measured {} bytes", input.len());
            assert!(display == input.as_bytes(), "changed {} bytes", input.len());
        };
        for suffix in [
            "]",
            "null]",
            "true]",
            "false]",
            "-1.2e+3]",
            "0]",
            "\"🐳\"]",
            "[2]]",
            "{}]",
            "",
            "tr",
            "nu",
            "fa",
            "-1.0e-",
        ] {
            check(&format!(" \t\r\n[ \r\n\t{suffix}"), &[1]);
        }
        let mut split = [8192; 33];
        split[0] = 1;
        for token in ["false", "null", "true", "-2.3e-4", "0.12E+14"] {
            for cut in 1..=token.len() {
                let padding = " ".repeat(BLOCK_BYTES - cut);
                let input = format!("[{padding}{token} \r\n , \"🐳\"]\n");
                check(&input, &split);
            }
        }
        let blanks = " \t\r\n".repeat(BLOCK_BYTES / 2 + 3);
        for suffix in ["{\"task\":17}\r\n", "[\t[1,2],3]\r\n", "[ \t\r\n"] {
            check(&format!("{blanks}{suffix}"), &[2, 1, 4093, 8191]);
        }
        let digits = "3".repeat(2 * BLOCK_BYTES);
        check(&format!("[ -{digits}.0e1 ,2]"), &[8191, 3]);
    }

    #[test]
    fn bracketed_human_text_still_compacts_and_recovers() {
        for label in ["[INFO]", "[1/9]", "[2026-12-26 00:00]", "[task 5]", "[42]"] {
            let lines = format!("{label} 编译 🐳\r\n").repeat(400);
            for prefix in [String::new(), "\r\n".repeat(BLOCK_BYTES / 2 + 13)] {
                let text = format!("{prefix}{lines}");
                let reader = ShortReads {
                    input: text.as_bytes(),
                    sizes: &[1, 2, 3, 8191],
                    index: 0,
                };
                let mut display = Vec::new();
                let meter = transfer(reader, &mut display, Family::Log, false, Stream::fixture())
                    .unwrap()
                    .unwrap();
                let display = String::from_utf8(display).unwrap();
                assert!(display.starts_with(&prefix) && display.len() < text.len());
                assert_eq!(meter.input, text.chars().count() as u64);
                assert_eq!(meter.output, display.chars().count() as u64);
                let saved = meter
                    .finish(Meter::default(), Family::Log)
                    .retained
                    .unwrap();
                assert!(saved.text() == text);
            }
        }
        let padding = " ".repeat(BLOCK_BYTES + 8192 - 2);
        for header in ["[task 5]", "[1/9]", "[2026-12-26 00:00]"] {
            let text = format!("{padding}{header} 🐳\r\n{}", "again\n".repeat(500));
            let mut display = Vec::new();
            let meter = transfer(
                text.as_bytes(),
                &mut display,
                Family::Log,
                false,
                Stream::fixture(),
            )
            .unwrap()
            .unwrap();
            assert!(display == text.as_bytes());
            assert_eq!(meter.input, text.chars().count() as u64);
            assert_eq!(meter.input, meter.output);
            let completion = meter.finish(Meter::default(), Family::Log);
            assert!(completion.retained.unwrap().text() == text);
        }
    }

    #[test]
    fn an_interior_brace_line_keeps_the_original_and_meter() {
        for family in [Family::Log, Family::CargoTest] {
            for offset in [BLOCK_BYTES - 1, BLOCK_BYTES, BLOCK_BYTES + 1] {
                let row = "test cases::ordinary ... ok\r\n";
                let mut prefix = row.repeat((offset - 2) / row.len());
                prefix.push_str(&".".repeat(offset - prefix.len() - 2));
                prefix.push_str("\r\n");
                for size in [15, BLOCK_BYTES + 23] {
                    let tail = format!(
                        "{{worker 17}} 🦀 {}\r\nerror: late 位置\n",
                        "x".repeat(size)
                    );
                    let input = format!("{prefix}{tail}");
                    let mut display = Vec::new();
                    let measured = transfer(
                        input.as_bytes(),
                        &mut display,
                        family,
                        false,
                        Stream::fixture(),
                    )
                    .unwrap()
                    .unwrap();
                    let display = String::from_utf8(display).unwrap();
                    assert!(display.ends_with(&tail));
                    assert_eq!(measured.input, input.chars().count() as u64);
                    assert_eq!(measured.output, display.chars().count() as u64);
                    let completion = measured.finish(Meter::default(), family);
                    assert_eq!(completion.retained.unwrap().text(), input);
                }
            }
        }
    }

    #[test]
    fn raw_forwarding_still_rejects_invalid_unsupported_or_initial_machine_data() {
        for machine in ["{\"result\":1}\n", "[{\"value\":true}]\n", "{ambiguous}\n"] {
            let input = machine.repeat(BLOCK_BYTES / machine.len() + 2);
            let mut display = Vec::new();
            let result = transfer(
                input.as_bytes(),
                &mut display,
                Family::Log,
                false,
                Stream::fixture(),
            );
            assert!(result.unwrap().is_none());
            assert_eq!(display, input.as_bytes());
        }
        let prefix = "ok\n".repeat(BLOCK_BYTES / 4) + &".".repeat(BLOCK_BYTES / 4 - 1) + "\n";
        assert_eq!(prefix.len(), BLOCK_BYTES);
        for bad in [&b"\xff"[..], b"\0", b"\x1b[2J", b"\x07", b"\x1b["] {
            let mut input = prefix.as_bytes().to_vec();
            let mut tail = b"{worker 17} ".to_vec();
            tail.extend(vec![b'x'; BLOCK_BYTES + 12000]);
            tail.extend_from_slice(bad);
            input.extend_from_slice(&tail);
            let mut display = Vec::new();
            let result = transfer(
                input.as_slice(),
                &mut display,
                Family::Log,
                false,
                Stream::fixture(),
            );
            assert!(result.unwrap().is_none());
            assert!(display.ends_with(&tail));
        }
    }

    #[test]
    fn one_completion_counts_actual_characters_and_retains_only_original_text() {
        let family = Family::CargoTest;
        let stdout = "test cases::中文 ... ok\r\n".repeat(100);
        let stderr = "warning: 警告 🦀\r\n";
        let mut displayed = Vec::new();
        let out = transfer(
            stdout.as_bytes(),
            &mut displayed,
            family,
            false,
            Stream::fixture(),
        )
        .unwrap()
        .unwrap();
        let err = transfer(
            stderr.as_bytes(),
            &mut displayed,
            family,
            false,
            Stream::fixture(),
        )
        .unwrap()
        .unwrap();
        let completion = out.finish(err, family);
        assert_eq!(completion.family, "cargo-test");
        assert_eq!(
            completion.retained.unwrap().text(),
            format!("{stdout}{stderr}")
        );
        assert_eq!(
            completion.input_chars,
            (stdout.chars().count() + stderr.chars().count()) as u64
        );
        assert_eq!(
            completion.output_chars,
            String::from_utf8(displayed).unwrap().chars().count() as u64
        );
        assert!(completion.output_chars < completion.input_chars);
    }

    #[test]
    fn oversized_text_has_one_complete_streamed_record() {
        let family = Family::Log;
        let original = "🦀 heartbeat\n".repeat(100_000);
        let mut display = Vec::new();
        let meter = transfer(
            original.as_bytes(),
            &mut display,
            family,
            false,
            Stream::fixture(),
        )
        .unwrap()
        .unwrap();
        let completion = meter.finish(Meter::default(), family);
        assert_eq!(completion.retained.unwrap().text(), original);
        assert_eq!(completion.input_chars, original.chars().count() as u64);
        assert_eq!(
            completion.output_chars,
            String::from_utf8(display).unwrap().chars().count() as u64
        );
    }

    #[test]
    fn unsupported_test_options_cannot_fall_back_to_generic_compaction() {
        for command in [
            "node --test-reporter=./custom.mjs --test",
            "node --test --test-reporter ./custom.mjs",
            "node --test-reporter ./custom.mjs script.mjs",
            "node --test script.js --test-reporter spec",
            "node --test-reporter junit --test",
            "node --test --test-reporter",
            "node --test --test-reporter=",
            "node --test-reporter spec --test --test-reporter=spec",
            "node --test-reporter-destination=stdout --test",
            "node --test --test-reporter tap --test-reporter-destination out",
            "node --test --test-shard 0/2",
            "node --test --test-shard=3/2",
            "node --test --test-shard=1/0",
            "node --test --test-shard=1/2/3",
            "node --test --test-shard=+1/2",
            "node --test --test-timeout",
            "node --test --test-timeout -1",
            "node --test --test-timeout=2147483648",
            "node --test-timeout=abc --test",
            "node --test --test-concurrency 0",
            "node --test --unknown",
            "pytest --tb unknown",
            "pytest --color yes",
            "pytest --durations=-1",
            "cargo test --color always",
            "cargo test --format pretty",
            "cargo test -- --format terse",
        ] {
            let argv: Vec<_> = command.split_whitespace().map(OsString::from).collect();
            let family = Family::from_argv(&argv);
            assert!(!can_filter(family, &argv, true, false), "{command}");
            assert_eq!(Family::for_gate(command), Family::Generic, "{command}");
        }
        for command in [
            "node app.js --test",
            "node app.js --test-reporter=./custom.mjs",
            "node --test_reporter=./custom.mjs app.js",
            "node -- app.js --test --test-reporter spec",
            "node -r setup.js app.js --test",
            "node --test-reporter spec app.js --test",
            "node --test-only app.js --test",
        ] {
            let argv: Vec<_> = command.split_whitespace().map(OsString::from).collect();
            let family = Family::from_argv(&argv);
            assert_eq!(family, Family::Generic, "{command}");
            assert!(!can_filter(family, &argv, true, false), "{command}");
        }
        let argv = ["node", "app.js", "x --test hello"].map(OsString::from);
        assert_eq!(Family::from_argv(&argv), Family::Generic);
        assert!(!can_filter(Family::Generic, &argv, true, false));
        let argv = [
            "node",
            "--test-reporter",
            "tap",
            "--test",
            "/tmp/my file.js",
        ]
        .map(OsString::from);
        assert_eq!(Family::from_argv(&argv), Family::NodeTest);
        assert!(can_filter(Family::NodeTest, &argv, true, false));
    }

    #[cfg(windows)]
    #[test]
    fn resolved_node_exe_case_preserves_reporter_recognition() {
        for reporter in ["spec", "tap", "./custom.mjs"] {
            let argv = [
                r"C:\Program Files\nodejs\NODE.EXE",
                "--test-reporter",
                reporter,
                "--test",
            ]
            .map(OsString::from);
            let family = Family::from_argv(&argv);
            assert_eq!(
                can_filter(family, &argv, true, false),
                reporter != "./custom.mjs"
            );
        }
    }

    #[test]
    fn terminal_prompts_and_machine_options_are_not_filtered() {
        let raw = format!("{}Password: ", "test case ... ok\n".repeat(40));
        let mut display = Vec::new();
        assert!(
            transfer(
                raw.as_bytes(),
                &mut display,
                Family::CargoTest,
                true,
                Stream::default()
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(display, raw.into_bytes());
        for command in [
            "node --test --watch",
            "node --test --test-reporter=json",
            "pytest --pdb",
            "git status --porcelain=v2",
            "git diff --binary",
            "git log --pretty=format:%H",
            "cargo test --message-format=json",
            "cargo test -- --format=json",
            "rg -0 path",
            "rg --json path",
            "keel run -- cargo test",
            "cargo test && cargo build",
        ] {
            assert_eq!(Family::for_gate(command), Family::Generic, "{command}");
        }
        for (command, family) in [
            ("cargo clippy --all-targets -- -D warnings", "cargo-build"),
            ("cargo check --locked", "cargo-build"),
            ("cargo build", "cargo-build"),
            ("cargo test --locked", "cargo-test"),
            ("node --test npm/test.mjs", "node-test"),
            ("python -m pytest -v", "pytest"),
            ("git status", "git-status"),
            ("git --no-pager log", "git-log"),
            ("git diff --cached", "git-diff"),
            ("rg -n text src", "rg"),
        ] {
            assert_eq!(Family::for_gate(command).id(), family);
        }
    }
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod stream_tests;
