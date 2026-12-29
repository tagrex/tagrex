//! #1093, criterion 7 on APFS with large files: a batch writes new fields and another
//! image into files of 16 MiB with a cover of 1 MiB, of which each has a clone. The
//! limit of criterion 7 is about 118 MiB for them, so no complete file is touched here.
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
use low_room_rollback_cases::{fields_and_images, with_cover, Case};

const SIZE: u64 = 16 * MIB;

#[test]
fn c7_large_files_with_new_fields_and_images_are_not_touched() {
    let disk = Disk::of_size(Fs::Apfs, "rollback-large", "300m");
    let mut wrong = Vec::new();
    for format in [Format::Opus, Format::Mp3, Format::Flac] {
        let name = format!("{format:?} with new fields and images");
        let case = Case::new(name, format, fields_and_images, |n| {
            with_cover(format, SIZE, MIB, n)
        });
        let case = case.with_a_locked_file();
        for room in [12, 24, 36, 40] {
            assert_eq!(case.keeps(0, (room + 1) * MIB), Some(true));
            case.roll_back(&disk, room * MIB, None, &mut wrong);
        }
    }
    assert_none(&wrong);
}
