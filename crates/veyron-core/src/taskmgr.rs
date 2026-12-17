//! Replacing Windows Task Manager, the way Process Explorer and Argus do it:
//! an Image File Execution Options `Debugger` value on `taskmgr.exe`, so
//! Windows starts Veyron whenever anything starts Task Manager (Ctrl+Shift+
//! Esc, Ctrl+Alt+Del, the taskbar menu). Nothing in Windows is modified or
//! deleted; reverting removes that one value and Task Manager is back.
//!
//! The value lives under HKLM, so changing it needs administrator rights;
//! from a standard Veyron the change runs in an elevated copy
//! (`veyron.exe --replace-task-manager` / `--restore-task-manager`) after
//! Windows' own consent prompt.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_ANY, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyW, RegOpenKeyExW, RegQueryInfoKeyW,
    RegDeleteValueW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::core::PCWSTR;

const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";

pub const ARG_REPLACE: &str = "--replace-task-manager";
pub const ARG_RESTORE: &str = "--restore-task-manager";
/// Elevated helper: opens Windows' own Task Manager while Veyron replaces it.
pub const ARG_OPEN_ORIGINAL: &str = "--open-windows-task-manager";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Windows Task Manager runs as normal.
    Original,
    /// This copy of Veyron runs instead.
    Replaced,
    /// Another copy of Veyron (moved, or a different build) is registered.
    OtherVeyron(String),
    /// Some other program (Process Explorer, ...) is registered.
    Other(String),
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// `canonicalize` gives `\\?\C:\...`, which Windows cannot start as a Task
/// Manager replacement; drive paths go back to the plain form.
fn plain_path(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

fn this_exe() -> Option<PathBuf> {
    std::env::current_exe().ok().map(|p| plain_path(std::fs::canonicalize(&p).unwrap_or(p)))
}

/// The executable named by a `Debugger` command line.
fn debugger_exe(cmd: &str) -> String {
    let cmd = cmd.trim();
    match cmd.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or("").to_string(),
        None => cmd.split(' ').next().unwrap_or("").to_string(),
    }
}

fn read_debugger() -> Option<String> {
    let key = wide(IFEO);
    let name = wide("Debugger");
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len))
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]);
    (!s.trim().is_empty()).then_some(s)
}

fn same_file(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a).to_string_lossy().eq_ignore_ascii_case(&canon(b).to_string_lossy())
}

pub fn status() -> Status {
    let Some(cmd) = read_debugger() else { return Status::Original };
    let exe = debugger_exe(&cmd);
    if this_exe().is_some_and(|me| same_file(&me, Path::new(&exe))) {
        Status::Replaced
    } else if Path::new(&exe).file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("veyron")) {
        Status::OtherVeyron(exe)
    } else {
        Status::Other(exe)
    }
}

/// `UseFilter` makes Windows match IFEO subkeys by full path and can
/// ignore our value; Argus refuses to enable in that case, and so do we.
fn has_use_filter() -> bool {
    let key = wide(IFEO);
    let name = wide("UseFilter");
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_ANY, None, None, None) };
    r == ERROR_SUCCESS
}

/// A `.reg` file that removes only our value, written beside the settings
/// so Task Manager can be restored by double-clicking it even if Veyron
/// itself can no longer run.
pub fn restore_file() -> Option<PathBuf> {
    crate::settings::data_dir().map(|d| d.join("Restore Windows Task Manager.reg"))
}

fn write_restore_file() {
    let Some(path) = restore_file() else { return };
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let text = format!("Windows Registry Editor Version 5.00\r\n\r\n; Restores Windows Task Manager after Veyron replaced it.\r\n[HKEY_LOCAL_MACHINE\\{IFEO}]\r\n\"Debugger\"=-\r\n");
    // .reg files are UTF-16 LE with a byte-order mark.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let _ = std::fs::write(path, bytes);
}

/// Writes or removes the value directly. Needs administrator rights.
fn apply(replace: bool) -> windows::core::Result<()> {
    apply_to(replace, None)
}

/// Points Task Manager at another Veyron (the administrator copy in
/// Program Files, see admin) when Veyron already replaces it. Run elevated.
pub(crate) fn repoint(exe: &Path) -> windows::core::Result<()> {
    match status() {
        Status::Replaced | Status::OtherVeyron(_) => apply_to(true, Some(exe)),
        _ => Ok(()),
    }
}

fn apply_to(replace: bool, target: Option<&Path>) -> windows::core::Result<()> {
    if replace && has_use_filter() {
        return Err(windows::core::Error::from(windows::Win32::Foundation::ERROR_NOT_SUPPORTED));
    }
    let key_path = wide(IFEO);
    let mut key = HKEY::default();
    if replace {
        unsafe {
            RegCreateKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(key_path.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None)
        }
        .ok()?;
    } else {
        match unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(key_path.as_ptr()), None, KEY_SET_VALUE | KEY_QUERY_VALUE, &mut key) } {
            // No key: Task Manager is already original.
            ERROR_FILE_NOT_FOUND => return Ok(()),
            e => e.ok()?,
        }
    }
    let name = wide("Debugger");
    let r = if replace {
        let exe = match target {
            Some(t) => t.to_path_buf(),
            None => this_exe().ok_or_else(|| windows::core::Error::from(ERROR_FILE_NOT_FOUND))?,
        };
        let value = wide(&format!("\"{}\"", exe.display()));
        let bytes = unsafe { std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), value.len() * 2) };
        unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes)) }.ok()
    } else {
        match unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) } {
            e if e == ERROR_SUCCESS || e == ERROR_FILE_NOT_FOUND => Ok(()),
            e => e.ok(),
        }
    };
    // Windows has no taskmgr.exe key until something adds one; when ours
    // was the only value, remove the empty key too so restoring leaves the
    // registry exactly as it was. A key holding anything else stays.
    let (mut subkeys, mut values) = (u32::MAX, u32::MAX);
    let empty = !replace
        && r.is_ok()
        && unsafe { RegQueryInfoKeyW(key, None, None, None, Some(&mut subkeys), None, None, Some(&mut values), None, None, None, None) } == ERROR_SUCCESS
        && subkeys == 0
        && values == 0;
    unsafe {
        let _ = RegCloseKey(key);
    }
    if empty {
        unsafe {
            let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, PCWSTR(key_path.as_ptr()));
        }
    }
    r
}

/// Restoring only removes a value that points at a Veyron, never another
/// program's registration.
fn may_restore() -> bool {
    matches!(status(), Status::Replaced | Status::OtherVeyron(_) | Status::Original)
}

/// Run from the elevated helper: performs the change and returns the exit code.
pub fn run_elevated_arg(arg: &str) -> Option<i32> {
    let r = match arg {
        ARG_REPLACE => apply(true),
        ARG_RESTORE if may_restore() => apply(false),
        ARG_RESTORE => return Some(2),
        ARG_OPEN_ORIGINAL => return Some(if launch_original().is_ok() { 0 } else { 1 }),
        _ => return None,
    };
    Some(if r.is_ok() { 0 } else { 1 })
}

/// Replaces (`true`) or restores (`false`) Task Manager, asking Windows for
/// administrator consent when Veyron is not already elevated. Blocks until
/// done; returns a line for the status bar.
pub fn set_replaced(replace: bool) -> Result<String, String> {
    if replace && has_use_filter() {
        return Err("Task Manager has a UseFilter entry (set by another tool); Veyron will not override it".into());
    }
    if !replace && !may_restore() {
        return Err("Another program has replaced Task Manager; Veyron leaves it alone".into());
    }
    if crate::system::is_elevated() {
        apply(replace).map_err(|e| e.message())?;
    } else if run_elevated(if replace { ARG_REPLACE } else { ARG_RESTORE })? != 0 {
        return Err("The change did not complete".into());
    }
    let now = status();
    match (replace, &now) {
        (true, Status::Replaced) => {
            write_restore_file();
            Ok("Veyron now opens for Ctrl+Shift+Esc and Task Manager".into())
        }
        (false, Status::Original) => Ok("Windows Task Manager is restored".into()),
        _ => Err(format!("Unexpected state afterwards: {now:?}")),
    }
}

/// Starts `veyron.exe <arg>` elevated (Windows asks for consent) and waits up
/// to a minute; returns its exit code.
pub(crate) fn run_elevated(arg: &str) -> Result<u32, String> {
    let exe = this_exe().ok_or("Cannot find Veyron's own path")?;
    let file = wide(&exe.to_string_lossy());
    let verb = wide("runas");
    let params = wide(arg);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: 0,
        ..Default::default()
    };
    // Fails (ERROR_CANCELLED) when the consent prompt is declined.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|_| "Administrator permission was not given".to_string())?;
    let mut code = 1u32;
    unsafe {
        let _ = WaitForSingleObject(info.hProcess, 60_000);
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
    }
    Ok(code)
}

/// Starts Windows' Task Manager past Veyron's replacement: Windows skips the
/// IFEO `Debugger` value for a process created under a debugger, so it is
/// created as a debuggee, its first event is acknowledged and the debugger
/// detaches at once, leaving an ordinary Task Manager. Nothing in the
/// registry changes. Must stay on one thread (debug events go to the
/// creating thread).
fn launch_original() -> windows::core::Result<()> {
    use windows::Win32::Foundation::{DBG_CONTINUE, HANDLE};
    use windows::Win32::System::Diagnostics::Debug::{
        CREATE_PROCESS_DEBUG_EVENT, ContinueDebugEvent, DEBUG_EVENT, DebugActiveProcessStop, DebugSetProcessKillOnExit, LOAD_DLL_DEBUG_EVENT,
        WaitForDebugEvent,
    };
    use windows::Win32::System::Threading::{CreateProcessW, DEBUG_ONLY_THIS_PROCESS, PROCESS_INFORMATION, STARTUPINFOW};
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let app = wide(&format!(r"{root}\System32\Taskmgr.exe"));
    let mut cmd = wide(&format!(r#""{root}\System32\Taskmgr.exe""#));
    let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(windows::core::PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            DEBUG_ONLY_THIS_PROCESS,
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        )?;
        // If anything below fails, closing Veyron must not end Task Manager.
        let _ = DebugSetProcessKillOnExit(false);
        let close = |h: HANDLE| {
            if !h.is_invalid() && !h.0.is_null() {
                let _ = CloseHandle(h);
            }
        };
        // The first event of a new debuggee is CREATE_PROCESS; a few DLL loads
        // may come first on some builds, so allow a handful.
        for _ in 0..64 {
            let mut ev = DEBUG_EVENT::default();
            if WaitForDebugEvent(&mut ev, 5000).is_err() {
                break;
            }
            let code = ev.dwDebugEventCode;
            if code == CREATE_PROCESS_DEBUG_EVENT {
                close(ev.u.CreateProcessInfo.hFile);
            } else if code == LOAD_DLL_DEBUG_EVENT {
                close(ev.u.LoadDll.hFile);
            }
            let _ = ContinueDebugEvent(ev.dwProcessId, ev.dwThreadId, DBG_CONTINUE);
            if code == CREATE_PROCESS_DEBUG_EVENT {
                break;
            }
        }
        let stop = DebugActiveProcessStop(pi.dwProcessId);
        close(pi.hThread);
        close(pi.hProcess);
        stop
    }
}

/// Opens Windows' own Task Manager, also while Veyron replaces it. An
/// administrator account needs consent first (Task Manager runs elevated).
pub fn open_original() -> Result<String, String> {
    use windows::Win32::Foundation::ERROR_ELEVATION_REQUIRED;
    match launch_original() {
        Ok(()) => Ok("Windows Task Manager is open".into()),
        Err(e) if e.code() == ERROR_ELEVATION_REQUIRED.to_hresult() => match run_elevated(ARG_OPEN_ORIGINAL)? {
            0 => Ok("Windows Task Manager is open".into()),
            _ => Err("Windows Task Manager could not be started".into()),
        },
        Err(e) => Err(format!("Windows Task Manager could not be started: {}", e.message())),
    }
}

#[cfg(test)]
mod tests {
    use super::{debugger_exe, plain_path};
    use std::path::PathBuf;

    #[test]
    fn drive_paths_lose_the_verbatim_prefix() {
        assert_eq!(plain_path(PathBuf::from(r"\\?\C:\Tools\veyron.exe")), PathBuf::from(r"C:\Tools\veyron.exe"));
        assert_eq!(plain_path(PathBuf::from(r"C:\Tools\veyron.exe")), PathBuf::from(r"C:\Tools\veyron.exe"));
        assert_eq!(plain_path(PathBuf::from(r"\\?\UNC\server\share\v.exe")), PathBuf::from(r"\\?\UNC\server\share\v.exe"));
    }

    #[test]
    fn reads_quoted_and_bare_debugger_values() {
        assert_eq!(debugger_exe(r#""C:\Tools\Veyron\veyron.exe""#), r"C:\Tools\Veyron\veyron.exe");
        assert_eq!(debugger_exe(r"C:\Tools\procexp64.exe /e"), r"C:\Tools\procexp64.exe");
    }
}
