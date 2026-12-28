//! #1084, criterion 4: an apply that a failed write stops leaves every file of the
//! batch as it was, and an undo that a failed write stops can be repeated and then
//! gives the state before the batch. Criterion 2 with them: the error is the one of
//! the write.
//!
//! The write fails at the file size limit of the process, see `write_limit`. The
//! journal is a file too, so one file of each batch is much longer than the
//! journal, and the limit is where only this file gets to it.
//!
//! The files are what one apply and one undo made of them, so that "as before" is
//! about bytes: a rollback writes the tag again, and the padding of a tag that
//! another program wrote can change then.
#![cfg(unix)]

#[path = "../../core/tests/write_limit/mod.rs"]
mod limit;
#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
mod undo_harness;

use std::path::{Path, PathBuf};

use base64::Engine as _;
use lyrics_fixture::*;
use lyrics_harness::*;
use tagrex_commands::{App, AppError, CoverArtDto, PlanDto, SettingsDto};
use tagrex_core::model::{TagBlockKind, TagEngine};
use tagrex_core::plan::PlanError;
use undo_harness::{assert_tree, history, Tree};

/// The length that is added to the long file. The journal must stay shorter.
const LONG: usize = 1_000_000;

fn image_of(len: usize) -> CoverArtDto {
    let data = mka_fixture::jpeg_of_len(1, len);
    CoverArtDto {
        mime: "image/jpeg".to_string(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(data),
        kind: "front".to_string(),
        description: String::new(),
    }
}

/// An MP3 with values in windows-1251 that its ID3v2.3 tag calls Latin-1, and with
/// an APE and an ID3v1 tag that say something else.
fn mp3(audio: &[u8]) -> Vec<u8> {
    let latin1 = |value: &str| [vec![0], cp1251(value)].concat();
    let frames = [
        id3_frame(3, b"TIT2", &latin1(&"Название ".repeat(40))),
        id3_frame(3, b"TPE1", &latin1("Исполнитель")),
        id3_frame(3, b"TXXX", &txxx_utf16("MOOD", &"Mood ".repeat(100))),
    ];
    let text = |key: &str, value: &str| (key.to_string(), value.as_bytes().to_vec(), 0);
    let ape = ape_tag(&[
        text("Title", "Old APE title"),
        text("Album", &"Old APE album ".repeat(30)),
    ]);
    let v1 = id3v1("Old title", "Old artist");
    [id3_tag(3, &frames), audio.to_vec(), ape, v1].concat()
}

fn long_mp3() -> Vec<u8> {
    let audio = mpeg_audio();
    mp3(&audio.repeat(LONG / audio.len()))
}

fn long_flac() -> Vec<u8> {
    let mut bytes = song_bytes(Path::new("a.flac"), None);
    bytes.extend(mka_fixture::audio_bytes(1, LONG));
    bytes
}

fn long_m4a() -> Vec<u8> {
    let mut bytes = song_bytes(Path::new("a.m4a"), None);
    bytes.extend(mp4_box(b"free", &vec![0; LONG]));
    bytes
}

fn long_wav() -> Vec<u8> {
    let format = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 1, 0, 8, 0];
    let body = [
        b"WAVE".to_vec(),
        iff_chunk(b"fmt ", &format, true),
        iff_chunk(b"data", &mka_fixture::audio_bytes(2, LONG), true),
    ];
    iff_chunk(b"RIFF", &body.concat(), true)
}

/// What a batch does to all its files.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    /// A new value, longer than the padding.
    Field,
    Image,
    NoImage,
    Remove(&'static str),
    Revision,
    Encoding,
}

impl Change {
    fn plan(self, app: &App, paths: &[PathBuf]) -> PlanDto {
        let plan = match self {
            Self::Field => {
                let value = "New comment ".repeat(100);
                let edits: Vec<_> = paths
                    .iter()
                    .map(|path| edit(path, "comment", value.trim_end()))
                    .collect();
                app.preview_tag_edits(&edits)
            }
            Self::Image => app.preview_cover_embed(paths, &image_of(5000)),
            Self::NoImage => app.preview_cover_remove(paths),
            Self::Remove(kind) => app.preview_remove_tag_block(paths, kind),
            Self::Revision => {
                app.preview_convert_tag_block(paths, "id3v2", "id3v2", Some("id3v24"))
            }
            Self::Encoding => app.preview_fix_encoding(paths),
        };
        let plan = plan.unwrap();
        assert_eq!(plan.changes.len(), paths.len(), "{self:?}: {plan:?}");
        plan
    }
}

/// A library with a long file among short ones, and a batch that changes them all.
struct Batch {
    library: Library,
    paths: Vec<PathBuf>,
    long: PathBuf,
    plan: PlanDto,
    /// The files without the batch and with it.
    original: Tree,
    applied: Tree,
    /// The history without the batch.
    earlier: Vec<i64>,
}

impl Batch {
    /// `at` is the place of the long file in the order of the plan.
    fn new(name: &str, long: (&str, &[u8]), at: usize, change: Change) -> Self {
        let settings = SettingsDto {
            legacy_code_page: "windows-1251".to_string(),
            ..SettingsDto::default()
        };
        let mut library = Library::open_with(name, settings);
        let ids = matches!(
            change,
            Change::Remove(_) | Change::Revision | Change::Encoding
        );
        let short = |name: &str| match ids {
            true => (format!("{name}.mp3"), mp3(&mpeg_audio())),
            false => {
                let name = format!("{name}.{}", if name == "a" { "mp3" } else { "flac" });
                let bytes = song_bytes(Path::new(&name), None);
                (name, bytes)
            }
        };
        let mut files = vec![short("a"), short("б")];
        files.insert(at, (long.0.to_string(), long.1.to_vec()));
        let mut paths = Vec::new();
        for (name, bytes) in &files {
            paths.push(library.file(name, bytes));
        }
        if change == Change::NoImage {
            let plan = Change::Image.plan(&library.app, &paths);
            library.apply(&plan);
        }
        // See the head of this file.
        let plan = change.plan(&library.app, &paths);
        let id = library.apply(&plan).id;
        library.app.undo(id).unwrap();

        let plan = change.plan(&library.app, &paths);
        let original = library.tree();
        let earlier = history(&library.app);
        let long = library.dir.join(long.0);
        let mut batch = Self {
            library,
            paths,
            long,
            plan,
            original,
            applied: Tree::new(),
            earlier,
        };
        let id = batch.apply().unwrap();
        batch.applied = batch.library.tree();
        batch.library.app.undo(id).unwrap();
        assert_tree(
            &batch.library.tree(),
            &batch.original,
            "an undo gives the same bytes each time",
        );
        for path in &batch.paths {
            let name = key(path.strip_prefix(&batch.library.dir).unwrap());
            assert!(batch.original[&name] != batch.applied[&name], "{name}");
        }
        let journal = std::fs::metadata(batch.library.base.join("journal.sqlite"));
        assert!(journal.unwrap().len() < LONG as u64 / 2, "a long journal");
        batch
    }

    fn apply(&mut self) -> Result<i64, AppError> {
        self.library.app.apply(&self.plan).map(|batch| batch.id)
    }

    fn len_in(&self, tree: &Tree) -> usize {
        match &tree[&key(self.long.strip_prefix(&self.library.dir).unwrap())] {
            Entry::File(bytes) => bytes.len(),
            other => panic!("{other:?}"),
        }
    }

    /// The limits to try for a change of the long file from `from` to `to`: where
    /// the write fails while the limit stays, and where it fails once.
    fn limits(&self, from: &Tree, to: &Tree) -> Vec<(usize, bool)> {
        let (from, to) = (self.len_in(from), self.len_in(to));
        let mut limits = vec![(LONG / 2, true), (to.min(from) - 1, true)];
        if to > from {
            limits.extend([(from, false), ((from + to) / 2, false), (to - 1, false)]);
        }
        limits
    }
}

/// The error of a batch that a write stopped is the one of the write, and it does
/// not say that a file could not be put back.
#[track_caller]
fn assert_cause(error: AppError, context: &str) {
    let AppError::Plan(error) = error else {
        panic!("{context}: {error}");
    };
    let error = match error {
        PlanError::UndoIncomplete { cause, .. } => *cause,
        PlanError::RollbackIncomplete { .. } => panic!("{context}: {error}"),
        error => error,
    };
    assert!(limit::is_cause(&error), "{context}: {error}");
}

/// The batches to fail: a name, the long file, and the change.
fn batches() -> Vec<(&'static str, Vec<u8>, Change)> {
    vec![
        ("long.flac", long_flac(), Change::Field),
        ("long.mp3", long_mp3(), Change::Image),
        ("long.flac", long_flac(), Change::Image),
        ("long.m4a", long_m4a(), Change::Image),
        ("long.wav", long_wav(), Change::Image),
        ("long.mp3", long_mp3(), Change::NoImage),
        ("long.m4a", long_m4a(), Change::NoImage),
        ("long.mp3", long_mp3(), Change::Remove("id3v2")),
        ("long.mp3", long_mp3(), Change::Remove("ape")),
        ("long.mp3", long_mp3(), Change::Revision),
        ("long.mp3", long_mp3(), Change::Encoding),
    ]
}

#[test]
fn c4_an_apply_that_fails_leaves_all_files_as_they_were() {
    limit::alone(
        "c4_an_apply_that_fails_leaves_all_files_as_they_were",
        || {
            let mut stopped = 0;
            for (n, (name, bytes, change)) in batches().into_iter().enumerate() {
                let mut batch = Batch::new("apply", (name, &bytes), n % 3, change);
                for (bytes, once) in batch.limits(&batch.original, &batch.applied) {
                    let context = format!("{change:?}, {name}, {bytes}, once: {once}");
                    let (result, reached) = limit::with(bytes, once, || batch.apply());
                    if !reached {
                        // The write did not need to get there.
                        batch.library.app.undo(result.unwrap()).unwrap();
                        continue;
                    }
                    stopped += 1;
                    let error = result.expect_err(&context);
                    assert_tree(&batch.library.tree(), &batch.original, &context);
                    assert_cause(error, &context);
                    assert_eq!(history(&batch.library.app), batch.earlier, "{context}");
                }
                // The same plan applies when there is room.
                batch.apply().unwrap();
                assert_tree(&batch.library.tree(), &batch.applied, "applied");
            }
            assert!(stopped > 20, "{stopped} batches failed");
        },
    );
}

#[test]
fn c4_an_undo_that_fails_can_be_repeated() {
    limit::alone("c4_an_undo_that_fails_can_be_repeated", || {
        let mut stopped = 0;
        for (n, (name, bytes, change)) in batches().into_iter().enumerate() {
            let mut batch = Batch::new("undo", (name, &bytes), n % 3, change);
            let limits = batch.limits(&batch.applied, &batch.original);
            for (n, (bytes, once)) in limits.into_iter().enumerate() {
                let context = format!("{change:?}, {name}, {bytes}, once: {once}");
                let id = batch.apply().unwrap();
                let undo = |batch: &mut Batch| batch.library.app.undo(id);
                let (result, reached) = limit::with(bytes, once, || undo(&mut batch));
                if reached {
                    stopped += 1;
                    assert_cause(result.expect_err(&context), &context);
                    assert_eq!(history(&batch.library.app)[0], id, "{context}");
                    if !once {
                        // Once more with the cause still there.
                        let (result, _) = limit::with(bytes, once, || undo(&mut batch));
                        assert_cause(result.expect_err(&context), &context);
                    }
                    if n % 2 == 1 {
                        batch.library.restart();
                    }
                    undo(&mut batch).unwrap_or_else(|err| panic!("{context}: {err}"));
                }
                assert_tree(&batch.library.tree(), &batch.original, &context);
                assert_eq!(history(&batch.library.app), batch.earlier, "{context}");
            }
        }
        assert!(stopped > 20, "{stopped} undos failed");
    });
}

/// Every part of the work for one file fails once: the batch removes the ID3v1 and
/// the APE block and the images, and it changes a field and the name. The older
/// blocks then come back as #1085 says.
#[test]
fn c4_an_undo_of_many_changes_that_fails_can_be_repeated() {
    limit::alone(
        "c4_an_undo_of_many_changes_that_fails_can_be_repeated",
        || {
            let mut library = Library::open("many");
            let long = library.file("long.mp3", &long_mp3());
            let short = library.file("a.mp3", &mp3(&mpeg_audio()));
            let paths = [short.clone(), long.clone()];
            let images = library.app.preview_cover_embed(&paths, &image_of(5000));
            library.apply(&images.unwrap());
            let state = |path: &Path| {
                let file = std::fs::read(path).unwrap();
                (
                    TagEngine::read(path).unwrap().tags,
                    TagEngine::read_covers(path).unwrap(),
                    TagEngine::read_block(path, TagBlockKind::Ape).unwrap(),
                    file[file.len() - 128..].escape_ascii().to_string(),
                )
            };
            let before = paths.each_ref().map(|path| state(path));
            let files = paths.each_ref().map(|path| std::fs::read(path).unwrap());
            assert!(before[1].3.starts_with("TAGOld title"));

            let app = &library.app;
            let edits = paths.each_ref().map(|path| edit(path, "title", "New"));
            let mut plan = app.preview_tag_edits(&edits).unwrap();
            for (change, from) in [
                app.preview_remove_tag_block(&paths, "id3v1"),
                app.preview_remove_tag_block(&paths, "ape"),
                app.preview_cover_remove(&paths),
            ]
            .into_iter()
            .flat_map(|more| more.unwrap().changes.into_iter().enumerate())
            {
                let to = &mut plan.changes[change];
                assert_eq!(to.path, from.path);
                to.block_changes.extend(from.block_changes);
                to.cover_change = to.cover_change.take().or(from.cover_change);
            }
            for change in &mut plan.changes {
                change.rename_to = Some(change.path.replace(".mp3", " новое.mp3"));
            }

            let mut stopped = 0;
            for step in 0..8 {
                for (path, bytes) in paths.iter().zip(&files) {
                    put(path, bytes);
                }
                let id = library.apply(&plan).id;
                let applied = library.dir.join("long новое.mp3");
                let applied = std::fs::metadata(applied).unwrap().len() as usize;
                let whole = files[1].len();
                assert!(applied < whole);
                let bytes = applied + (whole - applied) * step / 8;
                let context = format!("{bytes} of {applied} to {whole}");
                let (result, reached) =
                    limit::with(bytes, false, || library.app.undo(id).map(drop));
                if reached {
                    stopped += 1;
                    assert_cause(result.expect_err(&context), &context);
                    library
                        .app
                        .undo(id)
                        .unwrap_or_else(|err| panic!("{context}: the second undo: {err}"));
                }
                for (path, before) in paths.iter().zip(&before) {
                    assert_eq!(state(path), *before, "{context}: {}", path.display());
                }
                assert_eq!(library.tree().len(), 2, "{context}");
            }
            assert!(stopped >= 4, "{stopped} undos failed");
        },
    );
}
