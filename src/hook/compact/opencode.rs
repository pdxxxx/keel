//! OpenCode loads a TypeScript module, not a JSON hook registration.
use super::Host;
use crate::hook::{Change, read_bytes};
use anyhow::{Result, ensure};
use std::path::Path;

const MARKER: &str = "// keel-compact-plugin:v5";
const TEMPLATE: &str = r#"// keel-compact-plugin:v5
import { spawnSync } from "node:child_process"

type Args = { command?: unknown, shell?: unknown }
type Event = { tool?: string, input?: Args, args?: Args }
type Context = { tool: { hook(name: string, fn: (event: Event) => void): unknown } }

function validRewrite(original: string, command: string) {
  if (!original.trim() || !command || command === original || /[\0\u0085\u2028\u2029]/.test(command)) return false
  const multiline = /[\r\n]/.test(original)
  if (!command.startsWith(original)) {
    // Single-line wrappers are insertions. No other byte may change.
    if (multiline || /[\r\n]/.test(command) || !command.includes("keel run --compact -- ")) return false
    return command.split("keel run --compact -- ").join("") === original
  }
  const suffix = command.slice(original.length)
  if (/[\r\n]/.test(suffix)) return false
  const kind = /keel compact --format ([a-z0-9-]+)/.exec(suffix)?.[1]
  if (!kind) return false
  const filter = "keel compact --format " + kind
  // Match the entire scoped PowerShell stage, including the exit-code guard.
  const ps = __POWERSHELL_SUFFIX__.replace("__KEEL_FILTER__", filter)
  if (multiline) return kind === "numbered-source" && suffix === ps
  if (!/^(file-read|file-list|file-table|select-string|ops-table|developer|gh-view|gh-source|rg|git-diff|git-log|git-status|cargo-build|cargo-test|node-test|pytest)$/.test(kind)) return false
  return suffix === " | " + filter || suffix === ps || suffix === " | Out-String -Stream" + ps
}

function rewrite(tool?: string, args?: Args) {
  if ((tool !== "bash" && tool !== "shell") || typeof args?.command !== "string") return
  try {
    const result = spawnSync("keel", ["rewrite", "--stdin"], {
      input: args.command, encoding: "utf8", timeout: 250, windowsHide: true,
      maxBuffer: 65536, stdio: ["pipe", "pipe", "ignore"]
    })
    if (result.error || result.status !== 0) return
    const command = result.stdout.replace(/\r?\n$/, "")
    if (!validRewrite(args.command, command)) return
    const suffix = command.slice(args.command.length)
    if (suffix.includes(" | & {")) {
      if (args.shell != null) {
        if (typeof args.shell !== "string" || !/(?:^|[\\/])(?:pwsh|powershell)(?:\.exe)?$/i.test(args.shell)) return
      } else if (tool === "bash" || process.platform !== "win32") {
        if (process.platform !== "win32" || !/(?:^|\|)\s*(?:Get-Content|Get-ChildItem|Get-Process|Get-CimInstance|Select-String|Select-Object|Where-Object|Sort-Object|Format-Table|Group-Object|Out-String)\b/i.test(args.command)) return
      }
    }
    args.command = command
  } catch {
    // Missing CLI, timeout, unsupported response or immutable input. Leave the call alone.
  }
}

// V2 validates a plain object. V1's dual-shape loader calls server().
export default {
  id: "keel-compact",
  async setup(ctx: Context) {
    await ctx.tool.hook("execute.before", event => rewrite(event?.tool, event?.input ?? event?.args))
  },
  async server() {
    return {
      "tool.execute.before": (input: Event, output: Event) => rewrite(input?.tool, output?.args)
    }
  }
}
"#;

fn plugin() -> String {
    // The plugin is standalone. Embed the same scoped stage the offline
    // rewriter emits, quoting it as a JS string at installation time.
    let stage = crate::compact::rewrite::powershell_filter("__KEEL_FILTER__");
    let suffix = serde_json::Value::String(format!(" | {stage}"));
    TEMPLATE.replace("__POWERSHELL_SUFFIX__", &suffix.to_string())
}

fn file(global: bool) -> &'static str {
    if global {
        Host::Opencode.global_file()
    } else {
        Host::Opencode.file()
    }
}

pub(in crate::hook) fn owned(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(|text| text.lines().next() == Some(MARKER))
}

pub(super) fn has_rtk(root: &Path, global: bool) -> Result<bool> {
    let directory = root.join(file(global));
    for name in ["rtk.ts", "rtk.js", "rtk-v2.ts"] {
        if directory.with_file_name(name).try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(in crate::hook) fn status_opencode(root: &Path, global: bool) -> Result<bool> {
    Ok(read_bytes(root, file(global))?
        .as_deref()
        .is_some_and(owned))
}

fn configure(root: &Path, global: bool, dry_run: bool, install: bool) -> Result<Option<Change>> {
    let file = file(global);
    let before = read_bytes(root, file)?;
    ensure!(
        before.as_deref().is_none_or(owned),
        "Refusing to change an unrelated OpenCode plugin at {file}"
    );
    let after = install.then(|| plugin().into_bytes());
    if before == after {
        return Ok(None);
    }
    let change = Change {
        root: root.to_owned(),
        file,
        before,
        after,
    };
    if !dry_run {
        change.apply()?;
    }
    Ok(Some(change))
}

pub(in crate::hook) fn install_opencode(
    root: &Path,
    global: bool,
    dry_run: bool,
) -> Result<Option<Change>> {
    configure(root, global, dry_run, true)
}

pub(in crate::hook) fn uninstall_opencode(
    root: &Path,
    global: bool,
    dry_run: bool,
) -> Result<Option<Change>> {
    configure(root, global, dry_run, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn plugin_suffix_matches_the_shared_powershell_stage() {
        let source = plugin();
        assert!(!source.contains("__POWERSHELL_SUFFIX__"));
        let (literal, _) = source
            .split_once("const ps = ")
            .unwrap()
            .1
            .split_once(".replace(")
            .unwrap();
        let stage = serde_json::from_str::<String>(literal).unwrap();
        assert!(!stage.contains(['\r', '\n']));
        assert_eq!(stage.matches("__KEEL_FILTER__").count(), 1);
        for (original, kind) in [
            (
                "  Get-Content -LiteralPath src/main.rs | Out-String -Width 300  ",
                "file-read",
            ),
            (
                "@'\nfrom pathlib import Path\nname='src/lib.rs'\nlines=Path(name).read_text().splitlines()\nprint(name)\nfor i,line in enumerate(lines,1): print(i,line)\n'@ | python - | Out-String",
                "numbered-source",
            ),
        ] {
            let crate::compact::RewriteOutcome::Rewritten(command) =
                crate::compact::rewrite_command(original, &[], &[])
            else {
                panic!("missing PowerShell display stage");
            };
            let suffix = stage.replace("__KEEL_FILTER__", &format!("keel compact --format {kind}"));
            assert_eq!(command, format!("{original}{suffix}"));
        }
    }

    #[test]
    fn existing_managed_v5_is_upgraded_in_place() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let path = root.join(file(false));
        fs::create_dir_all(path.parent().unwrap())?;
        let previous = "// keel-compact-plugin:v5\n// old content\n";
        fs::write(&path, previous)?;
        assert!(install_opencode(root, false, true)?.is_some());
        assert_eq!(fs::read_to_string(&path)?, previous);
        assert!(install_opencode(root, false, false)?.is_some());
        assert_eq!(fs::read_to_string(&path)?, plugin());
        assert!(install_opencode(root, false, false)?.is_none());
        Ok(())
    }

    #[test]
    fn dual_loader_and_reversible_managed_file() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        for global in [false, true] {
            let path = root.join(file(global));
            assert!(!status_opencode(root, global)?);
            assert!(install_opencode(root, global, true)?.is_some());
            assert!(!path.exists());
            install_opencode(root, global, false)?;
            assert!(status_opencode(root, global)?);
            assert!(install_opencode(root, global, false)?.is_none());
            let source = fs::read_to_string(&path)?;
            assert_eq!(source, plugin());
            for symbol in [
                "export default {",
                "async server()",
                "async setup(",
                "tool.execute.before",
                "execute.before",
                "spawnSync(\"keel\", [\"rewrite\", \"--stdin\"]",
                "timeout: 250",
                r#"command.includes("keel run --compact -- ")"#,
                r#"command.startsWith(original)"#,
                r#"if (/[\r\n]/.test(suffix)) return false"#,
                r#"if (multiline) return kind === "numbered-source" && suffix === ps"#,
                "file-table",
            ] {
                assert!(source.contains(symbol), "{symbol}");
            }
            uninstall_opencode(root, global, true)?;
            assert!(status_opencode(root, global)?);
            uninstall_opencode(root, global, false)?;
            assert!(!path.exists());
            assert!(uninstall_opencode(root, global, false)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn marker_must_be_the_header_and_changes_are_rechecked() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let path = root.join(file(false));
        let planned = install_opencode(root, false, true)?.unwrap();
        fs::create_dir_all(path.parent().unwrap())?;
        let foreign = format!("// mine\n{MARKER}\n");
        fs::write(&path, &foreign)?;
        assert!(planned.apply().is_err());
        assert!(!status_opencode(root, false)?);
        assert!(install_opencode(root, false, false).is_err());
        assert!(uninstall_opencode(root, false, false).is_err());
        assert_eq!(fs::read_to_string(path)?, foreign);
        Ok(())
    }
}
