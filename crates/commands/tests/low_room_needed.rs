//! #1093, "Needed" for a change with several writes into one file. On a disk where
//! files can share their blocks a file counts once for each write: one for the fields,
//! one for the images and one for each tag block, and in an undo one for each older tag
//! that goes back on its own. Each count after the first adds 1 MiB and 1/16 of the size.
//! On other disks a file counts once.
//!
//! What passes the check of the batch must then have the room for all its writes, also
//! when a clone shares the blocks of the file.
//!
//! Only macOS makes a disk image without administrator rights.
#![cfg(target_os = "macos")]

mod audio_harness;
#[path = "../../core/tests/low_room/mod.rs"]
mod low_room;
mod low_room_harness;
mod low_room_needed_cases;
mod low_room_rollback_cases;
#[path = "../../core/tests/low_room_writes/mod.rs"]
mod low_room_writes;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::Path;

use audio_harness::Format;
use low_room::*;
use low_room_harness::assert_none;
use low_room_needed_cases::*;
use low_room_rollback_cases::with_cover;
use low_room_writes::{plan, song, Action};
use lyrics_fixture::{ape_tag, id3v1, Kind};
use tagrex_core::journal::VecJournal;
use tagrex_core::model::{Id3v2Revision, TagBlockKind};
use tagrex_core::plan::{ChangePlan, FileChange};

/// A file with a cover of 1 MiB, which gets new fields and another image.
fn edge(format: Format, size: u64, counts: [u64; 2]) -> Edge<'static> {
    Edge {
        name: format!("{format:?}"),
        file: format.file_name(),
        bytes: with_cover(format, size, MIB, 1),
        change: &fields_and_image,
        counts: Some(counts),
    }
}

#[test]
fn c1_c3_fields_and_images_of_a_large_file_with_a_clone_fit_into_the_needed_room() {
    let disk = Disk::of_size(Fs::Apfs, "needed", "160m");
    let mut wrong = Vec::new();
    for format in [Format::Opus, Format::Mp3, Format::Flac, Format::M4a] {
        at_the_edge(&disk, edge(format, 16 * MIB, [2; 2]), &mut wrong);
    }
    assert_none(&wrong);
}

/// The undo puts an APE and an ID3v1 tag back on their own.
#[test]
fn c3_the_undo_of_an_mp3_with_older_tags_fits_into_the_needed_room() {
    let disk = Disk::of_size(Fs::Apfs, "needed-older", "160m");
    let mut wrong = Vec::new();
    let ape = ape_tag(&[("Title".to_string(), b"Old".to_vec(), 0)]);
    let v1 = id3v1("Old title", "Old artist");
    for (name, tags, older) in [
        ("an ID3v1 tag", v1.clone(), 1),
        ("an APE tag", ape.clone(), 1),
        ("an APE and an ID3v1 tag", [ape, v1].concat(), 2),
    ] {
        let mut edge = edge(Format::Mp3, 16 * MIB, [2, 2 + older]);
        edge.name = format!("an MP3 with {name}");
        edge.bytes.extend(tags);
        at_the_edge(&disk, edge, &mut wrong);
    }
    assert_none(&wrong);
}

/// These disks have no clones, so the second write takes no room of its own.
#[test]
fn c1_c3_on_a_disk_without_clones_a_file_counts_once() {
    let mut wrong = Vec::new();
    for fs in [Fs::HfsPlus, Fs::ExFat, Fs::Fat] {
        let disk = Disk::of_size(fs, "needed-once", "80m");
        at_the_edge(&disk, edge(Format::Mp3, 8 * MIB, [2; 2]), &mut wrong);
    }
    assert_none(&wrong);
}

/// The numbers of a refusal, for other changes of one file and for several files.
#[test]
fn c1_c2_c3_a_file_counts_once_for_each_write_into_it() {
    let fields = |path: &Path| Action::Fields.change(path);
    let images = |path: &Path| Action::Images.change(path);
    let block = |path: &Path, kind| Action::Block(kind).change(path).block_changes;
    let revision = |path: &Path| {
        let change = Action::Revision(Id3v2Revision::V3).change(path);
        change.block_changes
    };
    let removal = |path: &Path, kind| Action::Remove(kind).change(path).block_changes;
    type Change<'a> = Box<dyn Fn(&Path) -> FileChange + 'a>;
    // The counts of the apply, and the least and the most of its undo. The files have an
    // APE and an ID3v1 tag, which go back on their own after a change of the fields. When
    // the change has such a block too, the issue does not say whether it counts twice.
    let changes: Vec<(&str, Change, u64, [u64; 2])> = vec![
        ("fields", Box::new(fields), 1, [3, 3]),
        ("images", Box::new(images), 1, [1, 1]),
        (
            "two blocks",
            Box::new(|path| FileChange {
                path: path.to_path_buf(),
                block_changes: [
                    block(path, TagBlockKind::Ape),
                    block(path, TagBlockKind::Id3v1),
                ]
                .concat(),
                ..FileChange::default()
            }),
            2,
            [2, 2],
        ),
        (
            "fields and images",
            Box::new(|path| FileChange {
                cover_change: images(path).cover_change,
                ..fields(path)
            }),
            2,
            [4, 4],
        ),
        (
            "fields and a revision",
            Box::new(|path| FileChange {
                block_changes: revision(path),
                ..fields(path)
            }),
            2,
            [4, 4],
        ),
        (
            "fields, images and a removed block",
            Box::new(|path| FileChange {
                cover_change: images(path).cover_change,
                block_changes: removal(path, TagBlockKind::Ape),
                ..fields(path)
            }),
            3,
            [4, 5],
        ),
        (
            "fields, images and two blocks",
            Box::new(|path| FileChange {
                cover_change: images(path).cover_change,
                block_changes: [
                    removal(path, TagBlockKind::Ape),
                    block(path, TagBlockKind::Id3v1),
                ]
                .concat(),
                ..fields(path)
            }),
            4,
            [4, 6],
        ),
    ];
    let mut wrong = Vec::new();
    for fs in [Fs::Apfs, Fs::HfsPlus] {
        let disk = Disk::of_size(fs, "needed-numbers", "80m");
        let mut cases = Vec::new();
        for (n, (what, change, writes, undo)) in changes.iter().enumerate() {
            let path = disk.file(&format!("{n}.mp3"), &song(Kind::Mp3));
            cases.push((
                *what,
                path.clone(),
                plan(vec![change(&path)]),
                *writes,
                *undo,
            ));
        }
        let new = |plan: &ChangePlan| -> u64 {
            let covers = plan.changes.iter().flat_map(|change| &change.cover_change);
            let images = covers.flat_map(|cover| &cover.new);
            images.map(|image| image.data.len() as u64).sum()
        };
        disk.leave(10 * MIB);
        let mut check = |what: &str, result: Result<u64, String>, needed: [u64; 2]| match result {
            Ok(stated) if (needed[0]..=needed[1]).contains(&stated) => {}
            Ok(stated) => wrong.push(format!("{fs:?}, {what}: {stated}, not {needed:?}")),
            Err(error) => wrong.push(format!("{fs:?}, {what}: {error}")),
        };
        for (what, path, plan, writes, _) in &cases {
            let needed = SPARE + counted(fs, len(path), *writes) + new(plan);
            let result = apply(plan, &mut VecJournal::new(), &disk.dir);
            check(what, refused(result), [needed; 2]);
        }
        // Their undos. No old image comes back, because the files had none.
        disk.make_room();
        let mut journals = Vec::new();
        for (_, _, plan, ..) in &cases {
            let mut journal = VecJournal::new();
            let id = apply(plan, &mut journal, &disk.dir).unwrap();
            journals.push((journal, id));
        }
        disk.leave(10 * MIB);
        for ((what, path, _, _, counts), (journal, id)) in cases.iter().zip(&mut journals) {
            let needed = counts.map(|counts| SPARE + counted(fs, len(path), counts));
            let result = undo(journal, *id, &disk.dir);
            check(&format!("the undo of {what}"), refused(result), needed);
        }

        // A file of 3 MiB with two writes takes more room than one of 4 MiB with one.
        let with = |name: &str, size| {
            disk.make_room();
            disk.file(name, &low_room_harness::audio_of(Format::Mp3, size, 1))
        };
        let (large, twice) = (with("large.mp3", 4 * MIB), with("twice.mp3", 3 * MIB));
        disk.leave(10 * MIB);
        let twice_change = FileChange {
            cover_change: images(&twice).cover_change,
            ..fields(&twice)
        };
        let two = plan(vec![fields(&large), twice_change]);
        let most = len(&large).max(counted(fs, len(&twice), 2));
        let result = apply(&two, &mut VecJournal::new(), &disk.dir);
        check("two files", refused(result), [SPARE + most + new(&two); 2]);
    }
    assert_none(&wrong);
}
