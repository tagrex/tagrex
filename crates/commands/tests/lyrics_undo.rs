//! #1034 through the operations a person runs: an edit of the `LYRICS` field
//! that changes, adds or clears the lyrics, applied and undone, also in a new
//! session, gives back the file's lyrics, the `USLT` language and
//! description included (criterion 6). One edit over a selection of every
//! format writes each file's standard place (criteria 1 and 2), and a batch
//! cancelled half-way leaves every file's lyrics as they were (#441).
//!
//! The files are built from bytes, and read back from bytes, by the fixture of
//! the core tests (`lyrics_fixture`); what a write alone does is covered in
//! `crates/core/tests/lyrics_field.rs`.

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use lyrics_fixture::*;
use tagrex_commands::{App, PlanDto, SettingsDto, TagEditDto};
use tagrex_core::model::{TagEngine, TagField};

static TURN: Mutex<()> = Mutex::new(());

struct Library {
    dir: PathBuf,
    app: App,
    _turn: MutexGuard<'static, ()>,
}

impl Library {
    fn open(name: &str) -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = mka_fixture::temp_path("lyrics-undo", name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::open(dir.clone(), &dir.join("journal.sqlite")).unwrap();
        let library = Self {
            dir,
            app,
            _turn: turn,
        };
        library.set_up();
        library
    }

    fn set_up(&self) {
        self.app.apply_settings(&SettingsDto::default());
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

/// The portable lyrics field of #1034.
fn lyrics() -> TagField {
    TagField::Custom("LYRICS".to_string())
}

fn lyrics_edit(path: &Path, value: Option<&str>) -> TagEditDto {
    TagEditDto {
        path: path.to_string_lossy().into_owned(),
        field: lyrics().to_storage_key(),
        value: value.map(str::to_string),
    }
}

fn shown_lyrics(path: &Path, at: &str) -> Option<String> {
    TagEngine::read(path)
        .unwrap_or_else(|err| panic!("{at}: {} does not read: {err}", path.display()))
        .tags
        .get(&lyrics())
        .cloned()
}

/// What a file says about its lyrics, by the rules of its format: every
/// `USLT` frame with its language and description in ID3v2, the text of every
/// item in the standard place elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Said {
    Id3(Vec<Uslt>),
    Text(Vec<String>),
}

fn said(kind: Kind, path: &Path) -> Said {
    let bytes = std::fs::read(path).unwrap();
    match kind.family() {
        Family::Id3v2 => Said::Id3(uslt_frames(&bytes, as_latin1)),
        _ => Said::Text(standard_lyrics(kind, &bytes)),
    }
}

/// The audio of an ID3v2 file: everything but its ID3v2 tag.
fn id3_audio(path: &Path) -> Vec<u8> {
    split_id3(&std::fs::read(path).unwrap()).unwrap().1
}

/// A file of `kind` with lyrics: in ID3v2 a `USLT` frame with language `deu`
/// and description `Strophe`, and a second one in English with no
/// description; elsewhere one item in the standard place.
fn with_lyrics(kind: Kind) -> Vec<u8> {
    match kind.family() {
        Family::Id3v2 => {
            let frames = [
                id3_frame(4, b"TIT2", &text_utf16("Seed Title")),
                id3_frame(
                    4,
                    b"USLT",
                    &uslt_utf16(b"deu", "Strophe", "Alte Zeile\r\n\r\nZweite"),
                ),
            ];
            id3_file(kind, &id3_tag(4, &frames))
        }
        _ => file_with_lyrics(kind, Some("Old line\r\n\r\nSecond"), &[]),
    }
}

/// The same with two `USLT` frames in two languages, for the ID3v2 formats.
fn with_two_languages(kind: Kind) -> Vec<u8> {
    let frames = [
        id3_frame(4, b"TIT2", &text_utf16("Seed Title")),
        id3_frame(4, b"USLT", &uslt_utf16(b"eng", "", "English line")),
        id3_frame(
            4,
            b"USLT",
            &uslt_utf16(b"deu", "Strophe", "Alte Zeile\r\n\r\nZweite"),
        ),
    ];
    id3_file(kind, &id3_tag(4, &frames))
}

/// What a person does to the lyrics in one batch.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    Change,
    Add,
    Clear,
}

/// Run one case and keep its failure, so one failing case does not hide the
/// next.
fn run_case(failed: &mut Vec<String>, case: impl FnOnce() -> Result<(), String>) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(case)) {
        Ok(Ok(())) => {}
        Ok(Err(why)) => failed.push(why),
        Err(panic) => failed.push(
            panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default(),
        ),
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

/// Plan `action` on `path`, apply it, check that it landed in the standard
/// place, undo it (in a new session when `restart`), and check that the file
/// says about its lyrics what it said before, and shows what it showed.
fn apply_and_undo(
    library: &mut Library,
    kind: Kind,
    bytes: &[u8],
    action: Action,
    restart: bool,
    at: &str,
) -> Result<(), String> {
    let path = library.file(&format!("track.{}", kind.extension()), bytes);
    let before = said(kind, &path);
    let shown_before = shown_lyrics(&path, at);
    let audio_before = (kind.family() == Family::Id3v2).then(|| id3_audio(&path));

    let value = match action {
        Action::Change | Action::Add => Some("New line\n\nAnother new line"),
        Action::Clear => None,
    };
    let plan: PlanDto = library
        .app
        .preview_tag_edits(&[lyrics_edit(&path, value)])
        .map_err(|why| format!("{at}: preview: {why}"))?;
    if plan.changes.len() != 1 {
        return Err(format!("{at}: nothing planned"));
    }
    let batch = library
        .app
        .apply(&plan)
        .map_err(|why| format!("{at}: apply: {why}"))?;

    // The edit landed where the format keeps lyrics, so the undo has
    // something to take back.
    let written = standard_lyrics(kind, &std::fs::read(&path).unwrap());
    let landed = match value {
        Some(text) => written.contains(&text.to_string()),
        None => written.len() + 1 == standard_lyrics(kind, bytes).len(),
    };
    if !landed {
        return Err(format!(
            "{at}: the {action:?} did not land in the standard place: {written:?}"
        ));
    }

    if restart {
        library.restart();
    }
    library
        .app
        .undo(batch.id)
        .map_err(|why| format!("{at}: undo: {why}"))?;

    let after = said(kind, &path);
    if after != before {
        return Err(format!(
            "{at}: the undo gave back {after:?}, the file had {before:?}"
        ));
    }
    let shown_after = shown_lyrics(&path, at);
    if shown_after != shown_before {
        return Err(format!(
            "{at}: LYRICS shows {shown_after:?} after the undo, {shown_before:?} before"
        ));
    }
    if let Some(audio) = audio_before {
        if id3_audio(&path) != audio {
            return Err(format!("{at}: the audio changed"));
        }
    }
    Ok(())
}

fn c6_cases(kinds: &[Kind], name: &str) {
    let mut library = Library::open(name);
    let mut failed = Vec::new();
    for kind in kinds {
        let kind = *kind;
        for action in [Action::Change, Action::Add, Action::Clear] {
            for restart in [false, true] {
                let at = format!("{kind:?}, {action:?}, new session: {restart}");
                let bytes = match action {
                    Action::Add => file_with_lyrics(kind, None, &[]),
                    _ => with_lyrics(kind),
                };
                run_case(&mut failed, || {
                    apply_and_undo(&mut library, kind, &bytes, action, restart, &at)
                });
                if kind.family() == Family::Id3v2 && action != Action::Add {
                    let at = format!("{at}, two languages");
                    let bytes = with_two_languages(kind);
                    run_case(&mut failed, || {
                        apply_and_undo(&mut library, kind, &bytes, action, restart, &at)
                    });
                }
            }
        }
    }
    assert_no_failures(failed);
}

// ---------------------------------------------------------------------------
// Criterion 6: undo of a write that changed, added or cleared the lyrics
// ---------------------------------------------------------------------------

#[test]
fn c6_undo_gives_back_the_uslt_frames_with_language_and_description() {
    c6_cases(&ID3V2_KINDS, "id3v2");
}

#[test]
fn c6_undo_gives_back_the_vorbis_lyrics() {
    c6_cases(&[Kind::Flac, Kind::Ogg, Kind::Opus], "vorbis");
}

#[test]
fn c6_undo_gives_back_the_mp4_lyrics() {
    c6_cases(&[Kind::M4a], "mp4");
}

#[test]
fn c6_undo_gives_back_the_ape_lyrics() {
    c6_cases(&[Kind::WavPack, Kind::Ape, Kind::Mpc], "ape");
}

#[test]
fn c6_undo_gives_back_the_matroska_lyrics() {
    c6_cases(&[Kind::Mka], "mka");
}

// ---------------------------------------------------------------------------
// Criteria 1, 2 and 6 over a mixed selection
// ---------------------------------------------------------------------------

/// The reason for the issue: a selection of mixed files edits its lyrics as
/// one field. One edit of `custom:LYRICS` over a file of every format is one
/// plan; applied, each file holds the text once in its standard place and
/// shows it as `LYRICS`; one undo gives every file back what it had.
#[test]
fn one_lyrics_edit_over_every_format_lands_in_each_standard_place_and_undoes() {
    let mut library = Library::open("mixed");
    let text = "One text\r\nfor every format\n\nПесня";
    let files: Vec<(Kind, PathBuf)> = ALL
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            // Half of the files have lyrics, half have none.
            let bytes = if index.is_multiple_of(2) {
                with_lyrics(*kind)
            } else {
                file_with_lyrics(*kind, None, &[])
            };
            (
                *kind,
                library.file(&format!("track-{kind:?}.{}", kind.extension()), &bytes),
            )
        })
        .collect();
    let before: Vec<Said> = files.iter().map(|(kind, path)| said(*kind, path)).collect();

    let edits: Vec<TagEditDto> = files
        .iter()
        .map(|(_, path)| lyrics_edit(path, Some(text)))
        .collect();
    let plan = library.app.preview_tag_edits(&edits).unwrap();
    assert_eq!(plan.changes.len(), files.len(), "not every file is planned");
    let batch = library.app.apply(&plan).unwrap();

    let mut failed = Vec::new();
    for (kind, path) in &files {
        let at = format!("{kind:?}");
        let in_file = standard_lyrics(*kind, &std::fs::read(path).unwrap());
        if in_file != vec![text.to_string()] {
            failed.push(format!("{at}: the file holds {in_file:?}"));
        }
        let shown = shown_lyrics(path, &at);
        if shown.as_deref() != Some(text) {
            failed.push(format!("{at}: LYRICS shows {shown:?}"));
        }
    }

    library.restart();
    library.app.undo(batch.id).unwrap();
    for ((kind, path), before) in files.iter().zip(&before) {
        let after = said(*kind, path);
        if &after != before {
            failed.push(format!(
                "{kind:?}: the undo gave back {after:?}, the file had {before:?}"
            ));
        }
    }
    assert_no_failures(failed);
}

/// A batch over a file of each tag family, cancelled once the first file is
/// written, leaves every file's lyrics as they were, and journals nothing
/// (#441).
#[test]
fn a_cancelled_lyrics_batch_leaves_every_files_lyrics_as_they_were() {
    let mut library = Library::open("cancel");
    let kinds = [Kind::Mp3, Kind::Flac, Kind::M4a, Kind::WavPack, Kind::Mka];
    let files: Vec<(Kind, PathBuf, Vec<u8>)> = kinds
        .iter()
        .map(|kind| {
            let bytes = with_lyrics(*kind);
            let path = library.file(&format!("track-{kind:?}.{}", kind.extension()), &bytes);
            (*kind, path, bytes)
        })
        .collect();
    let before: Vec<Said> = files
        .iter()
        .map(|(kind, path, _)| said(*kind, path))
        .collect();

    let edits: Vec<TagEditDto> = files
        .iter()
        .map(|(_, path, _)| lyrics_edit(path, Some("Cancelled lyrics")))
        .collect();
    let plan = library.app.preview_tag_edits(&edits).unwrap();
    assert_eq!(plan.changes.len(), files.len(), "not every file is planned");

    let cancel = AtomicBool::new(false);
    let outcome = library.app.apply_with(
        &plan,
        &mut |_| {
            let written = files
                .iter()
                .any(|(_, path, bytes)| std::fs::read(path).unwrap() != *bytes);
            if written {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &cancel,
    );
    assert!(outcome.is_err(), "the cancel came too late");
    assert!(cancel.load(Ordering::Relaxed), "{outcome:?}");
    for ((kind, path, _), before) in files.iter().zip(&before) {
        assert_eq!(&said(*kind, path), before, "{kind:?}");
    }
    assert!(
        library.app.history().unwrap().is_empty(),
        "a batch journaled"
    );
}
