//! #1093, criterion 7 on APFS around its limit of 16 MiB and 6 times the size of the
//! file with its old images. With more room the files of a batch that stopped come
//! back, also when a clone shares their blocks. With less room they are not touched.
//! Each file counts for itself.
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
use low_room_harness::{assert_none, audio_of};
use low_room_rollback_cases::{comments, covers_removed, long_comments, Case};

const FORMATS: [Format; 7] = [
    Format::M4a,
    Format::MonkeysAudio,
    Format::Mp3,
    Format::Opus,
    Format::Aiff,
    Format::Wav,
    Format::Flac,
];

/// Roll `case` back with this room, for which it is clear what files 1 and 2 have.
fn check(disk: &Disk, case: &Case, room: u64, kept: [bool; 2], wrong: &mut Vec<String>) {
    let name = &case.name;
    // What the disk states can be some hundred KB more or less.
    for room in [room - MIB / 2, room + MIB / 2] {
        let keeps = [0, 1].map(|n| case.keeps(n, room));
        assert_eq!(keeps, kept.map(Some), "{name}, {room} bytes");
    }
    case.roll_back(disk, room, None, wrong);
}

#[test]
fn c7_with_more_room_than_the_limit_the_files_come_back() {
    let disk = Disk::of_size(Fs::Apfs, "rollback-enough", "160m");
    let mut wrong = Vec::new();
    for format in FORMATS {
        let case = comments(format, MIB).with_a_locked_file();
        check(&disk, &case, 36 * MIB, [false; 2], &mut wrong);
    }
    for format in [Format::Opus, Format::Mp3] {
        // Of 1 MiB, and of 3 MiB with the image.
        let case = covers_removed(format, MIB, 2 * MIB).with_a_locked_file();
        check(&disk, &case, 60 * MIB, [false; 2], &mut wrong);
    }
    assert_none(&wrong);
}

#[test]
fn c7_with_less_room_than_the_limit_no_complete_file_is_touched() {
    let disk = Disk::of_size(Fs::Apfs, "rollback-less", "160m");
    let mut wrong = Vec::new();
    for format in FORMATS {
        // The limit is 22 MiB.
        let case = comments(format, MIB).with_a_locked_file();
        check(&disk, &case, 20 * MIB, [true; 2], &mut wrong);
    }
    for format in [Format::Opus, Format::Flac, Format::Mp3, Format::M4a] {
        // The limit is 40 MiB, because the old image counts. Without it 22 MiB would
        // be enough.
        let case = covers_removed(format, MIB, 3 * MIB).with_a_locked_file();
        check(&disk, &case, 34 * MIB, [true; 2], &mut wrong);
    }
    assert_none(&wrong);
}

/// A small file comes back, and a large one of the same batch does not. The undo of
/// the batch gives the old bytes of both.
#[test]
fn c7_each_file_counts_for_itself() {
    let disk = Disk::of_size(Fs::Apfs, "rollback-mixed", "160m");
    let mut wrong = Vec::new();
    for format in [Format::Mp3, Format::Flac, Format::Opus] {
        for (sizes, kept) in [
            ([MIB / 5, 8 * MIB, MIB], [false, true]),
            ([8 * MIB, MIB / 5, MIB], [true, false]),
        ] {
            let name = format!("{format:?} of {sizes:?} bytes");
            let case = Case::new(name, format, long_comments, |n| {
                audio_of(format, sizes[n as usize - 1], n)
            });
            let case = case.with_a_locked_file();
            check(&disk, &case, 40 * MIB, kept, &mut wrong);
        }
    }
    assert_none(&wrong);
}
