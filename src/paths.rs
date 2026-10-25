//! Well-known folders. Config lives in roaming AppData, caches in local AppData.

use std::path::PathBuf;

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// `%APPDATA%\Smowauncher` — config.toml, usage.json
pub fn config_dir() -> PathBuf {
    let dir = env_dir("APPDATA").join("Smowauncher");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `%LOCALAPPDATA%\Smowauncher` — logs, icon cache
pub fn data_dir() -> PathBuf {
    let dir = env_dir("LOCALAPPDATA").join("Smowauncher");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn icon_dir() -> PathBuf {
    let dir = data_dir().join("icons");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// A known folder's path (`FOLDERID_ProgramFiles` …). Unlike `%ProgramFiles%`, it can't be
/// pointed elsewhere through the per-user environment.
fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// `C:\Program Files`: only administrators can write there, which is what makes it safe to
/// run our exe from it with admin rights.
pub fn program_files() -> PathBuf {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_ProgramFiles).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
}

/// `C:\Windows\System32\<exe>`: system tools by full path, so a planted copy elsewhere
/// (the working folder, PATH) is never the one that runs.
pub fn system_exe(exe: &str) -> PathBuf {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    let dir = if n == 0 || n > buf.len() { r"C:\Windows\System32".to_owned() } else { String::from_utf16_lossy(&buf[..n]) };
    PathBuf::from(dir).join(exe)
}

/// A symbolic link or junction (or missing). Folders we clean up as admin must be real
/// folders, or deleting "our" files could delete files somewhere else.
pub fn is_link(path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path).map_or(true, |m| m.file_type().is_symlink())
}

/// The files in `dir` for cleaning up: nothing if `dir` is a link, and only plain files
/// (no links, no folders) whose name `ours` accepts.
pub fn own_files(dir: &std::path::Path, ours: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    if is_link(dir) {
        return Vec::new();
    }
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    read.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| e.file_name().to_str().is_some_and(&ours))
        .map(|e| e.path())
        .collect()
}

/// `<16 hex digits><suffix>`: the names we give cached files (icons, clipboard images).
pub fn is_hashed_name(name: &str, suffix: &str) -> bool {
    name.strip_suffix(suffix).is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}
