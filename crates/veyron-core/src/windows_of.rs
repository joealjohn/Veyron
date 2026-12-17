//! Which processes own a real, visible top-level window. This is what splits
//! "Apps" from "Background processes".

use std::collections::HashSet;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let set = &mut *(lparam.0 as *mut HashSet<u32>);
        let owned = GetWindow(hwnd, GW_OWNER).map(|h| !h.0.is_null()).unwrap_or(false);
        if IsWindowVisible(hwnd).as_bool() && !owned && GetWindowTextLengthW(hwnd) > 0 {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 == 0 {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                set.insert(pid);
            }
        }
    }
    true.into()
}

pub fn windowed_pids() -> HashSet<u32> {
    let mut set = HashSet::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut set as *mut _ as isize));
    }
    set
}
