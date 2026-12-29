//! #1091: an edit that takes away the last of title, artist and album leaves the other
//! fields of the second tag. The numbers in the names are the acceptance criteria of the
//! issue. A test with `guard` in its name holds what the app did before the issue too.
//!
//! The second tag is an ID3v1 or an APE tag of an MP3, the RIFF INFO list of a WAV, or the
//! text chunks of an AIFF. It is built from bytes and read back with the parsers of the
//! tests, not through the app. Its values differ from those of the ID3v2 tag.

mod code_page_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};

use code_page_harness::{
    cp1251_item, edited, file, hash, id3v2, item, plan_for, stated, tags, Edit, Item, Parts, Place,
    BPM,
};
use lyrics_fixture::{ape_tag, ape_tag_at_end, from_syncsafe, mpeg_audio};
use lyrics_harness::Library;
use tagrex_core::model::{TagEngine, TagField, TagMap};

// ---------------------------------------------------------------------------
// The second tag
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Second {
    Id3v1,
    Ape,
    /// An APE tag and an ID3v1 tag behind it.
    ApeAndId3v1,
    Info,
    InfoLast,
    Aiff,
    Aifc,
}

use Second::*;

const ALL: [Second; 7] = [Id3v1, Ape, ApeAndId3v1, Info, InfoLast, Aiff, Aifc];

/// The fields that decide if a tag says what the file is.
const LAST: [&str; 3] = ["title", "artist", "album"];

/// The values of the second tag. A tag has those that it has a place for.
const OLD: [(&str, &str); 7] = [
    ("title", "Old title"),
    ("artist", "Old artist"),
    ("album", "Old album"),
    ("year", "1987"),
    ("comment", "Old note"),
    ("genre", "Rock"),
    ("track", "9"),
];

/// Where a tag has a field. The ids of an ID3v1 tag are the names of its fields.
fn id_of(second: Second, field: &str) -> Option<&'static str> {
    let ids: [&str; 7] = match second {
        Id3v1 => [
            "title", "artist", "album", "year", "comment", "genre", "track",
        ],
        Ape => [
            "Title", "Artist", "Album", "Year", "Comment", "Genre", "Track",
        ],
        Info | InfoLast => ["INAM", "IART", "IPRD", "ICRD", "ICMT", "IGNR", "ITRK"],
        Aiff | Aifc => ["NAME", "AUTH", "", "", "ANNO", "", ""],
        ApeAndId3v1 => panic!("two tags"),
    };
    let at = OLD.iter().position(|(name, _)| *name == field)?;
    Some(ids[at]).filter(|id| !id.is_empty())
}

impl Second {
    fn name(self) -> &'static str {
        match self {
            Id3v1 | Ape | ApeAndId3v1 => "track.mp3",
            Info | InfoLast => "track.wav",
            Aiff => "track.aiff",
            Aifc => "track.aifc",
        }
    }

    /// The items with the fields that `has` lets in, and items of no such field.
    fn items(self, has: impl Fn(&str) -> bool + Copy) -> Vec<Item> {
        if self == ApeAndId3v1 {
            return [Ape.items(has), Id3v1.items(has)].concat();
        }
        let fields = OLD.iter().filter(|(field, _)| has(field));
        let mut items: Vec<Item> = fields
            .filter_map(|(field, value)| Some(item(id_of(self, field)?, value)))
            .collect();
        items.extend(match self {
            Ape => vec![
                item("REPLAYGAIN_TRACK_GAIN", "-6.50 dB"),
                item("MOOD", "Old mood"),
            ],
            Info | InfoLast => vec![item("ISFT", "Old encoder"), item("ICOP", "Old rights")],
            Aiff | Aifc => vec![item("(c) ", "Old rights")],
            _ => Vec::new(),
        });
        items
    }

    fn file(self, id3v2: Option<&[u8]>, items: &[Item]) -> Vec<u8> {
        use code_page_harness::Kind;
        let place = |place, kind| file(kind, place, id3v2, items);
        match self {
            Info => place(Place::BeforeAudio, Kind::Wav),
            InfoLast => place(Place::AfterAudio, Kind::Wav),
            Aiff => place(Place::BothSides, Kind::Aiff),
            Aifc => place(Place::AfterAudio, Kind::Aifc),
            Id3v1 | Ape | ApeAndId3v1 => {
                let is_v1 = |item: &&Item| id_of(Id3v1, &item.id).is_some();
                let ape = items.iter().filter(|item| !is_v1(item));
                let ape: Vec<_> = ape
                    .map(|item| (item.id.clone(), item.value.clone(), 0))
                    .collect();
                let v1: Vec<_> = items.iter().filter(is_v1).cloned().collect();
                let ape = if ape.is_empty() {
                    Vec::new()
                } else {
                    ape_tag(&ape)
                };
                let v1 = if v1.is_empty() {
                    Vec::new()
                } else {
                    id3v1(&v1)
                };
                [id3v2.unwrap_or_default().to_vec(), mpeg_audio(), ape, v1].concat()
            }
        }
    }
}

/// Where the text fields of an ID3v1.1 tag are.
const ID3V1: [(&str, usize, usize); 5] = [
    ("title", 3, 30),
    ("artist", 33, 30),
    ("album", 63, 30),
    ("year", 93, 4),
    ("comment", 97, 28),
];

fn id3v1(items: &[Item]) -> Vec<u8> {
    let mut tag = vec![0; 128];
    tag[..3].copy_from_slice(b"TAG");
    tag[127] = 0xFF;
    for item in items {
        match &item.id[..] {
            // The genre of the list that the tests use.
            "genre" => tag[127] = 17,
            "track" => tag[126] = 9,
            id => {
                let (_, at, _) = ID3V1.iter().find(|(name, _, _)| *name == id).unwrap();
                tag[*at..at + item.value.len()].copy_from_slice(&item.value);
            }
        }
    }
    tag
}

fn id3v1_items(tag: &[u8]) -> Vec<Item> {
    let texts = ID3V1.iter().map(|(name, at, len)| {
        let text = &tag[*at..at + len];
        item(name, text.split(|byte| *byte == 0).next().unwrap())
    });
    let mut items: Vec<Item> = texts.filter(|item| !item.value.is_empty()).collect();
    if tag[125] == 0 && tag[126] != 0 {
        items.push(item("track", tag[126].to_string()));
    }
    match tag[127] {
        0xFF => {}
        17 => items.push(item("genre", "Rock")),
        other => items.push(item("genre", format!("number {other}"))),
    }
    items
}

/// A file cut into the items of its second tags, and everything that is no tag.
#[derive(Debug, Clone, PartialEq)]
struct Now {
    items: Vec<Item>,
    others: Vec<Item>,
}

fn now(path: &Path) -> Now {
    let bytes = std::fs::read(path).unwrap();
    if path.extension().unwrap() != "mp3" {
        let parts = Parts::cut(&bytes);
        return Now {
            items: parts.items(),
            others: parts.others(),
        };
    }
    let mut rest = &bytes[..];
    if rest.starts_with(b"ID3") {
        rest = &rest[10 + from_syncsafe(&rest[6..10]).unwrap()..];
    }
    let mut items = Vec::new();
    let mut end = rest.len();
    if rest[end - 128..].starts_with(b"TAG") {
        end -= 128;
    }
    let v1 = &rest[end..];
    if let Some((start, ape)) = ape_tag_at_end(rest) {
        items.extend(ape.iter().map(|old| item(&old.key, &old.value)));
        end = start;
    }
    if !v1.is_empty() {
        items.extend(id3v1_items(v1));
    }
    Now {
        items,
        others: vec![item("audio", &rest[..end])],
    }
}

// ---------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------

struct Case {
    library: Library,
    path: PathBuf,
    second: Second,
    bytes: Vec<u8>,
    before: Now,
    tags: TagMap,
}

impl Case {
    fn new(second: Second, id3v2: Option<&[u8]>, items: &[Item], code_page: &str) -> Self {
        let library = Library::open_in_code_page("clear-title", code_page);
        let bytes = second.file(id3v2, items);
        let path = library.file(second.name(), &bytes);
        let before = now(&path);
        assert_eq!(
            stated(&before.items),
            stated(items),
            "the parser of the test"
        );
        let tags = tags(&path);
        Self {
            library,
            path,
            second,
            bytes,
            before,
            tags,
        }
    }

    /// Put the file back and apply these edits. TagRex then shows the fields of before
    /// with the edits, so no other value comes into view.
    #[track_caller]
    fn edit(&mut self, edits: &[Edit], context: &str) -> i64 {
        std::fs::write(&self.path, &self.bytes).unwrap();
        self.edit_again(edits, context)
    }

    #[track_caller]
    fn edit_again(&mut self, edits: &[Edit], context: &str) -> i64 {
        let before = tags(&self.path);
        let paths = std::slice::from_ref(&self.path);
        let plan = plan_for(&self.library.app, paths, edits);
        let id = self.library.apply(&plan).id;
        let expected = edited(&before, edits);
        assert_eq!(tags(&self.path), expected, "{context}: the fields");
        id
    }

    #[track_caller]
    fn assert_left(&self, items: &[Item], context: &str) {
        let now = now(&self.path);
        assert_eq!(
            stated(&now.items),
            stated(items),
            "{context}: the second tag"
        );
        assert!(now.others == self.before.others, "{context}: the rest");
    }

    #[track_caller]
    fn assert_back(&self, context: &str) {
        let now = now(&self.path);
        let [found, before] = [&now, &self.before].map(|now| code_page_harness::listed(&now.items));
        assert_eq!(found, before, "{context}: the second tag");
        assert!(now.others == self.before.others, "{context}: the rest");
        assert_eq!(tags(&self.path), self.tags, "{context}: the fields");
    }

    /// Undo, redo, a second undo, and a third one after a restart.
    #[track_caller]
    fn assert_back_and_forth(&mut self, mut id: i64, context: &str) {
        let applied = (now(&self.path), tags(&self.path));
        for step in 0..3 {
            let context = format!("{context}, undo {step}");
            if step == 2 {
                self.library.restart();
            }
            let undone = self.library.app.undo(id);
            undone.unwrap_or_else(|err| panic!("{context}: {err}"));
            self.assert_back(&context);
            if step < 2 {
                let again = self.library.app.redo_with(&mut |_| {});
                let again = again.unwrap_or_else(|err| panic!("{context}: {err}"));
                id = again.expect("a batch to redo").id;
                self.assert_left(&applied.0.items, &format!("{context}, redone"));
                assert_eq!(tags(&self.path), applied.1, "{context}, redone");
            }
        }
    }

    /// Whether an item is the place of one of these fields.
    fn is_of(&self, item: &Item, fields: &[&str]) -> bool {
        let kinds = match self.second {
            ApeAndId3v1 => vec![Ape, Id3v1],
            second => vec![second],
        };
        let is_of = |field: &&str| {
            let mut ids = kinds.iter().filter_map(|kind| id_of(*kind, field));
            ids.any(|id| id == item.id) || (*field == "comment" && item.id == "COMT")
        };
        fields.iter().any(is_of)
    }

    fn without(&self, fields: &[&str]) -> Vec<Item> {
        let items = self.before.items.iter();
        items
            .filter(|item| !self.is_of(item, fields))
            .cloned()
            .collect()
    }
}

/// What the ID3v2 tag has besides the fields that the edit clears.
const REST: [(&str, &[(&str, &str)]); 3] = [
    ("a tempo", &[("bpm", "128")]),
    (
        "several fields",
        &[("albumartist", "Main album artist"), ("bpm", "128")],
    ),
    ("only a custom field", &[("custom:SOURCE", "Main source")]),
];

fn main_tag(fields: &[&'static str], rest: &[(&str, &str)]) -> Vec<u8> {
    let value = |field: &&'static str| match *field {
        "title" => ("title", "Main title"),
        "artist" => ("artist", "Main artist"),
        "album" => ("album", "Main album"),
        other => panic!("{other}"),
    };
    let fields: Vec<_> = fields.iter().map(value).collect();
    id3v2(&[&fields[..], rest].concat())
}

// ---------------------------------------------------------------------------
// 1. and 2. The last of the three goes, other fields stay
// ---------------------------------------------------------------------------

/// The steps of the issue.
#[test]
fn c1_the_steps_of_the_issue() {
    let tag = id3v2(&[("title", "Main title"), ("bpm", "128")]);
    let remark = code_page_harness::comments(&[(2_600_000_000, 1, b"Remark".to_vec())]);
    let list = [item("NAME", "Old title"), remark];
    for second in [Aiff, Aifc] {
        let mut case = Case::new(second, Some(&tag), &list, "");
        case.edit(&[("title", None)], "clear");
        case.assert_left(&list[1..], "clear");
        case.edit(&[("title", Some("New title"))], "change");
        case.assert_left(&[item("NAME", "New title"), list[1].clone()], "change");
    }
}

/// Each of the three as the last one, and several of them cleared in one edit. The second
/// tag has all three, and loses all three.
#[test]
fn c1_c2_the_other_fields_of_the_second_tag_stay() {
    let cleared: [&[&'static str]; 5] = [
        &["title"],
        &["artist"],
        &["album"],
        &["title", "artist"],
        &["title", "artist", "album"],
    ];
    for second in ALL {
        for fields in cleared {
            for (rest_name, rest) in REST {
                let tag = main_tag(fields, rest);
                let items = second.items(|_| true);
                let mut case = Case::new(second, Some(&tag), &items, "");
                let context = format!("{second:?}, {fields:?}, {rest_name}");
                let edits: Vec<Edit> = fields.iter().map(|field| (*field, None)).collect();
                let id = case.edit(&edits, &context);
                case.assert_left(&case.without(&LAST), &context);
                assert_eq!(tags(&case.path).len(), rest.len(), "{context}");
                case.assert_back_and_forth(id, &context);
            }
        }
    }
}

/// The second tag has only one of the three, or none of them.
#[test]
fn c1_c2_a_second_tag_with_other_fields_than_the_id3v2_tag() {
    for second in ALL {
        for last in LAST {
            for has in [&["title"][..], &["artist"], &["album"], &[]] {
                let context = format!("{second:?}, {last}, the second tag has {has:?}");
                let tag = main_tag(&[last], &[("bpm", "128")]);
                let items = second.items(|field| !LAST.contains(&field) || has.contains(&field));
                let mut case = Case::new(second, Some(&tag), &items, "");
                case.edit(&[(last, None)], &context);
                case.assert_left(&case.without(&LAST), &context);
            }
        }
    }
}

/// The same edit clears or changes another field too.
#[test]
fn c1_the_other_edits_of_the_batch() {
    for second in ALL {
        let rest = [("comment", "Main note"), ("bpm", "128")];
        let tag = main_tag(&["title"], &rest);
        let items = second.items(|_| true);
        let mut case = Case::new(second, Some(&tag), &items, "");
        let context = format!("{second:?}, the comment cleared");
        let id = case.edit(&[("title", None), ("comment", None)], &context);
        case.assert_left(
            &case.without(&["title", "artist", "album", "comment"]),
            &context,
        );
        case.assert_back_and_forth(id, &context);

        let context = format!("{second:?}, the comment changed");
        let id = case.edit(&[("title", None), ("comment", Some("New note"))], &context);
        let mut left = case.without(&LAST);
        for item in left.iter_mut() {
            if case.is_of(item, &["comment"]) {
                item.value = b"New note".to_vec();
            }
        }
        case.assert_left(&left, &context);
        case.assert_back_and_forth(id, &context);

        let context = format!("{second:?}, the tempo changed");
        case.edit(&[("title", None), BPM], &context);
        // The comment of the ID3v2 tag is another one, and a write can bring it over.
        let left = case.without(&["title", "artist", "album", "comment"]);
        let mut found = now(&case.path).items;
        found.retain(|item| !case.is_of(item, &["comment"]));
        assert_eq!(stated(&found), stated(&left), "{context}");
        let has_comment = |items: &[Item]| items.iter().any(|item| case.is_of(item, &["comment"]));
        assert!(has_comment(&now(&case.path).items), "{context}: no comment");
    }
}

/// A write by the engine alone, and a file with an image.
#[test]
fn c1_c2_a_write_without_the_app() {
    for second in ALL {
        let tag = main_tag(&["artist"], &[("bpm", "128")]);
        let items = second.items(|_| true);
        let case = Case::new(second, Some(&tag), &items, "");
        let image = tagrex_core::model::CoverArt {
            mime: "image/jpeg".to_string(),
            data: mka_fixture::jpeg_bytes(1),
            kind: tagrex_core::model::CoverKind::Front,
            description: String::new(),
        };
        TagEngine::write_covers(&case.path, std::slice::from_ref(&image)).unwrap();
        let mut track = TagEngine::read(&case.path).unwrap();
        track.tags.remove(&TagField::Artist);
        TagEngine::write(&track).unwrap();
        let context = format!("{second:?}");
        case.assert_left(&case.without(&LAST), &context);
        assert_eq!(tags(&case.path), track.tags, "{context}");
        assert_eq!(
            TagEngine::read_covers(&case.path).unwrap(),
            [image],
            "{context}"
        );
    }
}

/// Together with #1089 and #1090: old text that the ID3v2 tag does not have.
#[test]
fn c1_c2_old_text_in_the_second_tag_stays() {
    let tag = main_tag(&["title"], &[("bpm", "128")]);
    for (second, list) in [
        (
            Info,
            ["INAM", "IART", "IPRD", "ICMT", "IGNR", "ICOP", "IXYZ"],
        ),
        (
            InfoLast,
            ["IXYZ", "ICOP", "IGNR", "ICMT", "IPRD", "IART", "INAM"],
        ),
    ] {
        let list = list.map(|id| cp1251_item(id, "Старый текст"));
        assert_old_text_stays(second, &tag, &list);
    }
    let list = ["ANNO", "NAME", "AUTH", "(c) "].map(|id| cp1251_item(id, "Старый текст"));
    let remark = code_page_harness::comments(&[
        (1, 0, b"Remark".to_vec()),
        (2, 7, lyrics_fixture::cp1251("Заметка")),
    ]);
    for second in [Aiff, Aifc] {
        assert_old_text_stays(second, &tag, &list);
        assert_old_text_stays(second, &tag, &[list[1].clone(), remark.clone()]);
    }
}

#[track_caller]
fn assert_old_text_stays(second: Second, id3v2: &[u8], items: &[Item]) {
    for code_page in ["", "windows-1251"] {
        let context = format!("{second:?}, {code_page:?}");
        let mut case = Case::new(second, Some(id3v2), items, code_page);
        let id = case.edit(&[("title", None)], &context);
        let left = case.without(&LAST);
        assert_eq!(
            code_page_harness::sorted(&now(&case.path).items),
            code_page_harness::sorted(&left),
            "{context}"
        );
        case.assert_back_and_forth(id, &context);
    }
}

// ---------------------------------------------------------------------------
// 3. No field is left
// ---------------------------------------------------------------------------

/// "Clear tags", the same as an edit of each field, and the same in two edits. The second
/// tag has more fields than the ID3v2 tag, and loses them too.
#[test]
fn c3_guard_no_field_of_the_second_tag_is_left() {
    let fields = OLD.map(|(field, _)| field);
    for second in ALL {
        for (rest_name, rest) in REST {
            let tag = main_tag(&["title"], rest);
            let items = second.items(|_| true);
            let mut case = Case::new(second, Some(&tag), &items, "");
            for way in ["Clear tags", "one edit"] {
                let context = format!("{second:?}, {rest_name}, {way}");
                std::fs::write(&case.path, &case.bytes).unwrap();
                let paths = [case.path.clone()];
                let mut edits: Vec<Edit> = vec![("title", None)];
                edits.extend(rest.iter().map(|(field, _)| (*field, None)));
                let app = &case.library.app;
                let plan = match way {
                    "Clear tags" => app.preview_clear_tags(&paths).unwrap(),
                    _ => plan_for(app, &paths, &edits),
                };
                let id = case.library.apply(&plan).id;
                let found = now(&case.path);
                for item in &found.items {
                    assert!(!case.is_of(item, &fields), "{context}: {item:?}");
                }
                assert!(found.others == case.before.others, "{context}: the rest");
                for (field, _) in OLD {
                    let field = TagField::from_storage_key(field);
                    assert_eq!(tags(&case.path).get(&field), None, "{context}");
                }
                let undone = case.library.app.undo(id);
                undone.unwrap_or_else(|err| panic!("{context}: {err}"));
                let now = now(&case.path);
                assert_eq!(stated(&now.items), stated(&items), "{context}: undone");
            }
        }
    }
}

/// The second tag has no title, artist or album any more, as the first edit left it. The
/// next edit takes the last field of the ID3v2 tag away.
#[test]
fn c3_the_last_field_goes_in_a_second_edit() {
    let fields = OLD.map(|(field, _)| field);
    for second in ALL {
        let context = format!("{second:?}");
        let tag = main_tag(&["title"], &[("bpm", "128")]);
        let mut case = Case::new(second, Some(&tag), &second.items(|_| true), "");
        let first = case.edit(&[("title", None)], &context);
        let left = case.without(&LAST);
        case.assert_left(&left, &context);
        let second_id = case.edit_again(&[BPM], &context);
        case.assert_left(&left, &format!("{context}, the tempo changed"));
        let paths = [case.path.clone()];
        let plan = plan_for(&case.library.app, &paths, &[("bpm", None)]);
        let last = case.library.apply(&plan).id;
        for item in now(&case.path).items {
            assert!(!case.is_of(&item, &fields), "{context}: {item:?}");
        }
        for (field, _) in OLD {
            let field = TagField::from_storage_key(field);
            assert_eq!(tags(&case.path).get(&field), None, "{context}");
        }
        for id in [last, second_id, first] {
            let undone = case.library.app.undo(id);
            undone.unwrap_or_else(|err| panic!("{context}: undo of {id}: {err}"));
        }
        case.assert_back(&context);
    }
}

/// The rights are in the second tag only. TagRex does not show them beside an ID3v2 tag,
/// so an undo does not add them to the fields. Each row is the batches one after the
/// other; no field is left after the last one.
#[test]
fn c5_an_undo_does_not_show_the_rights_of_the_second_tag() {
    let batches: [(&str, &[&[Edit]]); 5] = [
        ("Clear tags", &[]),
        ("one batch", &[&[("title", None), ("bpm", None)]]),
        ("two batches", &[&[("title", None)], &[("bpm", None)]]),
        ("the title last", &[&[("bpm", None)], &[("title", None)]]),
        (
            "edits between",
            &[
                &[("title", None)],
                &[BPM, ("genre", Some("Techno"))],
                &[("genre", Some("House"))],
                &[("bpm", None), ("genre", None)],
            ],
        ),
    ];
    let tag = main_tag(&["title"], &[("bpm", "128")]);
    for second in [Info, InfoLast, Aiff, Aifc] {
        let [name, rights] = match second {
            Info | InfoLast => ["INAM", "ICOP"],
            _ => ["NAME", "(c) "],
        };
        let lists = [
            vec![item(rights, "Old rights")],
            vec![item(name, "Old title"), item(rights, "Old rights")],
            vec![
                item(name, "Main title"),
                cp1251_item(rights, "Старые права"),
            ],
        ];
        for (n, list) in lists.iter().enumerate() {
            for (batch_name, batches) in batches {
                let context = format!("{second:?}, list {n}, {batch_name}");
                assert_undone_one_by_one(second, &tag, list, batches, &context);
            }
        }
    }
}

/// Apply the batches ("Clear tags" when there are none), undo all of them, redo and undo
/// again. After each undo the fields are those of before its batch.
#[track_caller]
fn assert_undone_one_by_one(
    second: Second,
    id3v2: &[u8],
    items: &[Item],
    batches: &[&[Edit]],
    context: &str,
) {
    let mut case = Case::new(second, Some(id3v2), items, "");
    let paths = [case.path.clone()];
    let mut done: Vec<(i64, TagMap)> = Vec::new();
    for n in 0..batches.len().max(1) {
        let before = tags(&case.path);
        let app = &case.library.app;
        let plan = match batches.get(n) {
            Some(edits) => plan_for(app, &paths, edits),
            None => app.preview_clear_tags(&paths).unwrap(),
        };
        done.push((case.library.apply(&plan).id, before));
    }
    for step in ["the first undo", "the second undo"] {
        for (n, (id, before)) in done.iter().enumerate().rev() {
            let context = format!("{context}, {step} of batch {n}");
            let undone = case.library.app.undo(*id);
            undone.unwrap_or_else(|err| panic!("{context}: {err}"));
            assert_eq!(tags(&case.path), *before, "{context}: the fields");
        }
        case.assert_back(&format!("{context}, {step}"));
        if step == "the first undo" {
            for batch in done.iter_mut() {
                let again = case.library.app.redo_with(&mut |_| {});
                let again = again.unwrap_or_else(|err| panic!("{context}: {err}"));
                batch.0 = again.expect("a batch to redo").id;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 6. All other edits
// ---------------------------------------------------------------------------

/// One of the three goes and another one stays: the second tag loses only this one.
#[test]
fn c6_guard_an_edit_that_leaves_one_of_the_three() {
    for second in ALL {
        for (last, stays) in [("title", "artist"), ("artist", "title"), ("title", "album")] {
            let context = format!("{second:?}, {last} goes, {stays} stays");
            // The ID3v2 tag says the same as the second tag in the field that stays.
            let same = OLD.iter().find(|(field, _)| *field == stays).unwrap();
            let tag = id3v2(&[(last, "Main value"), *same, ("bpm", "128")]);
            let items = second.items(|_| true);
            let mut case = Case::new(second, Some(&tag), &items, "");
            let id = case.edit(&[(last, None)], &context);
            case.assert_left(&case.without(&[last]), &context);
            case.assert_back_and_forth(id, &context);
        }
    }
}

/// No ID3v2 tag at first: the edit makes one with the fields that are left. Not for an APE
/// tag before an ID3v1 tag: commit bc2c53b removes the items there that it does not show.
#[test]
fn c6_guard_a_file_with_only_the_second_tag() {
    for second in ALL.into_iter().filter(|second| *second != ApeAndId3v1) {
        let context = format!("{second:?}");
        let items = second.items(|field| ["title", "comment"].contains(&field));
        let mut case = Case::new(second, None, &items, "");
        let id = case.edit(&[("title", None)], &context);
        case.assert_left(&case.without(&LAST), &context);
        case.assert_back_and_forth(id, &context);
    }
}

/// The whole file, as commit bc2c53b wrote it. These values come from the app, because the
/// criterion is about them.
#[test]
fn c6_guard_other_edits_give_the_same_bytes() {
    let title = [("title", "Main title"), ("bpm", "128")];
    let both = [
        ("title", "Main title"),
        ("artist", "Main artist"),
        ("bpm", "128"),
    ];
    type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [Edit<'a>]);
    let edits: [Row; 7] = [
        ("new title", &title, &[("title", Some("New title"))]),
        ("another field", &title, &[BPM]),
        ("no tempo", &title, &[("bpm", None)]),
        ("title of two", &both, &[("title", None)]),
        (
            "swap",
            &title,
            &[("title", None), ("artist", Some("New artist"))],
        ),
        ("all", &title, &[("title", None), ("bpm", None)]),
        ("new comment", &title, &[("comment", Some("New note"))]),
    ];
    let mut found = Vec::new();
    for second in ALL {
        for (name, fields, edits) in edits {
            let items = second.items(|_| true);
            let mut case = Case::new(second, Some(&id3v2(fields)), &items, "");
            // Not `edit`: the rights of an INFO list come into view when no field is left.
            let paths = std::slice::from_ref(&case.path);
            let plan = plan_for(&case.library.app, paths, edits);
            case.library.apply(&plan);
            let bytes = std::fs::read(&case.path).unwrap();
            found.push(format!(
                "{second:?}, {name}: {} {:016x}",
                bytes.len(),
                hash(&bytes)
            ));
        }
    }
    let base: Vec<&str> = include_str!("fixtures/clear-title-other-edits.txt")
        .lines()
        .collect();
    assert!(found == base, "other bytes:\n{}", found.join("\n"));
}
