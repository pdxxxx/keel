use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) fn random(bytes: &mut [u8; 16]) -> io::Result<()> {
    File::open("/dev/urandom")?.read_exact(bytes)
}

pub(super) fn local(_: &Path) -> bool {
    true
}

pub(super) fn open_dir(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    no_follow(&mut options);
    options.read(true).open(path)
}

pub(super) fn no_follow(options: &mut OpenOptions) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    options.custom_flags(0o400000);
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd"))]
    options.custom_flags(0x100);
}

pub(super) fn verify(file: &File, directory: bool) -> io::Result<()> {
    let meta = file.metadata()?;
    if directory && meta.is_dir() || !directory && meta.is_file() && meta.nlink() == 1 {
        return Ok(());
    }
    Err(io::ErrorKind::InvalidData.into())
}
