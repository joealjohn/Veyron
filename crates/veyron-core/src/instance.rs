//! One Veyron per sign-in session. Pressing Ctrl+Shift+Esc again (with
//! Task Manager replaced) or starting Veyron twice brings the running window
//! forward instead of opening another: the second copy signals a named event
//! that the first one waits on, then exits.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Threading::{CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::w;

/// Set when another launch asked this window to come forward.
pub static SHOW: AtomicBool = AtomicBool::new(false);

/// Returns `true` when this is the first Veyron (it should run), `false`
/// after handing over to the one already running (this copy should exit).
pub fn claim(on_show: impl Fn() + Send + 'static) -> bool {
    let name = w!("Local\\Veyron.Show");
    // A copy is already running: ask it to come forward and step aside.
    // Opening with only the right to signal works even when that copy is
    // elevated (see the security descriptor below).
    if let Ok(h) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, name) } {
        hand_over(h);
        return false;
    }
    // First copy. Anyone in this sign-in session (the name is session-local)
    // may signal it, including a normal launch when this copy runs as
    // administrator: DACL Everyone = SYNCHRONIZE | EVENT_MODIFY_STATE, and a
    // medium integrity label so Windows lets non-elevated callers write up.
    // Without this an elevated Veyron could not be found and a second copy
    // would open.
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let have_sd = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:(A;;0x100002;;;WD)S:(ML;;NW;;;ME)"), SDDL_REVISION_1, &mut sd, None)
    }
    .is_ok();
    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
    let event = unsafe { CreateEventW(have_sd.then_some(&sa as *const _), false, false, name) };
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if have_sd {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
    }
    let Ok(handle) = event else {
        // Cannot create or open it at all: run rather than refuse to start.
        return true;
    };
    if already {
        // Two launches raced; the other one won.
        hand_over(handle);
        return false;
    }
    let raw = handle.0 as usize;
    let _ = std::thread::Builder::new().name("veyron-instance".into()).spawn(move || {
        let handle = windows::Win32::Foundation::HANDLE(raw as *mut core::ffi::c_void);
        while unsafe { WaitForSingleObject(handle, INFINITE) } == WAIT_OBJECT_0 {
            SHOW.store(true, Ordering::Relaxed);
            on_show();
        }
    });
    true
}

/// Signals the running copy and lets it take the foreground we were given.
fn hand_over(h: HANDLE) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = SetEvent(h);
        let _ = CloseHandle(h);
    }
}

/// Whether another Veyron holds the session's event (used by a restarted
/// copy to wait for the old one to exit before claiming).
pub fn running() -> bool {
    use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};
    match unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Local\\Veyron.Show")) } {
        Ok(h) => {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
            true
        }
        Err(_) => false,
    }
}
