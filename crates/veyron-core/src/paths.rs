//! Process image paths without opening the process.
//!
//! `SystemProcessIdInformation` (class 88) returns the NT image path of any
//! PID, protected processes included, where `OpenProcess` +
//! `QueryFullProcessImageNameW` would be refused. The NT path
//! (`\Device\HarddiskVolume3\...`) is then mapped back to a drive letter.

use std::ffi::c_void;

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
use windows::Win32::System::Threading::{IsProcessCritical, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::{BOOL, PCWSTR};

const SYSTEM_PROCESS_ID_INFORMATION: i32 = 88;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

/// HANDLE followed by a UNICODE_STRING whose buffer we supply.
#[repr(C)]
struct ProcessIdInfo {
    pid: usize,
    len: u16,
    max: u16,
    buf: *mut u16,
}

pub fn nt_image_path(pid: u32) -> Option<String> {
    if pid == 0 || pid == 4 {
        return None; // Idle and System have no image file.
    }
    let mut buf = vec![0u16; 260];
    for _ in 0..3 {
        let mut info = ProcessIdInfo {
            pid: pid as usize,
            len: 0,
            max: (buf.len() * 2).min(u16::MAX as usize & !1) as u16,
            buf: buf.as_mut_ptr(),
        };
        let st = unsafe {
            NtQuerySystemInformation(
                SYSTEM_INFORMATION_CLASS(SYSTEM_PROCESS_ID_INFORMATION),
                &mut info as *mut _ as *mut c_void,
                std::mem::size_of::<ProcessIdInfo>() as u32,
                std::ptr::null_mut(),
            )
        };
        if st.0 == STATUS_INFO_LENGTH_MISMATCH {
            // The kernel reports the needed size in MaximumLength.
            let need = (info.max as usize / 2).max(buf.len() * 2);
            buf = vec![0u16; need];
            continue;
        }
        if st.0 < 0 || info.len == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..info.len as usize / 2]);
        // Kernel pseudo-processes ("Registry", "Memory Compression") report a
        // bare name, not a file.
        return path.starts_with('\\').then_some(path);
    }
    None
}

/// `\Device\HarddiskVolumeN` → `C:` for every drive letter, read once.
pub struct DeviceMap(Vec<(String, String)>);

impl DeviceMap {
    pub fn new() -> Self {
        let mut map = Vec::new();
        let mut target = [0u16; 512];
        for letter in b'A'..=b'Z' {
            let drive = format!("{}:", letter as char);
            let w: Vec<u16> = drive.encode_utf16().chain([0]).collect();
            let n = unsafe { QueryDosDeviceW(PCWSTR(w.as_ptr()), Some(&mut target)) };
            if n == 0 {
                continue;
            }
            let end = target.iter().position(|&c| c == 0).unwrap_or(0);
            if end > 0 {
                map.push((String::from_utf16_lossy(&target[..end]), drive));
            }
        }
        Self(map)
    }

    pub fn to_win32(&self, nt: &str) -> String {
        for (device, drive) in &self.0 {
            if nt.len() > device.len()
                && nt.as_bytes()[device.len()] == b'\\'
                && nt[..device.len()].eq_ignore_ascii_case(device)
            {
                return format!("{drive}{}", &nt[device.len()..]);
            }
        }
        if let Some(rest) = nt.strip_prefix(r"\Device\Mup\") {
            return format!(r"\\{rest}");
        }
        nt.to_string()
    }
}

/// Ending a critical process stops the system. Needs only limited query access.
pub fn is_critical(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut critical = BOOL(0);
        let ok = IsProcessCritical(h, &mut critical).is_ok();
        let _ = CloseHandle(h);
        ok && critical.as_bool()
    }
}

/// System executables Task Manager files under "Windows processes" even
/// though they are not critical (paths relative to %SystemRoot%).
const SYSTEM_EXES: &[&str] = &[
    r"system32\svchost.exe",
    r"system32\dwm.exe",
    r"system32\conhost.exe",
    r"system32\sihost.exe",
    r"system32\winlogon.exe",
    r"system32\wininit.exe",
    r"system32\csrss.exe",
    r"system32\lsass.exe",
    r"system32\smss.exe",
    r"system32\services.exe",
    r"system32\werfault.exe",
    r"system32\backgroundtaskhost.exe",
    r"system32\backgroundtransferhost.exe",
    "explorer.exe",
];

pub fn is_system_exe(path: &str) -> bool {
    use std::sync::OnceLock;
    static ROOT: OnceLock<String> = OnceLock::new();
    let root = ROOT.get_or_init(|| {
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase()
    });
    let lower = path.to_lowercase();
    let Some(rest) = lower.strip_prefix(root.as_str()).and_then(|r| r.strip_prefix('\\')) else {
        return false;
    };
    SYSTEM_EXES.contains(&rest)
}
