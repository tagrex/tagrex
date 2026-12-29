//! #1093, criterion 9: with enough room each write gives the same bytes as before,
//! and the file keeps its mode, its hard links and its extended attributes.
//!
//! "Before" is version 1.20.0: `low_room_writes/1.20.0.txt` has the length and the
//! SHA-256 of what it made of each file. An MKA is compared by what is read from
//! it, because each write gives its images new numbers.

mod low_room_writes;
mod lyrics_fixture;
mod mka_fixture;

use std::path::{Path, PathBuf};

use low_room_writes::*;
use sha2::{Digest, Sha256};
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::TagEngine;
use tagrex_core::plan::Executor;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = mka_fixture::temp_path("same-bytes", name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(std::fs::canonicalize(dir).unwrap())
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn digest(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap();
    if path.extension().unwrap() == "mka" {
        let tags = TagEngine::read(path).unwrap().tags;
        let covers = TagEngine::read_covers(path).unwrap();
        let read = format!("{tags:?} {covers:?}");
        return format!("{} bytes, read {}", bytes.len(), hex(read.as_bytes()));
    }
    format!("{} bytes, {}", bytes.len(), hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The apply and the undo of each write.
#[test]
fn c9_each_write_gives_the_bytes_of_1_20_0() {
    let folder = Folder::new("bytes");
    let mut now = Vec::new();
    for write in writes() {
        let path = folder.file(&write.file, &write.bytes);
        let mut journal = VecJournal::new();
        let roots = [folder.0.clone()];
        let plan = plan(vec![write.action.change(&path)]);
        let batch = Executor::apply(&plan, &mut journal, &roots)
            .unwrap_or_else(|error| panic!("{}: {error}", write.name));
        assert!(
            std::fs::read(&path).unwrap() != write.bytes,
            "{}",
            write.name
        );
        now.push(format!("{}, apply: {}", write.name, digest(&path)));
        Executor::undo(&mut journal, batch.id, &roots)
            .unwrap_or_else(|error| panic!("{}, undo: {error}", write.name));
        assert!(journal.batches().unwrap().is_empty());
        now.push(format!("{}, undo: {}", write.name, digest(&path)));
        std::fs::remove_file(&path).unwrap();
    }
    let before: Vec<&str> = include_str!("low_room_writes/1.20.0.txt").lines().collect();
    let other: Vec<_> = now
        .iter()
        .filter(|line| !before.contains(&line.as_str()))
        .collect();
    assert!(
        now == before,
        "{} of {} differ:\n{}",
        other.len(),
        before.len(),
        other
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    );
}

/// Each write goes through a symbolic link to a file with a second name, other
/// permissions than usual and an extended attribute.
#[cfg(unix)]
#[test]
fn c9_the_file_keeps_its_mode_links_and_attributes() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let mut wrong = Vec::new();
    let mut attributes = 0;
    for write in writes() {
        let folder = Folder::new("attributes");
        let path = folder.file(&write.file, &write.bytes);
        let second = folder.0.join("second name");
        std::fs::hard_link(&path, &second).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let has_attribute = attribute::set(&path);
        attributes += usize::from(has_attribute);
        let before = std::fs::metadata(&path).unwrap();
        let mut journal = VecJournal::new();
        let roots = [folder.0.clone()];
        let plan = plan(vec![write.action.change(&path)]);
        let mut check = |step: &str| {
            let now = std::fs::metadata(&path).unwrap();
            for (what, good) in [
                ("the same file", now.ino() == before.ino()),
                ("the hard link", now.nlink() == 2),
                ("the mode", now.mode() == before.mode()),
                (
                    "the owner",
                    (now.uid(), now.gid()) == (before.uid(), before.gid()),
                ),
                (
                    "the attribute",
                    !has_attribute || attribute::is_there(&path),
                ),
                (
                    "the bytes under the other name",
                    std::fs::read(&second).unwrap() == std::fs::read(&path).unwrap(),
                ),
                (
                    "no other files",
                    std::fs::read_dir(&folder.0).unwrap().count() == 2,
                ),
            ] {
                if !good {
                    wrong.push(format!("{}, {step}: {what}", write.name));
                }
            }
        };
        let batch = Executor::apply(&plan, &mut journal, &roots).unwrap();
        check("apply");
        Executor::undo(&mut journal, batch.id, &roots).unwrap();
        check("undo");
    }
    if cfg!(target_os = "macos") {
        assert!(attributes > 0, "no file had an attribute");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[cfg(unix)]
mod attribute {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const NAME: &CStr = c"user.tagrex.test";
    const VALUE: &[u8] = b"kept";

    fn name_of(path: &Path) -> CString {
        CString::new(path.as_os_str().as_bytes()).unwrap()
    }

    /// `false` when the file system has no attributes.
    pub fn set(path: &Path) -> bool {
        let path = name_of(path);
        let (name, value) = (NAME.as_ptr(), VALUE.as_ptr().cast());
        // SAFETY: the pointers and the length are of values that live here.
        #[cfg(target_os = "macos")]
        let done = unsafe { libc::setxattr(path.as_ptr(), name, value, VALUE.len(), 0, 0) };
        #[cfg(not(target_os = "macos"))]
        let done = unsafe { libc::setxattr(path.as_ptr(), name, value, VALUE.len(), 0) };
        done == 0
    }

    pub fn is_there(path: &Path) -> bool {
        let path = name_of(path);
        let mut value = [0u8; 16];
        let (name, into) = (NAME.as_ptr(), value.as_mut_ptr().cast());
        // SAFETY: as above.
        #[cfg(target_os = "macos")]
        let len = unsafe { libc::getxattr(path.as_ptr(), name, into, 16, 0, 0) };
        #[cfg(not(target_os = "macos"))]
        let len = unsafe { libc::getxattr(path.as_ptr(), name, into, 16) };
        usize::try_from(len).is_ok_and(|len| &value[..len] == VALUE)
    }
}
