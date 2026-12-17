//! Desktop and taskbar monitors: small always-visible readouts that live
//! outside the main window, so they stay live while Veyron is hidden in the
//! notification area.
//!
//! Each monitor is a per-pixel-alpha layered window on its own thread,
//! drawn with GDI into a 32-bit DIB and composited here: GDI draws the
//! text's coverage (white on black), which is blended in the wanted colour,
//! so text is smooth on any background. They read the sampler's latest
//! readings, never the UI's frame, and cost nothing when off.
//!
//! - Desktop monitor (Argus's list style): CPU, memory and GPU bars, disk
//!   and network rates. Top right of the primary work area until dragged;
//!   clicks never take focus; double-click opens Veyron; right-click menu.
//! - Taskbar monitor: CPU, memory and network next to the notification
//!   area on the primary taskbar, in the free space after the last taskbar
//!   button (found with UI Automation, so buttons are never covered). It
//!   drops items that do not fit, hides when the taskbar is auto-hidden or
//!   a full-screen app runs, and follows the taskbar's light or dark colour.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};

use veyron_core::{FrameSlot, Readings};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, FW_NORMAL, FW_SEMIBOLD, GdiFlush, GetMonitorInfoW,
    GetTextExtentPoint32W, HBITMAP, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_DBLCLKS, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowExW,
    FindWindowW, GetCursorPos, GetMessageW, GetWindowRect, HTCAPTION, HTCLIENT, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IsWindowVisible,
    LoadCursorW, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
    WM_EXITSIZEMOVE, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCRBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::widgets::fmt_rate;

static SLOT: OnceLock<Arc<FrameSlot>> = OnceLock::new();
/// Window of each monitor (0 = off, -1 = starting).
static DESK: AtomicIsize = AtomicIsize::new(0);
static TASK: AtomicIsize = AtomicIsize::new(0);
/// What the monitors' own menus and dragging changed, for the UI to save.
static DESK_ON: AtomicBool = AtomicBool::new(false);
static TASK_ON: AtomicBool = AtomicBool::new(false);
static TOPMOST: AtomicBool = AtomicBool::new(true);
static LOCKED: AtomicBool = AtomicBool::new(false);
static POS_SET: AtomicBool = AtomicBool::new(false);
static POS_X: AtomicI32 = AtomicI32::new(0);
static POS_Y: AtomicI32 = AtomicI32::new(0);
static CHANGED: AtomicBool = AtomicBool::new(false);
/// Which readings each monitor shows (ITEM_* bits).
static DESK_ITEMS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static TASK_ITEMS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

const REDRAW: u32 = WM_APP + 7;
const CMD_OPEN: usize = 1;
const CMD_TOPMOST: usize = 2;
const CMD_LOCK: usize = 3;
const CMD_CLOSE: usize = 4;

pub fn init(slot: Arc<FrameSlot>) {
    let _ = SLOT.set(slot);
}

/// Starts or stops the monitors to match the settings.
pub fn apply(s: &veyron_core::settings::Settings) {
    TOPMOST.store(s.desktop_topmost, Ordering::Relaxed);
    DESK_ITEMS.store(s.desktop_items, Ordering::Relaxed);
    TASK_ITEMS.store(s.taskbar_items, Ordering::Relaxed);
    for a in [&DESK, &TASK] {
        if let Some(h) = hwnd_of(a) {
            unsafe {
                let _ = PostMessageW(Some(h), REDRAW, WPARAM(0), LPARAM(0));
            }
        }
    }
    LOCKED.store(s.desktop_locked, Ordering::Relaxed);
    if let Some((x, y)) = s.desktop_pos {
        POS_X.store(x, Ordering::Relaxed);
        POS_Y.store(y, Ordering::Relaxed);
        POS_SET.store(true, Ordering::Relaxed);
    } else {
        POS_SET.store(false, Ordering::Relaxed);
    }
    DESK_ON.store(s.desktop_monitor, Ordering::Relaxed);
    TASK_ON.store(s.taskbar_monitor, Ordering::Relaxed);
    switch(&DESK, s.desktop_monitor, desktop_thread);
    switch(&TASK, s.taskbar_monitor, taskbar_thread);
    if let Some(h) = hwnd_of(&DESK) {
        unsafe {
            let _ = SetWindowPos(h, Some(if s.desktop_topmost { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    veyron_core::MONITORS.store(s.desktop_monitor || s.taskbar_monitor, Ordering::Relaxed);
}

/// Copies what the monitors changed (menu choices, a drag) into the
/// settings; true when something changed and should be saved.
pub fn sync(s: &mut veyron_core::settings::Settings) -> bool {
    if !CHANGED.swap(false, Ordering::Relaxed) {
        return false;
    }
    s.desktop_monitor = DESK_ON.load(Ordering::Relaxed);
    s.taskbar_monitor = TASK_ON.load(Ordering::Relaxed);
    s.desktop_topmost = TOPMOST.load(Ordering::Relaxed);
    s.desktop_locked = LOCKED.load(Ordering::Relaxed);
    if POS_SET.load(Ordering::Relaxed) {
        s.desktop_pos = Some((POS_X.load(Ordering::Relaxed), POS_Y.load(Ordering::Relaxed)));
    }
    veyron_core::MONITORS.store(s.desktop_monitor || s.taskbar_monitor, Ordering::Relaxed);
    true
}

fn hwnd_of(a: &AtomicIsize) -> Option<HWND> {
    let h = a.load(Ordering::Relaxed);
    (h > 0).then_some(HWND(h as *mut _))
}

fn switch(a: &'static AtomicIsize, on: bool, run: fn(&'static AtomicIsize)) {
    if on {
        if a.compare_exchange(0, -1, Ordering::AcqRel, Ordering::Relaxed).is_ok()
            && std::thread::Builder::new().name("veyron-monitor".into()).spawn(move || run(a)).is_err()
        {
            a.store(0, Ordering::Relaxed);
        }
    } else if let Some(h) = hwnd_of(a) {
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn interval_ms() -> u32 {
    veyron_core::INTERVAL_MS.load(Ordering::Relaxed).clamp(500, 5000) as u32
}

fn readings() -> Readings {
    SLOT.get().map(|s| s.readings()).unwrap_or_default()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Full-screen game, video or presentation in front: the monitors step
/// aside. Windows' "busy" state is not used: wallpaper apps (Lively,
/// Wallpaper Engine) keep it set all the time. Instead: Direct3D exclusive
/// full screen or presentation mode, or a foreground window (not the
/// desktop, the taskbar or Veyron) that covers its whole monitor.
fn full_screen() -> bool {
    use windows::Win32::UI::Shell::{QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId};
    if matches!(unsafe { SHQueryUserNotificationState() }, Ok(s) if s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE) {
        return true;
    }
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, &mut buf).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return false;
        }
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowRect(fg, &mut r).is_err() || !GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return false;
        }
        // A maximised window with a title bar is not full screen, even with
        // an auto-hidden taskbar.
        use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongW, WS_CAPTION};
        if (GetWindowLongW(fg, GWL_STYLE) as u32) & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

// ---------------------------------------------------------------- canvas

/// A premultiplied BGRA image backed by a DIB section that GDI can draw on.
struct Canvas {
    w: i32,
    h: i32,
    px: Vec<[f32; 4]>,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
}

impl Canvas {
    fn new(w: i32, h: i32) -> Option<Self> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            Some(Self { w, h, px: vec![[0.0; 4]; (w * h) as usize], dc, bmp, old, bits: bits.cast() })
        }
    }

    /// The DIB's pixels. The slice is not tied to `self`, so `px` can be
    /// used alongside; the DIB lives as long as the canvas.
    fn bits<'a>(&self) -> &'a mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    /// Fills with a colour (straight RGBA, 0-255).
    fn clear(&mut self, rgba: [u8; 4]) {
        let a = rgba[3] as f32 / 255.0;
        let p = [rgba[0] as f32 / 255.0 * a, rgba[1] as f32 / 255.0 * a, rgba[2] as f32 / 255.0 * a, a];
        self.px.fill(p);
    }

    fn blend(&mut self, i: usize, rgb: [u8; 3], a: f32) {
        if a <= 0.0 {
            return;
        }
        let d = &mut self.px[i];
        let k = 1.0 - a;
        d[0] = rgb[0] as f32 / 255.0 * a + d[0] * k;
        d[1] = rgb[1] as f32 / 255.0 * a + d[1] * k;
        d[2] = rgb[2] as f32 / 255.0 * a + d[2] * k;
        d[3] = a + d[3] * k;
    }

    /// Anti-aliased rounded rectangle.
    fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4]) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = r.min(w / 2.0).min(h / 2.0);
        let (x0, y0) = ((x.floor() as i32).max(0), (y.floor() as i32).max(0));
        let (x1, y1) = (((x + w).ceil() as i32).min(self.w), ((y + h).ceil() as i32).min(self.h));
        let (cx, cy, hx, hy) = (x + w / 2.0, y + h / 2.0, w / 2.0 - r, h / 2.0 - r);
        let alpha = rgba[3] as f32 / 255.0;
        for py in y0..y1 {
            for px in x0..x1 {
                // Signed distance from the pixel centre to the shape.
                let dx = ((px as f32 + 0.5 - cx).abs() - hx).max(0.0);
                let dy = ((py as f32 + 0.5 - cy).abs() - hy).max(0.0);
                let dist = (dx * dx + dy * dy).sqrt() - r;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend((py * self.w + px) as usize, [rgba[0], rgba[1], rgba[2]], cov * alpha);
                }
            }
        }
    }

    fn measure(&self, font: HFONT, s: &str) -> (i32, i32) {
        let t = wide(s);
        let mut size = SIZE::default();
        unsafe {
            SelectObject(self.dc, font.into());
            let _ = GetTextExtentPoint32W(self.dc, &t, &mut size);
        }
        (size.cx, size.cy)
    }

    /// Text with its top-left (or top-right when `right`) at x, y.
    fn text(&mut self, x: i32, y: i32, s: &str, font: HFONT, rgb: [u8; 3], alpha: f32, right: bool) -> i32 {
        let (tw, th) = self.measure(font, s);
        let x = if right { x - tw } else { x };
        let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + tw + 2).min(self.w), (y + th).min(self.h));
        if x1 <= x0 || y1 <= y0 {
            return tw;
        }
        let w = self.w;
        let bits = self.bits();
        for py in y0..y1 {
            bits[(py * w + x0) as usize..(py * w + x1) as usize].fill(0);
        }
        unsafe {
            let _ = TextOutW(self.dc, x, y, &wide(s));
            let _ = GdiFlush();
        }
        for py in y0..y1 {
            for px in x0..x1 {
                let i = (py * w + px) as usize;
                let v = bits[i];
                // Grayscale anti-aliasing: the channels are equal; take the max.
                let cov = ((v & 0xFF).max((v >> 8) & 0xFF).max((v >> 16) & 0xFF)) as f32 / 255.0;
                self.blend(i, rgb, cov * alpha);
            }
        }
        tw
    }

    /// Shows the image in a layered window; `pos` moves it, `None` keeps
    /// where it is (so a drag in progress is not undone).
    fn present(&mut self, hwnd: HWND, pos: Option<POINT>) {
        let bits = self.bits();
        for (i, p) in self.px.iter().enumerate() {
            let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            bits[i] = (c(p[3]) << 24) | (c(p[0]) << 16) | (c(p[1]) << 8) | c(p[2]);
        }
        let size = SIZE { cx: self.w, cy: self.h };
        let src = POINT::default();
        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
        unsafe {
            let _ = UpdateLayeredWindow(hwnd, None, pos.as_ref().map(|p| p as *const _), Some(&size), Some(self.dc), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            // Deselect our font too: a font still selected into a DC cannot
            // be deleted, so a Font dropped after this Canvas would leak.
            SelectObject(self.dc, windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::SYSTEM_FONT));
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Font(HFONT);
impl Font {
    fn new(px: i32, bold: bool) -> Self {
        let weight = if bold { FW_SEMIBOLD.0 } else { FW_NORMAL.0 } as i32;
        Self(unsafe { CreateFontW(-px, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI")) })
    }
}
impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

/// Fonts and the scale they were made for.
struct Fonts {
    dpi: u32,
    label: Font,
    value: Font,
}

impl Fonts {
    fn for_dpi(dpi: u32, label: f32, value: f32, bold_value: bool) -> Self {
        let s = dpi as f32 / 96.0;
        Self { dpi, label: Font::new((label * s).round() as i32, false), value: Font::new((value * s).round() as i32, bold_value) }
    }
}

// Colours (Veyron's theme).
const INK: [u8; 3] = [0xf1, 0xf2, 0xf6];
const INK2: [u8; 3] = [0xa9, 0xad, 0xbb];
const CPU: [u8; 3] = [0x46, 0xcf, 0xf4];
const MEM: [u8; 3] = [0x9b, 0x8c, 0xff];
const GPU: [u8; 3] = [0xff, 0x7a, 0xa8];
const AMBER: [u8; 3] = [0xf4, 0xb4, 0x46];
const RED: [u8; 3] = [0xff, 0x6a, 0x5c];
/// Temperature bars: a warm orange, distinct from the disk amber.
const AMBER_SOFT: [u8; 3] = [0xff, 0x9a, 0x5c];

/// Bar colour: the device's own, amber from 80 %, red from 95 % (Argus's
/// high and critical thresholds).
fn level(color: [u8; 3], pct: f32) -> [u8; 3] {
    if pct >= 95.0 {
        RED
    } else if pct >= 80.0 {
        AMBER
    } else {
        color
    }
}

fn mem_pct(r: &Readings) -> f32 {
    if r.mem_total == 0 { 0.0 } else { r.mem_used as f32 / r.mem_total as f32 * 100.0 }
}

// ---------------------------------------------------------------- windows

fn register(class: PCWSTR, proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) -> bool {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return false };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        // Fails harmlessly when the class exists from an earlier start.
        RegisterClassExW(&wc);
        true
    }
}

fn run_loop() {
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn popup_menu(hwnd: HWND, items: &[(usize, &str, Option<bool>)]) -> usize {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for (id, text, check) in items {
            if *id == 0 {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
                continue;
            }
            let t: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let flags = MF_STRING | if check == &Some(true) { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(m, flags, *id, PCWSTR(t.as_ptr()));
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Without this the menu does not close when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None).0 as usize;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        cmd
    }
}

/// Runs a window procedure body, turning a panic into the default handling.
fn guarded(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, f: impl FnOnce() -> Option<LRESULT>) -> LRESULT {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Some(v)) => v,
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn work_area_near(pt: POINT, primary: bool) -> RECT {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let m = MonitorFromPoint(pt, if primary { MONITOR_DEFAULTTOPRIMARY } else { MONITOR_DEFAULTTONEAREST });
        let _ = GetMonitorInfoW(m, &mut mi);
    }
    mi.rcWork
}

// ---------------------------------------------------------------- desktop

thread_local! {
    static DESK_STATE: std::cell::RefCell<Option<(Canvas, Fonts)>> = const { std::cell::RefCell::new(None) };
}

fn desktop_thread(slot: &'static AtomicIsize) {
    let class = w!("VeyronDesktopMonitor");
    if !register(class, desktop_proc) {
        slot.store(0, Ordering::Relaxed);
        return;
    }
    let mut ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    if TOPMOST.load(Ordering::Relaxed) {
        ex |= WS_EX_TOPMOST;
    }
    let module = unsafe { GetModuleHandleW(None) }.ok();
    let Ok(hwnd) = (unsafe { CreateWindowExW(ex, class, w!("Veyron desktop monitor"), WS_POPUP, 0, 0, 1, 1, None, None, module.map(Into::into), None) }) else {
        slot.store(0, Ordering::Relaxed);
        return;
    };
    slot.store(hwnd.0 as isize, Ordering::Relaxed);
    desktop_draw(hwnd, true);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), 1, interval_ms(), None);
    }
    run_loop();
    DESK_STATE.with(|s| *s.borrow_mut() = None);
    slot.store(0, Ordering::Relaxed);
}

fn desktop_draw(hwnd: HWND, place: bool) {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let s = dpi as f32 / 96.0;
    let px = |v: f32| (v * s).round() as i32;
    let r = readings();
    let (w, row, pad) = (px(236.0), px(26.0), px(12.0));
    let lines = desktop_lines(&r, DESK_ITEMS.load(Ordering::Relaxed));
    let h = pad * 2 + row * lines.len().max(1) as i32;
    DESK_STATE.with(|st| {
        let mut st = st.borrow_mut();
        let rebuild = st.as_ref().is_none_or(|(c, f)| c.w != w || c.h != h || f.dpi != dpi);
        if rebuild {
            let Some(c) = Canvas::new(w, h) else { return };
            *st = Some((c, Fonts::for_dpi(dpi, 12.5, 12.5, true)));
        }
        let Some((c, f)) = st.as_mut() else { return };
        c.clear([0, 0, 0, 0]);
        let (wf, hf) = (w as f32, h as f32);
        c.rrect(0.0, 0.0, wf, hf, 8.0 * s, [0x3a, 0x3a, 0x3a, 255]);
        c.rrect(1.0, 1.0, wf - 2.0, hf - 2.0, 7.0 * s, [0x20, 0x20, 0x20, 255]);
        let label_w = px(66.0);
        let value_w = px(44.0);
        let bar_x = pad + label_w;
        let bar_w = w - pad * 2 - label_w - value_w - px(8.0);
        let (_, th) = c.measure(f.label.0, "Ag");
        for (i, line) in lines.iter().enumerate() {
            let y = pad + row * i as i32;
            let ty = y + (row - th) / 2;
            c.text(pad, ty, line.name, f.label.0, INK2, 1.0, false);
            if let Some((pct, color)) = line.bar {
                let by = (y + row / 2) as f32 - 3.0 * s;
                c.rrect(bar_x as f32, by, bar_w as f32, 6.0 * s, 3.0 * s, [255, 255, 255, 26]);
                let fill = (bar_w as f32 * pct.clamp(0.0, 100.0) / 100.0).max(if pct > 0.0 { 6.0 * s } else { 0.0 });
                let col = level(color, pct);
                c.rrect(bar_x as f32, by, fill, 6.0 * s, 3.0 * s, [col[0], col[1], col[2], 255]);
            }
            c.text(w - pad, ty, &line.value, f.value.0, INK, 1.0, true);
        }
        let pos = place.then(|| desktop_position(w, h));
        c.present(hwnd, pos);
    });
}

/// Readings a monitor can show: bits of `Settings::desktop_items` and
/// `taskbar_items`.
pub const ITEM_CPU: u8 = 1;
pub const ITEM_MEM: u8 = 2;
pub const ITEM_GPU: u8 = 4;
pub const ITEM_DISK: u8 = 8;
pub const ITEM_NET: u8 = 16;
pub const ITEM_TEMP: u8 = 32;
pub const ITEMS: [(u8, &str); 6] = [(ITEM_CPU, "CPU"), (ITEM_TEMP, "CPU temperature"), (ITEM_MEM, "Memory"), (ITEM_GPU, "GPU"), (ITEM_DISK, "Disk"), (ITEM_NET, "Network")];

struct Line {
    name: &'static str,
    /// Percent and colour, for a bar.
    bar: Option<(f32, [u8; 3])>,
    value: String,
}

/// The desktop monitor's rows, in a fixed order. Temperature shows a bar
/// over 0-100 °C (amber from 80, red from 95, as the other bars), or a
/// dash with no driver reading.
fn desktop_lines(r: &Readings, items: u8) -> Vec<Line> {
    let mut v = Vec::new();
    if items & ITEM_CPU != 0 {
        v.push(Line { name: "CPU", bar: Some((r.cpu, CPU)), value: format!("{:.0}%", r.cpu) });
    }
    if items & ITEM_TEMP != 0 {
        v.push(match r.cpu_temp {
            Some(t) => Line { name: "CPU temp", bar: Some((t, AMBER_SOFT)), value: format!("{t:.0} °C") },
            None => Line { name: "CPU temp", bar: None, value: "—".into() },
        });
    }
    if items & ITEM_MEM != 0 {
        let m = mem_pct(r);
        v.push(Line { name: "Memory", bar: Some((m, MEM)), value: format!("{m:.0}%") });
    }
    if items & ITEM_GPU != 0 {
        v.push(Line { name: "GPU", bar: Some((r.gpu, GPU)), value: format!("{:.0}%", r.gpu) });
    }
    if items & ITEM_DISK != 0 {
        v.push(Line { name: "Disk", bar: None, value: format!("R {}   W {}", fmt_rate(r.disk_r), fmt_rate(r.disk_w)) });
    }
    if items & ITEM_NET != 0 {
        v.push(Line { name: "Network", bar: None, value: format!("↓ {}   ↑ {}", fmt_rate(r.net_rx), fmt_rate(r.net_tx)) });
    }
    v
}

/// The saved position, kept inside the work area of the monitor it is on
/// (or the nearest one if that monitor is gone); top right of the primary
/// work area the first time.
fn desktop_position(w: i32, h: i32) -> POINT {
    let pt = if POS_SET.load(Ordering::Relaxed) {
        POINT { x: POS_X.load(Ordering::Relaxed), y: POS_Y.load(Ordering::Relaxed) }
    } else {
        let wa = work_area_near(POINT::default(), true);
        POINT { x: wa.right - w - 16, y: wa.top + 16 }
    };
    let wa = work_area_near(POINT { x: pt.x + w / 2, y: pt.y + h / 2 }, false);
    POINT { x: pt.x.clamp(wa.left, (wa.right - w).max(wa.left)), y: pt.y.clamp(wa.top, (wa.bottom - h).max(wa.top)) }
}

fn desktop_menu(hwnd: HWND) {
    let top = TOPMOST.load(Ordering::Relaxed);
    let lock = LOCKED.load(Ordering::Relaxed);
    let cmd = popup_menu(
        hwnd,
        &[(CMD_OPEN, "Open Veyron", None), (0, "", None), (CMD_TOPMOST, "Keep on top", Some(top)), (CMD_LOCK, "Lock position", Some(lock)), (0, "", None), (CMD_CLOSE, "Close desktop monitor", None)],
    );
    match cmd {
        CMD_OPEN => crate::tray::show_main(),
        CMD_TOPMOST => {
            TOPMOST.store(!top, Ordering::Relaxed);
            unsafe {
                let _ = SetWindowPos(hwnd, Some(if !top { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            CHANGED.store(true, Ordering::Relaxed);
        }
        CMD_LOCK => {
            LOCKED.store(!lock, Ordering::Relaxed);
            CHANGED.store(true, Ordering::Relaxed);
        }
        CMD_CLOSE => {
            DESK_ON.store(false, Ordering::Relaxed);
            CHANGED.store(true, Ordering::Relaxed);
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        _ => return,
    }
    wake_ui();
}

fn wake_ui() {
    crate::tray::repaint();
}

unsafe extern "system" fn desktop_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(hwnd, msg, wp, lp, || match msg {
        WM_TIMER | REDRAW => {
            let hide = TOPMOST.load(Ordering::Relaxed) && full_screen();
            let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
            if hide && visible {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            } else if !hide {
                if !visible {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                }
                desktop_draw(hwnd, false);
            }
            Some(LRESULT(0))
        }
        // Drag from anywhere unless locked; clicks never take focus.
        WM_NCHITTEST => Some(LRESULT(if LOCKED.load(Ordering::Relaxed) { HTCLIENT } else { HTCAPTION } as isize)),
        WM_NCLBUTTONDBLCLK | WM_LBUTTONDBLCLK => {
            crate::tray::show_main();
            Some(LRESULT(0))
        }
        WM_NCRBUTTONUP | WM_RBUTTONUP => {
            desktop_menu(hwnd);
            Some(LRESULT(0))
        }
        WM_CONTEXTMENU => Some(LRESULT(0)),
        WM_EXITSIZEMOVE => {
            let mut r = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() {
                // Keep it inside the work area of the monitor it was dropped on.
                POS_X.store(r.left, Ordering::Relaxed);
                POS_Y.store(r.top, Ordering::Relaxed);
                POS_SET.store(true, Ordering::Relaxed);
                desktop_draw(hwnd, true);
                let p = desktop_position(r.right - r.left, r.bottom - r.top);
                POS_X.store(p.x, Ordering::Relaxed);
                POS_Y.store(p.y, Ordering::Relaxed);
                CHANGED.store(true, Ordering::Relaxed);
                wake_ui();
            }
            Some(LRESULT(0))
        }
        // Display or scale changes: lay out again for the new monitor.
        0x02E0 /* WM_DPICHANGED */ | 0x007E /* WM_DISPLAYCHANGE */ => {
            desktop_draw(hwnd, true);
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            Some(LRESULT(0))
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            Some(LRESULT(0))
        }
        _ => None,
    })
}

// ---------------------------------------------------------------- taskbar

thread_local! {
    static TASK_STATE: std::cell::RefCell<TaskState> = std::cell::RefCell::new(TaskState::default());
}

#[derive(Default)]
struct TaskState {
    canvas: Option<(Canvas, Fonts)>,
    uia: Option<windows::Win32::UI::Accessibility::IUIAutomation>,
    /// Right edge of the last taskbar button (physical), and when read.
    buttons_right: Option<(i32, std::time::Instant)>,
    hook: Option<windows::Win32::UI::Accessibility::HWINEVENTHOOK>,
}

fn taskbar_thread(slot: &'static AtomicIsize) {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::WindowsAndMessaging::{EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT};
    let class = w!("VeyronTaskbarMonitor");
    if !register(class, taskbar_proc) {
        slot.store(0, Ordering::Relaxed);
        return;
    }
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let module = unsafe { GetModuleHandleW(None) }.ok();
    let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
    let Ok(hwnd) = (unsafe { CreateWindowExW(ex, class, w!("Veyron taskbar monitor"), WS_POPUP, 0, 0, 1, 1, None, None, module.map(Into::into), None) }) else {
        slot.store(0, Ordering::Relaxed);
        if com {
            unsafe { CoUninitialize() };
        }
        return;
    };
    slot.store(hwnd.0 as isize, Ordering::Relaxed);
    // Clicking the taskbar raises it over other topmost windows: when the
    // foreground changes, come back on top at once.
    let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(foreground_changed), 0, 0, WINEVENT_OUTOFCONTEXT) };
    TASK_STATE.with(|s| s.borrow_mut().hook = (!hook.is_invalid()).then_some(hook));
    taskbar_draw(hwnd);
    unsafe {
        SetTimer(Some(hwnd), 1, interval_ms().min(1000), None);
    }
    run_loop();
    TASK_STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(h) = s.hook.take() {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
        *s = TaskState::default();
    });
    if com {
        unsafe { CoUninitialize() };
    }
    slot.store(0, Ordering::Relaxed);
}

unsafe extern "system" fn foreground_changed(
    _: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if let Some(h) = hwnd_of(&TASK) {
        unsafe {
            let _ = PostMessageW(Some(h), REDRAW, WPARAM(0), LPARAM(0));
        }
    }
}

fn light_taskbar() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut v = 0u32;
    let mut n = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut v as *mut u32).cast()),
            Some(&mut n),
        )
    };
    r.is_ok() && v == 1
}

/// Right edge of the last button before the notification area (Start,
/// Search, Widgets, pinned and running apps), from UI Automation.
fn buttons_right(st: &mut TaskState, taskbar: HWND, tray_left: i32) -> Option<i32> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants};
    if let Some((x, at)) = st.buttons_right
        && at.elapsed() < std::time::Duration::from_secs(2)
    {
        return Some(x);
    }
    if st.uia.is_none() {
        st.uia = unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok();
    }
    let uia = st.uia.as_ref()?;
    let right = unsafe {
        let root = uia.ElementFromHandle(taskbar).ok()?;
        let all = root.FindAll(TreeScope_Descendants, &uia.CreateTrueCondition().ok()?).ok()?;
        let mut right = None::<i32>;
        for i in 0..all.Length().unwrap_or(0) {
            let Ok(e) = all.GetElement(i) else { continue };
            let class = e.CurrentClassName().map(|b| String::from_utf16_lossy(&b)).unwrap_or_default();
            if !(class.starts_with("Taskbar.TaskListButton") || class == "ToggleButton" || class.starts_with("Taskbar.") && class.ends_with("ButtonAutomationPeer")) {
                continue;
            }
            let Ok(r) = e.CurrentBoundingRectangle() else { continue };
            if r.right > r.left && r.right <= tray_left {
                right = Some(right.map_or(r.right, |x| x.max(r.right)));
            }
        }
        right
    };
    let x = right?;
    st.buttons_right = Some((x, std::time::Instant::now()));
    Some(x)
}

fn taskbar_draw(hwnd: HWND) {
    let hide = || unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    };
    let Ok(tb) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }) else { return hide() };
    let mut tbr = RECT::default();
    let mut tray = RECT::default();
    let notify = unsafe { FindWindowExW(Some(tb), None, w!("TrayNotifyWnd"), PCWSTR::null()) };
    if unsafe { GetWindowRect(tb, &mut tbr) }.is_err() || notify.is_err() || unsafe { GetWindowRect(notify.unwrap(), &mut tray) }.is_err() {
        return hide();
    }
    // Horizontal taskbars only, fully on screen (not auto-hidden away).
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(tb, MONITOR_DEFAULTTOPRIMARY), &mut mi);
    }
    let mon = mi.rcMonitor;
    let th = tbr.bottom - tbr.top;
    if tbr.right - tbr.left <= th || th < 16 || tbr.top < mon.top || tbr.bottom > mon.bottom || full_screen() {
        return hide();
    }
    let dpi = unsafe { GetDpiForWindow(tb) }.max(96);
    let s = dpi as f32 / 96.0;
    let px = |v: f32| (v * s).round() as i32;
    let light = light_taskbar();
    let (fg, dim): ([u8; 3], f32) = if light { ([0x1a, 0x1a, 0x1a], 0.62) } else { ([0xff, 0xff, 0xff], 0.62) };
    let r = readings();
    TASK_STATE.with(|st| {
        let mut st = st.borrow_mut();
        // Without UI Automation, assume the buttons reach two thirds across
        // (Windows 11 centres them), so they are never covered.
        let fallback = tbr.left + (tbr.right - tbr.left) * 2 / 3;
        let left_limit = buttons_right(&mut st, tb, tray.left).unwrap_or(fallback) + px(12.0);
        if st.canvas.as_ref().is_none_or(|(_, f)| f.dpi != dpi) {
            let Some(c) = Canvas::new(1, 1) else { return };
            st.canvas = Some((c, Fonts::for_dpi(dpi, 11.0, 12.0, true)));
        }
        let Some((probe, f)) = st.canvas.as_ref() else { return };
        // Columns: label over value; widths fixed by the widest value so the
        // readout does not jitter as numbers change.
        let items = TASK_ITEMS.load(Ordering::Relaxed);
        let pct_w = probe.measure(f.value.0, "100%").0.max(probe.measure(f.label.0, "MEM").0);
        let rate_w = probe.measure(f.value.0, "↓ 999.9 MB/s").0;
        // (width, first line, second line, first line is a label, level %)
        let mut cols: Vec<(i32, String, String, bool, f32)> = Vec::new();
        if items & ITEM_CPU != 0 {
            cols.push((pct_w, "CPU".into(), format!("{:.0}%", r.cpu), true, r.cpu));
        }
        if items & ITEM_TEMP != 0 {
            let v = r.cpu_temp.map_or("—".into(), |t| format!("{t:.0}°C"));
            cols.push((pct_w.max(probe.measure(f.value.0, "100°C").0), "TEMP".into(), v, true, r.cpu_temp.unwrap_or(0.0)));
        }
        if items & ITEM_MEM != 0 {
            cols.push((pct_w, "MEM".into(), format!("{:.0}%", mem_pct(&r)), true, mem_pct(&r)));
        }
        if items & ITEM_GPU != 0 {
            cols.push((pct_w, "GPU".into(), format!("{:.0}%", r.gpu), true, r.gpu));
        }
        if items & ITEM_DISK != 0 {
            cols.push((rate_w, format!("R {}", fmt_rate(r.disk_r)), format!("W {}", fmt_rate(r.disk_w)), false, 0.0));
        }
        if items & ITEM_NET != 0 {
            cols.push((rate_w, format!("↑ {}", fmt_rate(r.net_tx)), format!("↓ {}", fmt_rate(r.net_rx)), false, 0.0));
        }
        let gap = px(12.0);
        let room = (tray.left - px(6.0)) - left_limit;
        let mut n = 0;
        let mut width = 0;
        for (cw, ..) in &cols {
            let next = if n == 0 { *cw } else { width + gap + cw };
            if next > room {
                break;
            }
            width = next;
            n += 1;
        }
        if n == 0 {
            return hide();
        }
        let w = width + px(4.0);
        let h = th;
        if st.canvas.as_ref().is_none_or(|(c, _)| c.w != w || c.h != h) {
            let fonts = st.canvas.take().map(|(_, f)| f).unwrap_or_else(|| Fonts::for_dpi(dpi, 11.0, 12.0, true));
            let Some(c) = Canvas::new(w, h) else { return };
            st.canvas = Some((c, fonts));
        }
        let Some((c, f)) = st.canvas.as_mut() else { return };
        // Alpha 1/255 everywhere: invisible, but the whole area takes clicks.
        c.clear([0, 0, 0, 1]);
        let (_, lh) = c.measure(f.label.0, "Ag");
        let (_, vh) = c.measure(f.value.0, "Ag");
        let top = (h - lh - vh) / 2;
        let mut x = px(2.0);
        for (cw, first, second, is_label, pct) in cols.iter().take(n) {
            let font = if *is_label { f.label.0 } else { f.value.0 };
            c.text(x, top, first, font, fg, dim, false);
            let col = if *pct >= 80.0 { level(fg, *pct) } else { fg };
            c.text(x, top + lh, second, f.value.0, col, 1.0, false);
            x += cw + gap;
        }
        let pos = POINT { x: tray.left - px(6.0) - w, y: tbr.top };
        c.present(hwnd, Some(pos));
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    });
}

unsafe extern "system" fn taskbar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(hwnd, msg, wp, lp, || match msg {
        WM_TIMER | REDRAW => {
            taskbar_draw(hwnd);
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            crate::tray::show_main();
            Some(LRESULT(0))
        }
        WM_RBUTTONUP => {
            match popup_menu(hwnd, &[(CMD_OPEN, "Open Veyron", None), (0, "", None), (CMD_CLOSE, "Close taskbar monitor", None)]) {
                CMD_OPEN => crate::tray::show_main(),
                CMD_CLOSE => {
                    TASK_ON.store(false, Ordering::Relaxed);
                    CHANGED.store(true, Ordering::Relaxed);
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    wake_ui();
                }
                _ => {}
            }
            Some(LRESULT(0))
        }
        WM_CONTEXTMENU => Some(LRESULT(0)),
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            Some(LRESULT(0))
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            Some(LRESULT(0))
        }
        _ => None,
    })
}
