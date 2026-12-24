//! File-system helpers shared across the app.
//!
//! [`write_atomic`] is the one way the app writes a whole file that must
//! appear complete or not at all (folders that must appear whole go
//! through the backup crate's restore engine instead); [`stage`] is its
//! first half, for a caller that decides after the write whether the file
//! is to be replaced.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// How many fresh temporary names [`write_atomic`] tries before giving up.
const TEMP_TRIES: u32 = 1000;

/// The temporary sibling `.<name>.ostmp-<pid>-<n>` of `path`.
fn temp_name(path: &Path, n: u32) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} does not end in a file name", path.display()),
        )
    })?;
    let mut temp = std::ffi::OsString::from(".");
    temp.push(name);
    temp.push(format!(".ostmp-{}-{n}", std::process::id()));
    Ok(path.with_file_name(temp))
}

/// A new temporary file beside `path`, opened with `create_new`: a name
/// that already exists (anyone's file or folder) is skipped, never reused,
/// truncated or deleted.
fn create_temp(path: &Path) -> io::Result<(PathBuf, fs::File)> {
    for n in 0..TEMP_TRIES {
        let temp = temp_name(path, n)?;
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => return Ok((temp, file)),
            // Windows answers "access denied" for `create_new` over an
            // existing folder, so anything that exists counts as taken.
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists
                    || fs::symlink_metadata(&temp).is_ok() => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "no free temporary name beside {} (tried {TEMP_TRIES})",
            path.display()
        ),
    ))
}

/// Write `bytes` to `path` so that `path` holds either its old content or
/// all of `bytes`, never a part: the bytes go to a fresh temporary sibling
/// (`.<name>.ostmp-<pid>-<n>`, created with `create_new`), are flushed to
/// disk, and the temporary file is renamed onto `path`, which replaces an
/// existing file. On failure only that temporary file is removed. The
/// parent folder must exist.
///
/// # Errors
/// The file system's error (the temporary file is gone by then).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    stage(path, bytes)?.commit()
}

/// The first half of [`write_atomic`], for a caller that decides only
/// after the slow part whether the file is to be replaced: `bytes` are
/// written to a fresh temporary sibling and flushed to disk, and nothing
/// at `path` changes until [`Staged::commit`]. A [`Staged`] dropped
/// without a commit removes its temporary file.
///
/// # Errors
/// The file system's error (the temporary file is gone by then).
pub fn stage(path: &Path, bytes: &[u8]) -> io::Result<Staged> {
    let (temp, mut file) = create_temp(path)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let staged = Staged {
        temp: Some(temp),
        path: path.to_path_buf(),
    };
    // On failure the drop removes the temporary file.
    written.map(|()| staged)
}

/// A whole file written beside its place, waiting to be put there
/// ([`stage`]).
#[derive(Debug)]
pub struct Staged {
    /// The temporary file, until it was renamed or removed.
    temp: Option<PathBuf>,
    path: PathBuf,
}

impl Staged {
    /// Rename the temporary file onto the path (a quick step: the bytes
    /// are already on disk), replacing an existing file.
    ///
    /// # Errors
    /// The file system's error (the temporary file is gone by then).
    pub fn commit(mut self) -> io::Result<()> {
        let Some(temp) = self.temp.take() else {
            return Ok(());
        };
        let result = fs::rename(&temp, &self.path);
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(temp) = self.temp.take() {
            let _ = fs::remove_file(temp);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A fresh folder of this test's own under the system temp folder.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-fsutil-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn write_atomic_replaces_whole_and_leaves_no_temp() {
        let dir = scratch("replace");
        let path = dir.join("program.tar");
        write_atomic(&path, b"first version, longer than the second").unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"first version, longer than the second"
        );
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        write_atomic(&path, b"").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"");
        assert_eq!(listing(&dir), vec!["program.tar".to_owned()]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_staged_file_changes_nothing_until_committed_and_leaves_nothing_when_dropped() {
        let dir = scratch("staged");
        let path = dir.join("copy.ostation");
        write_atomic(&path, b"old").unwrap();
        // Staged: the bytes are beside the file, the file is as it was.
        let staged = stage(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(listing(&dir).len(), 2);
        staged.commit().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(listing(&dir), vec!["copy.ostation".to_owned()]);
        // Dropped without a commit: the file stays, no temporary is left.
        drop(stage(&path, b"never").unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(listing(&dir), vec!["copy.ostation".to_owned()]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_atomic_skips_existing_temp_name() {
        let dir = scratch("skip");
        let path = dir.join("out.tar");
        // Someone's file and folder hold the first two temporary names.
        let first = temp_name(&path, 0).unwrap();
        let second = temp_name(&path, 1).unwrap();
        fs::write(&first, b"keep me").unwrap();
        fs::create_dir(&second).unwrap();
        write_atomic(&path, b"payload").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"payload");
        assert_eq!(fs::read(&first).unwrap(), b"keep me");
        assert!(second.is_dir());
        // Nothing else is left beside them.
        let pid = std::process::id();
        let mut want = vec![
            format!(".out.tar.ostmp-{pid}-0"),
            format!(".out.tar.ostmp-{pid}-1"),
            "out.tar".to_owned(),
        ];
        want.sort();
        assert_eq!(listing(&dir), want);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_atomic_failure_removes_only_its_own_temp() {
        let dir = scratch("fail");
        // The target is a folder with content: the rename cannot replace
        // it, so the write fails and the folder stays as it was.
        let path = dir.join("busy");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("inside.txt"), b"untouched").unwrap();
        let first = temp_name(&path, 0).unwrap();
        fs::write(&first, b"keep me").unwrap();
        assert!(write_atomic(&path, b"payload").is_err());
        assert_eq!(fs::read(path.join("inside.txt")).unwrap(), b"untouched");
        assert_eq!(fs::read(&first).unwrap(), b"keep me");
        let pid = std::process::id();
        let mut want = vec![format!(".busy.ostmp-{pid}-0"), "busy".to_owned()];
        want.sort();
        assert_eq!(listing(&dir), want);
        // A path with no file name is refused before anything is written.
        assert!(write_atomic(Path::new("/"), b"x").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
