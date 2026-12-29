use crate::{
    config, init,
    snapshot::{self, Operation, Plan, safe_path},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{fs, io, path::Path};

pub(crate) fn run(root: &Path, state: Option<&Path>, dry_run: bool) -> Result<Value> {
    let mut plan = Plan::default();
    let keel = safe_path(root, ".keel")?;
    match fs::symlink_metadata(keel.join(config::LOCAL_NAME)) {
        Ok(_) => {
            // Local settings are private: leave the file and its parent in place,
            // without following links or copying anything into the snapshot.
            for entry in fs::read_dir(&keel)? {
                let entry = entry?;
                let filename = entry.file_name();
                let filename = filename.to_str().context("Cannot snapshot a non-UTF-8 filename without changing it")?;
                if filename.eq_ignore_ascii_case(config::LOCAL_NAME) {
                    continue;
                }
                ensure!(!filename.contains('\\'), "Cannot represent a backslash in snapshot filename");
                let name = format!(".keel/{filename}");
                safe_path(root, &name)?;
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    plan.tree(root, &name)?;
                } else if kind.is_file() {
                    plan.remove(&name);
                } else {
                    bail!("Unsupported entry in snapshot tree: {name}");
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => plan.tree(root, ".keel")?,
        Err(error) => return Err(error.into()),
    }

    let skills = safe_path(root, ".agents/skills")?;
    if skills.try_exists()? {
        for dir in fs::read_dir(skills)? {
            let dir = dir?;
            let name = dir.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("keel-") {
                let rel = format!(".agents/skills/{name}");
                if safe_path(root, &rel)?.is_dir() {
                    plan.tree(root, &rel)?;
                }
            }
        }
    }
    for file in ["AGENTS.md", "CLAUDE.md", init::GUIDE] {
        let path = safe_path(root, file)?;
        if !path.try_exists()? || (file == "CLAUDE.md" && !path.is_file()) {
            continue;
        }
        let text = fs::read_to_string(path)?;
        if let Some(body) = init::strip(&text, "KEEL", file)? {
            plan.edit(
                file,
                text.as_bytes(),
                (!body.is_empty()).then(|| body.into_bytes()),
            );
        }
    }
    crate::hook::ablate(root, &mut plan)?;
    snapshot::apply(root, Operation::Ablate, plan, state, dry_run)
}
