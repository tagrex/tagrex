//! #1093, criteria 6 and 7 on a nearly full APFS image: the rollback of
//! `low_room_rollback.rs` when the folder for temporary files is on the same disk. The
//! disk of the system is often the one that is nearly full.
//!
//! That folder is one for the whole program, so there is only one test here.
//!
//! Only macOS makes a disk image without administrator rights.
#![cfg(target_os = "macos")]

mod audio_harness;
#[path = "../../core/tests/low_room/mod.rs"]
mod low_room;
mod low_room_harness;
mod low_room_rollback_cases;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use audio_harness::Format;
use low_room::*;
use low_room_harness::assert_none;
use low_room_rollback_cases::{comments, covers_removed};

const FORMATS: [Format; 4] = [Format::Opus, Format::Flac, Format::Mp3, Format::M4a];

const ROOM: u64 = 15 * MIB / 4;

/// The undo writes the images again, so it needs room for all of them.
const DISK: &str = "80m";

#[test]
fn c6_c7_a_rollback_with_the_temporary_files_on_the_full_disk_touches_no_complete_file() {
    let disk = Disk::of_size(Fs::Apfs, "rollback-temp", DISK);
    let temp = disk.mount.join("temporary");
    std::fs::create_dir(&temp).unwrap();
    let mut wrong = Vec::new();
    let mut kept = 0;
    for format in FORMATS {
        for case in [comments(format, MIB), covers_removed(format, MIB, 2 * MIB)] {
            kept += case.roll_back(&disk, ROOM, Some(&temp), &mut wrong);
        }
    }
    println!("{kept} files kept the bytes of the batch");
    assert_none(&wrong);
}
