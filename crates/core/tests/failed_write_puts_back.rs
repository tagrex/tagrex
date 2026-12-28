//! #1084: a write that fails after it changed the file leaves the file with the
//! bytes it had. This is about every write that `TagEngine` does. The numbers in
//! the names are the acceptance criteria of the issue.
//!
//! The write fails at the file size limit of the process (`RLIMIT_FSIZE`), as it
//! does on a full disk: the bytes up to the limit are written, and the next write
//! gets an error. There are two kinds of failure here:
//!
//! - The limit stays. It is never lower than the size that the file had, so the
//!   bytes can go back, but the file must not get longer for that (criterion 3).
//! - The limit goes with the first write that fails, like an error that passes. It
//!   can then be anywhere in the file, so also a write that makes the file shorter
//!   fails at each part of its work.
//!
//! Each of these tests starts itself again in a process of its own (`write_limit`).
//! They need Unix. The tests without a limit run everywhere.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[cfg(unix)]
#[path = "write_limit/mod.rs"]
mod limit;
mod lyrics_fixture;
mod mka_fixture;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use lyrics_fixture::*;
use mka_fixture::jpeg_of_len;
use tagrex_core::model::{
    set_legacy_code_page, CoverArt, CoverKind, Id3v2Revision, TagBlockContent, TagBlockKind,
    TagEngine, TagField, TagIoError,
};

/// The code page for old text is one of the whole process.
static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A folder of its own, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = mka_fixture::temp_path("failed-write", name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------
// The writes
// ---------------------------------------------------------------------------

type Run = Box<dyn Fn(&Path) -> Result<(), TagIoError>>;

/// One write of the engine, and the file that it is done to.
struct Write {
    name: String,
    /// The name of the file, for its extension.
    file: String,
    bytes: Vec<u8>,
    run: Run,
}

impl Write {
    fn new(
        name: &str,
        kind: Kind,
        bytes: &[u8],
        run: impl Fn(&Path) -> Result<(), TagIoError> + 'static,
    ) -> Self {
        Self {
            name: format!("{kind:?}: {name}"),
            file: format!("track.{}", kind.extension()),
            bytes: bytes.to_vec(),
            run: Box::new(run),
        }
    }

    /// The file after the write when nothing fails.
    fn good(&self) -> Vec<u8> {
        after(&self.file, &self.bytes, &self.run)
    }

    /// Whether `now` is the file after a write that nothing stopped. The images of
    /// an MKA get a new number with each write, so there only the length and what
    /// is read count.
    fn is_good(&self, good: &[u8], now: &[u8]) -> bool {
        if !self.name.starts_with("Mka") || now.len() != good.len() {
            return now == good;
        }
        let folder = Folder::new("read");
        let read = |name: &str, bytes: &[u8]| {
            let path = folder.file(name, bytes);
            let covers = TagEngine::read_covers(&path).unwrap();
            (TagEngine::read(&path).unwrap().tags, covers)
        };
        read("good.mka", good) == read("now.mka", now)
    }
}

/// What `run` makes of `bytes`.
fn after(name: &str, bytes: &[u8], run: &dyn Fn(&Path) -> Result<(), TagIoError>) -> Vec<u8> {
    let folder = Folder::new("good");
    let path = folder.file(name, bytes);
    run(&path).unwrap_or_else(|err| panic!("{name}: the write itself fails: {err}"));
    std::fs::read(&path).unwrap()
}

fn image(seed: u8, len: usize, kind: CoverKind) -> CoverArt {
    CoverArt {
        mime: "image/jpeg".to_string(),
        data: jpeg_of_len(seed, len),
        kind,
        description: String::new(),
    }
}

fn two_images() -> Vec<CoverArt> {
    vec![
        image(1, 3000, CoverKind::Front),
        image(2, 1500, CoverKind::Back),
    ]
}

/// A value longer than the padding of any file here.
fn long(word: &str) -> String {
    format!("{word} ").repeat(400).trim_end().to_string()
}

fn content(covers: Vec<CoverArt>) -> TagBlockContent {
    let tags = [
        (TagField::Title, long("Название")),
        (TagField::Artist, "Artist".to_string()),
        (TagField::Year, "2024".to_string()),
    ];
    TagBlockContent {
        tags: tags.into_iter().collect(),
        covers,
    }
}

fn song(kind: Kind) -> Vec<u8> {
    file_with_lyrics(kind, Some("Words of the song"), &[])
}

fn old_v1() -> Vec<u8> {
    id3v1("Old title", "Old artist")
}

fn old_ape() -> Vec<u8> {
    let text = |key: &str, value: &str| (key.to_string(), value.as_bytes().to_vec(), 0);
    ape_tag(&[text("Title", "Old title"), text("Album", &long("Old"))])
}

/// An MP3 with an ID3v2, an APE and an ID3v1 tag.
fn mp3_with_three_tags() -> Vec<u8> {
    [song(Kind::Mp3), old_ape(), old_v1()].concat()
}

fn field_writes() -> Vec<Write> {
    let set = |path: &Path| {
        let mut file = TagEngine::read(path)?;
        file.tags.insert(TagField::Title, long("Название"));
        file.tags.insert(TagField::Artist, "New artist".to_string());
        TagEngine::write(&file)
    };
    let clear = |path: &Path| {
        let mut file = TagEngine::read(path)?;
        file.tags.clear();
        TagEngine::write(&file)
    };
    let mut writes = Vec::new();
    for kind in ALL {
        writes.push(Write::new("new values", kind, &song(kind), set));
        let extra = [title_item(kind.family(), &long("Title"))];
        let full = file_with_lyrics(kind, Some(&long("Words")), &extra);
        writes.push(Write::new("no values", kind, &full, clear));
    }
    let three = mp3_with_three_tags();
    writes.push(Write::new(
        "new values in three tags",
        Kind::Mp3,
        &three,
        set,
    ));
    writes.push(Write::new(
        "no values in three tags",
        Kind::Mp3,
        &three,
        clear,
    ));
    writes
}

fn image_writes() -> Vec<Write> {
    let mut writes = Vec::new();
    for kind in ALL {
        let name = format!("track.{}", kind.extension());
        let without = song(kind);
        let with = after(&name, &without, &|path| {
            TagEngine::write_covers(path, &two_images())
        });
        let one = || vec![image(3, 6000, CoverKind::Front)];
        for (action, bytes, covers) in [
            ("two images", &without, two_images()),
            ("another image", &with, one()),
            ("no image", &with, Vec::new()),
        ] {
            writes.push(Write::new(action, kind, bytes, move |path| {
                TagEngine::write_covers(path, &covers)
            }));
        }
        for (action, bytes, covers) in [
            ("two images, for an undo", &without, two_images()),
            ("no image, for an undo", &with, Vec::new()),
        ] {
            writes.push(Write::new(action, kind, bytes, move |path| {
                TagEngine::restore_covers(path, &covers)
            }));
        }
    }
    let three = mp3_with_three_tags();
    writes.push(Write::new(
        "images beside three tags",
        Kind::Mp3,
        &three,
        |path| TagEngine::write_covers(path, &two_images()),
    ));
    writes
}

/// The kinds of block that each format can have here.
fn blocks_of(kind: Kind) -> Vec<TagBlockKind> {
    match kind {
        Kind::Mp3 => vec![TagBlockKind::Id3v2, TagBlockKind::Ape, TagBlockKind::Id3v1],
        Kind::Aac => vec![TagBlockKind::Id3v2],
        Kind::Aiff => vec![TagBlockKind::Id3v2, TagBlockKind::AiffText],
        Kind::Wav => vec![TagBlockKind::Id3v2, TagBlockKind::RiffInfo],
        Kind::Flac | Kind::Ogg | Kind::Opus => vec![TagBlockKind::VorbisComments],
        Kind::M4a => vec![TagBlockKind::Mp4Ilst],
        Kind::WavPack | Kind::Ape | Kind::Mpc => vec![TagBlockKind::Ape],
        Kind::Mka => vec![TagBlockKind::Matroska],
    }
}

fn block_writes() -> Vec<Write> {
    let mut writes = Vec::new();
    for kind in ALL {
        let name = format!("track.{}", kind.extension());
        let bytes = song(kind);
        for block in blocks_of(kind) {
            let covers = match block {
                // An MKA has its images outside the block.
                TagBlockKind::Matroska => Vec::new(),
                block if block.holds_pictures() => two_images(),
                _ => Vec::new(),
            };
            let new = content(covers);
            let with = after(&name, &bytes, &|path| {
                TagEngine::write_block(path, block, None, &new)
            });
            let again = new.clone();
            let action = format!("write {}", block.name());
            writes.push(Write::new(&action, kind, &bytes, move |path| {
                TagEngine::write_block(path, block, None, &new)
            }));
            let action = format!("restore {}", block.name());
            writes.push(Write::new(&action, kind, &bytes, move |path| {
                TagEngine::restore_block(path, block, &again)
            }));
            let action = format!("remove {}", block.name());
            writes.push(Write::new(&action, kind, &with, move |path| {
                TagEngine::remove_block(path, block)
            }));
        }
    }
    let three = mp3_with_three_tags();
    for block in blocks_of(Kind::Mp3) {
        let action = format!("remove {} of three", block.name());
        writes.push(Write::new(&action, Kind::Mp3, &three, move |path| {
            TagEngine::remove_block(path, block)
        }));
    }
    writes
}

/// An ID3v2 tag with text in windows-1251, which the frames call Latin-1.
fn old_text_tag() -> Vec<u8> {
    let text = [vec![0], cp1251(&long("Название"))].concat();
    let frames = [
        id3_frame(3, b"TIT2", &text),
        id3_frame(3, b"TPE1", &[vec![0], cp1251("Исполнитель")].concat()),
    ];
    id3_tag(3, &frames)
}

fn to_unicode(path: &Path) -> Result<(), TagIoError> {
    set_legacy_code_page("windows-1251");
    let done = TagEngine::id3v2_text_to_unicode(path);
    set_legacy_code_page("");
    done.map(drop)
}

fn revision_and_encoding_writes() -> Vec<Write> {
    let mut writes = Vec::new();
    for kind in ID3V2_KINDS {
        for (from, to) in [(3, Id3v2Revision::V4), (4, Id3v2Revision::V3)] {
            // Many frames in UTF-8 or UTF-16, so the size of the tag changes.
            let frames: Vec<Vec<u8>> = (0..40)
                .map(|n| id3_frame(from, b"TXXX", &txxx_utf16(&format!("Name {n}"), "Значение")))
                .collect();
            let bytes = id3_file(kind, &id3_tag(from, &frames));
            let action = format!("ID3v2.{from} to {}", to.name());
            writes.push(Write::new(&action, kind, &bytes, move |path| {
                TagEngine::set_id3v2_revision(path, to).map(drop)
            }));
        }
        let bytes = id3_file(kind, &old_text_tag());
        writes.push(Write::new("old text to Unicode", kind, &bytes, to_unicode));
    }
    let bytes = [id3_file(Kind::Mp3, &old_text_tag()), old_ape(), old_v1()].concat();
    let action = "old text to Unicode in three tags";
    writes.push(Write::new(action, Kind::Mp3, &bytes, to_unicode));
    writes
}

/// The other writes that an undo does.
fn undo_writes() -> Vec<Write> {
    let mut writes = Vec::new();
    for kind in ALL {
        let bytes = song(kind);
        let name = format!("track.{}", kind.extension());
        let full = after(&name, &bytes, &|path| {
            let mut file = TagEngine::read(path)?;
            file.tags.insert(TagField::Title, long("Название"));
            TagEngine::write(&file)
        });
        let folder = Folder::new("dump");
        let path = folder.file(&name, &full);
        match kind.family() {
            Family::Id3v2 => {
                let dump = TagEngine::dump_id3v2(&path).unwrap().unwrap();
                writes.push(Write::new("the ID3v2 bytes", kind, &bytes, move |path| {
                    let revision = Some(Id3v2Revision::V3);
                    TagEngine::restore_id3v2_bytes(path, &dump, &two_images(), revision)
                }));
                let without = file_with_lyrics(kind, None, &[]);
                writes.push(Write::new("the lyrics frame", kind, &without, |path| {
                    let text = long("Слова");
                    TagEngine::put_lyrics_frame(path, *b"rus", "", &text).map(drop)
                }));
            }
            Family::Vorbis => {
                let dump = TagEngine::dump_vorbis(&path).unwrap().unwrap();
                writes.push(Write::new("the Vorbis bytes", kind, &bytes, move |path| {
                    TagEngine::restore_vorbis_bytes(path, &dump, &two_images())
                }));
            }
            Family::Matroska => {
                let dump = TagEngine::dump_matroska(&path).unwrap().unwrap();
                writes.push(Write::new(
                    "the Matroska bytes",
                    kind,
                    &bytes,
                    move |path| TagEngine::restore_matroska_bytes(path, &dump),
                ));
            }
            Family::Mp4 | Family::Ape => {}
        }
        if matches!(kind.family(), Family::Vorbis | Family::Mp4 | Family::Ape) {
            writes.push(Write::new("one stored item", kind, &bytes, |path| {
                let items = [format!("{}; {}", long("One"), long("Two"))];
                TagEngine::write_stored_items(path, &TagField::Title, &items).map(drop)
            }));
        }
    }
    let without = [song(Kind::Mp3), old_ape()].concat();
    for (action, kept) in [
        ("the ID3v1 tag", vec![]),
        ("the ID3v1 tag with a newer title", vec![TagField::Title]),
    ] {
        writes.push(Write::new(action, Kind::Mp3, &without, move |path| {
            TagEngine::put_back_id3v1(path, &old_v1(), &kept)
        }));
    }
    writes
}

fn all_writes() -> Vec<Write> {
    let mut writes = field_writes();
    writes.extend(image_writes());
    writes.extend(block_writes());
    writes.extend(revision_and_encoding_writes());
    writes.extend(undo_writes());
    writes
}

/// Report all the failures of a test, each once, so that one does not hide the
/// next.
#[track_caller]
fn assert_none(failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// How the file differs, in words: its bytes are too many to print.
fn difference(before: &[u8], after: &[u8]) -> String {
    let at = before.iter().zip(after).position(|(a, b)| a != b);
    format!(
        "{} bytes before, {} after, the first difference at {}",
        before.len(),
        after.len(),
        at.unwrap_or(before.len().min(after.len()))
    )
}

// ---------------------------------------------------------------------------
// Writes that fail
// ---------------------------------------------------------------------------

/// Fail `write` with a limit of `bytes`, and add what is wrong then. Gives whether
/// a write got to the limit.
#[cfg(unix)]
fn fail_at(write: &Write, good: &[u8], bytes: usize, once: bool, wrong: &mut Vec<String>) -> bool {
    let folder = Folder::new("limit");
    let path = folder.file(&write.file, &write.bytes);
    let (result, reached) = limit::with(bytes, once, || (write.run)(&path));
    let now = std::fs::read(&path).unwrap();
    let mut add = |what: String| {
        let limit = if once { "once at" } else { "at" };
        wrong.push(format!("{}, {limit} {bytes}: {what}", write.name));
    };
    match result {
        Ok(()) if reached => add("no error for a write that failed".to_string()),
        Ok(()) => {
            if !write.is_good(good, &now) {
                add(format!("another file: {}", difference(good, &now)));
            }
            return false;
        }
        Err(error) => {
            if now != write.bytes {
                add(difference(&write.bytes, &now));
            }
            if !limit::is_cause(&error) {
                add(format!("another error: {error}"));
            }
        }
    }
    if folder.names() != [write.file.clone()] {
        add(format!("other files: {:?}", folder.names()));
    }
    // The same write when there is room again: nothing of the first one is left.
    if let Err(error) = (write.run)(&path) {
        add(format!("the next write fails: {error}"));
    } else {
        let next = std::fs::read(&path).unwrap();
        if !write.is_good(good, &next) {
            let difference = difference(good, &next);
            add(format!("the next write gives another file: {difference}"));
        }
    }
    reached
}

/// Whether the write only adds to the end of the file. macOS does not stop that at
/// the limit.
#[cfg(unix)]
fn is_append(write: &Write) -> bool {
    cfg!(target_os = "macos") && write.name.ends_with("the ID3v1 tag")
}

/// Fail each of `writes` at many places. A write that makes the file longer must
/// have failed at least once. One that makes it shorter can do that without a write
/// that a limit stops, but not all of them do.
#[cfg(unix)]
fn fail_everywhere(writes: &[Write]) {
    let mut wrong = Vec::new();
    let (mut shorter, mut stopped) = (0, 0);
    for write in writes {
        let good = write.good();
        assert!(good != write.bytes, "{} changes nothing", write.name);
        let (before, after) = (write.bytes.len(), good.len());
        if after > before {
            for bytes in [before, (before + after) / 2, after - 1] {
                fail_at(write, &good, bytes, false, &mut wrong);
            }
        }
        let longest = before.max(after);
        let mut places: Vec<usize> = (0..6).map(|n| longest * n / 6).collect();
        places.extend([1, before - 1, before, after - 1]);
        places.sort_unstable();
        places.dedup();
        let mut failed = 0;
        for bytes in places {
            failed += usize::from(fail_at(write, &good, bytes, true, &mut wrong));
        }
        if after > before {
            assert!(
                failed > 0 || is_append(write),
                "{} did not fail",
                write.name
            );
        } else {
            shorter += 1;
            stopped += usize::from(failed > 0);
        }
    }
    assert!(shorter == 0 || stopped > 0, "{shorter} writes did not fail");
    // One line for each write is enough to read.
    let mut names = Vec::new();
    wrong.retain(|line: &String| {
        let name = line.split(", at ").next().unwrap();
        let name = name.split(", once at ").next().unwrap().to_string();
        let new = !names.contains(&name);
        names.push(name);
        new
    });
    assert_none(&wrong);
}

// ---------------------------------------------------------------------------
// 1, 2 and 6: the bytes, the error, and the next write
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn c1_a_failed_write_of_fields_leaves_the_file_as_it_was() {
    limit::alone(
        "c1_a_failed_write_of_fields_leaves_the_file_as_it_was",
        || fail_everywhere(&field_writes()),
    );
}

#[cfg(unix)]
#[test]
fn c1_a_failed_write_of_images_leaves_the_file_as_it_was() {
    limit::alone(
        "c1_a_failed_write_of_images_leaves_the_file_as_it_was",
        || fail_everywhere(&image_writes()),
    );
}

#[cfg(unix)]
#[test]
fn c1_a_failed_write_of_a_block_leaves_the_file_as_it_was() {
    limit::alone(
        "c1_a_failed_write_of_a_block_leaves_the_file_as_it_was",
        || fail_everywhere(&block_writes()),
    );
}

#[cfg(unix)]
#[test]
fn c1_a_failed_change_of_revision_or_encoding_leaves_the_file_as_it_was() {
    limit::alone(
        "c1_a_failed_change_of_revision_or_encoding_leaves_the_file_as_it_was",
        || fail_everywhere(&revision_and_encoding_writes()),
    );
}

#[cfg(unix)]
#[test]
fn c1_a_failed_write_of_an_undo_leaves_the_file_as_it_was() {
    limit::alone(
        "c1_a_failed_write_of_an_undo_leaves_the_file_as_it_was",
        || fail_everywhere(&undo_writes()),
    );
}

/// A file that the tag library cannot write: each write that says no leaves it as
/// it was. The fixtures are damaged files, and the rest are good files cut short.
#[test]
fn c1_a_write_that_a_damaged_file_stops_leaves_the_file_as_it_was() {
    let _turn = turn();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    for entry in std::fs::read_dir(fixtures).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            files.push((name, std::fs::read(&path).unwrap()));
        }
    }
    assert!(files.len() > 20, "the fixtures are there");
    for kind in ALL {
        let bytes = song(kind);
        for part in 1..8 {
            let name = format!("cut-{part}.{}", kind.extension());
            files.push((name, bytes[..bytes.len() * part / 8].to_vec()));
        }
    }
    // Each sort of write once, whatever file it was meant for.
    let mut names = Vec::new();
    let mut writes = all_writes();
    writes.retain(|write| {
        let (_, action) = write.name.split_once(": ").unwrap();
        let new = !names.contains(&action.to_string());
        names.push(action.to_string());
        new
    });
    let folder = Folder::new("damaged");
    let (mut wrong, mut refused) = (Vec::new(), 0);
    for (name, bytes) in &files {
        for write in &writes {
            let path = folder.file(name, bytes);
            if (write.run)(&path).is_err() {
                refused += 1;
                let now = std::fs::read(&path).unwrap();
                if now != *bytes {
                    let (_, action) = write.name.split_once(": ").unwrap();
                    wrong.push(format!("{name}, {action}: {}", difference(bytes, &now)));
                }
            }
        }
    }
    assert!(refused > 100, "{refused} writes were refused");
    assert_none(&wrong);
}

/// Nothing is put back where nothing was.
#[test]
fn c1_a_write_of_a_missing_file_makes_no_file() {
    let _turn = turn();
    let folder = Folder::new("missing");
    let mut wrong = Vec::new();
    for write in all_writes() {
        let path = folder.0.join(&write.file);
        if (write.run)(&path).is_ok() {
            wrong.push(format!("{}: no error", write.name));
        }
        if !folder.names().is_empty() {
            wrong.push(format!("{}: {:?}", write.name, folder.names()));
            let _ = std::fs::remove_file(&path);
        }
    }
    assert_none(&wrong);
}

#[test]
fn c1_a_write_of_a_read_only_file_leaves_it_as_it_was() {
    let _turn = turn();
    let mut wrong = Vec::new();
    for write in all_writes() {
        let folder = Folder::new("read-only");
        let path = folder.file(&write.file, &write.bytes);
        let before = std::fs::metadata(&path).unwrap().permissions();
        let mut shut = before.clone();
        shut.set_readonly(true);
        std::fs::set_permissions(&path, shut).unwrap();
        let can_write = std::fs::OpenOptions::new().write(true).open(&path).is_ok();
        if can_write {
            eprintln!("skipped: the permissions do not stop this user");
            return;
        }
        let result = (write.run)(&path);
        let read_only = std::fs::metadata(&path).unwrap().permissions().readonly();
        let now = std::fs::read(&path).unwrap();
        let names = folder.names();
        std::fs::set_permissions(&path, before).unwrap();
        if result.is_ok() {
            wrong.push(format!("{}: no error", write.name));
        }
        if !read_only || now != write.bytes || names != [write.file.clone()] {
            wrong.push(format!("{}: the file changed", write.name));
        }
    }
    assert_none(&wrong);
}

// ---------------------------------------------------------------------------
// 5. Permissions, other attributes and hard links
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod attribute {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const NAME: &std::ffi::CStr = c"user.tagrex.test";
    const VALUE: &[u8] = b"kept";

    /// Give the file an extended attribute. `false` when the file system has none.
    pub fn set(path: &Path) -> bool {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the pointers and the length are of values that live here.
        let done = unsafe {
            #[cfg(target_os = "macos")]
            let done = libc::setxattr(
                path.as_ptr(),
                NAME.as_ptr(),
                VALUE.as_ptr().cast(),
                VALUE.len(),
                0,
                0,
            );
            #[cfg(target_os = "linux")]
            let done = libc::setxattr(
                path.as_ptr(),
                NAME.as_ptr(),
                VALUE.as_ptr().cast(),
                VALUE.len(),
                0,
            );
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let done = {
                let _ = (&path, NAME, VALUE);
                -1
            };
            done
        };
        done == 0
    }

    pub fn is_there(path: &Path) -> bool {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let mut value = [0u8; 16];
        // SAFETY: as above.
        let len = unsafe {
            #[cfg(target_os = "macos")]
            let len = libc::getxattr(
                path.as_ptr(),
                NAME.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
                0,
                0,
            );
            #[cfg(target_os = "linux")]
            let len = libc::getxattr(
                path.as_ptr(),
                NAME.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
            );
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let len = {
                let _ = (&path, NAME, &mut value);
                -1
            };
            len
        };
        usize::try_from(len).is_ok_and(|len| &value[..len] == VALUE)
    }
}

/// The file is written through a symbolic link, has a second name, permissions
/// that are not the usual ones and an extended attribute. After a failure it is the
/// same file with all of that.
#[cfg(unix)]
#[test]
fn c5_the_file_keeps_its_permissions_attributes_and_links() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    limit::alone(
        "c5_the_file_keeps_its_permissions_attributes_and_links",
        || {
            let mut wrong = Vec::new();
            for write in all_writes() {
                let after = write.good().len();
                let folder = Folder::new("attributes");
                let real = folder.file("real", &write.bytes);
                let second = folder.0.join("second");
                let path = folder.0.join(&write.file);
                std::fs::hard_link(&real, &second).unwrap();
                std::os::unix::fs::symlink(&real, &path).unwrap();
                let mode = std::fs::Permissions::from_mode(0o640);
                std::fs::set_permissions(&real, mode).unwrap();
                let has_attribute = attribute::set(&real);
                let before = std::fs::metadata(&real).unwrap();
                let names = folder.names();

                // The limit is in the file for a write that makes it shorter, so
                // there it goes after the first failure.
                let grows = after > write.bytes.len();
                let bytes = if grows { write.bytes.len() } else { after / 2 };
                let (result, reached) = limit::with(bytes, !grows, || (write.run)(&path));
                if !reached {
                    continue;
                }
                let mut check = |what: &str, good: bool| {
                    if !good {
                        wrong.push(format!("{}: {what}", write.name));
                    }
                };
                check("an error", result.is_err());
                let link = std::fs::symlink_metadata(&path).unwrap();
                check("the symbolic link", link.is_symlink());
                let now = std::fs::metadata(&real).unwrap();
                check("the same file", now.ino() == before.ino());
                check("the hard link", now.nlink() == 2);
                check("the permissions", now.mode() == before.mode());
                let kept = !has_attribute || attribute::is_there(&real);
                check("the extended attribute", kept);
                let read = std::fs::read(&second).unwrap();
                check("the bytes under the other name", read == write.bytes);
                check("no other files", folder.names() == names);
            }
            assert_none(&wrong);
        },
    );
}

/// A folder that takes no new file has no place for a second copy, so the bytes do
/// not come from one there. This is a part of criterion 3; that the disk needs no
/// more room cannot be measured here.
#[cfg(unix)]
#[test]
fn c3_the_bytes_go_back_in_a_folder_that_takes_no_new_file() {
    use std::os::unix::fs::PermissionsExt;

    limit::alone(
        "c3_the_bytes_go_back_in_a_folder_that_takes_no_new_file",
        || {
            let mut wrong = Vec::new();
            for write in all_writes() {
                if write.good().len() <= write.bytes.len() {
                    continue;
                }
                let folder = Folder::new("shut");
                let path = folder.file(&write.file, &write.bytes);
                let mode = |mode| std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(&folder.0, mode(0o555)).unwrap();
                let shut = std::fs::write(folder.0.join("probe"), b"").is_err();
                let (result, _) = limit::with(write.bytes.len(), false, || (write.run)(&path));
                std::fs::set_permissions(&folder.0, mode(0o755)).unwrap();
                if !shut {
                    eprintln!("skipped: the permissions do not stop this user");
                    return;
                }
                if is_append(&write) {
                    continue;
                }
                if result.is_ok() {
                    wrong.push(format!("{}: no error", write.name));
                }
                let now = std::fs::read(&path).unwrap();
                if now != write.bytes {
                    let difference = difference(&write.bytes, &now);
                    wrong.push(format!("{}: {difference}", write.name));
                }
            }
            assert_none(&wrong);
        },
    );
}
