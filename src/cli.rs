use crate::{
    ablate,
    compact::{self, RewriteOutcome, config::CompactConfig},
    config::Jobs,
    context, context_client, doctor, git, hook, init, linked, mcp, mem, migrate, paths, rules,
    snapshot::{self, Operation},
    tasks, verify,
};
use anyhow::{Result, bail, ensure};
use clap::{Args, Parser, Subcommand, error::ErrorKind};
use serde::Serialize;
use std::{
    env,
    io::{self, BufReader, BufWriter, IsTerminal, Read, Write},
    path::PathBuf,
};

const COMPACT_STORAGE_HELP: &str = "Compact saves complete eligible output locally as plain text by default, including secrets. \
Recognized operations tables and service logs keep counts only unless KEEL_COMPACT_STORAGE=full. \
Files use ordinary OS permissions. Large logs can fill the disk. \
Set KEEL_COMPACT_STORAGE=counts to record only measurements or KEEL_COMPACT_STORAGE=off to disable storage. \
Trusted user-configured servers automatically receive aggregate counters, never transcripts. \
Set KEEL_COMPACT_AUTO_SYNC=off to disable background reporting. Use `keel gain --sync` for manual sync.";

#[derive(Parser)]
#[command(
    version,
    about = "Repository rules, task contracts, memory and verification",
    disable_help_subcommand = true
)]
struct Cli {
    #[arg(
        short = 'C',
        long,
        global = true,
        value_name = "PATH",
        help = "Target repository or a directory inside it"
    )]
    root: Option<PathBuf>,
    #[arg(long, global = true, help = "Print machine-readable JSON")]
    json: bool,
    #[arg(skip)]
    resolved: Option<paths::RootSelection>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Run literal argv once; keep redirected or unsupported output unchanged", after_help = COMPACT_STORAGE_HELP)]
    Run {
        #[arg(
            long,
            conflicts_with = "compact",
            help = "Inherit all streams without filtering"
        )]
        full: bool,
        #[arg(
            long,
            help = "Also reduce recognized human text when output is redirected"
        )]
        compact: bool,
        #[arg(last = true, required = true, num_args = 1.., value_name = "COMMAND")]
        argv: Vec<std::ffi::OsString>,
    },
    #[command(about = "Propose a shell rewrite offline without executing it")]
    Rewrite {
        #[arg(
            long,
            conflicts_with = "command",
            help = "Read up to 64 KiB from stdin"
        )]
        stdin: bool,
        #[arg(
            trailing_var_arg = true,
            required_unless_present = "stdin",
            value_name = "COMMAND"
        )]
        command: Vec<String>,
    },
    #[command(about = "Reduce stdin or configure Compact hooks", after_help = COMPACT_STORAGE_HELP, subcommand_negates_reqs = true, args_conflicts_with_subcommands = true)]
    Compact {
        #[command(subcommand)]
        command: Option<Compact>,
        #[arg(
            long,
            required = true,
            help = "cargo-test, cargo-build, git-status, git-diff, git-log, pytest, node-test, rg, json, log or generic"
        )]
        format: Option<String>,
    },
    #[command(about = "Initialize Keel without replacing user configuration")]
    Init {
        #[arg(short, long)]
        force: bool,
        #[arg(long)]
        reset_config: bool,
        #[arg(long)]
        no_skills: bool,
        #[arg(long)]
        no_detect: bool,
        #[arg(
            long,
            help = "Create CLAUDE.md with Keel guidance if it does not exist"
        )]
        claude: bool,
    },
    #[command(about = "Refresh managed templates, leaving config, tasks and rules alone")]
    Update {
        #[arg(long)]
        dry_run: bool,
        #[arg(long, conflicts_with = "global")]
        no_skills: bool,
        #[arg(
            long,
            requires = "host",
            conflicts_with = "root",
            help = "Update only the selected host's user guidance"
        )]
        global: bool,
        #[arg(long, value_enum, requires = "global")]
        host: Option<init::GuidanceHost>,
    },
    #[command(about = "Check configuration, managed files, git and rule health")]
    Doctor {
        #[arg(long, help = "Inspect user integrations instead of repository health")]
        global: bool,
        #[arg(long, requires = "global", help = "Check configured local Magpie routes and managed Desktop stdio")]
        probe: bool,
    },
    #[command(subcommand, about = "Manage local Claude Desktop MCP for Chat and Cowork")]
    Desktop(Desktop),
    #[command(
        subcommand,
        about = "Manage optional reminders and separately enabled shell compaction"
    )]
    Hook(Hook),
    #[command(subcommand, about = "List, match, author and check engineering rules")]
    Rules(Rules),
    #[command(subcommand, about = "Create and maintain task contracts")]
    Task(Task),
    #[command(about = "Run deterministic verification gates", after_help = COMPACT_STORAGE_HELP)]
    Verify {
        #[arg(
            long,
            group = "output_mode",
            help = "Reduce gate output while reading both streams"
        )]
        compact: bool,
        #[arg(
            long,
            group = "output_mode",
            help = "Show uncompressed output up to each gate's configured tail limit"
        )]
        full: bool,
        #[arg(
            long,
            group = "output_mode",
            help = "Suppress routine success output, keeping evidence and all gate results"
        )]
        failures_only: bool,
        #[arg(long, help = "Explain which gates would run without executing them")]
        plan: bool,
        #[arg(
            long,
            requires = "task",
            conflicts_with = "plan",
            help = "Save a compact task verification record"
        )]
        record: bool,
        #[arg(short='g',long="gate",num_args=1..)]
        gates: Vec<String>,
        #[command(flatten)]
        selection: Selection,
        #[arg(long)]
        fail_fast: bool,
        #[arg(short = 'j', long, value_name = "N|auto")]
        jobs: Option<Jobs>,
        #[command(flatten)]
        linked: LinkedArgs,
        #[arg(long, value_name = "ID")]
        task: Option<String>,
    },
    #[command(about = "Read useful starting context without writing files")]
    Context {
        #[arg(long, num_args = 1.., help = "Include planned paths without counting them as Git changes")]
        paths: Vec<String>,
        #[arg(
            long,
            value_name = "ID",
            help = "Include task questions, acceptance criteria and handoff"
        )]
        task: Option<String>,
        #[command(flatten)]
        selection: Selection,
        #[command(flatten)]
        linked: LinkedArgs,
        #[arg(long)]
        no_body: bool,
        #[arg(long, default_value_t = 5)]
        sessions: usize,
        #[arg(long, default_value_t = 5)]
        hotspots: usize,
    },
    #[command(about = "Rank existing files by recent Git bug-fix activity")]
    Hotspots {
        #[arg(long,default_value_t=100,value_parser=positive)]
        commits: usize,
        #[arg(long,default_value_t=10,value_parser=positive)]
        limit: usize,
    },
    #[command(subcommand, about = "Read local project and session memory")]
    Mem(Memory),
    #[command(subcommand, about = "Search opt-in remote code context")]
    Code(Code),
    #[command(subcommand, about = "Synchronize opt-in remote context")]
    Index(Index),
    #[command(subcommand, about = "Recover local plain-text Compact output without rerunning", after_help = COMPACT_STORAGE_HELP)]
    Output(Output),
    #[command(hide = true, name = "__compact-report")]
    CompactReport { ticket: String },
    #[command(about = "Summarize local Compact usage or sync this workspace", after_help = COMPACT_STORAGE_HELP)]
    Gain {
        #[arg(long, help = "Include UTC daily summaries")]
        daily: bool,
        #[arg(long, help = "Restrict to the selected repository")]
        project: bool,
        #[arg(long, help = "Send pending aggregates for this registered workspace only")]
        sync: bool,
        #[arg(long, requires = "sync", help = "Preview scope and counters without sending")]
        dry_run: bool,
    },
    #[command(
        subcommand,
        about = "Inspect and safely retire conflicting workflow files"
    )]
    Migrate(Migration),
    #[command(about = "Back up and remove Keel surfaces, or inspect the snapshot")]
    Ablate {
        #[command(subcommand)]
        command: Option<Ablate>,
        #[command(flatten)]
        backup: Backup,
    },
    #[command(about = "Restore a verified ablation snapshot")]
    Restore(Recovery),
    #[command(about = "Serve 17 tools over JSON-RPC stdio")]
    Mcp {
        #[arg(long, help = "Reject tool roots outside the startup directory")]
        lock_root: bool,
        #[arg(long, value_parser=["project","linked","all"], help="Maximum transcript scope (default: project with --lock-root, all otherwise)")]
        memory_scope: Option<String>,
    },
}

#[derive(Args)]
struct LinkedArgs {
    #[arg(long, help = "Include directly configured repositories")]
    linked: bool,
    #[arg(
        long = "repo",
        value_name = "NAME|PATH",
        help = "Add a repository by configured name or path; repeatable"
    )]
    repos: Vec<String>,
}

#[derive(Subcommand)]
enum Output {
    #[command(about = "List retained IDs for this repository, newest first, without reading output")]
    List,
    #[command(about = "Read a retained plain-text transcript for this repository", after_help = COMPACT_STORAGE_HELP)]
    Show {
        id: String,
        #[arg(long, group = "selection", help = "Show all retained text")]
        full: bool,
        #[arg(
            long,
            group = "selection",
            value_name = "A:B",
            help = "Show inclusive lines, numbered from 1"
        )]
        lines: Option<String>,
        #[arg(
            long,
            group = "selection",
            value_name = "PATH",
            help = "Select records for an exact repository-relative path"
        )]
        file: Option<String>,
        #[arg(
            long = "match",
            group = "selection",
            value_name = "LITERAL",
            help = "Select lines containing this case-sensitive literal"
        )]
        literal: Option<String>,
        #[arg(
            long,
            group = "selection",
            help = "Select errors and adjacent stack frames"
        )]
        errors: bool,
    },
}

#[derive(Subcommand)]
enum Code {
    #[command(about = "Search code during indexing, merging local edits (Auto: up to 50s)")]
    Search {
        query: String,
        #[arg(long, default_value_t = 8)]
        limit: usize,
        #[arg(long)]
        max_chars: Option<usize>,
        #[command(flatten)]
        linked: LinkedArgs,
        #[arg(long = "path")]
        paths: Vec<String>,
        #[arg(long, help = "Skip model planning and reranking (up to 8s)")]
        lexical: bool,
        #[arg(
            long,
            conflicts_with = "lexical",
            help = "Allow longer model planning and reranking (up to 120s)"
        )]
        deep: bool,
        #[arg(long, help = "Query the cached snapshot without synchronizing first")]
        no_sync: bool,
    },
    Status,
}

#[derive(Subcommand)]
enum Index {
    Prune {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        all_missing: bool,
    },
    Sync {
        #[arg(long, conflicts_with = "code_only")]
        mem_only: bool,
        #[arg(long)]
        code_only: bool,
    },
    Watch,
}
impl LinkedArgs {
    fn options(&self) -> linked::Options<'_> {
        linked::Options {
            explicit: &self.repos,
            include_linked: self.linked,
            ..Default::default()
        }
    }
}

#[derive(Args)]
#[group(multiple = false)]
struct Selection {
    #[arg(long)]
    git: bool,
    #[arg(long, help = "Select by staged paths; gates read the working tree")]
    staged: bool,
    #[arg(long, value_name = "REF")]
    base: Option<String>,
}
impl Selection {
    fn mode(&self) -> Option<git::Changes<'_>> {
        if self.git {
            Some(git::Changes::Working)
        } else if self.staged {
            Some(git::Changes::Staged)
        } else {
            self.base.as_deref().map(git::Changes::Base)
        }
    }
}

#[derive(Subcommand)]
enum Rules {
    List,
    Match {
        paths: Vec<String>,
        #[command(flatten)]
        selection: Selection,
        #[arg(long)]
        no_global: bool,
        #[arg(long)]
        body: bool,
        #[command(flatten)]
        linked: LinkedArgs,
    },
    Show {
        id: String,
    },
    Add {
        id: String,
        #[arg(short, long)]
        summary: String,
        #[arg(long,value_parser=["invariant","guideline","adr"])]
        severity: Option<String>,
        #[arg(short,long,num_args=1..)]
        paths: Vec<String>,
        #[arg(long)]
        body: Option<String>,
        #[arg(short, long)]
        force: bool,
    },
    Check {
        #[arg(long)]
        stale: bool,
        #[arg(long)]
        strict: bool,
    },
}
#[derive(Subcommand)]
enum Compact {
    /// Install or manage Compact hooks for detected hosts
    Init {
        #[arg(long, conflicts_with = "local", help = "Use home settings (default)")]
        global: bool,
        #[arg(long, help = "Use repository settings")]
        local: bool,
        #[arg(
            long,
            value_name = "HOST[,HOST...]|all",
            help = "Select claude, codex, antigravity, opencode, cursor, gemini or all"
        )]
        host: Option<String>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        status: bool,
        #[arg(long)]
        uninstall: bool,
        #[arg(long, help = "Back up and replace conflicting RTK registrations")]
        replace_rtk: bool,
    },
}

#[derive(Args)]
struct HookEdit {
    #[arg(
        long,
        visible_alias = "host",
        required = true,
        value_delimiter = ',',
        value_name = "HOST[,HOST...]"
    )]
    target: Vec<hook::Target>,
    #[arg(
        long,
        help = "Manage shell rewriting for claude, codex, antigravity, opencode, cursor, gemini or all"
    )]
    compact: bool,
    #[arg(long, requires = "compact", help = "Also manage reminders for the named Compact hosts")]
    with_reminder: bool,
    #[arg(long, help = "Use host settings in your home directory")]
    global: bool,
    #[arg(long)]
    dry_run: bool,
}

#[derive(Subcommand)]
enum Hook {
    /// Register a command in the selected host settings
    Install {
        #[command(flatten)]
        options: HookEdit,
        #[arg(long, requires = "compact", help = "Also match PowerShell for the shared Claude Code Compact hook")]
        powershell: bool,
    },
    /// Remove only the selected Keel registration
    Uninstall(HookEdit),
    /// Check registrations without changing settings
    Status {
        #[arg(
            long,
            visible_alias = "host",
            default_value = "all",
            value_name = "claude|claude-desktop-code|codex|antigravity|opencode|cursor|gemini|all"
        )]
        target: hook::Target,
        #[arg(
            long,
            help = "Check shell rewriting for claude, codex, antigravity, opencode, cursor, gemini or all"
        )]
        compact: bool,
        #[arg(long)]
        global: bool,
    },
    /// Return native reminder or shell rewrite JSON without executing a command
    Emit {
        #[arg(long)]
        host: hook::Host,
        #[arg(long)]
        compact: bool,
    },
}

#[derive(Subcommand)]
enum Desktop {
    #[command(about = "Inspect Claude Desktop MCP registration without modifying it")]
    Status {
        #[arg(long, help = "Check Keel's stdio handshake or a supported local Magpie route")]
        probe: bool,
    },
    #[command(about = "Connect Claude Desktop to this marked repository only")]
    Install(DesktopEdit),
    #[command(about = "Remove only the Keel-managed Desktop entry")]
    Uninstall(DesktopEdit),
    #[command(about = "Serve local Desktop stdio locked to one host project")]
    Serve {
        #[arg(long, value_name = "ABSOLUTE_DIRECTORY")]
        repo: PathBuf,
    },
}

#[derive(Args)]
struct DesktopEdit {
    #[arg(long, required = true, help = "Explicitly target your user-level Desktop configuration")]
    global: bool,
    #[arg(long, help = "Preview changes without creating files")]
    dry_run: bool,
}

#[derive(Subcommand)]
enum Task {
    Create {
        title: String,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long = "repo", value_name = "NAME|PATH")]
        repos: Vec<String>,
    },
    List {
        #[arg(long)]
        all: bool,
        #[arg(long,value_parser=["open","done"])]
        status: Option<String>,
        #[command(flatten)]
        linked: LinkedArgs,
    },
    #[command(about = "Read the spec, open questions, acceptance criteria and handoff")]
    Show {
        id: String,
        #[command(flatten)]
        linked: LinkedArgs,
    },
    Link {
        id: String,
        #[arg(long = "repo", value_name = "NAME|PATH", required = true)]
        repos: Vec<String>,
    },
    Unlink {
        id: String,
        #[arg(long = "repo", value_name = "NAME|PATH", required = true)]
        repos: Vec<String>,
    },
    #[command(about = "Mark done and flag any unresolved questions")]
    Done {
        id: String,
    },
    Reopen {
        id: String,
    },
    Archive {
        id: String,
    },
}

#[derive(Args)]
struct Filter {
    #[arg(long)]
    source: Option<String>,
    #[arg(long,default_value="all",value_parser=["all","project","linked"])]
    scope: String,
    #[arg(long = "repo", value_name = "NAME|PATH")]
    repos: Vec<String>,
    #[arg(long, help = "Do not include sessions from sibling Git worktrees")]
    no_worktrees: bool,
}
impl Filter {
    fn memory_scope(&self) -> mem::MemoryScope<'static> {
        mem::MemoryScope {
            include_worktrees: !self.no_worktrees,
            ..Default::default()
        }
    }

    fn options(&self) -> linked::Options<'_> {
        linked::Options {
            explicit: &self.repos,
            include_linked: self.scope == "linked" || !self.repos.is_empty(),
            ..Default::default()
        }
    }
}
#[derive(Subcommand)]
enum Memory {
    Sources {
        #[arg(long)]
        source: Option<String>,
    },
    Sessions {
        #[command(flatten)]
        filter: Filter,
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    Search {
        query: String,
        #[arg(long)]
        semantic: bool,
        #[arg(long, requires = "semantic", help = "Query remote memory without synchronizing first")]
        no_sync: bool,
        #[arg(long, value_parser=["history","current"], default_value="history", help="Prefer active rules or preserve search relevance")]
        intent: String,
        #[command(flatten)]
        filter: Filter,
        #[arg(short = 'n', long, default_value_t = 15)]
        limit: usize,
        #[arg(
            long,
            value_name = "ID",
            help = "Exclude a session by ID, suffix, or transcript filename stem; repeatable"
        )]
        exclude_session: Vec<String>,
        #[arg(
            long,
            help = "Ignore automatic session exclusions from the environment"
        )]
        include_active: bool,
        #[arg(long, value_name = "DATE|DURATION")]
        since: Option<String>,
        #[arg(long, value_parser = ["user", "assistant", "artifact"])]
        role: Option<String>,
        #[arg(long, default_value_t = 1, value_parser = positive)]
        per_session: usize,
    },
    Show {
        session_id: String,
        #[arg(long, value_parser=positive, conflicts_with="limit", help="Center on a 1-based search hit turn")]
        around: Option<usize>,
        #[arg(long, requires = "around")]
        before: Option<usize>,
        #[arg(long, requires = "around")]
        after: Option<usize>,
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: usize,
    },
}

#[derive(Args)]
struct Backup {
    #[arg(long)]
    dry_run: bool,
    #[arg(long, value_name = "DIR")]
    state_dir: Option<PathBuf>,
}
#[derive(Args)]
struct Recovery {
    #[command(flatten)]
    backup: Backup,
    #[arg(short, long)]
    force: bool,
}
#[derive(Subcommand)]
enum Migration {
    Scan,
    Plan,
    Cleanup(Backup),
    Rollback(Recovery),
}
#[derive(Subcommand)]
enum Ablate {
    Status {
        #[arg(long, value_name = "DIR")]
        state_dir: Option<PathBuf>,
    },
}

fn positive(value: &str) -> Result<usize, String> {
    value
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| "expected a positive integer".to_owned())
}

fn refs(names: &[String]) -> Vec<&str> {
    names.iter().map(String::as_str).collect()
}

impl Cli {
    fn record_completion(&self, completion: Option<compact::Completion>, child_ok: Option<bool>) {
        let Some(selection) = self.resolved.as_ref().filter(|root| !root.fallback) else {
            return;
        };
        let Some(result) = completion else {
            return;
        };
        if let Ok(Some(id)) = crate::compact_store::record(
            &selection.path,
            result.family,
            result.input_chars,
            result.output_chars,
            result.retained,
        ) && !self.json
        {
            match result.compact_footer {
                Some(true) if result.truncated || child_ok == Some(false) => {
                    let short_id = &id[..id.len().min(8)];
                    let reason = if result.omitted_lines > 0 {
                        format!("{} lines omitted", result.omitted_lines)
                    } else if result.truncated {
                        "output truncated".to_owned()
                    } else {
                        "command failed".to_owned()
                    };
                    let newline = if result.stderr_unterminated { "\n" } else { "" };
                    let _ = writeln!(
                        io::stderr().lock(),
                        "{newline}[keel: {reason} | full: keel output show {short_id}]"
                    );
                }
                None if io::stdout().is_terminal() && io::stderr().is_terminal() => {
                    let _ = writeln!(
                        io::stderr().lock(),
                        "keel: recover with keel output show {id}"
                    );
                }
                _ => {}
            }
        }
    }

    fn rewrite(&self, base: &std::path::Path, stdin: bool, command: &[String]) -> Result<()> {
        const LIMIT: u64 = 64 * 1024;
        let input = if stdin {
            let mut bytes = Vec::new();
            io::stdin().lock().take(LIMIT + 1).read_to_end(&mut bytes)?;
            // Never propose a rewrite of a truncated or lossy command.
            if bytes.len() as u64 > LIMIT {
                String::new()
            } else {
                String::from_utf8(bytes)
                    .unwrap_or_default()
                    .trim_end_matches(['\r', '\n'])
                    .to_owned()
            }
        } else {
            command.join(" ")
        };
        let root = paths::select_root(base, self.root.is_some(), false)
            .ok()
            .filter(|r| !r.fallback);
        let config = CompactConfig::load(root.as_ref().map(|r| r.path.as_path()));
        let (outcome, command) =
            match compact::rewrite_command(&input, &[], &config.passthrough_commands) {
                RewriteOutcome::Rewritten(command) => ("rewritten", Some(command)),
                RewriteOutcome::Passthrough => ("passthrough", None),
                RewriteOutcome::Denied => ("denied", None),
            };
        if self.json {
            self.print(&serde_json::json!({"outcome":outcome,"command":command}))?;
        } else if let Some(command) = command {
            writeln!(io::stdout().lock(), "{command}")?;
        }
        Ok(())
    }

    fn print_search(&self, result: &serde_json::Value) -> Result<()> {
        if self.json { return self.print(result); }
        let mut output = io::stdout().lock();
        for field in [
            "mode",
            "availability",
            "freshness",
            "semanticCoverage",
            "timingsMs",
            "clientTimingsMs",
            "stageOutcomes",
            "planCacheHit",
            "indexingPending",
            "degradedReason",
            "transport",
            "recallIssues",
            "truncated",
            "warnings",
            "skippedRepos",
        ] {
            if let Some(value) = result.get(field).filter(|value| !value.is_null()) {
                writeln!(output, "{field}: {}", value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string()))?;
            }
        }
        for hit in result["hits"].as_array().into_iter().flatten() {
            if hit["kind"] == "code" {
                let location = format!("{}:{}-{}", hit["path"].as_str().unwrap_or_default(), hit["startLine"], hit["endLine"]);
                writeln!(output, "\n{} — {}", location, hit["symbol"].as_str().unwrap_or_default())?;
                if hit["stale"] == true { writeln!(output, "WARNING: stale index; excerpt is from the current local file")?; }
                writeln!(output, "invariants: {}", hit["invariants"])?;
            } else {
                writeln!(output, "\n{} turn {}", hit["sessionKey"].as_str().unwrap_or_default(), hit["turn"])?;
            }
            writeln!(output, "root: {}", hit["root"].as_str().unwrap_or_default())?;
            writeln!(output, "reason: {}", hit["reason"].as_str().unwrap_or_default())?;
            writeln!(output, "{}", hit["text"].as_str().unwrap_or_default())?;
        }
        Ok(())
    }

    fn print_sync(&self, result: &serde_json::Value) -> Result<()> {
        if self.json { return self.print(result); }
        let mut output = io::stdout().lock();
        if let Some(code) = result.get("code") {
            if code["unchanged"] == true {
                writeln!(output, "Code unchanged; snapshot {}", code["snapshotId"].as_str().unwrap_or_default())?;
            } else {
                writeln!(output, "Code sync: {} (snapshot {})", code["status"].as_str().unwrap_or("complete"), code["snapshotId"].as_str().unwrap_or_default())?;
            }
        }
        if let Some(memory) = result.get("mem") {
            writeln!(output, "Memory sync: {} accepted turns, {} queued jobs", memory["acceptedTurns"], memory["queuedMemJobs"])?;
        }
        writeln!(output, "{}", yaml_serde::to_string(result)?.trim_end())?;
        Ok(())
    }

    fn ad_hoc_repos(&mut self) -> Option<&mut Vec<String>> {
        match &mut self.command {
            Action::Verify {
                linked, task: None, ..
            }
            | Action::Rules(Rules::Match { linked, .. })
            | Action::Context {
                linked, task: None, ..
            }
            | Action::Task(Task::List { linked, .. } | Task::Show { linked, .. }) => {
                Some(&mut linked.repos)
            }
            Action::Code(Code::Search { linked, .. }) => Some(&mut linked.repos),
            Action::Mem(Memory::Search { filter, .. } | Memory::Sessions { filter, .. }) => {
                Some(&mut filter.repos)
            }
            _ => None,
        }
    }

    fn print(&self, value: &impl Serialize) -> Result<()> {
        let mut stdout = io::stdout().lock();
        if let Some(selection) = &self.resolved
            && (self.json || selection.fallback)
        {
            let rooted = mcp::with_root(serde_json::to_value(value)?, selection);
            if self.json {
                serde_json::to_writer(&mut stdout, &rooted)?;
            } else {
                write!(stdout, "{}", yaml_serde::to_string(&rooted)?.trim_end())?;
            }
        } else if self.json {
            serde_json::to_writer(&mut stdout, value)?;
        } else {
            write!(stdout, "{}", yaml_serde::to_string(value)?.trim_end())?;
        }
        writeln!(stdout)?;
        Ok(())
    }
}

pub(crate) fn run() -> Result<()> {
    let mut cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            err.print()?;
            return Ok(());
        }
        Err(err) => bail!(
            "{}",
            err.to_string()
                .lines()
                .next()
                .unwrap_or("Invalid command")
                .trim_start_matches("error: ")
        ),
    };
    // The wire response must bypass normal root errors and CLI output envelopes.
    if let Action::Hook(Hook::Emit { host, compact }) = &cli.command {
        if *compact {
            hook::compact::emit(*host);
        } else {
            hook::emit(*host, cli.root.as_deref());
        }
        return Ok(());
    }
    if let Action::Desktop(action) = &cli.command {
        return match action {
            Desktop::Serve { repo } => {
                ensure!(cli.root.is_none() && !cli.json, "Desktop stdio uses only --repo");
                let roots = crate::desktop::roots(repo)?;
                let _interrupt = verify::install_interrupt_handler()?;
                mcp::serve_session(
                    roots,
                    BufReader::new(io::stdin()),
                    BufWriter::new(io::stdout().lock()),
                )?;
                Ok(())
            }
            Desktop::Status { probe } => cli.print(&crate::desktop::status(*probe)?),
            Desktop::Install(opts) => {
                ensure!(opts.global, "Desktop installation requires --global");
                let cwd = env::current_dir()?;
                let start = cli.root.as_ref().map_or_else(|| cwd.clone(), |dir| cwd.join(dir));
                let selected = paths::select_root(&start, cli.root.is_some(), true)?;
                cli.print(&crate::desktop::edit(Some(&selected.path), opts.dry_run)?)
            }
            Desktop::Uninstall(opts) => {
                ensure!(opts.global, "Desktop removal requires --global");
                cli.print(&crate::desktop::edit(None, opts.dry_run)?)
            }
        };
    }
    let cwd = env::current_dir()?;
    if let Action::Mcp {
        lock_root,
        memory_scope,
    } = &cli.command
    {
        let mut roots = mcp::McpRoots::new(&cwd, cli.root.as_deref(), *lock_root)?;
        if let Some(policy) = memory_scope {
            roots.memory_scope.clone_from(policy);
        }
        let _interrupt = verify::install_interrupt_handler()?;
        mcp::serve_session(
            roots,
            BufReader::new(io::stdin()),
            BufWriter::new(io::stdout().lock()),
        )?;
        return Ok(());
    }
    let base = cli
        .root
        .as_ref()
        .map_or_else(|| cwd.clone(), |path| cwd.join(path));
    if let Action::Rewrite { stdin, command } = &cli.command {
        return cli.rewrite(&base, *stdin, command);
    }
    if let Action::Compact {
        command:
            Some(Compact::Init {
                local,
                host,
                dry_run,
                status,
                uninstall,
                replace_rtk,
                ..
            }),
        ..
    } = &cli.command
    {
        use clap::ValueEnum;
        let hosts = match host.as_deref() {
            None => None,
            Some("all") => Some(hook::compact::HOSTS.to_vec()),
            Some(names) => Some(
                names
                    .split(',')
                    .map(|name| hook::Host::from_str(name, false).map_err(anyhow::Error::msg))
                    .collect::<Result<Vec<_>>>()?,
            ),
        };
        let opts = hook::compact::init::InitOptions {
            global: !local,
            hosts,
            dry_run: *dry_run,
            status: *status,
            uninstall: *uninstall,
            replace_rtk: *replace_rtk,
        };
        return cli.print(&hook::compact::init::run_init(
            &base,
            cli.root.is_some(),
            &opts,
        )?);
    }
    if let Action::Update {
        global: true,
        host: Some(host),
        dry_run,
        ..
    } = &cli.command
    {
        ensure!(
            cli.root.is_none(),
            "Do not use --root with a global guidance update"
        );
        let mut selection = hook::scope(&base, false, true, !dry_run)?;
        let (directory, report) = init::global(&selection.path, *host, *dry_run)?;
        selection.path = directory;
        cli.resolved = Some(selection);
        return cli.print(&report);
    }
    if let Action::Hook(action) = &cli.command {
        let powershell = matches!(action, Hook::Install { powershell: true, .. });
        let (targets, global, mode, dry_run, compact, with_reminder) = match action {
            Hook::Install { options: opts, .. } | Hook::Uninstall(opts) => {
                let mode = if matches!(action, Hook::Install { .. }) {
                    hook::Mode::Install
                } else {
                    hook::Mode::Uninstall
                };
                (opts.target.as_slice(), opts.global, mode, opts.dry_run, opts.compact, opts.with_reminder)
            }
            Hook::Status {
                target,
                global,
                compact,
            } => (std::slice::from_ref(target), *global, hook::Mode::Status, false, *compact, false),
            Hook::Emit { .. } => unreachable!(),
        };
        ensure!(
            !powershell || targets == [hook::Target::single(hook::Host::Claude)],
            "--powershell needs one Claude Code host"
        );
        for (index, &target) in targets.iter().enumerate() {
            ensure!(!targets[..index].contains(&target), "Duplicate host selection");
            if compact {
                hook::compact::validate_target(target, mode)?;
            } else {
                ensure!(targets.len() == 1, "Use --host all or specify one reminder host");
            }
        }
        let selection = hook::scope(
            &base,
            cli.root.is_some(),
            global,
            mode != hook::Mode::Status,
        )?;
        let project = if compact && global && mode != hook::Mode::Uninstall {
            Some(paths::select_root(&base, cli.root.is_some(), false)?)
        } else {
            None
        };
        let compact_root = compact.then_some(project.as_ref().unwrap_or(&selection).path.as_path());
        let configure = |preview| -> Result<Vec<hook::Report>> {
            let mut reports = Vec::new();
            for &target in targets {
                if with_reminder {
                    reports.push(hook::configure(&selection, target, global, mode, preview, None)?);
                }
                reports.push(hook::configure_with_powershell(
                    &selection, target, global, mode, preview, compact_root, powershell,
                )?);
            }
            Ok(reports)
        };
        let combined = targets.len() > 1 || with_reminder;
        if combined && !dry_run {
            configure(true)?;
        }
        let reports = configure(dry_run)?;
        cli.resolved = Some(selection);
        return if combined {
            cli.print(&serde_json::json!({"reports":reports}))
        } else {
            cli.print(&reports[0])
        };
    }
    if matches!(cli.command, Action::Output(_) | Action::Gain { .. }) {
        ensure!(base.is_dir(), "Invalid Compact root directory");
    }
    ensure!(
        base.is_dir(),
        "Invalid root directory: {}",
        paths::display(&base)
    );
    let writing = matches!(
        cli.command,
        Action::Update { .. }
            | Action::Output(_)
            | Action::Gain { .. }
            | Action::CompactReport { .. }
            | Action::Verify { .. }
            | Action::Rules(Rules::Add { .. })
            | Action::Task(
                Task::Create { .. }
                    | Task::Link { .. }
                    | Task::Unlink { .. }
                    | Task::Done { .. }
                    | Task::Reopen { .. }
                    | Task::Archive { .. }
            )
            | Action::Migrate(Migration::Cleanup(_) | Migration::Rollback(_))
            | Action::Ablate { command: None, .. }
            | Action::Restore(_)
    );
    let can_anchor = cli.root.is_none();
    let mut anchored = None;
    if can_anchor
        && paths::select_root(&base, false, false)?.fallback
        && let Some(refs) = cli.ad_hoc_repos()
        && !refs.is_empty()
    {
        let (root, rewritten) = crate::repos::anchor_paths(&base, refs, None)?;
        *refs = rewritten;
        anchored = Some(paths::RootSelection {
            path: root,
            fallback: false,
        });
    }
    cli.resolved = Some(if let Some(root) = anchored {
        root
    } else if matches!(cli.command, Action::Init { .. }) {
        paths::RootSelection {
            path: paths::canonicalize(&base)?,
            fallback: false,
        }
    } else {
        paths::select_root(&base, cli.root.is_some(), writing)?
    });
    let selection = cli.resolved.as_ref().expect("root was just selected");
    let root = &selection.path;
    let capture_root = (!selection.fallback).then_some(root.as_path());
    match &cli.command {
        Action::Run { full, compact, argv } => {
            let (status, completion) =
                crate::compact::run(argv, *full || cli.json, *compact, capture_root)?;
            cli.record_completion(completion, Some(status.success()));
            crate::exit_with_child(status)
        }
        Action::Compact {
            format: Some(format),
            ..
        } => {
            let family = crate::compact::Family::named(format);
            cli.record_completion(compact::filter(family, capture_root)?, None);
            Ok(())
        }
        Action::Output(Output::List) => {
            let entries = crate::compact_store::list(root)?;
            cli.resolved = None;
            cli.print(&entries)
        }
        Action::Output(Output::Show {
            id,
            full,
            lines,
            file,
            literal,
            errors,
        }) => {
            let result = if file.is_some() || literal.is_some() || *errors {
                crate::compact_store::OutputProject::open(root)?.select(
                    id,
                    file.as_deref(),
                    literal.as_deref(),
                    *errors,
                )?
            } else {
                crate::compact_store::show(root, id, *full, lines.as_deref())?
            };
            result.print(cli.json.then_some(selection))
        }
        Action::CompactReport { ticket } => crate::compact_store::worker(root, ticket),
        Action::Gain { daily, project, sync, dry_run } => {
            let result = crate::compact_store::gain(root, *daily, *project, *sync, *dry_run)?;
            let status = result.check();
            if status.is_err() {
                cli.resolved = None;
            }
            cli.print(&result)?;
            status
        }
        Action::Code(Code::Search { query, limit, max_chars, linked, paths, lexical, deep, no_sync }) => cli.print_search(&context_client::search(root, linked.options(), context_client::Search {
            query, scope: "code", limit: *limit, max_chars: *max_chars, paths, lexical: *lexical, deep: *deep, catch_up: !*no_sync,
        })?),
        Action::Code(Code::Status) => cli.print(&context_client::status(root)?),
        Action::Index(Index::Sync { mem_only, code_only }) => cli.print_sync(&context_client::sync(root, *mem_only, *code_only)?),
        Action::Index(Index::Watch) => context_client::Watch::foreground(root),
        Action::Index(Index::Prune { dry_run, all_missing }) => cli.print(&context_client::prune(root, *dry_run, *all_missing)?),
        Action::Init {
            force,
            reset_config,
            no_skills,
            no_detect,
            claude,
        } => cli.print(&init::setup(
            root,
            init::Setup::Init {
                force: *force,
                reset: *reset_config,
                detect: !*no_detect,
                claude: *claude,
            },
            *no_skills,
        )?),
        Action::Update {
            dry_run, no_skills, ..
        } => cli.print(&init::setup(
            root,
            init::Setup::Update { dry_run: *dry_run },
            *no_skills,
        )?),
        Action::Doctor { global: true, probe } => cli.print(&crate::hosts::check(selection, *probe)?),
        Action::Doctor { global: false, .. } => {
            let report = doctor::check_from(root, &base);
            cli.print(&report)?;
            ensure!(
                report.errors.is_empty(),
                "Doctor found {} error(s): {}",
                report.errors.len(),
                report.errors.join("; ")
            );
            Ok(())
        }
        Action::Rules(action) => match action {
            Rules::List => cli.print(&rules::list(root)?),
            Rules::Match {
                paths,
                selection,
                no_global,
                body,
                linked,
            } => cli.print(&rules::match_across_with(
                cli.resolved.as_ref().expect("root was selected"),
                paths,
                selection.mode(),
                rules::MatchOptions {
                    include_global: !no_global,
                    include_body: *body,
                    pinned: cli.root.is_some(),
                    linked: linked.options(),
                    ..Default::default()
                },
            )?),
            Rules::Show { id } => cli.print(&rules::show(root, id)?),
            Rules::Add {
                id,
                summary,
                severity,
                paths,
                body,
                force,
            } => cli.print(&rules::add(
                root,
                id,
                summary,
                severity.as_deref(),
                &refs(paths),
                body.as_deref(),
                *force,
            )?),
            Rules::Check { stale, strict } => {
                let report = rules::check(root, *stale || *strict)?;
                cli.print(&report)?;
                ensure!(
                    report.valid && (!strict || report.warnings.as_ref().is_none_or(Vec::is_empty)),
                    "Rules check failed"
                );
                Ok(())
            }
        },
        Action::Task(task) => match task {
            Task::Create { title, slug, repos } => {
                let selections = if repos.is_empty() {
                    Vec::new()
                } else {
                    crate::repos::resolve(root, repos, false, None)?
                        .targets
                        .into_iter()
                        .skip(1)
                        .map(|repo| repo.selection)
                        .collect()
                };
                cli.print(&tasks::create_linked(
                    root,
                    title,
                    slug.as_deref(),
                    selections,
                )?)
            }
            Task::List {
                all,
                status,
                linked,
            } => cli.print(&tasks::list_selected(
                root,
                status.as_deref(),
                *all,
                linked.options(),
            )?),
            Task::Show { id, linked } => {
                cli.print(&tasks::show_selected(root, id, linked.options())?)
            }
            Task::Link { id, repos } => {
                cli.print(&tasks::update_repos(root, id, "link", repos, None)?)
            }
            Task::Unlink { id, repos } => {
                cli.print(&tasks::update_repos(root, id, "unlink", repos, None)?)
            }
            Task::Done { id } => cli.print(&tasks::update(root, id, "done")?),
            Task::Reopen { id } => cli.print(&tasks::update(root, id, "reopen")?),
            Task::Archive { id } => cli.print(&tasks::update(root, id, "archive")?),
        },
        Action::Verify {
            compact,
            full,
            failures_only,
            gates,
            selection,
            fail_fast,
            jobs,
            linked,
            task,
            plan,
            record,
        } => {
            use crate::plan::OutputMode;
            let output_mode = if *compact {
                Some(OutputMode::Compact)
            } else if *full {
                Some(OutputMode::Full)
            } else if *failures_only {
                Some(OutputMode::FailuresOnly)
            } else {
                None
            };
            let _interrupt = verify::install_interrupt_handler()?;
            let result = verify::check(
                root,
                linked.options(),
                crate::plan::Request {
                    names: &refs(gates),
                    mode: selection.mode(),
                    output_mode,
                    jobs: *jobs,
                    fail_fast: *fail_fast,
                    preview: *plan,
                    task: task.as_deref(),
                    record: *record,
                },
                None,
            );
            verify::check_interrupted()?;
            let (report, success) = result?;
            cli.print(&report)?;
            ensure!(success, "Verification failed");
            Ok(())
        }
        Action::Context {
            paths,
            task,
            selection,
            linked,
            no_body,
            sessions,
            hotspots,
        } => cli.print(&context::collect(
            cli.resolved.as_ref().expect("root was selected"),
            context::Options {
                changes: Some(selection.mode().unwrap_or(git::Changes::Working)),
                linked: linked.options(),
                paths,
                task: task.as_deref(),
                memory_policy: "all",
                include_body: !no_body,
                sessions: *sessions,
                hotspots: *hotspots,
            },
        )?),
        Action::Hotspots { commits, limit } => cli.print(&git::hotspots(root, *commits, *limit)),
        Action::Mem(action) => match action {
            Memory::Sources { source } => cli.print(&mem::sources(root, source.as_deref())?),
            Memory::Sessions { filter, limit } => {
                let options = filter.options();
                if options.requested() {
                    let targets = options.resolve(root)?;
                    let roots = targets
                        .targets
                        .iter()
                        .map(|repo| repo.root.clone())
                        .collect::<Vec<_>>();
                    let rows = mem::sessions_with_scope(
                        root,
                        &roots,
                        filter.source.as_deref(),
                        *limit,
                        true,
                        filter.memory_scope(),
                    )?;
                    cli.print(&linked::items(rows, &targets))
                } else {
                    cli.print(&mem::sessions_with_scope(
                        root,
                        &[],
                        filter.source.as_deref(),
                        *limit,
                        filter.scope == "project",
                        filter.memory_scope(),
                    )?)
                }
            }
            Memory::Search {
                query,
                semantic,
                no_sync,
                intent,
                filter,
                limit,
                exclude_session,
                include_active,
                since,
                role,
                per_session,
            } => {
                let excludes = refs(exclude_session);
                let filters = mem::SearchOptions {
                    current: intent == "current",
                    source: filter.source.as_deref(),
                    limit: *limit,
                    project_only: filter.scope == "project",
                    exclude_sessions: &excludes,
                    include_active: *include_active,
                    since: since.as_deref(),
                    role: role.as_deref(),
                    per_session: *per_session,
                };
                let options = filter.options();
                if *semantic {
                    match context_client::search(root, options, context_client::Search {
                        query, scope: "mem", limit: *limit, max_chars: None, paths: &[], lexical: false, deep: false, catch_up: !*no_sync,
                    }) {
                        Ok(result) => return cli.print_search(&result),
                        Err(error) => eprintln!("keel: semantic search unavailable; using local streaming search: {error}"),
                    }
                }
                if options.requested() {
                    let targets = options.resolve(root)?;
                    let roots = targets
                        .targets
                        .iter()
                        .map(|repo| repo.root.clone())
                        .collect::<Vec<_>>();
                    let rows = mem::search_with_scope(
                        root,
                        &roots,
                        query,
                        filters,
                        filter.memory_scope(),
                    )?;
                    cli.print(&linked::items(rows, &targets))
                } else {
                    cli.print(&mem::search_with_scope(
                        root,
                        &[],
                        query,
                        filters,
                        filter.memory_scope(),
                    )?)
                }
            }
            Memory::Show {
                session_id,
                limit,
                around,
                before,
                after,
            } => cli.print(&mem::show(
                root,
                session_id,
                mem::Window::new(*limit, *around, *before, *after)?,
                None,
                mem::MemoryScope::default(),
            )?),
        },
        Action::Migrate(action) => match action {
            Migration::Scan => cli.print(&migrate::scan(root)?),
            Migration::Plan => cli.print(&migrate::plan(root)?),
            Migration::Cleanup(opts) => cli.print(&migrate::cleanup(
                root,
                opts.state_dir.as_deref(),
                opts.dry_run,
            )?),
            Migration::Rollback(opts) => cli.print(&snapshot::restore(
                root,
                Operation::Migrate,
                opts.backup.state_dir.as_deref(),
                opts.backup.dry_run,
                opts.force,
            )?),
        },
        Action::Ablate {
            command: None,
            backup,
        } => {
            ensure!(
                backup.dry_run || root.join(".git").exists(),
                "Applying ablation requires a .git marker so restore can still find the repository after .keel is removed"
            );
            cli.print(&ablate::run(
                root,
                backup.state_dir.as_deref(),
                backup.dry_run,
            )?)
        }
        Action::Ablate {
            command: Some(Ablate::Status { state_dir }),
            backup,
        } => cli.print(&snapshot::status(
            root,
            state_dir.as_deref().or(backup.state_dir.as_deref()),
        )?),
        Action::Restore(opts) => cli.print(&snapshot::restore(
            root,
            Operation::Ablate,
            opts.backup.state_dir.as_deref(),
            opts.backup.dry_run,
            opts.force,
        )?),
        Action::Rewrite { .. } | Action::Compact { .. } => unreachable!(),
        Action::Mcp { .. } | Action::Hook(_) | Action::Desktop(_) => Ok(()),
    }
}
