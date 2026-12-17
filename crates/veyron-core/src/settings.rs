//! Preferences, kept as `key=value` lines in `%LOCALAPPDATA%\Veyron\
//! settings.ini`. Reading never fails: a missing, locked or damaged file
//! gives the defaults, and unknown or bad lines are skipped. Saving writes a
//! temporary file and renames it over the old one, so a crash mid-write
//! cannot leave a half-written file.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Sampling interval in milliseconds (500, 1000, 2000 or 5000).
    pub refresh_ms: u64,
    /// Record readings and busiest processes for the History page.
    pub history: bool,
    pub history_days: u32,
    /// Show the CPU icon in the notification area.
    pub tray: bool,
    /// Closing the window keeps Veyron in the notification area.
    pub close_to_tray: bool,
    /// Hand one-time start-up memory back to Windows.
    pub trim_memory: bool,
    /// Processes page: details panel shown, and the view (0 by app, 1 tree, 2 list).
    pub details: bool,
    pub process_view: u8,
    /// Desktop monitor: shown, saved position (physical pixels; None = top
    /// right of the primary work area), kept on top, position locked.
    pub desktop_monitor: bool,
    pub desktop_pos: Option<(i32, i32)>,
    pub desktop_topmost: bool,
    pub desktop_locked: bool,
    /// Taskbar monitor: shown next to the notification area.
    pub taskbar_monitor: bool,
    /// Readings each monitor shows, as bits: 1 CPU, 2 memory, 4 GPU, 8 disk,
    /// 16 network, 32 CPU temperature.
    pub desktop_items: u8,
    pub taskbar_items: u8,
    /// Start as administrator without a prompt (a scheduled task, see admin).
    pub admin_start: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { refresh_ms: 1000, history: true, history_days: 30, tray: false, close_to_tray: false, trim_memory: true, details: true,
            process_view: 0,
            desktop_monitor: false,
            desktop_pos: None,
            desktop_topmost: true,
            desktop_locked: false,
            taskbar_monitor: false,
            desktop_items: 63,
            taskbar_items: 1 | 2 | 16,
            admin_start: false,
        }
    }
}

pub const REFRESH_CHOICES: [u64; 4] = [500, 1000, 2000, 5000];
pub const HISTORY_CHOICES: [u32; 4] = [1, 7, 30, 90];

/// `%LOCALAPPDATA%\Veyron`, Veyron's folder for settings and history. When
/// the variable is missing (a copy started by Task Scheduler may get a thin
/// environment), Windows is asked for the same folder directly.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("LOCALAPPDATA").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d).join("Veyron"));
    }
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        s.ok().map(|d| PathBuf::from(d).join("Veyron"))
    }
}

fn file() -> Option<PathBuf> {
    data_dir().map(|d| d.join("settings.ini"))
}

impl Settings {
    pub fn load() -> Self {
        let mut s = Self::default();
        let Some(text) = file().and_then(|f| std::fs::read_to_string(f).ok()) else { return s };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let flag = matches!(v, "1" | "true");
            match k {
                "refresh_ms" => {
                    if let Ok(n) = v.parse::<u64>()
                        && REFRESH_CHOICES.contains(&n)
                    {
                        s.refresh_ms = n;
                    }
                }
                "history" => s.history = flag,
                "history_days" => {
                    if let Ok(n) = v.parse::<u32>()
                        && (1..=365).contains(&n)
                    {
                        s.history_days = n;
                    }
                }
                "tray" => s.tray = flag,
                "close_to_tray" => s.close_to_tray = flag,
                "trim_memory" => s.trim_memory = flag,
                "details" => s.details = flag,
                "process_view" => s.process_view = v.parse::<u8>().ok().filter(|n| *n <= 2).unwrap_or(0),
                "desktop_monitor" => s.desktop_monitor = flag,
                "desktop_pos" => {
                    s.desktop_pos = v.split_once(',').and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)));
                }
                "desktop_topmost" => s.desktop_topmost = flag,
                "desktop_locked" => s.desktop_locked = flag,
                "taskbar_monitor" => s.taskbar_monitor = flag,
                "desktop_items" => s.desktop_items = v.parse::<u8>().map(|n| n & 63).unwrap_or(s.desktop_items),
                "taskbar_items" => s.taskbar_items = v.parse::<u8>().map(|n| n & 63).unwrap_or(s.taskbar_items),
                "admin_start" => s.admin_start = flag,
                _ => {}
            }
        }
        s
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = file().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = format!(
            "# Veyron settings\nrefresh_ms={}\nhistory={}\nhistory_days={}\ntray={}\nclose_to_tray={}\ntrim_memory={}\ndetails={}\nprocess_view={}\ndesktop_monitor={}\ndesktop_pos={}\ndesktop_topmost={}\ndesktop_locked={}\ntaskbar_monitor={}\ndesktop_items={}\ntaskbar_items={}\nadmin_start={}\n",
            self.refresh_ms,
            self.history as u8,
            self.history_days,
            self.tray as u8,
            self.close_to_tray as u8,
            self.trim_memory as u8,
            self.details as u8,
            self.process_view,
            self.desktop_monitor as u8,
            self.desktop_pos.map(|(x, y)| format!("{x},{y}")).unwrap_or_default(),
            self.desktop_topmost as u8,
            self.desktop_locked as u8,
            self.taskbar_monitor as u8,
            self.desktop_items,
            self.taskbar_items,
            self.admin_start as u8
        );
        let tmp = path.with_extension("ini.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }
}

const RUN_KEY: windows::core::PCWSTR = windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_NAME: windows::core::PCWSTR = windows::core::w!("Veyron");

/// Whether Veyron starts at sign-in (an HKCU Run value, as Argus uses;
/// it then starts hidden in the notification area).
pub fn starts_with_windows() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, None) };
    r == windows::Win32::Foundation::ERROR_SUCCESS
}

pub fn set_starts_with_windows(on: bool) -> Result<(), String> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
    let r = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd: Vec<u16> = format!("\"{}\" --hidden", exe.display()).encode_utf16().chain([0]).collect();
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, REG_SZ.0, Some(cmd.as_ptr().cast()), (cmd.len() * 2) as u32) }
    } else {
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME) } {
            ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            e => e,
        }
    };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(windows::core::Error::from(r).message()) }
}
