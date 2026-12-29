//! #1093, criteria 5 and 6 at the edge of the room, on an APFS image of 40 MB. The
//! numbers in the names are the acceptance criteria of the issue.
//!
//! Only macOS makes a disk image without administrator rights.
#![cfg(target_os = "macos")]

mod audio_harness;
#[path = "../../core/tests/low_room/mod.rs"]
mod low_room;
mod low_room_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use audio_harness::Format;
use low_room::*;
use low_room_harness::*;
use tagrex_core::journal::VecJournal;
use tagrex_core::plan::{ChangePlan, Executor};

/// The room that a write needs besides the size of the file (#1093).
const SPARE: u64 = 16 * MIB;

fn apply(disk: &Disk, plan: &ChangePlan) -> Result<(), String> {
    let mut journal = VecJournal::new();
    let result = Executor::apply(plan, &mut journal, std::slice::from_ref(&disk.dir));
    result.map(drop).map_err(|error| error.to_string())
}

/// The bytes that one apply and one undo make of a file: a rollback writes the old
/// values again, and does not keep the padding that another program made.
fn settled(own: &Journal, format: Format, bytes: &[u8]) -> Vec<u8> {
    let dir = std::fs::canonicalize(&own.0).unwrap();
    let path = dir.join(format.file_name());
    std::fs::write(&path, bytes).unwrap();
    let mut journal = VecJournal::new();
    let roots = std::slice::from_ref(&dir);
    let batch = Executor::apply(&comment(&path, 9000), &mut journal, roots).unwrap();
    Executor::undo(&mut journal, batch.id, roots).unwrap();
    std::fs::read(&path).unwrap()
}

/// The text just fits or just does not. A success is one after the reconnect too,
/// and after an error the file has its old bytes. The system can take data here that
/// it cannot store later.
#[test]
fn c5_a_success_at_the_edge_of_the_room_is_stored() {
    let own = Journal::new("edge");
    let own_dir = std::fs::canonicalize(&own.0).unwrap();
    let mut wrong = Vec::new();
    let size = 2 * MIB;
    let (mut good, mut bad) = (0, 0);
    let disk = Disk::new(Fs::Apfs, "edge-disk");
    for (format, clone) in [
        (Format::Mp3, true),
        (Format::Mp3, false),
        (Format::Aiff, true),
    ] {
        let bytes = settled(&own, format, &audio_of(format, size, 1));
        let name = format.file_name();
        for less in [3 * MIB, MIB, MIB / 4] {
            let context = format!("{format:?}, clone: {clone}, {} KB", less / 1024);
            for name in disk.names() {
                std::fs::remove_file(disk.dir.join(name)).unwrap();
            }
            disk.make_room();
            let path = disk.file(&name, &bytes);
            let other = clone.then(|| disk.clone_of(&path, &format!("copy {name}")));
            let room = disk.leave(SPARE + size + MIB);
            // A clone gets blocks of its own for all of the file.
            let takes = if clone { size } else { 0 };
            let plan = comment(&path, room - takes - less);
            let result = apply(&disk, &plan);
            disk.reconnect();
            let now = std::fs::read(&path).unwrap();
            let expected = match &result {
                Err(_) => {
                    bad += 1;
                    bytes.clone()
                }
                Ok(()) => {
                    good += 1;
                    let twin = own_dir.join(&name);
                    std::fs::write(&twin, &bytes).unwrap();
                    let mut plan = plan;
                    plan.changes[0].path = twin.clone();
                    let mut journal = VecJournal::new();
                    Executor::apply(&plan, &mut journal, std::slice::from_ref(&own_dir)).unwrap();
                    std::fs::read(&twin).unwrap()
                }
            };
            // A disk without a free block takes no cut: see `low_room_disks.rs`.
            let too_long = result.is_err() && now.starts_with(&expected);
            if now != expected && !too_long {
                let difference = difference(&expected, &now);
                wrong.push(format!("{context}, {result:?}: {difference}"));
            }
            if let Some(other) = other {
                if std::fs::read(&other).unwrap() != bytes {
                    wrong.push(format!("{context}: the other clone"));
                }
                std::fs::remove_file(other).unwrap();
            }
        }
    }
    println!("{good} writes were done, {bad} were not");
    assert!(good > 0 && bad > 0, "{good} done, {bad} not");
    assert_none(&wrong);
}
