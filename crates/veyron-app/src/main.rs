#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod icons;
mod monitors;
mod theme;
mod tray;
mod widgets;

use std::sync::atomic::Ordering;

use eframe::egui;

fn main() {
    veyron_core::actions::dev_mark("main");
    // Release builds hide the console, so record why anything panicked.
    std::panic::set_hook(Box::new(|info| {
        let path = std::env::temp_dir().join("veyron-crash.log");
        let bt = std::backtrace::Backtrace::force_capture();
        let _ = std::fs::write(path, format!("{info}\n\n{bt}"));
    }));

    // The elevated helper started by "Replace Task Manager": do the one
    // change and exit, without a window.
    // Dev aid: `VEYRON_LOGO=<folder>` writes the mark as PNGs and an .ico.
    if let Some(dir) = std::env::var_os("VEYRON_LOGO") {
        let dir = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
        let mut pngs = Vec::new();
        for s in sizes {
            let mut png = Vec::new();
            let enc = image::codecs::png::PngEncoder::new(&mut png);
            let _ = image::ImageEncoder::write_image(enc, &theme::logo_rgba(s), s, s, image::ExtendedColorType::Rgba8);
            let _ = std::fs::write(dir.join(format!("logo-{s}.png")), &png);
            pngs.push((s, png));
        }
        // ICO with PNG-compressed images (Windows Vista and later).
        let mut ico = vec![0, 0, 1, 0, pngs.len() as u8, 0];
        let mut offset = 6 + 16 * pngs.len() as u32;
        for (s, png) in &pngs {
            let b = if *s >= 256 { 0 } else { *s as u8 };
            ico.extend([b, b, 0, 0, 1, 0, 32, 0]);
            ico.extend((png.len() as u32).to_le_bytes());
            ico.extend(offset.to_le_bytes());
            offset += png.len() as u32;
        }
        for (_, png) in &pngs {
            ico.extend(png);
        }
        let _ = std::fs::write(dir.join("veyron.ico"), ico);
        return;
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(arg) = args.first()
        && let Some(code) = veyron_core::taskmgr::run_elevated_arg(arg)
    {
        std::process::exit(code);
    }
    if let Some(code) = veyron_core::admin::run_helper(&args) {
        std::process::exit(code);
    }
    // High priority, as Windows Task Manager runs: when another program
    // saturates the machine, Veyron must still open and respond so it can be
    // ended (Argus #450). Veyron itself uses well under 1 % CPU.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, HIGH_PRIORITY_CLASS, SetPriorityClass};
        let _ = SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
    }

    // Started at sign-in: open in the notification area only.
    // The administrator copy started by the task reads it from the launch.
    let from_task = args.iter().any(|a| a == veyron_core::admin::ARG_FROM_TASK);
    let hidden = args.iter().any(|a| a == "--hidden") || (from_task && veyron_core::admin::take_launch_hidden());
    if from_task || args.iter().any(|a| a == "--hidden") {
        veyron_core::admin::log(&format!("start args={args:?} hidden={hidden}"));
    }
    // "Run as administrator" started this copy: let the old one exit first.
    if args.iter().any(|a| a == veyron_core::actions::ARG_RESTARTED) {
        for _ in 0..50 {
            if !veyron_core::instance::running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    let mut settings = veyron_core::settings::Settings::load();
    if hidden {
        settings.tray = true;
        veyron_core::HIDDEN.store(true, Ordering::Relaxed);
    }
    veyron_core::INTERVAL_MS.store(settings.refresh_ms, Ordering::Relaxed);
    veyron_core::MEMORY_CAP_MB.store(if settings.trim_memory { 48 } else { 0 }, Ordering::Relaxed);
    veyron_core::history::ENABLED.store(settings.history, Ordering::Relaxed);
    veyron_core::history::KEEP_DAYS.store(settings.history_days, Ordering::Relaxed);

    // A second launch (Ctrl+Shift+Esc again) brings the running window
    // forward instead of opening another copy. Dev runs skip this.
    let ui_ctx: std::sync::Arc<std::sync::OnceLock<egui::Context>> = Default::default();
    let dev = ["VEYRON_SHOT", "VEYRON_TIMING", "VEYRON_CYCLE"].iter().any(|v| std::env::var_os(v).is_some());
    // "Always run as administrator": with no copy running yet, start the
    // administrator copy through its task and step aside. If that fails,
    // open here with standard rights.
    if settings.admin_start
        && !dev
        && !from_task
        && !veyron_core::system_elevated()
        && !veyron_core::instance::running()
        && veyron_core::admin::launch(hidden)
    {
        return;
    }
    if !dev {
        if !veyron_core::instance::claim(tray::show_main) {
            return;
        }
    }

    // Start reading the system now, while the window and its graphics
    // context are still being created; the UI is woken once it exists.
    let wake_ctx = ui_ctx.clone();
    let sampler = veyron_core::spawn_sampler(move || {
        if let Some(ctx) = wake_ctx.get() {
            ctx.request_repaint();
        }
    });

    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Veyron")
            .with_icon(std::sync::Arc::new(app_icon()))
            // `VEYRON_WIDTH` (dev aid) opens the window at that width.
            .with_inner_size([std::env::var("VEYRON_WIDTH").ok().and_then(|w| w.parse().ok()).unwrap_or(1280.0), 800.0])
            .with_min_inner_size([900.0, 560.0])
            // Our own title bar, as Argus draws its own.
            .with_decorations(false)
            .with_visible(!hidden)
            .with_resizable(true)
            // Dev soak runs (VEYRON_CYCLE) stay off the taskbar, so they are not
            // closed along with it ("Close all windows").
            .with_taskbar(std::env::var_os("VEYRON_CYCLE").is_none()),
        ..Default::default()
    };
    if !hidden
        && std::env::var_os("VEYRON_WIDTH").is_none()
        && let Some((pos, size)) = first_placement()
    {
        options.viewport = options.viewport.with_position(pos).with_inner_size(size);
    }
    if hidden {
        // eframe shows the window after its first frame whatever is asked;
        // a hidden start parks it off-screen until the App hides it.
        options.viewport = options.viewport.with_position([-32000.0, -32000.0]);
    }
    let result = eframe::run_native(
        "Veyron",
        options,
        Box::new(move |cc| {
            veyron_core::actions::dev_mark("window");
            theme::apply(&cc.egui_ctx);
            let _ = ui_ctx.set(cc.egui_ctx.clone());
            tray::set_main(cc);
            tray::cloak_until_painted();
            let app = app::App::new(&cc.egui_ctx, sampler, settings);
            veyron_core::actions::dev_mark("app-ready");
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = result {
        // Typically no usable OpenGL: a virtual machine or remote session
        // without a graphics driver. Say so instead of vanishing.
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let text = format!(
            "Veyron could not open its window.\n\n{e}\n\nVeyron draws with OpenGL. On a virtual machine or a PC without a graphics driver, install the display driver, or the \"OpenCL and OpenGL Compatibility Pack\" from the Microsoft Store, and try again.\0"
        );
        let text: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            MessageBoxW(None, windows::core::PCWSTR(text.as_ptr()), windows::core::w!("Veyron"), MB_OK | MB_ICONERROR);
        }
        std::process::exit(1);
    }
}

/// The window and taskbar icon, drawn at start so no image file ships.
/// Where the window first opens: 1280 x 800 points, shrunk to fit the primary
/// monitor's work area (taskbar excluded) with a margin, and centred there.
/// Without this Windows picks a cascade spot that can push a tall window
/// past the bottom of a 125 % or 150 % scaled screen.
fn first_placement() -> Option<([f32; 2], [f32; 2])> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, LOGPIXELSY, ReleaseDC};
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
    let mut work = RECT::default();
    let dpi = unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
        let dc = GetDC(None);
        let dpi = GetDeviceCaps(Some(dc), LOGPIXELSY);
        ReleaseDC(None, dc);
        dpi
    };
    // The manifest makes Veyron DPI-aware, so the work area is in pixels.
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    let (left, top) = (work.left as f32 / scale, work.top as f32 / scale);
    let (ww, wh) = ((work.right - work.left) as f32 / scale, (work.bottom - work.top) as f32 / scale);
    if ww < 200.0 || wh < 200.0 {
        return None;
    }
    // Never below the minimum size unless the screen itself is smaller.
    let w = 1280.0f32.min(ww - 48.0).max(900.0f32.min(ww));
    let h = 800.0f32.min(wh - 48.0).max(560.0f32.min(wh));
    Some(([left + ((ww - w) / 2.0).max(0.0), top + ((wh - h) / 2.0).max(0.0)], [w, h]))
}

fn app_icon() -> egui::IconData {
    let size = 64u32;
    egui::IconData { rgba: theme::logo_rgba(size), width: size, height: size }
}
