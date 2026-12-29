//! The undo of an edit in a file whose ID3v2 tag has a custom field in old text (#1089 to
//! #1091): a `TXXX` frame marked as Latin-1, whose description and value are both in
//! windows-1251. A second tag stands beside the ID3v2 tag. The edit is of another field,
//! so the undo gives all fields back as they were.

mod code_page_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::Path;

use code_page_harness::{
    choose_code_page, edited, file, item, plan_for, tags, Kind, Parts, Place, BPM,
};
use lyrics_fixture::{ape_tag, cp1251, id3_frame, id3_tag, mpeg_audio, text_utf16};
use lyrics_harness::Library;
use tagrex_core::model::{TagField, TagMap};

const NAMES: [&str; 3] = ["track.wav", "track.aiff", "track.mp3"];

fn id3v2(version: u8) -> Vec<u8> {
    let custom = [vec![0], cp1251("Настроение"), vec![0], cp1251("Весело")].concat();
    id3_tag(
        version,
        &[
            id3_frame(version, b"TIT2", &text_utf16("Main title")),
            id3_frame(version, b"TXXX", &custom),
            id3_frame(version, b"TBPM", &text_utf16("128")),
        ],
    )
}

/// A file with this title in its second tag.
fn bytes(name: &str, id3v2: &[u8], title: &str) -> Vec<u8> {
    let iff = |kind, id| file(kind, Place::BeforeAudio, Some(id3v2), &[item(id, title)]);
    match name {
        "track.wav" => iff(Kind::Wav, "INAM"),
        "track.aiff" => iff(Kind::Aiff, "NAME"),
        _ => {
            let ape = ape_tag(&[("Title".to_string(), title.as_bytes().to_vec(), 0)]);
            [id3v2, &mpeg_audio(), &ape].concat()
        }
    }
}

/// Everything behind the ID3v2 tag of an MP3, or the items and the other chunks.
fn rest(path: &Path) -> Vec<Vec<u8>> {
    if path.extension().unwrap() == "mp3" {
        let bytes = std::fs::read(path).unwrap();
        let audio = mpeg_audio();
        let at = bytes.windows(audio.len()).position(|part| part == audio);
        return vec![bytes[at.expect("the audio")..].to_vec()];
    }
    let parts = Parts::of(path);
    let chunks = parts.text_chunks().into_iter().chain(parts.others());
    chunks.map(|chunk| chunk.value).collect()
}

/// Run `check` with a library, the path of a file and its bytes, for each kind of file.
fn each(name: &str, code_page: &str, mut check: impl FnMut(&mut Library, &Path, &str)) {
    for file_name in NAMES {
        for version in [3, 4] {
            for title in ["Main title", "Old title"] {
                let context = format!("{file_name}, v2.{version}, {title}, {code_page:?}");
                let mut library = Library::open_in_code_page(name, code_page);
                let path = library.file(file_name, &bytes(file_name, &id3v2(version), title));
                check(&mut library, &path, &context);
            }
        }
    }
}

/// Change the tempo. All other fields stay.
#[track_caller]
fn change_the_tempo(library: &mut Library, path: &Path, context: &str) -> (i64, TagMap) {
    let before = tags(path);
    let plan = plan_for(&library.app, &[path.to_path_buf()], &[BPM]);
    let id = library.apply(&plan).id;
    assert_eq!(tags(path), edited(&before, &[BPM]), "{context}: the edit");
    (id, before)
}

#[test]
fn an_undo_gives_all_fields_back() {
    for code_page in ["windows-1251", ""] {
        each("old-custom", code_page, |library, path, context| {
            let old = rest(path);
            let (mut id, before) = change_the_tempo(library, path, context);
            if code_page == "windows-1251" {
                let field = TagField::Custom("Настроение".to_string());
                assert_eq!(before.get(&field).unwrap(), "Весело", "{context}");
            }
            for step in 0..3 {
                let context = format!("{context}, undo {step}");
                if step == 2 {
                    library.restart();
                }
                library.app.undo(id).unwrap();
                assert_eq!(tags(path), before, "{context}");
                assert!(rest(path) == old, "{context}: the second tag or the audio");
                if step < 2 {
                    let again = library.app.redo_with(&mut |_| {}).unwrap();
                    id = again.expect("a batch to redo").id;
                    assert_eq!(tags(path), edited(&before, &[BPM]), "{context}, redone");
                }
            }
        });
    }
}

/// The person changes the setting between the edit and its undo. With the first setting
/// again, the fields are those of before the edit. With the second one, the custom field
/// is that of before too, or the old text as this setting reads it in the first file.
#[test]
fn an_undo_in_another_code_page_gives_all_fields_back() {
    for (first, second) in [
        ("windows-1251", ""),
        ("", "windows-1251"),
        ("windows-1251", "windows-1252"),
        ("windows-1251", "koi8-r"),
        ("koi8-r", "windows-1251"),
        ("windows-1251", "shift_jis"),
    ] {
        each("other-page", first, |library, path, context| {
            let context = format!("{context}, then {second:?}");
            let old = rest(path);
            choose_code_page(&library.app, second);
            let in_second = tags(path);
            choose_code_page(&library.app, first);
            let (id, before) = change_the_tempo(library, path, &context);
            choose_code_page(&library.app, second);
            library.app.undo(id).unwrap();
            let now = tags(path);
            assert!(
                now == before || now == in_second,
                "{context}: {now:#?}\nis not {before:#?}\nand not {in_second:#?}"
            );
            assert!(rest(path) == old, "{context}: the second tag or the audio");
            choose_code_page(&library.app, first);
            assert_eq!(tags(path), before, "{context}: with the first setting");
        });
    }
}
