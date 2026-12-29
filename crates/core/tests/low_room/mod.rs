//! Disks with little room, for the tests of #1093.
//!
//! On macOS a [`Disk`] is a small disk image, made with `hdiutil` in the temporary
//! folder and removed at the end, also when a test fails. No test writes to a real
//! disk to fill it. The images of one test program take turns.
//!
//! On every system a file can be longer than the room of its disk, because the
//! system stores no zeros for a sparse file ([`longer_than_the_room`]). On macOS
//! that file is on an image too, so a write that should have been refused cannot
//! use up the memory or the disk of the computer.
//!
//! Shared by the tests of `tagrex-core` and `tagrex-commands`.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const MIB: u64 = 1024 * 1024;

/// The free bytes of the disk of `path`, asked without the app.
#[cfg(unix)]
pub fn room(path: &Path) -> u64 {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: the path and the structure live here.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        assert_eq!(libc::statvfs(path.as_ptr(), &mut stat), 0, "{path:?}");
        // The types of the two fields are not the same on all systems.
        #[allow(clippy::unnecessary_cast)]
        let bytes = stat.f_bavail as u64 * stat.f_frsize as u64;
        bytes
    }
}

#[cfg(not(unix))]
pub fn room(path: &Path) -> u64 {
    tagrex_core::model::TagEngine::free_room(path).expect("a local disk states its room")
}

/// Wait until `done`: a system can free the room of a removed file later.
pub fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(30), "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn temp(name: &str) -> PathBuf {
    let name = format!("tagrex-low-room-{}-{name}", std::process::id());
    let base = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::canonicalize(&base).unwrap()
}

/// A folder on a disk where the test can make files that are longer than the room.
pub struct Small {
    pub dir: PathBuf,
    #[cfg(target_os = "macos")]
    _disk: Disk,
}

impl Small {
    #[cfg(target_os = "macos")]
    pub fn new(name: &str) -> Self {
        let disk = Disk::new(Fs::Apfs, name);
        let dir = disk.dir.clone();
        Self { dir, _disk: disk }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn new(name: &str) -> Self {
        Self { dir: temp(name) }
    }
}

#[cfg(not(target_os = "macos"))]
impl Drop for Small {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Make the file longer than the free room of its disk, with zeros that take no
/// room. Gives the new length, or `None` where the disk has no such files.
pub fn longer_than_the_room(path: &Path) -> Option<u64> {
    // Other programs can free some room of a real disk during the test.
    let more = if cfg!(target_os = "macos") { 32 } else { 8192 };
    let len = room(path) + more * MIB;
    #[cfg(windows)]
    {
        let mut fsutil = std::process::Command::new("fsutil");
        fsutil.args(["sparse", "setflag"]).arg(path);
        if !fsutil.output().is_ok_and(|done| done.status.success()) {
            eprintln!("skipped: no sparse files here");
            return None;
        }
    }
    let file = std::fs::File::options().write(true).open(path).unwrap();
    if let Err(error) = file.set_len(len) {
        eprintln!("skipped: no file of {len} bytes: {error}");
        return None;
    }
    drop(file);
    assert!(room(path) < len, "the zeros take room");
    Some(len)
}

/// What a refusal must not change: the length, the first and the last bytes, and
/// the times. (Unix also has the time of the last change of anything.)
pub fn state(path: &Path) -> (u64, Vec<u8>, Vec<u8>, Vec<Option<i128>>) {
    use std::io::{Read, Seek, SeekFrom};
    let meta = std::fs::metadata(path).unwrap();
    let nanos = |time: std::io::Result<std::time::SystemTime>| {
        let since = time.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(since.as_nanos() as i128)
    };
    #[allow(unused_mut)]
    let mut times = vec![nanos(meta.modified()), nanos(meta.created())];
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        times.push(Some(
            i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()),
        ));
    }
    let part = 8 * MIB;
    let mut file = std::fs::File::open(path).unwrap();
    let (mut first, mut last) = (Vec::new(), Vec::new());
    file.by_ref().take(part).read_to_end(&mut first).unwrap();
    let rest = meta.len().saturating_sub(part);
    file.seek(SeekFrom::Start(rest)).unwrap();
    file.read_to_end(&mut last).unwrap();
    (meta.len(), first, last, times)
}

#[cfg(target_os = "macos")]
pub use image::*;

#[cfg(target_os = "macos")]
mod image {
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::{Mutex, MutexGuard};
    use std::time::Duration;

    use super::{room, temp, wait_for, MIB};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Fs {
        Apfs,
        HfsPlus,
        ExFat,
        Fat,
    }

    pub const ALL_FS: [Fs; 4] = [Fs::Apfs, Fs::HfsPlus, Fs::ExFat, Fs::Fat];

    static TURN: Mutex<()> = Mutex::new(());

    /// Wait until no other test has a disk.
    pub fn turn() -> MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A disk of 40 MB, or of another size. Files of a test go into `dir`.
    pub struct Disk {
        pub fs: Fs,
        pub mount: PathBuf,
        pub dir: PathBuf,
        base: PathBuf,
        _turn: Option<MutexGuard<'static, ()>>,
    }

    fn hdiutil(args: &[&str]) -> bool {
        let output = Command::new("hdiutil").args(args).output().unwrap();
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            eprintln!("hdiutil {args:?}: {}", error.trim());
        }
        output.status.success()
    }

    /// The image service can be busy for a moment.
    fn hdiutil_again(args: &[&str]) {
        for _ in 0..8 {
            if hdiutil(args) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        panic!("hdiutil {args:?} fails");
    }

    impl Disk {
        pub fn new(fs: Fs, name: &str) -> Self {
            Self::make(fs, name, "40m", Some(turn()))
        }

        /// A disk of `size`, for example `80m`.
        pub fn of_size(fs: Fs, name: &str, size: &str) -> Self {
            Self::make(fs, name, size, Some(turn()))
        }

        /// A disk for a test that has one already.
        pub fn beside_another(fs: Fs, name: &str) -> Self {
            Self::make(fs, name, "40m", None)
        }

        fn make(fs: Fs, name: &str, size: &str, turn: Option<MutexGuard<'static, ()>>) -> Self {
            let base = temp(name);
            let mount = base.join("disk");
            std::fs::create_dir(&mount).unwrap();
            let disk = Self {
                fs,
                dir: mount.join("Музыка"),
                mount,
                base,
                _turn: turn,
            };
            let system = match fs {
                Fs::Apfs => "APFS",
                Fs::HfsPlus => "HFS+",
                Fs::ExFat => "ExFAT",
                Fs::Fat => "MS-DOS",
            };
            let image = disk.image();
            let mut args = vec!["create", "-quiet", "-ov", "-size", size, "-fs", system];
            args.extend(["-volname", "TAGREX", &image]);
            hdiutil_again(&args);
            disk.attach();
            std::fs::create_dir(&disk.dir).unwrap();
            disk
        }

        fn image(&self) -> String {
            self.base.join("disk.dmg").to_str().unwrap().to_string()
        }

        fn attach(&self) {
            let mount = self.mount.to_str().unwrap();
            let args = ["attach", "-quiet", "-nobrowse", "-owners", "on"];
            hdiutil_again(&[&args[..], &["-mountpoint", mount, &self.image()]].concat());
        }

        /// Disconnect the disk and connect it again: what is read after it is what
        /// the disk has, not what the system still held in memory.
        pub fn reconnect(&self) {
            let mount = self.mount.to_str().unwrap();
            hdiutil_again(&["detach", "-quiet", mount]);
            self.attach();
        }

        pub fn room(&self) -> u64 {
            room(&self.mount)
        }

        pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }

        /// A second file with the same blocks, as Duplicate in Finder makes it.
        pub fn clone_of(&self, path: &Path, name: &str) -> PathBuf {
            let clone = self.dir.join(name);
            let mut cp = Command::new("cp");
            let done = cp.arg("-c").arg(path).arg(&clone).status().unwrap();
            assert!(done.success(), "cp -c");
            clone
        }

        fn filler(&self) -> PathBuf {
            self.mount.join("filler")
        }

        /// Remove what fills the disk.
        pub fn make_room(&self) {
            let filler = self.filler();
            if let Ok(meta) = std::fs::metadata(&filler) {
                std::fs::remove_file(&filler).unwrap();
                sync();
                // What the disk states before can be too much: a write that is not
                // stored yet does not count.
                wait_for("room after the filler is gone", || {
                    self.room() + MIB >= meta.len()
                });
                let mut last = 0;
                wait_for("room that stays the same", || {
                    let now = self.room();
                    std::mem::replace(&mut last, now) == now
                });
            }
        }

        /// Fill the disk so that it states about `bytes` of free room. Gives what
        /// it states: it can be some hundred KB more or less.
        pub fn leave(&self, bytes: u64) -> u64 {
            let start = std::time::Instant::now();
            let near = |now: u64| now.abs_diff(bytes) < MIB / 2;
            let mut stated = Vec::new();
            while start.elapsed() < Duration::from_secs(90) {
                self.make_room();
                sync();
                wait_for("room that a removed file had", || self.room() > bytes);
                let file = std::fs::File::create(self.filler()).unwrap();
                // The system can free the blocks of other files while the filler grows
                // and after it, and store what it still has in memory. So the room can
                // change later: more room is filled too, and with less room the filler
                // starts again, because a full disk may take no cut of it.
                let mut same = 0;
                while same < 5 && start.elapsed() < Duration::from_secs(90) {
                    let now = self.room();
                    stated.push(now);
                    let too_much = now.saturating_sub(bytes);
                    if too_much >= MIB / 8 {
                        same = 0;
                        // In steps: the disk can state more than it can store.
                        let step = if too_much > 4 * MIB {
                            too_much - 2 * MIB
                        } else {
                            too_much.min(MIB / 4)
                        };
                        if write_bytes(&file, step, MIB as usize).is_err() {
                            break;
                        }
                        file.sync_all().unwrap();
                    } else if near(now) {
                        same += 1;
                        std::thread::sleep(Duration::from_millis(10));
                    } else {
                        break;
                    }
                }
                if same == 5 {
                    return self.room();
                }
                drop(file);
                std::thread::sleep(Duration::from_millis(200));
            }
            let last = &stated[stated.len().saturating_sub(10)..];
            panic!("no room of {bytes} bytes, the disk states {last:?}");
        }

        /// Fill the disk until nothing more can be written.
        pub fn fill(&self) {
            let mut file = std::fs::File::options();
            let file = file.create(true).append(true).open(self.filler()).unwrap();
            for chunk in [MIB as usize, 65_536, 4096, 512] {
                while write_bytes(&file, chunk as u64, chunk).is_ok() {}
                let _ = file.sync_all();
            }
        }

        /// The names in `dir`, without what the system adds for its attributes.
        pub fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| !name.starts_with("._"))
                .collect();
            names.sort();
            names
        }
    }

    pub fn sync() {
        // SAFETY: a system call without arguments.
        unsafe { libc::sync() };
    }

    fn write_bytes(mut file: &std::fs::File, len: u64, chunk: usize) -> std::io::Result<()> {
        // Not zeros, so that no disk leaves them out.
        let bytes = vec![0xA5u8; chunk];
        let mut left = len as usize;
        while left > 0 {
            let part = left.min(chunk);
            file.write_all(&bytes[..part])?;
            left -= part;
        }
        Ok(())
    }

    impl Drop for Disk {
        fn drop(&mut self) {
            let mount = self.mount.to_str().unwrap();
            let gone = (0..3).any(|_| {
                let gone = hdiutil(&["detach", "-quiet", mount]);
                if !gone {
                    std::thread::sleep(Duration::from_millis(300));
                }
                gone
            }) || hdiutil(&["detach", "-quiet", "-force", mount]);
            if gone {
                let _ = std::fs::remove_dir_all(&self.base);
            }
        }
    }
}
