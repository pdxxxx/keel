pub fn tempdir() -> tempfile::TempDir {
    #[cfg(windows)]
    let base = dunce::canonicalize(std::env::temp_dir()).unwrap();
    #[cfg(not(windows))]
    let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    tempfile::tempdir_in(base).unwrap()
}
