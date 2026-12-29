//! #1090: an AIFF or AIFC whose text chunks are not UTF-8 opens, TagRex reads the text,
//! and an edit keeps the chunks that it does not change. The numbers in the names are the
//! acceptance criteria of the issue. A test with `guard` in its name holds what the app
//! did before the issue too.
//!
//! The code page is a setting of the process. A `Library` holds a lock for its whole
//! life, so each test opens one before it reads or writes a file.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

mod code_page_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;
#[cfg(unix)]
#[path = "../../core/tests/write_limit/mod.rs"]
mod write_limit;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use code_page_harness::Kind::{Aifc, Aiff};
use code_page_harness::Page::*;
use code_page_harness::*;
use lyrics_fixture::{cp1251, id3_frame, id3_tag};
use lyrics_harness::Library;
use tagrex_core::model::{
    CoverArt, CoverKind, TagBlockKind, TagEngine, TagField, TagMap, LEGACY_CODE_PAGES,
};
use tagrex_core::plan::UndoMode;

const KINDS: [Kind; 2] = [Aiff, Aifc];

// ---------------------------------------------------------------------------
// The chunks
// ---------------------------------------------------------------------------

/// Some chunks in windows-1251, one in UTF-8, with odd and even lengths, and with and
/// without zero bytes at the end.
fn mixed() -> Vec<Entry> {
    vec![
        text("(c) ", Cyrillic, "Права 1987", b"\0"),
        text("AUTH", Utf8, "Old artist", b""),
        text("NAME", Cyrillic, "Старое название", b""),
        text("ANNO", Cyrillic, "Заметка", b"\0\0"),
    ]
}

fn all_cyrillic() -> Vec<Entry> {
    vec![
        text("NAME", Cyrillic, "Группа крови", b""),
        text("AUTH", Cyrillic, "Кино", b"\0"),
        text("(c) ", Cyrillic, "Мелодия", b""),
        text("ANNO", Cyrillic, "Запись с пластинки, 1989 год", b""),
    ]
}

/// Accented letters one at a time, and signs that Latin-1 does not have.
fn western() -> Vec<Entry> {
    vec![
        text("ANNO", Western, "Don’t Stop – Remix", b""),
        text("NAME", Western, "Café del Mar", b"\0"),
        text("AUTH", Western, "Beyoncé", b""),
        text("(c) ", Western, "© 1999 Ægir", b""),
    ]
}

/// Three comments with times and markers, of which only the second is not UTF-8.
fn one_old_comment() -> Vec<Entry> {
    vec![
        text("NAME", Utf8, "Ёлка", b""),
        Entry::Comments(vec![
            (2_600_000_000, 0, Utf8, "Заметка"),
            (2_600_000_061, 1, Cyrillic, "Вторая заметка"),
            (3_000_000_001, 0, Utf8, "Odd"),
        ]),
        text("AUTH", Utf8, "Old artist", b""),
    ]
}

/// The last comment is the one that TagRex shows.
fn last_comment_old() -> Vec<Entry> {
    vec![
        Entry::Comments(vec![
            (1, 0, Utf8, "First"),
            (4_000_000_000, 7, Cyrillic, "Заметка"),
        ]),
        text("NAME", Cyrillic, "Название", b""),
    ]
}

/// Each set of chunks with the code page that it is in.
fn sets() -> [(&'static str, &'static str, Vec<Entry>); 5] {
    [
        ("mixed", "windows-1251", mixed()),
        ("all Cyrillic", "windows-1251", all_cyrillic()),
        ("Western", "windows-1252", western()),
        ("one old comment", "windows-1251", one_old_comment()),
        ("last comment old", "windows-1251", last_comment_old()),
    ]
}

const BESIDE: [Beside; 4] = [
    Beside::Nothing,
    Beside::TheSame,
    Beside::OtherFields,
    Beside::OtherValues,
];

fn aiff(kind: Kind, place: Place, beside: Beside, entries: &[Entry]) -> Vec<u8> {
    let id3v2 = beside.tag(kind, entries);
    file(kind, place, id3v2.as_deref(), &items(entries))
}

/// The same file with the text in UTF-8.
fn twin_aiff(kind: Kind, place: Place, beside: Beside, entries: &[Entry]) -> Vec<u8> {
    let id3v2 = beside.tag(kind, entries);
    file(kind, place, id3v2.as_deref(), &twin(entries))
}

/// Run `check` for each set, with and without its code page, and with each ID3v2 tag.
fn each(name: &str, mut check: impl FnMut(&mut Case, &[Entry], Beside, &str, &str)) {
    for (n, (set, page, entries)) in sets().into_iter().enumerate() {
        let kind = KINDS[n % 2];
        for code_page in ["", page] {
            let first = aiff(kind, Place::AfterAudio, Beside::Nothing, &entries);
            let mut case = Case::new(name, code_page, &first);
            for beside in BESIDE {
                case.set(&aiff(kind, Place::AfterAudio, beside, &entries));
                let context = format!("{kind:?}, {set}, code page {code_page:?}, {beside:?}");
                check(&mut case, &entries, beside, code_page, &context);
            }
        }
    }
}

fn block(case: &Case) -> TagMap {
    let block = TagEngine::read_block(&case.path, TagBlockKind::AiffText);
    block.unwrap().expect("text chunks").tags
}

fn value(tags: &TagMap, field: &str) -> Option<String> {
    tags.get(&TagField::from_storage_key(field)).cloned()
}

// ---------------------------------------------------------------------------
// 1. The file opens
// ---------------------------------------------------------------------------

/// The steps of the issue, with a correct ID3v2 tag and without one.
#[test]
fn c1_the_steps_of_the_issue() {
    let chunks = [item("NAME", cp1251("Название"))];
    for kind in KINDS {
        for code_page in ["", "windows-1251"] {
            for (id3v2, title) in [(None, "Название"), (Some(id3v2(&MAIN)), "Main title")] {
                let bytes = file(kind, Place::BeforeAudio, id3v2.as_deref(), &chunks);
                let case = Case::new("issue", code_page, &bytes);
                let rows = case.library.app.list_tracks();
                assert_eq!(rows.len(), 1);
                assert!(!rows[0].unreadable, "{kind:?}, {code_page:?}");
                assert_eq!(rows[0].tags["title"], title, "{kind:?}, {code_page:?}");
            }
        }
    }
}

/// One chunk of each kind that is not UTF-8.
#[test]
fn c1_each_chunk_alone() {
    for kind in KINDS {
        for old in [
            item("NAME", cp1251("Название")),
            item("AUTH", cp1251("Автор")),
            item("(c) ", cp1251("Права")),
            item("ANNO", cp1251("Заметка")),
            comments(&[(5, 0, cp1251("Заметка"))]),
            // No text in any encoding.
            item("NAME", [0xFF, 0xFE, 0x01]),
        ] {
            for id3v2 in [None, Some(id3v2(&MAIN))] {
                let context = format!("{kind:?}, {}, ID3v2: {}", old.id, id3v2.is_some());
                let chunks = [old.clone()];
                let bytes = file(kind, Place::BeforeAudio, id3v2.as_deref(), &chunks);
                let mut case = Case::new("each-chunk", "", &bytes);
                if id3v2.is_some() {
                    for (field, text) in MAIN {
                        assert_eq!(
                            value(&case.tags(), field).as_deref(),
                            Some(text),
                            "{context}: {field}"
                        );
                    }
                }
                case.edit(&[BPM], &context);
                case.assert_items(&chunks, &context);
            }
        }
    }
}

/// Three seconds of 8-bit mono sound at 8000 Hz are 64 kbit/s.
#[test]
fn c1_the_audio_properties() {
    for kind in KINDS {
        for place in PLACES {
            for beside in BESIDE {
                let context = format!("{kind:?}, {place:?}, {beside:?}");
                let id3v2 = beside.tag(kind, &mixed());
                let sound = sound(24_000);
                let bytes =
                    file_with_sound(kind, place, id3v2.as_deref(), &items(&mixed()), &sound);
                let case = Case::new("properties", "", &bytes);
                let read = TagEngine::read_with_props(&case.path).unwrap();
                for props in [read.props, TagEngine::read_audio_props(&case.path).unwrap()] {
                    assert_eq!(props.duration_secs, 3, "{context}");
                    assert_eq!(props.sample_rate_hz, Some(8000), "{context}");
                    assert_eq!(props.channels, Some(1), "{context}");
                }
                let duration = TagEngine::read_duration(&case.path).unwrap();
                assert_eq!(duration.as_millis(), 3000, "{context}");
                let row = &case.library.app.list_tracks()[0];
                assert_eq!(row.duration_secs, Some(3), "{context}");
                let bitrate = read.props.bitrate_kbps;
                let of_twin =
                    file_with_sound(kind, place, id3v2.as_deref(), &twin(&mixed()), &sound);
                std::fs::write(&case.path, of_twin).unwrap();
                let of_twin = TagEngine::read_with_props(&case.path).unwrap();
                assert_eq!(bitrate, of_twin.props.bitrate_kbps, "{context}");
                let kinds = |read: &tagrex_core::model::TrackRead| -> Vec<(TagBlockKind, bool)> {
                    let blocks = read.blocks.iter();
                    blocks.map(|block| (block.kind, block.read_from)).collect()
                };
                assert_eq!(kinds(&read), kinds(&of_twin), "{context}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. How TagRex reads old text
// ---------------------------------------------------------------------------

/// The title and a comment with these bytes.
fn titled(kind: Kind, text: &[u8]) -> Vec<u8> {
    let chunks = [item("NAME", text), comments(&[(9, 0, text.to_vec())])];
    file(kind, Place::BeforeAudio, None, &chunks)
}

#[track_caller]
fn assert_title(page: &str, bytes: &[u8], title: &str, context: &str) {
    assert!(std::str::from_utf8(bytes).is_err(), "{context}: UTF-8");
    for kind in KINDS {
        let mut case = Case::new("title", page, &titled(kind, bytes));
        for tags in [case.tags(), block(&case)] {
            for field in ["title", "comment"] {
                assert_eq!(
                    value(&tags, field).as_deref(),
                    Some(title),
                    "{context}, {kind:?}: {field}"
                );
            }
        }
        // An edit of another field does not lose a byte.
        case.edit(&[BPM], context);
        case.assert_items(&case.before.items(), context);
    }
}

/// The bytes are those of the tables of the code pages.
#[test]
fn c2_old_text_is_read_in_the_code_page_of_the_settings() {
    let texts: [(&str, &[u8], &str); 13] = [
        ("windows-1251", &[0xCA, 0xE8, 0xED, 0xEE], "Кино"),
        ("koi8-r", &[0xEB, 0xC9, 0xCE, 0xCF], "Кино"),
        ("koi8-u", &[0xB7, 0xD6, 0xC1, 0xCB], "Їжак"),
        ("windows-1252", b"Don\x92t \xC9t\xE9", "Don’t Été"),
        ("windows-1250", &[0xA3, 0xF3, 0x64, 0x9F], "Łódź"),
        (
            "windows-1253",
            &[0xC5, 0xEB, 0xEB, 0xDC, 0xE4, 0xE1],
            "Ελλάδα",
        ),
        ("windows-1254", &[0xDE, 0x61, 0x72, 0x6B, 0xFD], "Şarkı"),
        ("windows-1257", b"\xC0\xFEuolas", "Ąžuolas"),
        ("shift_jis", &[0x89, 0x66, 0x89, 0xE6], "映画"),
        // The second byte of this letter is a backslash.
        ("shift_jis", &[0x83, 0x5C, 0x83, 0x89], "ソラ"),
        ("gbk", &[0xD6, 0xD0, 0xCE, 0xC4], "中文"),
        ("big5", &[0xA4, 0xA4, 0xA4, 0xE5], "中文"),
        ("euc-kr", &[0xC7, 0xD1, 0xB1, 0xDB], "한글"),
    ];
    for page in LEGACY_CODE_PAGES {
        assert!(texts.iter().any(|(label, _, _)| *label == page), "{page}");
    }
    for (page, bytes, title) in texts {
        assert_title(page, bytes, title, page);
    }
}

/// The code page of the settings goes before what the text looks like.
#[test]
fn c2_the_chosen_code_page_is_not_second_guessed() {
    // `é` in windows-1252 is `й` in windows-1251.
    assert_title("windows-1251", b"Caf\xE9", "Cafй", "Western text");
    assert_title(
        "windows-1252",
        &[0xCA, 0xE8, 0xED, 0xEE],
        "Êèíî",
        "Cyrillic text",
    );
}

#[test]
fn c2_without_a_code_page_text_is_cyrillic_or_western() {
    for title in ["Кино", "Группа крови", "Ёлка в лесу", "Remix 2 - Песня"]
    {
        assert_title("", &cp1251(title), title, title);
    }
    for title in [
        "Café del Mar",
        "Beyoncé",
        "Señor",
        "Don’t Stop",
        "Für Elise",
    ] {
        assert_title("", &Western.bytes(title), title, title);
    }
}

/// 0xAA and 0xD2 are nothing in windows-1253, and these bytes end in the middle of a
/// letter of the other code pages.
#[test]
fn c2_bytes_that_are_no_text_in_the_code_page() {
    assert_title("windows-1253", b"N\xAA 5", "Nª 5", "a Western sign");
    assert_title(
        "windows-1253",
        &cp1251("Тень"),
        "Тень",
        "Cyrillic in windows-1253",
    );
    for page in ["shift_jis", "gbk", "big5", "euc-kr"] {
        assert_title(page, b"Caf\xE9", "Café", page);
    }
    assert_title(
        "shift_jis",
        &cp1251("Кино"),
        "Кино",
        "Cyrillic in Shift_JIS",
    );
}

/// Each text on its own: a Cyrillic one does not make its neighbor Cyrillic.
#[test]
fn c2_cyrillic_and_western_chunks_in_one_file() {
    let entries = [
        text("NAME", Cyrillic, "Кино", b""),
        text("AUTH", Western, "Beyoncé", b""),
        text("ANNO", Western, "Café", b""),
    ];
    let bytes = aiff(Aiff, Place::BothSides, Beside::Nothing, &entries);
    let mut case = Case::new("two-kinds", "", &bytes);
    for (field, text) in fields_of(Aiff, &entries) {
        assert_eq!(value(&case.tags(), field).as_deref(), Some(text), "{field}");
    }
    case.edit(&[BPM], "two kinds");
    case.assert_left(&items(&entries), "two kinds");
}

/// UTF-8 is UTF-8 in each code page, and the setting is asked at each read.
#[test]
fn c2_the_setting_changes_only_old_text() {
    let entries = [
        text("NAME", Cyrillic, "Кино", b""),
        text("AUTH", Utf8, "Кино", b""),
    ];
    let bytes = aiff(Aiff, Place::BeforeAudio, Beside::Nothing, &entries);
    let case = Case::new("setting", "windows-1251", &bytes);
    for (page, title) in [
        ("windows-1251", "Кино"),
        ("windows-1252", "Êèíî"),
        ("koi8-r", "йХМН"),
        ("", "Кино"),
    ] {
        choose_code_page(&case.library.app, page);
        for tags in [case.tags(), block(&case)] {
            assert_eq!(value(&tags, "title").as_deref(), Some(title), "{page:?}");
            assert_eq!(value(&tags, "artist").as_deref(), Some("Кино"), "{page:?}");
        }
        let row = &case.library.app.list_tracks()[0];
        assert_eq!(row.tags["title"], title, "{page:?}: the listing");
    }
}

// ---------------------------------------------------------------------------
// 3. What TagRex shows
// ---------------------------------------------------------------------------

/// Several annotations and comments, some of them old text.
fn many_comments() -> Vec<Entry> {
    vec![
        text("ANNO", Cyrillic, "Первая заметка", b""),
        text("AUTH", Cyrillic, "Автор", b""),
        text("ANNO", Utf8, "Second note", b""),
        Entry::Comments(vec![
            (2_900_000_000, 0, Utf8, "Remark"),
            (2_900_000_001, 1, Cyrillic, "Замечание"),
        ]),
        text("NAME", Cyrillic, "Название", b""),
    ]
}

fn two_annotations() -> Vec<Entry> {
    vec![
        text("ANNO", Utf8, "First note", b""),
        text("AUTH", Cyrillic, "Автор", b"\0"),
        text("ANNO", Cyrillic, "Вторая заметка", b""),
    ]
}

/// The fields are those of the same text in UTF-8, in the file and in the block.
#[test]
fn c1_c3_the_fields_are_those_of_the_same_text_in_utf8() {
    let more = [
        ("many comments", "windows-1251", many_comments()),
        ("two annotations", "windows-1251", two_annotations()),
    ];
    for kind in KINDS {
        for place in PLACES {
            for (set, page, entries) in sets().into_iter().chain(more.clone()) {
                for code_page in ["", page] {
                    let first = twin_aiff(kind, place, Beside::Nothing, &entries);
                    let mut case = Case::new("shown", code_page, &first);
                    for beside in BESIDE {
                        let context =
                            format!("{kind:?}, {place:?}, {set}, {code_page:?}, {beside:?}");
                        case.set(&twin_aiff(kind, place, beside, &entries));
                        let of_twin = (case.tags(), block(&case));
                        case.set(&aiff(kind, place, beside, &entries));
                        assert_eq!((case.tags(), block(&case)), of_twin, "{context}");
                    }
                }
            }
        }
    }
}

#[test]
fn c3_the_fields_of_a_file_with_only_text_chunks_are_in_the_library() {
    for (set, page, entries) in [
        ("mixed", "windows-1251", mixed()),
        ("Western", "windows-1252", western()),
    ] {
        for kind in KINDS {
            for code_page in ["", page] {
                let bytes = aiff(kind, Place::BeforeAudio, Beside::Nothing, &entries);
                let case = Case::new("listing", code_page, &bytes);
                let rows = case.library.app.list_tracks();
                assert_eq!(rows.len(), 1);
                assert!(!rows[0].unreadable);
                for (field, text) in fields_of(kind, &entries) {
                    let shown = rows[0].tags.get(field).map(String::as_str);
                    assert_eq!(shown, Some(text), "{kind:?}, {set}, {code_page:?}: {field}");
                }
            }
        }
    }
}

#[test]
fn c3_an_edit_of_one_field_leaves_the_values_of_the_others() {
    for (set, page, entries) in sets() {
        for code_page in ["", page] {
            let bytes = aiff(Aiff, Place::BeforeAudio, Beside::Nothing, &entries);
            let mut case = Case::new("others", code_page, &bytes);
            for (field, new) in [
                ("title", "Новое"),
                ("artist", "New artist"),
                ("comment", "Une année"),
                ("album", "New album"),
            ] {
                let context = format!("{set}, {code_page:?}, {field}");
                case.set(&bytes);
                case.edit(&[(field, Some(new))], &context);
                for (other, text) in fields_of(Aiff, &entries) {
                    let expected = if other == field { new } else { text };
                    let shown = value(&case.tags(), other);
                    assert_eq!(shown.as_deref(), Some(expected), "{context}: {other}");
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. An edit keeps what it does not change
// ---------------------------------------------------------------------------

#[test]
fn c4_c6_an_edit_of_a_field_that_the_chunks_do_not_have() {
    each(
        "other-field",
        |case, entries, beside, code_page, context| {
            case.edit(&[BPM], context);
            let left = after_edit(case.kind, entries, beside, code_page, &[BPM]);
            case.assert_left(&left, context);
        },
    );
}

#[test]
fn c4_wherever_the_chunks_stand() {
    for place in PLACES {
        for (set, page, entries) in sets() {
            for code_page in ["", page] {
                for beside in BESIDE {
                    let context = format!("{place:?}, {set}, {code_page:?}, {beside:?}");
                    let bytes = aiff(Aiff, place, beside, &entries);
                    let mut case = Case::new("place", code_page, &bytes);
                    let edits = [("title", Some("New title"))];
                    case.edit(&edits, &context);
                    let left = after_edit(Aiff, &entries, beside, code_page, &edits);
                    case.assert_left(&left, &context);
                }
            }
        }
    }
}

/// After the first edit the file has an ID3v2 tag, also when it had none before.
#[test]
fn c4_the_chunks_stay_over_several_edits() {
    each("several", |case, entries, beside, code_page, context| {
        let mut done: Vec<Edit> = Vec::new();
        for edit in [
            BPM,
            ("artist", Some("New artist")),
            ("album", Some("New album")),
            ("bpm", None),
        ] {
            case.edit(&[edit], context);
            done.push(edit);
        }
        let left = after_edit(case.kind, entries, beside, code_page, &done);
        case.assert_left(&left, context);
    });
}

/// Only the title is changed. The comment keeps its times and its markers, the lengths
/// that fill up an odd text too.
#[test]
fn c4_a_comment_chunk_keeps_its_times_and_markers() {
    let times = [
        (0, 0, b"ASCII".to_vec()),
        (2_600_000_000, 1, cp1251("Чётная!!")),
        (u32::MAX, 0xFFFF, cp1251("Нечётная")),
        (7, 0, Vec::new()),
        (8, 0, "Ёлка".as_bytes().to_vec()),
    ];
    // Each comment alone is the old text once.
    for old in [&times[..], &times[..2], &times[1..], &times[2..4]] {
        let list = [comments(old), item("NAME", cp1251("Название"))];
        for kind in KINDS {
            for code_page in ["", "windows-1251"] {
                for id3v2 in [None, Some(id3v2(&NONE_OF_BLOCK))] {
                    let bytes = file(kind, Place::BeforeAudio, id3v2.as_deref(), &list);
                    let mut case = Case::new("times", code_page, &bytes);
                    for edit in [BPM, ("title", Some("New title")), ("title", None)] {
                        let context = format!("{kind:?}, {code_page:?}, {edit:?}");
                        case.set(&bytes);
                        case.edit(&[edit], &context);
                        let now = case.now().items();
                        let now: Vec<_> = now.into_iter().filter(|i| i.id == "COMT").collect();
                        assert_eq!(now.len(), 1, "{context}");
                        assert_eq!(comments_in(&now[0].value), old, "{context}");
                        assert_eq!(listed(&now), listed(&list[..1]), "{context}");
                    }
                }
            }
        }
    }
}

/// Two annotations, and a comment chunk beside them.
#[test]
fn c4_several_annotations_stay() {
    for entries in [two_annotations(), many_comments()] {
        for kind in KINDS {
            for code_page in ["", "windows-1251"] {
                for beside in [Beside::Nothing, Beside::OtherFields] {
                    let bytes = aiff(kind, Place::BothSides, beside, &entries);
                    let mut case = Case::new("annotations", code_page, &bytes);
                    for edit in [BPM, ("artist", Some("New artist")), ("artist", None)] {
                        let context = format!("{kind:?}, {code_page:?}, {beside:?}, {edit:?}");
                        case.set(&bytes);
                        case.edit(&[edit], &context);
                        let left = after_edit(kind, &entries, beside, code_page, &[edit]);
                        case.assert_left(&left, &context);
                    }
                }
            }
        }
    }
}

/// Every byte of the UTF-8 chunks too: the file has old text, so criterion 9 does not ask
/// for the zero bytes of an earlier version.
#[test]
fn c4_the_utf8_chunks_beside_old_text_keep_their_bytes() {
    let title = item("NAME", cp1251("Старое название"));
    let others = [
        item("AUTH", "Zero bytes\0\0"),
        item("ANNO", "One zero byte\0"),
        item("(c) ", "  Spaces  "),
    ];
    let list = [std::slice::from_ref(&title), &others].concat();
    for code_page in ["", "windows-1251"] {
        for id3v2 in [None, Some(id3v2(&NONE_OF_BLOCK))] {
            let bytes = file(Aiff, Place::BeforeAudio, id3v2.as_deref(), &list);
            let mut case = Case::new("utf8-beside", code_page, &bytes);
            for edit in [BPM, ("title", Some("New title")), ("title", None)] {
                let context = format!("{code_page:?}, ID3v2: {}, {edit:?}", id3v2.is_some());
                case.set(&bytes);
                case.edit(&[edit], &context);
                let now = without(Aiff, &case.now().items(), "title");
                assert_eq!(sorted(&now), sorted(&others), "{context}");
                case.assert_others(&context);
            }
        }
    }
}

/// The changes that are not of a field.
#[test]
fn c4_c8_a_change_of_images_or_of_another_block_keeps_the_chunks() {
    for (set, page, entries) in sets() {
        for code_page in ["", page] {
            let bytes = aiff(Aiff, Place::BeforeAudio, Beside::TheSame, &entries);
            let mut case = Case::new("no-field", code_page, &bytes);
            let tags = case.tags();
            let paths = [case.path.clone()];
            let app = &case.library.app;
            let plans = [
                app.preview_cover_embed(&paths, &undo_harness::cover()),
                app.preview_convert_tag_block(&paths, "id3v2", "id3v2", Some("id3v23")),
                app.preview_remove_tag_block(&paths, "id3v2"),
            ];
            for (n, plan) in plans.into_iter().enumerate() {
                let context = format!("{set}, {code_page:?}, change {n}");
                case.set(&bytes);
                let plan = plan.unwrap();
                assert_eq!(plan.changes.len(), 1, "{context}");
                let id = case.apply(&plan);
                case.assert_left(&items(&entries), &context);
                case.assert_back_and_forth(id, &tags, &context);
            }
        }
    }
}

/// "Fix encoding" writes the text of the ID3v2 tag again. It changes no value.
#[test]
fn c4_c7_a_fixed_encoding_of_the_id3v2_tag_keeps_the_chunks() {
    let title = cp1251("Старое название");
    let tag = id3_tag(3, &[id3_frame(3, b"TIT2", &[&[0], &title[..]].concat())]);
    let list = [item("NAME", title), item("(c) ", cp1251("Права"))];
    let bytes = file(Aiff, Place::BeforeAudio, Some(&tag), &list);
    let mut case = Case::new("fix", "windows-1251", &bytes);
    let before = case.tags();
    let plan = case
        .library
        .app
        .preview_fix_encoding(std::slice::from_ref(&case.path));
    let id = case.apply(&plan.unwrap());
    assert_eq!(
        TagEngine::has_legacy_id3v2_text(&case.path).ok(),
        Some(false)
    );
    assert_eq!(case.tags(), before);
    case.assert_left(&list, "fixed");
    case.assert_back_and_forth(id, &before, "fixed");
}

// ---------------------------------------------------------------------------
// 5. A field that the edit changes
// ---------------------------------------------------------------------------

const NEW: [(&str, &str); 3] = [
    ("title", "Новое название"),
    ("artist", "New artist"),
    ("comment", "Une année"),
];

#[test]
fn c5_a_chunk_gets_the_new_value_in_utf8_or_goes() {
    each("changed", |case, entries, beside, code_page, context| {
        let bytes = std::fs::read(&case.path).unwrap();
        for (field, new) in NEW {
            for value in [Some(new), None] {
                let edits = [(field, value)];
                let context = format!("{context}, {edits:?}");
                case.set(&bytes);
                if value.is_none() && !case.tags().contains_key(&TagField::from_storage_key(field))
                {
                    continue;
                }
                case.edit(&edits, &context);
                let left = after_edit(case.kind, entries, beside, code_page, &edits);
                case.assert_left(&left, &context);
                let had = !only(case.kind, &case.before.items(), field).is_empty();
                let now = only(case.kind, &case.now().items(), field);
                let now: Vec<_> = now.into_iter().map(|item| item.value).collect();
                let expected = value.filter(|_| had).map(|value| value.as_bytes().to_vec());
                assert_eq!(now, Vec::from_iter(expected), "{context}");
            }
        }
    });
}

#[test]
fn c5_an_edit_of_all_fields() {
    each("all-fields", |case, entries, beside, code_page, context| {
        let edits = NEW.map(|(field, new)| (field, Some(new)));
        case.edit(&edits, context);
        let left = after_edit(case.kind, entries, beside, code_page, &edits);
        case.assert_left(&left, context);
    });
}

/// The comment is in several chunks. Nothing of the old ones is left: the file has one
/// annotation with the new value, as a file in UTF-8 has it, or none.
#[test]
fn c5_a_new_comment_replaces_all_old_ones() {
    for entries in [two_annotations(), many_comments()] {
        for code_page in ["", "windows-1251"] {
            for beside in BESIDE {
                let bytes = aiff(Aiff, Place::BothSides, beside, &entries);
                let mut case = Case::new("all-comments", code_page, &bytes);
                for value in [Some("Новая заметка"), None] {
                    let context = format!("{code_page:?}, {beside:?}, {value:?}");
                    case.set(&bytes);
                    case.edit(&[("comment", value)], &context);
                    let now = only(Aiff, &case.now().items(), "comment");
                    let expected = Vec::from_iter(value.map(|value| item("ANNO", value)));
                    assert_eq!(listed(&now), listed(&expected), "{context}");
                }
            }
        }
    }
}

/// "Clear tags" leaves only the chunk that TagRex has no field of its own for.
#[test]
fn c5_c4_a_clear_of_all_fields_leaves_the_rights() {
    for (set, page, entries) in sets() {
        for code_page in ["", page] {
            for beside in [Beside::Nothing, Beside::TheSame] {
                let context = format!("{set}, {code_page:?}, {beside:?}");
                let clear = |case: &mut Case| {
                    let paths = [case.path.clone()];
                    let plan = case.library.app.preview_clear_tags(&paths).unwrap();
                    case.apply(&plan)
                };
                let of_twin = {
                    let bytes = twin_aiff(Aiff, Place::BeforeAudio, beside, &entries);
                    let mut case = Case::new("clear-twin", code_page, &bytes);
                    clear(&mut case);
                    case.tags()
                };
                let bytes = aiff(Aiff, Place::BeforeAudio, beside, &entries);
                let mut case = Case::new("clear", code_page, &bytes);
                let id = clear(&mut case);
                let rights = items(&entries);
                let rights: Vec<_> = rights.into_iter().filter(|i| i.id == "(c) ").collect();
                case.assert_left(&rights, &context);
                assert_eq!(case.tags(), of_twin, "{context}: the fields");
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 6. Old text that differs from the ID3v2 tag
// ---------------------------------------------------------------------------

/// The write alone, with the fields as they are.
#[test]
fn c6_a_write_without_a_change_of_a_field() {
    each("write", |case, entries, beside, code_page, context| {
        let before = case.tags();
        TagEngine::write(&TagEngine::read(&case.path).unwrap()).unwrap();
        let left = after_edit(case.kind, entries, beside, code_page, &[]);
        case.assert_left(&left, context);
        assert_eq!(case.tags(), before, "{context}: the fields");
    });
}

/// Only one chunk differs. With the code page it gets the value of the ID3v2 tag, and the
/// others keep their bytes. Without it all of them stay.
#[test]
fn c6_only_the_chunk_that_differs_is_replaced() {
    let entries = all_cyrillic();
    let mut fields = fields_of(Aiff, &entries);
    fields
        .iter_mut()
        .find(|(name, _)| *name == "artist")
        .unwrap()
        .1 = "Виктор Цой";
    let tag = id3v2(&fields);
    let bytes = file(Aiff, Place::AfterAudio, Some(&tag), &items(&entries));
    for code_page in ["", "windows-1251"] {
        let mut case = Case::new("one-differs", code_page, &bytes);
        case.edit(&[BPM], code_page);
        let mut left = items(&entries);
        if !code_page.is_empty() {
            left[1] = item("AUTH", "Виктор Цой");
        }
        case.assert_left(&left, code_page);
    }
}

/// The comment is longer than the 65,535 bytes that a `COMT` chunk has room for when its
/// 40,000 letters are in UTF-8.
#[test]
fn c3_c4_a_long_comment_keeps_its_bytes() {
    let letters: String = ('а'..='я').cycle().take(40_000).collect();
    let remark = comments(&[(2_600_000_000, 1, cp1251(&letters))]);
    for kind in [Aiff, Aifc] {
        for code_page in ["", "windows-1251"] {
            for (title, edit) in [
                (Some("Old title"), Some("New title")),
                (Some("Old title"), None),
                (None, Some("New title")),
            ] {
                let context = format!("{kind:?}, {code_page:?}, {title:?} to {edit:?}");
                let mut list: Vec<Item> = title.iter().map(|old| item("NAME", old)).collect();
                list.push(remark.clone());
                let bytes = file(kind, Place::BeforeAudio, None, &list);
                let mut case = Case::new("long-comment", code_page, &bytes);
                let tags = case.tags();
                assert!(
                    value(&tags, "comment").as_ref() == Some(&letters),
                    "{context}: the comment"
                );
                let id = case.edit(&[("title", edit)], &context);
                let now = only(kind, &case.now().items(), "comment");
                assert!(
                    now == [remark.clone()],
                    "{context}: the chunk is another one"
                );
                case.assert_others(&context);
                case.assert_back_and_forth(id, &tags, &context);
            }
        }
    }
}

/// Several annotations and comments beside another comment in the ID3v2 tag. They are one
/// field. With the code page they become the one of the ID3v2 tag, as in UTF-8. Without
/// it, or when one of them is no text in it, all of them stay, the ones in UTF-8 too.
#[test]
fn c6_several_annotations_beside_another_comment() {
    let shadow = cp1251("Тень");
    let not_sure = vec![
        item("ANNO", "First note"),
        item("ANNO", &shadow),
        comments(&[(5, 1, b"Remark".to_vec()), (6, 0, shadow)]),
    ];
    for (page, chunks) in [
        ("windows-1251", items(&two_annotations())),
        ("windows-1251", items(&many_comments())),
        ("windows-1253", not_sure),
    ] {
        let bytes = file(Aiff, Place::BeforeAudio, Some(&id3v2(&MAIN)), &chunks);
        for code_page in ["", page] {
            let mut case = Case::new("other-comment", code_page, &bytes);
            let mut expected = only(Aiff, &chunks, "comment");
            if code_page == "windows-1251" {
                expected = vec![item("ANNO", "Main note")];
            }
            for edit in [BPM, ("artist", Some("New artist")), ("title", None)] {
                case.set(&bytes);
                case.edit(&[edit], code_page);
                let now = only(Aiff, &case.now().items(), "comment");
                assert_eq!(sorted(&now), sorted(&expected), "{code_page:?}, {edit:?}");
            }
        }
    }
}

/// A code page is set, but the title is no text in it. TagRex is as unsure of it as with no
/// code page, so only an edit of the title replaces it. The artist is text in the code
/// page, or UTF-8, and gets the value of the ID3v2 tag.
#[test]
fn c6_bytes_that_are_no_text_in_the_code_page_are_not_sure() {
    for (page, title, artist) in [
        ("windows-1253", cp1251("Тень"), vec![0xC5, 0xEB, 0xEB, 0xDC]),
        ("shift_jis", cp1251("Кино"), vec![0x89, 0x66, 0x89, 0xE6]),
        ("big5", Western.bytes("Café"), b"Old artist".to_vec()),
    ] {
        let list = [
            item("NAME", &title),
            item("AUTH", artist),
            comments(&[(5, 0, title.clone())]),
        ];
        let bytes = file(Aiff, Place::BeforeAudio, Some(&id3v2(&MAIN)), &list);
        let mut case = Case::new("not-sure", page, &bytes);
        let tags = case.tags();
        for (edit, title) in [
            (BPM, Some(list[0].clone())),
            (
                ("title", Some("New title")),
                Some(item("NAME", "New title")),
            ),
            (("title", None), None),
        ] {
            let context = format!("{page}, {edit:?}");
            case.set(&bytes);
            let id = case.edit(&[edit], &context);
            let mut left = vec![item("AUTH", "Main artist"), list[2].clone()];
            left.extend(title);
            case.assert_left(&left, &context);
            case.assert_back_and_forth(id, &tags, &context);
        }
    }
}

/// An old program wrote the same bytes in both tags, and calls them Latin-1 in ID3v2.
/// With the code page both say the same. Without it they differ, but TagRex cannot be
/// sure, so the chunk stays too.
#[test]
fn c6_c4_the_same_bytes_in_both_tags_stay() {
    let title = cp1251("Старое название");
    let artist = cp1251("Исполнитель");
    let frame = |id: &[u8; 4], text: &[u8]| id3_frame(3, id, &[&[0], text].concat());
    let tag = id3_tag(3, &[frame(b"TIT2", &title), frame(b"TPE1", &artist)]);
    let list = [item("NAME", title), item("AUTH", artist)];
    let bytes = file(Aiff, Place::BeforeAudio, Some(&tag), &list);
    for code_page in ["", "windows-1251"] {
        for edit in [BPM, ("artist", Some("New artist"))] {
            let context = format!("{code_page:?}, {edit:?}");
            let mut case = Case::new("same-bytes", code_page, &bytes);
            let before = case.tags();
            let id = case.edit(&[edit], &context);
            let mut left = list.to_vec();
            if edit != BPM {
                left[1] = item("AUTH", "New artist");
            }
            case.assert_left(&left, &context);
            case.assert_back_and_forth(id, &before, &context);
        }
    }
}

// ---------------------------------------------------------------------------
// 7. Undo and redo
// ---------------------------------------------------------------------------

#[test]
fn c7_undo_redo_and_undo_again() {
    each("undo", |case, _, _, _, context| {
        let bytes = std::fs::read(&case.path).unwrap();
        let tags = case.tags();
        let set = NEW.map(|(field, new)| (field, Some(new)));
        for edits in [&[BPM][..], &[("title", None)], &set] {
            let context = format!("{context}, {edits:?}");
            case.set(&bytes);
            let id = case.edit(edits, &context);
            case.assert_back_and_forth(id, &tags, &context);
        }
    });
}

#[test]
fn c7_wherever_the_chunks_stand() {
    for place in PLACES {
        for (n, beside) in BESIDE.into_iter().enumerate() {
            let kind = KINDS[n % 2];
            for (code_page, entries) in [
                ("", mixed()),
                ("windows-1251", many_comments()),
                ("", two_annotations()),
            ] {
                let context = format!("{kind:?}, {place:?}, {beside:?}, {code_page:?}");
                let bytes = aiff(kind, place, beside, &entries);
                let mut case = Case::new("undo-place", code_page, &bytes);
                let tags = case.tags();
                let edits = [("artist", Some("New artist")), ("comment", None)];
                let id = case.edit(&edits, &context);
                case.assert_back_and_forth(id, &tags, &context);
            }
        }
    }
}

/// The app removes the text chunks in a batch.
#[test]
fn c7_c8_the_undo_of_removed_chunks() {
    each("removed", |case, _, _, _, context| {
        let tags = case.tags();
        let paths = [case.path.clone()];
        let plan = case.library.app.preview_remove_tag_block(&paths, "aiff");
        let id = case.apply(&plan.unwrap());
        assert_eq!(listed(&case.now().items()), [""; 0], "{context}");
        case.assert_others(context);
        case.assert_back_and_forth(id, &tags, context);
    });
}

/// The person changes the setting between the batch and its undo.
#[test]
fn c7_an_undo_in_another_code_page() {
    for (before, after) in [
        ("", "windows-1251"),
        ("windows-1251", ""),
        ("windows-1251", "koi8-r"),
        ("koi8-r", "shift_jis"),
    ] {
        for entries in [mixed(), one_old_comment()] {
            for beside in BESIDE {
                for edits in [&[BPM][..], &[("title", Some("New"))]] {
                    let context = format!("{before:?}, then {after:?}, {beside:?}, {edits:?}");
                    let bytes = aiff(Aiff, Place::BeforeAudio, beside, &entries);
                    let mut case = Case::new("other-page", before, &bytes);
                    let id = case.edit(edits, &context);
                    choose_code_page(&case.library.app, after);
                    case.undo(id, &context);
                    case.assert_back(&context);
                }
            }
        }
    }
}

/// Files with several kinds of chunks, each with its own bytes, one in UTF-8, and one
/// without text chunks.
fn several(library: &Library) -> Vec<(PathBuf, Parts)> {
    let mut files = Vec::new();
    for (n, (_, _, entries)) in sets().iter().enumerate() {
        for (kind, place, beside) in [
            (Aiff, Place::BeforeAudio, Beside::Nothing),
            (Aifc, Place::AfterAudio, Beside::OtherValues),
            (Aiff, Place::BothSides, Beside::TheSame),
        ] {
            let name = format!("{n} {beside:?}.{}", kind.extension());
            files.push((name, aiff(kind, place, beside, entries)));
        }
    }
    let comments = aiff(Aiff, Place::BothSides, Beside::Nothing, &many_comments());
    files.push(("comments.aiff".to_string(), comments));
    let utf8 = twin_aiff(Aiff, Place::BeforeAudio, Beside::OtherFields, &mixed());
    files.push(("utf8.aiff".to_string(), utf8));
    let none = file(Aiff, Place::BeforeAudio, Some(&id3v2(&MAIN)), &[]);
    files.push(("none.aiff".to_string(), none));
    let save = |(name, bytes): (String, Vec<u8>)| (library.file(&name, &bytes), Parts::cut(&bytes));
    files.into_iter().map(save).collect()
}

#[test]
fn c7_a_batch_of_several_files() {
    for code_page in ["", "windows-1251"] {
        let mut library = Library::open_in_code_page("batch", code_page);
        let files = several(&library);
        let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.clone()).collect();
        let before: Vec<TagMap> = paths.iter().map(|path| tags(path)).collect();
        let edits = [("title", Some("New title")), BPM];
        let plan = plan_for(&library.app, &paths, &edits);
        let mut id = library.apply(&plan).id;
        for step in 0..3 {
            for ((path, parts), tags_before) in files.iter().zip(&before) {
                let context = format!("{code_page:?}, {}, apply {step}", path.display());
                assert_eq!(tags(path), edited(tags_before, &edits), "{context}");
                assert_same_others(&Parts::of(path), parts, &context);
            }
            if step == 2 {
                library.restart();
            }
            library.app.undo(id).unwrap();
            for ((path, parts), tags_before) in files.iter().zip(&before) {
                let context = format!("{code_page:?}, {}, undo {step}", path.display());
                assert_same_text(&Parts::of(path), parts, &context);
                assert_eq!(tags(path), *tags_before, "{context}");
            }
            if step < 2 {
                let again = library.app.redo_with(&mut |_| {}).unwrap();
                id = again.expect("a batch to redo").id;
            }
        }
    }
}

/// "Undo the untouched": the artist was edited again after the batch, the title was not.
#[test]
fn c7_the_undo_of_the_other_fields_gives_their_chunks_back() {
    for code_page in ["", "windows-1251"] {
        for beside in [Beside::Nothing, Beside::TheSame] {
            let context = format!("{code_page:?}, {beside:?}");
            let bytes = aiff(Aiff, Place::BeforeAudio, beside, &all_cyrillic());
            let mut case = Case::new("untouched", code_page, &bytes);
            let edits = [("title", Some("New title")), ("artist", Some("New artist"))];
            let id = case.edit(&edits, &context);
            let later = [("artist", Some("Later artist"))];
            case.edit(&later, &context);
            let app = &mut case.library.app;
            app.undo_with_mode(id, UndoMode::KeepChanged, &mut |_| {})
                .unwrap_or_else(|err| panic!("{context}: {err}"));
            let left = after_edit(Aiff, &all_cyrillic(), beside, code_page, &later);
            case.assert_left(&left, &context);
        }
    }
}

// ---------------------------------------------------------------------------
// 8. Covers, and the removal of the chunks
// ---------------------------------------------------------------------------

fn image(seed: u8, kind: CoverKind) -> CoverArt {
    CoverArt {
        mime: "image/jpeg".to_string(),
        data: mka_fixture::jpeg_bytes(seed),
        kind,
        description: String::new(),
    }
}

/// The ID3v2 tag says the same or nothing, so the write of a cover has no reason to
/// replace a chunk.
#[test]
fn c8_c4_covers_can_be_read_and_written() {
    let images = [image(1, CoverKind::Front), image(2, CoverKind::Back)];
    for (set, page, entries) in sets() {
        for kind in KINDS {
            for code_page in ["", page] {
                for beside in [Beside::Nothing, Beside::TheSame, Beside::OtherFields] {
                    let context = format!("{kind:?}, {set}, {code_page:?}, {beside:?}");
                    let bytes = aiff(kind, Place::BeforeAudio, beside, &entries);
                    let case = Case::new("covers", code_page, &bytes);
                    let path = &case.path;
                    let tags = case.tags();
                    let covers = || TagEngine::read_covers(path).unwrap();
                    assert_eq!(covers(), [], "{context}");
                    for images in [&images[..1], &images, &[]] {
                        TagEngine::write_covers(path, images).unwrap();
                        assert_eq!(covers(), images, "{context}");
                        let first = TagEngine::read_cover(path).unwrap();
                        assert_eq!(first.as_ref(), images.first(), "{context}");
                        case.assert_left(&items(&entries), &context);
                        assert_eq!(case.tags(), tags, "{context}: the fields");
                    }
                }
            }
        }
    }
}

#[test]
fn c8_the_text_chunks_can_be_removed() {
    each("remove", |case, _, beside, _, context| {
        TagEngine::remove_block(&case.path, TagBlockKind::AiffText).unwrap();
        assert_eq!(listed(&case.now().items()), [""; 0], "{context}");
        case.assert_others(context);
        assert_eq!(case.now().id3v2(), case.before.id3v2(), "{context}");
        let left = TagEngine::read_block(&case.path, TagBlockKind::AiffText);
        assert_eq!(left.unwrap(), None, "{context}");
        if beside == Beside::Nothing {
            assert_eq!(case.tags(), TagMap::new(), "{context}");
        }
    });
}

/// The other block can be removed too, and the chunks stay as they are.
#[test]
fn c8_c4_the_id3v2_tag_can_be_removed() {
    each("remove-id3v2", |case, _, beside, _, context| {
        if beside == Beside::Nothing {
            return;
        }
        TagEngine::remove_block(&case.path, TagBlockKind::Id3v2).unwrap();
        assert_eq!(case.now().id3v2(), None, "{context}");
        case.assert_back(context);
    });
}

// ---------------------------------------------------------------------------
// 9. Files without old text
// ---------------------------------------------------------------------------

/// The chunks and the hash of the whole file as commit bc2c53b wrote them. This is the
/// one expected value that comes from the app, because the criterion is about it.
#[test]
fn c9_guard_a_file_without_old_text_gets_the_same_bytes() {
    let mut now = Vec::new();
    for code_page in ["", "windows-1251"] {
        now.clear();
        for (n, entries) in [mixed(), one_old_comment(), many_comments()]
            .iter()
            .enumerate()
        {
            for beside in [Beside::Nothing, Beside::OtherFields, Beside::OtherValues] {
                let kind = KINDS[n % 2];
                let bytes = twin_aiff(kind, PLACES[n], beside, entries);
                let mut case = Case::new("utf8", code_page, &bytes);
                for edit in [BPM, ("title", Some("Новое название")), ("comment", None)]
                {
                    case.set(&bytes);
                    case.edit(&[edit], "UTF-8");
                    let bytes = std::fs::read(&case.path).unwrap();
                    now.push(format!("{n}, {beside:?}, {}", edit.0));
                    now.push(format!("{} bytes, {:016x}", bytes.len(), hash(&bytes)));
                    now.extend(listed(&case.now().items()));
                }
            }
        }
        let base: Vec<&str> = include_str!("fixtures/aiff-text-utf8.txt")
            .lines()
            .collect();
        assert!(
            now == base,
            "{code_page:?}: other bytes:\n{}",
            now.join("\n")
        );
    }
}

/// The ID3v2 tag that an edit writes does not depend on the encoding of the chunks.
#[test]
fn c9_the_id3v2_tag_is_the_one_of_a_file_in_utf8() {
    each("id3v2", |case, entries, beside, _, context| {
        let edits = [("title", Some("New title"))];
        case.edit(&edits, context);
        let of_old = case.now().id3v2().cloned();
        case.set(&twin_aiff(case.kind, Place::AfterAudio, beside, entries));
        case.edit(&edits, context);
        assert!(of_old.is_some(), "{context}");
        assert_eq!(of_old, case.now().id3v2().cloned(), "{context}");
    });
}

// ---------------------------------------------------------------------------
// 10. A failed write, and a damaged file
// ---------------------------------------------------------------------------

/// A write that a full disk stops, at many places of the file.
#[cfg(unix)]
#[test]
fn c10_a_write_that_fails_leaves_the_file() {
    write_limit::alone("c10_a_write_that_fails_leaves_the_file", || {
        for place in PLACES {
            for code_page in ["", "windows-1251"] {
                let id3v2 = Beside::OtherValues.tag(Aiff, &mixed());
                let sound = sound(60_001);
                let list = items(&mixed());
                let bytes = file_with_sound(Aiff, place, id3v2.as_deref(), &list, &sound);
                let case = Case::new("full-disk", code_page, &bytes);
                let mut track = TagEngine::read(&case.path).unwrap();
                let title = "A long title ".repeat(1000);
                let title = title.trim_end();
                track.tags.insert(TagField::Title, title.to_string());
                TagEngine::write(&track).unwrap();
                let whole = std::fs::metadata(&case.path).unwrap().len() as usize;
                assert!(whole > bytes.len() + 5_000);
                let edits = [("title", Some(title))];
                let left = after_edit(Aiff, &mixed(), Beside::OtherValues, code_page, &edits);
                let mut stopped = 0;
                for limit in [
                    bytes.len() / 2,
                    bytes.len() - 1,
                    bytes.len(),
                    bytes.len() + 100,
                    (bytes.len() + whole) / 2,
                    whole - 1_000,
                    whole - 1,
                ] {
                    for once in [false, true] {
                        let context = format!("{place:?}, {code_page:?}, {limit}, {once}");
                        std::fs::write(&case.path, &bytes).unwrap();
                        let write = || TagEngine::write(&track);
                        let (result, _) = write_limit::with(limit, once, write);
                        if result.is_err() {
                            stopped += 1;
                            let now = std::fs::read(&case.path).unwrap();
                            assert!(now == bytes, "{context}: the file is another one");
                        } else {
                            case.assert_left(&left, &context);
                        }
                    }
                }
                assert!(stopped >= 6, "{place:?}, {code_page:?}: {stopped} failed");
            }
        }
    });
}

/// One file of the batch is read-only, each in turn. The other one is as it was too.
#[cfg(unix)]
#[test]
fn c10_a_batch_that_stops_at_a_read_only_file() {
    use undo_harness::Shut;
    for code_page in ["", "windows-1251"] {
        for locked in [0, 1] {
            let mut library = Library::open_in_code_page("read-only", code_page);
            let bytes = aiff(Aiff, Place::BeforeAudio, Beside::OtherValues, &mixed());
            let paths = ["A", "B"].map(|dir| library.file(&format!("{dir}/track.aiff"), &bytes));
            let plan = plan_for(&library.app, &paths, &[("title", Some("New title"))]);
            let (Some(_folder), Some(_file)) = (
                Shut::folder(paths[locked].parent().unwrap()),
                Shut::new(&paths[locked], 0o444),
            ) else {
                return;
            };
            assert!(library.app.apply(&plan).is_err());
            assert!(std::fs::read(&paths[locked]).unwrap() == bytes);
            for path in &paths {
                let context = format!("{code_page:?}, locked: {locked}, {}", path.display());
                assert_same_text(&Parts::of(path), &Parts::cut(&bytes), &context);
            }
        }
    }
}

/// Cancel in the middle of a batch.
#[test]
fn c7_c10_a_batch_that_is_cancelled() {
    for code_page in ["", "windows-1251"] {
        let mut library = Library::open_in_code_page("cancel", code_page);
        let files = several(&library);
        let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.clone()).collect();
        let before: Vec<TagMap> = paths.iter().map(|path| tags(path)).collect();
        let plan = plan_for(&library.app, &paths, &[("title", Some("New title"))]);
        let cancel = AtomicBool::new(false);
        let mut steps = 0;
        let result = library.app.apply_with(
            &plan,
            &mut |_| {
                steps += 1;
                if steps == files.len() - 2 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        );
        assert!(result.is_err(), "the cancel came too late");
        for ((path, parts), tags_before) in files.iter().zip(&before) {
            let context = format!("{code_page:?}, {}", path.display());
            assert_same_text(&Parts::of(path), parts, &context);
            assert_eq!(tags(path), *tags_before, "{context}");
        }
    }
}

/// `bytes` with the first `from` replaced. The two have one length.
fn replaced(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let at = bytes.windows(from.len()).position(|part| part == from);
    let at = at.expect("the bytes to replace");
    let mut bytes = bytes.to_vec();
    bytes[at..at + to.len()].copy_from_slice(to);
    bytes
}

/// The same damage in a file with UTF-8 and with old text: neither opens, and a write
/// does not touch it.
#[test]
fn c10_guard_a_damaged_file_still_gives_an_error() {
    type Damage = fn(&[u8]) -> Vec<u8>;
    let damages: [(&str, Damage); 5] = [
        ("no COMM chunk", |bytes| replaced(bytes, b"COMM", b"XXXX")),
        ("no SSND chunk", |bytes| replaced(bytes, b"SSND", b"XXXX")),
        ("another form", |bytes| replaced(bytes, b"AIFF", b"XXXX")),
        ("no form", |bytes| replaced(bytes, b"FORM", b"XXXX")),
        ("cut in the COMM chunk", |bytes| bytes[..26].to_vec()),
    ];
    for code_page in ["", "windows-1251"] {
        for beside in [Beside::Nothing, Beside::OtherValues] {
            let whole = aiff(Aiff, Place::AfterAudio, beside, &mixed());
            let case = Case::new("damaged", code_page, &whole);
            let track = tagrex_core::model::TrackFile {
                path: case.path.clone(),
                format: tagrex_core::model::AudioFormat::Aiff,
                tags: TagMap::from_iter([(TagField::Title, "New title".to_string())]),
            };
            for (name, damage) in damages {
                let context = format!("{name}, {code_page:?}, {beside:?}");
                for bytes in [
                    twin_aiff(Aiff, Place::AfterAudio, beside, &mixed()),
                    whole.clone(),
                ] {
                    let bytes = damage(&bytes);
                    std::fs::write(&case.path, &bytes).unwrap();
                    assert!(TagEngine::read(&case.path).is_err(), "{context}: it opens");
                    assert!(TagEngine::write(&track).is_err(), "{context}: a write");
                    let now = std::fs::read(&case.path).unwrap();
                    assert!(now == bytes, "{context}: the write changed the file");
                }
            }
        }
    }
}
