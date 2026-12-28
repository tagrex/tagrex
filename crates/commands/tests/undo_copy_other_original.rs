//! #1082: the undo of a copy takes a file at the path of the original for the
//! original only when it has the audio of the copy. The numbers in the comments
//! are the acceptance criteria of the issue. What happens when the original is
//! gone is that of #1080 (`undo_copy_without_original.rs`), and here a different
//! file has its path.
//!
//! The files are made from bytes in `audio_harness`: the same audio with other
//! tags, or other audio with the same tags. No expected tree is read from the
//! undo under test: a file that stays has the bytes that it had before the undo.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

mod audio_harness;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};

use audio_harness::Format::*;
use audio_harness::*;
use lyrics_harness::*;
use serde_json::{json, Value};
use tagrex_commands::{FileChangeDto, PlanDto};
use tagrex_core::model::{TagEngine, TagField};
use tagrex_core::plan::UndoMode;
use undo_harness::*;

const MISSING: &str = "error.plan.fileMissing";

/// The undo is refused over `original` as if it were gone.
#[track_caller]
fn assert_asks(library: &mut Library, id: i64, original: &Path, context: &str) -> Value {
    assert_refuses(library, id, STRICT, (MISSING, original), context)
}

fn asks_about_all(refused: &Value) -> bool {
    refused["message"]["args"].get("all").is_some()
}

/// A plan that copies each file to its second path, below the library, and sets
/// the artist of the copy when `artist` says so. The files next to a track are
/// copied with it.
fn copies(library: &Library, files: &[(&Path, String)], artist: bool) -> PlanDto {
    let mut plan: Option<PlanDto> = None;
    for (path, mask) in files {
        let one = [path.to_path_buf()];
        let moved = library.app.preview_move(mask, &one, None, true, false);
        let mut moved = moved.unwrap();
        assert!(moved.changes.len() == 1 && moved.changes[0].copy);
        if artist {
            let tags = artist_plan(&library.app, &[path], "Batch");
            moved.changes[0].tag_changes = tags.changes[0].tag_changes.clone();
        }
        match &mut plan {
            Some(plan) => plan.changes.extend(moved.changes),
            None => plan = Some(moved),
        }
    }
    plan.unwrap()
}

/// One batch that copies a file of every format to `Copies/<format>/` and gives
/// each copy an artist.
struct Each {
    library: Library,
    id: i64,
    originals: Vec<PathBuf>,
    copies: Vec<PathBuf>,
}

impl Each {
    fn open(name: &str, audio: fn(Format) -> Audio) -> Self {
        let mut library = Library::open(name);
        let originals = save_each(&library, &Tags::plain(), audio);
        let files: Vec<(&Path, String)> = FORMATS
            .iter()
            .zip(&originals)
            .map(|(format, path)| (path.as_path(), format!("Copies/{format:?}/{format:?}")))
            .collect();
        let plan = copies(&library, &files, true);
        let id = library.apply(&plan).id;
        let copies: Vec<PathBuf> = FORMATS
            .iter()
            .map(|format| {
                let folder = library.dir.join("Copies").join(format!("{format:?}"));
                folder.join(format.file_name())
            })
            .collect();
        for (format, copy) in FORMATS.iter().zip(&copies) {
            assert_eq!(artist(copy).as_deref(), Some("Batch"), "{format:?}");
        }
        Self {
            library,
            id,
            originals,
            copies,
        }
    }

    fn files(&self) -> impl Iterator<Item = (Format, PathBuf)> + use<> {
        FORMATS.into_iter().zip(self.originals.clone())
    }

    /// The library now, without the copies of the formats that `goes` picks and
    /// the folders that the batch made for them.
    fn without_copies(&self, goes: impl Fn(usize) -> bool) -> Tree {
        let mut tree = self.library.tree();
        for (n, format) in FORMATS.iter().enumerate().filter(|(n, _)| goes(*n)) {
            let folder = Path::new("Copies").join(format!("{format:?}"));
            assert!(self.copies[n].is_file());
            tree.remove(&key(&folder.join(format.file_name()))).unwrap();
            tree.remove(&key(&folder)).unwrap();
        }
        if (0..FORMATS.len()).all(goes) {
            tree.remove("Copies").unwrap();
        }
        tree
    }

    /// The undo runs without a question and removes every copy, and no original
    /// is written.
    #[track_caller]
    fn removes_every_copy(&mut self, context: &str) {
        let expected = self.without_copies(|_| true);
        let done = undo(&mut self.library.app, self.id, STRICT, context);
        assert_tree(&self.library.tree(), &expected, context);
        assert_eq!(done["missing"], json!([]), "{context}");
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(history(&self.library.app), [0i64; 0], "{context}");
        assert_eq!(self.library.app.redo_count(), 1, "{context}");
    }
}

/// Save a file over `path` with another time than it had: a later one, or one of
/// the past, as a file that was moved here has.
fn save(path: &Path, bytes: &[u8], past: bool) {
    std::fs::write(path, bytes).unwrap();
    set_modified(path, if past { long_ago() } else { later() });
}

/// The files are what the tests need: the app reads each as the format that it is
/// meant to be, and the audio of a pair is the same, or it is not.
#[test]
fn the_files_are_of_the_formats_that_they_say() {
    use tagrex_core::model::AudioFormat;
    let library = Library::open("other-original-fixtures");
    let paths = save_each(&library, &Tags::by("Someone"), short);
    for (format, path) in FORMATS.iter().zip(&paths) {
        let expected = match format {
            Mp3 => AudioFormat::Mp3,
            Flac => AudioFormat::Flac,
            Vorbis => AudioFormat::OggVorbis,
            Opus => AudioFormat::Opus,
            Speex => AudioFormat::Speex,
            M4a => AudioFormat::M4a,
            Aac => AudioFormat::Aac,
            Aiff => AudioFormat::Aiff,
            Wav => AudioFormat::Wav,
            Musepack7 | Musepack8 => AudioFormat::Musepack,
            MonkeysAudio => AudioFormat::MonkeysAudio,
            WavPack => AudioFormat::WavPack,
            Mka => AudioFormat::Matroska,
        };
        let sound = short(*format);
        for how in EDITS {
            save_edited(path, *format, &sound, Some("Someone"), how);
            let read = TagEngine::read_with_props(path).unwrap();
            assert_eq!(read.file.format, expected, "{format:?} {how:?}");
            assert_eq!(artist(path).as_deref(), Some("Someone"), "{format:?}");
            let bytes = std::fs::read(path).unwrap();
            for frame in &sound {
                let found = bytes.windows(frame.len()).any(|part| part == frame);
                assert!(found, "{format:?} {how:?}: a frame of audio is not there");
            }
        }
        let long = file(*format, &long(*format), &Tags::plain());
        assert!(long.len() > 200 * 1024, "{format:?}: {}", long.len());
    }
}

// ---------------------------------------------------------------------------
// 1, 2, 4 and 5. Other audio at the path of the original
// ---------------------------------------------------------------------------

/// Every format, each alone, and each way in which the audio can differ. The
/// other file has the tags of the original. When the original is back, the same
/// undo works in full.
#[test]
fn a_file_with_other_audio_is_not_the_original() {
    for (n, how) in OTHERS.into_iter().enumerate() {
        let mut each = Each::open(&format!("other-original-{how:?}"), short);
        if n % 2 == 1 {
            each.library.restart();
        }
        for (format, original) in each.files() {
            let context = format!("{format:?}, {how:?}");
            let bytes = std::fs::read(&original).unwrap();
            let sound = other(format, &short(format), how);
            save(&original, &file(format, &sound, &Tags::plain()), n % 2 == 0);
            let refused = assert_asks(&mut each.library, each.id, &original, &context);
            // The other copies can be removed, so this is not "all".
            assert!(!asks_about_all(&refused), "{refused}");
            assert_asks(&mut each.library, each.id, &original, &context);
            save(&original, &bytes, false);
        }
        each.removes_every_copy(&format!("{how:?}, the originals are back"));
    }
}

/// Two files over 200 KB with the same start, the same end and the same length.
#[test]
fn one_byte_in_the_middle_of_a_long_file_is_another_file() {
    let mut each = Each::open("other-original-long", long);
    for (format, original) in each.files() {
        let sound = other(format, &long(format), Other::Middle);
        let bytes = std::fs::read(&original).unwrap();
        let different = file(format, &sound, &Tags::plain());
        assert_eq!(different.len(), bytes.len());
        save(&original, &different, false);
        let refused = match run(&mut each.library.app, each.id, STRICT) {
            Err(refused) => refused,
            Ok(_) => panic!("{format:?}: the last copy is removed"),
        };
        assert_names_missing(&refused, &original);
        save(&original, &bytes, false);
    }
    // With other tags the same audio starts at another place in the file.
    for (format, original) in each.files() {
        save_edited(&original, format, &long(format), None, Edit::Longer);
    }
    each.removes_every_copy("long files with longer tags");
}

/// The other file has other audio and the tags that the copy got.
#[test]
fn equal_tags_do_not_make_it_the_original() {
    let mut each = Each::open("other-original-tags", short);
    for (n, (format, original)) in each.files().enumerate() {
        let sound = other(format, &short(format), Other::AllOfIt);
        // The tags of the copy, and then a longer and a shorter tag.
        for how in [Edit::Longer, Edit::Shorter, Edit::Blocks] {
            save_edited(&original, format, &sound, Some("Batch"), how);
            let context = format!("{format:?}, {how:?}");
            assert_asks(&mut each.library, each.id, &original, &context);
        }
        save(
            &original,
            &std::fs::read(&each.copies[n]).unwrap(),
            n % 2 == 0,
        );
    }
    // The original is now a second copy: the same audio, and the tags of the batch.
    each.removes_every_copy("the bytes of the copy");
}

/// Another track of another format was saved under the name.
#[test]
fn a_file_of_another_format_is_not_the_original() {
    let mut each = Each::open("other-original-format", short);
    for (n, (format, original)) in each.files().enumerate() {
        let bytes = std::fs::read(&original).unwrap();
        let next = FORMATS[(n + 1) % FORMATS.len()];
        let different = file(next, &short(next), &Tags::plain());
        save(&original, &different, false);
        let context = format!("{next:?} under the name of {format:?}");
        assert_asks(&mut each.library, each.id, &original, &context);
        save(&original, &bytes, false);
    }
}

// ---------------------------------------------------------------------------
// 1 and 5. The original that was only edited
// ---------------------------------------------------------------------------

#[test]
fn an_original_with_other_tags_is_the_original() {
    for (n, how) in EDITS.into_iter().enumerate() {
        let mut each = Each::open(&format!("other-original-edit-{how:?}"), short);
        for (format, original) in each.files() {
            save_edited(&original, format, &short(format), Some("Later"), how);
        }
        if n % 2 == 0 {
            each.library.restart();
        }
        each.removes_every_copy(&format!("{how:?}"));
    }
}

/// The original had long tags when it was copied, and lost them.
#[test]
fn an_original_that_lost_its_tags_is_the_original() {
    let mut library = Library::open("other-original-stripped");
    let tags = Tags {
        note: 70_000,
        padding: 3_000,
        more: true,
        ..Tags::by("Someone")
    };
    let originals = save_each(&library, &tags, short);
    let files: Vec<(&Path, String)> = FORMATS
        .iter()
        .zip(&originals)
        .map(|(format, path)| (path.as_path(), format!("Copies/{format:?}")))
        .collect();
    let id = library.apply(&copies(&library, &files, true)).id;
    for (format, original) in FORMATS.iter().zip(&originals) {
        let bytes = file(*format, &short(*format), &Tags::default());
        save(original, &bytes, false);
    }
    let expected: Vec<Vec<u8>> = originals
        .iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    let done = undo(&mut library.app, id, STRICT, "no tags");
    assert_eq!(done["missing"], json!([]));
    assert!(!library.dir.join("Copies").exists());
    for (path, bytes) in originals.iter().zip(expected) {
        assert_eq!(std::fs::read(path).unwrap(), bytes, "{}", path.display());
    }
}

/// TagRex itself wrote into the original, in a batch after the copy.
#[test]
fn an_original_that_a_later_batch_edited_is_the_original() {
    let mut each = Each::open("other-original-batch", short);
    let paths: Vec<&Path> = each.originals.iter().map(PathBuf::as_path).collect();
    let mut plan = artist_plan(&each.library.app, &paths, "A later and longer artist");
    let covers = each
        .library
        .app
        .preview_cover_embed(&each.originals, &cover())
        .unwrap();
    for change in &mut plan.changes {
        let with = covers.changes.iter().find(|one| one.path == change.path);
        change.cover_change = with.unwrap().cover_change.clone();
    }
    let later = each.library.apply(&plan).id;
    let expected = each.without_copies(|_| true);
    let done = undo(&mut each.library.app, each.id, STRICT, "a later batch");
    assert_tree(&each.library.tree(), &expected, "a later batch");
    assert_eq!(done["missing"], json!([]));
    assert_eq!(history(&each.library.app), [later]);
}

// ---------------------------------------------------------------------------
// 3. "Undo the others"
// ---------------------------------------------------------------------------

/// Every second original was replaced, and then the others.
#[test]
fn the_copy_of_a_replaced_original_stays_in_every_format() {
    for odd in [0, 1] {
        let mut each = Each::open(&format!("other-original-stay-{odd}"), short);
        let mut replaced = Vec::new();
        for (n, (format, original)) in each.files().enumerate() {
            if n % 2 == odd {
                let sound = other(format, &short(format), OTHERS[n % OTHERS.len()]);
                save(&original, &file(format, &sound, &Tags::plain()), false);
                replaced.push(original);
            } else {
                save_edited(&original, format, &short(format), None, Edit::Longer);
            }
        }
        if odd == 1 {
            each.library.restart();
        }
        let expected = each.without_copies(|n| n % 2 != odd);
        let app = &mut each.library.app;
        let done = undo(app, each.id, WITHOUT_MISSING, "formats");
        assert_tree(&each.library.tree(), &expected, "formats");
        let replaced: Vec<&Path> = replaced.iter().map(PathBuf::as_path).collect();
        assert_eq!(sorted_list(&done, "missing"), keys(&replaced));
        assert_eq!(done["kept"], json!([]));
        assert_eq!(history(&each.library.app), [0i64; 0]);
        assert_eq!(each.library.app.redo_count(), 0);
        for (n, copy) in each.copies.iter().enumerate() {
            let left = (n % 2 == odd).then_some("Batch");
            assert_eq!(copy.is_file(), left.is_some());
            if left.is_some() {
                assert_eq!(artist(copy).as_deref(), left);
            }
        }
    }
}

const SOURCE: &str = "source.flac";
const SOURCE_LRC: &str = "source.lrc";

/// In a batch with a change of every kind. The lyrics stay with the copy of the
/// track, although their original is there.
#[test]
fn the_other_changes_of_the_batch_are_undone() {
    let mut mixed = Mixed::open("other-original-mixed");
    let different = file(Flac, &short(Flac), &Tags::plain());
    for restart in [false, true] {
        let context = format!("restart: {restart}");
        let id = mixed.apply();
        let source = mixed.path(SOURCE);
        save(&source, &different, restart);
        if restart {
            mixed.library.restart();
        }
        let refused = assert_asks(&mut mixed.library, id, &source, &context);
        assert!(!asks_about_all(&refused), "{refused}");
        let done = undo(&mut mixed.library.app, id, WITHOUT_MISSING, &context);
        let mut expected = mixed.undone.clone();
        expected.insert(SOURCE.to_string(), Entry::File(different.clone()));
        expected.insert("Copies".to_string(), Entry::Folder);
        for name in [COPY, COPY_LRC].map(native) {
            let copy = mixed.applied[&name].clone();
            expected.insert(name, copy);
        }
        assert_tree(&mixed.library.tree(), &expected, &context);
        assert_eq!(sorted_list(&done, "missing"), keys(&[&source]));
        assert_eq!(renamed_tracks(&done), mixed.track_renames(&[]));
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(history(&mixed.library.app), [0i64; 0], "{context}");
        assert_eq!(mixed.library.app.redo_count(), 0, "{context}");
    }
}

/// A cue sheet and lyrics were copied with the track, and one of their originals
/// is gone as well: the answer names both.
#[test]
fn the_files_next_to_the_track_stay_with_its_copy() {
    for gone in [None, Some("cue")] {
        let context = format!("gone: {gone:?}");
        let mut library = Library::open(&format!("other-original-sidecars-{gone:?}"));
        let bytes = file(Mp3, &short(Mp3), &Tags::plain());
        let source = library.file("Песня.mp3", &bytes);
        library.file("Песня.lrc", b"[00:01.00]Line\n");
        library.file("Песня.cue", b"FILE \"a\" WAVE\n");
        let plan = copies(&library, &[(&source, "Copies/CD 1/Song".to_string())], true);
        assert_eq!(plan.changes[0].sidecar_renames.len(), 2);
        let id = library.apply(&plan).id;
        let sound = other(Mp3, &short(Mp3), Other::AllOfIt);
        save(&source, &file(Mp3, &sound, &Tags::plain()), false);
        let mut missing = vec![source.clone()];
        if let Some(ext) = gone {
            missing.push(source.with_extension(ext));
            std::fs::remove_file(&missing[1]).unwrap();
        }
        let expected = library.tree();
        // No copy of the batch can go, so there is nothing to undo at all.
        let refused = assert_asks(&mut library, id, &source, &context);
        assert!(asks_about_all(&refused), "{refused}");
        let done = undo(&mut library.app, id, WITHOUT_MISSING, &context);
        assert_tree(&library.tree(), &expected, &context);
        let missing: Vec<&Path> = missing.iter().map(PathBuf::as_path).collect();
        assert_eq!(sorted_list(&done, "missing"), keys(&missing), "{context}");
        assert_eq!(history(&library.app), [0i64; 0], "{context}");
        assert_eq!(library.app.redo_count(), 0, "{context}");
    }
}

/// Lyrics that were replaced are only looked for: "Not a part of this issue".
#[test]
fn other_lyrics_at_the_path_of_the_lyrics_do_not_matter() {
    let mut library = Library::open("other-original-lyrics");
    let source = library.file("song.flac", &file(Flac, &short(Flac), &Tags::plain()));
    let lyrics = library.file("song.lrc", b"[00:01.00]Line\n");
    let plan = copies(&library, &[(&source, "Copies/song".to_string())], false);
    let id = library.apply(&plan).id;
    save(&lyrics, b"[00:09.00]The words of another song\n", false);
    let mut expected = library.tree();
    for name in ["Copies/song.flac", "Copies/song.lrc", "Copies"] {
        expected.remove(&native(name)).unwrap();
    }
    let done = undo(&mut library.app, id, STRICT, "lyrics");
    assert_tree(&library.tree(), &expected, "lyrics");
    assert_eq!(done["missing"], json!([]));
}

/// Only the undo that was told to goes on, also when it may overwrite.
#[test]
fn no_mode_removes_the_last_copy() {
    let mut library = Library::open("other-original-modes");
    let sound = short(WavPack);
    let source = library.file("song.wv", &file(WavPack, &sound, &Tags::plain()));
    let plan = copies(&library, &[(&source, "Copies/song".to_string())], true);
    let id = library.apply(&plan).id;
    let sound = other(WavPack, &sound, Other::Middle);
    save(&source, &file(WavPack, &sound, &Tags::plain()), false);
    for mode in [UndoMode::Strict, UndoMode::KeepChanged, UndoMode::Overwrite] {
        let expected = (MISSING, source.as_path());
        let context = format!("{mode:?}");
        assert_refuses(&mut library, id, options(mode, false), expected, &context);
    }
    let before = library.tree();
    let refused = library.app.undo(id).unwrap_err();
    assert_names_missing(&answer(refused), &source);
    let all = options(UndoMode::Overwrite, true);
    let done = undo(&mut library.app, id, all, "overwrite without the missing");
    assert_tree(&library.tree(), &before, "nothing to undo");
    assert_eq!(sorted_list(&done, "missing"), keys(&[&source]));
}

/// The copy is gone as well: there is nothing to remove, so nothing to ask
/// (#1080, criterion 5).
#[test]
fn a_copy_that_is_gone_does_not_need_its_original() {
    let mut library = Library::open("other-original-no-copy");
    let sound = short(Mp3);
    let source = library.file("song.mp3", &file(Mp3, &sound, &Tags::plain()));
    let plan = copies(&library, &[(&source, "Copies/song".to_string())], true);
    let id = library.apply(&plan).id;
    std::fs::remove_file(library.dir.join("Copies").join("song.mp3")).unwrap();
    let sound = other(Mp3, &sound, Other::AllOfIt);
    let different = file(Mp3, &sound, &Tags::plain());
    save(&source, &different, false);
    let done = undo(&mut library.app, id, STRICT, "no copy");
    assert_eq!(done["missing"], json!([]));
    assert_eq!(std::fs::read(&source).unwrap(), different);
    assert_eq!(history(&library.app), [0i64; 0]);
}

/// A link at the path of the original leads to another track.
#[cfg(unix)]
#[test]
fn a_link_to_another_track_is_not_the_original() {
    let mut library = Library::open("other-original-link");
    let sound = short(Flac);
    let source = library.file("song.flac", &file(Flac, &sound, &Tags::plain()));
    let sound = other(Flac, &sound, Other::Middle);
    let track = library.file("track.flac", &file(Flac, &sound, &Tags::plain()));
    let plan = copies(&library, &[(&source, "Copies/song".to_string())], true);
    let id = library.apply(&plan).id;
    std::fs::remove_file(&source).unwrap();
    std::os::unix::fs::symlink(&track, &source).unwrap();
    assert_asks(&mut library, id, &source, "a link");
}

/// One original was replaced, one is gone, and a file of the batch was edited
/// later: the two questions come one after the other.
#[test]
fn a_replaced_original_beside_a_missing_one_and_a_later_edit() {
    let mut library = Library::open("other-original-questions");
    let sound = short(Flac);
    let bytes = file(Flac, &sound, &Tags::plain());
    let [replaced, gone, tagged] =
        ["a.flac", "b.flac", "tagged.flac"].map(|name| library.file(name, &bytes));
    let files = [
        (replaced.as_path(), "Copies/a".to_string()),
        (gone.as_path(), "Copies/b".to_string()),
    ];
    let mut plan = copies(&library, &files, true);
    let more: Vec<FileChangeDto> = artist_plan(&library.app, &[&tagged], "Batch").changes;
    plan.changes.extend(more);
    let id = library.apply(&plan).id;
    let sound = other(Flac, &sound, Other::AllOfIt);
    save(&replaced, &file(Flac, &sound, &Tags::plain()), false);
    std::fs::remove_file(&gone).unwrap();
    edit_outside(&tagged, TagField::Artist, "Later");
    let before = library.tree();
    assert_asks(&mut library, id, &replaced, "the first question");
    let changed = ("error.plan.changedSinceApplied", tagged.as_path());
    assert_refuses(&mut library, id, WITHOUT_MISSING, changed, "the second one");
    let both = options(UndoMode::KeepChanged, true);
    let done = undo(&mut library.app, id, both, "both answers");
    assert_tree(&library.tree(), &before, "every file stays");
    assert_eq!(sorted_list(&done, "missing"), keys(&[&replaced, &gone]));
    assert_eq!(done["kept"].as_array().unwrap().len(), 1);
}

/// "Undo the others" stops part-way. The copy is there after both attempts.
#[cfg(unix)]
#[test]
fn the_copy_stays_through_an_undo_that_stopped() {
    let mut mixed = Mixed::open("other-original-part-way");
    let id = mixed.apply();
    let source = mixed.path(SOURCE);
    let different = file(Flac, &short(Flac), &Tags::plain());
    save(&source, &different, false);
    let Some(shut) = Shut::folder(&mixed.path("Sorted")) else {
        return;
    };
    let failed = run(&mut mixed.library.app, id, WITHOUT_MISSING).unwrap_err();
    assert_eq!(code(&failed), "error.io", "{failed}");
    drop(shut);
    mixed.library.restart();
    let done = undo(&mut mixed.library.app, id, WITHOUT_MISSING, "again");
    let now = mixed.library.tree();
    for name in [COPY, COPY_LRC] {
        assert_eq!(now.get(name), mixed.applied.get(name), "{name}");
    }
    assert_eq!(now[SOURCE], Entry::File(different));
    assert_eq!(now[SOURCE_LRC], mixed.original[SOURCE_LRC]);
    assert_eq!(sorted_list(&done, "missing"), keys(&[&source]));
}

// ---------------------------------------------------------------------------
// 6. A file whose audio cannot be found
// ---------------------------------------------------------------------------

/// The copy is a sound file, and at the path of the original is something that is
/// none: nothing, no audio, or the tags alone.
#[test]
fn a_file_without_audio_is_not_the_original_of_a_track() {
    let mut each = Each::open("other-original-damaged", short);
    for (format, original) in each.files() {
        let bytes = std::fs::read(&original).unwrap();
        let start = bytes[..20].to_vec();
        let tags = file(format, &Vec::new(), &Tags::plain());
        let junk = vec![0x20; bytes.len()];
        for (what, damaged) in [
            ("an empty file", Vec::new()),
            ("no audio file", junk),
            ("the first bytes", start),
            ("no audio in it", tags),
        ] {
            save(&original, &damaged, false);
            let context = format!("{format:?}, {what}");
            assert_asks(&mut each.library, each.id, &original, &context);
        }
        save(&original, &bytes, false);
    }
    each.removes_every_copy("the originals are back");
}

/// The file had its tags and no audio when it was copied. Two such files have
/// equal audio, which is none, so only the same bytes are the original, also with
/// another time. (TagRex cannot copy a track that does not read at all, so an MP3
/// without a frame is not here.)
#[test]
fn a_file_that_never_had_audio_is_compared_byte_for_byte() {
    let mut library = Library::open("other-original-no-audio");
    for format in [Flac, Vorbis, Opus, Speex, WavPack, Mka] {
        let context = format!("{format:?}");
        let made = |tags| file(format, &Vec::new(), &tags);
        let bytes = made(Tags::plain());
        let source = library.file(&format.file_name(), &bytes);
        let plan = copies(&library, &[(&source, format!("Copies/{format:?}"))], false);
        let id = library.apply(&plan).id;
        let copy = library.dir.join("Copies").join(format.file_name());
        assert_eq!(std::fs::read(&copy).unwrap(), bytes, "{context}");

        for different in [made(Tags::by("Another")), Vec::new()] {
            save(&source, &different, false);
            assert_asks(&mut library, id, &source, &context);
        }
        save(&source, &bytes, false);
        let done = undo(&mut library.app, id, STRICT, &context);
        assert_eq!(done["missing"], json!([]), "{context}");
        assert!(!copy.exists(), "{context}");
        assert_eq!(std::fs::read(&source).unwrap(), bytes, "{context}");
    }
}

// ---------------------------------------------------------------------------
// 7. A batch of an older version
// ---------------------------------------------------------------------------

#[test]
fn a_batch_of_an_older_version_knows_its_originals_too() {
    let mut each = Each::open("other-original-older", short);
    use_the_journal_of_an_older_version(&mut each.library);
    for (n, (format, original)) in each.files().enumerate() {
        let bytes = std::fs::read(&original).unwrap();
        let sound = other(format, &short(format), OTHERS[n % OTHERS.len()]);
        save(&original, &file(format, &sound, &Tags::plain()), false);
        let context = format!("{format:?}");
        assert_asks(&mut each.library, each.id, &original, &context);
        // Untouched, or edited.
        match n % 2 {
            0 => save(&original, &bytes, false),
            _ => save_edited(&original, format, &short(format), None, Edit::Longer),
        }
    }
    each.removes_every_copy("an older batch");
}

#[test]
fn the_copy_of_an_older_batch_can_stay() {
    let mut library = Library::open("other-original-older-stay");
    let sound = short(Mp3);
    let bytes = file(Mp3, &sound, &Tags::plain());
    let [replaced, same] = ["a.mp3", "b.mp3"].map(|name| library.file(name, &bytes));
    library.file("a.lrc", b"[00:01.00]Line\n");
    let files = [
        (replaced.as_path(), "Copies/a".to_string()),
        (same.as_path(), "Copies/b".to_string()),
    ];
    let id = library.apply(&copies(&library, &files, true)).id;
    use_the_journal_of_an_older_version(&mut library);
    let sound = other(Mp3, &sound, Other::Last);
    save(&replaced, &file(Mp3, &sound, &Tags::plain()), false);
    let mut expected = library.tree();
    expected.remove(&native("Copies/b.mp3")).unwrap();
    let done = undo(&mut library.app, id, WITHOUT_MISSING, "older");
    assert_tree(&library.tree(), &expected, "older");
    assert_eq!(sorted_list(&done, "missing"), keys(&[&replaced]));
}

// ---------------------------------------------------------------------------
// 8. What the undo reads
// ---------------------------------------------------------------------------

/// The bytes that this process has read from files, where the system counts them.
fn bytes_read() -> Option<u64> {
    let counts = std::fs::read_to_string("/proc/self/io").ok()?;
    let line = counts.lines().find_map(|line| line.strip_prefix("rchar:"));
    line?.trim().parse().ok()
}

/// The undo of the same copies, with originals that nothing changed, and with
/// originals that were written again. The second one has to read them. The first
/// one reads less by at least three quarters of them. Only Linux counts it; the
/// libraries of one test binary take turns, so no other test reads meanwhile.
#[test]
fn an_original_that_nothing_changed_is_not_read_as_a_whole() {
    const FILES: usize = 4;
    let mut library = Library::open("other-original-read");
    if bytes_read().is_none() {
        eprintln!("skipped: this system does not count what a process reads");
        return;
    }
    let sound = audio(Wav, 1024 * 1024 / 400, 1);
    let bytes = file(Wav, &sound, &Tags::plain());
    let sources: Vec<PathBuf> = (0..FILES)
        .map(|n| library.file(&format!("{n}.wav"), &bytes))
        .collect();
    let mut read = Vec::new();
    for written_again in [false, true] {
        let files: Vec<(&Path, String)> = sources
            .iter()
            .enumerate()
            .map(|(n, path)| (path.as_path(), format!("Copies/{n}")))
            .collect();
        let id = library.apply(&copies(&library, &files, false)).id;
        if written_again {
            for source in &sources {
                save(source, &bytes, false);
            }
        }
        let before = bytes_read().unwrap();
        undo(&mut library.app, id, STRICT, "reading");
        read.push(bytes_read().unwrap() - before);
        assert!(!library.dir.join("Copies").exists());
    }
    let originals = (FILES * bytes.len()) as u64;
    assert!(
        read[0] + originals / 4 * 3 < read[1],
        "read {} bytes with untouched originals and {} with others, of {originals}",
        read[0],
        read[1],
    );
}
