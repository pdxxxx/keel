use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

pub(super) type Cache = HashMap<String, Option<String>>;

fn local_absolute(path: &str) -> Option<PathBuf> {
    // Never turn a transcript's UNC, device, drive-relative, or remote URI
    // into an OS call. A verbatim DOS drive spelling is safe to de-prefix.
    #[cfg(windows)]
    let path = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
        .unwrap_or(path);
    #[cfg(windows)]
    if !matches!(path.as_bytes(), [letter,b':',b'/' | b'\\',..] if letter.is_ascii_alphabetic()) {
        return None;
    }
    #[cfg(not(windows))]
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') {
        return None;
    }
    let path = PathBuf::from(path);
    path.is_absolute().then_some(path)
}

#[cfg(windows)]
fn local_volume(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    let wide = root
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: wide is held through the call and ends with UTF-16 NUL.
    matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3 | 6)
}

fn lexical(path: &Path) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                if !clean.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => clean.push(other),
        }
    }
    Some(clean)
}

fn reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn safe_component(component: &std::ffi::OsStr) -> bool {
    #[cfg(windows)]
    {
        let name = component.to_string_lossy();
        let device = name
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        !name.contains([':', '\0'])
            && !name.ends_with([' ', '.'])
            && !matches!(
                device.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            && !((device.starts_with("COM") || device.starts_with("LPT"))
                && device[3..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_digit() || "¹²³".contains(ch)))
    }
    #[cfg(not(windows))]
    {
        !component.to_string_lossy().contains('\0')
    }
}

pub(super) fn resolve(raw: &str, allowed: impl Fn(&Path) -> bool) -> Option<String> {
    let decoded = super::decode_raw_path(raw)?;
    let mut current = local_absolute(&decoded)?;
    if current
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        // Do not change the meaning of a symlink followed by '..'.
        return None;
    }
    for _ in 0..12 {
        if !allowed(&current) {
            return None;
        }
        #[cfg(windows)]
        if !local_volume(&current) {
            return None;
        }
        let mut prefix = PathBuf::new();
        let mut parts = current.components();
        let mut redirect = None;
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                prefix.push(part);
                continue;
            };
            if !safe_component(name) {
                return None;
            }
            prefix.push(name);
            let meta = std::fs::symlink_metadata(&prefix).ok()?;
            if reparse(&meta) {
                let target = std::fs::read_link(&prefix).ok()?;
                let absolute = if target.is_absolute() {
                    local_absolute(target.to_str()?)?
                } else {
                    // Windows rooted or drive-relative links are not ordinary relative targets.
                    if target.has_root()
                        || target
                            .components()
                            .any(|p| matches!(p, Component::Prefix(_)))
                    {
                        return None;
                    }
                    prefix.parent()?.join(target)
                };
                redirect = Some(lexical(&absolute.join(parts.as_path()))?);
                break;
            }
        }
        if let Some(next) = redirect {
            current = next;
        } else {
            // The component walk already rejected UNC/device paths and
            // followed only checked reparse targets. OS canonicalization here
            // expands an existing local short (8.3) name.
            return super::normalized_path(std::fs::canonicalize(current).ok()?.to_str()?);
        }
    }
    None
}
