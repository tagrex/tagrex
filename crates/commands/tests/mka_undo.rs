//! #1024 through the operations a person runs: an edit of an MKA file's tags
//! and the removal of its Matroska block, each applied and undone, also in a
//! new session; and a batch cancelled half-way, which leaves every file as it
//! was.
//!
//! Expected values come from #1024 (criteria 3, 5 and 6) and from #441 (a
//! cancelled batch leaves the library as it was). The files are built by the
//! fixture writer of the core MKA tests; what a write alone does is covered
//! in `crates/core/tests/mka_write.rs`.

#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use mka_fixture::*;
use tagrex_commands::{App, PlanDto, TagEditDto};
use tagrex_core::model::{multi_value_separator, TagEngine, TagField, TagMap};

struct Library {
    dir: PathBuf,
    app: App,
}

impl Library {
    fn open(name: &str) -> Self {
        let dir = temp_path("mka-undo", name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::open(dir.clone(), &dir.join("journal.sqlite")).unwrap();
        Self { dir, app }
    }

    /// The same library in a new session, with only the journal on disk.
    fn restart(&mut self) {
        self.app = App::open(self.dir.clone(), &self.dir.join("journal.sqlite")).unwrap();
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn read(path: &Path) -> TagMap {
    TagEngine::read(path)
        .unwrap_or_else(|error| panic!("{} does not read: {error}", path.display()))
        .tags
}

fn edit(path: &Path, field: TagField, value: Option<String>) -> TagEditDto {
    TagEditDto {
        path: path.to_string_lossy().into_owned(),
        field: field.to_storage_key(),
        value,
    }
}

/// An edit of several fields: a longer title, two artists, a cleared year,
/// a new genre and a comment big enough to outgrow the space of the tags.
fn big_edit(app: &App, path: &Path) -> PlanDto {
    app.preview_tag_edits(&[
        edit(
            path,
            TagField::Title,
            Some("A Brand New Title That Is Longer".to_string()),
        ),
        edit(
            path,
            TagField::Artist,
            Some(["New One", "New Two"].join(&multi_value_separator())),
        ),
        edit(path, TagField::Year, None),
        edit(path, TagField::Genre, Some("House".to_string())),
        edit(path, TagField::Comment, Some("c".repeat(6000))),
    ])
    .unwrap()
}

fn remove_block(app: &App, path: &Path) -> PlanDto {
    app.preview_remove_tag_block(&[path.to_path_buf()], "matroska")
        .unwrap()
}

fn no_block(path: &Path, label: &str) {
    let bytes = std::fs::read(path).unwrap();
    let (_, segment) = header_and_segment(&bytes, label);
    assert!(segment.all(id::TAGS).is_empty(), "{label}: Tags stayed");
    assert_eq!(
        info_title_of(&bytes, &segment),
        None,
        "{label}: the Info Title stayed"
    );
    assert!(read(path).is_empty(), "{label}: {:?}", read(path));
}

fn fixtures() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("common", rich_common(false).bytes),
        ("standard", rich_standard(false).bytes),
        ("common, unknown size", rich_common(true).bytes),
    ]
}

#[test]
fn undo_of_an_edit_gives_back_every_field() {
    let mut library = Library::open("edit");
    for restart in [false, true] {
        for (layout, original) in fixtures() {
            let label = format!("{layout}, new session: {restart}");
            let path = library.file("track.mka", &original);
            let before = read(&path);

            let plan = big_edit(&library.app, &path);
            assert_eq!(plan.changes.len(), 1, "{label}: nothing planned");
            let batch = library
                .app
                .apply(&plan)
                .unwrap_or_else(|error| panic!("{label}: {error:?}"));
            let applied = read(&path);
            assert_eq!(
                applied.get(&TagField::Genre).map(String::as_str),
                Some("House"),
                "{label}"
            );
            assert!(!applied.contains_key(&TagField::Year), "{label}");
            assert_structure_kept(&original, &std::fs::read(&path).unwrap(), &label);

            if restart {
                library.restart();
            }
            library
                .app
                .undo(batch.id)
                .unwrap_or_else(|error| panic!("{label}: undo: {error:?}"));
            assert_eq!(read(&path), before, "{label}: undone");
            assert_structure_kept(&original, &std::fs::read(&path).unwrap(), &label);
        }
    }
}

#[test]
fn undo_of_a_removed_block_gives_back_every_field() {
    let mut library = Library::open("remove");
    for restart in [false, true] {
        for (layout, original) in fixtures() {
            let label = format!("{layout}, new session: {restart}");
            let path = library.file("track.mka", &original);
            let before = read(&path);

            let plan = remove_block(&library.app, &path);
            assert_eq!(plan.changes.len(), 1, "{label}: nothing planned");
            let batch = library
                .app
                .apply(&plan)
                .unwrap_or_else(|error| panic!("{label}: {error:?}"));
            no_block(&path, &label);
            assert_structure_kept(&original, &std::fs::read(&path).unwrap(), &label);

            if restart {
                library.restart();
            }
            library
                .app
                .undo(batch.id)
                .unwrap_or_else(|error| panic!("{label}: undo: {error:?}"));
            assert_eq!(read(&path), before, "{label}: undone");
            assert_structure_kept(&original, &std::fs::read(&path).unwrap(), &label);
        }
    }
}

/// A block removed in one batch, and new tags written by the next: the
/// fields come back when the removal is undone, not before.
#[test]
fn a_removed_block_comes_back_with_its_undo_alone() {
    let mut library = Library::open("remove-then-edit");
    for (layout, original) in fixtures() {
        let path = library.file("track.mka", &original);
        let before = read(&path);
        let removal = library.app.apply(&remove_block(&library.app, &path));
        let removal = removal.unwrap_or_else(|error| panic!("{layout}: {error:?}"));
        let plan = library
            .app
            .preview_tag_edits(&[edit(&path, TagField::Title, Some("New".to_string()))])
            .unwrap();
        let edit_batch = library.app.apply(&plan).unwrap();
        assert_eq!(
            read(&path),
            [(TagField::Title, "New".to_string())].into_iter().collect(),
            "{layout}: edited"
        );

        library.app.undo(edit_batch.id).unwrap();
        assert!(read(&path).is_empty(), "{layout}: edit undone");
        library.app.undo(removal.id).unwrap();
        assert_eq!(read(&path), before, "{layout}: removal undone");
        assert_structure_kept(&original, &std::fs::read(&path).unwrap(), layout);
    }
}

/// A batch of three files cancelled once the first is written is rolled back:
/// every file has its fields, and its audio and attachments, as before.
#[test]
fn a_cancelled_batch_leaves_every_mka_as_it_was() {
    let mut library = Library::open("cancel");
    for remove in [false, true] {
        for (layout, original) in fixtures() {
            let label = format!("{layout}, removing: {remove}");
            let paths: Vec<PathBuf> = (1..=3)
                .map(|n| library.file(&format!("{n}.mka"), &original))
                .collect();
            let before: Vec<TagMap> = paths.iter().map(|p| read(p)).collect();
            let plan = if remove {
                library
                    .app
                    .preview_remove_tag_block(&paths, "matroska")
                    .unwrap()
            } else {
                let edits: Vec<TagEditDto> = paths
                    .iter()
                    .flat_map(|path| {
                        [
                            edit(path, TagField::Title, Some("New".to_string())),
                            edit(path, TagField::Comment, Some("c".repeat(5000))),
                        ]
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
                        .any(|path| std::fs::read(path).unwrap() != original);
                    if written {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
                &cancel,
            );
            assert!(outcome.is_err(), "{label}: the cancel came too late");
            assert!(cancel.load(Ordering::Relaxed), "{label}: {outcome:?}");
            for (path, tags) in paths.iter().zip(&before) {
                assert_eq!(&read(path), tags, "{label}");
                assert_structure_kept(&original, &std::fs::read(path).unwrap(), &label);
            }
            // Nothing journaled (#437).
            assert!(library.app.history().unwrap().is_empty(), "{label}");
        }
    }
}

/// Review 9: a removal over two files, one of them with bytes after its
/// segment that are neither a `Void` nor `Tags`. The preview does not fail
/// and lists the good file; the bad one, listed or not, is not changed, and
/// an apply that reaches it fails.
#[test]
fn a_removal_over_a_file_with_junk_after_its_segment_leaves_that_file_alone() {
    let mut library = Library::open("junk");
    let good_bytes = rich_common(false).bytes;
    let mut bad_bytes = rich_standard(false).bytes;
    bad_bytes.extend_from_slice(b"JUNK after the segment, not an element");
    let good = library.file("good.mka", &good_bytes);
    let bad = library.file("bad.mka", &bad_bytes);
    let good_before = read(&good);

    let plan = library
        .app
        .preview_remove_tag_block(&[good.clone(), bad.clone()], "matroska")
        .unwrap_or_else(|error| panic!("the preview failed: {error:?}"));
    let listed = |path: &Path| {
        plan.changes
            .iter()
            .any(|change| Path::new(&change.path) == path)
    };
    assert!(listed(&good), "the good file is not listed");
    let bad_listed = listed(&bad);

    let outcome = library.app.apply(&plan);
    assert!(
        std::fs::read(&bad).unwrap() == bad_bytes,
        "the bad file changed"
    );
    if bad_listed {
        assert!(outcome.is_err(), "the apply went through the bad file");
        // The batch is rolled back as a whole (#441).
        assert_eq!(read(&good), good_before, "the good file was not put back");
    } else {
        outcome.unwrap_or_else(|error| panic!("the apply failed: {error:?}"));
        no_block(&good, "good file");
    }
}
