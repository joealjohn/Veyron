//! Static machine facts shown in the "This PC" panel.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PCWSTR;

#[derive(Clone, Default)]
pub struct Drive {
    pub letter: String,
    pub total: u64,
    pub free: u64,
}

#[derive(Clone, Default)]
pub struct SystemInfo {
    pub cpu_brand: String,
    pub logical_cores: usize,
    pub mem_total: u64,
    pub drives: Vec<Drive>,
    pub elevated: bool,
}

const DRIVE_FIXED: u32 = 3;

pub fn system_info(cpu_brand: String, logical_cores: usize, mem_total: u64) -> SystemInfo {
    let mut drives = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    // Only the Windows drive: asking a sleeping hard disk for its free space
    // spins it up and stalls until it is ready (Argus #566); Task Manager
    // does not wake disks either.
    let system = std::env::var("SystemDrive").ok().and_then(|d| d.bytes().next()).map(|c| c.to_ascii_uppercase()).unwrap_or(b'C');
    for i in 0..26u32 {
        if mask & (1 << i) == 0 || b'A' + i as u8 != system {
            continue;
        }
        let root: Vec<u16> = format!("{}:\\", (b'A' + i as u8) as char).encode_utf16().chain([0]).collect();
        unsafe {
            if GetDriveTypeW(PCWSTR(root.as_ptr())) != DRIVE_FIXED {
                continue;
            }
            let (mut free, mut total) = (0u64, 0u64);
            if GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut free), Some(&mut total), None).is_ok() {
                drives.push(Drive { letter: format!("{}:", (b'A' + i as u8) as char), total, free });
            }
        }
    }
    SystemInfo { cpu_brand, logical_cores, mem_total, drives, elevated: is_elevated() }
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut e as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && e.TokenIsElevated != 0
    }
}
