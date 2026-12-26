use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
    ptr::null_mut,
};

const FILE_STANDARD_INFO: u32 = 1;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
const FILE_SHARE_READ_WRITE: u32 = 3;

#[repr(C)]
#[derive(Default)]
struct FileStandardInfo {
    allocated: i64,
    size: i64,
    links: u32,
    deleting: u8,
    directory: u8,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetFileInformationByHandleEx(
        file: *mut c_void,
        class: u32,
        info: *mut c_void,
        size: u32,
    ) -> i32;
}

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptGenRandom(provider: *mut c_void, buffer: *mut u8, size: u32, flags: u32) -> i32;
}

pub(super) fn random(bytes: &mut [u8; 16]) -> io::Result<()> {
    if unsafe { BCryptGenRandom(null_mut(), bytes.as_mut_ptr(), 16, 2) } == 0 {
        Ok(())
    } else {
        Err(io::Error::other("Compact ID unavailable"))
    }
}

pub(super) fn local(path: &Path) -> bool {
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        || parts.any(|part| matches!(part, Component::Normal(name) if name.to_string_lossy().ends_with(['.', ' ']) || name.to_string_lossy().contains(':')))
    {
        return false;
    }
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    let wide: Vec<_> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3 | 6)
}

pub(super) fn open_dir(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(super) fn no_follow(options: &mut OpenOptions) {
    options
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ_WRITE);
}

pub(super) fn verify(file: &File, directory: bool) -> io::Result<()> {
    let mut info = FileStandardInfo::default();
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_STANDARD_INFO,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if crate::paths::linked_entry(&file.metadata()?)
        || info.deleting != 0
        || (info.directory != 0) != directory
        || (!directory && info.links != 1)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}
