//! #1034: lyrics are one portable field, `LYRICS`, read from and written to
//! the standard place of every format.
//!
//! Each test holds one acceptance criterion of the issue (1 to 5, 7 and 8;
//! criterion 6, the undo, is in `crates/commands/tests/lyrics_undo.rs`). The
//! expected values come from the issue, from #264 (the `USLT` frame keeps its
//! language and description, a new frame gets `XXX`, the language the writer
//! uses today), from #698 (Latin-1 text in a chosen code page) and from the
//! format standards named in `lyrics_fixture`. Every file is built from bytes,
//! and what a write leaves is read back from the bytes by the rules of the
//! format, not by the app.
//!
//! The ID3v2 write revision and the legacy code page are process-wide, so the
//! tests take turns.

mod lyrics_fixture;
mod mka_fixture;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use lyrics_fixture::*;
use tagrex_core::model::{set_legacy_code_page, set_write_id3v23, TagEngine, TagField};

// ---------------------------------------------------------------------------
// Shared state and scratch files
// ---------------------------------------------------------------------------

static TURN: Mutex<()> = Mutex::new(());

/// Holds the app-wide preferences for one test, and puts them back at its end.
struct Preferences(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Preferences {
    fn take() -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        set_write_id3v23(false);
        set_legacy_code_page("");
        Self(turn)
    }
}

impl Drop for Preferences {
    fn drop(&mut self) {
        set_write_id3v23(false);
        set_legacy_code_page("");
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A fixture on disk, removed when the case is done with it.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, kind: Kind, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "tagrex-lyrics-field-{}-{}-{name}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            kind.extension()
        ));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.0).unwrap()
    }
}

impl std::ops::Deref for TempFile {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

/// Run one case of a test and keep its failure, so one failing case does not
/// hide the next.
fn run_case(failed: &mut Vec<String>, case: impl FnOnce()) {
    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(case)) {
        let why = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        failed.push(why);
    }
}

fn assert_no_failures(failed: Vec<String>) {
    assert!(
        failed.is_empty(),
        "{} cases failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

// ---------------------------------------------------------------------------
// Reading and writing through the app
// ---------------------------------------------------------------------------

/// The portable lyrics field of #1034.
fn lyrics() -> TagField {
    TagField::Custom("LYRICS".to_string())
}

fn custom(name: &str) -> TagField {
    TagField::Custom(name.to_string())
}

fn tags_of(path: &Path, at: &str) -> BTreeMap<TagField, String> {
    TagEngine::read(path)
        .unwrap_or_else(|err| panic!("{at}: {} does not read: {err}", path.display()))
        .tags
}

/// Read `path`, change what `change` changes, and write the whole map back,
/// the way an edit in the table does.
fn edit(path: &Path, at: &str, change: impl FnOnce(&mut BTreeMap<TagField, String>)) {
    let mut file = TagEngine::read(path)
        .unwrap_or_else(|err| panic!("{at}: {} does not read: {err}", path.display()));
    change(&mut file.tags);
    TagEngine::write(&file).unwrap_or_else(|err| panic!("{at}: the write failed: {err}"));
}

fn set_lyrics(path: &Path, at: &str, text: &str) {
    edit(path, at, |tags| {
        tags.insert(lyrics(), text.to_string());
    });
}

fn clear_lyrics(path: &Path, at: &str) {
    edit(path, at, |tags| {
        tags.remove(&lyrics());
    });
}

fn retitle(path: &Path, at: &str) {
    edit(path, at, |tags| {
        tags.insert(TagField::Title, "A new title".to_string());
    });
}

/// The format-specific names lyrics showed under before #1034.
const OLD_NAMES: [&str; 3] = ["USLT", "\u{a9}lyr", "Lyrics"];

/// The text of a lyrics sample with `\n`, an empty line and non-ASCII text.
const SAMPLE: &str = "First line\nSecond line\n\nAfter an empty line, Привет 日本語";

/// The texts criterion 3 names: `\n` and `\r\n` line breaks and empty lines,
/// at the start, in the middle and at the end, and a long text.
fn round_trip_samples() -> Vec<(&'static str, String)> {
    let long: String = (1..=300)
        .map(|n| format!("Line {n} of a long song, строка {n}\n"))
        .collect();
    vec![
        (
            "LF with an empty line",
            "First line\nSecond line\n\nAfter an empty line".to_string(),
        ),
        (
            "CRLF with an empty line and a final break",
            "First line\r\nSecond line\r\n\r\nAfter an empty line\r\n".to_string(),
        ),
        (
            "leading and trailing empty lines, non-ASCII",
            "\nКуплет первый\n日本語の歌詞\n\n".to_string(),
        ),
        ("a long text", long),
    ]
}

// ---------------------------------------------------------------------------
// Criterion 1: unsynchronised lyrics read as `LYRICS` in every format, and no
// longer as `USLT`, `©lyr` or `Lyrics`
// ---------------------------------------------------------------------------

/// The read of a file of `kind` with `SAMPLE` in its standard lyrics place.
fn c1_case(kind: Kind, bytes: &[u8], expected: &str, at: &str) {
    let path = TempFile::new("c1", kind, bytes);
    let tags = tags_of(&path, at);
    assert_eq!(
        tags.get(&lyrics()).map(String::as_str),
        Some(expected),
        "{at}: the lyrics do not show as LYRICS: {tags:?}"
    );
    for old in OLD_NAMES {
        assert_eq!(
            tags.get(&custom(old)),
            None,
            "{at}: the lyrics still show as {old}"
        );
    }
    let holders: Vec<&TagField> = tags
        .iter()
        .filter(|(_, value)| value.as_str() == expected)
        .map(|(field, _)| field)
        .collect();
    assert_eq!(
        holders,
        vec![&lyrics()],
        "{at}: the lyrics show under more than one field"
    );
}

#[test]
fn c1_id3v2_uslt_reads_as_lyrics() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        for version in [3, 4] {
            let at = format!("{kind:?}, ID3v2.{version}");
            let tag = id3_tag(
                version,
                &[
                    id3_frame(version, b"TIT2", &text_utf16("Seed Title")),
                    id3_frame(version, b"USLT", &uslt_utf16(b"eng", "", SAMPLE)),
                ],
            );
            let bytes = id3_file(kind, &tag);
            run_case(&mut failed, || c1_case(kind, &bytes, SAMPLE, &at));
        }
    }
    assert_no_failures(failed);
}

/// #698 reads ISO-8859-1 text in the chosen code page, and a `USLT` frame is
/// text with an encoding byte like the others: cp1251 lyrics read as
/// Cyrillic under `LYRICS`.
#[test]
fn c1_cp1251_lyrics_read_as_cyrillic_lyrics_in_the_chosen_code_page() {
    let _turn = Preferences::take();
    set_legacy_code_page("windows-1251");
    let text = "Группа крови\nна рукаве";
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        let at = format!("{kind:?}, cp1251");
        let tag = id3_tag(
            3,
            &[
                id3_frame(3, b"TIT2", &text_utf16("Seed Title")),
                id3_frame(3, b"USLT", &uslt_latin1_raw(b"rus", "", &cp1251(text))),
            ],
        );
        let bytes = id3_file(kind, &tag);
        run_case(&mut failed, || c1_case(kind, &bytes, text, &at));
    }
    assert_no_failures(failed);
}

#[test]
fn c1_vorbis_lyrics_read_as_lyrics() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in [Kind::Flac, Kind::Ogg, Kind::Opus] {
        let bytes = file_with_lyrics(kind, Some(SAMPLE), &[]);
        run_case(&mut failed, || {
            c1_case(kind, &bytes, SAMPLE, &format!("{kind:?}"))
        });
    }
    assert_no_failures(failed);
}

#[test]
fn c1_mp4_lyr_atom_reads_as_lyrics() {
    let _turn = Preferences::take();
    let bytes = file_with_lyrics(Kind::M4a, Some(SAMPLE), &[]);
    c1_case(Kind::M4a, &bytes, SAMPLE, "M4a");
}

#[test]
fn c1_ape_lyrics_item_reads_as_lyrics() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in [Kind::WavPack, Kind::Ape, Kind::Mpc] {
        let bytes = file_with_lyrics(kind, Some(SAMPLE), &[]);
        run_case(&mut failed, || {
            c1_case(kind, &bytes, SAMPLE, &format!("{kind:?}"))
        });
    }
    assert_no_failures(failed);
}

#[test]
fn c1_matroska_lyrics_tag_reads_as_lyrics() {
    let _turn = Preferences::take();
    let bytes = file_with_lyrics(Kind::Mka, Some(SAMPLE), &[]);
    c1_case(Kind::Mka, &bytes, SAMPLE, "Mka");
}

/// A file with no lyrics shows no `LYRICS` field and no empty one.
#[test]
fn c1_a_file_without_lyrics_has_no_lyrics_field() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in ALL {
        let at = format!("{kind:?}");
        run_case(&mut failed, || {
            let path = TempFile::new("c1-none", kind, &file_with_lyrics(kind, None, &[]));
            let tags = tags_of(&path, &at);
            assert_eq!(tags.get(&lyrics()), None, "{at}: {tags:?}");
        });
    }
    assert_no_failures(failed);
}

// ---------------------------------------------------------------------------
// Criterion 2: a write of `LYRICS` lands in each format's standard place, and
// another tagger reads it back as lyrics
// ---------------------------------------------------------------------------

/// What the tag library reads as the lyrics of the file, in the tag type the
/// family keeps its tags in: another tagger's view.
fn backend_lyrics(kind: Kind, path: &Path) -> Option<String> {
    use lofty::file::TaggedFileExt;
    use lofty::tag::{ItemKey, TagType};

    let tag_type = match kind.family() {
        Family::Id3v2 => TagType::Id3v2,
        Family::Vorbis => TagType::VorbisComments,
        Family::Mp4 => TagType::Mp4Ilst,
        Family::Ape => TagType::Ape,
        Family::Matroska => return None,
    };
    let file = lofty::read_from_path(path).ok()?;
    let tag = file.tag(tag_type)?;
    tag.get_string(ItemKey::Lyrics)
        .or_else(|| tag.get_string(ItemKey::UnsyncLyrics))
        .map(str::to_string)
}

/// Whether `name` is the standard lyrics name of the family.
fn is_standard_name(family: Family, name: &str) -> bool {
    match family {
        Family::Id3v2 => name == "USLT",
        Family::Vorbis | Family::Matroska => name.eq_ignore_ascii_case("LYRICS"),
        Family::Mp4 => name == "\u{a9}lyr",
        Family::Ape => name.eq_ignore_ascii_case("Lyrics"),
    }
}

fn c2_case(kind: Kind, at: &str) {
    let path = TempFile::new("c2", kind, &file_with_lyrics(kind, None, &[]));
    set_lyrics(&path, at, SAMPLE);
    let bytes = path.bytes();

    assert_eq!(
        standard_lyrics(kind, &bytes),
        vec![SAMPLE.to_string()],
        "{at}: the lyrics are not in the standard place, once"
    );
    let elsewhere: Vec<(String, String)> = items_named_like(kind, &bytes, "LYRIC")
        .into_iter()
        .filter(|(name, _)| !is_standard_name(kind.family(), name))
        .collect();
    assert!(
        elsewhere.is_empty(),
        "{at}: the lyrics went to a non-standard place too: {elsewhere:?}"
    );
    if kind != Kind::Mka {
        assert_eq!(
            backend_lyrics(kind, &path).as_deref(),
            Some(SAMPLE),
            "{at}: another tagger does not read them as lyrics"
        );
    }
    let tags = tags_of(&path, at);
    assert_eq!(
        tags.get(&lyrics()).map(String::as_str),
        Some(SAMPLE),
        "{at}: {tags:?}"
    );
}

#[test]
fn c2_a_lyrics_write_goes_to_uslt_in_id3v2() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        for v23 in [false, true] {
            set_write_id3v23(v23);
            let at = format!("{kind:?}, writing 2.3: {v23}");
            run_case(&mut failed, || c2_case(kind, &at));
        }
    }
    assert_no_failures(failed);
}

#[test]
fn c2_a_lyrics_write_goes_to_the_lyrics_comment_in_vorbis() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in [Kind::Flac, Kind::Ogg, Kind::Opus] {
        run_case(&mut failed, || c2_case(kind, &format!("{kind:?}")));
    }
    assert_no_failures(failed);
}

#[test]
fn c2_a_lyrics_write_goes_to_the_lyr_atom_in_mp4() {
    let _turn = Preferences::take();
    c2_case(Kind::M4a, "M4a");
}

#[test]
fn c2_a_lyrics_write_goes_to_the_lyrics_item_in_ape() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in [Kind::WavPack, Kind::Ape, Kind::Mpc] {
        run_case(&mut failed, || c2_case(kind, &format!("{kind:?}")));
    }
    assert_no_failures(failed);
}

#[test]
fn c2_a_lyrics_write_goes_to_the_lyrics_tag_in_matroska() {
    let _turn = Preferences::take();
    c2_case(Kind::Mka, "Mka");
}

// ---------------------------------------------------------------------------
// Criterion 3: the text round-trips exactly, line breaks and empty lines
// included
// ---------------------------------------------------------------------------

/// Each sample written to a file without lyrics, and then over lyrics the
/// file already has, reads back as written, in the app and in the file.
fn c3_cases(kinds: &[Kind]) {
    let mut failed = Vec::new();
    for kind in kinds {
        let kind = *kind;
        for (name, text) in round_trip_samples() {
            for seeded in [false, true] {
                let at = format!("{kind:?}, {name}, over existing lyrics: {seeded}");
                let seed = seeded.then_some("Old lyrics\nto replace");
                let bytes = file_with_lyrics(kind, seed, &[]);
                run_case(&mut failed, || {
                    let path = TempFile::new("c3", kind, &bytes);
                    set_lyrics(&path, &at, &text);
                    let tags = tags_of(&path, &at);
                    assert!(
                        tags.get(&lyrics()) == Some(&text),
                        "{at}: the app reads back {:?}",
                        tags.get(&lyrics())
                    );
                    let in_file = standard_lyrics(kind, &path.bytes());
                    assert!(
                        in_file == vec![text.clone()],
                        "{at}: the file holds {in_file:?}"
                    );
                });
            }
        }
    }
    assert_no_failures(failed);
}

#[test]
fn c3_line_breaks_round_trip_exactly_in_id3v2() {
    let _turn = Preferences::take();
    c3_cases(&ID3V2_KINDS);
}

#[test]
fn c3_line_breaks_round_trip_exactly_in_vorbis() {
    let _turn = Preferences::take();
    c3_cases(&[Kind::Flac, Kind::Ogg, Kind::Opus]);
}

#[test]
fn c3_line_breaks_round_trip_exactly_in_mp4() {
    let _turn = Preferences::take();
    c3_cases(&[Kind::M4a]);
}

#[test]
fn c3_line_breaks_round_trip_exactly_in_ape() {
    let _turn = Preferences::take();
    c3_cases(&[Kind::WavPack, Kind::Ape, Kind::Mpc]);
}

#[test]
fn c3_line_breaks_round_trip_exactly_in_matroska() {
    let _turn = Preferences::take();
    c3_cases(&[Kind::Mka]);
}

// ---------------------------------------------------------------------------
// Criterion 4: ID3v2 `USLT` language and description
// ---------------------------------------------------------------------------

fn uslt(language: &str, description: &str, text: &str) -> Uslt {
    Uslt {
        language: language.to_string(),
        description: description.to_string(),
        text: text.to_string(),
    }
}

fn sorted(mut frames: Vec<Uslt>) -> Vec<Uslt> {
    frames.sort();
    frames
}

/// An ID3v2 file of `kind` with a title and the `USLT` frames given as
/// (language, description, text), in UTF-16.
fn id3_with_uslt(kind: Kind, version: u8, frames: &[(&[u8; 3], &str, &str)]) -> Vec<u8> {
    let mut list = vec![id3_frame(version, b"TIT2", &text_utf16("Seed Title"))];
    for (language, description, text) in frames {
        list.push(id3_frame(
            version,
            b"USLT",
            &uslt_utf16(language, description, text),
        ));
    }
    id3_file(kind, &id3_tag(version, &list))
}

/// An edit of the lyrics goes into the file's own `USLT` frame and keeps its
/// language and its description (#264).
#[test]
fn c4_an_edit_keeps_the_language_and_description_of_the_files_uslt() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        for version in [3, 4] {
            let at = format!("{kind:?}, ID3v2.{version}");
            let bytes = id3_with_uslt(kind, version, &[(b"deu", "Strophe", "Alte Zeile")]);
            run_case(&mut failed, || {
                let path = TempFile::new("c4-edit", kind, &bytes);
                assert_eq!(
                    tags_of(&path, &at).get(&lyrics()).map(String::as_str),
                    Some("Alte Zeile"),
                    "{at}: the lyrics do not read as LYRICS"
                );
                set_lyrics(&path, &at, "Neue Zeile\nZweite Zeile");
                assert_eq!(
                    uslt_frames(&path.bytes(), as_latin1),
                    vec![uslt("deu", "Strophe", "Neue Zeile\nZweite Zeile")],
                    "{at}"
                );
            });
        }
    }
    assert_no_failures(failed);
}

/// A file with no `USLT` gets one under the language the writer uses today
/// for a frame the file did not have: `XXX`, with no description (#264).
#[test]
fn c4_a_new_uslt_gets_the_language_the_writer_uses_today() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        for v23 in [false, true] {
            set_write_id3v23(v23);
            let at = format!("{kind:?}, writing 2.3: {v23}");
            run_case(&mut failed, || {
                let path = TempFile::new("c4-new", kind, &id3_with_uslt(kind, 4, &[]));
                set_lyrics(&path, &at, "New lyrics");
                assert_eq!(
                    uslt_frames(&path.bytes(), as_latin1),
                    vec![uslt("XXX", "", "New lyrics")],
                    "{at}"
                );
            });
        }
    }
    assert_no_failures(failed);
}

/// The two frames of [`c4_two_languages`] and the one `LYRICS` shows. The
/// issue does not say which of two languages the field shows, so the test
/// takes the one the read shows, after checking it is one of the two.
fn shown_and_other(path: &Path, at: &str) -> (Uslt, Uslt) {
    let frames = uslt_frames(&std::fs::read(path).unwrap(), as_latin1);
    assert_eq!(frames.len(), 2, "{at}: the fixture is off");
    let shown = tags_of(path, at)
        .get(&lyrics())
        .cloned()
        .unwrap_or_else(|| panic!("{at}: LYRICS does not show either of the two frames"));
    let index = frames
        .iter()
        .position(|frame| frame.text == shown)
        .unwrap_or_else(|| panic!("{at}: LYRICS shows {shown:?}, which no frame holds"));
    let other = frames[1 - index].clone();
    (frames[index].clone(), other)
}

fn c4_two_languages(kind: Kind, version: u8) -> Vec<u8> {
    id3_with_uslt(
        kind,
        version,
        &[
            (b"eng", "", "English line"),
            (b"deu", "Übersetzung", "Deutsche Zeile"),
        ],
    )
}

/// An edit changes only the frame the field shows; the frame in the other
/// language stays as it was.
#[test]
fn c4_uslt_frames_in_other_languages_stay_as_they_are() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        for version in [3, 4] {
            let at = format!("{kind:?}, ID3v2.{version}");
            let bytes = c4_two_languages(kind, version);
            run_case(&mut failed, || {
                let path = TempFile::new("c4-languages", kind, &bytes);
                let (shown, other) = shown_and_other(&path, &at);
                set_lyrics(&path, &at, "Edited line");
                let edited = Uslt {
                    text: "Edited line".to_string(),
                    ..shown
                };
                assert_eq!(
                    sorted(uslt_frames(&path.bytes(), as_latin1)),
                    sorted(vec![edited, other]),
                    "{at}"
                );
            });
        }
    }
    assert_no_failures(failed);
}

/// A clear removes the frame the field shows and nothing else: the frame in
/// the other language stays, and a file with one frame has none after it.
#[test]
fn c4_a_clear_removes_only_the_frame_the_field_shows() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        for version in [3, 4] {
            let at = format!("{kind:?}, ID3v2.{version}, two languages");
            let bytes = c4_two_languages(kind, version);
            run_case(&mut failed, || {
                let path = TempFile::new("c4-clear-two", kind, &bytes);
                let (_, other) = shown_and_other(&path, &at);
                clear_lyrics(&path, &at);
                assert_eq!(uslt_frames(&path.bytes(), as_latin1), vec![other], "{at}");
            });

            let at = format!("{kind:?}, ID3v2.{version}, one frame");
            let bytes = id3_with_uslt(kind, version, &[(b"deu", "Strophe", "Alte Zeile")]);
            run_case(&mut failed, || {
                let path = TempFile::new("c4-clear-one", kind, &bytes);
                assert!(
                    tags_of(&path, &at).contains_key(&lyrics()),
                    "{at}: the lyrics do not read as LYRICS"
                );
                clear_lyrics(&path, &at);
                let bytes = path.bytes();
                assert_eq!(uslt_frames(&bytes, as_latin1), vec![], "{at}");
                assert_eq!(
                    items_named_like(kind, &bytes, "LYRIC"),
                    vec![],
                    "{at}: lyrics left somewhere else"
                );
                assert_eq!(tags_of(&path, &at).get(&lyrics()), None, "{at}");
            });
        }
    }
    assert_no_failures(failed);
}

// ---------------------------------------------------------------------------
// Criterion 5: `SYLT` and a Lyrics3 block stay untouched by every write
// ---------------------------------------------------------------------------

/// The writes criterion 5 means by "every write": a change, an addition and
/// a clear of the lyrics, and a write that does not touch them.
#[derive(Debug, Clone, Copy)]
enum Write {
    ChangeLyrics,
    AddLyrics,
    ClearLyrics,
    Unrelated,
}

const WRITES: [Write; 4] = [
    Write::ChangeLyrics,
    Write::AddLyrics,
    Write::ClearLyrics,
    Write::Unrelated,
];

fn run_write(write: Write, path: &Path, at: &str) {
    match write {
        Write::ChangeLyrics => set_lyrics(path, at, "Changed\nlyrics"),
        Write::AddLyrics => set_lyrics(path, at, "Added\nlyrics"),
        Write::ClearLyrics => clear_lyrics(path, at),
        Write::Unrelated => retitle(path, at),
    }
}

#[test]
fn c5_sylt_stays_untouched_by_every_write() {
    let _turn = Preferences::take();
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        for version in [3, 4] {
            for write in WRITES {
                let at = format!("{kind:?}, ID3v2.{version}, {write:?}");
                let mut frames = vec![
                    id3_frame(version, b"TIT2", &text_utf16("Seed Title")),
                    id3_frame(version, b"SYLT", &sylt_body()),
                ];
                if !matches!(write, Write::AddLyrics) {
                    frames.push(id3_frame(
                        version,
                        b"USLT",
                        &uslt_utf16(b"eng", "", "Plain lyrics"),
                    ));
                }
                let bytes = id3_file(kind, &id3_tag(version, &frames));
                run_case(&mut failed, || {
                    let path = TempFile::new("c5-sylt", kind, &bytes);
                    run_write(write, &path, &at);
                    assert_eq!(
                        frame_bodies(&path.bytes(), "SYLT"),
                        vec![sylt_body()],
                        "{at}: the SYLT frame changed"
                    );
                });
            }
        }
    }
    assert_no_failures(failed);
}

#[test]
fn c5_a_lyrics3_block_stays_untouched_by_every_write() {
    let _turn = Preferences::take();
    let blocks = [
        (
            "Lyrics3 v1",
            lyrics3v1("Lyrics3 line one\r\nLyrics3 line two"),
        ),
        (
            "Lyrics3 v2",
            lyrics3v2(&[
                ("IND", "00"),
                ("LYR", "Lyrics3 line one\r\nLyrics3 line two"),
                ("ETT", "Lyrics3 title"),
            ]),
        ),
    ];
    let mut failed = Vec::new();
    for (name, block) in &blocks {
        for write in WRITES {
            let at = format!("MP3 with {name}, {write:?}");
            let mut frames = vec![id3_frame(4, b"TIT2", &text_utf16("Seed Title"))];
            if !matches!(write, Write::AddLyrics) {
                frames.push(id3_frame(
                    4,
                    b"USLT",
                    &uslt_utf16(b"eng", "", "Plain lyrics"),
                ));
            }
            let bytes = [
                id3_tag(4, &frames),
                mpeg_audio(),
                block.clone(),
                id3v1("Seed Title", "Seed Artist"),
            ]
            .concat();
            run_case(&mut failed, || {
                let path = TempFile::new("c5-lyrics3", Kind::Mp3, &bytes);
                run_write(write, &path, &at);
                let after = path.bytes();
                assert_eq!(&after[after.len() - 128..][..3], b"TAG", "{at}: ID3v1 gone");
                let end = after.len() - 128;
                assert!(
                    end >= block.len() && after[end - block.len()..end] == block[..],
                    "{at}: the Lyrics3 block in front of the ID3v1 tag changed or went"
                );
                assert_eq!(
                    after
                        .windows(b"LYRICSBEGIN".len())
                        .filter(|w| *w == b"LYRICSBEGIN")
                        .count(),
                    1,
                    "{at}: the Lyrics3 block is in the file more than once"
                );
            });
        }
    }
    assert_no_failures(failed);
}

// ---------------------------------------------------------------------------
// Criterion 7: a write that does not touch the lyrics leaves them byte for
// byte
// ---------------------------------------------------------------------------

/// The lyrics of a file of every format, with `\r\n`, an empty line and
/// non-ASCII text, after a write of the title only: the same bytes in the
/// standard place.
#[test]
fn c7_an_unrelated_write_leaves_the_lyrics_byte_for_byte_in_every_format() {
    let _turn = Preferences::take();
    let text = "Line one\r\nLine two\r\n\r\nКуплет 日本語";
    let mut failed = Vec::new();
    for kind in ALL {
        let at = format!("{kind:?}");
        let bytes = file_with_lyrics(kind, Some(text), &[]);
        run_case(&mut failed, || {
            let path = TempFile::new("c7", kind, &bytes);
            let before = standard_lyrics_items(kind, &bytes);
            assert_eq!(before.len(), 1, "{at}: the fixture is off");
            retitle(&path, &at);
            let after = path.bytes();
            assert!(
                standard_lyrics_items(kind, &after) == before,
                "{at}: the lyrics changed: {:?}",
                standard_lyrics(kind, &after)
            );
            assert_eq!(
                tags_of(&path, &at)
                    .get(&TagField::Title)
                    .map(String::as_str),
                Some("A new title"),
                "{at}: the title did not land"
            );
        });
    }
    assert_no_failures(failed);
}

/// The `USLT` body keeps its bytes, encoding included, after a write of the
/// title: ISO-8859-1 holding cp1251 bytes read in that code page (#698 keeps
/// an unedited frame's bytes), UTF-8 in ID3v2.4 and UTF-16 in ID3v2.3, with
/// a description, and the field still shows the same text.
#[test]
fn c7_an_unrelated_write_leaves_the_uslt_body_and_its_encoding_alone() {
    let _turn = Preferences::take();
    let russian = "Группа крови\r\nна рукаве";
    let cases: [(&str, u8, Vec<u8>, &str, bool); 3] = [
        (
            "ISO-8859-1 holding cp1251",
            3,
            uslt_latin1_raw(b"rus", "", &cp1251(russian)),
            russian,
            true,
        ),
        (
            "UTF-8",
            4,
            uslt_utf8(b"eng", "Verse", "Line one\nLine two"),
            "Line one\nLine two",
            false,
        ),
        (
            "UTF-16",
            3,
            uslt_utf16(b"fra", "Couplet", "Première ligne\n\nDeuxième"),
            "Première ligne\n\nDeuxième",
            false,
        ),
    ];
    let mut failed = Vec::new();
    for kind in ID3V2_KINDS {
        for (name, version, body, shown, code_page) in &cases {
            set_legacy_code_page(if *code_page { "windows-1251" } else { "" });
            let at = format!("{kind:?}, {name}");
            let tag = id3_tag(
                *version,
                &[
                    id3_frame(*version, b"TIT2", &text_utf16("Seed Title")),
                    id3_frame(*version, b"USLT", body),
                ],
            );
            let bytes = id3_file(kind, &tag);
            run_case(&mut failed, || {
                let path = TempFile::new("c7-encoding", kind, &bytes);
                assert_eq!(
                    tags_of(&path, &at).get(&lyrics()).map(String::as_str),
                    Some(*shown),
                    "{at}: the lyrics do not read as LYRICS"
                );
                retitle(&path, &at);
                assert_eq!(
                    frame_bodies(&path.bytes(), "USLT"),
                    vec![body.clone()],
                    "{at}: the USLT body changed"
                );
                assert_eq!(
                    tags_of(&path, &at).get(&lyrics()).map(String::as_str),
                    Some(*shown),
                    "{at}"
                );
            });
        }
    }
    assert_no_failures(failed);
}

// ---------------------------------------------------------------------------
// Criterion 8: lyrics under a name that is not the standard one stay a
// custom field of their own
// ---------------------------------------------------------------------------

const NON_STANDARD: &str = "UNSYNCEDLYRICS";

/// The non-standard item of each family: `TXXX:UNSYNCEDLYRICS`, a Vorbis
/// `UNSYNCEDLYRICS` comment, a freeform `----:com.apple.iTunes:UNSYNCEDLYRICS`
/// atom, an APE `UNSYNCEDLYRICS` item, a Matroska `UNSYNCEDLYRICS` tag.
fn non_standard(value: &str) -> Extra {
    Extra::User(NON_STANDARD, value.to_string())
}

/// The custom fields whose name names the non-standard item, with values.
fn non_standard_fields(tags: &BTreeMap<TagField, String>) -> Vec<(String, String)> {
    tags.iter()
        .filter_map(|(field, value)| match field {
            TagField::Custom(name) if name.to_ascii_uppercase().contains(NON_STANDARD) => {
                Some((name.clone(), value.clone()))
            }
            _ => None,
        })
        .collect()
}

/// What stays as today: a file with only the non-standard item shows it as a
/// custom field of its own, not as `LYRICS`, and an unrelated write keeps it
/// in the file.
#[test]
fn c8_a_non_standard_lyrics_name_stays_a_custom_field_of_its_own() {
    let _turn = Preferences::take();
    let text = "Other lyrics\nunder another name";
    let mut failed = Vec::new();
    for kind in ALL {
        let at = format!("{kind:?}");
        let bytes = file_with_lyrics(kind, None, &[non_standard(text)]);
        run_case(&mut failed, || {
            let path = TempFile::new("c8-only", kind, &bytes);
            let tags = tags_of(&path, &at);
            assert_eq!(tags.get(&lyrics()), None, "{at}: it shows as LYRICS");
            let fields = non_standard_fields(&tags);
            assert_eq!(fields.len(), 1, "{at}: {tags:?}");
            assert_eq!(fields[0].1, text, "{at}");

            retitle(&path, &at);
            let after = path.bytes();
            let kept: Vec<String> = items_named_like(kind, &after, NON_STANDARD)
                .into_iter()
                .map(|(_, value)| value)
                .collect();
            assert_eq!(kept, vec![text.to_string()], "{at}: the item went");
            assert_eq!(standard_lyrics(kind, &after), Vec::<String>::new(), "{at}");
        });
    }
    assert_no_failures(failed);
}

/// A file with lyrics in the standard place and other text under the
/// non-standard name: `LYRICS` shows the standard one, the other stays a
/// field of its own, and a write of `LYRICS` leaves the other item alone.
#[test]
fn c8_a_lyrics_write_leaves_the_non_standard_item_alone() {
    let _turn = Preferences::take();
    let other = "Other lyrics\nunder another name";
    let mut failed = Vec::new();
    for kind in ALL {
        let at = format!("{kind:?}");
        let bytes = file_with_lyrics(kind, Some(SAMPLE), &[non_standard(other)]);
        run_case(&mut failed, || {
            let path = TempFile::new("c8-both", kind, &bytes);
            let tags = tags_of(&path, &at);
            assert_eq!(
                tags.get(&lyrics()).map(String::as_str),
                Some(SAMPLE),
                "{at}: {tags:?}"
            );
            let fields = non_standard_fields(&tags);
            assert_eq!(fields.len(), 1, "{at}: {tags:?}");
            assert_eq!(fields[0].1, other, "{at}");

            set_lyrics(&path, &at, "Edited\nlyrics");
            let after = path.bytes();
            assert_eq!(
                standard_lyrics(kind, &after),
                vec!["Edited\nlyrics".to_string()],
                "{at}"
            );
            let kept: Vec<String> = items_named_like(kind, &after, NON_STANDARD)
                .into_iter()
                .map(|(_, value)| value)
                .collect();
            assert_eq!(
                kept,
                vec![other.to_string()],
                "{at}: the other item changed"
            );
            let tags = tags_of(&path, &at);
            assert_eq!(non_standard_fields(&tags).len(), 1, "{at}: {tags:?}");
        });
    }
    assert_no_failures(failed);
}
