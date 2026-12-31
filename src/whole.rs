//! Writing a file so that there is a whole one at every moment.
//!
//! A photograph that is written over in place is, for as long as that takes, a
//! photograph that does not exist: a disk that fills up, a battery that runs
//! out or a stick pulled out leaves a piece of it. So the new contents go into
//! a file of their own beside the old one and take its place when they are
//! complete and on the disk (ADR 0065).

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Put `bytes` in place of what the file at `path` holds, or leave it as it
/// was. A file that is not there is made.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    // The file itself, where the path is a link to it.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let beside = beside(path);
    let made = File::create(&beside).and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()));
    if let Err(error) = made {
        let _ = fs::remove_file(&beside);
        return Err(error).context("a copy could not be written beside it");
    }
    if take_the_place_of(path, &beside).is_ok() {
        return Ok(());
    }

    // Somebody has the file open and lets it be written but not replaced. The
    // copy stays where it is until the file is whole again.
    let mut file = match File::options().write(true).open(path) {
        Ok(file) => file,
        // The replacing got half-way, and the copy is all there is of it.
        Err(error) if !path.exists() => {
            return Err(error).with_context(|| format!("it was not put in its place, and the whole of it is in {}", beside.display()));
        }
        Err(error) => {
            let _ = fs::remove_file(&beside);
            return Err(error).context("it could not be replaced");
        }
    };
    file.write_all(bytes)
        .and_then(|()| file.set_len(bytes.len() as u64))
        .and_then(|()| file.sync_all())
        .with_context(|| format!("it was not written to its end, and the whole of it is in {}", beside.display()))?;
    let _ = fs::remove_file(&beside);
    Ok(())
}

/// Write a file that must not be there yet. `false` when it is.
///
/// The open itself refuses a name that is taken, so a check before it is a
/// courtesy and this is the one that holds. A write that fails part-way
/// removes what it left: a disk that fills up does not leave half a picture.
pub fn create(path: &Path, bytes: &[u8]) -> Result<bool> {
    let mut file = match File::options().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("creating {}", path.display())),
    };
    if let Err(error) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error).with_context(|| format!("writing {}", path.display()));
    }
    Ok(true)
}

/// A name no picture has, so that a viewer following the folder passes it by.
fn beside(path: &Path) -> PathBuf {
    let mut name = path.file_name().map_or_else(OsString::new, OsString::from);
    name.push(format!(".{}.nitid", std::process::id()));
    path.with_file_name(name)
}

/// As the shell's own programs do it: the file keeps when it was made, who may
/// read it, its attributes, and what Windows has put beside its contents.
#[cfg(windows)]
fn take_the_place_of(path: &Path, beside: &Path) -> Result<()> {
    use windows::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_ACL_ERRORS, REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
    use windows::core::HSTRING;

    // SAFETY: two paths that outlive the call.
    let replaced = unsafe {
        ReplaceFileW(
            &HSTRING::from(path),
            &HSTRING::from(beside),
            None,
            REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS,
            None,
            None,
        )
    };
    if replaced.is_err() && !path.exists() {
        // It was never there, or the first half of the replacing went through.
        fs::rename(beside, path)?;
        return Ok(());
    }
    Ok(replaced?)
}

#[cfg(not(windows))]
fn take_the_place_of(path: &Path, beside: &Path) -> Result<()> {
    if let Ok(there) = fs::metadata(path) {
        fs::set_permissions(beside, there.permissions())?;
    }
    Ok(fs::rename(beside, path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folder: &Path) -> Vec<String> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_file_is_replaced_and_nothing_is_left_beside_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("photo.jpg");
        for contents in [b"the first".as_slice(), b"and one longer than it", b"short"] {
            replace(&path, contents).unwrap();
            assert_eq!(fs::read(&path).unwrap(), contents);
            assert_eq!(names(folder.path()), ["photo.jpg"]);
        }
    }

    #[test]
    fn a_name_that_is_taken_is_not_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("photo.jpg");
        assert!(create(&path, b"the picture that was there").unwrap());
        assert!(!create(&path, b"another picture").unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"the picture that was there");
    }

    /// What the person would miss: when it was made, and the mark that a file
    /// came from the network, which Windows keeps beside its contents.
    #[cfg(windows)]
    #[test]
    fn a_replaced_file_keeps_what_windows_knows_of_it() {
        use std::os::windows::fs::FileTimesExt;
        use std::time::{Duration, SystemTime};

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("photo.jpg");
        fs::write(&path, b"before").unwrap();
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let times = fs::FileTimes::new().set_created(long_ago).set_modified(long_ago);
        File::options().write(true).open(&path).unwrap().set_times(times).unwrap();
        let beside_contents = folder.path().join("photo.jpg:Zone.Identifier");
        fs::write(&beside_contents, b"[ZoneTransfer]").unwrap();

        replace(&path, b"after").unwrap();
        let now = fs::metadata(&path).unwrap();
        assert_eq!(now.created().unwrap(), long_ago);
        assert!(now.modified().unwrap() > long_ago, "a changed file has to look changed");
        assert_eq!(fs::read(&beside_contents).unwrap(), b"[ZoneTransfer]");
    }

    /// Open in a program that lets it be written, but not taken away.
    #[cfg(windows)]
    #[test]
    fn a_file_somebody_has_open_is_written_where_it_is() {
        use std::os::windows::fs::OpenOptionsExt;
        const READ_AND_WRITE: u32 = 1 | 2;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("photo.jpg");
        fs::write(&path, b"the longer one that was there").unwrap();
        let held = File::options().read(true).share_mode(READ_AND_WRITE).open(&path).unwrap();
        replace(&path, b"shorter").unwrap();
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), b"shorter");
        assert_eq!(names(folder.path()), ["photo.jpg"]);
    }

    /// Refused, a file is what it was, and no copy of it is lying about.
    #[cfg(windows)]
    #[test]
    fn a_file_that_may_not_be_written_is_left_alone() {
        use std::os::windows::fs::OpenOptionsExt;
        const READ: u32 = 1;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("photo.jpg");
        fs::write(&path, b"mine").unwrap();
        let held = File::options().read(true).share_mode(READ).open(&path).unwrap();
        assert!(replace(&path, b"yours").is_err());
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), b"mine");

        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).unwrap();
        assert!(replace(&path, b"yours").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        assert_eq!(names(folder.path()), ["photo.jpg"]);
        #[expect(clippy::permissions_set_readonly_false, reason = "on Windows it is an attribute and nothing more")]
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();
    }
}
