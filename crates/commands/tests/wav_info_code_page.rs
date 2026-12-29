//! #1089: an edit of a WAV keeps the items of its RIFF INFO list that are not UTF-8, and
//! TagRex reads them. The numbers in the names are the acceptance criteria of the issue.
//! A test with `guard` in its name holds what the app did before the issue too.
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

use code_page_harness::Kind::Wav;
use code_page_harness::Page::*;
use code_page_harness::*;
use lyrics_fixture::{cp1251, id3_frame, id3_tag, latin1_bytes};
use lyrics_harness::Library;
use tagrex_core::model::{TagBlockKind, TagEngine, TagField, TagMap, LEGACY_CODE_PAGES};
use tagrex_core::plan::UndoMode;

// ---------------------------------------------------------------------------
// The lists
// ---------------------------------------------------------------------------

/// Some items in windows-1251, some in UTF-8. The values have odd and even lengths, and
/// no zero byte, one or more at the end.
fn mixed() -> Vec<Entry> {
    vec![
        text("ISFT", Cyrillic, "Кодер 1.0", b"\0"),
        text("INAM", Cyrillic, "Старое название", b"\0"),
        text("IART", Utf8, "Old artist", b"\0"),
        text("IXYZ", Cyrillic, "Нет в списке", b""),
        text("ICRD", Utf8, "1987", b"\0"),
        text("IPRD", Cyrillic, "Ёлка", b""),
        text("ICMT", Utf8, "Заметка в UTF-8", b"\0"),
        text("ICOP", Cyrillic, "Права", b"\0\0\0"),
        text("IGNR", Cyrillic, "Рок", b"\0"),
        text("ITRK", Utf8, "9", b"\0"),
    ]
}

fn all_cyrillic() -> Vec<Entry> {
    vec![
        text("INAM", Cyrillic, "Группа крови", b""),
        text("IART", Cyrillic, "Кино", b"\0"),
        text("IPRD", Cyrillic, "Последний герой", b"\0"),
        text("ICMT", Cyrillic, "Запись с пластинки, 1989 год", b"\0\0"),
        text("IGNR", Cyrillic, "Рок", b""),
        text("TAPE", Cyrillic, "Лента", b"\0"),
    ]
}

/// Accented letters one at a time, and signs that Latin-1 does not have.
fn western() -> Vec<Entry> {
    vec![
        text("ICOP", Western, "© 1999 Ægir", b"\0"),
        text("INAM", Western, "Café del Mar", b"\0"),
        text("IART", Western, "Beyoncé", b""),
        text("IPRD", Western, "Don’t Stop – Remix", b"\0"),
        text("IGNR", Western, "Électro", b"\0"),
        text("ICMT", Utf8, "Für Elise", b"\0"),
        text("cust", Western, "Señor", b""),
    ]
}

fn one_item() -> Vec<Entry> {
    vec![text("INAM", Cyrillic, "Название", b"\0")]
}

/// Each list with the code page that it is in.
fn lists() -> [(&'static str, &'static str, Vec<Entry>); 4] {
    [
        ("mixed", "windows-1251", mixed()),
        ("all Cyrillic", "windows-1251", all_cyrillic()),
        ("Western", "windows-1252", western()),
        ("one item", "windows-1251", one_item()),
    ]
}

/// One list. Criterion 7 is about such files; two lists are the ones of #1092.
const ONE_LIST: [Place; 2] = [Place::BeforeAudio, Place::AfterAudio];

const BESIDE: [Beside; 4] = [
    Beside::Nothing,
    Beside::TheSame,
    Beside::OtherFields,
    Beside::OtherValues,
];

fn wav(place: Place, beside: Beside, entries: &[Entry]) -> Vec<u8> {
    let id3v2 = beside.tag(Wav, entries);
    file(Wav, place, id3v2.as_deref(), &items(entries))
}

/// The same file with the text in UTF-8.
fn twin_wav(place: Place, beside: Beside, entries: &[Entry]) -> Vec<u8> {
    let id3v2 = beside.tag(Wav, entries);
    file(Wav, place, id3v2.as_deref(), &twin(entries))
}

/// Run `check` for each list, with and without its code page, and with each ID3v2 tag.
fn each(name: &str, mut check: impl FnMut(&mut Case, &[Entry], Beside, &str, &str)) {
    for (list, page, entries) in lists() {
        for code_page in ["", page] {
            let first = wav(Place::BeforeAudio, Beside::Nothing, &entries);
            let mut case = Case::new(name, code_page, &first);
            for beside in BESIDE {
                case.set(&wav(Place::BeforeAudio, beside, &entries));
                let context = format!("{list}, code page {code_page:?}, ID3v2: {beside:?}");
                check(&mut case, &entries, beside, code_page, &context);
            }
        }
    }
}

fn info(case: &Case) -> TagMap {
    let block = TagEngine::read_block(&case.path, TagBlockKind::RiffInfo);
    block.unwrap().expect("an INFO list").tags
}

fn value(tags: &TagMap, field: &str) -> Option<String> {
    tags.get(&TagField::from_storage_key(field)).cloned()
}

// ---------------------------------------------------------------------------
// 1. An edit keeps what it does not change
// ---------------------------------------------------------------------------

/// The steps of the issue: `IART` is ASCII, and `ICOP` is in windows-1251. The edit of
/// the artist changes the list, and so does each edit when `IART` is not the artist of
/// the ID3v2 tag.
#[test]
fn c1_the_steps_of_the_issue() {
    let rights = item("ICOP", [cp1251("Все права"), vec![0]].concat());
    for code_page in ["", "windows-1251"] {
        for artist in ["Main artist", "Old artist"] {
            let list = [item("IART", format!("{artist}\0")), rights.clone()];
            let bytes = file(Wav, Place::BeforeAudio, Some(&id3v2(&MAIN)), &list);
            let mut case = Case::new("issue", code_page, &bytes);
            for edit in [
                BPM,
                ("title", Some("New title")),
                ("comment", None),
                ("custom:MOOD", Some("New mood")),
                ("artist", Some("New artist")),
                ("artist", None),
            ] {
                let context = format!("{code_page:?}, {artist}, {edit:?}");
                case.set(&bytes);
                case.edit(&[edit], &context);
                let mut left = vec![rights.clone()];
                match edit {
                    ("artist", None) => {}
                    ("artist", Some(value)) => left.push(item("IART", value)),
                    _ => left.push(item("IART", "Main artist")),
                }
                case.assert_left(&left, &context);
            }
        }
    }
}

#[test]
fn c1_c5_an_edit_of_a_field_that_the_list_does_not_have() {
    each(
        "other-field",
        |case, entries, beside, code_page, context| {
            case.edit(&[BPM], context);
            let left = after_edit(Wav, entries, beside, code_page, &[BPM]);
            case.assert_left(&left, context);
        },
    );
}

#[test]
fn c1_wherever_the_list_stands() {
    for place in PLACES {
        for (list, page, entries) in lists() {
            for code_page in ["", page] {
                for beside in BESIDE {
                    let context = format!("{place:?}, {list}, {code_page:?}, {beside:?}");
                    let mut case = Case::new("place", code_page, &wav(place, beside, &entries));
                    let edits = [("title", Some("New title"))];
                    case.edit(&edits, &context);
                    let left = after_edit(Wav, &entries, beside, code_page, &edits);
                    case.assert_left(&left, &context);
                }
            }
        }
    }
}

/// After the first edit the file has an ID3v2 tag, also when it had none before.
#[test]
fn c1_the_items_stay_over_several_edits() {
    each("several", |case, entries, beside, code_page, context| {
        let mut done: Vec<Edit> = Vec::new();
        for edit in [
            BPM,
            ("artist", Some("New artist")),
            ("albumartist", None),
            ("bpm", Some("90")),
        ] {
            // The app has nothing to clear in a file without the field.
            if edit.1.is_none() && beside == Beside::Nothing {
                continue;
            }
            case.edit(&[edit], context);
            done.push(edit);
        }
        let left = after_edit(Wav, entries, beside, code_page, &done);
        case.assert_left(&left, context);
    });
}

/// An edit of a field that the list does not have, one of the title of the list, and the
/// removal of this title. All other items keep every byte.
#[track_caller]
fn assert_the_others_stay(name: &str, code_page: &str, id3v2: Option<&[u8]>, others: &[Item]) {
    let title = item("INAM", [cp1251("Старое название"), vec![0]].concat());
    let list = [others, std::slice::from_ref(&title)].concat();
    let bytes = file(Wav, Place::BeforeAudio, id3v2, &list);
    let mut case = Case::new(name, code_page, &bytes);
    for edit in [BPM, ("title", Some("New title")), ("title", None)] {
        let context = format!("{code_page:?}, ID3v2: {}, {edit:?}", id3v2.is_some());
        case.set(&bytes);
        case.edit(&[edit], &context);
        let now = case.now().items();
        let mut titles = Vec::from_iter(edit.1.map(|value| item("INAM", value)));
        if edit == BPM {
            titles = vec![title.clone()];
        }
        assert_eq!(
            stated(&only(Wav, &now, "title")),
            stated(&titles),
            "{context}"
        );
        assert_eq!(
            sorted(&without(Wav, &now, "title")),
            sorted(others),
            "{context}"
        );
        case.assert_others(&context);
    }
}

/// Every byte of the UTF-8 items too: the list has old text, so criterion 7 does not
/// ask for the zero bytes of an earlier version.
#[test]
fn c1_the_utf8_items_beside_old_text_keep_their_bytes() {
    let list = [
        item("IART", "No zero byte"),
        item("IPRD", "Three zero bytes\0\0\0"),
        item("ISFT", "Odd"),
        item("IXYZ", "Unknown, no zero byte"),
        item("TAPE", "Лента\0\0"),
    ];
    for code_page in ["", "windows-1251"] {
        for id3v2 in [None, Some(id3v2(&NONE_OF_BLOCK))] {
            assert_the_others_stay("utf8-beside", code_page, id3v2.as_deref(), &list);
        }
    }
}

#[test]
fn c1_an_empty_item_beside_old_text_stays() {
    let list = [item("ISBJ", ""), item("ISFT", "\0"), item("IXYZ", "")];
    for code_page in ["", "windows-1251"] {
        assert_the_others_stay("empty", code_page, None, &list);
    }
}

/// Values that are no text in any encoding, and ids that TagRex does not know.
#[test]
fn c1_unknown_items_keep_every_byte() {
    let list = [
        item("IXYZ", [0x01, 0xFF, 0x00, 0xFE, 0x00]),
        item("TAPE", [0xFF, 0xFF]),
        item("zabc", [0xC0]),
        item("ILNG", [cp1251("Русский"), vec![0]].concat()),
        item("ISBJ", latin1_bytes("Précis")),
        item("IENG", [cp1251("Звукорежиссёр"), vec![0, 0]].concat()),
    ];
    for code_page in ["", "windows-1251", "shift_jis"] {
        for id3v2 in [None, Some(id3v2(&NONE_OF_BLOCK))] {
            assert_the_others_stay("unknown", code_page, id3v2.as_deref(), &list);
        }
    }
}

/// Two items of one id, in a list with old text.
#[test]
fn c1_two_items_of_one_id_stay() {
    let end = |text: &str| [cp1251(text), vec![0]].concat();
    let list = [
        item("IXYZ", end("Первый")),
        item("IXYZ", end("Второй")),
        item("ISFT", "One\0"),
        item("ISFT", end("Другой")),
    ];
    for code_page in ["", "windows-1251"] {
        assert_the_others_stay("two-of-one-id", code_page, None, &list);
    }
}

/// The changes that are not of a field.
#[test]
fn c1_a_change_of_images_or_of_another_block_keeps_the_items() {
    for (list, page, entries) in lists() {
        for code_page in ["", page] {
            let bytes = wav(Place::BeforeAudio, Beside::TheSame, &entries);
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
                let context = format!("{list}, {code_page:?}, change {n}");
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

// ---------------------------------------------------------------------------
// 2. A field that the edit changes
// ---------------------------------------------------------------------------

const NEW: [(&str, &str, &str); 7] = [
    ("title", "INAM", "Новое название"),
    ("artist", "IART", "New artist"),
    ("album", "IPRD", "Čtvrté album"),
    ("year", "ICRD", "2024"),
    ("comment", "ICMT", "Une année"),
    ("genre", "IGNR", "Джаз"),
    ("track", "ITRK", "7"),
];

#[test]
fn c2_an_item_gets_the_new_value_in_utf8_or_goes() {
    each("changed", |case, entries, beside, code_page, context| {
        let bytes = std::fs::read(&case.path).unwrap();
        for (field, id, new) in NEW {
            for value in [Some(new), None] {
                let edits = [(field, value)];
                let context = format!("{context}, {edits:?}");
                case.set(&bytes);
                if value.is_none() && !case.tags().contains_key(&TagField::from_storage_key(field))
                {
                    continue;
                }
                case.edit(&edits, &context);
                let left = after_edit(Wav, entries, beside, code_page, &edits);
                case.assert_left(&left, &context);
                let had_item = case.before.items().iter().any(|item| item.id == id);
                let now = stated(&only(Wav, &case.now().items(), field));
                let expected = value.filter(|_| had_item).map(|value| item(id, value));
                assert_eq!(now, stated(&Vec::from_iter(expected)), "{context}");
            }
        }
    });
}

#[test]
fn c2_an_edit_of_all_fields() {
    each("all-fields", |case, entries, beside, code_page, context| {
        let edits = NEW.map(|(field, _, new)| (field, Some(new)));
        case.edit(&edits, context);
        let left = after_edit(Wav, entries, beside, code_page, &edits);
        case.assert_left(&left, context);
    });
}

/// "Clear tags" leaves the items that the same command leaves in a list in UTF-8.
#[test]
fn c2_c1_a_clear_of_all_fields_leaves_the_items_without_a_field() {
    for (list, page, entries) in lists() {
        for code_page in ["", page] {
            for beside in [Beside::Nothing, Beside::TheSame] {
                let context = format!("{list}, {code_page:?}, {beside:?}");
                let clear = |case: &mut Case| {
                    let paths = [case.path.clone()];
                    let plan = case.library.app.preview_clear_tags(&paths).unwrap();
                    case.apply(&plan)
                };
                let of_twin = {
                    let bytes = twin_wav(Place::BeforeAudio, beside, &entries);
                    let mut case = Case::new("clear-twin", code_page, &bytes);
                    clear(&mut case);
                    (case.now().items(), case.tags())
                };
                let bytes = wav(Place::BeforeAudio, beside, &entries);
                let mut case = Case::new("clear", code_page, &bytes);
                let before = case.tags();
                let id = clear(&mut case);
                let stays = |old: &Item| of_twin.0.iter().any(|item| item.id == old.id);
                let left: Vec<Item> = items(&entries).into_iter().filter(stays).collect();
                case.assert_left(&left, &context);
                assert_eq!(case.tags(), of_twin.1, "{context}: the fields");
                case.undo(id, &context);
                case.assert_back(&context);
                // The undo can put a value that only the list had, such as the rights,
                // into the ID3v2 tag too, also for a list in UTF-8.
                let known = |tags: TagMap| -> TagMap {
                    let known = |field: &TagField| !matches!(field, TagField::Custom(_));
                    tags.into_iter().filter(|(field, _)| known(field)).collect()
                };
                assert_eq!(known(case.tags()), known(before), "{context}: undone");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. How TagRex reads old text
// ---------------------------------------------------------------------------

/// A WAV that has only a title, in these bytes.
fn titled(title: &[u8]) -> Vec<u8> {
    let title = [title, b"\0"].concat();
    file(Wav, Place::BeforeAudio, None, &[item("INAM", title)])
}

#[track_caller]
fn assert_title(page: &str, bytes: &[u8], title: &str, context: &str) {
    assert!(std::str::from_utf8(bytes).is_err(), "{context}: UTF-8");
    let mut case = Case::new("title", page, &titled(bytes));
    assert_eq!(
        value(&case.tags(), "title").as_deref(),
        Some(title),
        "{context}"
    );
    assert_eq!(
        value(&info(&case), "title").as_deref(),
        Some(title),
        "{context}: the block"
    );
    // An edit of another field does not lose a byte.
    case.edit(&[BPM], context);
    case.assert_items(&case.before.items(), context);
}

/// The bytes are those of the tables of the code pages.
#[test]
fn c3_old_text_is_read_in_the_code_page_of_the_settings() {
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
fn c3_the_chosen_code_page_is_not_second_guessed() {
    // `é` in windows-1252 is `й` in windows-1251.
    assert_title("windows-1251", b"Caf\xE9", "Cafй", "Western text");
    let kino = [0xCA, 0xE8, 0xED, 0xEE];
    assert_title("windows-1252", &kino, "Êèíî", "Cyrillic text");
}

#[test]
fn c3_without_a_code_page_text_is_cyrillic_or_western() {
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
fn c3_bytes_that_are_no_text_in_the_code_page() {
    assert_title("windows-1253", b"N\xAA 5", "Nª 5", "a Western sign");
    let shadow = cp1251("Тень");
    assert_title("windows-1253", &shadow, "Тень", "Cyrillic in windows-1253");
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
fn c3_cyrillic_and_western_items_in_one_list() {
    let entries = [
        text("INAM", Cyrillic, "Кино", b"\0"),
        text("IART", Western, "Beyoncé", b"\0"),
        text("IPRD", Utf8, "Ёлка", b"\0"),
        text("ICMT", Western, "Café", b""),
    ];
    let bytes = wav(Place::BeforeAudio, Beside::Nothing, &entries);
    let mut case = Case::new("two-kinds", "", &bytes);
    for (field, text) in fields_of(Wav, &entries) {
        assert_eq!(value(&case.tags(), field).as_deref(), Some(text), "{field}");
    }
    case.edit(&[BPM], "two kinds");
    case.assert_left(&items(&entries), "two kinds");
}

/// UTF-8 is UTF-8 in each code page, and the setting is asked at each read.
#[test]
fn c3_the_setting_changes_only_old_text() {
    let entries = [
        text("INAM", Cyrillic, "Кино", b"\0"),
        text("IPRD", Utf8, "Кино", b"\0"),
    ];
    let bytes = wav(Place::BeforeAudio, Beside::Nothing, &entries);
    let case = Case::new("setting", "windows-1251", &bytes);
    for (page, title) in [
        ("windows-1251", "Кино"),
        ("windows-1252", "Êèíî"),
        ("koi8-r", "йХМН"),
        ("", "Кино"),
    ] {
        choose_code_page(&case.library.app, page);
        for tags in [case.tags(), info(&case)] {
            assert_eq!(value(&tags, "title").as_deref(), Some(title), "{page:?}");
            assert_eq!(value(&tags, "album").as_deref(), Some("Кино"), "{page:?}");
        }
        let row = &case.library.app.list_tracks()[0];
        assert_eq!(row.tags["title"], title, "{page:?}: the listing");
    }
}

// ---------------------------------------------------------------------------
// 4. What TagRex shows
// ---------------------------------------------------------------------------

/// The fields are those of the same list in UTF-8, in the file and in the block.
#[test]
fn c3_c4_the_fields_are_those_of_the_same_text_in_utf8() {
    for place in PLACES {
        for (list, page, entries) in lists() {
            for code_page in ["", page] {
                let first = twin_wav(place, Beside::Nothing, &entries);
                let mut case = Case::new("shown", code_page, &first);
                for beside in BESIDE {
                    let context = format!("{place:?}, {list}, {code_page:?}, {beside:?}");
                    case.set(&twin_wav(place, beside, &entries));
                    let of_twin = (case.tags(), info(&case));
                    case.set(&wav(place, beside, &entries));
                    assert_eq!((case.tags(), info(&case)), of_twin, "{context}");
                    if beside == Beside::Nothing {
                        for (field, text) in fields_of(Wav, &entries) {
                            let shown = value(&case.tags(), field);
                            assert_eq!(shown.as_deref(), Some(text), "{context}: {field}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn c4_the_fields_of_a_wav_with_only_a_list_are_in_the_library() {
    for code_page in ["", "windows-1251"] {
        let bytes = wav(Place::BeforeAudio, Beside::Nothing, &mixed());
        let case = Case::new("listing", code_page, &bytes);
        let rows = case.library.app.list_tracks();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].unreadable);
        for (field, text) in fields_of(Wav, &mixed()) {
            let shown = rows[0].tags.get(field).map(String::as_str);
            assert_eq!(shown, Some(text), "{code_page:?}: {field}");
        }
        assert_eq!(rows[0].sample_rate_hz, Some(8000));
    }
}

/// `Case::edit` compares all fields before and after. A new code page must not change
/// them either: the edit wrote them into a new ID3v2 tag, in Unicode.
#[test]
fn c4_an_edit_of_one_field_leaves_the_values_of_the_others() {
    for (list, page, entries) in lists() {
        for code_page in ["", page] {
            let bytes = wav(Place::BeforeAudio, Beside::Nothing, &entries);
            let mut case = Case::new("others", code_page, &bytes);
            for (field, _, new) in NEW {
                let context = format!("{list}, {code_page:?}, {field}");
                case.set(&bytes);
                case.edit(&[(field, Some(new))], &context);
                for (other, text) in fields_of(Wav, &entries) {
                    let expected = if other == field { new } else { text };
                    let shown = value(&case.tags(), other);
                    assert_eq!(shown.as_deref(), Some(expected), "{context}: {other}");
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 5. Old text that differs from the ID3v2 tag
// ---------------------------------------------------------------------------

/// The write alone, with the fields as they are.
#[test]
fn c5_a_write_without_a_change_of_a_field() {
    each("write", |case, entries, beside, code_page, context| {
        let before = case.tags();
        TagEngine::write(&TagEngine::read(&case.path).unwrap()).unwrap();
        let left = after_edit(Wav, entries, beside, code_page, &[]);
        case.assert_left(&left, context);
        assert_eq!(case.tags(), before, "{context}: the fields");
    });
}

/// Only one item differs. With the code page it gets the value of the ID3v2 tag, and the
/// others keep their bytes. Without it all of them stay.
#[test]
fn c5_only_the_item_that_differs_is_replaced() {
    let entries = all_cyrillic();
    let mut fields = fields_of(Wav, &entries);
    fields
        .iter_mut()
        .find(|(name, _)| *name == "artist")
        .unwrap()
        .1 = "Виктор Цой";
    let bytes = file(
        Wav,
        Place::AfterAudio,
        Some(&id3v2(&fields)),
        &items(&entries),
    );
    for code_page in ["", "windows-1251"] {
        let mut case = Case::new("one-differs", code_page, &bytes);
        case.edit(&[BPM], code_page);
        let mut left = items(&entries);
        if !code_page.is_empty() {
            left[1] = item("IART", "Виктор Цой");
        }
        case.assert_left(&left, code_page);
    }
}

/// A code page is set, but the title is no text in it. TagRex is as unsure of it as with no
/// code page, so only an edit of the title replaces it. The artist is text in the code
/// page, or UTF-8, and gets the value of the ID3v2 tag.
#[test]
fn c5_bytes_that_are_no_text_in_the_code_page_are_not_sure() {
    for (page, title, artist) in [
        ("windows-1253", cp1251("Тень"), vec![0xC5, 0xEB, 0xEB, 0xDC]),
        ("shift_jis", cp1251("Кино"), vec![0x89, 0x66, 0x89, 0xE6]),
        ("big5", Western.bytes("Café"), b"Old artist".to_vec()),
    ] {
        let list = [
            item("INAM", &title),
            item("IART", artist),
            item("IXYZ", &title),
        ];
        let bytes = file(Wav, Place::BeforeAudio, Some(&id3v2(&MAIN)), &list);
        let mut case = Case::new("not-sure", page, &bytes);
        let tags = case.tags();
        for (edit, title) in [
            (BPM, Some(list[0].clone())),
            (
                ("title", Some("New title")),
                Some(item("INAM", "New title")),
            ),
            (("title", None), None),
        ] {
            let context = format!("{page}, {edit:?}");
            case.set(&bytes);
            let id = case.edit(&[edit], &context);
            let mut left = vec![item("IART", "Main artist"), list[2].clone()];
            left.extend(title);
            case.assert_left(&left, &context);
            case.assert_back_and_forth(id, &tags, &context);
        }
    }
}

/// An old program wrote the same bytes in both tags, and calls them Latin-1 in ID3v2.
/// With the code page both say the same. Without it they differ, but TagRex cannot be
/// sure, so the item stays too.
#[test]
fn c5_c1_the_same_bytes_in_both_tags_stay() {
    let title = cp1251("Старое название");
    let artist = cp1251("Исполнитель");
    let frame = |id: &[u8; 4], text: &[u8]| id3_frame(3, id, &[&[0], text].concat());
    let tag = id3_tag(3, &[frame(b"TIT2", &title), frame(b"TPE1", &artist)]);
    let list = [
        item("INAM", [&title[..], b"\0"].concat()),
        item("IART", artist),
    ];
    let bytes = file(Wav, Place::BeforeAudio, Some(&tag), &list);
    for code_page in ["", "windows-1251"] {
        for edit in [BPM, ("artist", Some("New artist"))] {
            let context = format!("{code_page:?}, {edit:?}");
            let mut case = Case::new("same-bytes", code_page, &bytes);
            let before = case.tags();
            let id = case.edit(&[edit], &context);
            let mut left = list.to_vec();
            if edit != BPM {
                left[1] = item("IART", "New artist");
            }
            case.assert_left(&left, &context);
            case.assert_back_and_forth(id, &before, &context);
        }
    }
}

/// "Fix encoding" writes the text of the ID3v2 tag again. It changes no value.
#[test]
fn c1_c6_a_fixed_encoding_of_the_id3v2_tag_keeps_the_items() {
    let title = cp1251("Старое название");
    let tag = id3_tag(3, &[id3_frame(3, b"TIT2", &[&[0], &title[..]].concat())]);
    let list = [
        item("INAM", [&title[..], b"\0"].concat()),
        item("ICOP", cp1251("Права")),
    ];
    let bytes = file(Wav, Place::BeforeAudio, Some(&tag), &list);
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
// 6. Undo and redo
// ---------------------------------------------------------------------------

#[test]
fn c6_undo_redo_and_undo_again() {
    each("undo", |case, _, beside, _, context| {
        let bytes = std::fs::read(&case.path).unwrap();
        let tags = case.tags();
        let set = NEW.map(|(field, _, new)| (field, Some(new)));
        for edits in [&[BPM][..], &[("title", None)], &set] {
            let context = format!("{context}, {edits:?}");
            case.set(&bytes);
            let id = case.edit(edits, &context);
            // The edit really is one of the file.
            assert_ne!(case.tags(), tags, "{beside:?}");
            case.assert_back_and_forth(id, &tags, &context);
        }
    });
}

#[test]
fn c6_wherever_the_list_stands() {
    for place in PLACES {
        for beside in BESIDE {
            for code_page in ["", "windows-1251"] {
                let context = format!("{place:?}, {beside:?}, {code_page:?}");
                let bytes = wav(place, beside, &mixed());
                let mut case = Case::new("undo-place", code_page, &bytes);
                let tags = case.tags();
                let edits = [("title", Some("New title")), ("genre", None)];
                let edits = if value(&tags, "genre").is_some() {
                    &edits[..]
                } else {
                    &edits[..1]
                };
                let id = case.edit(edits, &context);
                case.assert_back_and_forth(id, &tags, &context);
            }
        }
    }
}

/// The app removes the list in a batch.
#[test]
fn c6_the_undo_of_a_removed_list() {
    each("removed", |case, _, _, _, context| {
        let tags = case.tags();
        let paths = [case.path.clone()];
        let plan = case.library.app.preview_remove_tag_block(&paths, "riff");
        let id = case.apply(&plan.unwrap());
        assert_eq!(listed(&case.now().items()), [""; 0], "{context}");
        case.assert_back_and_forth(id, &tags, context);
    });
}

/// The person changes the setting between the batch and its undo.
#[test]
fn c6_an_undo_in_another_code_page() {
    for (before, after) in [
        ("", "windows-1251"),
        ("windows-1251", ""),
        ("windows-1251", "koi8-r"),
        ("koi8-r", "shift_jis"),
    ] {
        for beside in BESIDE {
            for edits in [&[BPM][..], &[("title", Some("New"))]] {
                let context = format!("{before:?}, then {after:?}, {beside:?}, {edits:?}");
                let bytes = wav(Place::BeforeAudio, beside, &mixed());
                let mut case = Case::new("other-page", before, &bytes);
                let id = case.edit(edits, &context);
                choose_code_page(&case.library.app, after);
                case.undo(id, &context);
                case.assert_back(&context);
            }
        }
    }
}

/// Files with several kinds of lists, each with its own bytes, and one without a list.
fn several(library: &Library) -> Vec<(PathBuf, Parts)> {
    let mut files = Vec::new();
    for (n, (_, _, entries)) in lists().iter().enumerate() {
        for (place, beside) in [
            (Place::BeforeAudio, Beside::Nothing),
            (Place::AfterAudio, Beside::OtherValues),
            (Place::BothSides, Beside::TheSame),
        ] {
            files.push((format!("{n} {beside:?}.wav"), wav(place, beside, entries)));
        }
    }
    let utf8 = twin_wav(Place::BeforeAudio, Beside::OtherFields, &mixed());
    files.push(("utf8.wav".to_string(), utf8));
    let none = file_without_list();
    files.push(("none.wav".to_string(), none));
    let save = |(name, bytes): (String, Vec<u8>)| (library.file(&name, &bytes), Parts::cut(&bytes));
    files.into_iter().map(save).collect()
}

fn file_without_list() -> Vec<u8> {
    let bytes = file(Wav, Place::BeforeAudio, Some(&id3v2(&MAIN)), &[]);
    let empty = [b"LIST\x04\0\0\0INFO".to_vec()].concat();
    let at = bytes.windows(empty.len()).position(|part| part == empty);
    let at = at.expect("an empty list");
    let mut bytes = [&bytes[..at], &bytes[at + empty.len()..]].concat();
    let size = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    assert_eq!(Parts::cut(&bytes).text_chunks(), []);
    bytes
}

#[test]
fn c6_a_batch_of_several_files() {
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
fn c6_the_undo_of_the_other_fields_gives_their_items_back() {
    for code_page in ["", "windows-1251"] {
        for beside in [Beside::Nothing, Beside::TheSame] {
            let context = format!("{code_page:?}, {beside:?}");
            let bytes = wav(Place::BeforeAudio, beside, &all_cyrillic());
            let mut case = Case::new("untouched", code_page, &bytes);
            let edits = [("title", Some("New title")), ("artist", Some("New artist"))];
            let id = case.edit(&edits, &context);
            let later = [("artist", Some("Later artist"))];
            case.edit(&later, &context);
            let app = &mut case.library.app;
            app.undo_with_mode(id, UndoMode::KeepChanged, &mut |_| {})
                .unwrap_or_else(|err| panic!("{context}: {err}"));
            let left = after_edit(Wav, &all_cyrillic(), beside, code_page, &later);
            case.assert_left(&left, &context);
        }
    }
}

// ---------------------------------------------------------------------------
// 7. Files without old text
// ---------------------------------------------------------------------------

/// The lists and the hash of the whole file as commit bc2c53b wrote them. This is the
/// one expected value that comes from the app, because the criterion is about it.
#[test]
fn c7_guard_a_file_without_old_text_gets_the_same_bytes() {
    let mut now = Vec::new();
    for code_page in ["", "windows-1251"] {
        now.clear();
        let mut case = Case::new("utf8", code_page, &file_without_list());
        for place in ONE_LIST {
            for beside in [Beside::Nothing, Beside::OtherFields, Beside::OtherValues] {
                let bytes = twin_wav(place, beside, &mixed());
                for edit in [BPM, ("title", Some("Новое название")), ("comment", None)]
                {
                    case.set(&bytes);
                    case.edit(&[edit], "UTF-8");
                    let bytes = std::fs::read(&case.path).unwrap();
                    now.push(format!("{place:?}, {beside:?}, {}", edit.0));
                    now.push(format!("{} bytes, {:016x}", bytes.len(), hash(&bytes)));
                    now.extend(listed(&case.now().items()));
                }
            }
        }
        case.set(&file_without_list());
        case.edit(&[("title", Some("New title"))], "no list");
        assert_eq!(case.now().text_chunks(), []);
        let bytes = std::fs::read(&case.path).unwrap();
        now.push(format!("{} bytes, {:016x}", bytes.len(), hash(&bytes)));
        let base: Vec<&str> = include_str!("fixtures/wav-info-utf8.txt").lines().collect();
        assert!(
            now == base,
            "{code_page:?}: other bytes:\n{}",
            now.join("\n")
        );
    }
}

/// The ID3v2 tag that an edit writes does not depend on the encoding of the list.
#[test]
fn c7_the_id3v2_tag_is_the_one_of_a_list_in_utf8() {
    each("id3v2", |case, entries, beside, _, context| {
        let edits = [("title", Some("New title"))];
        case.edit(&edits, context);
        let of_old = case.now().id3v2().cloned();
        case.set(&twin_wav(Place::BeforeAudio, beside, entries));
        case.edit(&edits, context);
        assert!(of_old.is_some(), "{context}");
        assert_eq!(of_old, case.now().id3v2().cloned(), "{context}");
    });
}

// ---------------------------------------------------------------------------
// 8. A failed write
// ---------------------------------------------------------------------------

/// A write that a full disk stops, at many places of the file.
#[cfg(unix)]
#[test]
fn c8_a_write_that_fails_leaves_the_file() {
    write_limit::alone("c8_a_write_that_fails_leaves_the_file", || {
        for place in PLACES {
            for code_page in ["", "windows-1251"] {
                let beside = Beside::OtherValues;
                let id3v2 = beside.tag(Wav, &mixed());
                let sound = sound(60_001);
                let list = items(&mixed());
                let bytes = file_with_sound(Wav, place, id3v2.as_deref(), &list, &sound);
                let case = Case::new("full-disk", code_page, &bytes);
                let mut track = TagEngine::read(&case.path).unwrap();
                let title = "A long title ".repeat(1000);
                track
                    .tags
                    .insert(TagField::Title, title.trim_end().to_string());
                TagEngine::write(&track).unwrap();
                let whole = std::fs::metadata(&case.path).unwrap().len() as usize;
                assert!(whole > bytes.len() + 5_000);
                let edits = [("title", Some(title.trim_end()))];
                let left = after_edit(Wav, &mixed(), beside, code_page, &edits);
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
fn c8_a_batch_that_stops_at_a_read_only_file() {
    use undo_harness::Shut;
    for code_page in ["", "windows-1251"] {
        for locked in [0, 1] {
            let mut library = Library::open_in_code_page("read-only", code_page);
            let bytes = wav(Place::BeforeAudio, Beside::OtherValues, &mixed());
            let paths = ["A", "B"].map(|dir| library.file(&format!("{dir}/track.wav"), &bytes));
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
fn c6_c8_a_batch_that_is_cancelled() {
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
