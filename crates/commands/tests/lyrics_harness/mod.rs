//! A library on disk for the tests of #1035 and #1036: made in a temporary
//! folder of its own, with the journal outside the opened folder, so the
//! listing of the library is only what the test and the app put there.
//!
//! The settings a session applies are process-wide (the legacy code page, the
//! ID3v2 version), so the libraries of one test binary take turns.
//!
//! The crate root must have `mod lyrics_fixture;` and `mod mka_fixture;`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use crate::lyrics_fixture::*;
use tagrex_commands::{App, BatchDto, PlanDto, SettingsDto, TagEditDto};
use tagrex_core::model::{TagEngine, TagField};

/// The storage key of the portable lyrics field (#1034).
pub const LYRICS: &str = "custom:LYRICS";

static TURN: Mutex<()> = Mutex::new(());

pub struct Library {
    /// The temporary folder: the library, the journal, and `outside`.
    pub base: PathBuf,
    /// The opened folder.
    pub dir: PathBuf,
    pub app: App,
    settings: SettingsDto,
    _turn: MutexGuard<'static, ()>,
}

impl Library {
    pub fn open(name: &str) -> Self {
        Self::open_with(name, SettingsDto::default())
    }

    /// A library with `label` as the code page for old text (Settings).
    pub fn open_in_code_page(name: &str, label: &str) -> Self {
        Self::open_with(
            name,
            SettingsDto {
                legacy_code_page: label.to_string(),
                ..SettingsDto::default()
            },
        )
    }

    pub fn open_with(name: &str, settings: SettingsDto) -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // Windows refuses a quotation mark and some other signs in the name of a folder.
        let name = name.replace(|c: char| !c.is_alphanumeric() && c != '-', "_");
        let base = crate::mka_fixture::temp_path("lyrics-files", &name);
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("library")).unwrap();
        // Resolved, so a path the app gives back compares equal in either
        // spelling (the temporary folder of macOS is behind a link).
        let base = std::fs::canonicalize(&base).unwrap();
        let dir = base.join("library");
        let app = App::open(dir.clone(), &base.join("journal.sqlite")).unwrap();
        app.apply_settings(&settings);
        Self {
            base,
            dir,
            app,
            settings,
            _turn: turn,
        }
    }

    /// The same library in a new session, with only the journal on disk.
    pub fn restart(&mut self) {
        self.app = App::open(self.dir.clone(), &self.base.join("journal.sqlite")).unwrap();
        self.app.apply_settings(&self.settings);
    }

    /// Write `bytes` to `name` in the library, with the folders it needs.
    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        put(&self.dir.join(name), bytes)
    }

    /// An audio file of the kind its extension says, with a title and, when
    /// given, lyrics in the format's standard place.
    pub fn song(&self, name: &str, lyrics: Option<&str>) -> PathBuf {
        self.file(name, &song_bytes(Path::new(name), lyrics))
    }

    pub fn apply(&mut self, plan: &PlanDto) -> BatchDto {
        self.app.apply(plan).expect("the plan applies")
    }

    /// Every file, folder and link of the library, with what is in it.
    pub fn tree(&self) -> BTreeMap<String, Entry> {
        tree(&self.dir)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        tagrex_core::model::set_legacy_code_page("");
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

pub fn put(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

pub fn kind_of(path: &Path) -> Kind {
    let ext = path.extension().unwrap().to_string_lossy().to_lowercase();
    *ALL.iter()
        .find(|kind| kind.extension() == ext)
        .unwrap_or_else(|| panic!("no fixture for .{ext}"))
}

pub fn song_bytes(path: &Path, lyrics: Option<&str>) -> Vec<u8> {
    file_with_lyrics(kind_of(path), lyrics, &[])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    File(Vec<u8>),
    Folder,
    Link(PathBuf),
}

pub fn tree(root: &Path) -> BTreeMap<String, Entry> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Entry>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(name, Entry::Link(std::fs::read_link(&path).unwrap()));
            } else if meta.is_dir() {
                out.insert(name, Entry::Folder);
                walk(root, &path, out);
            } else {
                out.insert(name, Entry::File(std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// The names in `after` that `before` does not have, or has with other
/// content, and the names that are gone.
pub fn differing(before: &BTreeMap<String, Entry>, after: &BTreeMap<String, Entry>) -> Vec<String> {
    let mut names: Vec<String> = before
        .keys()
        .chain(after.keys())
        .filter(|name| before.get(*name) != after.get(*name))
        .cloned()
        .collect();
    names.sort();
    names.dedup();
    names
}

/// What the app shows as the lyrics of a file on disk.
pub fn shown(path: &Path) -> Option<String> {
    field(path, &TagField::Custom("LYRICS".to_string()))
}

pub fn field(path: &Path, field: &TagField) -> Option<String> {
    TagEngine::read(path)
        .unwrap_or_else(|err| panic!("{} does not read: {err}", path.display()))
        .tags
        .get(field)
        .cloned()
}

/// What another tagger finds in the standard lyrics place of the file.
pub fn in_file(path: &Path) -> Vec<String> {
    standard_lyrics(kind_of(path), &std::fs::read(path).unwrap())
}

pub fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn edit(path: &Path, field: &str, value: &str) -> TagEditDto {
    TagEditDto {
        path: key(path),
        field: field.to_string(),
        value: Some(value.to_string()),
    }
}

/// The value a plan proposes for `field` of `path`, `None` when the plan does
/// not touch it. A change that clears the field is a failure: nothing in these
/// issues clears lyrics.
pub fn proposed(plan: &PlanDto, path: &Path, field: &str) -> Option<String> {
    let change = plan
        .changes
        .iter()
        .find(|change| change.path == key(path))?;
    let edit = change.tag_changes.iter().find(|edit| edit.field == field)?;
    Some(
        edit.new
            .clone()
            .unwrap_or_else(|| panic!("the plan clears {field} of {}", path.display())),
    )
}

/// The notes of a plan, by code.
pub fn notes(plan: &PlanDto) -> BTreeMap<String, Option<u64>> {
    plan.notes
        .iter()
        .map(|note| (note.code.clone(), note.count))
        .collect()
}
