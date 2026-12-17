//! Atomic publication of cache files, shared by the on-disk caches.
//!
//! A file is written to a temporary file in its final directory (named with a leading dot, which
//! cache scans skip) and renamed into place, so a concurrent reader sees the old file, the new one
//! or none, never a partial one.

use std::io::Write as _;
use std::path::Path;

/// Writes `bytes` to `dir/name` atomically, creating `dir` when needed.
pub(crate) fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::Builder::new().prefix(&format!(".{name}.")).suffix(".tmp").tempfile_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(name)).map_err(|error| error.error)?;
    sync_directory(dir)
}

#[cfg(unix)]
fn sync_directory(dir: &Path) -> std::io::Result<()> {
    match std::fs::File::open(dir)?.sync_all() {
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => Ok(()),
        result => result,
    }
}

#[cfg(not(unix))]
fn sync_directory(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_replace_whole_files_and_leave_no_temporary_files() {
        let dir = tempfile::tempdir().expect("dir");
        let target = dir.path().join("nested");
        super::write(&target, "entry.json", b"first").expect("write");
        super::write(&target, "entry.json", b"second").expect("overwrite");
        assert_eq!(std::fs::read(target.join("entry.json")).expect("read"), b"second");
        assert_eq!(std::fs::read_dir(&target).expect("dir").count(), 1);
    }
}
