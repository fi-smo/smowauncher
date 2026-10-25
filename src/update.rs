//! Self-update from GitHub Releases.
//!
//! The installed copy asks the GitHub API for the latest release, downloads `smowauncher.exe`
//! when it's newer, verifies it against the `smowauncher.exe.sha256` published with it, and
//! stages it next to the running exe. `apply` then swaps the files (a running exe can be
//! renamed on Windows) and the caller quits; once it has let go of the single-instance lock,
//! `hand_over` starts the new version with our own (elevated) token and waits for it to
//! report that its window is up. If it exits or hangs instead, the previous version is put
//! back and started again, and the automatic checks skip that release from then on.

use serde::Deserialize;
use std::path::PathBuf;

pub const REPO: &str = "fi-smo/smowauncher";
const EXE_ASSET: &str = "smowauncher.exe";
const SHA_ASSET: &str = "smowauncher.exe.sha256";
const MAX_EXE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

pub enum Outcome {
    UpToDate(String),
    /// Downloaded and verified; call `apply` to switch to it.
    Staged(String),
}

/// "v1.2.3" / "1.2.3" → (1, 2, 3). Anything after a '-' (pre-release tags) is ignored.
pub fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let core = v.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next().flatten().unwrap_or(0), parts.next().flatten().unwrap_or(0)))
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn install_exe() -> PathBuf {
    crate::platform::autostart::install_dir().join("smowauncher.exe")
}

fn staged_exe() -> PathBuf {
    crate::platform::autostart::install_dir().join("smowauncher.new.exe")
}

fn old_exe() -> PathBuf {
    crate::platform::autostart::install_dir().join("smowauncher.old.exe")
}

/// Only the installed copy updates itself (never a development build).
pub fn is_installed_copy() -> bool {
    let (Ok(me), Ok(installed)) = (std::env::current_exe(), std::fs::canonicalize(install_exe())) else { return false };
    std::fs::canonicalize(me).is_ok_and(|m| m == installed)
}

/// Removes the previous version left behind by an update. Only call it once this version
/// has shown that it starts: until then the old exe is what a rollback restores.
pub fn cleanup() {
    let _ = std::fs::remove_file(old_exe());
}

/// A download that was never applied (the launcher exited before it was idle, or the
/// `--check-update` developer command) is stale by the next start; a fresh check replaces it.
pub fn remove_stale_download() {
    let _ = std::fs::remove_file(staged_exe());
}

/// Release that failed to start and was rolled back; automatic checks don't offer it again.
fn skip_file() -> PathBuf {
    crate::paths::data_dir().join("update-skip.txt")
}

fn skipped_version() -> Option<String> {
    std::fs::read_to_string(skip_file()).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn sha256_hex(data: &[u8]) -> Result<String, String> {
    use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut out = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    if status.is_err() {
        return Err(format!("hashing failed: {status:?}"));
    }
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// Checks GitHub and, if there's a newer release, downloads and verifies it (blocking).
/// `manual` (the user asked) also offers a release that was rolled back before.
pub fn check_and_stage(manual: bool) -> Result<Outcome, String> {
    let body = crate::platform::http::get_url(&format!("https://api.github.com/repos/{REPO}/releases/latest"), 1024 * 1024)?;
    let release: Release = serde_json::from_slice(&body).map_err(|e| format!("bad release data: {e}"))?;
    let latest = parse_version(&release.tag_name).ok_or_else(|| format!("unrecognized tag {}", release.tag_name))?;
    let current = parse_version(current_version()).unwrap_or((0, 0, 0));
    let version = release.tag_name.trim_start_matches('v').to_owned();
    if release.draft || release.prerelease || latest <= current {
        return Ok(Outcome::UpToDate(current_version().to_owned()));
    }
    if !manual && skipped_version().is_some_and(|s| s == version) {
        log::info!("update: skipping v{version}, which failed to start before");
        return Ok(Outcome::UpToDate(current_version().to_owned()));
    }
    let url = |name: &str| {
        release.assets.iter().find(|a| a.name.eq_ignore_ascii_case(name)).map(|a| a.browser_download_url.clone())
    };
    let exe_url = url(EXE_ASSET).ok_or("release has no smowauncher.exe")?;
    let sha_url = url(SHA_ASSET).ok_or("release has no checksum file")?;

    let expected = String::from_utf8_lossy(&crate::platform::http::get_url(&sha_url, 4096)?)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let exe = crate::platform::http::get_url(&exe_url, MAX_EXE_BYTES)?;
    let actual = sha256_hex(&exe)?;
    if expected.len() != 64 || actual != expected {
        return Err(format!("checksum mismatch for v{version} (expected {expected}, got {actual})"));
    }
    if exe.len() < 1024 * 1024 || &exe[..2] != b"MZ" {
        return Err("downloaded file isn't an executable".into());
    }
    std::fs::write(staged_exe(), &exe).map_err(|e| format!("saving update: {e}"))?;
    log::info!("update: v{version} downloaded and verified");
    Ok(Outcome::Staged(version))
}

/// `--stage-update <exe>` (developer aid): puts a local build where a download would go, so
/// the running instance installs it through the normal update path (handover, rollback).
pub fn stage_local(exe: &std::path::Path) -> Result<(), String> {
    if !install_exe().exists() {
        return Err("Smowauncher isn't installed (no installed copy to update)".into());
    }
    std::fs::copy(exe, staged_exe()).map_err(|e| format!("copying {}: {e}", exe.display()))?;
    Ok(())
}

/// Version label for a `stage_local` build.
pub const LOCAL_BUILD: &str = "local build";

/// "v1.2.3" for a release, as is for a local build.
fn label(version: &str) -> String {
    if version == LOCAL_BUILD { version.to_owned() } else { format!("v{version}") }
}

/// The version `apply` swapped in, for `hand_over`.
static APPLIED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Swaps in the staged exe. The caller must quit right after this returns Ok and then call
/// `hand_over` (see main.rs).
pub fn apply(version: &str) -> Result<(), String> {
    let (current, staged, old) = (install_exe(), staged_exe(), old_exe());
    if !staged.exists() {
        return Err("no update staged".into());
    }
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&current, &old).map_err(|e| format!("moving current exe aside: {e}"))?;
    if let Err(e) = std::fs::rename(&staged, &current) {
        let _ = std::fs::rename(&old, &current); // put things back
        return Err(format!("installing update: {e}"));
    }
    *APPLIED.lock().unwrap_or_else(|e| e.into_inner()) = Some(version.to_owned());
    log::info!("update: {} installed, restarting into it", label(version));
    Ok(())
}

/// How long the new version gets to bring its window up.
const READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn ready_event_name(old_pid: u32) -> Vec<u16> {
    crate::platform::wide(&format!("Local\\Smowauncher.Ready.{old_pid}"))
}

/// After `apply` and once this process no longer holds the single-instance lock: starts the
/// new version and waits until it's up. Rolls back to this version if it isn't.
pub fn hand_over() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    let version = APPLIED.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let name = ready_event_name(std::process::id());
    let event = unsafe { CreateEventW(None, true, false, crate::platform::pcwstr(&name)) };
    // Started directly (not through the task) so it inherits our token, elevation included.
    let child = std::process::Command::new(install_exe()).arg("--updated").arg(std::process::id().to_string()).spawn();
    let failure = match (child, event) {
        (Err(e), _) => format!("could not start it: {e}"),
        (Ok(_), Err(e)) => {
            // Can't hear from it; trust it rather than roll back a working update.
            log::warn!("update: no ready event ({e}); not waiting for {}", label(&version));
            return;
        }
        (Ok(mut child), Ok(event)) => {
            let deadline = std::time::Instant::now() + READY_TIMEOUT;
            let failure = loop {
                if unsafe { WaitForSingleObject(event, 100) } == WAIT_OBJECT_0 {
                    break None;
                }
                if let Ok(Some(status)) = child.try_wait() {
                    break Some(format!("it exited during startup ({status})"));
                }
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    break Some(format!("its window didn't come up within {} s", READY_TIMEOUT.as_secs()));
                }
            };
            unsafe {
                let _ = CloseHandle(event);
            }
            match failure {
                None => {
                    log::info!("update: {} is running", label(&version));
                    return;
                }
                Some(f) => f,
            }
        }
    };
    log::error!("update: {} failed to start: {failure}; going back to {}", label(&version), current_version());
    rollback(&version);
}

/// Puts this version back in place of the failed one and starts it.
fn rollback(failed_version: &str) {
    let (current, old) = (install_exe(), old_exe());
    let mut restored = false;
    for _ in 0..20 {
        // The failed exe may take a moment to be released after it exits.
        let _ = std::fs::remove_file(&current);
        if std::fs::rename(&old, &current).is_ok() {
            restored = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if !failed_version.is_empty() && failed_version != LOCAL_BUILD {
        let _ = std::fs::write(skip_file(), failed_version);
    }
    let exe = if restored { current } else { old };
    // `--restart`: take over once we've exited, as the same instance (no hand-off to the task).
    if let Err(e) = std::process::Command::new(&exe).arg("--restart").arg(std::process::id().to_string()).spawn() {
        log::error!("update: could not restart {}: {e}", exe.display());
        crate::message_box(&format!(
            "Smowauncher {failed_version} failed to start, and the previous version couldn't be restarted:\n{e}\n\nStart Smowauncher from the Start menu."
        ));
    }
}

/// Set by `--updated <pid>`: the previous version waits for our window (see `hand_over`).
static READY_FOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn expect_ready_signal(old_pid: u32) {
    READY_FOR.store(old_pid, std::sync::atomic::Ordering::Relaxed);
}

/// Our window is up: tell the previous version (if it's waiting) that the update worked.
pub fn signal_ready() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    let pid = READY_FOR.swap(0, std::sync::atomic::Ordering::Relaxed);
    if pid == 0 {
        return;
    }
    let name = ready_event_name(pid);
    unsafe {
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, crate::platform::pcwstr(&name)) {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
    let _ = std::fs::remove_file(skip_file());
}

/// `--restart <pid>` / `--after-update <pid>`: wait (up to 10 s) for the previous process to exit.
pub fn wait_for_previous(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 10_000);
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("1.10"), Some((1, 10, 0)));
        assert_eq!(parse_version("2.0.1-beta.1"), Some((2, 0, 1)));
        assert_eq!(parse_version("nightly"), None);
        assert!(parse_version("v0.10.0") > parse_version("v0.9.9"));
    }

    #[test]
    fn hashing() {
        assert_eq!(sha256_hex(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
