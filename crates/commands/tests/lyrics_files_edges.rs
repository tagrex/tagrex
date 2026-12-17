//! #1036: the cases at the edge of the lyrics import and export that the
//! review of the change found. The criteria themselves are in `lyrics_files`.

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use lyrics_harness::*;

const UNREAD: &str = "plan.lyricsFileUnread";
const NO_FILE: &str = "plan.noLyricsFile";
const TIMES_REMOVED: &str = "plan.lyricsTimesRemoved";

/// `ö` as one character, and as an `o` with a mark: one name to a person, and
/// to a Mac.
const COMPOSED: &str = "Bj\u{f6}rk";
const DECOMPOSED: &str = "Bjo\u{308}rk";

#[test]
fn a_lyrics_file_in_another_unicode_spelling_is_found() {
    let library = Library::open("edge-spelling");
    let path = library.song(&format!("{COMPOSED}.flac"), None);
    library.file(&format!("{DECOMPOSED}.txt"), b"Words");
    let plan = library
        .app
        .preview_import_lyrics(std::slice::from_ref(&path))
        .unwrap();
    assert_eq!(proposed(&plan, &path, LYRICS).as_deref(), Some("Words"));
}

#[test]
fn names_in_two_unicode_spellings_do_not_replace_each_other() {
    let library = Library::open("edge-taken");
    let first = library.song(&format!("{COMPOSED}.flac"), Some("first"));
    let second = library.song(&format!("{DECOMPOSED}.mp3"), Some("second"));
    let report = library
        .app
        .export_lyrics(&[first.clone(), second.clone()], true)
        .unwrap();
    assert_eq!(report.written.len(), 1, "{report:?}");
    assert_eq!(report.same_name, [key(&second)]);
    assert_eq!(
        std::fs::read(first.with_extension("txt")).unwrap(),
        b"first"
    );
}

#[test]
fn lyrics_that_differ_only_in_line_breaks_are_the_same() {
    let library = Library::open("edge-breaks");
    let files = [
        library.song("Song.flac", Some("One\r\nTwo")),
        library.song("Song.mp3", Some("One\nTwo")),
    ];
    let report = library.app.export_lyrics(&files, false).unwrap();
    assert_eq!(report.written.len(), 1, "{report:?}");
    assert!(report.same_name.is_empty(), "{report:?}");
}

#[test]
fn a_file_too_large_for_lyrics_is_reported_as_not_read() {
    let library = Library::open("edge-large");
    let large = library.song("Large.flac", None);
    library.file("Large.txt", &vec![b'a'; 1024 * 1024 + 1]);
    let with_text = library.song("Both.flac", None);
    library.file("Both.lrc", &vec![b'a'; 1024 * 1024 + 1]);
    library.file("Both.txt", b"Words");
    let plan = library
        .app
        .preview_import_lyrics(&[large, with_text.clone()])
        .unwrap();
    assert_eq!(plan.changes.len(), 1);
    assert_eq!(
        proposed(&plan, &with_text, LYRICS).as_deref(),
        Some("Words")
    );
    // Both: the text of the second is not from the file that comes first.
    assert_eq!(notes(&plan).get(UNREAD), Some(&Some(2)));
    assert_eq!(notes(&plan).get(NO_FILE), None);
}

#[test]
fn a_locked_field_has_no_note_on_removed_times() {
    let library = Library::open("edge-locked");
    let path = library.song("Song.flac", None);
    library.file("Song.lrc", b"[00:01.00]Words");
    library.app.set_locked_fields(&[LYRICS.to_string()]);
    let plan = library.app.preview_import_lyrics(&[path]).unwrap();
    assert!(plan.changes.is_empty());
    assert_eq!(notes(&plan).get(TIMES_REMOVED), None);
}
