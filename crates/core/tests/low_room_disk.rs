//! The disk images of the tests of #1093 (#1094): a disk that something still uses is
//! disconnected a bit later, and no image stays attached after a test.
//!
//! `hdiutil detach` can take the volume away and then not eject the disk ("Resource
//! busy"). Here that is made on purpose, by a thread that has the raw device open.
//!
//! Only macOS makes a disk image without administrator rights.
#![cfg(target_os = "macos")]

mod low_room;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use low_room::*;

/// How long the device is in use.
const BUSY: Duration = Duration::from_secs(2);

fn device(image: &Path) -> Option<String> {
    device_of(image).unwrap()
}

/// A listing of three images, of which the first one has no device, and the second one
/// has no line for its path.
#[test]
fn the_device_of_another_image_is_not_taken() {
    let line = "=".repeat(48);
    let info = format!(
        "framework       : 700\n\
         driver          : unknown\n\
         {line}\n\
         image-path      : /none/first.dmg\n\
         image-type      : read/write\n\
         {line}\n\
         image-type      : read/write\n\
         /dev/disk6\tGUID_partition_scheme\t\n\
         /dev/disk6s1\tApple_HFS\t/Volumes/Another\n\
         {line}\n\
         image-path      : /none/third : x.dmg\n\
         image-alias     : /none/third : x.dmg\n\
         /dev/disk17\tGUID_partition_scheme\t\n\
         /dev/disk18\tEF57347C-0000-11AA-AA11-00306543ECAC\t\n\
         /dev/disk18s1\t41504653-0000-11AA-AA11-00306543ECAC\t/Volumes/Third\n"
    );
    let device = |image: &str| device_in(&info, Path::new(image));
    assert_eq!(device("/none/first.dmg"), None);
    assert_eq!(
        device("/none/third : x.dmg").as_deref(),
        Some("/dev/disk17")
    );
    assert_eq!(device("/none/x.dmg"), None);
    assert_eq!(device_in("", Path::new("/none/first.dmg")), None);
}

/// Have the raw device of the disk open for a while. Gives `None` where the user may
/// not open it.
fn keep_busy(disk: &Disk) -> Option<std::thread::JoinHandle<()>> {
    let raw = device(&disk.image()).unwrap();
    let raw = raw.replace("/dev/disk", "/dev/rdisk");
    let file = match std::fs::File::open(&raw) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("skipped: {raw}: {error}");
            return None;
        }
    };
    Some(std::thread::spawn(move || {
        std::thread::sleep(BUSY);
        drop(file);
    }))
}

#[test]
fn a_busy_disk_is_disconnected_when_it_is_free() {
    for fs in ALL_FS {
        let disk = Disk::new(fs, "busy");
        let path = disk.file("a", b"some bytes");
        let start = Instant::now();
        let Some(busy) = keep_busy(&disk) else {
            return;
        };
        disk.reconnect();
        // It cannot be disconnected before.
        assert!(start.elapsed() >= BUSY, "{fs:?}: {:?}", start.elapsed());
        busy.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"some bytes", "{fs:?}");
        disk.file("b", b"more bytes");
        disk.reconnect();
        assert_eq!(disk.names(), ["a", "b"], "{fs:?}");
    }
}

/// An earlier try ejected the disk, or somebody else did.
#[test]
fn a_disk_that_is_gone_already_is_connected_again() {
    let disk = Disk::new(Fs::HfsPlus, "gone");
    let path = disk.file("a", b"some bytes");
    let detach = |disk: &Disk| {
        let image = disk.image();
        // One try can find the disk busy.
        wait_for("disk that is ejected", || {
            let Some(device) = device(&image) else {
                return true;
            };
            let mut hdiutil = Command::new("hdiutil");
            let done = hdiutil.args(["detach", &device]).output().unwrap();
            if !done.status.success() {
                eprintln!("{done:?}");
            }
            device_of(&image) == Ok(None)
        });
    };
    detach(&disk);
    assert!(!path.exists());
    disk.reconnect();
    assert_eq!(std::fs::read(&path).unwrap(), b"some bytes");
    detach(&disk);
    let image = disk.image();
    drop(disk);
    assert!(!image.exists());
}

/// Also when the disk is busy at that time, and when its volume is gone already.
#[test]
fn a_test_that_panics_leaves_no_disk() {
    for fs in [Fs::HfsPlus, Fs::Apfs] {
        for unmounted in [false, true] {
            let mut image = PathBuf::new();
            let mut busy = None;
            let result = catch_unwind(AssertUnwindSafe(|| {
                let disk = Disk::new(fs, "panic");
                image = disk.image();
                busy = keep_busy(&disk);
                if unmounted && busy.is_some() {
                    let mut hdiutil = Command::new("hdiutil");
                    let done = hdiutil.arg("detach").arg(&disk.mount).output().unwrap();
                    assert!(!done.status.success(), "the disk is not busy");
                }
                panic!("a test that fails");
            }));
            let panic = result.unwrap_err();
            assert_eq!(panic.downcast_ref(), Some(&"a test that fails"), "{fs:?}");
            assert_eq!(device(&image), None, "{fs:?}, unmounted: {unmounted}");
            assert!(!image.exists(), "{fs:?}, unmounted: {unmounted}");
            if let Some(busy) = busy {
                busy.join().unwrap();
            }
        }
    }
}
