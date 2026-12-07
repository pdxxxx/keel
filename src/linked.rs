use crate::{paths, repos};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy, Default)]
pub(crate) struct Options<'a> {
    pub explicit: &'a [String],
    pub include_linked: bool,
    pub advertised: &'a [String],
    pub locked_root: Option<&'a Path>,
}

impl Options<'_> {
    pub fn requested(&self) -> bool {
        self.include_linked || !self.explicit.is_empty()
    }

    pub fn resolve(self, root: &Path) -> Result<repos::RepoSelection> {
        if self.advertised.is_empty() {
            repos::resolve(root, self.explicit, self.include_linked, self.locked_root)
        } else {
            self.with_task(root, &[])
        }
    }

    pub fn with_task(self, root: &Path, refs: &[String]) -> Result<repos::RepoSelection> {
        let refs: Vec<_> = refs.iter().chain(self.advertised).cloned().collect();
        repos::resolve_with_task(
            root,
            self.explicit,
            self.include_linked,
            &refs,
            self.locked_root,
        )
    }
}

pub(crate) fn note_skips(value: &mut Value, selection: &repos::RepoSelection) {
    if !selection.skipped_repos.is_empty() {
        value["skippedRepos"] = json!(selection.skipped_repos);
    }
    if !selection.warnings.is_empty() {
        value["warnings"] = json!(selection.warnings);
    }
}

pub(crate) fn items<T: Serialize>(value: T, selection: &repos::RepoSelection) -> Value {
    let mut value = json!({"items": value});
    note_skips(&mut value, selection);
    value
}

pub(crate) fn target_name(target: &repos::RepoTarget, filter: &str) -> bool {
    target.name == filter
        || target.selection == filter
        || paths::display(&target.root) == paths::posix(filter)
}
