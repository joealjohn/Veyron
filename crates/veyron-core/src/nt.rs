//! Thin wrappers over `NtQuerySystemInformation`.
//!
//! One call returns every process (name, parent, threads, handles, working
//! set, CPU times, I/O counters), which is far cheaper than opening each
//! process separately.

use std::ffi::c_void;

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};

const SYSTEM_PROCESS_INFORMATION: i32 = 5;
const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: i32 = 8;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

/// Leading part of the undocumented-but-stable x64 SYSTEM_PROCESS_INFORMATION.
#[repr(C)]
struct RawProc {
    next: u32,
    threads: u32,
    ws_private: i64,
    hard_faults: u32,
    thread_hwm: u32,
    cycle: u64,
    create: i64,
    user: i64,
    kernel: i64,
    name_len: u16,
    name_max: u16,
    name_buf: *const u16,
    base_prio: i32,
    pid: usize,
    ppid: usize,
    handles: u32,
    session: u32,
    key: usize,
    peak_virt: usize,
    virt: usize,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    qpp: usize,
    qp: usize,
    qpnp: usize,
    qnp: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private: usize,
    read_ops: i64,
    write_ops: i64,
    other_ops: i64,
    read_bytes: i64,
    write_bytes: i64,
    other_bytes: i64,
}

pub struct RawProcess {
    pub pid: u32,
    pub parent: u32,
    pub create_time: i64,
    pub name: String,
    pub threads: u32,
    pub handles: u32,
    pub working_set: u64,
    pub cpu_time_100ns: u64, // user + kernel
    pub cycles: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
}

/// Reusable 8-byte aligned buffer so repeated samples don't reallocate.
pub struct ProcessBuffer(Vec<u64>);

impl ProcessBuffer {
    pub fn new() -> Self {
        Self(vec![0; 512 * 1024 / 8])
    }

    pub fn query(&mut self, out: &mut Vec<RawProcess>) -> bool {
        loop {
            let mut ret = 0u32;
            let st = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_INFORMATION_CLASS(SYSTEM_PROCESS_INFORMATION),
                    self.0.as_mut_ptr() as *mut c_void,
                    (self.0.len() * 8) as u32,
                    &mut ret,
                )
            };
            if st.0 == STATUS_INFO_LENGTH_MISMATCH {
                self.0 = vec![0; (ret as usize + 64 * 1024) / 8];
                continue;
            }
            if st.0 < 0 {
                return false;
            }
            break;
        }

        out.clear();
        let base = self.0.as_ptr() as *const u8;
        let mut off = 0usize;
        loop {
            let p = unsafe { &*(base.add(off) as *const RawProc) };
            let name = if p.name_buf.is_null() {
                "System Idle Process".to_string()
            } else {
                let s = unsafe { std::slice::from_raw_parts(p.name_buf, p.name_len as usize / 2) };
                String::from_utf16_lossy(s)
            };
            out.push(RawProcess {
                pid: p.pid as u32,
                parent: p.ppid as u32,
                create_time: p.create,
                name,
                threads: p.threads,
                handles: p.handles,
                working_set: p.ws as u64,
                cpu_time_100ns: (p.user + p.kernel) as u64,
                cycles: p.cycle,
                read_bytes: p.read_bytes as u64,
                write_bytes: p.write_bytes as u64,
            });
            if p.next == 0 {
                break;
            }
            off += p.next as usize;
        }
        true
    }
}

/// Per-core (idle, kernel+idle, user) times. Kernel time includes idle time.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CoreTimes {
    pub idle: i64,
    pub kernel: i64,
    pub user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
    _pad: u32,
}

pub fn core_times() -> Vec<CoreTimes> {
    let mut buf = vec![CoreTimes::default(); 512];
    let mut ret = 0u32;
    let st = unsafe {
        NtQuerySystemInformation(
            SYSTEM_INFORMATION_CLASS(SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION),
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * std::mem::size_of::<CoreTimes>()) as u32,
            &mut ret,
        )
    };
    if st.0 < 0 {
        return vec![];
    }
    buf.truncate(ret as usize / std::mem::size_of::<CoreTimes>());
    buf
}
