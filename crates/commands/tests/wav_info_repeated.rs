//! #1092: an edit of a WAV whose INFO items or INFO lists are there more than once. The
//! numbers in the names are the acceptance criteria of the issue. A test with `guard` in
//! its name holds what the app did before the issue too.
//!
//! The files are built from bytes and read back with the parser of `code_page_harness`.

mod code_page_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::PathBuf;

use code_page_harness::Kind::Wav;
use code_page_harness::*;
use lyrics_harness::Library;
use tagrex_core::model::{TagEngine, TagField, TagMap};

// ---------------------------------------------------------------------------
// The lists
// ---------------------------------------------------------------------------

/// Where the lists stand: one after the other, or with the audio between them.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Lists {
    BothBefore,
    AroundAudio,
    BothAfter,
}

const TWO: [Lists; 3] = [Lists::BothBefore, Lists::AroundAudio, Lists::BothAfter];

/// A WAV with these lists. `Place` has room for one list on a side, so more of them are
/// put behind the first one.
fn wav(place: Lists, id3v2: Option<&[u8]>, first: &[Item], second: &[Item]) -> Vec<u8> {
    let bytes = |items: &[Item]| -> Vec<u8> {
        let chunk = |item: &Item| {
            let id = item.id.as_bytes().try_into().unwrap();
            lyrics_fixture::iff_chunk(id, &item.value, true)
        };
        let items: Vec<u8> = items.iter().flat_map(chunk).collect();
        lyrics_fixture::iff_chunk(b"LIST", &[b"INFO".to_vec(), items].concat(), true)
    };
    let side = match place {
        Lists::BothAfter => Place::AfterAudio,
        _ => Place::BeforeAudio,
    };
    let one = file(Wav, side, id3v2, first);
    let list = bytes(first);
    let at = one.windows(list.len()).position(|part| part == list);
    let mut at = at.expect("the first list") + list.len();
    if place == Lists::AroundAudio {
        at = one.len();
    }
    let mut out = [&one[..at], &bytes(second), &one[at..]].concat();
    let size = out.len() as u32 - 8;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    assert_eq!(Parts::cut(&out).text_chunks().len(), 2);
    out
}

fn one_list(place: Place, id3v2: Option<&[u8]>, items: &[Item]) -> Vec<u8> {
    file(Wav, place, id3v2, items)
}

/// Unknown ids that are there twice, one of them with the same value. The lengths are odd
/// and even, and some values have no zero byte at the end, or several.
fn unknown_twice() -> Vec<Item> {
    vec![
        item("IXYZ", "one"),
        item("INAM", "Old title\0"),
        item("ISFT", "Encoder\0"),
        item("IXYZ", "two\0"),
        item("TAPE", "Same\0\0\0"),
        item("IART", "Old artist"),
        item("TAPE", "Same\0\0\0"),
        item("ISFT", "Another encoder"),
        item("ICMT", "Old note\0"),
    ]
}

/// Two titles, two artists and three comments.
fn known_twice() -> Vec<Item> {
    vec![
        item("INAM", "First title\0"),
        item("IART", "First artist"),
        item("ICMT", "First note\0"),
        item("IPRD", "Old album\0\0"),
        item("ICMT", "Second note"),
        item("INAM", "Second title"),
        item("ICMT", "First note\0"),
        item("IART", "Second artist\0"),
        item("IXYZ", "one"),
    ]
}

/// Two lists that have no id in common.
fn apart() -> [Vec<Item>; 2] {
    [
        vec![
            item("INAM", "Old title\0"),
            item("ISFT", "Encoder"),
            item("ICMT", "Old note"),
        ],
        vec![
            item("ICOP", "Old rights\0"),
            item("IART", "Old artist"),
            item("IXYZ", "Unknown\0"),
        ],
    ]
}

/// Two lists with the same ids, some with the same value and some with another one.
fn common() -> [Vec<Item>; 2] {
    [
        vec![
            item("INAM", "Old title\0"),
            item("IART", "First artist\0"),
            item("IXYZ", "one"),
            item("ISFT", "Encoder\0"),
        ],
        vec![
            item("ISFT", "Encoder\0"),
            item("IART", "Second artist"),
            item("INAM", "Old title\0"),
            item("IXYZ", "two\0"),
            item("IPRD", "Old album"),
        ],
    ]
}

/// The ID3v2 tag beside the lists has only fields that no list has.
fn beside() -> [Option<Vec<u8>>; 2] {
    [None, Some(id3v2(&NONE_OF_BLOCK))]
}

/// Files with one list and with two, each with a name.
fn files(id3v2: Option<&[u8]>) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    for place in [Place::BeforeAudio, Place::AfterAudio] {
        let one = [
            ("unknown twice", unknown_twice()),
            ("known twice", known_twice()),
        ];
        for (name, items) in one {
            files.push((format!("{name}, {place:?}"), one_list(place, id3v2, &items)));
        }
    }
    for place in TWO {
        let two = [("apart", apart()), ("common", common())];
        for (name, [first, second]) in two {
            files.push((
                format!("{name}, {place:?}"),
                wav(place, id3v2, &first, &second),
            ));
        }
    }
    files
}

const EDITS: [&[Edit]; 7] = [
    &[BPM],
    &[("title", Some("New title"))],
    &[("title", None)],
    &[("artist", Some("New artist"))],
    &[("artist", None)],
    &[("comment", Some("New note")), ("album", Some("New album"))],
    &[("title", None), ("artist", Some("New artist")), BPM],
];

/// Whether the file shows each field that the edits clear. There is nothing to clear in
/// the others.
fn can_be_done(tags: &TagMap, edits: &[Edit]) -> bool {
    edits.iter().all(|(field, value)| {
        value.is_some() || tags.contains_key(&TagField::from_storage_key(field))
    })
}

/// Run `check` for each file and each edit, with and without an ID3v2 tag.
fn each(name: &str, mut check: impl FnMut(&mut Case, &[Edit], &str)) {
    for id3v2 in beside() {
        let files = files(id3v2.as_deref());
        let mut case = Case::new(name, "", &files[0].1);
        for (file, bytes) in &files {
            for edits in EDITS {
                case.set(bytes);
                if can_be_done(&case.tags(), edits) {
                    let context = format!("{file}, ID3v2: {}, {edits:?}", id3v2.is_some());
                    check(&mut case, edits, &context);
                }
            }
        }
    }
}

/// The items of fields that the edits do not change, as bytes and in their order.
fn unchanged(items: &[Item], edits: &[Edit]) -> Vec<String> {
    let is_changed = |item: &&Item| {
        let field = Wav.field_of(&item.id);
        edits.iter().any(|(name, _)| Some(*name) == field)
    };
    let left = items.iter().filter(|item| !is_changed(item));
    listed(&left.cloned().collect::<Vec<_>>())
}

// ---------------------------------------------------------------------------
// 1. to 3. What an edit leaves
// ---------------------------------------------------------------------------

/// The steps of the issue.
#[test]
fn c1_the_steps_of_the_issue() {
    let list = [
        item("INAM", "Old title\0"),
        item("IXYZ", "one\0"),
        item("IXYZ", "two\0"),
    ];
    let bytes = one_list(Place::BeforeAudio, Some(&id3v2(&MAIN)), &list);
    let mut case = Case::new("issue", "", &bytes);
    case.edit(&[("title", Some("New title"))], "one list");
    let left = [
        item("INAM", "New title\0"),
        list[1].clone(),
        list[2].clone(),
    ];
    case.assert_left(&left, "one list");
}

#[test]
fn c1_the_other_items_keep_their_bytes_and_their_order() {
    each("others", |case, edits, context| {
        case.edit(edits, context);
        let now = unchanged(&case.now().items(), edits);
        assert_eq!(now, unchanged(&case.before.items(), edits), "{context}");
        case.assert_others(context);
    });
}

#[test]
fn c2_each_item_of_the_field_gets_the_new_value_or_goes() {
    each("field", |case, edits, context| {
        case.edit(edits, context);
        for (field, value) in edits {
            let before = only(Wav, &case.before.items(), field);
            let expected = before
                .iter()
                .filter_map(|old| Some(item(&old.id, (*value)?)));
            let now = only(Wav, &case.now().items(), field);
            assert_eq!(
                stated(&now),
                stated(&expected.collect::<Vec<_>>()),
                "{context}: {field}"
            );
        }
    });
}

/// By the id, and by the id with the value of an item that the edit does not change.
#[test]
fn c3_no_item_is_there_more_often() {
    each("more-often", |case, edits, context| {
        case.edit(edits, context);
        let (now, before) = (case.now().items(), case.before.items());
        let count = |items: &[Item], id: &str| items.iter().filter(|i| i.id == id).count();
        for Item { id, .. } in &now {
            assert!(count(&now, id) <= count(&before, id), "{context}: {id}");
        }
        let lists = case.now().text_chunks().len();
        assert!(lists <= case.before.text_chunks().len(), "{context}: lists");
    });
}

/// "Clear tags" leaves the items that TagRex has no field of its own for.
#[test]
fn c1_c2_a_clear_of_all_fields() {
    for id3v2 in beside() {
        for (name, bytes) in files(id3v2.as_deref()) {
            let context = format!("{name}, ID3v2: {}", id3v2.is_some());
            let mut case = Case::new("clear", "", &bytes);
            let paths = [case.path.clone()];
            let plan = case.library.app.preview_clear_tags(&paths).unwrap();
            let id = case.apply(&plan);
            let without_field = |items: Vec<Item>| -> Vec<String> {
                let items = items.into_iter();
                // The rights are a field with the name of the item in a file without ID3v2.
                let items = items.filter(|item| item.id != "ICOP");
                listed(
                    &items
                        .filter(|i| Wav.field_of(&i.id).is_none())
                        .collect::<Vec<_>>(),
                )
            };
            let now = case.now().items();
            for item in &now {
                assert_eq!(Wav.field_of(&item.id), None, "{context}: {item:?}");
            }
            assert_eq!(
                without_field(now),
                without_field(case.before.items()),
                "{context}"
            );
            case.undo(id, &context);
            case.assert_back(&context);
        }
    }
}

/// Two artists are one field with two values. The ID3v2 tag that the first edit makes says
/// the same, so the second edit leaves the items too.
#[test]
fn c1_two_artists_stay_over_several_edits() {
    let list = vec![
        item("IART", "First artist"),
        item("INAM", "Old title\0"),
        item("IART", "Second artist\0"),
    ];
    let lists = (&list[..2], &list[2..]);
    let mut files = vec![(
        "one list".to_string(),
        one_list(Place::BeforeAudio, None, &list),
    )];
    for place in TWO {
        files.push((format!("{place:?}"), wav(place, None, lists.0, lists.1)));
    }
    for (name, bytes) in files {
        let mut case = Case::new("artists", "", &bytes);
        for edit in [BPM, ("genre", Some("Rock")), ("bpm", None)] {
            case.edit(&[edit], &name);
            let now = listed(&case.now().items());
            assert_eq!(now, listed(&list), "{name}, {edit:?}");
        }
        assert_eq!(
            case.tags()[&TagField::Artist],
            "First artist; Second artist"
        );
    }
}

/// The ID3v2 tag has another value than each item. As with one list, the items get this
/// value, or the one of the edit. No item is lost or doubled.
#[test]
fn c2_c3_items_beside_another_id3v2_tag() {
    let tag = id3v2(&MAIN);
    let mut files = vec![one_list(Place::BeforeAudio, Some(&tag), &known_twice())];
    for [first, second] in [apart(), common()] {
        files.extend(TWO.map(|place| wav(place, Some(&tag), &first, &second)));
    }
    for (n, bytes) in files.iter().enumerate() {
        let mut case = Case::new("other-values", "", bytes);
        for edit in [
            BPM,
            ("title", Some("New title")),
            ("artist", Some("New artist")),
            ("title", None),
        ] {
            let context = format!("file {n}, {edit:?}");
            case.set(bytes);
            let tags = case.tags();
            let id = case.edit(&[edit], &context);
            let new = |old: &Item| {
                let field = Wav.field_of(&old.id);
                let main = MAIN.iter().find(|(name, _)| Some(*name) == field);
                match main {
                    _ if field == Some(edit.0) => edit.1.map(|value| item(&old.id, value)),
                    Some((_, value)) => Some(item(&old.id, value)),
                    None => Some(old.clone()),
                }
            };
            let left: Vec<Item> = case.before.items().iter().filter_map(new).collect();
            case.assert_left(&left, &context);
            case.assert_back_and_forth(id, &tags, &context);
        }
    }
}

/// One of the items agrees with the ID3v2 tag, or all of them together do. Then the items
/// stay as they are, also the one with another value.
#[test]
fn c1_items_that_agree_with_the_id3v2_tag_together() {
    let title = |first: &str, second: &str| {
        let list = vec![
            item("INAM", first),
            item("IXYZ", "one"),
            item("INAM", second),
        ];
        (("title", "Main title"), list)
    };
    let artists = vec![
        item("IART", "First artist\0"),
        item("IXYZ", "one"),
        item("IART", "Second artist"),
    ];
    for (field, list) in [
        title("Main title", "Old title\0"),
        title("Old title", "Main title\0"),
        (("artist", "First artist"), artists.clone()),
        (("artist", "First artist; Second artist"), artists),
    ] {
        let tag = id3v2(&[field, ("albumartist", "Main album artist"), ("bpm", "128")]);
        let mut files = vec![one_list(Place::BeforeAudio, Some(&tag), &list)];
        files.extend(TWO.map(|place| wav(place, Some(&tag), &list[..2], &list[2..])));
        for (n, bytes) in files.iter().enumerate() {
            let context = format!("{field:?}, file {n}, {list:?}");
            let mut case = Case::new("agree", "", bytes);
            let tags = case.tags();
            case.edit(&[BPM], &context);
            assert_eq!(listed(&case.now().items()), listed(&list), "{context}");
            let id = case.edit(&[("genre", Some("Rock"))], &context);
            assert_eq!(listed(&case.now().items()), listed(&list), "{context}");
            case.undo(id, &context);
            case.assert_back(&context);
            case.set(bytes);
            let id = case.edit(&[BPM], &context);
            case.assert_back_and_forth(id, &tags, &context);
        }
    }
}

/// Two titles that differ. The first edit makes an ID3v2 tag with the one that TagRex
/// shows. This edit and the next one leave both titles.
#[test]
fn c1_two_titles_stay_over_several_edits() {
    let list = [
        item("INAM", "First title"),
        item("IXYZ", "one"),
        item("INAM", "Second title\0"),
    ];
    let mut files = vec![one_list(Place::AfterAudio, None, &list)];
    files.extend(TWO.map(|place| wav(place, None, &list[..2], &list[2..])));
    for (n, bytes) in files.iter().enumerate() {
        let mut case = Case::new("titles", "", bytes);
        for edit in [BPM, ("genre", Some("Rock")), ("bpm", None)] {
            let context = format!("file {n}, {edit:?}");
            case.edit(&[edit], &context);
            assert_eq!(listed(&case.now().items()), listed(&list), "{context}");
        }
    }
}

/// An item whose size goes past the end of the list, so that it is no whole item.
const BROKEN: &[u8] = b"IXYZ\xFF\0\0\0KEEPTHIS";

/// The file with the item `IXYZ` = "KEEPTHIS" broken like this. `Parts::items` does not
/// read such a list, so the tests look at the lists as a whole.
fn broken(mut bytes: Vec<u8>) -> Vec<u8> {
    let whole = b"IXYZ\x08\0\0\0KEEPTHIS";
    let at = bytes.windows(whole.len()).position(|part| part == whole);
    let at = at.expect("the item to break");
    bytes[at..at + BROKEN.len()].copy_from_slice(BROKEN);
    bytes
}

/// Undo, redo and undo again, for lists that `Parts::items` does not read.
#[track_caller]
fn assert_lists_back(case: &mut Case, mut id: i64, tags: &TagMap, context: &str) {
    let applied = (listed(&case.now().text_chunks()), case.tags());
    for step in 0..2 {
        let context = format!("{context}, undo {step}");
        case.undo(id, &context);
        case.assert_back(&context);
        assert_eq!(case.tags(), *tags, "{context}: the fields");
        if step == 0 {
            id = case.redo(&context);
            assert_eq!(listed(&case.now().text_chunks()), applied.0, "{context}");
            assert_eq!(case.tags(), applied.1, "{context}: redone");
        }
    }
}

#[test]
fn c1_c4_a_second_list_without_a_whole_item_stays() {
    let old = [cp1251_item("INAM", "Название"), cp1251_item("IXYZ", "Знак")];
    let [utf8, _] = apart();
    let main = id3v2(&MAIN);
    let few = id3v2(&NONE_OF_BLOCK);
    for (name, first) in [("UTF-8", &utf8[..]), ("old text", &old)] {
        for tag in [None, Some(&few), Some(&main)] {
            for place in TWO {
                let tag = tag.map(|tag| &tag[..]);
                let keep = [item("IXYZ", "KEEPTHIS")];
                let files = [
                    ("broken", broken(wav(place, tag, first, &keep))),
                    ("empty", wav(place, tag, first, &[])),
                ];
                for (second, bytes) in files {
                    for code_page in ["", "windows-1251"] {
                        let id3v2 = tag.map(<[u8]>::len);
                        let context = format!(
                            "{name}, then {second}, {place:?}, {code_page:?}, ID3v2: {id3v2:?}"
                        );
                        let mut case = Case::new("no-item", code_page, &bytes);
                        let tags = case.tags();
                        let id = case.edit(&[BPM], &context);
                        let (now, before) = (case.now(), case.before.text_chunks());
                        let now = listed(&now.text_chunks());
                        let before = listed(&before);
                        assert_eq!(now.len(), 2, "{context}: {now:#?}");
                        assert_eq!(now[1], before[1], "{context}");
                        if tag != Some(&main[..]) {
                            assert_eq!(now[0], before[0], "{context}");
                        }
                        case.assert_others(&context);
                        assert_lists_back(&mut case, id, &tags, &context);
                    }
                }
            }
        }
    }
}

/// One list with old text and then an item that is not whole.
#[test]
fn c1_c4_the_bytes_of_a_broken_item_stay_when_the_title_goes() {
    let list = [cp1251_item("INAM", "Название"), item("IXYZ", "KEEPTHIS")];
    let title = id3v2(&[("title", "Main title"), ("bpm", "128")]);
    for tag in [None, Some(id3v2(&NONE_OF_BLOCK)), Some(title)] {
        for place in [Place::BeforeAudio, Place::AfterAudio] {
            for code_page in ["", "windows-1251"] {
                let context = format!("{place:?}, {code_page:?}, ID3v2: {}", tag.is_some());
                let bytes = broken(one_list(place, tag.as_deref(), &list));
                let mut case = Case::new("broken-item", code_page, &bytes);
                let tags = case.tags();
                let id = case.edit(&[("title", None)], &context);
                let now = case.now().text_chunks();
                assert_eq!(now.len(), 1, "{context}: the lists");
                assert_eq!(
                    listed(&now),
                    listed(&[item("LIST", [b"INFO", BROKEN].concat())]),
                    "{context}"
                );
                case.assert_others(&context);
                assert_lists_back(&mut case, id, &tags, &context);
            }
        }
    }
}

/// Two unknown items and two lists beside an ID3v2 tag with other values in all fields.
#[test]
fn c1_c3_unknown_items_beside_another_id3v2_tag() {
    let tag = id3v2(&MAIN);
    let [first, second] = common();
    let mut files = vec![one_list(Place::BeforeAudio, Some(&tag), &unknown_twice())];
    files.extend(TWO.map(|place| wav(place, Some(&tag), &first, &second)));
    for (n, bytes) in files.iter().enumerate() {
        let mut case = Case::new("unknown", "", bytes);
        for edit in [BPM, ("title", Some("New title")), ("title", None)] {
            let context = format!("file {n}, {edit:?}");
            case.set(bytes);
            case.edit(&[edit], &context);
            let unknown = |items: Vec<Item>| -> Vec<String> {
                let items = items.into_iter();
                listed(
                    &items
                        .filter(|i| Wav.field_of(&i.id).is_none())
                        .collect::<Vec<_>>(),
                )
            };
            let now = unknown(case.now().items());
            assert_eq!(now, unknown(case.before.items()), "{context}");
        }
    }
}

/// With #1089: the items are old text, which an edit of another field keeps too.
#[test]
fn c1_c2_old_text_that_is_there_twice() {
    let first = [
        cp1251_item("INAM", "Первое название"),
        cp1251_item("IXYZ", "Первый"),
        cp1251_item("IXYZ", "Второй"),
    ];
    let second = [
        cp1251_item("INAM", "Второе название"),
        cp1251_item("IXYZ", "Третий"),
    ];
    let all = [&first[..], &second].concat();
    let mut files = vec![one_list(Place::AfterAudio, None, &all)];
    files.extend(TWO.map(|place| wav(place, None, &first, &second)));
    for (n, bytes) in files.iter().enumerate() {
        for code_page in ["", "windows-1251"] {
            let mut case = Case::new("old-text", code_page, bytes);
            let tags = case.tags();
            for edits in [[BPM], [("title", Some("Новое название"))]] {
                let context = format!("file {n}, {code_page:?}, {edits:?}");
                case.set(bytes);
                let id = case.edit(&edits, &context);
                let now = case.now().items();
                assert_eq!(
                    unchanged(&now, &edits),
                    unchanged(&all, &edits),
                    "{context}"
                );
                if edits != [BPM] {
                    let new = vec![item("INAM", "Новое название"); 2];
                    assert_eq!(stated(&only(Wav, &now, "title")), stated(&new), "{context}");
                }
                case.assert_back_and_forth(id, &tags, &context);
            }
        }
    }
}

/// What TagRex shows does not change when a write without an edit goes over the file.
#[test]
fn c1_a_write_without_a_change() {
    for id3v2 in beside() {
        for (name, bytes) in files(id3v2.as_deref()) {
            let case = Case::new("write", "", &bytes);
            let before = case.tags();
            TagEngine::write(&TagEngine::read(&case.path).unwrap()).unwrap();
            case.assert_back(&name);
            assert_eq!(case.tags(), before, "{name}");
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Undo and redo
// ---------------------------------------------------------------------------

#[test]
fn c4_undo_redo_and_undo_again() {
    each("undo", |case, edits, context| {
        // The three kinds of edit are enough here.
        if edits.len() > 1 || edits[0].0 == "artist" {
            return;
        }
        let tags = case.tags();
        let id = case.edit(edits, context);
        case.assert_back_and_forth(id, &tags, context);
    });
}

#[test]
fn c4_a_batch_of_several_files() {
    let mut library = Library::open("repeated-batch");
    let main = id3v2(&MAIN);
    let mut files = files(Some(&main));
    files.extend(self::files(None));
    let save =
        |(n, (_, bytes)): (usize, &(String, Vec<u8>))| library.file(&format!("{n}.wav"), bytes);
    let paths: Vec<PathBuf> = files.iter().enumerate().map(save).collect();
    let before: Vec<TagMap> = paths.iter().map(|path| tags(path)).collect();
    let edits = [("title", Some("New title")), BPM];
    let plan = plan_for(&library.app, &paths, &edits);
    let mut id = library.apply(&plan).id;
    let mut applied: Vec<Vec<Item>> = Vec::new();
    for step in 0..3 {
        for (n, path) in paths.iter().enumerate() {
            let context = format!("{}, apply {step}", files[n].0);
            assert_eq!(tags(path), edited(&before[n], &edits), "{context}");
            let items = Parts::of(path).items();
            if step == 0 {
                applied.push(items);
            } else {
                assert_eq!(fair(&items), fair(&applied[n]), "{context}");
            }
        }
        if step == 2 {
            library.restart();
        }
        library.app.undo(id).unwrap();
        for (n, path) in paths.iter().enumerate() {
            let context = format!("{}, undo {step}", files[n].0);
            assert_same_text(&Parts::of(path), &Parts::cut(&files[n].1), &context);
            assert_eq!(tags(path), before[n], "{context}");
        }
        if step < 2 {
            let again = library.app.redo_with(&mut |_| {}).unwrap();
            id = again.expect("a batch to redo").id;
        }
    }
}

// ---------------------------------------------------------------------------
// 5. One list and no id twice
// ---------------------------------------------------------------------------

/// The whole file, as commit bc2c53b wrote it. These values come from the app, because the
/// criterion is about them. `wav_info_code_page.rs` has the items of such files.
#[test]
fn c5_guard_one_list_without_a_repeated_id_gets_the_same_bytes() {
    let [first, second] = apart();
    let list = [first, second].concat();
    let mut found = Vec::new();
    for place in [Place::BeforeAudio, Place::AfterAudio] {
        for (name, tag) in [
            ("no ID3v2", None),
            ("other fields", Some(id3v2(&NONE_OF_BLOCK))),
            ("other values", Some(id3v2(&MAIN))),
        ] {
            let bytes = one_list(place, tag.as_deref(), &list);
            let mut case = Case::new("one-list", "", &bytes);
            for (n, edits) in EDITS.into_iter().enumerate() {
                case.set(&bytes);
                case.edit(edits, name);
                case.assert_others(name);
                let bytes = std::fs::read(&case.path).unwrap();
                let hash = hash(&bytes);
                found.push(format!(
                    "{place:?}, {name}, edit {n}: {} {hash:016x}",
                    bytes.len()
                ));
            }
        }
    }
    let base: Vec<&str> = include_str!("fixtures/wav-info-one-list.txt")
        .lines()
        .collect();
    assert!(found == base, "other bytes:\n{}", found.join("\n"));
}
