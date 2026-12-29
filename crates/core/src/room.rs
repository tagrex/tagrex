//! The free space of a disk, before and after a write into a file (#1093).
//!
//! A write on a nearly full disk can stop half-way, and then there can be no room to
//! put the old bytes back either: APFS needs new space also to write over a part that a
//! file shares with a clone. So a write is refused before it starts when the room is
//! small, and it counts as done only when the system stored it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::model::TagIoError;

/// What has to be free on a disk besides the bytes of the file and of its new images.
/// APFS states some megabytes as free that it does not give out, and gives the space of
/// removed files back with a delay.
pub const ROOM_TO_SPARE: u64 = 16 << 20;

/// The disk of `path` has too little free space for a write (#1093). Nothing was
/// written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not enough free space on the disk of {}: {needed} bytes needed, {free} bytes free", .path.display())]
pub struct NoRoom {
    pub path: PathBuf,
    pub needed: u64,
    pub free: u64,
}

/// A disk and its free bytes.
struct Disk {
    id: DiskId,
    free: u64,
}

#[cfg(unix)]
type DiskId = u64;
#[cfg(windows)]
type DiskId = Vec<u16>;

/// The disk of `path`, which exists. `None` when the system does not state its size, as
/// for some network folders.
#[cfg(unix)]
fn disk(path: &Path) -> Option<Disk> {
    use std::os::unix::fs::MetadataExt;
    let id = std::fs::metadata(path).ok()?.dev();
    // Not `statvfs`: on macOS it counts the blocks in 32 bits.
    #[cfg(target_os = "macos")]
    let (blocks, free) = {
        let stat = rustix::fs::statfs(path).ok()?;
        (
            stat.f_blocks,
            stat.f_bavail.saturating_mul(stat.f_bsize as u64),
        )
    };
    #[cfg(not(target_os = "macos"))]
    let (blocks, free) = {
        let stat = rustix::fs::statvfs(path).ok()?;
        (stat.f_blocks, stat.f_bavail.saturating_mul(stat.f_frsize))
    };
    (blocks != 0).then_some(Disk { id, free })
}

#[cfg(windows)]
fn disk(path: &Path) -> Option<Disk> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumePathNameW};
    let path = std::fs::canonicalize(path).ok()?;
    let folder = match path.is_dir() {
        true => path.as_path(),
        false => path.parent()?,
    };
    let mut name: Vec<u16> = folder.as_os_str().encode_wide().collect();
    name.extend([u16::from(b'\\'), 0]);
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: the name ends with a zero, both numbers live through the call, and the
    // API keeps no pointer. The last argument may be null.
    let ok =
        unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    if ok == 0 || total == 0 {
        return None;
    }
    // The folder that the disk is mounted in, which is not always the root of a drive.
    let mut id = vec![0u16; name.len() + 1];
    // SAFETY: the name ends with a zero, and the API writes at most the stated length,
    // which holds any folder above the name.
    let ok = unsafe { GetVolumePathNameW(name.as_ptr(), id.as_mut_ptr(), id.len() as u32) };
    match ok {
        0 => {
            id = path
                .components()
                .next()?
                .as_os_str()
                .encode_wide()
                .collect()
        }
        _ => id.truncate(id.iter().position(|it| *it == 0).unwrap_or(id.len())),
    }
    Some(Disk { id, free })
}

/// The disk of `path`, or of the folder that it will be in.
fn disk_of(path: &Path) -> Option<Disk> {
    disk(path.ancestors().find(|it| it.exists())?)
}

/// The free bytes that the system states for the disk of `path`.
pub(crate) fn free(path: &Path) -> Option<u64> {
    disk_of(path).map(|disk| disk.free)
}

thread_local! {
    /// Whether the writes of this thread put back what a failed batch wrote.
    static PUTS_BACK: Cell<bool> = const { Cell::new(false) };
    /// How long [`persist`] can still wait while a [`Patience`] lives.
    static PATIENCE: Cell<Option<Duration>> = const { Cell::new(None) };
    /// The files of the batch that a failed write could not put back.
    static NOT_BACK: RefCell<BTreeSet<PathBuf>> = const { RefCell::new(BTreeSet::new()) };
}

/// Forget the files that an earlier batch could not put back.
pub(crate) fn start_batch() {
    NOT_BACK.take();
}

/// Note that the file at `path` could not be put back, when `result` says so.
pub(crate) fn note_put_back(path: &Path, result: io::Result<()>) -> io::Result<()> {
    if result.is_err() {
        NOT_BACK.with_borrow_mut(|files| files.insert(path.to_path_buf()));
    }
    result
}

/// Whether a write of the batch could not put the file at `path` back. The file can read
/// right all the same: the disk did not say that it stored it.
pub(crate) fn is_not_back(path: &Path) -> bool {
    NOT_BACK.with_borrow(|files| files.contains(path))
}

/// A limit for the time that all steps can wait together while it lives. A file can take
/// hundreds of steps, and each of them would wait in vain on a disk that stays full. One
/// inside another shares the limit of the outer one.
pub(crate) struct Patience(Option<Duration>);

impl Patience {
    /// For the steps that put one file back.
    const FILE: Duration = Duration::from_secs(1);

    pub fn for_a_file() -> Self {
        Self::new(Self::FILE)
    }

    fn new(limit: Duration) -> Self {
        let outer = PATIENCE.get();
        PATIENCE.set(outer.or(Some(limit)));
        Self(outer)
    }
}

impl Drop for Patience {
    fn drop(&mut self) {
        // What was used up inside counts for the outer one too.
        if self.0.is_none() {
            PATIENCE.set(None);
        }
    }
}

/// While it lives, no write of this thread is refused for a lack of room: a batch that
/// failed has to try to put its files back.
pub(crate) struct PutsBack(bool);

impl PutsBack {
    pub fn new() -> Self {
        Self(PUTS_BACK.replace(true))
    }
}

impl Drop for PutsBack {
    fn drop(&mut self) {
        PUTS_BACK.set(self.0);
    }
}

/// A write into a file.
pub(crate) struct Planned<'a> {
    /// Where the file is when it is written.
    pub at: &'a Path,
    /// Where it is now.
    pub now: &'a Path,
    /// The size of the images that go into it.
    pub images: u64,
    /// How many writes go into it, one after the other.
    pub writes: u64,
}

/// Refuse a write into the file at `path`, with `images` bytes of images, when its disk
/// has too little room.
pub(crate) fn ensure(path: &Path, images: u64) -> Result<(), TagIoError> {
    let (at, now) = (path, path);
    let writes = 1;
    ensure_all([Planned {
        at,
        now,
        images,
        writes,
    }])
}

/// The same for all writes of a batch, before its first one. Each disk needs room for
/// its largest file once more, and for all images. Where files can share their blocks, each
/// write into a file can need its own room.
pub(crate) fn ensure_all<'a>(
    writes: impl IntoIterator<Item = Planned<'a>>,
) -> Result<(), TagIoError> {
    if PUTS_BACK.get() {
        return Ok(());
    }
    struct Needs<'a> {
        free: u64,
        /// Whether files on this disk can share their blocks.
        shares: bool,
        images: u64,
        largest: u64,
        path: &'a Path,
    }
    let mut disks: HashMap<DiskId, Needs> = HashMap::new();
    for write in writes {
        let Some(Disk { id, free }) = disk_of(write.at) else {
            continue;
        };
        let needs = disks.entry(id).or_insert_with(|| Needs {
            free,
            shares: shares_blocks(write.now),
            images: 0,
            largest: 0,
            path: write.now,
        });
        let mut size = std::fs::metadata(write.now).map_or(0, |meta| meta.len());
        if write.writes > 1 && needs.shares {
            // A write takes a little more than the file has. Without that the check of the
            // next one would refuse it in the middle of the batch.
            let more = size.saturating_add(size / 16).saturating_add(1 << 20);
            size = size.saturating_add(more.saturating_mul(write.writes - 1));
        }
        needs.images = needs.images.saturating_add(write.images);
        if size > needs.largest {
            (needs.largest, needs.path) = (size, write.now);
        }
    }
    for needs in disks.into_values() {
        let needed = ROOM_TO_SPARE
            .saturating_add(needs.largest)
            .saturating_add(needs.images);
        if needs.free < needed {
            return Err(TagIoError::NoRoom(NoRoom {
                path: needs.path.to_path_buf(),
                needed,
                free: needs.free,
            }));
        }
    }
    Ok(())
}

/// Make the system store what was written into `file`. APFS and network folders take the
/// data of a write and can fail only then. NTFS takes the space with the write itself.
fn store_file(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use rustix::io::Errno;
        // Not `sync_all` on macOS: there it also empties the cache of the drive, which is
        // slow and says nothing about the room. On Linux the two are the same request, but
        // rustix sends it past the C library, where the tests make it fail.
        #[cfg(target_os = "macos")]
        let stored = rustix::fs::fsync(file).map_err(io::Error::from);
        #[cfg(not(target_os = "macos"))]
        let stored = file.sync_all();
        if let Err(error) = stored {
            // Some network disks do not take the request at all. That says nothing about
            // the data.
            if !matches!(
                Errno::from_io_error(&error),
                Some(Errno::NOTSUP | Errno::NOSYS)
            ) {
                return Err(error);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

/// [`store_file`] for the file at `path`. Opened to read only: a write that had nothing
/// to change can end well on a file that does not let itself be written.
pub(crate) fn store(path: &Path) -> io::Result<()> {
    store_file(&File::open(path)?)
}

/// Whether a file on this disk can read back other bytes than the disk has. The drivers of
/// macOS for exFAT and FAT do so after a write that failed: the file looks as it should,
/// and is empty or has other bytes when the disk is connected again. Only a file that was
/// cut to nothing and written again is right then, each step stored.
fn reads_what_it_does_not_store(file: &File) -> bool {
    #[cfg(target_os = "macos")]
    return matches!(file_system(file).as_slice(), b"exfat" | b"msdos");
    #[cfg(not(target_os = "macos"))]
    {
        let _ = file;
        false
    }
}

/// Whether a rollback must leave the file at `path` as it is, because its disk got nearly
/// full. The file is complete, with the values of the batch. Where files can share their
/// blocks, with a clone or a snapshot, a write into it needs new room, also for bytes that
/// go to the same place, and without it the file loses a part for good. `images` are the
/// bytes of the images that come back into it.
///
/// Several writes go into one file, one after the other, and a disk does not have the room
/// of the last one back at once.
pub(crate) fn is_short(path: &Path, images: u64) -> bool {
    const WRITES: u64 = 6;
    let (Some(free), Ok(meta)) = (free(path), std::fs::metadata(path)) else {
        return false;
    };
    let size = meta.len().saturating_add(images);
    free < ROOM_TO_SPARE.saturating_add(size.saturating_mul(WRITES)) && shares_blocks(path)
}

/// The bytes that are written at once.
const PART: usize = 64 << 10;

/// Write the parts of `bytes` for which `is_needed` says so, given where they are. A part
/// that fails does not stop the others.
fn write_parts(
    file: &mut File,
    bytes: &[u8],
    is_needed: impl Fn(usize, &[u8]) -> bool,
) -> io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut result = Ok(());
    for (index, part) in bytes.chunks(PART).enumerate() {
        let at = index * PART;
        if is_needed(at, part) {
            let at = SeekFrom::Start(at as u64);
            let written = file.seek(at).and_then(|_| file.write_all(part));
            result = result.and(written);
        }
    }
    result
}

/// Whether files on the disk of `path` can share their blocks.
fn shares_blocks(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    return File::open(path).is_ok_and(|file| file_system(&file) == b"apfs");
    #[cfg(target_os = "linux")]
    {
        // Btrfs, XFS, ZFS and bcachefs, from the manual page of statfs and their sources.
        const KINDS: [u64; 4] = [0x9123_683E, 0x5846_5342, 0x2FC1_2FC1, 0xCA45_1A4E];
        rustix::fs::statfs(path).is_ok_and(|stat| KINDS.contains(&(stat.f_type as u64)))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        false
    }
}

/// The name of the file system that `file` is on, empty when it is not stated.
#[cfg(target_os = "macos")]
fn file_system(file: &File) -> Vec<u8> {
    let stat = rustix::fs::fstatfs(file);
    let name = stat.map(|stat| stat.f_fstypename).unwrap_or_default();
    let name = name.iter().take_while(|it| **it != 0);
    name.map(|it| *it as u8).collect()
}

/// Do `step` again a few times when it fails: a full disk can have room a moment later.
pub(crate) fn persist(mut step: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for wait in [20, 100, 400] {
        if step().is_ok() {
            return Ok(());
        }
        if !wait_for(Duration::from_millis(wait)) {
            break;
        }
    }
    step()
}

/// Wait, except when the [`Patience`] does not allow it.
fn wait_for(time: Duration) -> bool {
    if let Some(left) = PATIENCE.get() {
        let Some(left) = left.checked_sub(time) else {
            return false;
        };
        PATIENCE.set(Some(left));
    }
    std::thread::sleep(time);
    true
}

/// Give the file at `path` the bytes `original` again after a write that failed. Nobody
/// else has them, so it waits longer for the disk than one step.
pub(crate) fn put_back(path: &Path, original: &[u8]) -> io::Result<()> {
    let mut is_first = !is_not_back(path);
    let mut put = || try_to_put_back(path, original, std::mem::take(&mut is_first));
    let mut result = persist(&mut put);
    for _ in 0..4 {
        if result.is_ok() || !wait_for(Duration::from_millis(500)) {
            break;
        }
        result = put();
    }
    if result.is_ok() {
        NOT_BACK.with_borrow_mut(|files| files.remove(path));
    }
    note_put_back(path, result)
}

/// One try of [`put_back`]. A part that fails does not stop the others: on a full APFS
/// disk a file cannot be cut, but what it has can be written over. The first try writes
/// only the parts that differ, because each one can need room.
///
/// A file that reads right is not proof that the disk has it: an earlier try can have
/// written it without being able to store it. So the later ones write all of it.
fn try_to_put_back(path: &Path, original: &[u8], is_first: bool) -> io::Result<()> {
    use std::io::Write;
    let now = std::fs::read(path)?;
    if now == original && is_first {
        return store(path);
    }
    let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
    let len = original.len() as u64;
    if reads_what_it_does_not_store(&file) {
        file.set_len(len)?;
        store_file(&file)?;
        file.set_len(0)?;
        store_file(&file)?;
        file.write_all(original)?;
        return store_file(&file);
    }
    // First what the write added: it makes room for the rest (#1084).
    let cut = match now.len() > original.len() {
        true => file.set_len(len),
        false => Ok(()),
    };
    let written = write_parts(&mut file, original, |at, part| {
        !is_first || now.get(at..at + part.len()) != Some(part)
    });
    let stored = store_file(&file);
    cut.and(written).and(stored)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempFile(PathBuf);

    impl TempFile {
        fn new(name: &str, bytes: &[u8]) -> Self {
            let name = format!("tagrex-room-{}-{name}", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::write(&path, bytes).unwrap();
            Self(path)
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn planned(path: &Path, images: u64) -> Planned<'_> {
        let (at, now) = (path, path);
        let writes = 1;
        Planned {
            at,
            now,
            images,
            writes,
        }
    }

    #[test]
    fn the_free_room_is_that_of_the_folder_when_the_file_is_not_there_yet() {
        let file = TempFile::new("free", b"x");
        assert!(free(&file.0).is_some_and(|free| free > 0));
        assert!(free(&file.0.join("no").join("such")).is_some_and(|free| free > 0));
    }

    #[test]
    fn a_batch_needs_its_largest_file_once_and_all_its_images() {
        let small = TempFile::new("small", &[1; 10]);
        let large = TempFile::new("large", &[1; 1000]);
        // More than any disk has, so that the numbers can be read in the refusal.
        let images = 1 << 60;
        let batch = [planned(&small.0, images), planned(&large.0, images)];
        let Err(TagIoError::NoRoom(error)) = ensure_all(batch) else {
            panic!("the batch was not refused");
        };
        assert_eq!(error.needed, ROOM_TO_SPARE + 1000 + 2 * images);
        assert_eq!(error.path, large.0);
        assert!(error.free < images);
    }

    #[test]
    fn a_write_is_not_refused_while_a_failed_batch_is_put_back() {
        let file = TempFile::new("puts-back", b"x");
        assert!(ensure(&file.0, 1 << 60).is_err());
        {
            let _outer = PutsBack::new();
            drop(PutsBack::new());
            ensure(&file.0, 1 << 60).unwrap();
        }
        assert!(ensure(&file.0, 1 << 60).is_err());
    }

    #[test]
    fn put_back_gives_the_file_its_bytes_whatever_the_write_left() {
        let original: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
        let mut changed = original.clone();
        changed[0] = 9;
        changed[150_000] = 9;
        let longer = [&changed[..], &[7; 5000]].concat();
        let states = [&b""[..], &original[..70_000], &changed, &longer, &original];
        for (index, now) in states.into_iter().enumerate() {
            let file = TempFile::new(&format!("state{index}"), now);
            put_back(&file.0, &original).unwrap();
            assert!(std::fs::read(&file.0).unwrap() == original, "state {index}");
        }
    }

    #[test]
    fn a_step_that_fails_for_a_moment_is_done_again() {
        let mut tries = 0;
        persist(|| {
            tries += 1;
            match tries {
                3 => Ok(()),
                _ => Err(io::ErrorKind::StorageFull.into()),
            }
        })
        .unwrap();
        assert_eq!(tries, 3);
    }

    #[test]
    fn many_steps_in_vain_share_one_limit() {
        let _patience = Patience::for_a_file();
        let mut tries = 0;
        for _ in 0..200 {
            let step = || {
                tries += 1;
                Err(io::ErrorKind::StorageFull.into())
            };
            assert!(persist(step).is_err());
        }
        // Not the time on the clock: a busy computer sleeps longer than asked.
        assert_eq!(PATIENCE.get(), Some(Duration::ZERO));
        // One step waits 520 ms, four wait 120 ms, and then none waits any more. The first
        // five are tried 4 times, the others twice.
        assert_eq!(tries, 5 * 4 + 195 * 2);
    }

    #[test]
    fn a_limit_inside_another_one_shares_its_time() {
        let _outer = Patience::new(Duration::from_millis(100));
        for _ in 0..3 {
            let _inner = Patience::for_a_file();
            assert_eq!(PATIENCE.get(), Some(Duration::from_millis(100)));
        }
        assert!(persist(|| Err(io::ErrorKind::StorageFull.into())).is_err());
        drop(Patience::for_a_file());
        assert_eq!(PATIENCE.get(), Some(Duration::from_millis(80)));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_is_only_readable_can_be_stored() {
        use std::os::unix::fs::PermissionsExt;
        let file = TempFile::new("read-only", b"x");
        std::fs::set_permissions(&file.0, PermissionsExt::from_mode(0o444)).unwrap();
        store(&file.0).unwrap();
    }
}
