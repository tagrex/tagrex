//! #1093, criteria 6 and 7 on a nearly full APFS image: the rollback of files whose
//! blocks a clone shares. To write into such a file takes new blocks, also for the old
//! bytes, and there can be too few.
//!
//! So a complete file is not touched then: it has exactly the bytes that the batch gave
//! it. The message says that not everything is back, the batch stays, and its undo
//! gives the old bytes when there is room.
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

const FORMATS: [Format; 7] = [
    Format::M4a,
    Format::MonkeysAudio,
    Format::Mp3,
    Format::Opus,
    Format::Aiff,
    Format::Wav,
    Format::Flac,
];

#[test]
fn c6_c7_a_rollback_with_clones_and_little_room_touches_no_complete_file() {
    let disk = Disk::new(Fs::Apfs, "rollback");
    let mut wrong = Vec::new();
    let mut kept = 0;
    for format in FORMATS {
        let case = comments(format, 2 * MIB);
        for room in [2 * MIB, 5 * MIB / 2, 4 * MIB] {
            kept += case.roll_back(&disk, room, None, &mut wrong);
        }
    }
    println!("{kept} files kept the bytes of the batch");
    assert_none(&wrong);
}
