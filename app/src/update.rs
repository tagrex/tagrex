//! Telling the user that a newer TagRex exists (#435).
//!
//! One request to the GitHub Releases API for the latest published release,
//! compared with the running version. Nothing about the user or their files is
//! sent beyond what any HTTPS request carries (an address and a user agent
//! naming the version).
//!
//! When that release is newer, the updater plugin reads its `latest.json` too
//! (#602): if the release has a signed bundle for this platform and install
//! type, the notice can offer to install it. Nothing is downloaded until the
//! user asks for it.

use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Url};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Where the releases are, and the page the notice opens.
const LATEST_API: &str = "https://api.github.com/repos/tagrex/tagrex/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/tagrex/tagrex/releases/latest";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct UpdateCheckDto {
    /// The version this build is.
    pub current: String,
    /// The latest published release, without a leading `v`.
    pub latest: String,
    /// Whether `latest` is newer than `current`.
    pub newer: bool,
    /// Whether `latest` can be installed from inside the app (#602): its release
    /// has a signed update bundle for this platform and install type.
    pub installable: bool,
}

/// The update the last check found installable (#602), held for Install.
#[derive(Default)]
pub struct PendingUpdate(pub Mutex<Option<Update>>);

/// Whether this build updates itself: false when the config lists no update
/// endpoints, as the side-by-side TagRex Next overlay does (#818), so such a
/// build never asks about, offers or installs a regular release.
pub fn self_updating(app: &AppHandle) -> bool {
    endpoints_configured(app.config().plugins.0.get("updater"))
}

fn endpoints_configured(updater: Option<&serde_json::Value>) -> bool {
    updater
        .and_then(|updater| updater.get("endpoints"))
        .and_then(|endpoints| endpoints.as_array())
        .is_some_and(|endpoints| !endpoints.is_empty())
}

/// `0.21.0`, `v0.21.0` or `0.21.0-rc1` as numbers, the pre-release suffix
/// dropped. `None` for anything that does not start with a dotted number.
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next().unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Whether `latest` is a newer release than `current`. An answer either side of
/// which cannot be read is "no": a notice that might be wrong is worse than none.
fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

/// Ask GitHub for the latest release. Honours the proxy of the network settings.
pub fn check(proxy: &str) -> Result<UpdateCheckDto, String> {
    let current = env!("CARGO_PKG_VERSION");
    let mut builder = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)));
    if !proxy.trim().is_empty() {
        let proxy =
            ureq::Proxy::new(proxy.trim()).map_err(|error| format!("invalid proxy: {error}"))?;
        builder = builder.proxy(Some(proxy));
    }
    let agent = ureq::Agent::new_with_config(builder.build());
    let mut response = agent
        .get(LATEST_API)
        .header("User-Agent", &format!("TagRex/{current}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| error.to_string())?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!("GitHub answered {status}"));
    }
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|error| error.to_string())?;
    let tag = json
        .get("tag_name")
        .and_then(|value| value.as_str())
        .ok_or_else(|| "GitHub's answer has no release tag".to_string())?;
    let latest = tag.trim_start_matches('v').to_string();
    Ok(UpdateCheckDto {
        newer: is_newer(&latest, current),
        current: current.to_string(),
        latest,
        installable: false,
    })
}

/// The proxy of the network settings as the updater's client takes it: a URL,
/// `http://` assumed when the setting is a bare `host:port`.
fn proxy_url(proxy: &str) -> Option<Url> {
    let proxy = proxy.trim();
    if proxy.is_empty() {
        return None;
    }
    Url::parse(proxy)
        .ok()
        .filter(|url| url.has_host())
        .or_else(|| Url::parse(&format!("http://{proxy}")).ok())
}

/// The installable update for `latest`, read from its release's `latest.json`
/// (#602). `None` whenever that is not on offer, for whatever reason: a release
/// published before there were update bundles, no bundle for this target (a
/// build that was not installed from a package), a `latest.json` that names
/// another version, or no answer at all. The notice then stays what it was, a
/// way to the release page.
pub async fn installable(app: &AppHandle, proxy: &str, latest: &str) -> Option<Update> {
    let mut builder = app.updater_builder().timeout(Duration::from_secs(10));
    if let Some(url) = proxy_url(proxy) {
        builder = builder.proxy(url);
    }
    let update = builder.build().ok()?.check().await.ok()??;
    let same = parse_version(&update.version).is_some()
        && parse_version(&update.version) == parse_version(latest);
    same.then_some(update)
}

/// The folder the running app sits in, when its user cannot write there (#699).
///
/// The installer runs without administrator rights and keeps the folder it was
/// last installed to, so a copy put under `Program Files` by an installer run as
/// administrator stops every later update with "Error opening file for writing".
#[cfg(windows)]
pub fn protected_install_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    refuses_writes(dir).then(|| dir.to_path_buf())
}

/// Whether `dir` refuses this user a new file. Only a refusal counts: anything
/// else (a leftover probe, a full disk) is for the installer to find and report.
#[cfg(any(windows, test))]
fn refuses_writes(dir: &std::path::Path) -> bool {
    let probe = dir.join(format!(".tagrex-update-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            false
        }
        Err(error) => error.kind() == std::io::ErrorKind::PermissionDenied,
    }
}

/// What the elevated installer is told: what the updater plugin passes for the
/// passive install mode, and the folder to install to. Elevating with another
/// account's password would otherwise look up that account's folder. NSIS takes
/// `/D=` only as the last argument and unquoted, spaces included.
#[cfg(any(windows, test))]
fn elevated_installer_parameters(dir: &std::path::Path) -> String {
    format!("/P /UPDATE /R /ARGS /D={}", dir.display())
}

/// Start the installer in `bytes`, whose signature the download has checked, with
/// administrator rights, installing to `dir`. Windows asks the user first;
/// declining is an error and the app goes on. The caller quits on success so the
/// installer can replace it.
#[cfg(windows)]
pub fn run_installer_elevated(
    bytes: &[u8],
    version: &str,
    dir: &std::path::Path,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;

    if !bytes.starts_with(b"MZ") {
        return Err("the update is not an installer".to_string());
    }
    let temp = std::env::temp_dir().join(format!("TagRex-{version}-update-{}", std::process::id()));
    std::fs::create_dir_all(&temp).map_err(|error| error.to_string())?;
    let installer = temp.join(format!("TagRex_{version}-setup.exe"));
    std::fs::write(&installer, bytes).map_err(|error| error.to_string())?;

    let wide = |text: &std::ffi::OsStr| -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    };
    let file = wide(installer.as_os_str());
    let parameters = wide(std::ffi::OsStr::new(&elevated_installer_parameters(dir)));
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(file.as_ptr()),
            PCWSTR(parameters.as_ptr()),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    // At most 32 is a failure, and 5 is what declining the prompt comes back as.
    match result.0 as isize {
        code if code > 32 => Ok(()),
        5 => Err(format!(
            "TagRex needs administrator rights to update in {}",
            dir.display()
        )),
        code => Err(format!("the installer could not start (error {code})")),
    }
}

/// Whether this copy was installed from an rpm package (#787).
#[cfg(target_os = "linux")]
pub fn installed_from_rpm() -> bool {
    matches!(
        tauri::utils::platform::bundle_type(),
        Some(tauri::utils::config::BundleType::Rpm)
    )
}

/// What an rpm update comes to when the app installs it itself (#787).
#[cfg(target_os = "linux")]
pub enum RpmInstall {
    Installed,
    /// There is no `pkexec` to ask for root with; the updater plugin's own
    /// install, with its password prompt and `sudo`, is left to try.
    NoPkexec,
}

/// The command that installs the package at `path`. rpm 6 refuses a package
/// without an OpenPGP signature, which ours do not carry; the download has
/// checked the bundle against the minisign key built into the app, so only that
/// check is skipped. rpm still verifies the package digests.
#[cfg(any(target_os = "linux", test))]
fn rpm_install_args(path: &std::path::Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = ["rpm", "-U", "--nosignature"]
        .iter()
        .map(Into::into)
        .collect();
    args.push(path.into());
    args
}

/// Why `pkexec rpm` failed, in words: pkexec's own codes for a dismissed or
/// failed password prompt, otherwise what rpm wrote, which the plugin's error
/// ("Failed to install package") leaves out.
#[cfg(any(target_os = "linux", test))]
fn rpm_failure(code: Option<i32>, stderr: &str) -> String {
    let said: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let said = said.join("; ");
    match code {
        Some(126) => "the password prompt was dismissed".to_string(),
        // pkexec's own failure: its message is about polkit, not rpm.
        Some(127) if said.is_empty() => "authentication failed".to_string(),
        Some(127) => said,
        _ if !said.is_empty() => format!("rpm: {said}"),
        Some(code) => format!("rpm stopped with code {code}"),
        None => "rpm was stopped".to_string(),
    }
}

/// Install the rpm package in `bytes`, whose signature the download has
/// checked, as root through polkit: one password prompt (#787). The package is
/// written to a folder only this user can open, so nobody else can swap it
/// before rpm reads it, and the folder is removed afterwards either way.
#[cfg(target_os = "linux")]
pub fn install_rpm(bytes: &[u8]) -> Result<RpmInstall, String> {
    use std::os::unix::fs::DirBuilderExt;

    if !bytes.starts_with(&[0xed, 0xab, 0xee, 0xdb]) {
        return Err("the update is not an rpm package".to_string());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("tagrex-update-{}-{stamp}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|error| error.to_string())?;
    let package = dir.join("TagRex-update.rpm");
    let result = std::fs::write(&package, bytes)
        .map_err(|error| error.to_string())
        .and_then(|()| {
            match std::process::Command::new("pkexec")
                .args(rpm_install_args(&package))
                .output()
            {
                Ok(output) if output.status.success() => Ok(RpmInstall::Installed),
                Ok(output) => Err(rpm_failure(
                    output.status.code(),
                    &String::from_utf8_lossy(&output.stderr),
                )),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    Ok(RpmInstall::NoPkexec)
                }
                Err(error) => Err(error.to_string()),
            }
        });
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Set once an AppImage update is in place: the app then starts the new
/// AppImage itself when it exits, instead of letting Tauri restart it (#907).
#[cfg(target_os = "linux")]
static RESTART_APPIMAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this copy runs from an AppImage: the runtime names the file and the
/// folder it is mounted at.
#[cfg(target_os = "linux")]
pub fn runs_from_appimage() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    set("APPIMAGE") && set("APPDIR")
}

/// Ask for the new AppImage to be started once the app has exited (#907).
#[cfg(target_os = "linux")]
pub fn restart_appimage_after_exit() {
    RESTART_APPIMAGE.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Start the updated AppImage, if [`restart_appimage_after_exit`] asked for it.
/// Called on the app's exit, where Tauri would restart it. Tauri's restart hands
/// the new process this one's environment and working folder, which point into
/// the old AppImage's mount: the new version then reads files from the old
/// image, which therefore stays mounted until the app is quit (#907). So the new
/// AppImage starts without those paths, from the home folder, without this
/// copy's open descriptors, and the single-instance lock is released first so
/// it does not hand itself over to this exiting copy.
#[cfg(target_os = "linux")]
pub fn start_appimage_if_asked(app: &AppHandle) {
    if !RESTART_APPIMAGE.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let (Some(appimage), Some(mount)) = (std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"))
    else {
        return;
    };
    tauri_plugin_single_instance::destroy(app);
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .unwrap_or_else(|| "/".into());
    let mut command = std::process::Command::new(&appimage);
    command
        .args(std::env::args_os().skip(1))
        .env_clear()
        .envs(env_without_mount(std::env::vars_os(), &mount))
        .current_dir(home);
    // SAFETY: the hook runs between fork and exec and makes only plain system
    // calls on descriptor numbers, which are async-signal-safe.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            close_inherited_descriptors_on_exec();
            Ok(())
        });
    }
    if let Err(error) = command.spawn() {
        eprintln!("could not start the updated AppImage: {error}");
    }
}

/// Mark every descriptor above standard input, output and error close-on-exec,
/// in the child between fork and exec (#907). The old AppImage runtime hands
/// its children the write end of a pipe and stays mounted until every holder
/// has exited, and few of the descriptors the app and its libraries open are
/// close-on-exec: inherited, they kept the old image mounted for as long as
/// the new version ran.
#[cfg(target_os = "linux")]
fn close_inherited_descriptors_on_exec() {
    // SAFETY: plain system calls on descriptor numbers; a descriptor that is
    // not open only makes its call fail.
    unsafe {
        let flag = libc::CLOSE_RANGE_CLOEXEC as libc::c_uint;
        if libc::syscall(
            libc::SYS_close_range,
            3 as libc::c_uint,
            libc::c_uint::MAX,
            flag,
        ) == 0
        {
            return;
        }
        // Kernels before 5.11: one descriptor at a time, up to the limit.
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        let last = if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            limit.rlim_cur.min(65536) as libc::c_int
        } else {
            1024
        };
        for fd in 3..last {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
}

/// `vars` with every path into the AppImage mount `mount` taken out (#907). A
/// value is a list of paths split by `:`; entries at or under `mount` go, a
/// variable left with no entries goes, and a variable with none is untouched.
#[cfg(all(unix, any(target_os = "linux", test)))]
fn env_without_mount(
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    mount: &std::ffi::OsStr,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let mount = mount.as_bytes();
    let mount = mount.strip_suffix(b"/").unwrap_or(mount);
    let inside = |entry: &[u8]| {
        !mount.is_empty()
            && entry
                .strip_prefix(mount)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
    };
    vars.into_iter()
        .filter_map(|(name, value)| {
            let entries: Vec<&[u8]> = value.as_bytes().split(|byte| *byte == b':').collect();
            if !entries.iter().any(|entry| inside(entry)) {
                return Some((name, value));
            }
            let kept: Vec<&[u8]> = entries
                .into_iter()
                .filter(|entry| !entry.is_empty() && !inside(entry))
                .collect();
            if kept.is_empty() {
                return None;
            }
            let value = OsStr::from_bytes(&kept.join(&b':')).to_os_string();
            Some((name, value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        elevated_installer_parameters, endpoints_configured, is_newer, parse_version, proxy_url,
        refuses_writes, rpm_failure, rpm_install_args,
    };

    /// The regular build updates itself; one built with the TagRex Next overlay
    /// (#818) does not, since a merge patch replaces the endpoint list whole.
    #[test]
    fn only_the_regular_build_updates_itself() {
        let read = |name: &str| -> serde_json::Value {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };
        let regular = read("tauri.conf.json");
        let next = read("tauri.next.conf.json");
        assert!(endpoints_configured(regular.pointer("/plugins/updater")));
        assert!(!endpoints_configured(next.pointer("/plugins/updater")));
        assert_eq!(next["identifier"], "com.tagrex.next");
        assert_ne!(next["identifier"], regular["identifier"]);
        assert!(!endpoints_configured(None));
        // Its own yellow icons (#819), one for each of the regular build's.
        let icons = |config: &serde_json::Value| -> Vec<String> {
            config["bundle"]["icon"]
                .as_array()
                .unwrap()
                .iter()
                .map(|icon| icon.as_str().unwrap().to_owned())
                .collect()
        };
        let app_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for (regular_icon, next_icon) in icons(&regular).iter().zip(icons(&next)) {
            assert_eq!(next_icon, regular_icon.replacen("icons/", "icons-next/", 1));
            assert!(app_dir.join(&next_icon).is_file(), "{next_icon} is missing");
        }
        assert_eq!(icons(&regular).len(), icons(&next).len());
    }

    #[test]
    fn an_rpm_update_skips_only_the_signature_check() {
        let args = rpm_install_args(std::path::Path::new("/tmp/tagrex update/TagRex.rpm"));
        assert_eq!(
            args,
            [
                "rpm",
                "-U",
                "--nosignature",
                "/tmp/tagrex update/TagRex.rpm"
            ]
            .map(std::ffi::OsString::from)
        );
    }

    #[test]
    fn a_failed_rpm_install_says_why() {
        assert_eq!(
            rpm_failure(Some(126), ""),
            "the password prompt was dismissed"
        );
        assert_eq!(rpm_failure(Some(127), "\n"), "authentication failed");
        assert_eq!(
            rpm_failure(
                Some(127),
                "Error executing command as another user: Not authorized\n"
            ),
            "Error executing command as another user: Not authorized"
        );
        assert_eq!(
            rpm_failure(
                Some(1),
                "\tpackage tag-rex-0:1.6.1-1.aarch64 is already installed\n\n"
            ),
            "rpm: package tag-rex-0:1.6.1-1.aarch64 is already installed"
        );
        assert_eq!(
            rpm_failure(Some(1), "error: one\nerror: two\n"),
            "rpm: error: one; error: two"
        );
        assert_eq!(rpm_failure(Some(2), ""), "rpm stopped with code 2");
        assert_eq!(rpm_failure(None, ""), "rpm was stopped");
    }

    #[test]
    fn versions_read_with_or_without_a_v_and_a_suffix() {
        assert_eq!(parse_version("0.21.0"), Some((0, 21, 0)));
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.21.0-rc1"), Some((0, 21, 0)));
        assert_eq!(parse_version("0.21"), Some((0, 21, 0)));
        assert_eq!(parse_version("nightly"), None);
    }

    #[test]
    fn newer_means_strictly_newer_by_number_not_by_text() {
        assert!(is_newer("0.21.0", "0.20.0"));
        assert!(is_newer("0.10.0", "0.9.5"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.20.0", "0.20.0"));
        assert!(!is_newer("0.19.9", "0.20.0"));
    }

    /// Reaches the real API, so it only runs when asked for:
    /// `cargo test -p tagrex update -- --ignored`.
    #[test]
    #[ignore]
    fn the_latest_release_can_be_read_from_github() {
        let found = super::check("").expect("GitHub answers");
        assert!(super::parse_version(&found.latest).is_some(), "{found:?}");
    }

    #[test]
    fn a_bare_proxy_is_read_as_an_http_one() {
        assert_eq!(proxy_url(""), None);
        assert_eq!(
            proxy_url("proxy.local:3128").map(|url| url.to_string()),
            Some("http://proxy.local:3128/".to_string())
        );
        assert_eq!(
            proxy_url("socks5://127.0.0.1:1080").map(|url| url.to_string()),
            Some("socks5://127.0.0.1:1080".to_string())
        );
    }

    #[test]
    fn the_elevated_installer_is_told_the_folder_last_and_unquoted() {
        assert_eq!(
            elevated_installer_parameters(std::path::Path::new("Program Files/TagRex")),
            "/P /UPDATE /R /ARGS /D=Program Files/TagRex"
        );
    }

    #[test]
    fn a_writable_folder_needs_no_elevation_and_keeps_no_probe() {
        let dir = std::env::temp_dir().join(format!("tagrex-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!refuses_writes(&dir));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_folder_is_not_called_a_refusal() {
        let dir = std::env::temp_dir().join("tagrex-probe-no-such-folder");
        assert!(!refuses_writes(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_folder_is_a_refusal() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tagrex-probe-ro-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root ignores the mode, so the check only means something for a user.
        let probe_landed = std::fs::write(dir.join("root-check"), b"").is_ok();
        let refused = refuses_writes(&dir);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        if !probe_landed {
            assert!(refused);
        }
    }

    #[test]
    fn an_unreadable_version_never_announces_an_update() {
        assert!(!is_newer("nightly", "0.20.0"));
        assert!(!is_newer("0.21.0", "dev"));
    }

    /// An AppImage restarted after an update must not inherit paths into the old
    /// copy's mount (#907): those entries go, the rest of each list stays, and a
    /// variable that held only such paths goes.
    #[cfg(unix)]
    #[test]
    fn the_restart_environment_drops_paths_into_the_old_mount() {
        use super::env_without_mount;
        use std::ffi::{OsStr, OsString};

        let mount = "/tmp/.mount_TagRexNNEGMb";
        let vars = [
            (
                "XDG_DATA_DIRS",
                "/tmp/.mount_TagRexNNEGMb/usr/share/:/usr/local/share:/usr/share",
            ),
            (
                "GSETTINGS_SCHEMA_DIR",
                "/tmp/.mount_TagRexNNEGMb/usr/share/glib-2.0/schemas",
            ),
            ("OWD", "/tmp/.mount_TagRexNNEGMb/usr"),
            ("APPDIR", "/tmp/.mount_TagRexNNEGMb"),
            ("APPIMAGE", "/home/claude/TagRex.AppImage"),
            ("PATH", "/usr/local/bin:/usr/bin"),
            // Another mount whose name starts with this one's is not inside it.
            ("OTHER", "/tmp/.mount_TagRexNNEGMbX/usr:/opt"),
            ("EMPTY", ""),
        ]
        .map(|(name, value)| (OsString::from(name), OsString::from(value)));

        let cleaned = env_without_mount(vars, OsStr::new(mount));
        let get = |name: &str| {
            cleaned
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.to_str().unwrap().to_string())
        };
        assert_eq!(
            get("XDG_DATA_DIRS").as_deref(),
            Some("/usr/local/share:/usr/share")
        );
        assert_eq!(get("GSETTINGS_SCHEMA_DIR"), None);
        assert_eq!(get("OWD"), None);
        assert_eq!(get("APPDIR"), None);
        assert_eq!(
            get("APPIMAGE").as_deref(),
            Some("/home/claude/TagRex.AppImage")
        );
        assert_eq!(get("PATH").as_deref(), Some("/usr/local/bin:/usr/bin"));
        assert_eq!(
            get("OTHER").as_deref(),
            Some("/tmp/.mount_TagRexNNEGMbX/usr:/opt")
        );
        assert_eq!(get("EMPTY").as_deref(), Some(""));
        // A trailing slash on the mount changes nothing.
        let again = env_without_mount(
            [(
                OsString::from("OWD"),
                OsString::from(format!("{mount}/usr")),
            )],
            OsStr::new("/tmp/.mount_TagRexNNEGMb/"),
        );
        assert!(again.is_empty());
    }
}
