//! A limit that stops a write part-way, for the tests of #1084: the file size
//! limit of the process (`RLIMIT_FSIZE`). The bytes up to the limit are written, and
//! the next write gets an error, as on a full disk.
//!
//! The limit is one of the whole process, so a test that sets it runs in a process
//! of its own (`alone`).
//!
//! Shared by the tests of `tagrex-core` and `tagrex-commands`. Unix only.
#![allow(dead_code)]

use std::os::unix::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};

static ONCE: AtomicBool = AtomicBool::new(false);
static REACHED: AtomicBool = AtomicBool::new(false);

fn set(bytes: Option<usize>) {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: plain system calls with a structure of this function. They are
    // also safe in a signal handler.
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut limit), 0);
        limit.rlim_cur = match bytes {
            Some(bytes) => bytes as libc::rlim_t,
            None => limit.rlim_max,
        };
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
    }
}

extern "C" fn reached(_: libc::c_int) {
    REACHED.store(true, Ordering::SeqCst);
    if ONCE.load(Ordering::SeqCst) {
        set(None);
    }
}

/// Block the signal of the limit in this thread, or let it in. A system can give
/// it to any thread that lets it in, and then the handler runs too late. So only
/// the thread that writes lets it in.
fn mask(how: libc::c_int) {
    // SAFETY: a set of signals of this function; also safe before an `exec`.
    unsafe {
        let mut signals = std::mem::zeroed();
        libc::sigemptyset(&mut signals);
        libc::sigaddset(&mut signals, libc::SIGXFSZ);
        libc::pthread_sigmask(how, &signals, std::ptr::null_mut());
    }
}

/// Run `body` with no write past `bytes` of a file. With `once` this is so for
/// the first such write only. Gives also whether a write got there.
pub fn with<T>(bytes: usize, once: bool, body: impl FnOnce() -> T) -> (T, bool) {
    let handler: extern "C" fn(libc::c_int) = reached;
    // SAFETY: the handler only sets flags and the limit.
    unsafe { libc::signal(libc::SIGXFSZ, handler as libc::sighandler_t) };
    mask(libc::SIG_UNBLOCK);
    ONCE.store(once, Ordering::SeqCst);
    REACHED.store(false, Ordering::SeqCst);
    set(Some(bytes));
    let result = body();
    set(None);
    (result, REACHED.load(Ordering::SeqCst))
}

const ALONE: &str = "TAGREX_TEST_ALONE";

/// Run `body`, the test `name`, in a process of its own.
pub fn alone(name: &str, body: impl FnOnce()) {
    if std::env::var_os(ALONE).is_some_and(|test| test == name) {
        return body();
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(ALONE, name);
    // SAFETY: the closure makes one system call. Every thread of the new process
    // starts with this mask.
    unsafe {
        command.pre_exec(|| {
            mask(libc::SIG_BLOCK);
            Ok(())
        })
    };
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("running 1 test"), "no test {name}: {text}");
    assert!(
        output.status.success(),
        "{name}: {}\n{text}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Whether the error is the one of a write past the limit.
pub fn is_cause(error: &dyn std::error::Error) -> bool {
    let system = std::io::Error::from_raw_os_error(libc::EFBIG).to_string();
    let mut next = Some(error);
    while let Some(error) = next {
        if error.to_string().contains(&system) {
            return true;
        }
        next = error.source();
    }
    false
}
