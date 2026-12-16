//! #1028 through the operations a person runs: an edit of the tags and a new
//! cover set of MKA files that have no room for them, each applied and
//! undone, also in a new session with only the journal on disk; and a batch
//! of such files cancelled half-way, which leaves every file as it was.
//!
//! Expected values come from #1028 (criteria 1, 4 and 7: the write goes
//! through, the tags and covers are found by a reader that stops at the first
//! cluster, undo gives back the same field values and covers, also after a
//! restart, and the audio may stay where the write moved it), from "What
//! stays" of #1024 and from #441 (a cancelled batch leaves the library as it
//! was). The files are built by the fixture writer of the core MKA tests;
//! what a write alone does is covered in `crates/core/tests/mka_make_room.rs`.

#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;
#[path = "../../core/tests/mka_room_fixture/mod.rs"]
mod mka_room_fixture;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use mka_fixture::*;
use mka_room_fixture::tight;
use tagrex_commands::{App, CoverArtDto, PlanDto, TagEditDto};
use tagrex_core::model::{multi_value_separator, CoverArt, CoverKind, TagEngine, TagField, TagMap};

struct Library {
    dir: PathBuf,
    app: App,
}

impl Library {
    fn open(name: &str) -> Self {
        let dir = temp_path("mka-make-room-undo", name);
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

fn covers(path: &Path) -> Vec<CoverArt> {
    TagEngine::read_covers(path)
        .unwrap_or_else(|error| panic!("the covers of {} do not read: {error}", path.display()))
}

fn edit(path: &Path, field: TagField, value: Option<String>) -> TagEditDto {
    TagEditDto {
        path: path.to_string_lossy().into_owned(),
        field: field.to_storage_key(),
        value,
    }
}

/// An edit of several fields: a longer title, two artists, a cleared year,
/// a new genre and a comment far bigger than the room the files have.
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
        edit(path, TagField::Comment, Some("c".repeat(24_000))),
    ])
    .unwrap()
}

/// A real image of 64 by 64 pixels of noise, so that it does not compress
/// to a few bytes: its colours from `seed`.
fn image_bytes(seed: u8, format: image::ImageFormat) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(64, 64, |x, y| {
        let n = (x * 31 + y * 17) as u8;
        image::Rgb([
            seed.wrapping_add(n.wrapping_mul(13)),
            (x as u8).wrapping_mul(97) ^ n,
            (y as u8).wrapping_mul(53) ^ seed,
        ])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn dto(kind: &str, mime: &str, data: &[u8]) -> CoverArtDto {
    CoverArtDto {
        mime: mime.to_string(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(data),
        kind: kind.to_string(),
        description: String::new(),
    }
}

fn new_set() -> Vec<CoverArtDto> {
    vec![
        dto(
            "front",
            "image/png",
            &image_bytes(10, image::ImageFormat::Png),
        ),
        dto(
            "back",
            "image/jpeg",
            &image_bytes(20, image::ImageFormat::Jpeg),
        ),
    ]
}

/// The set the plan writes into `path`.
fn planned(plan: &PlanDto, path: &Path) -> Vec<CoverArt> {
    let change = plan
        .changes
        .iter()
        .find(|change| Path::new(&change.path) == path)
        .unwrap_or_else(|| panic!("no change for {}", path.display()));
    change
        .cover_change
        .as_ref()
        .expect("a cover change")
        .new
        .iter()
        .map(|dto| CoverArt {
            mime: dto.mime.clone(),
            data: base64::engine::general_purpose::STANDARD
                .decode(&dto.data_base64)
                .unwrap(),
            kind: CoverKind::from_storage_key(&dto.kind),
            description: dto.description.clone(),
        })
        .collect()
}

/// The rich files of #1024 with no room for tags or covers.
fn fixtures() -> Vec<(&'static str, Vec<u8>)> {
    let some = [id::INFO, id::TRACKS, id::CHAPTERS, id::CUES];
    vec![
        (
            "common, no seek head",
            tight(&rich_common(false).bytes, &[], false),
        ),
        (
            "standard, full seek head",
            tight(&rich_standard(false).bytes, &some, false),
        ),
        (
            "common, full seek head, unknown size",
            tight(&rich_common(true).bytes, &some, true),
        ),
    ]
}

/// Criterion 4: the one `element` of the file starts before the first
/// cluster, or a `SeekHead` before the first cluster has an entry for it.
fn assert_found_before_the_first_cluster(path: &Path, element: u32, label: &str) {
    let file = std::fs::read(path).unwrap();
    let (_, segment) = header_and_segment(&file, label);
    let first_cluster = segment.first(id::CLUSTER).expect("a cluster").start;
    for node in segment.all(element) {
        if node.start < first_cluster {
            continue;
        }
        let at = (node.start - segment.data) as u64;
        let named = segment
            .all(id::SEEK_HEAD)
            .iter()
            .filter(|head| head.start < first_cluster)
            .flat_map(|head| head.all(id::SEEK))
            .any(|seek| {
                seek.first(id::SEEK_ID)
                    .is_some_and(|n| n.uint(&file) == u64::from(element))
                    && seek
                        .first(id::SEEK_POSITION)
                        .is_some_and(|n| n.uint(&file) == at)
            });
        assert!(
            named,
            "{label}: element {element:#x} is after the first cluster with no SeekHead entry"
        );
    }
}

/// The attachments that are not covers, as bytes, in order.
fn other_attachments(file: &[u8]) -> Vec<Vec<u8>> {
    attachment_views(file)
        .into_iter()
        .filter(|view| !view.is_image())
        .map(|view| view.bytes)
        .collect()
}

/// Criterion 7 for tags: an edit that does not fit is applied, and undone,
/// in the same session and in a new one. The fields come back, and
/// everything "What stays" names is as it was.
#[test]
fn an_edit_without_room_applies_and_undoes_also_in_a_new_session() {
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
            assert_eq!(
                applied.get(&TagField::Comment).map(String::len),
                Some(24_000),
                "{label}"
            );
            assert!(!applied.contains_key(&TagField::Year), "{label}");
            assert_structure_kept(&original, &std::fs::read(&path).unwrap(), &label);
            assert_found_before_the_first_cluster(&path, id::TAGS, &label);

            if restart {
                library.restart();
            }
            library
                .app
                .undo(batch.id)
                .unwrap_or_else(|error| panic!("{label}: undo: {error:?}"));
            assert_eq!(read(&path), before, "{label}: undone");
            assert_structure_kept(&original, &std::fs::read(&path).unwrap(), &label);
            assert_found_before_the_first_cluster(&path, id::TAGS, &label);
        }
    }
}

/// Criterion 7 for covers: a cover set that does not fit is applied, and
/// undone, in the same session and in a new one. The covers come back, the
/// tags and the other attachments stay.
#[test]
fn a_cover_set_without_room_applies_and_undoes_also_in_a_new_session() {
    let mut library = Library::open("covers");
    for restart in [false, true] {
        for (layout, original) in fixtures() {
            let label = format!("{layout}, new session: {restart}");
            let path = library.file("track.mka", &original);
            let before = covers(&path);
            let tags = read(&path);

            let plan = library
                .app
                .preview_cover_set(std::slice::from_ref(&path), &new_set())
                .unwrap_or_else(|error| panic!("{label}: {error:?}"));
            assert_eq!(plan.changes.len(), 1, "{label}: nothing planned");
            let wanted = planned(&plan, &path);
            let grown: usize = wanted.iter().map(|c| c.data.len()).sum();
            assert!(
                grown > 4096,
                "{label}: the new set of {grown} bytes is too small to need room"
            );
            let batch = library
                .app
                .apply(&plan)
                .unwrap_or_else(|error| panic!("{label}: {error:?}"));
            let after = std::fs::read(&path).unwrap();
            assert!(
                covers(&path) == wanted,
                "{label}: the set does not read back"
            );
            assert_eq!(read(&path), tags, "{label}: the tags");
            assert_structure_kept_but_attachments(&original, &after, &label);
            assert!(
                other_attachments(&after) == other_attachments(&original),
                "{label}: an attachment that is not a cover changed"
            );
            assert_found_before_the_first_cluster(&path, id::ATTACHMENTS, &label);

            if restart {
                library.restart();
            }
            library
                .app
                .undo(batch.id)
                .unwrap_or_else(|error| panic!("{label}: undo: {error:?}"));
            let undone = std::fs::read(&path).unwrap();
            assert!(covers(&path) == before, "{label}: undone");
            assert_eq!(read(&path), tags, "{label}: the tags, undone");
            assert_structure_kept_but_attachments(&original, &undone, &label);
            assert!(
                other_attachments(&undone) == other_attachments(&original),
                "{label}: an attachment that is not a cover changed, undone"
            );
            assert_found_before_the_first_cluster(&path, id::ATTACHMENTS, &label);
        }
    }
}

/// A batch of three files without room cancelled once the first is written
/// is rolled back (#441): every file has its fields and covers as before,
/// and its audio and other elements as "What stays" names them. Nothing is
/// journaled (#437).
#[test]
fn a_cancelled_batch_without_room_leaves_every_mka_as_it_was() {
    let mut library = Library::open("cancel");
    for covers_too in [false, true] {
        for (layout, original) in fixtures() {
            let label = format!("{layout}, covers: {covers_too}");
            let paths: Vec<PathBuf> = (1..=3)
                .map(|n| library.file(&format!("{n}.mka"), &original))
                .collect();
            let before: Vec<(TagMap, Vec<CoverArt>)> =
                paths.iter().map(|p| (read(p), covers(p))).collect();
            let plan = if covers_too {
                library.app.preview_cover_set(&paths, &new_set()).unwrap()
            } else {
                let edits: Vec<TagEditDto> = paths
                    .iter()
                    .flat_map(|path| {
                        [
                            edit(path, TagField::Title, Some("New".to_string())),
                            edit(path, TagField::Comment, Some("c".repeat(24_000))),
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
            for (path, (tags, old_covers)) in paths.iter().zip(&before) {
                assert_eq!(&read(path), tags, "{label}");
                assert!(&covers(path) == old_covers, "{label}: the covers");
                let after = std::fs::read(path).unwrap();
                if covers_too {
                    assert_structure_kept_but_attachments(&original, &after, &label);
                    assert!(
                        other_attachments(&after) == other_attachments(&original),
                        "{label}: an attachment that is not a cover changed"
                    );
                } else {
                    assert_structure_kept(&original, &after, &label);
                }
            }
            assert!(library.app.history().unwrap().is_empty(), "{label}");
        }
    }
}
