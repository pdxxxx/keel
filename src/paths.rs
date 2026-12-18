use std::fs::{self, Permissions};
use std::io;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

#[cfg(windows)]
pub(crate) use dunce::canonicalize;
#[cfg(not(windows))]
pub(crate) use std::fs::canonicalize;

pub(crate) fn atomic_file(
    path: &Path,
    permissions: Option<Permissions>,
    replace: bool,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> anyhow::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing parent: {}", display(path)))?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    write(temp.as_file_mut())?;
    if let Some(mode) = permissions {
        temp.as_file().set_permissions(mode)?;
    }
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}

pub(crate) fn write_bytes(path: &Path, bytes: &[u8], replace: bool) -> anyhow::Result<()> {
    let permissions = if replace {
        Some(fs::metadata(path)?.permissions())
    } else {
        None
    };
    atomic_file(path, permissions, replace, |file| file.write_all(bytes))
}

pub fn resolve(base: &Path, path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(base.join(path))?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

#[derive(Debug)]
pub(crate) struct RootSelection {
    pub(crate) path: PathBuf,
    pub(crate) fallback: bool,
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME")
    };
    home.filter(|value| !value.is_empty()).map(PathBuf::from)
}

fn boundaries() -> (Option<PathBuf>, Vec<PathBuf>) {
    let normalize = |path: PathBuf| canonicalize(path).ok();
    let home = home_dir().and_then(normalize);
    let ceilings = std::env::var_os("KEEL_CEILING_DIRS")
        .into_iter()
        .flat_map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
        .filter(|path| !path.as_os_str().is_empty())
        .filter_map(normalize)
        .collect();
    (home, ceilings)
}

fn boundary(directory: &Path, home: Option<&Path>, ceilings: &[PathBuf]) -> bool {
    directory.parent().is_none()
        || home == Some(directory)
        || ceilings.iter().any(|p| p == directory)
}

fn find_repo_with<'a>(
    start: &'a Path,
    explicit: bool,
    home: Option<&Path>,
    ceilings: &[PathBuf],
) -> Option<&'a Path> {
    let mut git = None;
    for (index, directory) in start.ancestors().enumerate() {
        let stop = boundary(directory, home, ceilings);
        if stop && !(explicit && index == 0) {
            break;
        }
        if directory.join(".keel/config.yaml").is_file() {
            return Some(directory);
        }
        if git.is_none() && directory.join(".git").exists() {
            // Explicitly targeting a nested checkout (including worktrees)
            // must not silently redirect to an outer Keel configuration.
            if explicit {
                return Some(directory);
            }
            git = Some(directory);
        }
        if stop {
            break;
        }
    }
    git
}

pub(crate) fn find_repo(start: &Path) -> Option<&Path> {
    let (home, ceilings) = boundaries();
    find_repo_with(start, false, home.as_deref(), &ceilings)
}

// Linked targets and individual absolute paths choose the nearest marker,
// including a Git submodule nested under an older parent Keel project.
pub(crate) fn nearest_repo(start: &Path) -> Option<&Path> {
    let (home, ceilings) = boundaries();
    start
        .ancestors()
        .take_while(|directory| !boundary(directory, home.as_deref(), &ceilings))
        .find(|directory| {
            directory.join(".keel/config.yaml").is_file() || directory.join(".git").exists()
        })
}

pub(crate) fn select_root(
    start: &Path,
    explicit: bool,
    writing: bool,
) -> anyhow::Result<RootSelection> {
    // Resolve directory links before walking parents or comparing discovery boundaries.
    let start = canonicalize(start)?;
    let (home, ceilings) = boundaries();
    let found = find_repo_with(&start, explicit, home.as_deref(), &ceilings);
    if let Some(path) = found {
        return Ok(RootSelection {
            path: path.to_owned(),
            fallback: false,
        });
    }
    anyhow::ensure!(
        !writing,
        "No .keel/config.yaml or .git repository found; pass -C/--root (CLI) or \"root\" (MCP) pointing to the repository, or run keel init first."
    );
    Ok(RootSelection {
        path: start,
        fallback: true,
    })
}

#[cfg(test)]
fn discover(start: &Path) -> io::Result<PathBuf> {
    let start = canonicalize(start)?;
    Ok(find_repo(&start).unwrap_or(&start).to_owned())
}

pub(crate) fn orphan_keel(start: &Path) -> Vec<PathBuf> {
    let (home, ceilings) = boundaries();
    let mut result = Vec::new();
    for directory in start.ancestors() {
        let keel = directory.join(".keel");
        if keel.is_dir() && !keel.join("config.yaml").is_file() {
            result.push(keel);
        }
        if boundary(directory, home.as_deref(), &ceilings) {
            break;
        }
    }
    result
}

pub(crate) fn posix(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("./").unwrap_or(&path).to_owned()
}

pub(crate) fn display(path: &Path) -> String {
    posix(&path.to_string_lossy())
}

pub(crate) fn relative(root: &Path, path: &Path) -> String {
    display(path.strip_prefix(root).unwrap_or(path))
}

pub(crate) fn linked_entry(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

#[derive(Debug)]
pub(crate) struct LinkedWritePath(String);

impl std::fmt::Display for LinkedWritePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Refusing symbolic link in Keel write path: {}", self.0)
    }
}

impl std::error::Error for LinkedWritePath {}

pub(crate) fn check_write(root: &Path, target: &Path) -> anyhow::Result<()> {
    let mut current = root.to_owned();
    for part in target.strip_prefix(root)?.components() {
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if linked_entry(&meta) => {
                return Err(LinkedWritePath(relative(root, &current)).into());
            }
            Ok(meta) if current != target && !meta.is_dir() => {
                anyhow::bail!("Not a directory: {}", relative(root, &current))
            }
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
            _ => (),
        }
    }
    Ok(())
}

pub(crate) fn read_text(path: &Path) -> anyhow::Result<String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) => {
            let path = display(path);
            match error.kind() {
                io::ErrorKind::IsADirectory => {
                    anyhow::bail!("EISDIR: illegal operation on a directory, read")
                }
                io::ErrorKind::NotFound => {
                    anyhow::bail!("ENOENT: no such file or directory, open '{path}'")
                }
                io::ErrorKind::PermissionDenied => {
                    anyhow::bail!("EACCES: permission denied, open '{path}'")
                }
                _ => Err(error.into()),
            }
        }
    }
}

pub(crate) fn js_whitespace(character: char) -> bool {
    character == '\u{feff}' || (character.is_whitespace() && character != '\u{85}')
}

pub(crate) fn trim(text: &str) -> &str {
    text.trim_matches(js_whitespace)
}

pub(crate) fn ascii_slug(text: &str, preserved: &str) -> String {
    slug(text, |ch| {
        ch.is_ascii_alphanumeric() || preserved.contains(ch)
    })
}

pub(crate) fn slug(text: &str, keep: impl Fn(char) -> bool) -> String {
    let mut result = String::new();
    let mut replacing = false;
    for character in text.to_lowercase().chars() {
        if keep(character) {
            result.push(character);
            replacing = false;
        } else if !replacing {
            result.push('-');
            replacing = true;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn keel_ancestor_precedes_nearer_git_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = canonicalize(temp.path()).unwrap();
        let nested = root.join("worktree/deep");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(discover(&nested).unwrap(), nested);
        fs::write(nested.parent().unwrap().join(".git"), "gitdir: elsewhere").unwrap();
        assert_eq!(discover(&nested).unwrap(), nested.parent().unwrap());
        fs::create_dir(root.join(".keel")).unwrap();
        assert_eq!(discover(&nested).unwrap(), nested.parent().unwrap());
        fs::write(root.join(".keel/config.yaml"), "version: 1").unwrap();
        assert_eq!(discover(&nested).unwrap(), root);
        assert_eq!(
            select_root(&nested, true, true).unwrap().path,
            nested.parent().unwrap()
        );
        assert_eq!(
            resolve(&nested, Path::new(".././file")).unwrap(),
            root.join("worktree/file")
        );
    }

    #[test]
    fn implicit_boundaries_reject_home_and_filesystem_roots() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let nested = home.join("nested");
        fs::create_dir_all(home.join(".keel")).unwrap();
        fs::write(home.join(".keel/config.yaml"), "version: 1").unwrap();
        fs::create_dir_all(&nested).unwrap();
        assert!(find_repo_with(&nested, false, Some(&home), &[]).is_none());
        assert_eq!(
            find_repo_with(&home, true, Some(&home), &[]),
            Some(home.as_path())
        );
        assert!(find_repo_with(&nested, false, None, &[home]).is_none());
        let drive = temp.path().ancestors().last().unwrap();
        assert!(find_repo_with(drive, false, None, &[]).is_none());
    }

    #[test]
    fn unmarked_directory_can_only_be_read_as_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let path = canonicalize(temp.path()).unwrap();
        assert!(select_root(&path, false, false).unwrap().fallback);
        assert!(select_root(&path, false, true).is_err());
    }
}
