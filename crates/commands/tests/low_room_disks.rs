//! #1093, criteria 5, 6, 7 and 9 on images of 40 MB with HFS+, exFAT and FAT. For
//! the cases see `low_room_cases`, for APFS see `low_room_apfs.rs`. The numbers in
//! the names are the acceptance criteria of the issue.
//!
//! Each file system has one test that does all its cases on one image, because the
//! images take the most time. An error names its criterion.
//!
//! Only macOS makes a disk image without administrator rights.
#![cfg(target_os = "macos")]

mod audio_harness;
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

use low_room::Fs;
use low_room_cases::*;
use low_room_harness::assert_none;

#[test]
fn c5_c6_c7_on_hfs_plus() {
    let mut batch = Batch::new(Fs::HfsPlus, false);
    what_a_success_stored(&mut batch);
    a_text_that_does_not_fit(&mut batch);
    a_disk_that_gets_full(&mut batch, &[1, 6]);
    a_batch_that_stops(&mut batch);
    a_batch_with_a_locked_file(&mut batch);
    an_undo_on_a_disk_that_gets_full(&mut batch, 2);
    assert_none(&batch.wrong);
}

#[test]
fn c5_c6_c7_on_exfat() {
    let mut batch = Batch::new(Fs::ExFat, false);
    what_a_success_stored(&mut batch);
    a_text_that_does_not_fit(&mut batch);
    a_disk_that_gets_full(&mut batch, &[2]);
    a_batch_that_stops(&mut batch);
    an_undo_on_a_disk_that_gets_full(&mut batch, 2);
    assert_none(&batch.wrong);
}

#[test]
fn c5_c6_c7_on_fat() {
    let mut batch = Batch::new(Fs::Fat, false);
    what_a_success_stored(&mut batch);
    a_text_that_does_not_fit(&mut batch);
    a_batch_that_stops(&mut batch);
    assert_none(&batch.wrong);
}
