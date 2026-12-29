//! #1093, criteria 5, 6, 7 and 9 on images of 40 MB with APFS. For the cases see
//! `low_room_cases`. The numbers in the names are the acceptance criteria of the
//! issue.
//!
//! Each file system has one test that does all its cases on one image, because the
//! images take the most time. An error names its criterion.
//!
//! Only macOS makes a disk image without administrator rights.
#![cfg(target_os = "macos")]

mod audio_harness;
#[path = "../../core/tests/write_limit/mod.rs"]
mod limit;
#[path = "../../core/tests/low_room/mod.rs"]
mod low_room;
mod low_room_cases;
mod low_room_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use low_room::*;
use low_room_cases::*;
use low_room_harness::assert_none;
use lyrics_harness::Entry;
use tagrex_core::model::{TagEngine, TagField};

#[test]
fn c5_c6_c7_on_apfs() {
    let mut batch = Batch::new(Fs::Apfs, false);
    what_a_success_stored(&mut batch);
    a_disk_that_gets_full(&mut batch, &[0, 2, 4]);
    room_that_comes_back(&mut batch);
    a_batch_that_stops(&mut batch);
    a_batch_with_a_locked_file(&mut batch);
    an_undo_on_a_disk_that_gets_full(&mut batch, 3);
    assert_none(&batch.wrong);
}

#[test]
fn c5_c6_c7_on_apfs_with_clones() {
    let mut batch = Batch::new(Fs::Apfs, true);
    what_a_success_stored(&mut batch);
    a_disk_that_gets_full(&mut batch, &[1, 2, 4, 5, 6]);
    a_disk_with_less_room_than_a_file(&mut batch, &[2, 3, 5]);
    a_batch_that_stops(&mut batch);
    an_undo_on_a_disk_that_gets_full(&mut batch, 3);
    assert_none(&batch.wrong);
}

/// 6 on APFS with a clone: the write fails at the file size limit of the process,
/// at many places, for all its time or once.
#[test]
fn c6_a_write_that_stops_in_the_middle_leaves_a_clone_on_apfs() {
    const NAME: &str = "c6_a_write_that_stops_in_the_middle_leaves_a_clone_on_apfs";
    // The process of its own makes the disk. This one only keeps the others waiting.
    let _turn = std::env::var_os("TAGREX_TEST_ALONE").is_none().then(turn);
    limit::alone(NAME, || {
        let mut batch = Batch::new(Fs::Apfs, true);
        let mut stopped = 0;
        for format in IN_BATCH {
            batch.start();
            let name = format.file_name();
            let path = batch.path(&name);
            let mut song = TagEngine::read(&path).unwrap();
            let text = "Words of a comment. ".repeat(10_000);
            song.tags.insert(TagField::Comment, text);
            TagEngine::write(&song).unwrap();
            let good = std::fs::read(&path).unwrap();
            let (before, after) = (bytes_of(&batch.original[&name]).len(), good.len());
            for (bytes, once) in [
                (before, false),
                ((before + after) / 2, false),
                (after - 1, false),
                (0, true),
                (before / 2, true),
                (before, true),
                (after - 1, true),
            ] {
                batch.start();
                let context = format!("6, {format:?}, limit {bytes}, once: {once}");
                let (result, reached) = limit::with(bytes, once, || TagEngine::write(&song));
                stopped += usize::from(reached);
                let mut expected = batch.original.clone();
                if result.is_ok() {
                    expected.insert(name.clone(), Entry::File(good.clone()));
                }
                batch.check(&expected, &context);
            }
            batch.disk.reconnect();
            // The last write of this format.
            let now = std::fs::read(&path).unwrap();
            if now != good && now != bytes_of(&batch.original[&name]) {
                batch.add(&format!("6, {format:?}, after a reconnect"), "other bytes");
            }
        }
        assert!(stopped > 30, "only {stopped} writes stopped");
        assert_none(&batch.wrong);
    });
}
