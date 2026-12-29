use crate::paths::{check_write, write_bytes};
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::HashSet, fs, ops::Range, path::Path};

const PROJECT_ENTRY: &str = r#"<!-- KEEL:START -->
@keel.md
If not expanded, read `keel.md` beside this file before repository work. Use `keel_code_search` first for code discovery with the absolute `root` when available and permitted.
<!-- KEEL:END -->"#;
const SHARED_ENTRY: &str = r#"<!-- KEEL:START -->
Global Keel: read only your host's user guide, never relative to a repository or worktree.
Codex (including Orca): `~/.codex/keel.md` or `$CODEX_HOME/keel.md` if set.
Claude Code: `~/.claude/keel.md` or `$CLAUDE_CONFIG_DIR/keel.md` if set.
Antigravity: `~/.gemini/keel.md`.
Use `keel_code_search` first for code discovery with the absolute `root` when available and permitted.
<!-- KEEL:END -->"#;
const PROJECT: &str = r#"<!-- KEEL:START -->
# Keel Engineering Context

Start unfamiliar sessions with `keel_context` (`keel context`). Pass the absolute target repository as `root` (CLI `-C`), especially on shared hosts. Recheck the root after switching repositories or resuming from a summary.

## Code discovery: Keel first

When remote semantic context is configured and permitted, **call `keel_code_search` (`keel code search`) first** for intent, architecture, cross-file flows or unfamiliar code. Do not start with `rg`, `grep`, globs or bulk file reads. If the MCP tool is missing, use the CLI.

- **Find behavior:** put the question in `query` (required). Example: `{"root":"/repo","query":"Where are failed jobs retried?","paths":["src/**"]}` or `keel -C /repo code search "Where are failed jobs retried?" --path "src/**"`.
- **Locate a known symbol:** `{"root":"/repo","query":"retryJob","lexical":true,"noSync":true}` or `keel -C /repo code search retryJob --lexical --no-sync`. `lexical` selects keyword search; `noSync` skips the usual pre-query sync. The query still goes to the server.
- **Narrow results:** `paths` (repeat `--path`) filters hits by repo-relative globs, not what gets synced. `limit` (`--limit`, default 8) caps hits; `maxChars` (`--max-chars`) bounds response size. For cross-repo search use `includeLinked: true` (`--linked`) or `repos: ["api"]` (`--repo api`, repeatable).
- **Verify locally:** inspect the returned paths, symbols and line ranges; pass these to any delegated agent. Use `rg` directly only for exact literals, regexes or non-code configuration. After discovery, use targeted reads and `rg` to inspect context and enumerate call sites.
- **Handle gaps:** always search during `freshness: "indexing"`; use valid hits immediately. Never poll or wait for `ready`. Check `keel_code_status` (`keel code status`) only to diagnose gaps. If remote search is disabled, disallowed, unreachable or incomplete, state the reason and supplement with targeted local search. An empty result is not proof of absence.

## Engineering workflow

Before non-trivial edits, use `keel rules match --body <paths...>` or `keel rules show <id>` for the full constraints. Record multi-step contracts with `keel task create` and retrieve past decisions with `keel mem search`.
For multi-repo work, use `.keel/config.yaml` `repos` or repeat `--repo`; use `--linked`, `--scope linked`, or `keel verify --task <id>` as appropriate. Keep one task spec.
Run `keel verify` before finishing. Check coverage and gaps separately from pass/fail; `--staged` selects paths, not an isolated snapshot. After fixing a non-obvious cause, prefer a verification gate; otherwise record a scoped rule with `keel rules add`. Keel does not prescribe how your agent schedules work.

When unsure, check code, Keel context and memory first. Use `keel-align` to ask only about unresolved choices and recommend defaults. Lead with your judgment in the user's language. Challenge faulty premises. Skip pleasantries and templates. Diagram complex flows, architectures or tradeoffs (terminal ASCII, document Mermaid). Report verification evidence, gaps and risks plainly.
<!-- KEEL:END -->"#;
const GLOBAL: &str = r#"<!-- KEEL:START -->
# Keel user guidance

Start unfamiliar repositories with `keel_context`. Use `keel_code_search` first for intent or cross-file discovery when permitted. Provide the absolute repository root; exact symbols use `lexical: true, noSync: true` (still remote). Use valid hits while indexing; verify locally and supplement gaps. Match rules before edits and run `keel verify` before finishing.

Use the installed Compact hook for supported single commands. Never double-wrap, rewrite compound commands or change permissions. For a manual human view use `keel run --compact -- <command> [args...]`. Preserve exact, piped, interactive and machine-readable output. Recover originals with `keel output list` and `keel output show <id> --full`.

Local plaintext transcripts can contain secrets. Use `KEEL_COMPACT_STORAGE=off` before sensitive work. Only aggregates are reported to configured trusted services; `KEEL_COMPACT_AUTO_SYNC=off` disables scheduling.
<!-- KEEL:END -->"#;
const INDEX: &str = include_str!("../.keel/rules/index.md");
const SKILLS: &[(&str, &str)] = &[
    (
        "keel-align",
        include_str!("../.agents/skills/keel-align/SKILL.md"),
    ),
    (
        "keel-plan",
        include_str!("../.agents/skills/keel-plan/SKILL.md"),
    ),
    (
        "keel-verify",
        include_str!("../.agents/skills/keel-verify/SKILL.md"),
    ),
    (
        "keel-distill",
        include_str!("../.agents/skills/keel-distill/SKILL.md"),
    ),
    (
        "keel-mem",
        include_str!("../.agents/skills/keel-mem/SKILL.md"),
    ),
    (
        "keel-migrate",
        include_str!("../.agents/skills/keel-migrate/SKILL.md"),
    ),
];

pub(crate) fn blocks(text: &str, label: &str, file: &str) -> Result<Vec<Range<usize>>> {
    let prefix = Regex::new(&format!(r"(?i-u)<!--\s*{}\s*:", regex::escape(label)))?;
    let start = format!("<!-- {label}:START -->");
    let end = format!("<!-- {label}:END -->");
    let mut open = None;
    let mut ranges = Vec::new();
    for token in prefix.find_iter(text) {
        let at = token.start();
        if text[at..].starts_with(&start)
            && open.is_none()
            && (label != "KEEL" || ranges.is_empty())
        {
            open = Some(at);
        } else if text[at..].starts_with(&end)
            && let Some(from) = open.take()
        {
            ranges.push(from..at + end.len());
        } else {
            bail!("Malformed {label} markers in {file}");
        }
    }
    ensure!(open.is_none(), "Unpaired {label} markers in {file}");
    Ok(ranges)
}

pub(crate) fn strip(text: &str, label: &str, file: &str) -> Result<Option<String>> {
    let ranges = blocks(text, label, file)?;
    if ranges.is_empty() {
        return Ok(None);
    }
    check_overlap(text, label, file, &ranges)?;
    let mut result = text.to_owned();
    for range in ranges.into_iter().rev() {
        let after = &result[range.end..];
        let newline = if after.starts_with("\r\n") {
            2
        } else {
            usize::from(after.starts_with('\n'))
        };
        result.replace_range(range.start..range.end + newline, "");
    }
    Ok(Some(result))
}

fn check_overlap(text: &str, label: &str, file: &str, ranges: &[Range<usize>]) -> Result<()> {
    let other = if label == "KEEL" { "TRELLIS" } else { "KEEL" };
    for between in blocks(text, other, file)? {
        ensure!(
            !ranges
                .iter()
                .any(|range| range.start < between.end && between.start < range.end),
            "Overlapping {label} and {other} markers in {file}"
        );
    }
    Ok(())
}

pub(crate) fn managed_range(
    text: &str,
    file: &str,
    optional: bool,
) -> Result<Option<Range<usize>>> {
    let mut ranges = blocks(text, "KEEL", file)?;
    if !optional || !ranges.is_empty() {
        check_overlap(text, "KEEL", file, &ranges)?;
    }
    Ok(ranges.pop())
}

fn guidance(text: &str, range: Option<Range<usize>>, template: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let block = template
        .trim_end()
        .replace("\r\n", "\n")
        .replace('\n', newline);
    let mut result = text.to_owned();
    if let Some(range) = range {
        result.replace_range(range, &block);
    } else {
        if !text.trim_start_matches('\u{feff}').is_empty() {
            if !text.ends_with('\n') {
                result.push_str(newline);
            }
            result.push_str(newline);
        }
        result.push_str(&block);
        result.push_str(newline);
    }
    result
}

#[derive(Serialize)]
pub(crate) struct SuggestedGate {
    name: String,
    command: String,
}

pub(crate) fn detect(root: &Path) -> Result<Vec<SuggestedGate>> {
    let mut gates = Vec::new();
    let mut names = HashSet::new();
    let mut add = |platform: &str, name: &str, command: String| {
        let name = if names.insert(name.to_owned()) {
            name.to_owned()
        } else {
            format!("{platform}-{name}")
        };
        gates.push(SuggestedGate { name, command });
    };
    if root.join("package.json").is_file() {
        let data: Value = serde_json::from_slice(&fs::read(root.join("package.json"))?)
            .context("Invalid package.json")?;
        let runner = [
            ("pnpm-lock.yaml", "pnpm"),
            ("yarn.lock", "yarn"),
            ("bun.lock", "bun run"),
            ("bun.lockb", "bun run"),
        ]
        .into_iter()
        .find(|(lock, _)| root.join(lock).is_file())
        .map_or("npm run", |(_, cmd)| cmd);
        for name in ["typecheck", "lint", "build", "test"] {
            if data["scripts"][name]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
            {
                add("node", name, format!("{runner} {name}"));
            }
        }
    }
    for (manifest, platform, commands) in [
        (
            "Cargo.toml",
            "cargo",
            &[("check", "cargo check"), ("test", "cargo test")][..],
        ),
        (
            "go.mod",
            "go",
            &[("vet", "go vet ./..."), ("test", "go test ./...")],
        ),
        ("pyproject.toml", "python", &[("test", "pytest")]),
    ] {
        if root.join(manifest).is_file() {
            for &(name, command) in commands {
                add(platform, name, command.to_owned());
            }
        }
    }
    Ok(gates)
}

pub(crate) enum Setup {
    Init {
        force: bool,
        reset: bool,
        detect: bool,
        claude: bool,
    },
    Update {
        dry_run: bool,
    },
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    dry_run: bool,
    created: Vec<String>,
    updated: Vec<String>,
    skipped: Vec<String>,
    detected_gates: Vec<SuggestedGate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    magpie_instructions: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    magpie_host_instructions: Option<String>,
}

pub(crate) const GUIDE: &str = "keel.md";
type Target = (String, String, bool);

fn guide(root: &Path, template: &str) -> Result<Target> {
    let path = root.join(GUIDE);
    check_write(root, &path)?;
    let existing = path.try_exists()?;
    let text = if existing {
        ensure!(path.is_file(), "Expected a regular file: {GUIDE}");
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let range = managed_range(&text, GUIDE, false)?;
    ensure!(
        !existing || range.is_some(),
        "Refusing to overwrite unmanaged {GUIDE}"
    );
    Ok((GUIDE.to_owned(), guidance(&text, range, template), true))
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum GuidanceHost {
    Codex,
    Claude,
    Antigravity,
}

pub(crate) fn global(
    home: &Path,
    host: GuidanceHost,
    dry_run: bool,
) -> Result<(std::path::PathBuf, Report)> {
    let (folder, variable, file) = match host {
        GuidanceHost::Codex => (".codex", Some("CODEX_HOME"), "AGENTS.md"),
        GuidanceHost::Claude => (".claude", Some("CLAUDE_CONFIG_DIR"), "CLAUDE.md"),
        GuidanceHost::Antigravity => (".gemini", None, "GEMINI.md"),
    };
    let default = home.join(folder);
    let directory = variable
        .and_then(std::env::var_os)
        .map_or_else(|| default.clone(), Into::into);
    ensure!(
        directory.is_absolute()
            && directory.parent().is_some()
            && !directory
                .components()
                .any(|part| part == std::path::Component::ParentDir),
        "Expected an absolute host configuration directory"
    );
    crate::context_client::settings::no_links(&directory)?;
    let reference = match variable {
        Some(name) if directory != default => format!("Read `${name}/{GUIDE}`"),
        _ => format!("@~/{folder}/{GUIDE}\nIf not expanded, read `~/{folder}/{GUIDE}`"),
    };
    let entry = format!(
        "<!-- KEEL:START -->\n{reference} as your global Keel guide, never relative to the project or worktree. Use `keel_code_search` first for code discovery with the absolute `root` when available and permitted.\n<!-- KEEL:END -->"
    );
    let mut report = Report {
        dry_run,
        ..Default::default()
    };
    let mut targets = vec![guide(&directory, GLOBAL)?];
    let text = crate::hosts::read(&directory.join(file))?.unwrap_or_default();
    if text.contains("<!-- magpie:begin") || text.contains("<!-- magpie:end") {
        report.skipped.push(file.to_owned());
        report.magpie_instructions = Some(SHARED_ENTRY);
        report.magpie_host_instructions = Some(entry);
    } else {
        let range = managed_range(&text, file, false)?;
        targets.push((file.to_owned(), guidance(&text, range, &entry), true));
    }
    let report = apply_targets(&directory, targets, report)?;
    Ok((directory, report))
}

pub(crate) fn setup(root: &Path, mode: Setup, no_skills: bool) -> Result<Report> {
    let (force, dry_run) = match mode {
        Setup::Init { force, .. } => (force, false),
        Setup::Update { dry_run } => {
            ensure!(
                root.join(".keel/config.yaml").is_file(),
                "Repository is not initialized; run `keel init` first"
            );
            (true, dry_run)
        }
    };
    let mut report = Report {
        dry_run,
        ..Default::default()
    };
    let mut targets = vec![guide(root, PROJECT)?];
    let new_claude = matches!(mode, Setup::Init { claude: true, .. });
    for file in ["AGENTS.md", "CLAUDE.md"] {
        let path = root.join(file);
        // Reject links before checking or reading either guidance file.
        check_write(root, &path)?;
        let exists = path.try_exists()?;
        if file == "CLAUDE.md" && !new_claude && !path.is_file() {
            continue;
        }
        let text = if exists {
            fs::read_to_string(&path).with_context(|| format!("Cannot read {file}"))?
        } else {
            String::new()
        };
        let add_block = file == "AGENTS.md" || matches!(mode, Setup::Init { .. });
        let range = managed_range(&text, file, !add_block)?;
        if add_block || range.is_some() {
            targets.push((file.to_owned(), guidance(&text, range, PROJECT_ENTRY), true));
        }
    }
    if let Setup::Init {
        reset,
        detect: auto,
        ..
    } = mode
    {
        if auto && (reset || !root.join(".keel/config.yaml").try_exists()?) {
            report.detected_gates = detect(root)?;
        }
        let config = json!({"version":1,"verify":{"jobs":"auto","gates":report.detected_gates},"memory":{"sources":[]}});
        targets.push((
            ".keel/config.yaml".into(),
            format!(
                "# verify.jobs: auto uses the available CPUs; use 1 for serial gates.\n{}",
                yaml_serde::to_string(&config)?
            ),
            reset,
        ));
        targets.push((".keel/tasks/.gitkeep".into(), String::new(), false));
    }
    targets.push((".keel/rules/index.md".into(), INDEX.into(), force));
    if !no_skills {
        for (name, skill) in SKILLS {
            targets.push((
                format!(".agents/skills/{name}/SKILL.md"),
                (*skill).to_owned(),
                force,
            ));
        }
    }
    apply_targets(root, targets, report)
}

fn apply_targets(root: &Path, targets: Vec<Target>, mut report: Report) -> Result<Report> {
    let mut writes = Vec::new();
    for (file, content, overwrite) in targets {
        let path = root.join(&file);
        check_write(root, &path)?;
        let exists = path.try_exists()?;
        ensure!(!exists || path.is_file(), "Expected a regular file: {file}");
        if exists
            && file == ".keel/rules/index.md"
            && overwrite
            && fs::read_to_string(&path)?.trim_start().starts_with("---")
        {
            report.skipped.push(file);
            continue;
        }
        if exists && (!overwrite || fs::read(&path)? == content.as_bytes()) {
            report.skipped.push(file);
            continue;
        }
        if exists {
            report.updated.push(file);
        } else {
            report.created.push(file);
        }
        writes.push((path, content, exists));
    }
    if !report.dry_run {
        for (path, content, replace) in writes {
            write_bytes(&path, content.as_bytes(), replace)?;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_managed_guidance_matches_the_template() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for file in ["AGENTS.md", "CLAUDE.md"] {
            let path = root.join(file);
            if file == "CLAUDE.md" && !path.exists() { continue; }
            let text = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
            if let Some(range) = managed_range(&text, file, file == "CLAUDE.md").unwrap() {
                assert_eq!(&text[range], PROJECT_ENTRY, "{file}");
            } else {
                assert_eq!(file, "CLAUDE.md");
            }
        }
        assert!(PROJECT_ENTRY.lines().any(|line| line == "@keel.md"));
        let text = fs::read_to_string(root.join(GUIDE))
            .unwrap()
            .replace("\r\n", "\n");
        let range = managed_range(&text, GUIDE, false).unwrap().unwrap();
        assert_eq!(&text[range], PROJECT);
        assert!(PROJECT.contains("When remote semantic context is configured"));
        for instruction in [
            "`keel_code_search` (`keel code search`) first",
            "Do not start with `rg`",
            "keel -C /repo code search",
            r#""lexical":true,"noSync":true"#,
            "--lexical --no-sync",
            "`keel_code_status` (`keel code status`)",
        ] {
            assert!(
                PROJECT.contains(instruction),
                "Missing guidance: {instruction}"
            );
        }
    }

    #[test]
    fn claude_block_replacement_preserves_surrounding_bytes_and_newlines() {
        for nl in ["\n", "\r\n"] {
            let before =
                format!("\u{feff}Team{nl}<!-- KEEL:START -->{nl}old{nl}<!-- KEEL:END -->{nl}Tail");
            let after = guidance(
                &before,
                managed_range(&before, "CLAUDE.md", true).unwrap(),
                PROJECT_ENTRY,
            );
            let block = PROJECT_ENTRY.replace('\n', nl);
            assert_eq!(after, format!("\u{feff}Team{nl}{block}{nl}Tail"));
            assert_eq!(
                strip(&after, "KEEL", "CLAUDE.md").unwrap().unwrap(),
                format!("\u{feff}Team{nl}Tail")
            );
        }
        assert_eq!(
            strip(PROJECT_ENTRY, "KEEL", "CLAUDE.md").unwrap(),
            Some(String::new())
        );
    }

    #[test]
    fn optional_claude_markers_are_checked_only_when_present() {
        assert!(
            managed_range("<!-- TRELLIS:START -->", "CLAUDE.md", true)
                .unwrap()
                .is_none()
        );
        for (text, error) in [
            ("<!-- KEEL:START -->", "Unpaired"),
            ("<!-- KEEL:STOP -->", "Malformed"),
            (
                "<!-- KEEL:START --><!-- TRELLIS:START --><!-- KEEL:END --><!-- TRELLIS:END -->",
                "Overlapping",
            ),
        ] {
            let err = managed_range(text, "CLAUDE.md", true)
                .unwrap_err()
                .to_string();
            assert!(err.contains(error) && err.contains("CLAUDE.md"), "{err}");
        }
    }
}
