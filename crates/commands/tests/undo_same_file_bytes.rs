//! What the review of #1082 - #1085 found: a file that is still the same one, and the
//! bytes of an older tag block that an undo or a rollback has to give back.

mod audio_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;
#[cfg(unix)]
#[path = "../../core/tests/write_limit/mod.rs"]
mod write_limit;

use std::path::Path;

#[cfg(unix)]
use audio_harness::run;
use audio_harness::Format::{Aac, Flac, MonkeysAudio, Mp3, Musepack7, Musepack8, WavPack};
use audio_harness::{file, later, set_modified, short, undo, Tags, STRICT};
use lyrics_harness::*;
use tagrex_core::model::{CoverArt, CoverKind, Id3v2Revision, TagBlockKind, TagEngine, TagField};
use undo_harness::*;

/// An ID3v1 tag with values of its own, with `pad` after each of them.
fn id3v1(pad: u8) -> Vec<u8> {
    let field = |text: &str, len: usize| {
        let mut field = text.as_bytes().to_vec();
        field.resize(len, pad);
        field
    };
    [
        b"TAG".to_vec(),
        field("Old title", 30),
        field("Old artist", 30),
        field("Old album", 30),
        field("1987", 4),
        field("Old note", 28),
        vec![0, 9, 17],
    ]
    .concat()
}

fn ends_with(path: &Path, tag: &[u8]) -> bool {
    std::fs::read(path).unwrap().ends_with(tag)
}

/// Zero bytes before the first frame, with no tag before them.
#[test]
fn zero_bytes_before_the_audio_do_not_make_it_another_file() {
    let mut library = Library::open("same-zeros");
    let plain = file(Mp3, &short(Mp3), &Tags::default());
    let bytes = [vec![0; 64], plain].concat();

    // The original gets its first tag after the copy.
    let old = library.file("a.mp3", &bytes);
    let all = [old.clone()];
    let plan = library
        .app
        .preview_move("Copies/a", &all, None, true, false);
    let id = library.apply(&plan.unwrap()).id;
    edit_outside(&old, TagField::Artist, "Later");
    undo(&mut library.app, id, STRICT, "a first tag");
    assert!(old.exists());

    // Only the time of the original changes, and the batch tagged the copy.
    let old = library.file("b.mp3", &bytes);
    let all = [old.clone()];
    let plan = library
        .app
        .preview_move("Copies/b", &all, None, true, false);
    let mut plan = plan.unwrap();
    let artist = artist_plan(&library.app, &[&old], "Batch");
    plan.changes[0].tag_changes = artist.changes[0].tag_changes.clone();
    let id = library.apply(&plan).id;
    set_modified(&old, later());
    undo(&mut library.app, id, STRICT, "a new time");
    assert_eq!(std::fs::read(&old).unwrap(), bytes);
}

#[test]
fn a_removed_id3v1_tag_has_its_own_bytes_back_in_each_format() {
    for pad in [0, b' '] {
        for format in [Mp3, Aac, WavPack, MonkeysAudio] {
            let mut library = Library::open("same-id3v1");
            let tag = id3v1(pad);
            let bytes = [file(format, &short(format), &Tags::by("Main")), tag.clone()].concat();
            let path = library.file(&format.file_name(), &bytes);
            let mut plan = artist_plan(&library.app, &[&path], "Batch");
            let all = [path.clone()];
            let removal = library.app.preview_remove_tag_block(&all, "id3v1").unwrap();
            plan.changes[0].block_changes = removal.changes[0].block_changes.clone();
            let id = library.apply(&plan).id;
            assert!(!ends_with(&path, &tag));
            undo(&mut library.app, id, STRICT, "own bytes");
            assert!(ends_with(&path, &tag), "{format:?}, {pad}");
            assert!(library.app.redo_with(&mut |_| {}).unwrap().is_some());
        }
    }
}

/// The values of an ID3v1 tag that no field of the app shows are not lost when an
/// apply fails, also for a field that ID3v1 cannot hold.
#[cfg(unix)]
#[test]
fn an_apply_that_fails_gives_the_id3v1_tag_its_own_values_back() {
    write_limit::alone(
        "an_apply_that_fails_gives_the_id3v1_tag_its_own_values_back",
        || {
            let tag = id3v1(b' ');
            for field in ["title", "albumartist"] {
                let mut library = Library::open("same-rollback");
                let sound = short(Mp3);
                let small = [file(Mp3, &sound, &Tags::by("Main")), tag.clone()].concat();
                let large = [
                    file(Mp3, &audio_harness::long(Mp3), &Tags::by("Main")),
                    tag.clone(),
                ];
                let large = large.concat();
                let first = library.file("a.mp3", &small);
                let second = library.file("b.mp3", &large);
                let value = "New ".repeat(1000);
                let edits = [&first, &second].map(|path| edit(path, field, &value));
                let plan = library.app.preview_tag_edits(&edits).unwrap();
                for once in [false, true] {
                    let (result, reached) =
                        write_limit::with(large.len(), once, || library.app.apply(&plan).is_ok());
                    assert!(reached && !result, "{field}, {once}");
                    assert!(ends_with(&first, &tag), "{field}, {once}: the written file");
                    assert!(ends_with(&second, &tag), "{field}, {once}: the failed file");
                }
            }
        },
    );
}

/// A batch that only removed blocks has no value to compare.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_opened_refuses_the_undo_before_anything_is_written() {
    use std::os::unix::fs::PermissionsExt;
    let mut library = Library::open("same-unreadable");
    let bytes = [file(Mp3, &short(Mp3), &Tags::by("Main")), id3v1(0)].concat();
    let paths = ["a.mp3", "b.mp3"].map(|name| library.file(name, &bytes));
    let plan = library.app.preview_remove_tag_block(&paths, "id3v1");
    let id = library.apply(&plan.unwrap()).id;
    let mode = |mode| {
        std::fs::set_permissions(&paths[1], std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0);
    if std::fs::File::open(&paths[1]).is_ok() {
        // Nothing is closed to this user.
        return;
    }
    let refused = run(&mut library.app, id, STRICT);
    mode(0o644);
    assert_eq!(code(&refused.unwrap_err()), "error.io");
    assert!(!ends_with(&paths[0], &id3v1(0)), "nothing is written");
    undo(&mut library.app, id, STRICT, "it can be opened again");
    assert!(paths.iter().all(|path| ends_with(path, &id3v1(0))));
}

/// The app was killed after the write of a field. The journal still has the ID3v1 tag
/// of every file of the batch: only the end of an apply drops those it does not need.
#[test]
fn an_interrupted_batch_gives_the_id3v1_tag_its_own_values_back() {
    let mut library = Library::open("same-interrupted");
    let tag = id3v1(b' ');
    let bytes = [file(Mp3, &short(Mp3), &Tags::by("Main")), tag.clone()].concat();
    let path = library.file("a.mp3", &bytes);
    let id = library
        .apply(&artist_plan(&library.app, &[&path], "Batch"))
        .id;
    assert!(!ends_with(&path, &tag));
    let journal = rusqlite::Connection::open(library.base.join("journal.sqlite")).unwrap();
    journal
        .execute_batch(
            "UPDATE batches SET interrupted = 1;
             DELETE FROM applied_values;
             DELETE FROM applied_audio;",
        )
        .unwrap();
    journal
        .execute(
            "INSERT INTO id3v1_tags (batch_id, path, tag) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, path.to_str().unwrap(), tag],
        )
        .unwrap();
    drop(journal);
    library.restart();
    undo(&mut library.app, id, STRICT, "interrupted");
    assert!(ends_with(&path, &tag));
}

/// The journal has the images of a block apart from it when the file read as MP3 at the
/// removal. A Musepack stream without a signature can do so while a tag is before it, and
/// then it is Musepack again at the undo (#1086).
#[test]
fn a_block_without_its_images_has_them_back_in_a_file_that_only_reads_id3v2() {
    let library = Library::open("same-images-apart");
    let frame = b"TIT2\0\0\0\x0a\0\0\0Old title";
    let block = [b"ID3\x03\0\0\0\0\0\x14".as_slice(), frame].concat();
    let image = CoverArt {
        mime: "image/jpeg".to_string(),
        data: mka_fixture::jpeg_of_len(6, 2000),
        kind: CoverKind::default(),
        description: String::new(),
    };
    let revision = Some(Id3v2Revision::V3);
    for format in [Flac, Musepack7, Musepack8, MonkeysAudio] {
        let bytes = file(format, &short(format), &Tags::by("Main"));
        let path = library.file(&format.file_name(), &bytes);
        let images = [image.clone()];
        TagEngine::restore_id3v2_bytes(&path, &block, &images, revision).unwrap();
        let back = TagEngine::read_block(&path, TagBlockKind::Id3v2).unwrap();
        let back = back.unwrap();
        assert_eq!(back.tags[&TagField::Title], "Old title", "{format:?}");
        assert_eq!(back.covers.len(), 1, "{format:?}");
        assert_eq!(back.covers[0].data, image.data, "{format:?}");
        assert!(std::fs::read(&path).unwrap().starts_with(b"ID3\x03"));
        assert!(ends_with(&path, &bytes), "{format:?}");
    }
}
