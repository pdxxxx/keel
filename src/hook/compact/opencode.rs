//! OpenCode loads a TypeScript module, not a JSON hook registration.
use super::Host;
use crate::hook::{Change, read_bytes};
use anyhow::{Result, ensure};
use std::path::Path;

const MARKER: &str = "// keel-compact-plugin:v5";
const PLUGIN: &str = r#"// keel-compact-plugin:v5
import { spawnSync } from "node:child_process"

type Args = { command?: unknown }
type Event = { tool?: string, input?: Args, args?: Args }
type Context = { tool: { hook(name: string, fn: (event: Event) => void): unknown } }

function rewrite(tool?: string, args?: Args) {
  if ((tool !== "bash" && tool !== "shell") || typeof args?.command !== "string") return
  try {
    const result = spawnSync("keel", ["rewrite", "--stdin"], {
      input: args.command, encoding: "utf8", timeout: 250, windowsHide: true,
      maxBuffer: 65536, stdio: ["pipe", "pipe", "ignore"]
    })
    if (result.error || result.status !== 0) return
    const command = result.stdout.trimEnd()
    if (!command || command === args.command || /[\r\n\0]/.test(command)) return
    const original = args.command.trimEnd()
    // PowerShell scopes the filter to preserve the native exit code and encoding.
    const suffix = command.startsWith(original) ? command.slice(original.length).trimStart() : ""
    const filtered = suffix.startsWith("|") && suffix.includes("keel compact --format ")
    if (filtered || command.includes("keel run --compact -- ")) args.command = command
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
    let after = install.then(|| PLUGIN.as_bytes().to_owned());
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
            assert_eq!(source, PLUGIN);
            for symbol in [
                "export default {",
                "async server()",
                "async setup(",
                "tool.execute.before",
                "execute.before",
                "spawnSync(\"keel\", [\"rewrite\", \"--stdin\"]",
                "timeout: 250",
                r#"command.includes("keel run --compact -- ")"#,
                r#"suffix.startsWith("|") && suffix.includes("keel compact --format ")"#,
                r#"command === args.command || /[\r\n\0]/.test(command)"#,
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
