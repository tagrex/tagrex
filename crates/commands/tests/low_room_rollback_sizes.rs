//! #1093, criteria 6 and 7 on a nearly full APFS image: the rollback of
//! `low_room_rollback.rs` for files of other sizes and with more room.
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
use low_room_rollback_cases::comments;

const KIB: u64 = 1024;

/// Rooms that are near what a write into a file with shared blocks takes: it can seem
/// to work while the disk does not have the bytes.
#[test]
fn c6_c7_a_rollback_with_clones_and_more_than_the_size_touches_no_complete_file() {
    let disk = Disk::new(Fs::Apfs, "rollback-sizes");
    let mut wrong = Vec::new();
    let mut kept = Vec::new();
    for format in [Format::Mp3, Format::Flac] {
        for (size, rooms) in [
            (200 * KIB, &[2560 * KIB, 2816 * KIB][..]),
            (MIB, &[3891 * KIB, 4403 * KIB]),
            (2 * MIB, &[5 * MIB, 6 * MIB, 8 * MIB]),
        ] {
            let case = comments(format, size);
            for &room in rooms {
                let files = case.roll_back(&disk, room, None, &mut wrong);
                kept.push((case.name.clone(), room / KIB, files));
            }
        }
    }
    println!("files that kept the bytes of the batch: {kept:?}");
    assert_none(&wrong);
}
