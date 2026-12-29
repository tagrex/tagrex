//! #1093, "Needed" for files with all that an undo puts back on its own: older tags, the
//! lyrics, and fields with several values. The room that a refusal names is enough: with
//! a bit more the same apply or undo works to the end, also when a clone shares the
//! blocks of the file.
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

use audio_harness::{audio, file, Format, Tags};
use low_room::*;
use low_room_harness::assert_none;
use low_room_needed_cases::*;
use low_room_writes::{field, image, plan, Action};
use tagrex_core::journal::VecJournal;
use tagrex_core::model::{CoverKind, Id3v2Revision, TagBlockKind, TagEngine, TagField};
use tagrex_core::plan::FileChange;

const SIZE: u64 = 8 * MIB;

/// The fields that are written as several values. Each is one value here that has the
/// separator in it.
const SEVERAL: [TagField; 3] = [TagField::Artist, TagField::AlbumArtist, TagField::Genre];

fn lyrics() -> TagField {
    TagField::Custom("LYRICS".to_string())
}

/// A file with an image, lyrics, fields with several values and each older tag that the
/// format can have.
fn full(format: Format, revision: Option<Id3v2Revision>) -> Vec<u8> {
    let tags = Tags {
        more: true,
        ..Tags::plain()
    };
    let one = file(format, &audio(format, 100, 1), &tags).len() as u64;
    let bytes = file(
        format,
        &audio(format, (SIZE * 100 / one) as usize, 1),
        &tags,
    );
    let own = low_room_harness::Journal::new("full");
    let dir = std::fs::canonicalize(&own.0).unwrap();
    let path = dir.join(format.file_name());
    std::fs::write(&path, bytes).unwrap();
    if let Some(revision) = revision {
        let change = plan(vec![Action::Revision(revision).change(&path)]);
        apply(&change, &mut VecJournal::new(), &dir).unwrap();
    }
    let mut song = TagEngine::read(&path).unwrap();
    for name in SEVERAL {
        song.tags.insert(name, "Кино; Аквариум".to_string());
    }
    song.tags
        .insert(lyrics(), "Старый текст\nпесни".to_string());
    song.tags
        .insert(TagField::Comment, "Старый комментарий".to_string());
    TagEngine::write(&song).unwrap();
    for name in SEVERAL {
        TagEngine::write_stored_items(&path, &name, &["Кино; Аквариум".to_string()]).unwrap();
    }
    TagEngine::write_covers(&path, &[image(1, MIB as usize, CoverKind::Front)]).unwrap();
    std::fs::read(&path).unwrap()
}

/// All of it in one change.
fn change_all(path: &Path) -> FileChange {
    let tags = TagEngine::read(path).unwrap().tags;
    let names = SEVERAL
        .into_iter()
        .chain([TagField::Title, TagField::Comment, lyrics()]);
    FileChange {
        path: path.to_path_buf(),
        tag_changes: names
            .map(|name| {
                let old = tags.get(&name).map(String::as_str);
                assert!(old.is_some(), "{name:?}");
                field(name.clone(), old, Some("Новое; значение"))
            })
            .collect(),
        cover_change: Some(other_image(path)),
        ..FileChange::default()
    }
}

/// Only the fields of it. The apply is one write then, and the undo can be several.
fn change_fields(path: &Path) -> FileChange {
    FileChange {
        cover_change: None,
        ..change_all(path)
    }
}

/// Only one of the fields.
fn change_one(path: &Path, name: TagField) -> FileChange {
    let mut change = change_fields(path);
    change.tag_changes.retain(|change| change.field == name);
    assert_eq!(change.tag_changes.len(), 1);
    change
}

/// The same as `change_all`, and the APE tag is removed.
fn change_all_without_ape(path: &Path) -> FileChange {
    FileChange {
        block_changes: Action::Remove(TagBlockKind::Ape).change(path).block_changes,
        ..change_all(path)
    }
}

#[test]
fn c1_c3_the_room_that_a_refusal_names_is_enough() {
    let disk = Disk::of_size(Fs::Apfs, "needed-undo", "240m");
    let mut wrong = Vec::new();
    type Change<'a> = &'a dyn Fn(&Path) -> FileChange;
    let title = |path: &Path| change_one(path, TagField::Title);
    let artist = |path: &Path| change_one(path, TagField::Artist);
    let text = |path: &Path| change_one(path, lyrics());
    let everything: (&str, Change) = ("all", &change_all);
    let fields: (&str, Change) = ("the fields", &change_fields);
    let v3 = Some(Id3v2Revision::V3);
    for (format, revision, changes) in [
        (
            Format::Mp3,
            None,
            &[
                everything,
                fields,
                ("the title", &title as Change),
                ("the lyrics", &text),
                ("all, without the APE tag", &change_all_without_ape),
            ][..],
        ),
        (Format::Mp3, v3, &[everything, fields]),
        (Format::Aiff, None, &[fields]),
        (Format::Wav, None, &[fields]),
        (
            Format::Flac,
            None,
            &[everything, fields, ("the artist", &artist as Change)],
        ),
        (Format::Opus, None, &[fields]),
        (Format::M4a, None, &[fields]),
        (Format::MonkeysAudio, None, &[fields]),
    ] {
        let bytes = full(format, revision);
        for (what, change) in changes {
            let edge = Edge {
                name: format!("{format:?}, revision: {revision:?}, {what}"),
                file: format.file_name(),
                bytes: bytes.clone(),
                change,
                counts: None,
            };
            at_the_edge(&disk, edge, &mut wrong);
        }
    }
    assert_none(&wrong);
}
