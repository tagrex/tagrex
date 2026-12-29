//! Makes one system call of a write fail, for `write_failing_steps.rs` and
//! `write_failing_longer.rs`. The first one says how it works.
//!
//! The crate root must have `mod low_room_writes;`, `mod lyrics_fixture;` and
//! `mod mka_fixture;`.
#![allow(dead_code)]

use std::path::PathBuf;

use crate::low_room_writes::*;
use crate::lyrics_fixture::Kind;
use crate::mka_fixture;
use calls::Fault;
use tagrex_core::journal::{UndoJournal, VecJournal};
use tagrex_core::model::{CoverArt, TagBlockKind, TagEngine, TagMap};
use tagrex_core::plan::Executor;

pub mod calls {
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use libc::{c_int, c_void, off_t, size_t, ssize_t};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Call {
        Write,
        Cut,
        Sync,
    }

    /// What follows the first failure.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Then {
        /// Everything works again.
        Works,
        /// The first cut after it fails too.
        OneCutFails,
        /// No cut works any more.
        NoCutWorks,
        /// No write and no cut works for this time.
        NothingFor(Duration),
        /// Nothing works for this time, also no request to store the file.
        AllFor(Duration),
        /// Nothing works any more, also no request to store the file.
        Nothing,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Fault {
        /// Only count the calls.
        None,
        /// The write or the cut with this number does not get done.
        Step(usize, Then),
        /// The system cannot store the data: the first time, or always.
        Sync { always: bool },
        /// The system cannot store the data for this time, from the first request on.
        SyncFor(Duration),
        /// The disk does not have the strong request of macOS, only the usual one.
        #[cfg(target_os = "macos")]
        NoFullSync,
    }

    struct State {
        /// The device and the number of the file.
        file: (u64, u64),
        fault: Fault,
        calls: Vec<Call>,
        steps: usize,
        failed_at: Option<Instant>,
        cut_failed: bool,
    }

    /// One for each test that runs now.
    static STATES: Mutex<Vec<State>> = Mutex::new(Vec::new());

    fn states() -> MutexGuard<'static, Vec<State>> {
        STATES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Run `body` with this fault for the file at `path`. Gives also the calls for
    /// the file, and whether one failed.
    pub fn with<T>(path: &Path, fault: Fault, body: impl FnOnce() -> T) -> (T, Vec<Call>, bool) {
        let meta = std::fs::metadata(path).unwrap();
        let file = (meta.dev(), meta.ino());
        states().push(State {
            file,
            fault,
            calls: Vec::new(),
            steps: 0,
            failed_at: None,
            cut_failed: false,
        });
        let result = body();
        let mut states = states();
        let at = states.iter().position(|state| state.file == file);
        let state = states.swap_remove(at.unwrap());
        (result, state.calls, state.failed_at.is_some())
    }

    /// [`with`] for many files, each with a fault of its own. Gives the number of the
    /// writes and cuts of each file, and whether one failed.
    pub fn with_each<T>(
        faults: &[(&Path, Fault)],
        body: impl FnOnce() -> T,
    ) -> (T, Vec<(usize, bool)>) {
        let Some(((path, fault), others)) = faults.split_first() else {
            return (body(), Vec::new());
        };
        let ((result, mut rest), calls, failed) = with(path, *fault, || with_each(others, body));
        let steps = calls.iter().filter(|call| **call != Call::Sync);
        rest.insert(0, (steps.count(), failed));
        (result, rest)
    }

    /// The state for `fd`, if it is a chosen file.
    fn of(states: &mut [State], fd: c_int) -> Option<&mut State> {
        if states.is_empty() {
            return None;
        }
        // SAFETY: the structure lives here.
        let stat = unsafe {
            let mut stat: libc::stat = std::mem::zeroed();
            (libc::fstat(fd, &mut stat) == 0).then_some(stat)?
        };
        #[allow(clippy::unnecessary_cast)]
        let file = (stat.st_dev as u64, stat.st_ino as u64);
        states.iter_mut().find(|state| state.file == file)
    }

    /// Whether this call has to fail.
    fn fails(fd: c_int, call: Call) -> bool {
        let mut states = states();
        let Some(state) = of(&mut states, fd) else {
            return false;
        };
        state.calls.push(call);
        let first = state.failed_at.is_none();
        let fails = match (state.fault, call) {
            (Fault::Sync { always }, Call::Sync) => first || always,
            (Fault::SyncFor(time), Call::Sync) => {
                state.failed_at.is_none_or(|first| first.elapsed() < time)
            }
            (Fault::Step(_, Then::Nothing), Call::Sync) => !first,
            (Fault::Step(_, Then::AllFor(time)), Call::Sync) => {
                state.failed_at.is_some_and(|first| first.elapsed() < time)
            }
            (Fault::Step(..), Call::Sync) => false,
            (Fault::Step(at, then), _) => {
                state.steps += 1;
                let once = state.failed_at.map(|time| time.elapsed());
                match (once, then) {
                    (None, _) => state.steps == at + 1,
                    (Some(_), Then::Works) => false,
                    (Some(_), Then::OneCutFails) => call == Call::Cut && !state.cut_failed,
                    (Some(_), Then::NoCutWorks) => call == Call::Cut,
                    (Some(_), Then::Nothing) => true,
                    (Some(passed), Then::NothingFor(time) | Then::AllFor(time)) => passed < time,
                }
            }
            _ => false,
        };
        if fails {
            if first {
                state.failed_at = Some(Instant::now());
            } else if call == Call::Cut {
                state.cut_failed = true;
            }
        }
        fails
    }

    #[cfg(target_os = "macos")]
    fn has_no_full_sync(fd: c_int) -> bool {
        of(&mut states(), fd).is_some_and(|state| state.fault == Fault::NoFullSync)
    }

    fn error(code: c_int) {
        // SAFETY: the place of the error of this thread.
        unsafe {
            #[cfg(target_os = "macos")]
            let place = libc::__error();
            #[cfg(target_os = "linux")]
            let place = libc::__errno_location();
            *place = code;
        }
    }

    /// The function of the system that the one here stands in front of.
    macro_rules! system {
        ($name:literal, $type:ty) => {{
            static FOUND: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
            let found = *FOUND.get_or_init(|| {
                // SAFETY: the name ends with a zero.
                unsafe { libc::dlsym(libc::RTLD_NEXT, $name.as_ptr()) as usize }
            });
            assert!(found != 0);
            // SAFETY: the type is the one of the system for this name.
            unsafe { std::mem::transmute::<usize, $type>(found) }
        }};
    }

    type Write = unsafe extern "C" fn(c_int, *const c_void, size_t) -> ssize_t;
    type WriteAt = unsafe extern "C" fn(c_int, *const c_void, size_t, off_t) -> ssize_t;
    type Cut = unsafe extern "C" fn(c_int, off_t) -> c_int;

    #[no_mangle]
    unsafe extern "C" fn write(fd: c_int, bytes: *const c_void, len: size_t) -> ssize_t {
        if fails(fd, Call::Write) {
            error(libc::ENOSPC);
            return -1;
        }
        system!(c"write", Write)(fd, bytes, len)
    }

    macro_rules! write_at {
        ($name:ident, $text:literal) => {
            #[no_mangle]
            unsafe extern "C" fn $name(
                fd: c_int,
                bytes: *const c_void,
                len: size_t,
                at: off_t,
            ) -> ssize_t {
                if fails(fd, Call::Write) {
                    error(libc::ENOSPC);
                    return -1;
                }
                system!($text, WriteAt)(fd, bytes, len, at)
            }
        };
    }

    macro_rules! cut {
        ($name:ident, $text:literal) => {
            #[no_mangle]
            unsafe extern "C" fn $name(fd: c_int, len: off_t) -> c_int {
                if fails(fd, Call::Cut) {
                    error(libc::ENOSPC);
                    return -1;
                }
                system!($text, Cut)(fd, len)
            }
        };
    }

    macro_rules! sync {
        ($name:ident) => {
            #[no_mangle]
            unsafe extern "C" fn $name(fd: c_int) -> c_int {
                if fails(fd, Call::Sync) {
                    error(libc::ENOSPC);
                    return -1;
                }
                0
            }
        };
    }

    write_at!(pwrite, c"pwrite");
    cut!(ftruncate, c"ftruncate");
    sync!(fsync);
    #[cfg(target_os = "linux")]
    write_at!(pwrite64, c"pwrite64");
    #[cfg(target_os = "linux")]
    cut!(ftruncate64, c"ftruncate64");
    #[cfg(target_os = "linux")]
    sync!(fdatasync);

    /// `fcntl` of macOS, which has the strong request to store a file. The third
    /// argument is a variadic one: on Apple silicon it is the first one on the
    /// stack, so the seven names before it are the registers.
    #[cfg(target_os = "macos")]
    mod control {
        use super::*;

        type Control = unsafe extern "C" fn(c_int, c_int, ...) -> c_int;

        unsafe fn control(fd: c_int, command: c_int, argument: isize) -> c_int {
            if [libc::F_FULLFSYNC, libc::F_BARRIERFSYNC].contains(&command) {
                if has_no_full_sync(fd) {
                    error(libc::ENOTSUP);
                    return -1;
                }
                if fails(fd, Call::Sync) {
                    error(libc::ENOSPC);
                    return -1;
                }
                return 0;
            }
            system!(c"fcntl", Control)(fd, command, argument)
        }

        #[cfg(target_arch = "aarch64")]
        #[no_mangle]
        #[allow(clippy::too_many_arguments)]
        unsafe extern "C" fn fcntl(
            fd: c_int,
            command: c_int,
            _x2: isize,
            _x3: isize,
            _x4: isize,
            _x5: isize,
            _x6: isize,
            _x7: isize,
            argument: isize,
        ) -> c_int {
            control(fd, command, argument)
        }

        #[cfg(not(target_arch = "aarch64"))]
        #[no_mangle]
        unsafe extern "C" fn fcntl(fd: c_int, command: c_int, argument: isize) -> c_int {
            control(fd, command, argument)
        }
    }
}

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        let dir = mka_fixture::temp_path("failing-steps", name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(std::fs::canonicalize(dir).unwrap())
    }

    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    pub fn names(&self) -> Vec<String> {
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

/// A batch of two files, of which the second one gets the faults.
pub struct Batch {
    pub folder: Folder,
    pub write: Write,
    pub first: PathBuf,
    pub path: PathBuf,
    pub original: [Vec<u8>; 2],
    pub applied: [Vec<u8>; 2],
    /// Whether an undo gives the same bytes each time. An M4A gets some bytes longer
    /// when its tag was removed and comes back.
    pub stable: bool,
    /// The calls of the apply for the second file.
    pub steps: usize,
}

impl Batch {
    pub fn new(write: Write) -> Self {
        let folder = Folder::new("batch");
        let first = folder.file("a.flac", &song(Kind::Flac));
        let path = folder.file(&write.file, &write.bytes);
        let mut batch = Self {
            folder,
            first,
            path,
            original: [Vec::new(), Vec::new()],
            applied: [Vec::new(), Vec::new()],
            stable: false,
            steps: 0,
            write,
        };
        // The files are what some applies and undos made of them. A rollback of a
        // batch writes the old values, and does not keep the padding that another
        // program made.
        let mut journal = VecJournal::new();
        for _ in 0..3 {
            batch.original = batch.bytes();
            batch.apply(&mut journal).unwrap();
            batch.undo(&mut journal).unwrap();
            batch.stable = batch.same(&batch.bytes(), &batch.original);
            if batch.stable {
                break;
            }
        }
        batch.put(&batch.original);
        let path = batch.path.clone();
        let (done, calls, _) = calls::with(&path, Fault::None, || batch.apply(&mut journal));
        done.unwrap();
        let steps = calls.iter().filter(|call| **call != calls::Call::Sync);
        batch.steps = steps.count();
        batch.applied = batch.bytes();
        batch.put(&batch.original);
        assert!(
            batch.stable || batch.write.name.starts_with("M4a"),
            "{}",
            batch.write.name
        );
        batch
    }

    pub fn bytes(&self) -> [Vec<u8>; 2] {
        [&self.first, &self.path].map(|path| std::fs::read(path).unwrap())
    }

    pub fn put(&self, bytes: &[Vec<u8>; 2]) {
        std::fs::write(&self.first, &bytes[0]).unwrap();
        std::fs::write(&self.path, &bytes[1]).unwrap();
    }

    pub fn apply(&self, journal: &mut VecJournal) -> Result<(), String> {
        let plan = plan(vec![
            Action::Block(TagBlockKind::VorbisComments).change(&self.first),
            self.write.action.change(&self.path),
        ]);
        Executor::apply(&plan, journal, std::slice::from_ref(&self.folder.0))
            .map(drop)
            .map_err(|error| error.to_string())
    }

    pub fn undo(&self, journal: &mut VecJournal) -> Result<(), String> {
        let id = journal.batches().unwrap()[0].id;
        Executor::undo(journal, id, std::slice::from_ref(&self.folder.0))
            .map(drop)
            .map_err(|error| error.to_string())
    }

    /// What is read from the second file when it has these bytes.
    pub fn read(&self, bytes: &[u8]) -> Option<(TagMap, Vec<CoverArt>)> {
        let folder = Folder::new("read");
        let path = folder.file(&self.write.file, bytes);
        let tags = TagEngine::read(&path).ok()?.tags;
        Some((tags, TagEngine::read_covers(&path).ok()?))
    }

    /// The images of an MKA get new numbers with each write, of 8 bytes each. So
    /// some bytes can differ there, when the same is read.
    pub fn same(&self, one: &[Vec<u8>; 2], other: &[Vec<u8>; 2]) -> bool {
        if one == other || one[0] != other[0] || one[1].len() != other[1].len() {
            return one == other;
        }
        let differ = one[1].iter().zip(&other[1]).filter(|(a, b)| a != b);
        self.write.name.starts_with("Mka")
            && differ.count() <= 16
            && self.read(&one[1]) == self.read(&other[1])
    }

    /// Whether the files are what they were before the apply that was undone or
    /// that failed.
    pub fn is_undone(&self) -> bool {
        let now = self.bytes();
        self.same(&now, &self.original)
            || !self.stable
                && now[0] == self.original[0]
                && self.read(&now[1]) == self.read(&self.original[1])
    }

    /// Apply with `fault`, and add what is wrong then.
    pub fn apply_with(&self, fault: Fault, wrong: &mut Vec<String>) -> bool {
        self.put(&self.original);
        let mut journal = VecJournal::new();
        let (result, _, failed) = calls::with(&self.path, fault, || self.apply(&mut journal));
        let batches = journal.batches().unwrap().len();
        let mut add = |what: &str| wrong.push(format!("{}, {fault:?}: {what}", self.write.name));
        let now = self.bytes();
        match result {
            Err(error) => {
                if !self.is_undone() {
                    add(&format!(
                        "{error}, and the file has {}",
                        difference(&self.original[1], &now[1])
                    ));
                }
                // When nothing can be stored, the file that was put back is not either,
                // and the batch may stay for a later undo.
                if batches != 0 && fault != (Fault::Sync { always: true }) {
                    add("a batch in the history");
                }
            }
            Ok(()) => {
                if !self.same(&now, &self.applied) {
                    add(&format!(
                        "no error, but the file has {}",
                        difference(&self.applied[1], &now[1])
                    ));
                }
            }
        }
        if self.folder.names().len() != 2 {
            add(&format!("other files: {:?}", self.folder.names()));
        }
        failed
    }
}

pub fn difference(expected: &[u8], now: &[u8]) -> String {
    if expected == now {
        return "the right bytes".to_string();
    }
    let same = expected.iter().zip(now).take_while(|(a, b)| a == b).count();
    format!(
        "{} bytes, not {}, and other ones from byte {same}",
        now.len(),
        expected.len()
    )
}

#[track_caller]
pub fn assert_none(wrong: &[String]) {
    let some: Vec<_> = wrong.iter().take(40).cloned().collect();
    assert!(
        wrong.is_empty(),
        "{} errors:\n{}",
        wrong.len(),
        some.join("\n")
    );
}

/// At most six of the steps, with the first ones and the last one.
pub fn some_steps(count: usize) -> Vec<usize> {
    let mut steps: Vec<usize> = [0, 1, 2, count / 2, count.saturating_sub(2), count - 1].to_vec();
    steps.retain(|step| *step < count);
    steps.sort_unstable();
    steps.dedup();
    steps
}

/// Run `check` for each write, all at the same time, because TagRex waits for errors
/// that pass. It gives what is wrong. Each write is on one thread.
#[track_caller]
pub fn all_at_once(writes: Vec<Write>, check: impl Fn(Write) -> Vec<String> + Sync) {
    let wrong: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = writes
            .into_iter()
            .map(|write| scope.spawn(|| check(write)))
            .collect();
        let done = threads.into_iter().map(|thread| thread.join().unwrap());
        done.flatten().collect()
    });
    assert_none(&wrong);
}
