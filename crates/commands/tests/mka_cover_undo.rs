//! #1025 through the operations a person runs: a new image set, "remove
//! all" and an embedded front cover of an MKA file, each applied and undone,
//! also in a new session; and a batch cancelled half-way, which leaves every
//! file as it was.
//!
//! Expected values come from #1025 (criteria 1 to 5) and from #441 (a
//! cancelled batch leaves the library as it was). The images are real small
//! JPEG and PNG images, so the cover settings can decode them. What a cover
//! write alone does is covered in `crates/core/tests/mka_covers.rs`.

#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use mka_fixture::*;
use tagrex_commands::{App, CoverArtDto, PlanDto};
use tagrex_core::model::{CoverArt, CoverKind, TagEngine, TagMap};

struct Library {
    dir: PathBuf,
    app: App,
}

impl Library {
    fn open(name: &str) -> Self {
        let dir = temp_path("mka-cover-undo", name);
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

/// A real image of 16 by 16 pixels, its colours from `seed`.
fn image_bytes(seed: u8, format: image::ImageFormat) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(16, 16, |x, y| {
        image::Rgb([seed, (x as u8).wrapping_mul(16), (y as u8).wrapping_mul(16)])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn dto(kind: &str, mime: &str, data: &[u8], description: &str) -> CoverArtDto {
    CoverArtDto {
        mime: mime.to_string(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(data),
        kind: kind.to_string(),
        description: description.to_string(),
    }
}

fn png_dto(kind: &str, seed: u8) -> CoverArtDto {
    dto(
        kind,
        "image/png",
        &image_bytes(seed, image::ImageFormat::Png),
        "",
    )
}

fn jpeg_dto(kind: &str, seed: u8) -> CoverArtDto {
    dto(
        kind,
        "image/jpeg",
        &image_bytes(seed, image::ImageFormat::Jpeg),
        "",
    )
}

/// One side of a planned cover change, as covers.
fn arts(dtos: &[CoverArtDto]) -> Vec<CoverArt> {
    dtos.iter()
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

/// The set the plan writes into `path`.
fn planned(plan: &PlanDto, path: &Path) -> Vec<CoverArt> {
    let change = plan
        .changes
        .iter()
        .find(|change| Path::new(&change.path) == path)
        .unwrap_or_else(|| panic!("no change for {}", path.display()));
    arts(&change.cover_change.as_ref().expect("a cover change").new)
}

/// The attachments that are not covers, as bytes, in order.
fn other_attachments(file: &[u8]) -> Vec<Vec<u8>> {
    attachment_views(file)
        .into_iter()
        .filter(|view| !view.is_image())
        .map(|view| view.bytes)
        .collect()
}

fn assert_kept(original: &[u8], path: &Path, label: &str) {
    let after = std::fs::read(path).unwrap();
    assert_structure_kept_but_attachments(original, &after, label);
    assert!(
        other_attachments(original) == other_attachments(&after),
        "{label}: an attachment that is not a cover changed, went or moved"
    );
    assert_eq!(
        attachments_elements(&after).1,
        0,
        "{label}: an Attachments element with no file"
    );
}

/// A file with no attachments, a `SeekHead` with room after it.
fn bare_file() -> Vec<u8> {
    let mut children = vec![
        void_of_total_len(96),
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::TAGS,
            &[tag(targets_empty(), &[simple("ARTIST", "Artist A")])],
        ),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::TAGS, id::CUES],
        &CUE_TIMES,
    ))
}

fn fixtures() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("common", rich_common(false).bytes),
        ("standard", rich_standard(false).bytes),
        ("common, unknown size", rich_common(true).bytes),
        ("no attachments", bare_file()),
    ]
}

/// Criteria 1, 4 and 5 through the cover panel's set: the new set is in the
/// file after the apply, and the old one after the undo, also in a new
/// session.
#[test]
fn a_new_cover_set_applies_and_undoes_also_in_a_new_session() {
    let mut library = Library::open("set");
    for restart in [false, true] {
        for (layout, original) in fixtures() {
            let label = format!("{layout}, new session: {restart}");
            let path = library.file("track.mka", &original);
            let before = covers(&path);
            let tags = read(&path);

            let plan = library
                .app
                .preview_cover_set(
                    std::slice::from_ref(&path),
                    &[
                        png_dto("front", 10),
                        jpeg_dto("back", 20),
                        dto(
                            "media",
                            "image/png",
                            &image_bytes(30, image::ImageFormat::Png),
                            "The disc",
                        ),
                    ],
                )
                .unwrap_or_else(|error| panic!("{label}: {error:?}"));
            assert_eq!(plan.changes.len(), 1, "{label}: nothing planned");
            let wanted = planned(&plan, &path);
            assert_eq!(wanted.len(), 3, "{label}");
            let batch = library
                .app
                .apply(&plan)
                .unwrap_or_else(|error| panic!("{label}: {error:?}"));
            assert!(
                covers(&path) == wanted,
                "{label}: the set does not read back"
            );
            assert_eq!(read(&path), tags, "{label}: the tags");
            assert_kept(&original, &path, &label);

            if restart {
                library.restart();
            }
            library
                .app
                .undo(batch.id)
                .unwrap_or_else(|error| panic!("{label}: undo: {error:?}"));
            assert!(covers(&path) == before, "{label}: undone");
            assert_eq!(read(&path), tags, "{label}: the tags, undone");
            assert_kept(&original, &path, &format!("{label}, undone"));
        }
    }
}

/// Criteria 3 and 4 through "remove all": no image attachment is left, the
/// others stay, and undo gives the covers back.
#[test]
fn removing_every_cover_applies_and_undoes() {
    let mut library = Library::open("remove");
    for (layout, original) in fixtures() {
        if layout == "no attachments" {
            continue;
        }
        let path = library.file("track.mka", &original);
        let before = covers(&path);
        assert!(!before.is_empty(), "{layout}: the fixture has a cover");

        let plan = library
            .app
            .preview_cover_remove(std::slice::from_ref(&path))
            .unwrap_or_else(|error| panic!("{layout}: {error:?}"));
        assert_eq!(plan.changes.len(), 1, "{layout}: nothing planned");
        let batch = library
            .app
            .apply(&plan)
            .unwrap_or_else(|error| panic!("{layout}: {error:?}"));
        assert!(covers(&path).is_empty(), "{layout}");
        assert!(
            attachment_views(&std::fs::read(&path).unwrap())
                .iter()
                .all(|view| !view.is_image()),
            "{layout}: an image attachment stayed"
        );
        assert_kept(&original, &path, layout);

        library
            .app
            .undo(batch.id)
            .unwrap_or_else(|error| panic!("{layout}: undo: {error:?}"));
        assert!(covers(&path) == before, "{layout}: undone");
        assert_kept(&original, &path, &format!("{layout}, undone"));
    }
}

/// An embedded front cover replaces the front and keeps the back (#56), in
/// an MKA file too; undo gives back the old front.
#[test]
fn an_embedded_front_cover_keeps_the_back_and_undoes() {
    let mut library = Library::open("embed");
    let back = image_bytes(40, image::ImageFormat::Png);
    let mut children = vec![
        void_of_total_len(96),
        info_with_crc(Some("Song Title")),
        tracks_with_crc(),
        master_with_crc(
            id::ATTACHMENTS,
            &[
                attached_file(
                    "cover.jpg",
                    "image/jpeg",
                    COVER_UID,
                    &image_bytes(41, image::ImageFormat::Jpeg),
                ),
                attached_file("notes.txt", "text/plain", NOTES_UID, b"liner notes"),
                attached_file("back.png", "image/png", 0xBAC0, &back),
            ],
        ),
    ];
    children.extend(two_clusters());
    children.push(cues_of_two());
    let original = mka(&segment_children(
        &children,
        &[id::INFO, id::TRACKS, id::ATTACHMENTS, id::CUES],
        &CUE_TIMES,
    ));
    let path = library.file("track.mka", &original);
    let before = covers(&path);
    assert_eq!(before.len(), 2, "the fixture has a front and a back");

    let plan = library
        .app
        .preview_cover_embed(std::slice::from_ref(&path), &png_dto("front", 42))
        .unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(plan.changes.len(), 1, "nothing planned");
    let wanted = planned(&plan, &path);
    let batch = library.app.apply(&plan).unwrap();
    let after = covers(&path);
    assert!(after == wanted, "the set does not read back");
    assert!(
        after
            .iter()
            .any(|c| c.kind == CoverKind::Back && c.data == back),
        "the back cover went"
    );
    assert_kept(&original, &path, "embedded");

    library.app.undo(batch.id).unwrap();
    assert!(covers(&path) == before, "undone");
    assert_kept(&original, &path, "embedded, undone");
}

/// A cover batch over three files cancelled once the first is written is
/// rolled back: every file has its covers, tags and other attachments as
/// before, and nothing is journaled (#437, #441).
#[test]
fn a_cancelled_cover_batch_leaves_every_mka_as_it_was() {
    let mut library = Library::open("cancel");
    for remove in [false, true] {
        for (layout, original) in fixtures() {
            if remove && layout == "no attachments" {
                continue;
            }
            let label = format!("{layout}, removing: {remove}");
            let paths: Vec<PathBuf> = (1..=3)
                .map(|n| library.file(&format!("{n}.mka"), &original))
                .collect();
            let before: Vec<(Vec<CoverArt>, TagMap)> =
                paths.iter().map(|p| (covers(p), read(p))).collect();
            let plan = if remove {
                library.app.preview_cover_remove(&paths).unwrap()
            } else {
                library
                    .app
                    .preview_cover_set(&paths, &[png_dto("front", 50), jpeg_dto("back", 51)])
                    .unwrap()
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
            for (path, (old_covers, tags)) in paths.iter().zip(&before) {
                assert!(&covers(path) == old_covers, "{label}: the covers");
                assert_eq!(&read(path), tags, "{label}: the tags");
                assert_kept(&original, path, &label);
            }
            assert!(library.app.history().unwrap().is_empty(), "{label}");
        }
    }
}
