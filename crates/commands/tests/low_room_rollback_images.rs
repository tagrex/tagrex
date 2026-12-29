//! #1093, criteria 6 and 7 on a nearly full APFS image: the rollback of a batch that
//! removed images, so that the old files are longer than the ones that the batch wrote.
//!
//! The rule is that of `low_room_rollback.rs`.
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
use low_room_rollback_cases::covers_removed;

const FORMATS: [Format; 4] = [Format::Opus, Format::Flac, Format::Mp3, Format::M4a];

const ROOM: u64 = 15 * MIB / 4;

/// The undo writes the images again, so it needs room for all of them.
const DISK: &str = "80m";

#[test]
fn c6_c7_a_rollback_of_removed_images_touches_no_complete_file() {
    let disk = Disk::of_size(Fs::Apfs, "rollback-images", DISK);
    let mut wrong = Vec::new();
    let mut kept = 0;
    for format in FORMATS {
        for cover in [2 * MIB, 3 * MIB] {
            let case = covers_removed(format, MIB, cover);
            kept += case.roll_back(&disk, ROOM, None, &mut wrong);
        }
    }
    println!("{kept} files kept the bytes of the batch");
    assert_none(&wrong);
}
