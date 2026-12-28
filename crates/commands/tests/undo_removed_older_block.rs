//! #1085: the undo of a batch that removed the ID3v1 or the APE block of an MP3
//! and changed a field gives the block back as it was, and not with the values
//! of the ID3v2 tag. The numbers in the names are the acceptance criteria of the
//! issue.
//!
//! The files are built from bytes by the rules of the formats. Every value of
//! the older block differs from the one of the ID3v2 tag. The ID3v1 tag is read
//! from the last 128 bytes of the file, not through the app.

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use lyrics_fixture::*;
use lyrics_harness::*;
use tagrex_commands::{App, PlanDto, SettingsDto, TagEditDto};
use tagrex_core::model::{CoverArt, TagBlockContent, TagBlockKind, TagEngine, TagField, TagMap};
use tagrex_core::plan::UndoMode;
use undo_harness::{code, cover, edit_outside, history};

// ---------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------

/// An ID3v1 tag by the standard: `TAG`, title 30, artist 30, album 30, year 4,
/// comment 30 (in ID3v1.1 28, a zero byte and the track), genre 1.
struct V1 {
    title: Vec<u8>,
    artist: Vec<u8>,
    album: Vec<u8>,
    year: Vec<u8>,
    comment: Vec<u8>,
    track: Option<u8>,
    genre: u8,
    /// The byte after each text: zero by the standard, a space in some files.
    pad: u8,
}

/// The values of the ID3v1 tag that most tests use. 17 is Rock in the list of
/// the standard.
fn old_v1() -> V1 {
    V1 {
        title: b"Old title".to_vec(),
        artist: b"Old artist".to_vec(),
        album: b"Old album".to_vec(),
        year: b"1987".to_vec(),
        comment: b"Old note".to_vec(),
        track: Some(9),
        genre: 17,
        pad: 0,
    }
}

impl V1 {
    fn bytes(&self) -> Vec<u8> {
        let field = |text: &[u8], len: usize| {
            assert!(text.len() <= len, "a value is too long for its field");
            let mut out = text.to_vec();
            out.resize(len, self.pad);
            out
        };
        let mut out = b"TAG".to_vec();
        out.extend(field(&self.title, 30));
        out.extend(field(&self.artist, 30));
        out.extend(field(&self.album, 30));
        out.extend(field(&self.year, 4));
        match self.track {
            Some(track) => {
                out.extend(field(&self.comment, 28));
                out.extend([0, track]);
            }
            None => out.extend(field(&self.comment, 30)),
        }
        out.push(self.genre);
        assert_eq!(out.len(), 128);
        out
    }
}

/// The ID3v2 tag: a value in each field that ID3v1 has, and in some that it
/// does not have.
fn main_id3v2(version: u8) -> Vec<u8> {
    let comment = [
        vec![1],
        b"eng".to_vec(),
        utf16(""),
        vec![0, 0],
        utf16("Main note"),
    ]
    .concat();
    let year: &[u8; 4] = if version == 4 { b"TDRC" } else { b"TYER" };
    let text = |id: &[u8; 4], value: &str| id3_frame(version, id, &text_utf16(value));
    id3_tag(
        version,
        &[
            text(b"TIT2", "Main title"),
            text(b"TPE1", "Main artist"),
            text(b"TALB", "Main album"),
            text(year, "2021"),
            text(b"TRCK", "5/12"),
            text(b"TCON", "Techno"),
            id3_frame(version, b"COMM", &comment),
            text(b"TPE2", "Main album artist"),
            text(b"TBPM", "128"),
            text(b"TCOM", "Main composer"),
            text(b"TSRC", "USRC17607839"),
            id3_frame(version, b"TXXX", &txxx_utf16("MOOD", "Main mood")),
        ],
    )
}

fn mp3(id3v2: &[u8], older: &[&[u8]]) -> Vec<u8> {
    [id3v2.to_vec(), mpeg_audio(), older.concat()].concat()
}

/// The item flag of binary data in an APEv2 tag.
const APE_BINARY: u32 = 0b010;

/// An APE tag with other values than the ID3v2 tag, a user item, and two images.
fn old_ape() -> Vec<u8> {
    let text = |key: &str, value: &str| (key.to_string(), value.as_bytes().to_vec(), 0);
    let image = |key: &str, data: Vec<u8>| {
        let value = [key.as_bytes(), b".jpg\0", &data].concat();
        (key.to_string(), value, APE_BINARY)
    };
    ape_tag(&[
        text("Title", "Старое название"),
        text("Artist", "Old artist\0Second old artist"),
        text(
            "Album",
            "An old album with a name longer than thirty letters",
        ),
        text("Year", "1987"),
        text("Track", "9/10"),
        text("Genre", "Rock"),
        text("Comment", "Old note"),
        text("Album Artist", "Old album artist"),
        text("Composer", "Old composer"),
        text("BPM", "90"),
        text("MOOD", "Old mood"),
        image("Cover Art (Front)", mka_fixture::jpeg_bytes(1)),
        image("Cover Art (Back)", mka_fixture::jpeg_bytes(2)),
    ])
}

fn tail_v1(file: &[u8]) -> Option<&[u8]> {
    let tail = &file[file.len() - 128..];
    tail.starts_with(b"TAG").then_some(tail)
}

// ---------------------------------------------------------------------------
// The batches
// ---------------------------------------------------------------------------

type Edit<'a> = (&'a str, Option<&'a str>);

fn read_file(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn tags(path: &Path) -> TagMap {
    TagEngine::read(path).unwrap().tags
}

fn covers(path: &Path) -> Vec<CoverArt> {
    TagEngine::read_covers(path).unwrap()
}

fn block(path: &Path, kind: TagBlockKind) -> Option<TagBlockContent> {
    TagEngine::read_block(path, kind).unwrap()
}

fn edits_of(path: &Path, edits: &[Edit]) -> Vec<TagEditDto> {
    let edit = |(field, value): &Edit| TagEditDto {
        path: key(path),
        field: field.to_string(),
        value: value.map(str::to_string),
    };
    edits.iter().map(edit).collect()
}

/// One plan that makes `edits` in `path` and removes its blocks `kinds`.
fn removal_with(app: &App, path: &Path, kinds: &[&str], edits: &[Edit]) -> PlanDto {
    let mut plan = app.preview_tag_edits(&edits_of(path, edits)).unwrap();
    assert_eq!(plan.changes.len(), 1, "the edits change the file");
    assert_eq!(plan.changes[0].tag_changes.len(), edits.len());
    for kind in kinds {
        let removal = app
            .preview_remove_tag_block(&[path.to_path_buf()], kind)
            .unwrap();
        let [change] = &removal.changes[..] else {
            panic!("the app does not offer to remove the {kind} block");
        };
        plan.changes[0]
            .block_changes
            .extend(change.block_changes.clone());
    }
    plan
}

/// A library with one MP3, and the state that an undo has to give.
struct Case {
    library: Library,
    path: PathBuf,
    bytes: Vec<u8>,
    tags: TagMap,
}

impl Case {
    fn new(name: &str, bytes: &[u8]) -> Self {
        Self::with(name, bytes, SettingsDto::default())
    }

    fn with(name: &str, bytes: &[u8], settings: SettingsDto) -> Self {
        let library = Library::open_with(name, settings);
        let path = library.file("track.mp3", bytes);
        let tags = tags(&path);
        Self {
            library,
            path,
            bytes: bytes.to_vec(),
            tags,
        }
    }

    /// Put the file of the case back and apply the batch.
    fn apply(&mut self, kinds: &[&str], edits: &[Edit]) -> i64 {
        put(&self.path, &self.bytes);
        let plan = removal_with(&self.library.app, &self.path, kinds, edits);
        let id = self.library.apply(&plan).id;
        for kind in kinds {
            let kind = TagBlockKind::from_storage_key(kind).unwrap();
            assert_eq!(block(&self.path, kind), None, "the batch removes the block");
        }
        let after = tags(&self.path);
        for (field, value) in edits {
            let field = TagField::from_storage_key(field);
            assert_eq!(after.get(&field).map(String::as_str), *value, "{field:?}");
        }
        id
    }

    fn undo(&mut self, id: i64) {
        let report = self.library.app.undo(id).unwrap();
        assert!(report.kept.is_empty(), "{report:?}");
    }

    fn undo_in(&mut self, id: i64, mode: UndoMode) -> Vec<String> {
        let app = &mut self.library.app;
        let report = app.undo_with_mode(id, mode, &mut |_| {}).unwrap();
        report.kept.into_iter().map(|kept| kept.field).collect()
    }

    /// The file ends with its audio and the ID3v1 tag it had, once, and shows
    /// the same values.
    #[track_caller]
    fn assert_v1_back(&self, context: &str) {
        assert_ends(
            &self.path,
            &[mpeg_audio(), self.bytes[self.bytes.len() - 128..].to_vec()].concat(),
            context,
        );
        assert_eq!(tags(&self.path), self.tags, "{context}: the fields");
    }
}

/// The last bytes of the file are `end`.
#[track_caller]
fn assert_ends(path: &Path, end: &[u8], context: &str) {
    let file = read_file(path);
    let v1 = |bytes: &[u8]| tail_v1(bytes).map(|v1| v1.escape_ascii().to_string());
    assert_eq!(v1(&file), v1(end), "{context}: the ID3v1 tag");
    assert!(
        file.ends_with(end),
        "{context}: not only the ID3v1 tag stands after the audio"
    );
}

/// The file ends with the ID3v1 tag `v1`.
#[track_caller]
fn assert_v1(path: &Path, v1: &[u8], context: &str) {
    let file = read_file(path);
    let found = tail_v1(&file).map(|v1| v1.escape_ascii().to_string());
    assert_eq!(found, Some(v1.escape_ascii().to_string()), "{context}");
}

/// Each field that the ID3v2 tag has, with a new value that ID3v1 and APE can
/// take. ID3v1 has the first seven.
const FIELDS: [(&str, &str); 12] = [
    ("title", "New title"),
    ("artist", "New artist"),
    ("album", "New album"),
    ("year", "2024"),
    ("comment", "New note"),
    ("genre", "Jazz"),
    ("track", "7"),
    ("albumartist", "New album artist"),
    ("bpm", "140"),
    ("composer", "New composer"),
    ("isrc", "GBAYE0601498"),
    ("custom:MOOD", "New mood"),
];

/// A change of each field and, for most of them, its removal. The track number
/// is half of a pair, so it is only changed.
fn single_edits() -> Vec<Vec<Edit<'static>>> {
    let set = FIELDS.iter().map(|(field, new)| vec![(*field, Some(*new))]);
    let clear = FIELDS.iter().filter(|(field, _)| *field != "track");
    let clear = clear.map(|(field, _)| vec![(*field, None)]);
    // A field that the file does not have.
    let add = [vec![("publisher", Some("New label"))]];
    set.chain(clear).chain(add).collect()
}

/// One edit of a field that ID3v1 has, one that it does not have, and one that
/// clears a field.
fn few_edits() -> [Vec<Edit<'static>>; 3] {
    [
        vec![("title", Some("New title"))],
        vec![("albumartist", Some("New album artist"))],
        vec![("genre", None), ("composer", None)],
    ]
}

// ---------------------------------------------------------------------------
// 1. The ID3v1 block has the same 128 bytes
// ---------------------------------------------------------------------------

#[test]
fn c1_the_id3v1_block_is_back_after_a_change_of_each_field() {
    for (version, edits) in [(3, few_edits().to_vec()), (4, single_edits())] {
        let bytes = mp3(&main_id3v2(version), &[&old_v1().bytes()]);
        let mut case = Case::new("each-field", &bytes);
        for edits in edits {
            let id = case.apply(&["id3v1"], &edits);
            case.undo(id);
            case.assert_v1_back(&format!("ID3v2.{version}, {edits:?}"));
        }
    }
}

#[test]
fn c1_the_id3v1_block_is_back_after_a_change_of_many_fields() {
    let bytes = mp3(&main_id3v2(4), &[&old_v1().bytes()]);
    let mut case = Case::new("many-fields", &bytes);
    let set: Vec<Edit> = FIELDS
        .iter()
        .map(|(name, new)| (*name, Some(*new)))
        .collect();
    let id = case.apply(&["id3v1"], &set);
    case.undo(id);
    case.assert_v1_back("every field changed");

    let names: Vec<String> = case.tags.keys().map(TagField::to_storage_key).collect();
    let clear: Vec<Edit> = names.iter().map(|name| (name.as_str(), None)).collect();
    let id = case.apply(&["id3v1"], &clear);
    case.undo(id);
    case.assert_v1_back("every field cleared");
}

/// What ID3v1 can hold that a rebuild from its values would lose.
#[test]
fn c1_every_kind_of_id3v1_block_is_back() {
    let spaces = V1 {
        pad: b' ',
        ..old_v1()
    };
    let spaces_then_zeros = V1 {
        title: b"Old title   ".to_vec(),
        artist: b"  Old artist ".to_vec(),
        ..old_v1()
    };
    let full = V1 {
        title: b"A title of just thirty letters".to_vec(),
        artist: b"An artist of 30 letters, too..".to_vec(),
        album: b"Album name with 30 characters!".to_vec(),
        ..old_v1()
    };
    let full_ends_with_space = V1 {
        title: b"A title that ID3v1 cuts after ".to_vec(),
        ..old_v1()
    };
    let version_1_0 = V1 {
        comment: b"A comment of exactly 30 bytes!".to_vec(),
        track: None,
        ..old_v1()
    };
    let cyrillic = V1 {
        title: cp1251("Старое название"),
        artist: cp1251("Исполнитель"),
        album: cp1251("Ёлка"),
        ..old_v1()
    };
    let after_the_end = V1 {
        title: b"Old\0rest of a longer title".to_vec(),
        ..old_v1()
    };
    let title_only = V1 {
        title: b"Old title".to_vec(),
        artist: Vec::new(),
        album: Vec::new(),
        year: Vec::new(),
        comment: Vec::new(),
        track: None,
        genre: 255,
        pad: 0,
    };
    let genre = |genre| V1 { genre, ..old_v1() };
    let kinds = [
        ("padded with spaces", spaces),
        ("spaces at the end of a value", spaces_then_zeros),
        ("values of 30 letters", full),
        ("30 letters, the last a space", full_ends_with_space),
        ("ID3v1.0 without a track", version_1_0),
        ("windows-1251", cyrillic),
        ("bytes after the end of the title", after_the_end),
        ("only a title", title_only),
        ("a genre byte with no name", genre(200)),
        ("no genre", genre(255)),
        ("the first genre", genre(0)),
    ];
    for (name, v1) in kinds {
        let code_pages: &[&str] = match name {
            "windows-1251" => &["", "windows-1251"],
            _ => &[""],
        };
        for code_page in code_pages {
            let settings = SettingsDto {
                legacy_code_page: code_page.to_string(),
                ..SettingsDto::default()
            };
            let bytes = mp3(&main_id3v2(4), &[&v1.bytes()]);
            let mut case = Case::with("each-kind", &bytes, settings);
            for edit in [("title", Some("New title")), ("bpm", Some("140"))] {
                let id = case.apply(&["id3v1"], &[edit]);
                case.undo(id);
                case.assert_v1_back(&format!("{name}, code page {code_page:?}, {edit:?}"));
            }
        }
    }
}

#[test]
fn c1_the_id3v1_block_is_back_with_the_old_name_and_images() {
    let bytes = mp3(&main_id3v2(4), &[&old_v1().bytes()]);
    let mut case = Case::new("rename", &bytes);
    let renamed = case.library.dir.join("Новое имя.mp3");
    for field in ["title", "albumartist"] {
        put(&case.path, &bytes);
        let mut plan = removal_with(
            &case.library.app,
            &case.path,
            &["id3v1"],
            &[(field, Some("New"))],
        );
        let app = &case.library.app;
        let embed = app
            .preview_cover_embed(std::slice::from_ref(&case.path), &cover())
            .unwrap();
        plan.changes[0].cover_change = embed.changes[0].cover_change.clone();
        plan.changes[0].rename_to = Some(key(&renamed));
        let id = case.library.apply(&plan).id;
        assert!(!case.path.exists());
        assert_eq!(covers(&renamed).len(), 1);
        assert!(tail_v1(&read_file(&renamed)).is_none());
        case.undo(id);
        assert!(!renamed.exists());
        assert!(covers(&case.path).is_empty());
        case.assert_v1_back(field);
    }
}

/// Each file of a batch gets its own block, and a file that had none gets none.
#[test]
fn c1_each_file_of_the_batch_gets_its_own_block() {
    let mut library = Library::open("own-block");
    let v1 = |title: &str| V1 {
        title: title.as_bytes().to_vec(),
        ..old_v1()
    };
    let ends = [
        ("a.mp3", Some(v1("Old A").bytes())),
        ("б.mp3", None),
        ("c.mp3", Some(v1("Old C").bytes())),
    ];
    let mut paths = Vec::new();
    for (name, end) in &ends {
        let end = end.clone().unwrap_or_default();
        paths.push(library.file(name, &mp3(&main_id3v2(4), &[&end])));
    }
    let edits: Vec<_> = paths
        .iter()
        .flat_map(|path| edits_of(path, &[("title", Some("New title"))]))
        .collect();
    let mut plan = library.app.preview_tag_edits(&edits).unwrap();
    let removal = library.app.preview_remove_tag_block(&paths, "id3v1");
    let removal = removal.unwrap();
    assert_eq!(removal.changes.len(), 2);
    for from in removal.changes {
        let to = plan.changes.iter_mut().find(|to| to.path == from.path);
        to.unwrap().block_changes = from.block_changes;
    }
    let id = library.apply(&plan).id;
    library.app.undo(id).unwrap();
    for (path, (name, end)) in paths.iter().zip(&ends) {
        let end = end.clone().unwrap_or_default();
        assert_ends(path, &[mpeg_audio(), end].concat(), name);
    }
}

/// The APE block that stays is in front of the ID3v1 block again.
#[test]
fn c1_the_id3v1_block_goes_back_after_an_ape_block_that_stayed() {
    let v1 = old_v1().bytes();
    let bytes = mp3(&main_id3v2(4), &[&old_ape(), &v1]);
    let mut case = Case::new("ape-stays", &bytes);
    let before = block(&case.path, TagBlockKind::Ape).unwrap();
    for (field, name) in [("title", "Title"), ("isrc", "ISRC")] {
        let id = case.apply(&["id3v1"], &[(field, Some("USRC17607840"))]);
        case.undo(id);
        let file = read_file(&case.path);
        assert_v1(&case.path, &v1, field);
        let (start, items) = ape_tag_at_end(&file).expect("the APE block is there");
        assert!(file[..start].ends_with(&mpeg_audio()), "{field}");
        assert!(items.iter().any(|item| item.key == "MOOD"), "{field}");
        // The batch changed this item of the APE block with the field, and only it.
        let after = block(&case.path, TagBlockKind::Ape).unwrap();
        let but = |content: &TagBlockContent| {
            let mut tags = content.tags.clone();
            tags.remove(&TagField::from_storage_key(field));
            (tags, content.covers.clone())
        };
        assert_eq!(but(&after), but(&before), "{name}");
        assert_eq!(tags(&case.path), case.tags, "{field}");
    }
}

/// Both older blocks in one batch: criteria 1 and 2 together.
#[test]
fn c1_c2_both_older_blocks_are_back() {
    let v1 = old_v1().bytes();
    let bytes = mp3(&main_id3v2(4), &[&old_ape(), &v1]);
    let mut case = Case::new("both", &bytes);
    let ape = block(&case.path, TagBlockKind::Ape);
    for kinds in [["id3v1", "ape"], ["ape", "id3v1"]] {
        for edits in few_edits() {
            let context = format!("{kinds:?}, {edits:?}");
            let id = case.apply(&kinds, &edits);
            case.undo(id);
            let file = read_file(&case.path);
            assert_v1(&case.path, &v1, &context);
            assert!(ape_tag_at_end(&file).is_some(), "{context}: the order");
            assert_eq!(block(&case.path, TagBlockKind::Ape), ape, "{context}");
            assert_eq!(tags(&case.path), case.tags, "{context}");
        }
    }
}

/// A cancel puts the files back in the same way: `App::apply_with` promises the
/// library as it was.
#[test]
fn a_cancelled_batch_gives_the_older_blocks_back() {
    let v1 = old_v1().bytes();
    let bytes = mp3(&main_id3v2(4), &[&old_ape(), &v1]);
    for field in ["title", "albumartist"] {
        let mut library = Library::open("cancel");
        let paths = ["1.mp3", "2.mp3", "3.mp3"].map(|name| library.file(name, &bytes));
        let first = paths[0].clone();
        let before = (tags(&first), block(&first, TagBlockKind::Ape));
        let edit = [(field, Some("New"))];
        let kinds = ["id3v1", "ape"];
        let mut plan = removal_with(&library.app, &first, &kinds, &edit);
        for path in &paths[1..] {
            let more = removal_with(&library.app, path, &kinds, &edit);
            plan.changes.extend(more.changes);
        }
        let cancel = AtomicBool::new(false);
        let mut written = false;
        let result = library.app.apply_with(
            &plan,
            &mut |_| {
                if tail_v1(&std::fs::read(&first).unwrap()).is_none() {
                    written = true;
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            &cancel,
        );
        assert!(written, "the cancel came after the first file");
        let answer = undo_harness::answer(result.unwrap_err());
        assert_eq!(code(&answer), "error.plan.cancelled");
        for path in &paths {
            assert_v1(path, &v1, &format!("{field}: {path:?}"));
            let after = (tags(path), block(path, TagBlockKind::Ape));
            assert_eq!(after, before, "{field}: {path:?}");
        }
    }
}

// ---------------------------------------------------------------------------
// 2. The APE block reads as before
// ---------------------------------------------------------------------------

#[test]
fn c2_the_ape_block_is_back_after_a_change_of_each_field() {
    let bytes = mp3(&main_id3v2(4), &[&old_ape()]);
    let mut case = Case::new("ape", &bytes);
    let before = block(&case.path, TagBlockKind::Ape).unwrap();
    assert_eq!(before.covers.len(), 2);
    assert_eq!(before.tags[&TagField::Title], "Старое название");
    let texts = |file: &[u8]| {
        let (_, items) = ape_tag_at_end(file).expect("an APE block at the end");
        let mut texts: Vec<_> = items
            .into_iter()
            .filter(|item| item.flags & APE_BINARY == 0)
            .map(|item| (item.key.to_lowercase(), item.value))
            .collect();
        texts.sort();
        texts
    };
    for edits in single_edits() {
        let id = case.apply(&["ape"], &edits);
        case.undo(id);
        let after = block(&case.path, TagBlockKind::Ape);
        assert_eq!(after.as_ref(), Some(&before), "{edits:?}");
        // The same without the app, as another program reads it.
        let file = read_file(&case.path);
        assert_eq!(texts(&file), texts(&bytes), "{edits:?}");
        assert_eq!(tags(&case.path), case.tags, "{edits:?}");
        assert!(covers(&case.path).is_empty(), "{edits:?}: the ID3v2 tag");
    }
}

/// The batch also changes the images of the ID3v2 tag: the ones of the APE block
/// are its own.
#[test]
fn c2_the_images_of_the_ape_block_are_back_after_a_change_of_images() {
    let bytes = mp3(&main_id3v2(4), &[&old_ape()]);
    let mut case = Case::new("ape-images", &bytes);
    let before = block(&case.path, TagBlockKind::Ape);
    for field in ["title", "albumartist"] {
        put(&case.path, &bytes);
        let app = &case.library.app;
        let mut plan = removal_with(app, &case.path, &["ape"], &[(field, Some("New"))]);
        let embed = app
            .preview_cover_embed(std::slice::from_ref(&case.path), &cover())
            .unwrap();
        plan.changes[0].cover_change = embed.changes[0].cover_change.clone();
        let id = case.library.apply(&plan).id;
        assert_eq!(covers(&case.path).len(), 1);
        case.undo(id);
        assert_eq!(block(&case.path, TagBlockKind::Ape), before, "{field}");
        assert_eq!(tags(&case.path), case.tags, "{field}");
    }
}

// ---------------------------------------------------------------------------
// 3. Redo, and a second undo
// ---------------------------------------------------------------------------

#[test]
fn c3_redo_works_and_a_second_undo_gives_the_same() {
    let v1 = old_v1().bytes();
    let spaces = V1 {
        pad: b' ',
        genre: 200,
        ..old_v1()
    };
    let cases: [(&str, &[&str], Vec<u8>); 4] = [
        ("ID3v1", &["id3v1"], v1.clone()),
        ("ID3v1 with spaces", &["id3v1"], spaces.bytes()),
        ("APE", &["ape"], old_ape()),
        ("both", &["id3v1", "ape"], [old_ape(), v1].concat()),
    ];
    for (name, kinds, older) in cases {
        let bytes = mp3(&main_id3v2(4), &[&older]);
        let mut case = Case::new("redo", &bytes);
        for edits in [
            vec![("title", Some("New title"))],
            vec![("genre", None)],
            vec![("albumartist", Some("New album artist"))],
            vec![("artist", Some("New artist")), ("bpm", None)],
        ] {
            let context = format!("{name}, {edits:?}");
            let id = case.apply(kinds, &edits);
            let applied = read_file(&case.path);
            case.undo(id);
            let undone = read_file(&case.path);
            assert_eq!(case.library.app.redo_count(), 1, "{context}");
            let again = case.library.app.redo_with(&mut |_| {});
            let again = again
                .unwrap_or_else(|err| panic!("{context}: the redo is refused: {err}"))
                .expect("a batch to redo");
            // The state after the batch, as the batch gave it the first time.
            for kind in kinds {
                let kind = TagBlockKind::from_storage_key(kind).unwrap();
                assert_eq!(block(&case.path, kind), None, "{context}");
            }
            let shown = tags(&case.path);
            put(&case.library.base.join("applied.mp3"), &applied);
            let first = tags(&case.library.base.join("applied.mp3"));
            assert_eq!(shown, first, "{context}: the redo");
            case.undo(again.id);
            assert!(
                read_file(&case.path) == undone,
                "{context}: the second undo gives another file"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 4. A block with no values
// ---------------------------------------------------------------------------

#[test]
fn c4_an_id3v1_block_with_no_values_is_back() {
    for pad in [0, b' '] {
        let empty = V1 {
            title: Vec::new(),
            artist: Vec::new(),
            album: Vec::new(),
            year: Vec::new(),
            comment: Vec::new(),
            track: None,
            genre: 255,
            pad,
        };
        let bytes = mp3(&main_id3v2(4), &[&empty.bytes()]);
        let mut case = Case::new("empty", &bytes);
        for edit in [
            ("title", Some("New title")),
            ("title", None),
            ("albumartist", Some("New album artist")),
        ] {
            let context = format!("padded with {pad}, {edit:?}");
            let id = case.apply(&["id3v1"], &[edit]);
            assert!(tail_v1(&read_file(&case.path)).is_none(), "{context}");
            case.undo(id);
            case.assert_v1_back(&context);
            let redo = case.library.app.redo_with(&mut |_| {});
            assert!(redo.unwrap().is_some(), "{context}");
        }
    }
}

// ---------------------------------------------------------------------------
// 5. "Undo the untouched"
// ---------------------------------------------------------------------------

/// The batch changed `field`; it was edited to `later` since. Then the ID3v1
/// block is `expected`, and the undo keeps only that field.
#[track_caller]
fn keeps_later(batch: &[Edit], field: &str, later: Option<&str>, expected: &V1) {
    for restart in [false, true] {
        let context = format!("{field} = {later:?}, restart: {restart}");
        let bytes = mp3(&main_id3v2(4), &[&old_v1().bytes()]);
        let mut case = Case::new("keep", &bytes);
        let id = case.apply(&["id3v1"], batch);
        let mut file = TagEngine::read(&case.path).unwrap();
        let name = TagField::from_storage_key(field);
        match later {
            Some(value) => file.tags.insert(name.clone(), value.to_string()),
            None => file.tags.remove(&name),
        };
        TagEngine::write(&file).unwrap();
        if restart {
            case.library.restart();
        }
        let refused = case.library.app.undo(id).unwrap_err();
        let refused = undo_harness::answer(refused);
        assert_eq!(code(&refused), "error.plan.changedSinceApplied");

        let kept = case.undo_in(id, UndoMode::KeepChanged);
        assert_eq!(kept, [field], "{context}");
        let end = [mpeg_audio(), expected.bytes()].concat();
        assert_ends(&case.path, &end, &context);
        let mut shown = case.tags.clone();
        match later {
            Some(value) => shown.insert(name, value.to_string()),
            None => shown.remove(&name),
        };
        assert_eq!(tags(&case.path), shown, "{context}");
    }
}

#[test]
fn c5_the_id3v1_block_has_the_newer_value_and_its_own_old_ones() {
    keeps_later(
        &[("title", Some("New title"))],
        "title",
        Some("Later title"),
        &V1 {
            title: b"Later title".to_vec(),
            ..old_v1()
        },
    );
    // The batch changed two fields, and one of them was edited later.
    keeps_later(
        &[("title", Some("New title")), ("artist", Some("New artist"))],
        "artist",
        Some("Later artist"),
        &V1 {
            artist: b"Later artist".to_vec(),
            ..old_v1()
        },
    );
    keeps_later(
        &[("album", Some("New album")), ("bpm", Some("140"))],
        "album",
        Some("Later album"),
        &V1 {
            album: b"Later album".to_vec(),
            ..old_v1()
        },
    );
    keeps_later(
        &[("year", Some("2024"))],
        "year",
        Some("2025"),
        &V1 {
            year: b"2025".to_vec(),
            ..old_v1()
        },
    );
    keeps_later(
        &[("comment", Some("New note"))],
        "comment",
        Some("Later note"),
        &V1 {
            comment: b"Later note".to_vec(),
            ..old_v1()
        },
    );
    // Jazz is 8 in the list of the standard.
    keeps_later(
        &[("genre", Some("Pop"))],
        "genre",
        Some("Jazz"),
        &V1 {
            genre: 8,
            ..old_v1()
        },
    );
    keeps_later(
        &[("track", Some("7"))],
        "track",
        Some("8"),
        &V1 {
            track: Some(8),
            ..old_v1()
        },
    );
}

/// ID3v1 holds the first 30 letters of a longer value.
#[test]
fn c5_a_long_newer_value_is_cut_to_the_field() {
    keeps_later(
        &[("title", Some("New title"))],
        "title",
        Some("Later title with many more than thirty letters"),
        &V1 {
            title: b"Later title with many more tha".to_vec(),
            ..old_v1()
        },
    );
}

/// The newer value is that there is none.
#[test]
fn c5_a_field_that_was_cleared_later_is_empty_in_the_block() {
    keeps_later(
        &[("title", Some("New title"))],
        "title",
        None,
        &V1 {
            title: Vec::new(),
            ..old_v1()
        },
    );
}

/// ID3v1 has no place for the newer value, so the block is the one it was.
#[test]
fn c5_a_newer_value_that_id3v1_cannot_hold_leaves_the_block_as_it_was() {
    keeps_later(&[("bpm", Some("140"))], "bpm", Some("150"), &old_v1());
    keeps_later(
        &[("title", Some("New title")), ("composer", Some("New"))],
        "composer",
        Some("Later composer"),
        &old_v1(),
    );
}

/// "Undo all, overwrite later edits" keeps nothing, so this is criterion 1.
#[test]
fn c1_an_undo_over_later_edits_gives_the_id3v1_block_back() {
    let bytes = mp3(&main_id3v2(4), &[&old_v1().bytes()]);
    let mut case = Case::new("overwrite", &bytes);
    for (field, value) in [("title", "Later title"), ("composer", "Later composer")] {
        let id = case.apply(&["id3v1"], &[(field, Some("New"))]);
        edit_outside(&case.path, TagField::from_storage_key(field), value);
        assert_eq!(case.undo_in(id, UndoMode::Overwrite), [""; 0]);
        case.assert_v1_back(field);
    }
}

// ---------------------------------------------------------------------------
// 6. The ID3v2 tag is as today
// ---------------------------------------------------------------------------

/// "Today" is what the undo of the same edit leaves in a file that never had an
/// older block: the ID3v2 tag does not depend on the other blocks.
#[test]
fn c6_the_id3v2_tag_is_the_one_of_a_file_without_an_older_block() {
    let id3v2 = |path: &Path| split_id3(&read_file(path)).unwrap().0.unwrap();
    for version in [3, 4] {
        let main = main_id3v2(version);
        let all_edits = match version {
            3 => few_edits().to_vec(),
            _ => single_edits(),
        };
        let mut without = Case::new("control", &mp3(&main, &[]));
        let mut expected = Vec::new();
        for edits in &all_edits {
            let id = without.apply(&[], edits);
            without.undo(id);
            expected.push(id3v2(&without.path));
        }
        // One library at a time.
        drop(without);
        for (kind, older) in [("id3v1", old_v1().bytes()), ("ape", old_ape())] {
            let mut case = Case::new("older", &mp3(&main, &[&older]));
            for (edits, expected) in all_edits.iter().zip(&expected) {
                let id = case.apply(&[kind], edits);
                case.undo(id);
                assert!(
                    id3v2(&case.path) == *expected,
                    "ID3v2.{version}, {kind}, {edits:?}: another ID3v2 tag"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 7. After a restart, and from the journal of an older version
// ---------------------------------------------------------------------------

#[test]
fn c7_the_older_block_is_back_after_a_restart() {
    let spaces = V1 {
        pad: b' ',
        genre: 200,
        ..old_v1()
    };
    for v1 in [old_v1().bytes(), spaces.bytes()] {
        let bytes = mp3(&main_id3v2(4), &[&old_ape(), &v1]);
        let mut case = Case::new("restart", &bytes);
        let ape = block(&case.path, TagBlockKind::Ape);
        for edits in few_edits() {
            let id = case.apply(&["id3v1", "ape"], &edits);
            case.library.restart();
            case.undo(id);
            assert_v1(&case.path, &v1, &format!("{edits:?}"));
            assert_eq!(block(&case.path, TagBlockKind::Ape), ape, "{edits:?}");
            assert_eq!(tags(&case.path), case.tags, "{edits:?}");
        }
    }
}

/// The app was killed during the batch, after the write of the file. The journal
/// has such a batch as an interrupted one, without what only the end of the write
/// knows.
#[test]
fn c7_the_older_blocks_are_back_from_an_interrupted_batch() {
    let v1 = old_v1().bytes();
    let bytes = mp3(&main_id3v2(4), &[&old_ape(), &v1]);
    let mut case = Case::new("interrupted", &bytes);
    let ape = block(&case.path, TagBlockKind::Ape);
    for edits in few_edits() {
        let id = case.apply(&["id3v1", "ape"], &edits);
        let journal = rusqlite::Connection::open(case.library.base.join("journal.sqlite"));
        journal
            .unwrap()
            .execute_batch(
                "UPDATE batches SET interrupted = 1;
                 DELETE FROM applied_values;
                 DELETE FROM applied_covers;",
            )
            .unwrap();
        case.library.restart();
        case.undo(id);
        assert_v1(&case.path, &v1, &format!("{edits:?}"));
        assert_eq!(block(&case.path, TagBlockKind::Ape), ape, "{edits:?}");
        assert_eq!(tags(&case.path), case.tags, "{edits:?}");
    }
}

/// How an older version kept the batch.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Journal {
    /// As 1.19.1 did.
    V1_19_1,
    /// Before the journal had the ID3v1 tags of its files (#1030).
    NoId3v1Tags,
    /// Before a batch could change a block (#205): in tables of its own for
    /// removals.
    BlockRemovals,
}

/// Open the library with a journal that an older version could have written: the
/// tables of 1.19.1, and of each batch only what they have room for.
fn with_older_journal(library: &mut Library, journal: Journal) {
    let path = library.base.join("older.sqlite");
    let _ = std::fs::remove_file(&path);
    let older = rusqlite::Connection::open(&path).unwrap();
    older
        .execute_batch(include_str!("fixtures/journal-1.19.1.sql"))
        .unwrap();
    let names = |sql: &str| -> Vec<String> {
        let mut found = older.prepare(sql).unwrap();
        let names = found.query_map([], |row| row.get(0)).unwrap();
        names.map(Result::unwrap).collect()
    };
    let tables =
        names("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'");
    let now = library.base.join("journal.sqlite");
    older.pragma_update(None, "foreign_keys", false).unwrap();
    older.execute("ATTACH ?1 AS now", [key(&now)]).unwrap();
    for table in tables {
        let columns = names(&format!("SELECT name FROM pragma_table_info('{table}')"));
        let columns = columns.join(", ");
        older
            .execute_batch(&format!(
                "INSERT INTO main.{table} ({columns}) SELECT {columns} FROM now.{table}"
            ))
            .unwrap();
    }
    if journal != Journal::V1_19_1 {
        older.execute_batch("DELETE FROM main.id3v1_tags").unwrap();
    }
    if journal == Journal::BlockRemovals {
        older
            .execute_batch(
                "INSERT INTO main.block_removals (id, file_change_id, kind)
                     SELECT id, file_change_id, kind FROM main.block_changes;
                 INSERT INTO main.block_removal_fields (block_removal_id, field, value)
                     SELECT block_change_id, field, value FROM main.block_change_fields
                     WHERE side = 'old';
                 INSERT INTO main.block_removal_images
                     (block_removal_id, kind, description, mime, data)
                     SELECT block_change_id, kind, description, mime, data
                     FROM main.block_change_images WHERE side = 'old';
                 DELETE FROM main.block_change_fields;
                 DELETE FROM main.block_change_images;
                 DELETE FROM main.block_changes;",
            )
            .unwrap();
    }
    let count = |table: &str| -> i64 {
        older
            .query_row(&format!("SELECT count(*) FROM main.{table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(count("batches"), 1);
    assert_eq!(count("block_changes") + count("block_removals"), 1);
    drop(older);
    library.app = App::open(library.dir.clone(), &path).unwrap();
    library.app.apply_settings(&SettingsDto::default());
}

/// The values of this ID3v1 tag are all that it holds (zero bytes after each,
/// a genre with a name), so the 128 bytes follow from them. An older version
/// did not keep more for a batch that changes no field of ID3v1.
#[test]
fn c7_the_older_block_is_back_from_the_journal_of_an_older_version() {
    let v1 = old_v1().bytes();
    for journal in [
        Journal::V1_19_1,
        Journal::NoId3v1Tags,
        Journal::BlockRemovals,
    ] {
        for (kind, older) in [("id3v1", v1.clone()), ("ape", old_ape())] {
            for edits in few_edits() {
                let context = format!("{journal:?}, {kind}, {edits:?}");
                let bytes = mp3(&main_id3v2(4), &[&older]);
                let mut case = Case::new("older-journal", &bytes);
                let ape = block(&case.path, TagBlockKind::Ape);
                let id = case.apply(&[kind], &edits);
                with_older_journal(&mut case.library, journal);
                assert_eq!(history(&case.library.app), [id], "{context}");
                case.undo(id);
                assert_eq!(tags(&case.path), case.tags, "{context}");
                if kind == "id3v1" {
                    case.assert_v1_back(&context);
                } else {
                    assert_eq!(block(&case.path, TagBlockKind::Ape), ape, "{context}");
                }
                let redo = case.library.app.redo_with(&mut |_| {});
                assert!(redo.is_ok_and(|batch| batch.is_some()), "{context}: redo");
            }
        }
    }
}

/// 1.19.1 kept the 128 bytes when the batch changed a field of ID3v1 (#1030), so
/// such a batch gives back also what the values do not say.
#[test]
fn c7_the_bytes_that_1_19_1_kept_are_back() {
    let spaces = V1 {
        title: b"A title that ID3v1 cuts after ".to_vec(),
        pad: b' ',
        genre: 200,
        ..old_v1()
    };
    let bytes = mp3(&main_id3v2(4), &[&spaces.bytes()]);
    let mut case = Case::new("older-bytes", &bytes);
    let id = case.apply(&["id3v1"], &[("title", Some("New title"))]);
    with_older_journal(&mut case.library, Journal::V1_19_1);
    case.undo(id);
    case.assert_v1_back("1.19.1");
}

// ---------------------------------------------------------------------------
// Guards: a batch that does only one of the two
// ---------------------------------------------------------------------------

/// The removal alone gave the block back before this issue.
#[test]
fn guard_the_undo_of_a_removal_alone_gives_the_block_back() {
    let v1 = old_v1().bytes();
    for (kind, older) in [("id3v1", v1), ("ape", old_ape())] {
        let bytes = mp3(&main_id3v2(4), &[&older]);
        let mut case = Case::new("removal-alone", &bytes);
        let ape = block(&case.path, TagBlockKind::Ape);
        let paths = [case.path.clone()];
        let plan = case.library.app.preview_remove_tag_block(&paths, kind);
        let id = case.library.apply(&plan.unwrap()).id;
        case.undo(id);
        assert_eq!(tags(&case.path), case.tags, "{kind}");
        assert_eq!(block(&case.path, TagBlockKind::Ape), ape, "{kind}");
        if kind == "id3v1" {
            case.assert_v1_back("the removal alone");
        }
        assert!(case.library.app.redo_with(&mut |_| {}).unwrap().is_some());
    }
}

/// "Convert" also removes the block: its values go into the ID3v2 tag.
#[test]
fn guard_the_undo_of_a_conversion_gives_the_id3v1_block_back() {
    let mut case = Case::new("convert", &mp3(&main_id3v2(4), &[&old_v1().bytes()]));
    let paths = [case.path.clone()];
    let app = &case.library.app;
    let plan = app.preview_convert_tag_block(&paths, "id3v1", "id3v2", None);
    let id = case.library.apply(&plan.unwrap()).id;
    assert!(tail_v1(&read_file(&case.path)).is_none());
    assert_eq!(tags(&case.path)[&TagField::Title], "Old title");
    case.undo(id);
    case.assert_v1_back("the conversion");
}

/// The undo of an edit adds no block to a file that had none (#1030).
#[test]
fn guard_the_undo_of_an_edit_adds_no_older_block() {
    let mut case = Case::new("no-block", &mp3(&main_id3v2(4), &[]));
    for edits in single_edits() {
        let id = case.apply(&[], &edits);
        case.undo(id);
        assert_ends(&case.path, &mpeg_audio(), &format!("{edits:?}"));
        assert_eq!(tags(&case.path), case.tags, "{edits:?}");
    }
}
