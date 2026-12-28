//! #1083: a batch wrote into a file and left it at a path, and later another file
//! was saved there. The undo writes into it without a question only when its audio
//! is the audio that the file had after the batch. The numbers in the comments are
//! the acceptance criteria of the issue.
//!
//! Most tests have one batch that changes a file of every format, renamed or not,
//! and a `mate` that nobody touches. The files are made from bytes in
//! `audio_harness`: the same audio with other tags, or other audio with the values
//! that the batch wrote. What must be on the disk after an undo is what the undo of
//! the same batch leaves with every file in its place, except for the files that
//! the test replaced: those have the bytes that the test gave them.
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
use lyrics_fixture::{ape_tag_at_end, id3v1};
use lyrics_harness::*;
use serde_json::{json, Value};
use tagrex_commands::PlanDto;
use tagrex_core::model::{CoverArt, TagEngine, TagField};
use tagrex_core::plan::{UndoMode, UndoOptions};
use undo_harness::*;
use Write::*;

const CHANGED: &str = "error.plan.changedSinceApplied";
const OLD_ARTIST: &str = "Old artist";

/// The undo asks about `path`, where the file is now, and changes nothing.
#[track_caller]
fn assert_asks(library: &mut Library, id: i64, options: UndoOptions, path: &Path, context: &str) {
    assert_refuses(library, id, options, (CHANGED, path), context);
}

/// The `[path, field]` pairs of `kept`, sorted: the issue gives them no order. A
/// pair that is there twice stays there twice.
fn kept(answer: &Value) -> Pairs {
    let list = answer["kept"].as_array().unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_string();
    let mut kept: Pairs = list
        .iter()
        .map(|one| (text(&one["path"]), text(&one["field"])))
        .collect();
    kept.sort();
    kept
}

// ---------------------------------------------------------------------------
// The batch and the files
// ---------------------------------------------------------------------------

/// What the batch does to each file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Write {
    /// It removes the tag block that the format is usually tagged with.
    Block,
    Artist,
    Cover,
    /// Two parts of one change.
    ArtistAndCover,
    /// It writes nothing, and only renames.
    Nothing,
}

const WRITES: [Write; 4] = [Block, Artist, Cover, ArtistAndCover];

impl Write {
    fn artist(self) -> bool {
        matches!(self, Artist | ArtistAndCover)
    }

    fn cover(self) -> bool {
        matches!(self, Cover | ArtistAndCover)
    }

    /// What `kept` names for a file.
    fn fields(self) -> &'static [&'static str] {
        match self {
            Block => &["tag_blocks"],
            Artist => &["artist"],
            Cover => &["cover"],
            ArtistAndCover => &["artist", "cover"],
            Nothing => &[],
        }
    }
}

fn block_of(format: Format) -> &'static str {
    match format {
        Mp3 | Aac | Aiff | Wav => "id3v2",
        Flac | Vorbis | Opus | Speex => "vorbis",
        M4a => "mp4",
        Musepack7 | Musepack8 | MonkeysAudio | WavPack => "ape",
        Mka => "matroska",
    }
}

/// The tags of each file before the batch.
fn before() -> Tags {
    Tags::by(OLD_ARTIST)
}

#[derive(Debug, Clone)]
struct One {
    format: Format,
    old: PathBuf,
    /// Where the batch left it.
    new: PathBuf,
    /// The images that the batch left in it.
    covers: Vec<CoverArt>,
}

struct Batch {
    library: Library,
    write: Write,
    renamed: bool,
    audio: fn(Format) -> Audio,
    id: i64,
    files: Vec<One>,
    /// Two more files of the batch, below `Locked`: the old and the new name.
    mates: Vec<(PathBuf, PathBuf)>,
    plan: PlanDto,
    original: Tree,
    applied: Tree,
    /// The library after an undo with every file in its place.
    undone: Tree,
}

const MATES: [&str; 2] = ["mate.flac", "ё mate.flac"];

impl Batch {
    fn open(name: &str, write: Write, renamed: bool) -> Self {
        Self::with_audio(name, write, renamed, short)
    }

    fn with_audio(name: &str, write: Write, renamed: bool, audio: fn(Format) -> Audio) -> Self {
        let name = format!("in-place-{name}-{write:?}-{renamed}");
        let library = Library::open(&name);
        let paths = save_each(&library, &before(), audio);
        let mates: Vec<(PathBuf, PathBuf)> = MATES
            .iter()
            .map(|name| {
                let old = library.dir.join("Locked").join(name);
                put(&old, &file(Flac, &short(Flac), &before()));
                let stem = key(Path::new(old.file_stem().unwrap()));
                let new = old.with_file_name(format!("{stem} new.flac"));
                (old, new)
            })
            .collect();
        let original = library.tree();
        let app = &library.app;

        let mut plan = renames_with_artist(app, &mates, "Batch");
        let covers = app.preview_cover_embed(&paths, &cover()).unwrap().changes;
        let mut files = Vec::new();
        for ((format, path), cover) in FORMATS.into_iter().zip(&paths).zip(covers) {
            let new = match renamed {
                true => path.with_file_name(format!("{format:?} нов.{}", format.extension())),
                false => path.clone(),
            };
            let mut change = match write {
                Block => {
                    let one = std::slice::from_ref(path);
                    let mut removal = app.preview_remove_tag_block(one, block_of(format));
                    removal.as_mut().unwrap().changes.remove(0)
                }
                _ => artist_plan(app, &[path], "Batch").changes.remove(0),
            };
            if !write.artist() {
                change.tag_changes.clear();
            }
            if write.cover() {
                assert_eq!(cover.path, change.path);
                change.cover_change = cover.cover_change;
            }
            if renamed {
                change.rename_to = Some(key(&new));
            }
            assert_eq!(change.block_changes.len(), usize::from(write == Block));
            plan.changes.push(change);
            files.push(One {
                format,
                old: path.clone(),
                new,
                covers: Vec::new(),
            });
        }
        let mut batch = Self {
            library,
            write,
            renamed,
            audio,
            id: 0,
            files,
            mates,
            plan,
            original,
            applied: Tree::new(),
            undone: Tree::new(),
        };
        batch.apply();
        batch.applied = batch.library.tree();
        for one in &mut batch.files {
            one.covers = TagEngine::read_covers(&one.new).unwrap();
            assert_eq!(one.covers.len(), usize::from(write.cover()));
            let left = match write {
                Block => None,
                write if write.artist() => Some("Batch"),
                _ => Some(OLD_ARTIST),
            };
            assert_eq!(artist(&one.new).as_deref(), left, "{:?}", one.format);
        }
        batch.library.app.undo(batch.id).unwrap();
        batch.undone = batch.library.tree();
        for one in &batch.files {
            assert_eq!(artist(&one.old).as_deref(), Some(OLD_ARTIST));
        }
        batch.apply();
        batch
    }

    /// Put the original files back and apply the plan.
    fn apply(&mut self) {
        let names: Vec<&PathBuf> = self
            .files
            .iter()
            .map(|one| &one.new)
            .chain(self.mates.iter().map(|(_, new)| new))
            .collect();
        for path in names.into_iter().filter(|path| path.is_file()) {
            std::fs::remove_file(path).unwrap();
        }
        for (name, entry) in &self.original {
            if let Entry::File(bytes) = entry {
                std::fs::write(self.library.dir.join(name), bytes).unwrap();
            }
        }
        self.id = self.library.apply(&self.plan).id;
    }

    fn context(&self) -> String {
        format!("{:?}, renamed: {}", self.write, self.renamed)
    }

    fn each(&self) -> Vec<One> {
        self.files.clone()
    }

    fn left(&self, one: &One) -> Vec<u8> {
        let name = one.new.strip_prefix(&self.library.dir).unwrap();
        match &self.applied[&key(name)] {
            Entry::File(bytes) => bytes.clone(),
            other => panic!("{other:?}"),
        }
    }

    /// Other tags with the values that the batch left in the file.
    fn values_of_the_batch(&self) -> Tags {
        match self.write {
            Block => Tags::default(),
            write => Tags {
                title: Some("Another"),
                artist: Some(if write.artist() { "Batch" } else { "Someone" }),
                ..Tags::default()
            },
        }
    }

    /// `audio` with `tags`, and with images.
    fn made(&self, one: &One, audio: &Audio, tags: &Tags, covers: &[CoverArt]) -> Vec<u8> {
        let path = self.library.base.join("made").join(one.format.file_name());
        put(&path, &file(one.format, audio, tags));
        if !covers.is_empty() {
            TagEngine::write_covers(&path, covers).unwrap();
        }
        std::fs::read(path).unwrap()
    }

    /// A different file whose changed parts read as the batch left them, by chance.
    fn equal_by_chance(&self, one: &One, how: Other) -> Vec<u8> {
        let audio = other(one.format, &(self.audio)(one.format), how);
        self.made(one, &audio, &self.values_of_the_batch(), &one.covers)
    }

    /// A different file whose changed parts read as nothing that the batch knows.
    fn with_other_values(&self, one: &One) -> Vec<u8> {
        let audio = other(one.format, &(self.audio)(one.format), Other::AllOfIt);
        let tags = Tags {
            title: Some("Another"),
            ..Tags::by("Someone")
        };
        let image = [image()];
        let covers: &[CoverArt] = if self.write.cover() { &image } else { &[] };
        self.made(one, &audio, &tags, covers)
    }

    /// The library after an undo that left `bytes` in some of the files.
    fn undone_but(&self, replaced: &[(One, Vec<u8>)]) -> Tree {
        let mut tree = self.undone.clone();
        for (one, bytes) in replaced {
            let name = key(one.old.strip_prefix(&self.library.dir).unwrap());
            assert!(tree.insert(name, Entry::File(bytes.clone())).is_some());
        }
        tree
    }

    /// The undo runs without a question and leaves every file as it was before the
    /// batch.
    #[track_caller]
    fn is_undone_in_full(&mut self, context: &str) {
        let done = undo(&mut self.library.app, self.id, STRICT, context);
        assert_tree(&self.library.tree(), &self.undone, context);
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(done["missing"], json!([]), "{context}");
        assert_eq!(history(&self.library.app), [0i64; 0], "{context}");
        assert_eq!(self.library.app.redo_count(), 1, "{context}");
    }

    fn mates_are_undone(&self) {
        for (old, new) in &self.mates {
            assert_eq!(artist(old).as_deref(), Some(OLD_ARTIST));
            assert!(!new.exists());
        }
    }
}

/// Save a file over another one at `path`, with a time that differs.
fn save(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
    set_modified(path, later());
}

/// Each kind of write, with a rename and without one, each second one after a
/// restart (criterion 9).
fn each_batch(name: &str, mut test: impl FnMut(&mut Batch, &str)) {
    for first_renamed in [false, true] {
        half_of_them(name, first_renamed, &mut test);
    }
}

/// Each kind of write once: the first and the third one with the other answer to
/// "renamed" than the second and the fourth one. A batch over all the formats takes
/// time, so only the main tests have both halves.
fn half_of_them(name: &str, first_renamed: bool, mut test: impl FnMut(&mut Batch, &str)) {
    for (n, write) in WRITES.into_iter().enumerate() {
        let renamed = (n % 2 == 0) == first_renamed;
        let restart = n < 2;
        let mut batch = Batch::open(name, write, renamed);
        if restart {
            batch.library.restart();
        }
        let context = format!("{}, restart: {restart}", batch.context());
        test(&mut batch, &context);
    }
}

// ---------------------------------------------------------------------------
// 1 and 6. A different file is never written without a question
// ---------------------------------------------------------------------------

/// Each file alone, and then the file of the batch is back.
#[test]
fn a_different_file_with_equal_values_is_asked_about() {
    each_batch("equal", |batch, context| {
        for (n, one) in batch.each().into_iter().enumerate() {
            let context = format!("{:?}, {context}", one.format);
            let how = OTHERS[n % OTHERS.len()];
            save(&one.new, &batch.equal_by_chance(&one, how));
            let (library, id) = (&mut batch.library, batch.id);
            assert_asks(library, id, STRICT, &one.new, &context);
            if n == 0 {
                // And again: the first question left nothing behind.
                assert_asks(library, id, STRICT, &one.new, &context);
            }
            save(&one.new, &batch.left(&one));
        }
        batch.is_undone_in_full(&format!("{context}, the files are back"));
    });
}

#[test]
fn a_different_file_with_other_values_is_asked_about() {
    half_of_them("other", true, |batch, context| {
        for one in batch.each() {
            let context = format!("{:?}, {context}", one.format);
            save(&one.new, &batch.with_other_values(&one));
            assert_asks(&mut batch.library, batch.id, STRICT, &one.new, &context);
            save(&one.new, &batch.left(&one));
        }
    });
}

/// Each way in which the audio can differ, in each format.
#[test]
fn any_other_audio_is_a_different_file() {
    let mut batch = Batch::open("audio", Artist, false);
    for how in OTHERS {
        for (n, one) in batch.each().into_iter().enumerate() {
            let context = format!("{:?}, {how:?}", one.format);
            save(&one.new, &batch.equal_by_chance(&one, how));
            if n % 2 == 0 {
                // A file that was moved here has a time of the past.
                set_modified(&one.new, long_ago());
            }
            assert_asks(&mut batch.library, batch.id, STRICT, &one.new, &context);
            save(&one.new, &batch.left(&one));
        }
    }
    batch.is_undone_in_full("the files are back");
}

/// Two files over 200 KB with the same start, the same end and the same length.
#[test]
fn one_byte_in_the_middle_of_a_long_file_is_another_file() {
    let mut batch = Batch::with_audio("long", Artist, false, long);
    for one in batch.each() {
        let left = batch.left(&one);
        assert!(left.len() > 200 * 1024);
        // The bytes that the batch left, with one of them changed.
        let sound = long(one.format);
        let part = &sound[sound.len() / 2];
        let mut bytes = left.clone();
        let at = bytes
            .windows(part.len())
            .position(|bytes| bytes == part)
            .unwrap();
        bytes[at + part.len() / 2] ^= 0x40;
        save(&one.new, &bytes);
        let refused = match run(&mut batch.library.app, batch.id, STRICT) {
            Err(refused) => refused,
            Ok(_) => panic!("{:?}: undone without a question", one.format),
        };
        assert_eq!(code(&refused), CHANGED);
        assert_eq!(refused["message"]["args"]["path"], key(&one.new));
        assert_eq!(std::fs::read(&one.new).unwrap(), bytes, "{:?}", one.format);
        // The same audio, at another place in the file.
        save_edited(&one.new, one.format, &sound, Some("Batch"), Edit::Longer);
    }
    let done = undo(&mut batch.library.app, batch.id, STRICT, "longer tags");
    assert_eq!(done["kept"], json!([]));
    for one in &batch.files {
        assert_eq!(artist(&one.old).as_deref(), Some(OLD_ARTIST));
    }
}

/// What is there now is no audio file, or one of another format.
#[test]
fn a_file_without_the_audio_is_asked_about_and_can_be_kept() {
    half_of_them("damaged", false, |batch, context| {
        let mut replaced = Vec::new();
        for (n, one) in batch.each().into_iter().enumerate() {
            let next = FORMATS[(n + 1) % FORMATS.len()];
            let tags = batch.values_of_the_batch();
            // The image that the batch wrote, or the file would read as before it.
            let another_format = {
                let path = batch.library.base.join("made").join("another format");
                put(&path, &file(next, &short(next), &tags));
                if batch.write.cover() {
                    TagEngine::write_covers(&path, &one.covers).unwrap();
                }
                std::fs::read(path).unwrap()
            };
            let left = batch.left(&one);
            let no_audio = match (batch.write, ape_tag_at_end(&left)) {
                // The start of the file. Some formats read with their first bytes
                // alone, so the tag at the end stays, with the image in it.
                (Cover, Some((tag, _))) => [&left[..40], &left[tag..]].concat(),
                (Cover, None) => left[..40].to_vec(),
                _ => file(one.format, &Vec::new(), &tags),
            };
            let cases = [
                no_audio,
                another_format,
                b"the only copy of something else".to_vec(),
                Vec::new(),
            ];
            for (what, bytes) in cases.iter().enumerate() {
                let context = format!("{:?}, case {what}, {context}", one.format);
                save(&one.new, bytes);
                if batch.write == Cover {
                    // A file that reads without an image reads as before the batch,
                    // and is not asked about (criterion 5).
                    let covers = TagEngine::read_covers(&one.new);
                    assert!(!covers.is_ok_and(|covers| covers.is_empty()), "{context}");
                }
                assert_asks(&mut batch.library, batch.id, STRICT, &one.new, &context);
            }
            save(&one.new, &left);
            replaced.push((one, cases[n % cases.len()].clone()));
        }
        for (one, bytes) in &replaced {
            save(&one.new, bytes);
        }
        let done = undo(&mut batch.library.app, batch.id, KEEP, context);
        let expected = batch.undone_but(&replaced);
        assert_tree(&batch.library.tree(), &expected, context);
        let fields = batch.write.fields().len();
        assert_eq!(kept(&done).len(), fields * replaced.len(), "{context}");
    });
}

/// The other blocks of an MP3: the batch removes the ID3v1 tag, or makes an APE
/// tag of it, alone or beside a new artist and image.
#[test]
fn a_different_mp3_does_not_get_the_removed_id3v1_tag() {
    let v1 = id3v1("Old title", OLD_ARTIST);
    let bytes = [file(Mp3, &short(Mp3), &before()), v1.clone()].concat();
    for (convert, more) in [(false, false), (true, false), (false, true)] {
        for renamed in [false, true] {
            let context = format!("convert: {convert}, more: {more}, renamed: {renamed}");
            let mut library = Library::open("in-place-v1");
            let old = library.file("Песня.mp3", &bytes);
            let mate = library.file("mate.mp3", &bytes);
            let one = std::slice::from_ref(&old);
            let app = &library.app;
            let mut plan = match convert {
                true => app.preview_convert_tag_block(one, "id3v1", "ape", None),
                false => app.preview_remove_tag_block(one, "id3v1"),
            }
            .unwrap();
            if more {
                let tags = artist_plan(app, &[&old], "Batch").changes.remove(0);
                plan.changes[0].tag_changes = tags.tag_changes;
                let image = app.preview_cover_embed(one, &cover()).unwrap();
                plan.changes[0].cover_change = image.changes[0].cover_change.clone();
            }
            let new = match renamed {
                true => library.dir.join("Björk - Song.mp3"),
                false => old.clone(),
            };
            if renamed {
                plan.changes[0].rename_to = Some(key(&new));
            }
            let mates = artist_plan(app, &[&mate], "Batch").changes;
            plan.changes.extend(mates);
            let id = library.apply(&plan).id;
            library.restart();
            let left = std::fs::read(&new).unwrap();
            assert!(!left.ends_with(&v1));

            // All the tags that the batch left, around other audio.
            let sound = short(Mp3).concat();
            let first = &sound[..413];
            let at = left.windows(413).position(|part| part == first).unwrap();
            let mut different = left.clone();
            different[at + 7] ^= 0x40;
            save(&new, &different);
            assert_asks(&mut library, id, STRICT, &new, &context);

            let done = undo(&mut library.app, id, KEEP, &context);
            assert_eq!(std::fs::read(&old).unwrap(), different, "{context}");
            assert_eq!(new.exists(), !renamed, "{context}");
            assert_eq!(artist(&mate).as_deref(), Some(OLD_ARTIST));
            let fields: &[&str] = match more {
                true => &["artist", "cover", "tag_blocks"],
                false => &["tag_blocks"],
            };
            let named = fields.iter().map(|field| (key(&old), field.to_string()));
            assert_eq!(kept(&done), named.collect::<Pairs>(), "{context}");
        }
    }
}

/// Beside every other kind of change of one batch.
#[test]
fn a_different_file_in_a_batch_of_every_kind() {
    let mut mixed = Mixed::open("in-place-mixed");
    let cases = [
        (TAGGED, "artist"),
        (BOTH, "artist"),
        (TRACK, "cover"),
        (COVER, "cover"),
    ];
    for (new, field_name) in cases {
        let id = mixed.apply();
        let path = mixed.path(new);
        let moved = mixed.files.iter().find(|file| file.new == path).unwrap();
        let old = moved.old.clone();
        let covers = TagEngine::read_covers(&path).unwrap();
        let format = if new == BOTH { Mp3 } else { Flac };
        save(&path, &file(format, &short(format), &Tags::by("Batch")));
        if field_name == "cover" {
            TagEngine::write_covers(&path, &covers).unwrap();
            set_modified(&path, later());
        }
        let bytes = std::fs::read(&path).unwrap();
        assert_asks(&mut mixed.library, id, STRICT, &path, new);
        let done = undo(&mut mixed.library.app, id, KEEP, new);
        let mut expected = mixed.undone.clone();
        let old_name = native(&key(old.strip_prefix(&mixed.library.dir).unwrap()));
        expected.insert(old_name, Entry::File(bytes));
        assert_tree(&mixed.library.tree(), &expected, new);
        assert_eq!(kept(&done), [(key(&old), field_name.to_string())]);
        assert_eq!(renamed_tracks(&done), mixed.track_renames(&[]));
    }
}

/// A redo makes a new batch, which knows its files as well.
#[test]
fn a_batch_made_by_a_redo_asks_too() {
    half_of_them("redo", false, |batch, context| {
        batch.library.app.undo(batch.id).unwrap();
        let redone = batch.library.app.redo_with(&mut |_| {}).unwrap();
        assert!(redone.is_some());
        batch.id = history(&batch.library.app)[0];
        let one = batch.files[5].clone();
        save(&one.new, &batch.equal_by_chance(&one, Other::AllOfIt));
        assert_asks(&mut batch.library, batch.id, STRICT, &one.new, context);
    });
}

/// A file was replaced between two batches. The newer one is of the file that is
/// there now, and the older one is not.
#[test]
fn the_batch_before_the_replacement_asks_and_the_one_after_it_does_not() {
    for replaced in [true, false] {
        let mut library = Library::open(&format!("in-place-two-{replaced}"));
        let paths = save_each(&library, &before(), short);
        let all: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let first = library.apply(&artist_plan(&library.app, &all, "Batch")).id;
        if replaced {
            for (format, path) in FORMATS.iter().zip(&paths) {
                let sound = other(*format, &short(*format), Other::Middle);
                save(path, &file(*format, &sound, &Tags::by("Batch")));
            }
        }
        let edits: Vec<_> = paths
            .iter()
            .map(|path| edit(path, "title", "New"))
            .collect();
        let plan = library.app.preview_tag_edits(&edits).unwrap();
        let second = library.apply(&plan).id;
        let done = undo(&mut library.app, second, STRICT, "the newer batch");
        assert_eq!(done["kept"], json!([]));
        assert_eq!(history(&library.app), [first]);
        if replaced {
            // Any of them: the issue does not say which one is named.
            let bytes = library.tree();
            let refused = run(&mut library.app, first, STRICT).unwrap_err();
            assert_eq!(code(&refused), CHANGED);
            let named = &refused["message"]["args"]["path"];
            assert!(paths.iter().any(|path| *named == key(path)), "{refused}");
            assert_tree(&library.tree(), &bytes, "the older batch");
        } else {
            undo(&mut library.app, first, STRICT, "the older batch");
            for path in &paths {
                assert_eq!(artist(path).as_deref(), Some(OLD_ARTIST));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2 and 3. The answers to the question
// ---------------------------------------------------------------------------

/// Every second file was replaced, and then the others.
#[test]
fn undo_the_untouched_writes_nothing_into_the_different_file() {
    for odd in [0, 1] {
        half_of_them(&format!("keep-{odd}"), odd == 1, |batch, context| {
            let mut replaced = Vec::new();
            for (n, one) in batch.each().into_iter().enumerate() {
                if n % 2 != odd {
                    continue;
                }
                let bytes = match n % 4 < 2 {
                    true => batch.equal_by_chance(&one, OTHERS[n % OTHERS.len()]),
                    false => batch.with_other_values(&one),
                };
                std::fs::write(&one.new, &bytes).unwrap();
                set_modified(&one.new, long_ago());
                replaced.push((one, bytes));
            }
            let done = undo(&mut batch.library.app, batch.id, KEEP, context);
            // Also: a renamed file has its old name back, and only that.
            let expected = batch.undone_but(&replaced);
            assert_tree(&batch.library.tree(), &expected, context);
            let mut named = Pairs::new();
            for (one, _) in &replaced {
                assert_eq!(modified(&one.old), long_ago(), "{context}: written");
                let fields = batch.write.fields().iter();
                named.extend(fields.map(|field| (key(&one.old), field.to_string())));
            }
            named.sort();
            assert_eq!(kept(&done), named, "{context}");
            assert_eq!(done["missing"], json!([]), "{context}");
            let mut names: Pairs = batch
                .mates
                .iter()
                .map(|(old, new)| (key(new), key(old)))
                .collect();
            if batch.renamed {
                let files = batch.files.iter();
                names.extend(files.map(|one| (key(&one.new), key(&one.old))));
            }
            names.sort();
            assert_eq!(renamed_tracks(&done), names, "{context}");
            assert_eq!(history(&batch.library.app), [0i64; 0], "{context}");
            assert_eq!(batch.library.app.redo_count(), 0, "{context}");
            assert!(batch.library.app.redo_with(&mut |_| {}).unwrap().is_none());
        });
    }
}

/// One field reads as the batch left it, one as before the batch, and one as
/// neither. All are named.
#[test]
fn every_field_of_the_change_is_named() {
    let mut library = Library::open("in-place-fields");
    let path = library.file("song.m4a", &file(M4a, &short(M4a), &before()));
    let edits = [
        edit(&path, "artist", "Batch"),
        edit(&path, "album", "Batch album"),
        edit(&path, "title", "Batch title"),
    ];
    let plan = library.app.preview_tag_edits(&edits).unwrap();
    let id = library.apply(&plan).id;
    let sound = other(M4a, &short(M4a), Other::AllOfIt);
    let bytes = file(M4a, &sound, &Tags::by("Batch"));
    save(&path, &bytes);
    let done = undo(&mut library.app, id, KEEP, "fields");
    let named = ["album", "artist", "title"].map(|field| (key(&path), field.to_string()));
    assert_eq!(kept(&done), named);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[test]
fn undo_all_writes_into_the_different_file() {
    half_of_them("overwrite", true, |batch, context| {
        for (n, one) in batch.each().into_iter().enumerate() {
            let bytes = match n % 2 {
                0 => batch.equal_by_chance(&one, Other::AllOfIt),
                _ => batch.with_other_values(&one),
            };
            save(&one.new, &bytes);
        }
        let done = undo(&mut batch.library.app, batch.id, OVERWRITE, context);
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(history(&batch.library.app), [0i64; 0], "{context}");
        batch.mates_are_undone();
        for one in &batch.files {
            let context = format!("{:?}, {context}", one.format);
            if batch.write != Cover {
                let artist = artist(&one.old);
                assert_eq!(artist.as_deref(), Some(OLD_ARTIST), "{context}");
            }
            if batch.write == Block {
                let title = field(&one.old, &TagField::Title);
                assert_eq!(title.as_deref(), Some("Seed Title"), "{context}");
            } else {
                assert_eq!(TagEngine::read_covers(&one.old).unwrap(), []);
                // The rest of the file is its own.
                let title = field(&one.old, &TagField::Title);
                assert_eq!(title.as_deref(), Some("Another"), "{context}");
            }
            let sound = other(one.format, &short(one.format), Other::AllOfIt);
            assert_has_audio(&one.old, &sound, &context);
        }
    });
}

#[track_caller]
fn assert_has_audio(path: &Path, audio: &Audio, context: &str) {
    let bytes = std::fs::read(path).unwrap();
    for frame in audio {
        let found = bytes.windows(frame.len()).any(|part| part == frame);
        assert!(found, "{context}: a frame of audio is not there");
    }
}

// ---------------------------------------------------------------------------
// 4. The file of the batch, edited with another program
// ---------------------------------------------------------------------------

/// Every value that the batch wrote is as it left it. An image that another program
/// added is a later edit where the batch wrote one, and a removed tag block that has
/// tags again is not a case that the issue names, so those two are not here.
#[test]
fn an_edit_around_the_same_audio_is_not_asked_about() {
    let cases = [
        (Edit::Longer, ArtistAndCover),
        (Edit::Shorter, ArtistAndCover),
        (Edit::Padding, ArtistAndCover),
        (Edit::Blocks, ArtistAndCover),
        (Edit::Image, Artist),
        (Edit::Longer, Artist),
        (Edit::Blocks, Block),
        (Edit::Nothing, Block),
    ];
    for (n, (how, write)) in cases.into_iter().enumerate() {
        let mut batch = Batch::open(&format!("edited-{how:?}"), write, n % 2 == 1);
        let context = format!("{how:?}, {}", batch.context());
        for one in batch.each() {
            let sound = short(one.format);
            if how == Edit::Nothing {
                save_edited(&one.new, one.format, &sound, None, how);
            } else if write == Block {
                let tags = Tags {
                    more: true,
                    ..Tags::default()
                };
                save(&one.new, &file(one.format, &sound, &tags));
            } else {
                save_edited(&one.new, one.format, &sound, Some("Batch"), how);
                if write.cover() {
                    TagEngine::write_covers(&one.new, &one.covers).unwrap();
                    set_modified(&one.new, later());
                }
            }
        }
        if n % 4 < 2 {
            batch.library.restart();
        }
        let done = undo(&mut batch.library.app, batch.id, STRICT, &context);
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(history(&batch.library.app), [0i64; 0], "{context}");
        batch.mates_are_undone();
        for one in &batch.files {
            let context = format!("{:?}, {context}", one.format);
            assert_eq!(artist(&one.old).as_deref(), Some(OLD_ARTIST), "{context}");
            assert_eq!(one.new.exists(), !batch.renamed, "{context}");
            assert_has_audio(&one.old, &short(one.format), &context);
            let covers = TagEngine::read_covers(&one.old).unwrap();
            let others = usize::from(how == Edit::Image);
            assert_eq!(covers.len(), others, "{context}");
            let title = field(&one.old, &TagField::Title);
            let kept = (how != Edit::Shorter).then_some("Seed Title");
            assert_eq!(title.as_deref(), kept, "{context}");
        }
    }
}

/// The other program changed the artist too, which the batch wrote. Only that is
/// asked about: the image of the batch goes.
#[test]
fn only_a_changed_value_of_the_same_file_is_asked_about() {
    let mut batch = Batch::open("value", ArtistAndCover, true);
    for one in batch.each() {
        let sound = short(one.format);
        save_edited(&one.new, one.format, &sound, Some("Later"), Edit::Longer);
        TagEngine::write_covers(&one.new, &one.covers).unwrap();
        let (library, id) = (&mut batch.library, batch.id);
        let context = format!("{:?}", one.format);
        assert_asks(library, id, STRICT, &one.new, &context);
        save(&one.new, &batch.left(&one));
    }
    for one in batch.each() {
        let sound = short(one.format);
        save_edited(&one.new, one.format, &sound, Some("Later"), Edit::Longer);
        TagEngine::write_covers(&one.new, &one.covers).unwrap();
    }
    let done = undo(&mut batch.library.app, batch.id, KEEP, "a later artist");
    let mut named: Pairs = Vec::new();
    for one in &batch.files {
        named.push((key(&one.old), "artist".to_string()));
        assert_eq!(artist(&one.old).as_deref(), Some("Later"));
        assert_eq!(TagEngine::read_covers(&one.old).unwrap(), []);
    }
    named.sort();
    assert_eq!(kept(&done), named);
}

/// A file in which no audio is found can be written by a batch. Nothing changed it
/// since, so its undo is that of today.
#[test]
fn an_untouched_file_without_audio_is_undone() {
    let mut library = Library::open("in-place-no-audio");
    let formats = [
        Vorbis,
        Opus,
        Speex,
        M4a,
        Aiff,
        Musepack7,
        Musepack8,
        MonkeysAudio,
        Mka,
    ];
    let paths = formats.map(|format| {
        let bytes = file(format, &Vec::new(), &before());
        library.file(&format.file_name(), &bytes)
    });
    let all: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let plan = artist_plan(&library.app, &all, "Batch");
    let id = library.apply(&plan).id;
    library.restart();
    let done = undo(&mut library.app, id, STRICT, "no audio");
    assert_eq!(done["kept"], json!([]));
    for path in &paths {
        assert_eq!(artist(path).as_deref(), Some(OLD_ARTIST));
    }
}

// ---------------------------------------------------------------------------
// 5. Nothing to put back
// ---------------------------------------------------------------------------

/// What the batch wrote reads as before it, in a different file and in the file of
/// the batch.
#[test]
fn a_file_that_reads_as_before_the_batch_is_not_written() {
    for (options, first_renamed) in [(STRICT, false), (STRICT, true), (KEEP, false)] {
        let name = format!("before-{:?}", options.mode);
        half_of_them(&name, first_renamed, |batch, context| {
            let mut saved = Vec::new();
            for (n, one) in batch.each().into_iter().enumerate() {
                let sound = match n % 3 {
                    0 => short(one.format),
                    n => other(one.format, &short(one.format), OTHERS[n]),
                };
                let tags = match batch.write {
                    // The block is as it was, in all its fields.
                    Block => before(),
                    _ => Tags {
                        title: Some("Another"),
                        note: 700,
                        ..before()
                    },
                };
                let bytes = file(one.format, &sound, &tags);
                std::fs::write(&one.new, &bytes).unwrap();
                set_modified(&one.new, long_ago());
                saved.push((one, bytes));
            }
            let done = undo(&mut batch.library.app, batch.id, options, context);
            let expected = batch.undone_but(&saved);
            assert_tree(&batch.library.tree(), &expected, context);
            assert_eq!(done["kept"], json!([]), "{context}");
            assert_eq!(done["missing"], json!([]), "{context}");
            assert_eq!(history(&batch.library.app), [0i64; 0], "{context}");
            for (one, _) in &saved {
                let written = modified(&one.old) != long_ago();
                assert!(!written, "{context}: {:?} is written", one.format);
            }
        });
    }
}

/// One of the two parts reads as before the batch, and the other as it left it.
#[test]
fn a_different_file_that_reads_as_before_in_part_is_asked_about() {
    for with_cover in [true, false] {
        let mut batch = Batch::open(&format!("part-{with_cover}"), ArtistAndCover, false);
        let mut saved = Vec::new();
        for one in batch.each() {
            let sound = other(one.format, &short(one.format), Other::Last);
            let bytes = match with_cover {
                true => batch.made(&one, &sound, &before(), &one.covers),
                false => batch.made(&one, &sound, &Tags::by("Batch"), &[]),
            };
            let context = format!("{:?}, the cover differs: {with_cover}", one.format);
            save(&one.new, &bytes);
            assert_asks(&mut batch.library, batch.id, STRICT, &one.new, &context);
            save(&one.new, &batch.left(&one));
            saved.push((one, bytes));
        }
        for (one, bytes) in &saved {
            save(&one.new, bytes);
        }
        let done = undo(&mut batch.library.app, batch.id, KEEP, "in part");
        let expected = batch.undone_but(&saved);
        assert_tree(&batch.library.tree(), &expected, "in part");
        assert_eq!(kept(&done).len(), 2 * saved.len());
    }
}

// ---------------------------------------------------------------------------
// 7 and 8. A batch of an older version, and one that only renamed
// ---------------------------------------------------------------------------

/// Equal values are undone, and only other fields and images are asked about.
#[test]
fn a_batch_of_an_older_version_is_undone_as_today() {
    each_batch("older", |batch, context| {
        use_the_journal_of_an_older_version(&mut batch.library);
        for one in batch.each() {
            let context = format!("{:?}, {context}", one.format);
            if batch.write != Block {
                save(&one.new, &batch.with_other_values(&one));
                assert_asks(&mut batch.library, batch.id, STRICT, &one.new, &context);
            }
            save(&one.new, &batch.equal_by_chance(&one, Other::AllOfIt));
        }
        let done = undo(&mut batch.library.app, batch.id, STRICT, context);
        assert_eq!(done["kept"], json!([]), "{context}");
        assert_eq!(history(&batch.library.app), [0i64; 0], "{context}");
        batch.mates_are_undone();
        for one in &batch.files {
            let context = format!("{:?}, {context}", one.format);
            if batch.write != Cover {
                let artist = artist(&one.old);
                assert_eq!(artist.as_deref(), Some(OLD_ARTIST), "{context}");
            }
            assert_eq!(TagEngine::read_covers(&one.old).unwrap(), []);
        }
    });
}

#[test]
fn an_older_batch_with_every_file_in_its_place_is_undone() {
    half_of_them("older-whole", true, |batch, context| {
        use_the_journal_of_an_older_version(&mut batch.library);
        batch.is_undone_in_full(context);
    });
}

#[test]
fn a_batch_that_only_renamed_has_nothing_to_ask() {
    for restart in [false, true] {
        let mut batch = Batch::open(&format!("renamed-{restart}"), Nothing, true);
        if restart {
            batch.library.restart();
        }
        let mut saved = Vec::new();
        for (n, one) in batch.each().into_iter().enumerate() {
            let sound = other(one.format, &short(one.format), Other::AllOfIt);
            let bytes = match n % 3 {
                0 => b"the only copy of something else".to_vec(),
                _ => file(one.format, &sound, &Tags::by("Someone")),
            };
            std::fs::write(&one.new, &bytes).unwrap();
            set_modified(&one.new, long_ago());
            saved.push((one, bytes));
        }
        let done = undo(&mut batch.library.app, batch.id, STRICT, "only renamed");
        let expected = batch.undone_but(&saved);
        assert_tree(&batch.library.tree(), &expected, "only renamed");
        assert_eq!(done["kept"], json!([]));
        for (one, _) in &saved {
            assert_eq!(modified(&one.old), long_ago(), "{:?}", one.format);
        }
    }
}

// ---------------------------------------------------------------------------
// 9. After an undo that stopped part-way
// ---------------------------------------------------------------------------

/// An undo that cannot rename the first mate back: it stops in the folder of the
/// mates. `None` for a user that the permissions do not stop.
#[cfg(unix)]
fn stop_an_undo(batch: &mut Batch) -> Option<()> {
    let shut = Shut::folder(&batch.library.dir.join("Locked"))?;
    let failed = run(&mut batch.library.app, batch.id, STRICT).unwrap_err();
    drop(shut);
    assert_eq!(code(&failed), "error.io", "{failed}");
    assert_eq!(history(&batch.library.app), [batch.id]);
    Some(())
}

/// Where a file is after an undo that stopped: at one of its two names.
#[cfg(unix)]
fn place(one: &One) -> PathBuf {
    let new = if one.new.is_file() {
        &one.new
    } else {
        &one.old
    };
    assert!(new.is_file());
    new.clone()
}

/// The second attempt has the files where the first one left them, and undoes
/// them in full.
#[cfg(unix)]
#[test]
fn the_files_are_undone_after_an_undo_that_stopped() {
    half_of_them("stopped", false, |batch, context| {
        if stop_an_undo(batch).is_none() {
            return;
        }
        batch.library.restart();
        batch.is_undone_in_full(context);
    });
}

/// A file is replaced between the two attempts, by one with the values of the
/// batch.
#[cfg(unix)]
#[test]
fn a_file_that_is_replaced_after_an_undo_that_stopped_is_asked_about() {
    half_of_them("stopped-replaced", true, |batch, context| {
        if stop_an_undo(batch).is_none() {
            return;
        }
        batch.library.restart();
        let mut replaced = Vec::new();
        for one in batch.each() {
            let context = format!("{:?}, {context}", one.format);
            let path = place(&one);
            let before = std::fs::read(&path).unwrap();
            let time = modified(&path);
            let bytes = batch.equal_by_chance(&one, Other::Middle);
            save(&path, &bytes);
            assert_asks(&mut batch.library, batch.id, STRICT, &path, &context);
            std::fs::write(&path, before).unwrap();
            set_modified(&path, time);
            replaced.push((one, bytes));
        }
        for (one, bytes) in &replaced {
            save(&place(one), bytes);
        }
        let done = undo(&mut batch.library.app, batch.id, KEEP, context);
        let expected = batch.undone_but(&replaced);
        assert_tree(&batch.library.tree(), &expected, context);
        let fields = batch.write.fields().len();
        assert_eq!(kept(&done).len(), fields * replaced.len(), "{context}");
    });
}

/// The files that were not renamed are edited between the two attempts, around the
/// same audio, in a field that the batch did not write.
#[cfg(unix)]
#[test]
fn a_file_that_is_edited_after_an_undo_that_stopped_is_undone() {
    for write in [Artist, Cover] {
        let mut batch = Batch::open("stopped-edited", write, false);
        if stop_an_undo(&mut batch).is_none() {
            return;
        }
        for one in &batch.files {
            edit_outside(&one.new, TagField::Album, "A later album");
            set_modified(&one.new, later());
        }
        batch.library.restart();
        let context = format!("{write:?}");
        let done = undo(&mut batch.library.app, batch.id, STRICT, &context);
        assert_eq!(done["kept"], json!([]), "{context}");
        batch.mates_are_undone();
        for one in &batch.files {
            let context = format!("{:?}, {context}", one.format);
            assert_eq!(artist(&one.old).as_deref(), Some(OLD_ARTIST), "{context}");
            assert_eq!(TagEngine::read_covers(&one.old).unwrap(), []);
            let album = field(&one.old, &TagField::Album);
            assert_eq!(album.as_deref(), Some("A later album"), "{context}");
        }
    }
}

/// The first attempt puts files back in full, and stops at one that cannot be
/// written. A file that was put back is then edited, or replaced.
#[cfg(unix)]
#[test]
fn a_file_that_was_put_back_before_the_undo_stopped() {
    for replaced in [false, true] {
        let mut library = Library::open(&format!("in-place-put-back-{replaced}"));
        let bytes = file(Flac, &short(Flac), &before());
        let names = ["A/1.flac", "B/2.flac", "C/3.flac"];
        let paths = names.map(|name| library.file(name, &bytes));
        let all: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let id = library.apply(&artist_plan(&library.app, &all, "Batch")).id;
        // The middle one, so that one file is put back in either order.
        let (Some(folder), Some(locked)) = (
            Shut::folder(paths[1].parent().unwrap()),
            Shut::new(&paths[1], 0o444),
        ) else {
            return;
        };
        run(&mut library.app, id, STRICT).unwrap_err();
        drop((folder, locked));
        library.restart();
        let back = paths
            .iter()
            .find(|path| artist(path).as_deref() == Some(OLD_ARTIST))
            .expect("the undo put a file back before it stopped")
            .clone();
        if replaced {
            let sound = other(Flac, &short(Flac), Other::Middle);
            save(&back, &file(Flac, &sound, &Tags::by("Batch")));
            assert_asks(&mut library, id, STRICT, &back, "replaced");
        } else {
            edit_outside(&back, TagField::Title, "Later");
            set_modified(&back, long_ago());
            let bytes = std::fs::read(&back).unwrap();
            let done = undo(&mut library.app, id, STRICT, "edited");
            assert_eq!(done["kept"], json!([]));
            assert_eq!(std::fs::read(&back).unwrap(), bytes);
            assert_eq!(modified(&back), long_ago(), "written again");
            for path in &paths {
                assert_eq!(artist(path).as_deref(), Some(OLD_ARTIST));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// With a missing file (#1078)
// ---------------------------------------------------------------------------

#[test]
fn a_missing_file_and_a_replaced_one_are_two_questions() {
    half_of_them("missing", false, |batch, context| {
        let one = batch.files[0].clone();
        let bytes = batch.equal_by_chance(&one, Other::AllOfIt);
        save(&one.new, &bytes);
        let (old, gone) = batch.mates[0].clone();
        std::fs::remove_file(&gone).unwrap();
        let (library, id) = (&mut batch.library, batch.id);
        let missing = ("error.plan.fileMissing", gone.as_path());
        for options in [STRICT, KEEP] {
            assert_refuses(library, id, options, missing, context);
        }
        assert_asks(library, id, WITHOUT_MISSING, &one.new, context);
        let both = options(UndoMode::KeepChanged, true);
        let done = undo(&mut library.app, id, both, context);
        let mut expected = batch.undone_but(&[(one, bytes)]);
        let old = old.strip_prefix(&batch.library.dir).unwrap();
        expected.remove(&key(old)).unwrap();
        assert_tree(&batch.library.tree(), &expected, context);
        assert_eq!(sorted_list(&done, "missing"), keys(&[&gone]));
        assert_eq!(kept(&done).len(), batch.write.fields().len(), "{context}");
    });
}
