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

    /// Gives what `hdiutil` printed. An error has the text for its cause, so no call here
    /// has `-quiet`, which hides it.
    fn hdiutil(args: &[&str]) -> Result<String, String> {
        let output = Command::new("hdiutil").args(args).output();
        let output = output.map_err(|error| format!("hdiutil: {error}"))?;
        let printed = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            return Ok(printed);
        }
        let error = String::from_utf8_lossy(&output.stderr);
        let error = format!("hdiutil {args:?}: {} {}", error.trim(), printed.trim());
        eprintln!("{error}");
        Err(error)
    }

    /// The device of the whole disk of an attached image, for example `/dev/disk7`, or
    /// `None` when the image is not attached.
    ///
    /// It is asked for each time and never kept: the system gives the number of a disk
    /// that is gone to the next one, which can be a disk of the user.
    pub fn device_of(image: &Path) -> Result<Option<String>, String> {
        Ok(device_in(&hdiutil(&["info"])?, image))
    }

    /// [`device_of`] in what `hdiutil info` printed: a part for each image, with a line of
    /// `=` in front of it.
    pub fn device_in(info: &str, image: &Path) -> Option<String> {
        let same = |path: &str| {
            let path = Path::new(path);
            path == image || std::fs::canonicalize(path).is_ok_and(|path| path == image)
        };
        let mut here = false;
        for line in info.lines() {
            if line.starts_with("===") {
                here = false;
            } else if let Some(path) = line.strip_prefix("image-path") {
                here = same(path.trim_start().trim_start_matches(':').trim());
            } else if here && line.starts_with("/dev/disk") {
                // The first one is the whole disk, and its volumes follow.
                return line.split_whitespace().next().map(str::to_string);
            }
        }
        None
    }

    fn device_number(path: &Path) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|meta| meta.dev())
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
            let mut args = vec!["create", "-ov", "-size", size, "-fs", system];
            args.extend(["-volname", "TAGREX", image.to_str().unwrap()]);
            // The image service can be busy for a moment.
            let created = (0..8).any(|n| {
                std::thread::sleep(Duration::from_secs(n.min(1)));
                hdiutil(&args).is_ok()
            });
            assert!(created, "no disk image, see the messages of hdiutil");
            disk.attach();
            std::fs::create_dir(&disk.dir).unwrap();
            disk
        }

        pub fn image(&self) -> PathBuf {
            self.base.join("disk.dmg")
        }

        /// Whether there is a disk at the mount point, and not only its empty folder.
        fn is_mounted(&self) -> bool {
            let disk = device_number(&self.mount);
            disk.is_some() && disk != device_number(&self.base)
        }

        fn attach(&self) {
            let image = self.image();
            // FAT and exFAT have no owners. With `on`, macOS 26 gives the disk to an
            // unknown user, and nobody else can write to it.
            let owners = match self.fs {
                Fs::Apfs | Fs::HfsPlus => "on",
                Fs::ExFat | Fs::Fat => "off",
            };
            let mut args = vec!["attach", "-nobrowse", "-owners", owners, "-mountpoint"];
            args.extend([self.mount.to_str().unwrap(), image.to_str().unwrap()]);
            for _ in 0..8 {
                if hdiutil(&args).is_ok() {
                    if self.is_mounted() && matches!(device_of(&image), Ok(Some(_))) {
                        return;
                    }
                    eprintln!("the image is attached, but not at {:?}", self.mount);
                }
                // An attach that failed can have made the device.
                let _ = self.detach(Duration::from_secs(5), false);
                std::thread::sleep(Duration::from_secs(1));
            }
            panic!("the disk image is not attached, see the messages of hdiutil");
        }

        /// Disconnect the disk completely: the image has no device after it.
        ///
        /// One try can take the volume away and then not eject the disk, because
        /// something still has the device open. There is no mount point to name then, so
        /// each try names the device. A disk that an earlier try did eject after all is
        /// gone, and that is what is asked for.
        fn detach(&self, patience: Duration, force: bool) -> Result<(), String> {
            let start = std::time::Instant::now();
            let image = self.image();
            loop {
                let error = match device_of(&image) {
                    Ok(None) if !self.is_mounted() => return Ok(()),
                    Ok(None) => format!("no device, but a disk at {:?}", self.mount),
                    Ok(Some(device)) => {
                        let mut args = vec!["detach", device.as_str()];
                        if force {
                            args.push("-force");
                        }
                        match hdiutil(&args) {
                            // The next round looks whether it is gone.
                            Ok(_) => format!("{device} is still there after its detach"),
                            Err(error) => error,
                        }
                    }
                    Err(error) => error,
                };
                if start.elapsed() > patience {
                    return Err(error);
                }
                if !matches!(device_of(&image), Ok(None)) {
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
        }

        /// Disconnect the disk and connect it again: what is read after it is what
        /// the disk has, not what the system still held in memory.
        pub fn reconnect(&self) {
            // Without force, which could hide a file that the app left open.
            if let Err(error) = self.detach(Duration::from_secs(60), false) {
                panic!("the disk is not disconnected: {error}");
            }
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
            // No panic in here: a test that failed comes here too.
            let gone = self
                .detach(Duration::from_secs(10), false)
                .or_else(|_| self.detach(Duration::from_secs(20), true));
            match gone {
                Ok(()) => {
                    let _ = std::fs::remove_dir_all(&self.base);
                }
                Err(error) => eprintln!("{:?} stays attached: {error}", self.image()),
            }
        }
    }
}
