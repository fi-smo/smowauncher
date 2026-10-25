//! Single instance: a second launch asks the running one to show itself (or quit).

use super::{input, pcwstr, wide};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
};

/// The mutex we own while we are the running instance (0 = none).
static MUTEX: AtomicIsize = AtomicIsize::new(0);

/// Returns false if another instance already runs.
pub fn acquire() -> bool {
    let name = wide("Local\\Smowauncher.Instance");
    unsafe {
        let handle = CreateMutexW(None, false, pcwstr(&name));
        let err = GetLastError();
        // An elevated instance's mutex may not even be openable by a non-elevated process.
        match handle {
            Ok(h) if err != ERROR_ALREADY_EXISTS => {
                // Kept for the life of the process unless `release` hands over to a successor.
                MUTEX.store(h.0 as isize, Ordering::Release);
                true
            }
            Ok(h) => {
                let _ = CloseHandle(h);
                false
            }
            Err(_) => err != ERROR_ACCESS_DENIED && err != ERROR_ALREADY_EXISTS,
        }
    }
}

/// Lets a successor (restart, update) become the running instance while we finish exiting.
pub fn release() {
    let h = MUTEX.swap(0, Ordering::AcqRel);
    if h != 0 {
        unsafe {
            let _ = CloseHandle(HANDLE(h as *mut _));
        }
    }
}

pub fn is_running() -> bool {
    let class = wide(input::MSG_CLASS);
    unsafe { FindWindowW(pcwstr(&class), None) }.is_ok_and(|h| !h.is_invalid())
}

/// Waits up to `timeout` for a running instance's message window to appear.
pub fn wait_until_running(timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while !is_running() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    true
}

/// Posts `message` (a registered message id) to the running instance.
pub fn signal(message: u32) -> bool {
    let class = wide(input::MSG_CLASS);
    unsafe {
        let Ok(hwnd) = FindWindowW(pcwstr(&class), None) else { return false };
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)).is_ok()
    }
}
