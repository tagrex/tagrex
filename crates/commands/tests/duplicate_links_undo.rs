//! #1010 through the operations a person runs: a tag holding several `WXXX`
//! frames (user-defined links) under one description keeps them over an apply,
//! and an undo, after a restart too, gives back every one.
//!
//! The tag library reads one such frame per description, so the links are read
//! from the bytes here. What a write alone does to them is covered in
//! `crates/core/tests/duplicate_links.rs`. The write revision and the code page
//! are process-wide, so the tests take turns.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use tagrex_commands::{App, CoverArtDto, PlanDto, SettingsDto, TagEditDto};
use tagrex_core::model::{Id3v2Revision, TagEngine, TagField};

static TURN: Mutex<()> = Mutex::new(());

struct Library {
    dir: PathBuf,
    app: App,
    write_v23: bool,
    _turn: MutexGuard<'static, ()>,
}

impl Library {
    fn open(name: &str) -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "tagrex-duplicate-links-undo-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::open(dir.clone(), &dir.join("journal.sqlite")).unwrap();
        let library = Self {
            dir,
            app,
            write_v23: false,
            _turn: turn,
        };
        library.set_up();
        library
    }

    fn set_up(&self) {
        self.app.apply_settings(&SettingsDto {
            legacy_code_page: "windows-1251".to_string(),
            id3_v23: self.write_v23,
            ..SettingsDto::default()
        });
    }

    fn write_v23(&mut self, v23: bool) {
        self.write_v23 = v23;
        self.set_up();
    }

    /// The same library in a new session, with only the journal on disk.
    fn restart(&mut self) {
        self.app = App::open(self.dir.clone(), &self.dir.join("journal.sqlite")).unwrap();
        self.set_up();
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        tagrex_core::model::set_legacy_code_page("");
        tagrex_core::model::set_write_id3v23(false);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// Building fixtures.

const EXTENSIONS: [&str; 4] = ["mp3", "aac", "aiff", "wav"];

fn chunk(id: &[u8; 4], body: &[u8], little: bool) -> Vec<u8> {
    let size = body.len() as u32;
    let mut out = id.to_vec();
    out.extend_from_slice(&if little {
        size.to_le_bytes()
    } else {
        size.to_be_bytes()
    });
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// A short file of the type `extension` names, with `tag` as its ID3v2 tag.
fn audio_file(extension: &str, tag: &[u8]) -> Vec<u8> {
    let repeated = |header: &[u8], length: usize| {
        let mut frame = header.to_vec();
        frame.resize(length, 0);
        frame.repeat(20)
    };
    match extension {
        "mp3" => [tag, &repeated(&[0xFF, 0xFB, 0x90, 0x00], 417)].concat(),
        "aac" => {
            let header = [0xFF, 0xF1, 0x50, 0x80, 0x0C, 0x9F, 0xFC];
            [tag, &repeated(&header, 100)].concat()
        }
        "aiff" => {
            let mut comm = vec![0, 1];
            comm.extend_from_slice(&800u32.to_be_bytes());
            comm.extend_from_slice(&[0, 8, 0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
            let body = [
                b"AIFF".to_vec(),
                chunk(b"COMM", &comm, false),
                chunk(b"SSND", &[0; 808], false),
                chunk(b"ID3 ", tag, false),
            ];
            chunk(b"FORM", &body.concat(), false)
        }
        "wav" => {
            let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0];
            let body = [
                b"WAVE".to_vec(),
                chunk(b"fmt ", &format, true),
                chunk(b"data", &[128; 800], true),
                chunk(b"id3 ", tag, true),
            ];
            chunk(b"RIFF", &body.concat(), true)
        }
        other => panic!("no fixture for .{other}"),
    }
}

fn syncsafe(n: usize) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7F,
        (n >> 14) as u8 & 0x7F,
        (n >> 7) as u8 & 0x7F,
        n as u8 & 0x7F,
    ]
}

/// An ID3v2 tag of the given minor version, `unsynchronised` as a whole, which
/// this keeps to 2.3, where the standard does it to the whole tag.
fn tag(version: u8, unsynchronised: bool, frames: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    assert!(version == 3 || !unsynchronised);
    let mut content = Vec::new();
    for (id, body) in frames {
        content.extend_from_slice(*id);
        content.extend_from_slice(&if version == 4 {
            syncsafe(body.len())
        } else {
            (body.len() as u32).to_be_bytes()
        });
        content.extend_from_slice(&[0, 0]);
        content.extend_from_slice(body);
    }
    if unsynchronised {
        let plain = std::mem::take(&mut content);
        for (i, byte) in plain.iter().enumerate() {
            content.push(*byte);
            let next = plain.get(i + 1).copied();
            if *byte == 0xFF && next.is_none_or(|next| next == 0 || next >= 0xE0) {
                content.push(0);
            }
        }
    }
    let flags = if unsynchronised { 0x80 } else { 0 };
    let mut out = vec![b'I', b'D', b'3', version, 0, flags];
    out.extend_from_slice(&syncsafe(content.len()));
    out.extend(content);
    out
}

/// A `WXXX` body, its description in UTF-16 when it is not ASCII.
fn link(description: &str, url: &str) -> Vec<u8> {
    let mut body = Vec::new();
    if description.is_ascii() {
        body.push(0);
        body.extend_from_slice(description.as_bytes());
        body.push(0);
    } else {
        body.extend([1, 0xFF, 0xFE]);
        body.extend(description.encode_utf16().flat_map(u16::to_le_bytes));
        body.extend([0, 0]);
    }
    body.extend_from_slice(url.as_bytes());
    body
}

/// "Кино" in cp1251 under a Latin-1 label, which "Fix encoding" rewrites.
const KINO: [u8; 5] = [0, 0xCA, 0xE8, 0xED, 0xEE];

/// A title, a cover and the links of [`expected`].
fn frames() -> Vec<(&'static [u8; 4], Vec<u8>)> {
    vec![
        (b"TIT2", KINO.to_vec()),
        (b"WXXX", link("", "https://example.com/empty/1")),
        (b"WXXX", link("Shop", "https://example.com/shop/1")),
        (b"WXXX", link("Магазин", "https://example.com/ru/1")),
        (b"APIC", b"\0image/png\0\x03\0\x89PNG\r\n\x1a\nold".to_vec()),
        (b"WXXX", link("", "https://example.com/empty/2")),
        (b"WXXX", link("Shop", "https://example.com/shop/2")),
        (b"WXXX", link("Shop", "https://example.com/shop/3")),
        (b"WXXX", link("Магазин", "https://example.com/ru/2")),
        (b"WXXX", link("Alone", "https://example.com/alone")),
    ]
}

/// The URLs under each description, in order.
type Links = BTreeMap<String, Vec<String>>;

fn expected() -> Links {
    [
        ("", vec!["empty/1", "empty/2"]),
        ("Shop", vec!["shop/1", "shop/2", "shop/3"]),
        ("Магазин", vec!["ru/1", "ru/2"]),
        ("Alone", vec!["alone"]),
    ]
    .into_iter()
    .map(|(description, urls)| {
        let urls = urls.iter().map(|url| format!("https://example.com/{url}"));
        (description.to_string(), urls.collect())
    })
    .collect()
}

// Reading what is in a file.

/// The ID3v2 tag of `file` and, apart from it, everything else.
fn split(file: &[u8]) -> (Option<Vec<u8>>, Vec<u8>) {
    let little = file.starts_with(b"RIFF");
    if !little && !file.starts_with(b"FORM") {
        if !file.starts_with(b"ID3") {
            return (None, file.to_vec());
        }
        let size = file[6..10]
            .iter()
            .fold(0, |size, byte| size << 7 | usize::from(*byte));
        let (tag, audio) = file.split_at(10 + size);
        return (Some(tag.to_vec()), audio.to_vec());
    }
    let (mut tag, mut rest) = (None, Vec::new());
    let mut pos = 12;
    while pos + 8 <= file.len() {
        let size: [u8; 4] = file[pos + 4..pos + 8].try_into().unwrap();
        let size = if little {
            u32::from_le_bytes(size)
        } else {
            u32::from_be_bytes(size)
        } as usize;
        let body = &file[pos + 8..pos + 8 + size];
        if file[pos..pos + 4].eq_ignore_ascii_case(b"ID3 ") {
            assert!(tag.replace(body.to_vec()).is_none(), "two ID3v2 chunks");
        } else {
            rest.extend_from_slice(&file[pos..pos + 4]);
            rest.extend_from_slice(body);
        }
        pos += 8 + size + size % 2;
    }
    (tag, rest)
}

fn audio_at(path: &Path) -> Vec<u8> {
    split(&std::fs::read(path).unwrap()).1
}

fn resynchronise(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut after_ff = false;
    for byte in data {
        if !(after_ff && *byte == 0) {
            out.push(*byte);
        }
        after_ff = *byte == 0xFF;
    }
    out
}

/// The links in the ID3v2 tag at `path`, none when it has no such tag.
fn links_at(path: &Path) -> Links {
    let mut links = Links::new();
    // An undo can leave an ID3v2 chunk with nothing in it, which is no tag.
    let tag = split(&std::fs::read(path).unwrap()).0.unwrap_or_default();
    if tag.is_empty() {
        return links;
    }
    let (version, flags) = (tag[3], tag[5]);
    assert_eq!(flags & 0x7F, 0, "nothing here has an extended header");
    let mut content = tag[10..].to_vec();
    if version == 3 && flags & 0x80 != 0 {
        content = resynchronise(&content);
    }
    let mut pos = 0;
    while pos < content.len() && content[pos] != 0 {
        let size = content[pos + 4..pos + 8].iter().fold(0, |size, byte| {
            size << if version == 4 { 7 } else { 8 } | usize::from(*byte)
        });
        let body = &content[pos + 10..pos + 10 + size];
        if &content[pos..pos + 4] == b"WXXX" {
            assert_eq!(content[pos + 9], 0, "the fixture has no frame flags");
            let body = if version == 4 && flags & 0x80 != 0 {
                resynchronise(body)
            } else {
                body.to_vec()
            };
            let (description, url) = parse_link(&body);
            links.entry(description).or_default().push(url);
        }
        pos += 10 + size;
    }
    links
}

fn parse_link(body: &[u8]) -> (String, String) {
    let (description, url) = match body {
        [0, text @ ..] => {
            let end = text.iter().position(|byte| *byte == 0).unwrap();
            let description = text[..end].iter().copied().map(char::from).collect();
            (description, &text[end + 1..])
        }
        [1, 0xFF, 0xFE, text @ ..] => {
            let units: Vec<u16> = text
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| u16::from_le_bytes(*unit))
                .take_while(|unit| *unit != 0)
                .collect();
            let description = String::from_utf16(&units).unwrap();
            (description, &text[units.len() * 2 + 2..])
        }
        [1, 0xFE, 0xFF, text @ ..] => {
            let units: Vec<u16> = text
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| u16::from_be_bytes(*unit))
                .take_while(|unit| *unit != 0)
                .collect();
            let description = String::from_utf16(&units).unwrap();
            (description, &text[units.len() * 2 + 2..])
        }
        [2, text @ ..] => {
            let units: Vec<u16> = text
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| u16::from_be_bytes(*unit))
                .take_while(|unit| *unit != 0)
                .collect();
            let description = String::from_utf16(&units).unwrap();
            (description, &text[units.len() * 2 + 2..])
        }
        [3, text @ ..] => {
            let end = text.iter().position(|byte| *byte == 0).unwrap();
            let description = String::from_utf8(text[..end].to_vec()).unwrap();
            (description, &text[end + 1..])
        }
        other => panic!("no link: {other:02X?}"),
    };
    (description, url.iter().copied().map(char::from).collect())
}

fn title(path: &Path) -> Option<String> {
    TagEngine::read(path)
        .unwrap()
        .tags
        .get(&TagField::Title)
        .cloned()
}

// Operations.

fn retitle(app: &App, path: &Path, title: &str) -> PlanDto {
    app.preview_tag_edits(&[TagEditDto {
        path: path.to_string_lossy().into_owned(),
        field: TagField::Title.to_storage_key(),
        value: Some(title.to_string()),
    }])
    .unwrap()
}

/// What an operation leaves of the ID3v2 tag.
#[derive(Debug, Clone, Copy, PartialEq)]
enum After {
    Kept,
    Removed,
}

/// Apply what `preview` plans to one file of each type, revision and setting,
/// and undo it, half of the time in a new session. The links are all there when
/// the tag is kept, gone with it when it is not, and back after the undo; the
/// edit that follows neither loses nor adds any.
fn apply_and_undo(
    name: &str,
    extensions: &[&str],
    after: After,
    preview: impl Fn(&App, &Path) -> PlanDto,
) {
    let mut library = Library::open(name);
    for extension in extensions {
        for (version, unsynchronised) in [(3, false), (3, true), (4, false)] {
            for write_v23 in [false, true] {
                let label = format!(
                    "{extension}, 2.{version}, unsynchronised: {unsynchronised}, \
                     writing 2.3: {write_v23}"
                );
                library.write_v23(write_v23);
                let path = library.file(
                    &format!("track.{extension}"),
                    &audio_file(extension, &tag(version, unsynchronised, &frames())),
                );
                assert_eq!(links_at(&path), expected(), "{label}: the fixture is off");
                let audio = audio_at(&path);

                let plan = preview(&library.app, &path);
                assert_eq!(plan.changes.len(), 1, "{label}: nothing planned");
                let batch = library.app.apply(&plan).unwrap();
                match after {
                    After::Kept => {
                        assert_eq!(links_at(&path), expected(), "{label}: applied");
                        assert!(audio_at(&path) == audio, "{label}: the audio changed");
                    }
                    After::Removed => {
                        assert_eq!(links_at(&path), Links::new(), "{label}: applied");
                    }
                }

                if write_v23 {
                    library.restart();
                }
                library.app.undo(batch.id).unwrap();
                assert_eq!(links_at(&path), expected(), "{label}: undone");
                assert_eq!(title(&path).as_deref(), Some("Кино"), "{label}: undone");
                assert_eq!(
                    TagEngine::id3v2_revision(&path).unwrap(),
                    Some(if version == 3 {
                        Id3v2Revision::V3
                    } else {
                        Id3v2Revision::V4
                    }),
                    "{label}: undone"
                );
                assert_eq!(
                    TagEngine::read_covers(&path).unwrap().len(),
                    1,
                    "{label}: undone"
                );
                assert!(audio_at(&path) == audio, "{label}: the audio changed");

                let next = retitle(&library.app, &path, "Next");
                library.app.apply(&next).unwrap();
                assert_eq!(
                    links_at(&path),
                    expected(),
                    "{label}: edited after the undo"
                );
            }
        }
    }
}

#[test]
fn undo_of_an_edit_gives_back_every_link() {
    apply_and_undo("edit", &EXTENSIONS, After::Kept, |app, path| {
        retitle(app, path, "New")
    });
}

#[test]
fn undo_of_cleared_tags_gives_back_every_link() {
    apply_and_undo("clear", &EXTENSIONS, After::Kept, |app, path| {
        app.preview_clear_tags(&[path.to_path_buf()]).unwrap()
    });
}

#[test]
fn undo_of_a_new_cover_gives_back_every_link() {
    let cover = CoverArtDto {
        mime: "image/png".to_string(),
        // The eight bytes a PNG starts with.
        data_base64: "iVBORw0KGgo=".to_string(),
        kind: "front".to_string(),
        description: String::new(),
    };
    apply_and_undo("cover", &EXTENSIONS, After::Kept, |app, path| {
        app.preview_cover_embed(&[path.to_path_buf()], &cover)
            .unwrap()
    });
}

#[test]
fn undo_of_a_removed_cover_gives_back_every_link() {
    apply_and_undo("no-cover", &EXTENSIONS, After::Kept, |app, path| {
        app.preview_cover_remove(&[path.to_path_buf()]).unwrap()
    });
}

#[test]
fn undo_of_a_revision_change_gives_back_every_link() {
    apply_and_undo("revision", &EXTENSIONS, After::Kept, |app, path| {
        let to = match TagEngine::id3v2_revision(path).unwrap() {
            Some(Id3v2Revision::V3) => "id3v24",
            _ => "id3v23",
        };
        app.preview_convert_tag_block(&[path.to_path_buf()], "id3v2", "id3v2", Some(to))
            .unwrap()
    });
}

#[test]
fn undo_of_fixed_encoding_gives_back_every_link() {
    apply_and_undo("encoding", &EXTENSIONS, After::Kept, |app, path| {
        app.preview_fix_encoding(&[path.to_path_buf()]).unwrap()
    });
}

#[test]
fn undo_of_a_removed_tag_gives_back_every_link() {
    apply_and_undo("remove", &EXTENSIONS, After::Removed, |app, path| {
        app.preview_remove_tag_block(&[path.to_path_buf()], "id3v2")
            .unwrap()
    });
}

/// A conversion into another kind of tag drops the ID3v2 one as well.
#[test]
fn undo_of_a_conversion_away_from_id3v2_gives_back_every_link() {
    apply_and_undo("convert", &["mp3"], After::Removed, |app, path| {
        app.preview_convert_tag_block(&[path.to_path_buf()], "id3v2", "ape", None)
            .unwrap()
    });
}

/// Criterion 6 through the app: a tag removed in one batch, and a new one made
/// by the next. The links come back when the removal is undone, not before.
#[test]
fn links_of_a_removed_tag_come_back_with_its_undo_alone() {
    let mut library = Library::open("remove-then-edit");
    for extension in EXTENSIONS {
        let path = library.file(
            &format!("track.{extension}"),
            &audio_file(extension, &tag(4, false, &frames())),
        );
        let plan = library
            .app
            .preview_remove_tag_block(std::slice::from_ref(&path), "id3v2")
            .unwrap();
        let removal = library.app.apply(&plan).unwrap();
        let plan = retitle(&library.app, &path, "New");
        let edit = library.app.apply(&plan).unwrap();
        assert_eq!(title(&path).as_deref(), Some("New"), "{extension}");
        assert_eq!(links_at(&path), Links::new(), "{extension}: edited");

        library.app.undo(edit.id).unwrap();
        assert_eq!(links_at(&path), Links::new(), "{extension}: edit undone");
        library.app.undo(removal.id).unwrap();
        assert_eq!(links_at(&path), expected(), "{extension}: removal undone");
    }
}

/// A batch of three files cancelled once the first is written is rolled back, and "the library is
/// left as it was" (#441) goes for the links too.
#[test]
fn a_cancelled_batch_leaves_every_link() {
    let mut library = Library::open("cancel");
    for remove in [false, true] {
        for extension in EXTENSIONS {
            let label = format!("{extension}, removing: {remove}");
            let bytes = audio_file(extension, &tag(3, false, &frames()));
            let paths: Vec<PathBuf> = (1..=3)
                .map(|n| library.file(&format!("{n}.{extension}"), &bytes))
                .collect();
            let plan = if remove {
                library
                    .app
                    .preview_remove_tag_block(&paths, "id3v2")
                    .unwrap()
            } else {
                let edits: Vec<TagEditDto> = paths
                    .iter()
                    .map(|path| TagEditDto {
                        path: path.to_string_lossy().into_owned(),
                        field: TagField::Title.to_storage_key(),
                        value: Some("New".to_string()),
                    })
                    .collect();
                library.app.preview_tag_edits(&edits).unwrap()
            };
            assert_eq!(plan.changes.len(), 3, "{label}");

            let cancel = AtomicBool::new(false);
            let outcome = library.app.apply_with(
                &plan,
                &mut |_| {
                    let written = paths
                        .iter()
                        .any(|path| std::fs::read(path).unwrap() != bytes);
                    if written {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
                &cancel,
            );
            assert!(outcome.is_err(), "{label}: the cancel came too late");
            assert!(cancel.load(Ordering::Relaxed), "{label}: {outcome:?}");
            for path in &paths {
                assert_eq!(links_at(path), expected(), "{label}");
                assert_eq!(title(path).as_deref(), Some("Кино"), "{label}");
            }
        }
    }
}
