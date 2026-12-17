//! Things the user can do to a process.

use std::collections::HashMap;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

use crate::ProcInfo;

/// Hands Veyron's own idle pages back to Windows. Most of the memory a
/// fresh window holds is one-time graphics-driver setup (shader compilers,
/// driver init) that is never touched again; Windows would trim it under
/// memory pressure anyway, this just does it up front. Pages still in use
/// fault straight back in, from RAM's standby list, not from disk.
pub fn trim_own_memory() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // (SIZE_T)-1 for both limits: remove as many pages as possible.
    let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

/// Milliseconds since Windows created this process (for start-up timing).
pub fn process_age_ms() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut created, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exit, &mut kernel, &mut user) }.is_err() {
        return f64::NAN;
    }
    let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    let now = ticks(unsafe { GetSystemTimeAsFileTime() });
    now.saturating_sub(ticks(created)) as f64 / 10_000.0 // 100 ns units
}

pub fn terminate(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) else {
            return false;
        };
        let ok = TerminateProcess(h, 1).is_ok();
        let _ = CloseHandle(h);
        ok
    }
}

/// Terminate `pid` and every descendant, deepest children first.
pub fn terminate_tree(pid: u32, procs: &[ProcInfo]) -> usize {
    let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs {
        kids.entry(p.parent).or_default().push(p.pid);
    }
    let mut order = vec![pid];
    let mut i = 0;
    while i < order.len() {
        if let Some(c) = kids.get(&order[i]) {
            for &k in c {
                if !order.contains(&k) {
                    order.push(k);
                }
            }
        }
        i += 1;
    }
    order.into_iter().rev().filter(|&p| terminate(p)).count()
}

/// Dev aid: with `VEYRON_TIMING=<file>`, appends `<label> <ms since process start>`.
pub fn dev_mark(label: &str) {
    let Some(path) = std::env::var_os("VEYRON_TIMING") else { return };
    let line = format!("{label} {:.1}\n", process_age_ms());
    let _ = std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

/// Opens a web address, folder or file with its default program.
pub fn open(target: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let t: Vec<u16> = target.encode_utf16().chain([0]).collect();
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), windows::core::PCWSTR(t.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

/// Argument telling a restarted Veyron to wait for the old one to exit.
pub const ARG_RESTARTED: &str = "--restarted";

/// Starts Veyron again as administrator (Windows asks for consent). Returns
/// `false` if the prompt was declined; on `true` the caller should exit.
pub fn restart_elevated() -> bool {
    use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let Ok(exe) = std::env::current_exe() else { return false };
    let file: Vec<u16> = exe.to_string_lossy().encode_utf16().chain([0]).collect();
    let params: Vec<u16> = ARG_RESTARTED.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: windows::core::w!("runas"),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.is_ok()
}
