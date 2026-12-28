//! For the tests of #1076 and #1078: one batch with a change of every kind, and
//! what its undo leaves. The library is applied to again for each case, so a
//! test with many cases opens one journal.
//!
//! What an undo must give is not written down here by hand. It is what the undo
//! of the same batch gives with every file in its place (`undone`), without the
//! files that the case took away.
//!
//! The crate root must have `mod lyrics_fixture;`, `mod lyrics_harness;` and
//! `mod mka_fixture;`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::lyrics_harness::{differing, edit, key, put, Entry, Library};
use base64::Engine as _;
use serde_json::Value;
use tagrex_commands::{App, AppError, CoverArtDto, ErrorDto, PlanDto};
use tagrex_core::model::{TagEngine, TagField};

pub type Tree = BTreeMap<String, Entry>;
pub type Pairs = Vec<(String, String)>;

/// The error as the interface gets it.
pub fn answer(error: AppError) -> Value {
    serde_json::to_value(ErrorDto::from(error)).unwrap()
}

pub fn code(answer: &Value) -> &str {
    answer["message"]["code"].as_str().unwrap()
}

/// The error is about `path`, a file that is missing.
#[track_caller]
pub fn assert_names_missing(answer: &Value, path: &Path) {
    assert_eq!(code(answer), "error.plan.fileMissing", "{answer}");
    assert_eq!(answer["message"]["args"]["path"], key(path), "{answer}");
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains(&key(path)), "{text}");
}

/// A list of paths in an answer, sorted: the issue gives it no order. A path
/// that is there twice stays there twice.
pub fn sorted_list(answer: &Value, name: &str) -> Vec<String> {
    let list = answer
        .get(name)
        .unwrap_or_else(|| panic!("no `{name}` in {answer}"));
    let mut list: Vec<String> = serde_json::from_value(list.clone()).unwrap();
    list.sort();
    list
}

pub fn keys(paths: &[&Path]) -> Vec<String> {
    let mut keys: Vec<String> = paths.iter().map(|path| key(path)).collect();
    keys.sort();
    keys
}

pub fn history(app: &App) -> Vec<i64> {
    app.history()
        .unwrap()
        .iter()
        .map(|batch| batch.id)
        .collect()
}

/// What the table lists, sorted.
pub fn listed(app: &App) -> Vec<String> {
    let mut paths: Vec<String> = app.list_tracks().into_iter().map(|row| row.path).collect();
    paths.sort();
    paths
}

/// Edit a file as another program does.
pub fn edit_outside(path: &Path, field: TagField, value: &str) {
    let mut file = TagEngine::read(path).unwrap();
    file.tags.insert(field, value.to_string());
    TagEngine::write(&file).unwrap();
}

/// A plan that sets the artist of `paths`.
pub fn artist_plan(app: &App, paths: &[&Path], artist: &str) -> PlanDto {
    let edits: Vec<_> = paths
        .iter()
        .map(|path| edit(path, "artist", artist))
        .collect();
    let plan = app.preview_tag_edits(&edits).unwrap();
    assert_eq!(plan.changes.len(), paths.len());
    plan
}

/// A plan that sets the artist of the first path of each pair, and renames the
/// file to the second one.
pub fn renames_with_artist(app: &App, files: &[(PathBuf, PathBuf)], artist: &str) -> PlanDto {
    let paths: Vec<&Path> = files.iter().map(|(old, _)| old.as_path()).collect();
    let mut plan = artist_plan(app, &paths, artist);
    for change in &mut plan.changes {
        let (_, new) = files
            .iter()
            .find(|(old, _)| key(old) == change.path)
            .unwrap();
        change.rename_to = Some(key(new));
    }
    plan
}

/// An image of one colour, as a front cover.
pub fn cover() -> CoverArtDto {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(4, 4)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    CoverArtDto {
        mime: "image/png".to_string(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(png.into_inner()),
        kind: "front".to_string(),
        description: String::new(),
    }
}

/// A file of the batch: where it was, where the batch left it, and whether the
/// batch copied it.
#[derive(Debug, Clone)]
pub struct Moved {
    pub old: PathBuf,
    pub new: PathBuf,
    pub copy: bool,
}

/// One library and one plan with: a tag change; a rename with a tag change; a
/// move into a new folder that empties the old one, which goes; a rename with a
/// new cover and two files next to the track; a new cover alone; a copy into a
/// new folder with a file next to it. Two files are in no change.
pub struct Mixed {
    pub library: Library,
    pub plan: PlanDto,
    /// Every file that the batch writes or moves, the tracks in the order of the
    /// plan, each followed by the files next to it.
    pub files: Vec<Moved>,
    pub original: Tree,
    pub applied: Tree,
    /// What the undo leaves when nothing is missing.
    pub undone: Tree,
}

pub const TAGGED: &str = "Tags/tagged.flac";
pub const BOTH: &str = "both new.mp3";
pub const SORTED: &str = "Sorted/one.m4a";
pub const TRACK: &str = "Кино - Группа крови.flac";
pub const LRC: &str = "Кино - Группа крови.lrc";
pub const TXT: &str = "Кино - Группа крови.txt";
pub const COVER: &str = "cover.flac";
pub const COPY: &str = "Copies/source.flac";
pub const COPY_LRC: &str = "Copies/source.lrc";

impl Mixed {
    pub fn open(name: &str) -> Self {
        let library = Library::open(name);
        let tagged = library.song(TAGGED, None);
        let both = library.song("both.mp3", None);
        let one = library.song("Inbox/one.m4a", None);
        let song = library.song("Песня.flac", Some("Words"));
        library.file("Песня.lrc", b"[00:01.00]Line\n");
        library.file("Песня.txt", &[0xCA, 0xE8, 0xED, 0xEE]);
        let covered = library.song(COVER, None);
        let source = library.song("source.flac", None);
        library.file("source.lrc", b"[00:02.00]Copied\n");
        library.song("untouched.flac", None);
        library.file("Tags/notes.pdf", b"keep");
        let original = library.tree();

        let app = &library.app;
        let mut plan = artist_plan(app, &[&tagged, &both], "Batch");
        plan.changes[1].rename_to = Some(key(&library.dir.join(BOTH)));
        plan.prune_empty_dirs = true;
        let one = std::slice::from_ref(&one);
        let moved = app.preview_move("Sorted/one", one, None, false, true);
        plan.changes.extend(moved.unwrap().changes);
        let mut renamed = app
            .preview_rename_file(&song, "Кино - Группа крови")
            .unwrap()
            .changes;
        assert_eq!(renamed[0].sidecar_renames.len(), 2, "{renamed:?}");
        let covers = app.preview_cover_embed(&[song, covered], &cover());
        let [with_name, alone] = &covers.unwrap().changes[..] else {
            panic!("two covers");
        };
        renamed[0].cover_change.clone_from(&with_name.cover_change);
        assert!(renamed[0].cover_change.is_some() && alone.cover_change.is_some());
        plan.changes.extend(renamed);
        plan.changes.push(alone.clone());
        let source = std::slice::from_ref(&source);
        let copied = app.preview_move("Copies/source", source, None, true, false);
        plan.changes.extend(copied.unwrap().changes);

        let mut files = Vec::new();
        for change in &plan.changes {
            let new = change.rename_to.as_ref().unwrap_or(&change.path);
            let own = (&change.path, new);
            for (old, new) in std::iter::once(own)
                .chain(change.sidecar_renames.iter().map(|(old, new)| (old, new)))
            {
                files.push(Moved {
                    old: old.into(),
                    new: new.into(),
                    copy: change.copy,
                });
            }
        }
        let names: Vec<PathBuf> = files.iter().map(|file| file.new.clone()).collect();
        let expected = [TAGGED, BOTH, SORTED, TRACK, LRC, TXT, COVER, COPY, COPY_LRC];
        assert_eq!(names, expected.map(|name| library.dir.join(name)));

        let mut mixed = Self {
            library,
            plan,
            files,
            original,
            applied: Tree::new(),
            undone: Tree::new(),
        };
        let id = mixed.apply();
        mixed.applied = mixed.library.tree();
        assert!(!mixed.applied.contains_key("Inbox"), "the folder is empty");
        mixed.library.app.undo(id).unwrap();
        mixed.undone = mixed.library.tree();
        assert_eq!(
            mixed.undone.keys().collect::<Vec<_>>(),
            mixed.original.keys().collect::<Vec<_>>()
        );
        // The same steps give the same bytes, or the cases could not compare.
        let id = mixed.apply();
        assert_eq!(differing(&mixed.applied, &mixed.library.tree()), [""; 0]);
        // Each case starts with an empty history.
        mixed.library.app.undo(id).unwrap();
        mixed
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.library.dir.join(name)
    }

    /// Put the original files back and apply the plan. Gives the id of the batch,
    /// which is the newest one.
    pub fn apply(&mut self) -> i64 {
        self.write(&self.original);
        self.library.apply(&self.plan).id
    }

    /// Make the library exactly `tree`.
    pub fn write(&self, tree: &Tree) {
        for entry in std::fs::read_dir(&self.library.dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                std::fs::remove_dir_all(path).unwrap();
            } else {
                std::fs::remove_file(path).unwrap();
            }
        }
        for (name, entry) in tree {
            let path = self.library.dir.join(name);
            match entry {
                Entry::File(bytes) => drop(put(&path, bytes)),
                Entry::Folder => std::fs::create_dir_all(path).unwrap(),
                Entry::Link(_) => panic!("no links here"),
            }
        }
    }

    /// The files that are missing when `gone` (new names) are deleted: a copy
    /// that is gone is none of them.
    pub fn missing(&self, gone: &[&str]) -> Vec<String> {
        let mut missing: Vec<String> = self
            .files
            .iter()
            .filter(|file| !file.copy && gone.iter().any(|name| self.path(name) == file.new))
            .map(|file| key(&file.new))
            .collect();
        missing.sort();
        missing
    }

    /// What an undo without the files `gone` has to leave.
    pub fn undone_without(&self, gone: &[&str]) -> Tree {
        let mut tree = self.undone.clone();
        for file in &self.files {
            if !file.copy && gone.iter().any(|name| self.path(name) == file.new) {
                let old = file.old.strip_prefix(&self.library.dir).unwrap();
                tree.remove(&key(old)).unwrap();
            }
        }
        tree
    }

    /// The renames that an undo makes, `[new, old]`, without the files next to
    /// the tracks: the issues do not say if those are named.
    pub fn track_renames(&self, gone: &[&str]) -> Pairs {
        let mut pairs: Pairs = self
            .files
            .iter()
            .filter(|file| !file.copy && file.old != file.new && is_track(&key(&file.new)))
            .filter(|file| !gone.iter().any(|name| self.path(name) == file.new))
            .map(|file| (key(&file.new), key(&file.old)))
            .collect();
        pairs.sort();
        pairs
    }
}

pub fn is_track(path: &str) -> bool {
    ![".lrc", ".txt"].iter().any(|end| path.ends_with(end))
}

/// The pairs of tracks in the list `renamed` of an answer.
pub fn renamed_tracks(answer: &Value) -> Pairs {
    let list = answer
        .get("renamed")
        .unwrap_or_else(|| panic!("no `renamed` in {answer}"));
    let mut pairs: Pairs = serde_json::from_value(list.clone())
        .unwrap_or_else(|err| panic!("`renamed` is not a list of pairs: {err}: {answer}"));
    pairs.retain(|(from, _)| is_track(from));
    pairs.sort();
    pairs
}

/// Compare two trees by what differs, not by all their bytes.
#[track_caller]
pub fn assert_tree(actual: &Tree, expected: &Tree, context: &str) {
    assert_eq!(differing(expected, actual), [""; 0], "{context}");
}

/// The same, but a folder whose only file is missing may be there or not: the
/// issue does not say it.
#[track_caller]
pub fn assert_tree_but(actual: &Tree, expected: &Tree, folder: &str, context: &str) {
    let differs = differing(expected, actual);
    let differs: Vec<_> = differs.iter().filter(|name| *name != folder).collect();
    assert!(differs.is_empty(), "{context}: {differs:?}");
}

/// A file or folder with other permissions, until this is dropped.
#[cfg(unix)]
pub struct Shut {
    path: PathBuf,
    before: std::fs::Permissions,
}

#[cfg(unix)]
impl Shut {
    /// `None` for a user that the permissions do not stop (root): that user
    /// cannot run the test.
    pub fn new(path: &Path, mode: u32) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        let before = std::fs::metadata(path).unwrap().permissions();
        let folder = before.mode() & 0o040_000 != 0;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        let shut = Self {
            path: path.to_path_buf(),
            before,
        };
        let probe = path.join("probe");
        let can_write = if folder {
            std::fs::write(&probe, b"").is_ok()
        } else {
            std::fs::OpenOptions::new().write(true).open(path).is_ok()
        };
        if can_write {
            let _ = std::fs::remove_file(&probe);
            eprintln!("skipped: the permissions do not stop this user");
            return None;
        }
        Some(shut)
    }

    /// A folder that lists its files, but does not let them go.
    pub fn folder(path: &Path) -> Option<Self> {
        Self::new(path, 0o555)
    }
}

#[cfg(unix)]
impl Drop for Shut {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.path, self.before.clone());
    }
}
