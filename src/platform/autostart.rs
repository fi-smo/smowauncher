//! Installing, and autostart through a Task Scheduler logon task.
//!
//! Two ways to install, chosen by `[general] run_as_admin`:
//! - normal (the default): the copy lives in `%LOCALAPPDATA%\Programs\Smowauncher` and the
//!   task starts it as a normal program. Windows keeps normal programs out of apps running
//!   as administrator, so over those the Win key opens Start and pasting doesn't arrive.
//! - admin: the copy lives in Program Files and the task starts it with admin rights
//!   ("Run with highest privileges", no UAC prompt), so it works over admin windows too.
//!
//! An elevated task only ever points into Program Files, where only administrators can
//! change files. In a folder we can write to, any program could swap the exe and get admin
//! rights from the task without a prompt.

use super::{input, instance, shell};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const TASK_NAME: &str = "Smowauncher";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn task_xml(user: &str, exe: &str, admin: bool) -> String {
    let (description, run_level) = if admin {
        ("Starts Smowauncher at sign-in with admin rights, so the Windows key also works over admin windows.", "HighestAvailable")
    } else {
        ("Starts Smowauncher at sign-in.", "LeastPrivilege")
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>{description}</Description>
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
      <RunLevel>{run_level}</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <!-- Our single-instance lock keeps it to one; the task must start a successor while
         the copy it started is still running (switching modes, handing off). -->
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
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
    let out = Command::new(crate::paths::system_exe("schtasks.exe"))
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

/// Program Files: an admin-mode install.
pub fn admin_dir() -> PathBuf {
    crate::paths::program_files().join("Smowauncher")
}

/// `%LOCALAPPDATA%\Programs`: a normal install (and every install before 0.10).
pub fn user_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join(r"Programs\Smowauncher")
}

fn runs_from(dir: &Path) -> bool {
    let (Ok(me), Ok(dir)) = (std::env::current_exe(), std::fs::canonicalize(dir)) else { return false };
    std::fs::canonicalize(me).is_ok_and(|m| m.parent() == Some(dir.as_path()))
}

/// This process is the installed copy (not a build output or a download).
pub fn is_installed_copy() -> bool {
    runs_from(&admin_dir()) || runs_from(&user_dir())
}

/// The installed copy's folder: ours, or (for another exe, like `--stage-update`) the one
/// that's installed.
pub fn install_dir() -> PathBuf {
    if runs_from(&admin_dir()) || (!runs_from(&user_dir()) && admin_dir().join("smowauncher.exe").exists()) {
        admin_dir()
    } else {
        user_dir()
    }
}

/// `--install`: installs the way `admin` says and starts it. Admin mode asks for admin
/// rights (UAC); normal mode doesn't, unless an admin-mode install has to be replaced.
pub fn install(admin: bool) -> Result<String, String> {
    let done = if admin {
        "Smowauncher will now start when you sign in, with admin rights, so it also works over admin windows."
    } else {
        "Smowauncher will now start when you sign in."
    };
    if shell::is_elevated() {
        install_as(admin)?;
        return Ok(done.into());
    }
    if !admin {
        match install_as(false) {
            Ok(()) => return Ok(done.into()),
            // Only admin rights can replace an admin-mode install's task.
            Err(e) if admin_dir().join("smowauncher.exe").exists() => {
                log::info!("install: {e}; asking for admin rights to replace the admin-mode install")
            }
            Err(e) => return Err(e),
        }
    }
    let args = if admin { "--install-elevated" } else { "--install-elevated --normal" };
    match shell::run_self_elevated(args)? {
        0 => Ok(done.into()),
        code => Err(format!("Elevated installer exited with code {code}.")),
    }
}

/// Copies this exe into the folder for `admin`, points the logon task at it and starts it.
/// Admin mode must run elevated.
pub fn install_as(admin: bool) -> Result<(), String> {
    let dir = if admin { admin_dir() } else { user_dir() };
    let target = dir.join("smowauncher.exe");
    // The task first: if it can't be replaced, nothing has changed yet.
    create_task(&target, admin)?;
    stop_running_instance();
    copy_self(&dir)?;
    register(&target);
    if admin {
        remove_user_copy();
    } else if shell::is_elevated() {
        remove_dir_after_exit(&admin_dir(), None);
    }
    run_task()
}

/// What an elevated installed copy has to change about its install at startup.
#[derive(Debug, PartialEq, Eq)]
pub enum Fix {
    None,
    /// Admin mode, but running from the folder anyone can write to (installs before 0.10).
    MoveToProgramFiles,
    /// Normal mode, but running with admin rights (an admin-mode install switched off, or
    /// one from before 0.11, when admin mode was the only mode).
    RunWithoutAdmin,
}

pub fn needed_fix(run_as_admin: bool) -> Fix {
    if !shell::is_elevated() || !is_installed_copy() {
        return Fix::None;
    }
    match (run_as_admin, runs_from(&user_dir())) {
        (true, true) => Fix::MoveToProgramFiles,
        (true, false) => Fix::None,
        (false, _) => Fix::RunWithoutAdmin,
    }
}

/// Applies `fix` (elevated). Returns the exe that now has to be started, and whether with
/// admin rights (start it ourselves) or without (start it through the task).
pub fn apply_fix(fix: &Fix) -> Result<(PathBuf, bool), String> {
    let admin = match fix {
        Fix::None => return Err("nothing to fix".into()),
        Fix::MoveToProgramFiles => true,
        Fix::RunWithoutAdmin => false,
    };
    let dir = if admin { admin_dir() } else { user_dir() };
    let exe = copy_self(&dir)?;
    create_task(&exe, admin)?;
    register(&exe);
    if !admin && runs_from(&admin_dir()) {
        remove_dir_after_exit(&admin_dir(), None);
    }
    log::info!("install: now {} from {}", if admin { "with admin rights" } else { "without admin rights" }, exe.display());
    Ok((exe, admin))
}

/// Deletes our files from the normal-install folder (never anything else: it's a folder
/// any program can rearrange) and the folder itself if that leaves it empty.
pub fn remove_user_copy() {
    let dir = user_dir();
    if runs_from(&dir) {
        return;
    }
    let ours = |n: &str| matches!(n, "smowauncher.exe" | "smowauncher.new.exe" | "smowauncher.old.exe");
    let files = crate::paths::own_files(&dir, ours);
    if files.is_empty() {
        return;
    }
    for f in files {
        let _ = std::fs::remove_file(f);
    }
    let _ = std::fs::remove_dir(&dir);
    log::info!("install: removed the copy in {}", dir.display());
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

/// Copies this exe into `dir` (unless it already runs from there).
fn copy_self(dir: &Path) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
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

/// `--update`: replaces the installed copy with this exe and restarts it, installed the way
/// `admin` (`run_as_admin`) says. Admin mode asks for admin rights.
pub fn update(admin: bool) -> Result<(), String> {
    // Launched from a packaged (MSIX) app — e.g. a terminal inside one — our AppData writes
    // would be silently redirected into that package's private storage. Re-run through
    // Explorer, which starts us outside any package.
    if shell::in_package() {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        return shell::run_via_explorer(&exe.to_string_lossy(), "--update");
    }
    if !is_installed() {
        return Err("Smowauncher isn't installed yet — run it with --install first.".into());
    }
    install(admin).map(drop)
}

/// Creates (or replaces) the logon task that starts `exe`, with admin rights if `admin`.
/// Through the Task Scheduler API: a task file on disk could be swapped before it's read.
fn create_task(exe: &Path, admin: bool) -> Result<(), String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::Win32::System::TaskScheduler::{ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TaskScheduler};
    use windows::Win32::System::Variant::VARIANT;
    use windows::core::BSTR;
    if admin && exe.parent() != Some(admin_dir().as_path()) {
        return Err(format!("refusing to start {} with admin rights: it isn't in Program Files", exe.display()));
    }
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    );
    let xml = task_xml(&user, &exe.to_string_lossy(), admin);
    let none = VARIANT::default();
    unsafe {
        // Fails harmlessly if this thread already uses COM.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        service.Connect(&none, &none, &none, &none).map_err(|e| e.message())?;
        let folder = service.GetFolder(&BSTR::from("\\")).map_err(|e| e.message())?;
        let registered = folder.RegisterTask(
            &BSTR::from(TASK_NAME),
            &BSTR::from(xml),
            TASK_CREATE_OR_UPDATE.0,
            &none,
            &none,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &none,
        );
        if let Err(e) = registered {
            // A task registered with admin rights (when an elevated copy switched itself to
            // normal mode) can't be replaced without them. Nothing to replace if it already
            // starts this exe the same way, as it does on an update.
            if e.code() == windows::Win32::Foundation::E_ACCESSDENIED && task_starts(&folder, exe, admin) {
                log::info!("install: logon task already starts {}; left as it is", exe.display());
            } else {
                return Err(format!("registering the logon task: {}", e.message()));
            }
        }
    }
    Ok(())
}

/// Whether the logon task starts `exe` and nothing else, with admin rights only if `admin`.
unsafe fn task_starts(folder: &windows::Win32::System::TaskScheduler::ITaskFolder, exe: &Path, admin: bool) -> bool {
    use windows::Win32::System::TaskScheduler::{IExecAction, TASK_RUNLEVEL_HIGHEST, TASK_RUNLEVEL_TYPE};
    use windows::core::{BSTR, Interface};
    let check = || -> windows::core::Result<bool> {
        let def = unsafe { folder.GetTask(&BSTR::from(TASK_NAME))?.Definition()? };
        let mut level = TASK_RUNLEVEL_TYPE::default();
        unsafe { def.Principal()?.RunLevel(&mut level)? };
        let actions = unsafe { def.Actions()? };
        let mut count = 0;
        unsafe { actions.Count(&mut count)? };
        if count != 1 || (level == TASK_RUNLEVEL_HIGHEST) != admin {
            return Ok(false);
        }
        let action: IExecAction = unsafe { actions.get_Item(1)? }.cast()?;
        let (mut path, mut args) = (BSTR::new(), BSTR::new());
        unsafe {
            action.Path(&mut path)?;
            action.Arguments(&mut args)?;
        }
        Ok(args.is_empty() && path.to_string().eq_ignore_ascii_case(&exe.to_string_lossy()))
    };
    check().unwrap_or(false)
}

/// Starts the logon task now (admin mode: elevated, without a UAC prompt).
pub fn run_task() -> Result<(), String> {
    schtasks(&["/Run", "/TN", TASK_NAME])
}

/// Whether the logon task exists (querying needs no admin rights).
pub fn is_installed() -> bool {
    schtasks(&["/Query", "/TN", TASK_NAME]).is_ok()
}

/// The admin-mode copy was started without admin rights (Start menu, Explorer, another
/// app) by an administrator: let the logon task start it elevated instead. Standard users
/// can't elevate, so they run as is.
pub fn should_hand_off() -> bool {
    !shell::is_elevated() && shell::can_elevate() && runs_from(&admin_dir()) && is_installed()
}

/// `--uninstall`: stops Smowauncher and removes the task, the Start menu shortcut, the
/// "Installed apps" entry and the program folder. Settings and history are kept.
pub fn uninstall() -> Result<String, String> {
    stop_running_instance();
    if admin_dir().exists() || (is_installed() && schtasks(&["/Delete", "/TN", TASK_NAME, "/F"]).is_err()) {
        // Admin mode: both need admin rights. The elevated copy waits for us to exit before
        // it deletes the folder (we may be running from it).
        if shell::is_elevated() {
            uninstall_elevated(None)?;
        } else {
            match shell::run_self_elevated(&format!("--uninstall-elevated {}", std::process::id()))? {
                0 => {}
                code => return Err(format!("Elevated uninstaller exited with code {code}.")),
            }
        }
    }
    unregister();
    remove_user_copy_after_exit();
    Ok(format!(
        "Smowauncher has been uninstalled.\n\nYour settings and history are still in {}; delete that folder to remove them too.",
        crate::paths::config_dir().display()
    ))
}

/// Removes the task and (once `parent` and this process have exited) the Program Files folder.
pub fn uninstall_elevated(parent: Option<u32>) -> Result<(), String> {
    if is_installed() {
        schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])?;
    }
    remove_dir_after_exit(&admin_dir(), parent);
    Ok(())
}

fn powershell_after_exit(pids: &[u32], then: &str) -> std::io::Result<()> {
    let ids: Vec<String> = pids.iter().map(u32::to_string).collect();
    let script = format!("Wait-Process -Id {} -ErrorAction SilentlyContinue; {then}", ids.join(","));
    Command::new(crate::paths::system_exe(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
        .current_dir(crate::paths::system_exe("")) // not a folder it deletes
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
}

fn ps_quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "''"))
}

/// Deletes the Program Files folder once these processes have exited (they may run from
/// there). Only for Program Files: only administrators can rearrange what's inside it.
fn remove_dir_after_exit(dir: &Path, parent: Option<u32>) {
    if !dir.exists() {
        return;
    }
    let pids: Vec<u32> = std::iter::once(std::process::id()).chain(parent).collect();
    if let Err(e) = powershell_after_exit(&pids, &format!("Remove-Item -LiteralPath {} -Recurse -Force", ps_quote(dir))) {
        log::warn!("uninstall: could not schedule removal of {}: {e}", dir.display());
    }
}

/// The normal-install folder, once this process has exited: only our own files, then the
/// folder if it's empty.
fn remove_user_copy_after_exit() {
    let dir = user_dir();
    if !dir.exists() {
        return;
    }
    let files: Vec<String> = ["smowauncher.exe", "smowauncher.new.exe", "smowauncher.old.exe"].iter().map(|f| ps_quote(&dir.join(f))).collect();
    let then = format!(
        "Remove-Item -LiteralPath {} -Force -ErrorAction SilentlyContinue; Remove-Item -LiteralPath {} -ErrorAction SilentlyContinue",
        files.join(","),
        ps_quote(&dir)
    );
    if let Err(e) = powershell_after_exit(&[std::process::id()], &then) {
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
        ("InstallLocation", exe.parent().unwrap_or(exe).to_string_lossy().into_owned()),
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
