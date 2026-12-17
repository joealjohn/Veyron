//! The notification-area icon and showing/hiding the main window, as
//! Argus's resident mode: left-click shows or hides Veyron, right-click
//! offers Show and Quit, the tooltip carries CPU and memory. Runs on its own
//! thread with a hidden window for the icon's messages, because egui stops
//! running while its window is hidden; the main window is shown and hidden
//! through its handle directly for the same reason.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use eframe::egui;
use veyron_core::FrameSlot;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW, GetCursorPos, GetMessageW,
    HICON, IsIconic, IsWindowVisible, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, RegisterClassExW, RegisterWindowMessageW, SW_HIDE,
    SW_RESTORE, SW_SHOW, SetForegroundWindow, SetTimer, ShowWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage,
    WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

const CALLBACK: u32 = WM_APP + 1;
const CMD_SHOW: usize = 1;
const CMD_QUIT: usize = 2;

static MAIN: AtomicIsize = AtomicIsize::new(0);
static TRAY: AtomicIsize = AtomicIsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The window was started hidden, parked off-screen (see main).
static PARKED: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static ICON: AtomicIsize = AtomicIsize::new(0);
static SLOT: OnceLock<Arc<FrameSlot>> = OnceLock::new();
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// Records the main window, from eframe's creation context.
pub fn set_main(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(h) = cc.window_handle()
        && let RawWindowHandle::Win32(h) = h.as_raw()
    {
        MAIN.store(h.hwnd.get(), Ordering::Relaxed);
    }
    let _ = CTX.set(cc.egui_ctx.clone());
}

/// eframe shows the window just before its first frame is presented, and an
/// OpenGL window's first present takes a while on Windows: until then the
/// window is plain white. So the window is cloaked (kept out of the
/// desktop composition, still "visible" to Windows) from creation until a
/// frame has been presented, and a timer uncloaks it after 1 s whatever
/// happens, so it can never stay invisible.
static FRAMES: AtomicU32 = AtomicU32::new(0);

fn set_cloak(on: bool) {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
    let Some(h) = main_hwnd() else { return };
    let v: i32 = on as i32;
    unsafe {
        let _ = DwmSetWindowAttribute(h, DWMWA_CLOAK, (&v as *const i32).cast(), 4);
    }
}

pub fn cloak_until_painted() {
    set_cloak(true);
    let _ = std::thread::Builder::new().name("uncloak".into()).spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if FRAMES.swap(u32::MAX, Ordering::AcqRel) != u32::MAX {
            set_cloak(false);
        }
    });
}

/// Called at the start of every frame: the second one starts after the
/// first was presented, so the window can be shown.
pub fn frame_started() {
    if FRAMES.load(Ordering::Relaxed) == u32::MAX {
        return;
    }
    if FRAMES.fetch_add(1, Ordering::AcqRel) + 1 >= 2 && FRAMES.swap(u32::MAX, Ordering::AcqRel) != u32::MAX {
        set_cloak(false);
    } else if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

fn main_hwnd() -> Option<HWND> {
    let h = MAIN.load(Ordering::Relaxed);
    (h != 0).then_some(HWND(h as *mut _))
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn show_main() {
    let Some(h) = main_hwnd() else { return };
    veyron_core::HIDDEN.store(false, Ordering::Relaxed);
    if PARKED.swap(false, Ordering::Relaxed) {
        centre(h);
    }
    unsafe {
        let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
        let _ = SetForegroundWindow(h);
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Hides the window started hidden; it is centred when first shown.
pub fn park() {
    PARKED.store(true, Ordering::Relaxed);
    hide_main();
}

/// Centres the window on the primary monitor's work area (physical pixels).
fn centre(h: HWND) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos};
    unsafe {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if !GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut mi).as_bool() || GetWindowRect(h, &mut r).is_err() {
            return;
        }
        let (w, ht) = (r.right - r.left, r.bottom - r.top);
        let work = mi.rcWork;
        let x = work.left + ((work.right - work.left) - w).max(0) / 2;
        let y = work.top + ((work.bottom - work.top) - ht).max(0) / 2;
        let _ = SetWindowPos(h, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Wakes the UI (another thread changed something it shows).
pub fn repaint() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

pub fn hide_main() {
    let Some(h) = main_hwnd() else { return };
    veyron_core::HIDDEN.store(true, Ordering::Relaxed);
    unsafe {
        let _ = ShowWindow(h, SW_HIDE);
    }
}

fn toggle_main() {
    let visible = main_hwnd().is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() });
    if visible { hide_main() } else { show_main() }
}

fn wide_into(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16().take(n).chain([0])) {
        *d = c;
    }
}

fn tooltip() -> String {
    let Some(slot) = SLOT.get() else { return "Veyron".into() };
    let (cpu, used, total) = slot.summary();
    if total == 0 {
        return "Veyron".into();
    }
    let gb = |b: u64| b as f64 / 1073741824.0;
    format!("Veyron\nCPU {cpu:.0}%\nMemory {:.1} / {:.1} GB", gb(used), gb(total))
}

fn notify(op: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE, hwnd: HWND) -> bool {
    let mut d = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: CALLBACK,
        hIcon: HICON(ICON.load(Ordering::Relaxed) as *mut _),
        ..Default::default()
    };
    wide_into(&mut d.szTip, &tooltip());
    unsafe { Shell_NotifyIconW(op, &d).as_bool() }
}

fn menu(hwnd: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, CMD_SHOW, w!("Show Veyron"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, CMD_QUIT, w!("Quit"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Without this the menu does not close when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None).0 as usize;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        match cmd {
            CMD_SHOW => show_main(),
            CMD_QUIT => quit(),
            _ => {}
        }
    }
}

static QUITTING: AtomicBool = AtomicBool::new(false);

/// Quit was chosen: closing must not be turned into "hide to tray".
pub fn quitting() -> bool {
    QUITTING.load(Ordering::Relaxed)
}

/// Ends Veyron. The window is closed the normal way first, so OpenGL and
/// the window are torn down before the process ends: ending a process with
/// a live window and GL context can hang in a graphics driver (Argus #532).
/// A hidden window gets no frames, so it is shown off-screen to close. If
/// closing stalls, the process ends after 3 s anyway. Settings and history
/// are written as they change, so nothing is left to save.
pub fn quit() {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOP, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SetWindowPos};
    QUITTING.store(true, Ordering::Relaxed);
    remove();
    let _ = std::thread::Builder::new().name("veyron-quit".into()).spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::process::exit(0);
    });
    let Some(h) = main_hwnd() else { std::process::exit(0) };
    unsafe {
        if !IsWindowVisible(h).as_bool() {
            let _ = SetWindowPos(h, Some(HWND_TOP), -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Removes the icon (when the app exits or the option is turned off).
pub fn remove() {
    let h = TRAY.swap(0, Ordering::Relaxed);
    if h != 0 {
        notify(NIM_DELETE, HWND(h as *mut _));
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    ACTIVE.store(false, Ordering::Relaxed);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let r = std::panic::catch_unwind(|| match msg {
        CALLBACK => {
            match lp.0 as u32 {
                WM_LBUTTONUP => toggle_main(),
                WM_RBUTTONUP => menu(hwnd),
                _ => {}
            }
            Some(LRESULT(0))
        }
        WM_TIMER => {
            notify(NIM_MODIFY, hwnd);
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            unsafe { windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0) };
            Some(LRESULT(0))
        }
        // Explorer restarted: the icon has to be added again.
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            notify(NIM_ADD, hwnd);
            Some(LRESULT(0))
        }
        _ => None,
    });
    match r {
        Ok(Some(v)) => v,
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn make_icon() -> HICON {
    let size = 32u32;
    let rgba = crate::theme::logo_rgba(size);
    let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let mask = vec![0u8; (size * size / 8) as usize];
    unsafe { CreateIcon(None, size as i32, size as i32, 1, 32, mask.as_ptr(), bgra.as_ptr()) }.unwrap_or_default()
}

/// Adds the icon. Safe to call more than once.
pub fn start(slot: Arc<FrameSlot>) {
    let _ = SLOT.set(slot);
    if ACTIVE.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("veyron-tray".into()).spawn(|| unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            ACTIVE.store(false, Ordering::Relaxed);
            return;
        };
        if ICON.load(Ordering::Relaxed) == 0 {
            ICON.store(make_icon().0 as isize, Ordering::Relaxed);
        }
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            lpszClassName: w!("VeyronTray"),
            ..Default::default()
        };
        // Fails harmlessly when the class exists from an earlier start.
        RegisterClassExW(&class);
        // A hidden top-level window (never shown): message-only windows do
        // not receive TaskbarCreated.
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("VeyronTray"), w!("Veyron tray"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(module.into()), None)
        else {
            ACTIVE.store(false, Ordering::Relaxed);
            return;
        };
        TRAY.store(hwnd.0 as isize, Ordering::Relaxed);
        notify(NIM_ADD, hwnd);
        SetTimer(Some(hwnd), 1, 2000, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
    });
}
