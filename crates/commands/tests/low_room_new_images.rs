//! #1093, criterion 1: the images that a write needs room for. An image is new only
//! if its data is not in the file yet, and for an undo, not in the file as the batch
//! left it. A new image counts once for each file that gets it.
//!
//! The room is that of a disk image, which only macOS makes without administrator
//! rights.
#![cfg(target_os = "macos")]

mod audio_harness;
#[path = "../../core/tests/low_room/mod.rs"]
mod low_room;
mod low_room_harness;
#[path = "../../core/tests/low_room_writes/mod.rs"]
mod low_room_writes;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};

use low_room::*;
use low_room_harness::assert_none;
use low_room_writes::{image, plan, song, Action};
use lyrics_fixture::{Kind, ALL, ID3V2_KINDS};
use tagrex_core::journal::{BatchId, VecJournal};
use tagrex_core::model::{
    CoverArt, CoverKind, Id3v2Revision, TagBlockKind, TagEngine, TagIoError, ROOM_TO_SPARE,
};
use tagrex_core::plan::{CoverChange, Executor, FileChange, PlanError};

type Change = Box<dyn Fn(&Path) -> FileChange>;

/// The tag of a file of `kind` that has its images.
fn image_block(kind: Kind) -> TagBlockKind {
    match kind {
        Kind::Mp3 | Kind::Aac | Kind::Aiff | Kind::Wav => TagBlockKind::Id3v2,
        Kind::Flac | Kind::Ogg | Kind::Opus => TagBlockKind::VorbisComments,
        Kind::M4a => TagBlockKind::Mp4Ilst,
        Kind::WavPack | Kind::Ape | Kind::Mpc => TagBlockKind::Ape,
        Kind::Mka => TagBlockKind::Matroska,
    }
}

/// A change of the images of a file.
fn covers(make: impl Fn(&mut Vec<CoverArt>) + 'static) -> Change {
    Box::new(move |path| {
        let old = TagEngine::read_covers(path).unwrap();
        assert_eq!(old.len(), 2, "{path:?}");
        let mut new = old.clone();
        make(&mut new);
        FileChange {
            path: path.to_path_buf(),
            cover_change: Some(CoverChange { old, new }),
            ..FileChange::default()
        }
    })
}

fn len(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

/// A song with a front cover and a back cover of these sizes.
fn with_images(kind: Kind, sizes: [usize; 2]) -> Vec<u8> {
    let name = format!("{kind:?}-{}.{}", sizes[0], kind.extension());
    let path = mka_fixture::write_temp("low-room-new-images", &name, &song(kind));
    let images = [
        image(1, sizes[0], CoverKind::Front),
        image(2, sizes[1], CoverKind::Back),
    ];
    TagEngine::write_covers(&path, &images).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    bytes
}

/// The changes of a file with images of these sizes, each with the size of the images
/// that are new for the file: for the apply and for its undo.
fn changes(kind: Kind, [front, back]: [usize; 2]) -> Vec<(&'static str, Change, usize, usize)> {
    const SMALL: usize = 700;
    let small = || image(3, SMALL, CoverKind::Artist);
    // As long as the front cover, with other data.
    let other = image(4, front, CoverKind::Front);
    let block = image_block(kind);
    let mut changes: Vec<(&str, Change, usize, usize)> = vec![
        (
            "other types",
            covers(|images| {
                images[0].kind = CoverKind::Back;
                images[1].kind = CoverKind::Front;
            }),
            0,
            0,
        ),
        (
            "other descriptions",
            covers(|images| {
                for image in images {
                    image.description = "Обложка".to_string();
                }
            }),
            0,
            0,
        ),
        ("another order", covers(|images| images.reverse()), 0, 0),
        (
            "a small one more",
            covers(move |images| images.push(small())),
            SMALL,
            0,
        ),
        (
            "another front cover",
            covers(move |images| images[0] = other.clone()),
            front,
            front,
        ),
        (
            "no front cover",
            covers(|images| {
                images.remove(0);
            }),
            0,
            front,
        ),
        ("no images", covers(Vec::clear), 0, front + back),
        ("fields", Box::new(|path| Action::Fields.change(path)), 0, 0),
        (
            "a title in the tag with the images",
            Box::new(move |path| Action::Block(block).change(path)),
            0,
            0,
        ),
        (
            "a small one more in the tag with the images",
            Box::new(move |path| {
                let mut change = Action::Block(block).change(path);
                let content = change.block_changes[0].new.as_mut().unwrap();
                content.covers.push(small());
                change
            }),
            SMALL,
            0,
        ),
    ];
    if ID3V2_KINDS.contains(&kind) {
        let revision = Action::Revision(Id3v2Revision::V3);
        changes.push((
            "another ID3v2 revision",
            Box::new(move |path| revision.change(path)),
            0,
            0,
        ));
    }
    changes
}

/// The counts of the undo of a change of [`changes`]: an MP3 has an APE and an ID3v1 tag
/// here, which go back on their own after a change of the fields.
fn undo_counts(kind: Kind, what: &str) -> u64 {
    if (kind, what) == (Kind::Mp3, "fields") {
        3
    } else {
        1
    }
}

/// The room that a file takes with these counts on APFS, without its new images.
fn counted(size: u64, counts: u64) -> u64 {
    size + (counts - 1) * (size + MIB + size / 16)
}

/// What is wrong with the refusal of an operation that needs `needed`.
fn wrong_refusal<T>(result: Result<T, PlanError>, needed: u64) -> Option<String> {
    match result {
        Ok(_) => Some("written".to_string()),
        Err(PlanError::TagIo(TagIoError::NoRoom(refused))) => {
            let (least, stated) = (needed as i64, refused.needed as i64);
            (least != stated).then(|| format!("{} bytes too many are needed", stated - least))
        }
        Err(error) => Some(format!("another error: {error}")),
    }
}

/// Every format and every change: the needed room that a refusal names.
#[test]
fn c1_only_an_image_that_is_not_in_the_file_yet_needs_room() {
    const SIZES: [usize; 2] = [9_000, 1_500];
    struct Case {
        name: String,
        path: PathBuf,
        plan: tagrex_core::plan::ChangePlan,
        new: u64,
        undo_new: u64,
        undo_counts: u64,
        journal: VecJournal,
        id: Option<BatchId>,
    }

    let disk = Disk::new(Fs::Apfs, "new-images");
    let roots = std::slice::from_ref(&disk.dir);
    let mut cases = Vec::new();
    for kind in ALL {
        let bytes = with_images(kind, SIZES);
        for (what, change, new, undo_new) in changes(kind, SIZES) {
            let folder = disk.dir.join(cases.len().to_string());
            std::fs::create_dir(&folder).unwrap();
            let path = folder.join(format!("Песня.{}", kind.extension()));
            std::fs::write(&path, &bytes).unwrap();
            cases.push(Case {
                name: format!("{kind:?}, {what}"),
                plan: plan(vec![change(&path)]),
                path,
                new: new as u64,
                undo_new: undo_new as u64,
                undo_counts: undo_counts(kind, what),
                journal: VecJournal::new(),
                id: None,
            });
        }
    }

    let mut wrong = Vec::new();
    disk.leave(10 * MIB);
    for case in &mut cases {
        let needed = ROOM_TO_SPARE + len(&case.path) + case.new;
        let result = Executor::apply(&case.plan, &mut case.journal, roots);
        if let Some(what) = wrong_refusal(result, needed) {
            wrong.push(format!("{}: {what}", case.name));
        }
    }
    disk.make_room();
    for case in &mut cases {
        match Executor::apply(&case.plan, &mut case.journal, roots) {
            Ok(batch) => case.id = Some(batch.id),
            Err(error) => wrong.push(format!("{}, with room: {error}", case.name)),
        }
    }
    disk.leave(10 * MIB);
    for case in &mut cases {
        let Some(id) = case.id else { continue };
        let file = counted(len(&case.path), case.undo_counts);
        let needed = ROOM_TO_SPARE + file + case.undo_new;
        let result = Executor::undo(&mut case.journal, id, roots);
        if let Some(what) = wrong_refusal(result, needed) {
            wrong.push(format!("{}, its undo: {what}", case.name));
        }
    }
    assert_none(&wrong);
}

/// The same image for two files is written twice. A file that has it already does not
/// count, also when it is the largest one.
#[test]
fn c1_a_new_image_counts_for_each_file_that_gets_it() {
    let disk = Disk::new(Fs::Apfs, "image-for-two");
    let roots = std::slice::from_ref(&disk.dir);
    let new = image(3, 5_000, CoverKind::Front);
    let mut has_it = Vec::new();
    for (name, bytes) in [
        ("a.flac", song(Kind::Flac)),
        ("b.mp3", song(Kind::Mp3)),
        ("c.mka", with_images(Kind::Mka, [90_000, 1_500])),
    ] {
        has_it.push(disk.file(name, &bytes));
    }
    TagEngine::write_covers(
        &has_it[2],
        &[new.clone(), image(1, 90_000, CoverKind::Back)],
    )
    .unwrap();
    let change = |path: &PathBuf| FileChange {
        path: path.clone(),
        cover_change: Some(CoverChange {
            old: TagEngine::read_covers(path).unwrap(),
            new: vec![new.clone()],
        }),
        ..FileChange::default()
    };
    let plan = plan(has_it.iter().map(change).collect());
    let largest = has_it.iter().map(|path| len(path)).max().unwrap();
    assert_eq!(largest, len(&has_it[2]));
    let mut journal = VecJournal::new();
    let mut wrong = Vec::new();

    disk.leave(10 * MIB);
    let needed = ROOM_TO_SPARE + largest + 2 * 5_000;
    let result = Executor::apply(&plan, &mut journal, roots);
    wrong.extend(wrong_refusal(result, needed).map(|what| format!("the apply: {what}")));

    disk.make_room();
    let id = Executor::apply(&plan, &mut journal, roots).unwrap().id;
    disk.leave(10 * MIB);
    // Only the MKA gets an image back that it has not.
    let largest = has_it.iter().map(|path| len(path)).max().unwrap();
    let needed = ROOM_TO_SPARE + largest + 90_000;
    let result = Executor::undo(&mut journal, id, roots);
    wrong.extend(wrong_refusal(result, needed).map(|what| format!("the undo: {what}")));
    assert_none(&wrong);
}

/// Two images of 3 MiB, and room for the file and 16 MiB, but not for one image
/// more: what writes no new image, or a small one, is done, and so is its undo.
#[test]
fn c1_a_file_with_large_images_can_be_changed_without_room_for_them() {
    const LARGE: usize = 3 * MIB as usize;
    let disk = Disk::of_size(Fs::Apfs, "large-images", "80m");
    let roots = std::slice::from_ref(&disk.dir);
    let mut wrong = Vec::new();
    for kind in [Kind::Mp3, Kind::Flac, Kind::M4a, Kind::Mka] {
        let bytes = with_images(kind, [LARGE; 2]);
        let name = format!("Песня.{}", kind.extension());
        disk.make_room();
        let path = disk.file(&name, &bytes);
        let size = len(&path);
        let mut left_for = 0;
        for (what, change, new, undo_new) in changes(kind, [LARGE; 2]) {
            if new >= LARGE || undo_new >= LARGE {
                continue;
            }
            let mut journal = VecJournal::new();
            let plan = plan(vec![change(&path)]);
            for undo in [false, true] {
                let counts = if undo { undo_counts(kind, what) } else { 1 };
                let least = ROOM_TO_SPARE + counted(size, counts) + MIB / 4;
                if left_for != counts {
                    disk.leave(least + 3 * MIB / 4);
                    left_for = counts;
                }
                // The system can free the old blocks of a file later.
                sync();
                wait_for("room of the write before", || disk.room() > least);
                assert!(disk.room() < least + 5 * MIB / 2, "{kind:?}, {what}");
                let result = if undo {
                    use tagrex_core::journal::UndoJournal;
                    let Some(batch) = journal.batches().unwrap().first().cloned() else {
                        continue;
                    };
                    Executor::undo(&mut journal, batch.id, roots).map(drop)
                } else {
                    Executor::apply(&plan, &mut journal, roots).map(drop)
                };
                if let Err(error) = result {
                    wrong.push(format!("{kind:?}, {what}, undo: {undo}: {error}"));
                }
            }
            if std::fs::read(&path).unwrap() != bytes {
                std::fs::write(&path, &bytes).unwrap();
            }
        }
        disk.make_room();
        std::fs::remove_file(&path).unwrap();
    }
    assert_none(&wrong);
}
