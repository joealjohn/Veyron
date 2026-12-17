//! "Always run as administrator": start Veyron elevated without a consent
//! prompt each time, as Argus's administrator start does.
//!
//! Turning it on asks Windows once. The elevated helper then:
//! 1. copies Veyron to `%ProgramFiles%\Veyron\veyron.exe`, a folder only
//!    administrators can change. The task must never run a file an
//!    ordinary program could replace, or anything could get administrator
//!    rights silently through it;
//! 2. registers a scheduled task for this account only, with an
//!    interactive token at the highest run level, no triggers, that starts
//!    that copy with `--from-task`;
//! 3. points Task Manager's replacement at that copy, if Veyron replaces it.
//!
//! Every later launch without administrator rights (Ctrl+Shift+Esc, the
//! taskbar, sign-in) asks Task Scheduler to start the task and exits, and
//! the administrator copy opens. Whether to start hidden is passed through
//! one HKCU value (`LaunchHidden`), the only input the task reads. If
//! starting the task fails, Veyron simply opens without administrator
//! rights: a launch never fails because of this setting.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

pub const TASK: &str = r"\Veyron\Run as administrator";
pub const ARG_ON: &str = "--admin-start-on";
pub const ARG_OFF: &str = "--admin-start-off";
pub const ARG_FROM_TASK: &str = "--from-task";
const NO_WINDOW: u32 = 0x0800_0000; // CREATE_NO_WINDOW

fn schtasks() -> Command {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut c = Command::new(format!(r"{root}\System32\schtasks.exe"));
    c.creation_flags(NO_WINDOW);
    c
}

/// Where the administrator copy lives.
pub fn protected_exe() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("ProgramFiles")?).join("Veyron").join("veyron.exe"))
}

/// Whether the task is registered (asks Task Scheduler; ~50 ms).
pub fn task_exists() -> bool {
    schtasks().args(["/Query", "/TN", TASK]).output().is_ok_and(|o| o.status.success())
}

/// Whether this account can be an administrator (a split token in Admin
/// Approval Mode, or already elevated). Standard accounts cannot use this.
pub fn can_elevate() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevationType, TokenElevationTypeFull, TokenElevationTypeLimited};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut t = TOKEN_ELEVATION_TYPE::default();
        let mut n = 0u32;
        let ok = GetTokenInformation(token, TokenElevationType, Some((&mut t as *mut TOKEN_ELEVATION_TYPE).cast()), size_of::<TOKEN_ELEVATION_TYPE>() as u32, &mut n).is_ok();
        let _ = CloseHandle(token);
        ok && (t == TokenElevationTypeLimited || t == TokenElevationTypeFull)
    }
}

/// The current account's SID as text (S-1-5-21-...).
fn user_sid() -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut buf = vec![0u8; 256];
        let mut n = 0u32;
        let ok = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), buf.len() as u32, &mut n).is_ok();
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = windows::core::PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s).ok()?;
        let out = s.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(s.0.cast())));
        out
    }
}

/// One line in `%LOCALAPPDATA%\Veyron\launch.log` (kept under 32 KB): how each
/// start was handed off, so a start that goes wrong can be explained later.
pub fn log(line: &str) {
    let Some(dir) = crate::settings::data_dir() else { return };
    let path = dir.join("launch.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 32 * 1024) {
        let _ = std::fs::rename(&path, dir.join("launch.old.log"));
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let text = format!("{secs} pid={} elevated={} env={} {line}\r\n", std::process::id(), crate::system::is_elevated(), std::env::var_os("LOCALAPPDATA").is_some());
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
}

fn hkcu_key() -> windows::core::PCWSTR {
    windows::core::w!(r"Software\Veyron")
}

fn set_launch_hidden(hidden: bool) {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW};
    let v: u32 = hidden as u32;
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, hkcu_key(), windows::core::w!("LaunchHidden"), REG_DWORD.0, Some((&v as *const u32).cast()), 4);
    }
}

/// Read once by the administrator copy: start hidden? Cleared after.
pub fn take_launch_hidden() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegGetValueW};
    let mut v = 0u32;
    let mut n = 4u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, hkcu_key(), windows::core::w!("LaunchHidden"), RRF_RT_REG_DWORD, None, Some((&mut v as *mut u32).cast()), Some(&mut n)) };
    let d = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, hkcu_key(), windows::core::w!("LaunchHidden")) };
    log(&format!("take_launch_hidden read={} value={v} delete={}", r.0, d.0));
    r.is_ok() && v == 1
}

/// Whether the administrator copy is this same build. After an update the
/// copy in Program Files is older, and Veyron must not copy the new file
/// there by itself (that file is in a folder any program can write), so
/// it opens with standard rights until the setting is turned on again.
/// `fs::copy` keeps the modified time, so length and time identify it.
pub fn protected_is_current() -> bool {
    let Some(p) = protected_exe() else { return false };
    let (Ok(a), Ok(b)) = (std::fs::metadata(&p), std::env::current_exe().and_then(std::fs::metadata)) else { return false };
    a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

/// Asks Task Scheduler to start the administrator copy. `true` when it was
/// started (this process should then exit).
pub fn launch(hidden: bool) -> bool {
    if !protected_is_current() {
        log("launch skipped: the administrator copy is out of date");
        return false;
    }
    set_launch_hidden(hidden);
    // Right after sign-in Task Scheduler may not answer yet: try for ~10 s.
    let mut ok = false;
    for attempt in 1..=6 {
        let out = schtasks().args(["/Run", "/TN", TASK]).output();
        ok = out.as_ref().is_ok_and(|o| o.status.success());
        let why = match &out {
            Ok(o) => format!("code={:?} {}", o.status.code(), String::from_utf8_lossy(&o.stderr).trim()),
            Err(e) => e.to_string(),
        };
        log(&format!("launch hidden={hidden} attempt={attempt} ok={ok} {why}"));
        if ok {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    if !ok {
        set_launch_hidden(false);
    }
    ok
}

/// Turns the setting on or off, asking Windows for consent once. Blocks.
pub fn set(on: bool) -> Result<String, String> {
    if on && !can_elevate() {
        return Err("This needs an administrator account".into());
    }
    let sid = user_sid().ok_or("Cannot read this account")?;
    let arg = if on { format!("{ARG_ON} {sid}") } else { ARG_OFF.to_string() };
    let code = if crate::system::is_elevated() {
        helper(&[arg.split(' ').next().unwrap_or("").to_string(), sid.clone()])
    } else {
        crate::taskmgr::run_elevated(&arg)? as i32
    };
    match (on, code) {
        (true, 0) => Ok("Veyron now starts as administrator, without asking".into()),
        (false, 0) => Ok("Veyron starts with standard rights again".into()),
        (_, 3) => Err("Windows opened it for a different account; sign in with an administrator account".into()),
        (_, c) => Err(format!("The change did not complete (code {c})")),
    }
}

/// The elevated helper (`veyron.exe --admin-start-on <SID>` or
/// `--admin-start-off`); returns the exit code. None when `args` is not ours.
pub fn run_helper(args: &[String]) -> Option<i32> {
    match args.first().map(String::as_str) {
        Some(ARG_ON) | Some(ARG_OFF) => Some(helper(args)),
        _ => None,
    }
}

fn helper(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some(ARG_OFF) => {
            // The copy in Program Files stays: Task Manager or sign-in may
            // still start it, and only administrators can change it.
            let _ = schtasks().args(["/Delete", "/TN", TASK, "/F"]).output();
            if task_exists() {
                return 1;
            }
            remember(false);
            0
        }
        Some(ARG_ON) => {
            // The task is for the account that asked: if consent came from a
            // different (administrator) account, refuse.
            let want = args.get(1).cloned().unwrap_or_default();
            let Some(me) = user_sid() else { return 1 };
            if !want.is_empty() && !want.eq_ignore_ascii_case(&me) {
                return 3;
            }
            match install(&me) {
                Ok(()) => {
                    remember(true);
                    0
                }
                Err(_) => 1,
            }
        }
        _ => 1,
    }
}

/// Saves the choice in this account's settings (the helper runs as the
/// same account, checked above), so the installer can turn it on too.
fn remember(on: bool) {
    let mut s = crate::settings::Settings::load();
    if s.admin_start != on {
        s.admin_start = on;
        let _ = s.save();
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn register(name: &str, xml: &str) -> Result<(), String> {
    // schtasks reads the file as UTF-16 with a byte-order mark.
    let file = std::env::temp_dir().join(format!("veyron-task-{}.xml", std::process::id()));
    let bytes: Vec<u8> = [0xFEFFu16].into_iter().chain(xml.encode_utf16()).flat_map(|c| c.to_le_bytes()).collect();
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    let r = schtasks().args(["/Create", "/TN", name, "/XML"]).arg(&file).arg("/F").output();
    let _ = std::fs::remove_file(&file);
    match r {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

fn install(sid: &str) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let target = protected_exe().ok_or("ProgramFiles is not set")?;
    let dir = target.parent().ok_or("bad path")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let same = std::fs::canonicalize(&me).ok() == std::fs::canonicalize(&target).ok();
    if !same {
        // A running copy cannot be overwritten but can be renamed aside.
        let old = target.with_extension("exe.old");
        let _ = std::fs::remove_file(&old);
        if target.exists() && std::fs::copy(&me, &target).is_err() {
            std::fs::rename(&target, &old).map_err(|e| e.to_string())?;
        }
        if std::fs::metadata(&target).map(|m| m.len()).ok() != std::fs::metadata(&me).map(|m| m.len()).ok() {
            std::fs::copy(&me, &target).map_err(|e| e.to_string())?;
        }
    }
    register(TASK, &task_xml(sid, &target)).map_err(|e| format!("Task Scheduler did not accept the task: {e}"))?;
    let _ = crate::taskmgr::repoint(&target);
    Ok(())
}

/// The task: this account only, an interactive token at the highest run
/// level, no triggers (it runs only when Veyron asks), no time limit.
fn task_xml(sid: &str, target: &std::path::Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts Veyron as administrator without a prompt. Made by Veyron's "Always run as administrator" setting; turn it off there to remove it.</Description>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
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
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{exe}"</Command>
      <Arguments>{ARG_FROM_TASK}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        sid = xml_escape(sid),
        exe = xml_escape(&target.to_string_lossy()),
    )
}
