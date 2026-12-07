use crate::{config, paths};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepoTarget {
    pub name: String,
    pub root: PathBuf,
    pub selection: String,
}

#[derive(Debug)]
pub(crate) struct RepoSelection {
    pub targets: Vec<RepoTarget>,
    pub skipped_repos: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct RulePathGroup {
    pub root: PathBuf,
    pub paths: Vec<String>,
}

fn join_selector(base: &Path, selector: &str) -> Result<PathBuf> {
    let path = Path::new(selector);
    ensure!(
        path.is_absolute()
            || (!path.has_root()
                && !matches!(path.components().next(), Some(Component::Prefix(_)))),
        "Repository selector must be an absolute path or relative to the chosen directory: {selector}"
    );
    Ok(base.join(path))
}

pub(crate) fn anchor_paths(
    cwd: &Path,
    selectors: &[String],
    locked: Option<&Path>,
) -> Result<(PathBuf, Vec<String>)> {
    ensure!(
        !selectors.is_empty(),
        "No repository path selectors were provided"
    );
    let rebased = selectors
        .iter()
        .map(|selector| {
            let selector = paths::trim(selector);
            ensure!(
                !selector.is_empty(),
                "Repository selector must not be empty"
            );
            Ok(join_selector(cwd, selector)?.to_string_lossy().into_owned())
        })
        .collect::<Result<Vec<_>>>()?;
    let directory = canonical_path(Path::new(&rebased[0]))?;
    check_lock(&directory, locked)?;
    ensure!(
        directory.is_dir(),
        "Repository path does not exist or is not a directory: {}",
        rebased[0]
    );
    let root = infer_rule_root(&directory, locked)?;
    Ok((root, rebased))
}

fn check_lock(path: &Path, locked: Option<&Path>) -> Result<()> {
    ensure!(
        locked.is_none_or(|root| path.starts_with(root)),
        "Path escapes locked root: {}",
        paths::display(path)
    );
    Ok(())
}

// For new files, canonicalize the existing prefix and append only literal
// components. This still checks the actual destination of ancestor links.
fn canonical_path(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    for prefix in absolute.ancestors() {
        match paths::canonicalize(prefix) {
            Ok(mut real) => {
                for component in absolute.strip_prefix(prefix)?.components() {
                    match component {
                        Component::Normal(part) => real.push(part),
                        Component::CurDir => {}
                        _ => bail!(
                            "Unresolved parent component in path: {}",
                            paths::display(path)
                        ),
                    }
                }
                return Ok(real);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if prefix.symlink_metadata().is_ok() {
                    bail!("Cannot resolve linked path: {}", paths::display(prefix));
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    bail!("Cannot resolve path: {}", paths::display(path))
}

fn root_for_absolute(path: &Path, locked: Option<&Path>) -> Result<(PathBuf, PathBuf)> {
    let real = canonical_path(path)?;
    check_lock(&real, locked)?;
    let directory = real
        .ancestors()
        .find(|part| part.is_dir())
        .context("Cannot find an existing parent directory")?;
    let root = paths::nearest_repo(directory)
        .with_context(|| format!("No repository marker for path: {}", paths::display(path)))?;
    check_lock(root, locked)?;
    Ok((root.to_path_buf(), real))
}

pub(crate) fn infer_rule_root(path: &Path, locked: Option<&Path>) -> Result<PathBuf> {
    root_for_absolute(path, locked).map(|(root, _)| root)
}

fn relative_rule_path(raw: &str, root: &Path, locked: Option<&Path>) -> Result<String> {
    let normalized = paths::posix(raw);
    let path = Path::new(&normalized);
    let mut prefix = PathBuf::new();
    let mut suffix = PathBuf::new();
    let mut pattern = false;
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                pattern |= part.to_string_lossy().contains(['*', '?']);
                if pattern {
                    suffix.push(part);
                } else {
                    prefix.push(part);
                }
            }
            _ => bail!("Relative rule path may not escape the selected repository: {raw}"),
        }
    }
    let real = canonical_path(&root.join(prefix))?;
    check_lock(&real, locked)?;
    let relative = real
        .strip_prefix(root)
        .with_context(|| format!("Path is outside the selected repository: {raw}"))?;
    if suffix.as_os_str().is_empty() {
        Ok(paths::display(relative))
    } else {
        Ok(paths::display(&relative.join(suffix)))
    }
}

pub(crate) fn group_rule_paths(
    paths_in: &[String],
    fallback: &Path,
    pinned: bool,
    locked: Option<&Path>,
) -> Result<Vec<RulePathGroup>> {
    let fallback = paths::canonicalize(fallback)?;
    check_lock(&fallback, locked)?;
    let mut groups = Vec::<RulePathGroup>::new();
    for raw in paths_in {
        let path = Path::new(raw);
        let (root, target) = if path.is_absolute() {
            if pinned {
                let real = canonical_path(path)?;
                check_lock(&real, locked)?;
                let relative = real
                    .strip_prefix(&fallback)
                    .with_context(|| format!("Path is outside the selected repository: {raw}"))?;
                (fallback.clone(), paths::display(relative))
            } else {
                let (root, real) = root_for_absolute(path, locked)?;
                let target = paths::display(real.strip_prefix(&root)?);
                (root, target)
            }
        } else {
            (
                fallback.clone(),
                relative_rule_path(raw, &fallback, locked)?,
            )
        };
        if let Some(group) = groups.iter_mut().find(|entry| entry.root == root) {
            group.paths.push(target);
        } else {
            groups.push(RulePathGroup {
                root,
                paths: vec![target],
            });
        }
    }
    if groups.is_empty() {
        groups.push(RulePathGroup {
            root: fallback,
            paths: Vec::new(),
        });
    }
    Ok(groups)
}

fn label(root: &Path) -> String {
    root.file_name()
        .and_then(|part| part.to_str())
        .unwrap_or("repo")
        .to_owned()
}

fn relative_selector(base: &Path, target: &Path) -> String {
    let from: Vec<_> = base.components().collect();
    let to: Vec<_> = target.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    if common == 0
        || from[common..]
            .iter()
            .chain(&to[common..])
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return paths::display(target);
    }
    let mut relative = PathBuf::new();
    for _ in common..from.len() {
        relative.push("..");
    }
    for part in &to[common..] {
        relative.push(part.as_os_str());
    }
    // Preserve path-vs-alias distinction for a descendant checkout called e.g. sdk.
    let value = paths::display(&relative);
    if value.is_empty() {
        ".".into()
    } else if !value.starts_with("../") {
        format!("./{value}")
    } else {
        value
    }
}

// An unlink reference may outlive its checkout. Resolve aliases, symlinked
// ancestors and existing subdirectories without requiring a live worktree.
pub(crate) fn selector_identity(
    base: &Path,
    selector: &str,
    links: &[config::RepoLink],
    locked: Option<&Path>,
) -> Result<PathBuf> {
    let selector = paths::trim(selector);
    ensure!(!selector.is_empty(), "Repository selector must not be empty");
    let value = links.iter().find(|link| link.name == selector)
        .map_or(selector, |link| link.path.as_str());
    let path = canonical_path(&join_selector(base, value)?)?;
    check_lock(&path, locked)?;
    if path.is_dir() && let Some(root) = paths::nearest_repo(&path) && root != base {
        check_lock(root, locked)?;
        return Ok(root.to_owned());
    }
    Ok(path)
}

fn missing_warning(name: &str) -> String {
    format!("Linked repository `{name}` is not checked out here; skipping it.")
}

pub(crate) fn missing_link_warnings(base: &Path, links: &[config::RepoLink]) -> Vec<String> {
    links
        .iter()
        .filter(|link| matches!(base.join(&link.path).try_exists(), Ok(false)))
        .map(|link| missing_warning(&link.name))
        .collect()
}

pub(crate) fn resolve(
    base: &Path,
    explicit: &[String],
    include_linked: bool,
    locked: Option<&Path>,
) -> Result<RepoSelection> {
    resolve_with_task(base, explicit, include_linked, &[], locked)
}

pub(crate) fn resolve_with_task(
    base: &Path,
    explicit: &[String],
    include_linked: bool,
    task_repos: &[String],
    locked: Option<&Path>,
) -> Result<RepoSelection> {
    let base = paths::canonicalize(base)?;
    check_lock(&base, locked)?;
    ensure!(
        base.join(".keel/config.yaml").is_file() || base.join(".git").exists(),
        "No repository marker at {}",
        paths::display(&base)
    );
    let config = config::load(&base)?;
    let configured = config
        .repos
        .iter()
        .filter(|_| include_linked)
        .map(|link| (link.name.as_str(), false));
    let candidates = explicit
        .iter()
        .map(|value| (value.as_str(), true))
        .chain(configured)
        .chain(task_repos.iter().map(|value| (value.as_str(), false)));
    let mut selection = RepoSelection {
        targets: vec![RepoTarget {
            name: label(&base),
            root: base.clone(),
            selection: ".".into(),
        }],
        skipped_repos: Vec::new(),
        warnings: Vec::new(),
    };
    let mut roots = HashSet::from([base.clone()]);
    let mut missing = HashSet::new();
    for (value, required) in candidates {
        let value = paths::trim(value);
        ensure!(!value.is_empty(), "Repository selector must not be empty");
        let alias = config.repos.iter().find(|link| link.name == value);
        let raw = join_selector(&base, alias.map_or(value, |link| link.path.as_str()))?;
        let resolved = canonical_path(&raw)?;
        check_lock(&resolved, locked)?;
        if !resolved.try_exists()? {
            ensure!(
                !required,
                "Repository `{value}` does not exist: {}",
                paths::display(&raw)
            );
            if missing.insert(resolved) {
                selection.skipped_repos.push(value.to_owned());
                selection.warnings.push(missing_warning(value));
            }
            continue;
        }
        ensure!(
            resolved.is_dir(),
            "Repository target is not a directory: {}",
            paths::display(&raw)
        );
        let root = paths::nearest_repo(&resolved)
            .with_context(|| format!("No repository marker for `{value}`"))?;
        check_lock(root, locked)?;
        if roots.insert(root.to_owned()) {
            selection.targets.push(RepoTarget {
                name: alias.map_or_else(|| label(root), |link| link.name.clone()),
                root: root.to_owned(),
                selection: alias
                    .map_or_else(|| relative_selector(&base, root), |link| link.name.clone()),
            });
        }
    }
    Ok(selection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn repo(root: &Path, config: &str) {
        fs::create_dir_all(root.join(".keel")).unwrap();
        fs::write(root.join(".keel/config.yaml"), config).unwrap();
    }

    #[test]
    fn links_are_one_hop_canonical_and_partial_checkouts_warn() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        let c = temp.path().join("c");
        repo(
            &a,
            "repos: [{name: sdk, path: ../b}, {name: absent, path: ../absent}]",
        );
        repo(
            &b,
            "repos: [{name: loopback, path: ../a}, {name: chain, path: ../c}]",
        );
        repo(&c, "version: 1");
        let selected = resolve(&a, &["sdk".into(), "../b".into()], true, None).unwrap();
        assert_eq!(
            selected
                .targets
                .iter()
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>(),
            ["a", "sdk"]
        );
        assert_eq!(selected.targets[1].selection, "sdk");
        assert_eq!(selected.skipped_repos, ["absent"]);
        assert_eq!(
            selected.warnings,
            missing_link_warnings(&a, &config::load(&a).unwrap().repos)
        );
        assert!(resolve(&a, &["absent".into()], false, None).is_err());
        let selected =
            resolve_with_task(&a, &["../c".into()], false, &["absent".into()], None).unwrap();
        assert_eq!(selected.targets[1].selection, "../c");
        assert_eq!(selected.skipped_repos, ["absent"]);
        assert!(resolve(&a, &[], true, Some(&paths::canonicalize(&a).unwrap())).is_err());
    }

    #[test]
    fn groups_new_paths_by_nearest_marker_and_a_pinned_root_rejects_siblings() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        repo(&a, "version: 1");
        repo(&b, "version: 1");
        let nested = a.join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join(".git"), "gitdir: metadata").unwrap();
        let sample =
            [b.join("new/test.rs"), nested.join("src/main.rs")].map(|path| paths::display(&path));
        let groups = group_rule_paths(&sample, &a, false, None).unwrap();
        assert_eq!(groups[0].root, paths::canonicalize(&b).unwrap());
        assert_eq!(groups[0].paths, ["new/test.rs"]);
        assert_eq!(groups[1].root, paths::canonicalize(&nested).unwrap());
        assert_eq!(groups[1].paths, ["src/main.rs"]);
        assert!(group_rule_paths(&sample, &a, true, None).is_err());
        let relative = group_rule_paths(&["src/**/*.rs".into()], &a, true, None).unwrap();
        assert_eq!(relative[0].paths, ["src/**/*.rs"]);
        assert!(group_rule_paths(&["../b/src/main.rs".into()], &a, true, None).is_err());
        assert!(
            group_rule_paths(&sample, &a, false, Some(&paths::canonicalize(&a).unwrap())).is_err()
        );
    }
}
