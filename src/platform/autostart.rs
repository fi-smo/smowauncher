//! Autostart through Task Scheduler ("Run with highest privileges" at logon).
//! A task — unlike the Run registry key — can start elevated without a UAC prompt.

use super::{input, instance, shell};
use std::os::windows::process::CommandExt;
use std::process::Command;

const TASK_NAME: &str = "Smowauncher";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn task_xml(user: &str, exe: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts Smowauncher at logon with elevated rights so the Windows key works in every window.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
    </Exec>
  </Actions>
</Task>
"#,
        user = xml_escape(user),
        exe = xml_escape(exe),
    )
}

fn schtasks(args: &[&str]) -> Result<(), String> {
    let out = Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// `--install`: registers the task (asking for elevation if needed) and starts it.
pub fn install() -> Result<String, String> {
    if shell::is_elevated() {
        install_elevated()?;
    } else {
        match shell::run_self_elevated("--install-elevated")? {
            0 => {}
            code => return Err(format!("Elevated installer exited with code {code}.")),
        }
    }
    Ok("Smowauncher will now start automatically (with admin rights) when you sign in.".into())
}

/// Where the installed copy lives. Running from a copy (not the build output) means
/// rebuilding never fights the running launcher for the exe, and the task never points
/// into a build folder.
pub fn install_dir() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join(r"Programs\Smowauncher")
}

/// Asks a running instance to quit and waits (up to 3 s) for it to go away.
fn stop_running_instance() {
    if !instance::signal(input::quit_message()) {
        return;
    }
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if !instance::is_running() {
            // The process may still be releasing its exe for a moment.
            std::thread::sleep(std::time::Duration::from_millis(150));
            return;
        }
    }
    log::warn!("running instance did not quit in time");
}

/// Copies this exe into the install folder (unless it already runs from there).
fn copy_self() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let target = dir.join("smowauncher.exe");
    let same = std::fs::canonicalize(&exe).ok() == std::fs::canonicalize(&target).ok();
    if !same {
        let mut last = String::new();
        for _ in 0..20 {
            match std::fs::copy(&exe, &target) {
                Ok(_) => return Ok(target),
                Err(e) => last = e.to_string(),
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        return Err(format!("copy to {}: {last}", target.display()));
    }
    Ok(target)
}

/// `--update`: replaces the installed copy with this exe and restarts it. Needs no UAC,
/// because the scheduled task already exists and only its target file changes.
pub fn update() -> Result<(), String> {
    // Launched from a packaged (MSIX) app — e.g. a terminal inside one — our AppData writes
    // would be silently redirected into that package's private storage. Re-run through
    // Explorer, which starts us outside any package.
    if shell::in_package() {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        return shell::run_via_explorer(&exe.to_string_lossy(), "--update");
    }
    if !install_dir().join("smowauncher.exe").exists() {
        return Err("Smowauncher isn't installed yet — run it with --install first.".into());
    }
    stop_running_instance();
    let exe = copy_self()?;
    register(&exe);
    run_task()
}

/// Does the actual work; must run elevated.
pub fn install_elevated() -> Result<(), String> {
    stop_running_instance();
    let exe = copy_self()?;
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    );
    let xml = task_xml(&user, &exe.to_string_lossy());
    // schtasks expects UTF-16 with BOM for encoding="UTF-16".
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    let path = std::env::temp_dir().join("smowauncher-task.xml");
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let result = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &path.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&path);
    result?;
    register(&exe);
    run_task()
}

/// Starts the logon task now (elevated, without a UAC prompt).
pub fn run_task() -> Result<(), String> {
    schtasks(&["/Run", "/TN", TASK_NAME])
}

/// Whether the logon task exists (querying needs no admin rights).
pub fn is_installed() -> bool {
    schtasks(&["/Query", "/TN", TASK_NAME]).is_ok()
}

/// The installed copy was started without admin rights (Start menu, Explorer, another app)
/// by an administrator: it should let the logon task start it elevated instead, or the Win
/// key wouldn't work over admin windows. Standard users can't elevate, so they run as is.
pub fn should_hand_off() -> bool {
    !shell::is_elevated() && shell::can_elevate() && crate::update::is_installed_copy() && is_installed()
}

/// `--uninstall`: stops Smowauncher and removes the task, the Start menu shortcut, the
/// "Installed apps" entry and the program folder. Settings and history are kept.
pub fn uninstall() -> Result<String, String> {
    stop_running_instance();
    if is_installed() {
        if shell::is_elevated() {
            uninstall_elevated()?;
        } else {
            match shell::run_self_elevated("--uninstall-elevated")? {
                0 => {}
                code => return Err(format!("Elevated uninstaller exited with code {code}.")),
            }
        }
    }
    unregister();
    remove_install_dir_after_exit();
    Ok(format!(
        "Smowauncher has been uninstalled.\n\nYour settings and history are still in {}; delete that folder to remove them too.",
        crate::paths::config_dir().display()
    ))
}

pub fn uninstall_elevated() -> Result<(), String> {
    schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])
}

/// Deletes the program folder once this process has exited (it may be running from there).
fn remove_install_dir_after_exit() {
    let dir = install_dir();
    if !dir.exists() {
        return;
    }
    let script = format!(
        "Wait-Process -Id {} -ErrorAction SilentlyContinue; Remove-Item -LiteralPath '{}' -Recurse -Force",
        std::process::id(),
        dir.display().to_string().replace('\'', "''")
    );
    let spawned = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    if let Err(e) = spawned {
        log::warn!("uninstall: could not schedule removal of {}: {e}", dir.display());
    }
}

// ---------------------------------------------------------------- Start menu and "Installed apps"

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Smowauncher";

fn shortcut_path() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA")
        .map(|a| std::path::PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\Smowauncher.lnk"))
}

/// Adds (or refreshes) the Start menu shortcut and the entry in Settings → Apps → Installed
/// apps. Run on install and by each updated version, so existing installs get them too.
pub fn register(exe: &std::path::Path) {
    if let Err(e) = create_shortcut(exe) {
        log::warn!("install: Start menu shortcut: {e}");
    }
    if let Err(e) = write_uninstall_entry(exe) {
        log::warn!("install: uninstall entry: {e}");
    }
}

fn unregister() {
    if let Some(p) = shortcut_path() {
        let _ = std::fs::remove_file(p);
    }
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
    let key = super::wide(UNINSTALL_KEY);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, super::pcwstr(&key));
    }
}

fn create_shortcut(exe: &std::path::Path) -> Result<(), String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let path = shortcut_path().ok_or("APPDATA is not set")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let exe_h = HSTRING::from(exe.as_os_str());
    let dir_h = HSTRING::from(exe.parent().unwrap_or(exe).as_os_str());
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        link.SetPath(&exe_h).map_err(|e| e.message())?;
        link.SetWorkingDirectory(&dir_h).map_err(|e| e.message())?;
        link.SetIconLocation(&exe_h, 0).map_err(|e| e.message())?;
        link.SetDescription(&HSTRING::from("Keyboard launcher")).map_err(|e| e.message())?;
        let file: IPersistFile = link.cast().map_err(|e| e.message())?;
        file.Save(&HSTRING::from(path.as_os_str()), true).map_err(|e| e.message())
    }
}

fn write_uninstall_entry(exe: &std::path::Path) -> Result<(), String> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW,
        RegSetValueExW,
    };
    let exe_s = exe.to_string_lossy();
    let size_kb = std::fs::metadata(exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    let strings = [
        ("DisplayName", "Smowauncher".to_owned()),
        ("DisplayVersion", crate::update::current_version().to_owned()),
        ("DisplayIcon", exe_s.to_string()),
        ("InstallLocation", install_dir().to_string_lossy().into_owned()),
        ("UninstallString", format!("\"{exe_s}\" --uninstall")),
        ("URLInfoAbout", format!("https://github.com/{}", crate::update::REPO)),
    ];
    let dwords = [("NoModify", 1u32), ("NoRepair", 1), ("EstimatedSize", size_kb)];
    let subkey = super::wide(UNINSTALL_KEY);
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(HKEY_CURRENT_USER, super::pcwstr(&subkey), None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
            .ok()
            .map_err(|e| e.message())?;
        let mut result = Ok(());
        for (name, value) in &strings {
            let name = super::wide(name);
            let data: Vec<u8> = super::wide(value).iter().flat_map(|u| u.to_le_bytes()).collect();
            if let Err(e) = RegSetValueExW(key, super::pcwstr(&name), None, REG_SZ, Some(&data)).ok() {
                result = Err(e.message());
            }
        }
        for (name, value) in dwords {
            let name = super::wide(name);
            if let Err(e) = RegSetValueExW(key, super::pcwstr(&name), None, REG_DWORD, Some(&value.to_le_bytes())).ok() {
                result = Err(e.message());
            }
        }
        let _ = RegCloseKey(key);
        result
    }
}
