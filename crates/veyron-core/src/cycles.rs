//! CPU usage from clock cycles, the method Argus uses.
//!
//! Windows charges every thread its exact cycle count (read from the
//! processor's time-stamp counter), and keeps per-processor idle-thread
//! cycles (`SystemProcessorIdleCycleTimeInformation`, class 83). Over an
//! interval the clock gives each logical processor `tsc_delta` cycles, so
//!
//! * a processor's usage is `1 - idle_cycles / tsc_delta`, and
//! * a process's usage is `its cycle delta / (tsc_delta * processors)`.
//!
//! Short bursts between scheduler ticks count, which the 100 ns time
//! counters sample away, so this tracks `% Processor Time` closely.
//!
//! The clock is trusted only once its rate is steady and the cycle idle
//! fraction agrees with the time counters; otherwise callers fall back to
//! the time counters.

use std::ffi::c_void;
use std::time::Instant;

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::System::Threading::{GetActiveProcessorCount, GetActiveProcessorGroupCount};

const IDLE_CYCLES: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(83);

#[inline]
fn tsc() -> Option<u64> {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::x86_64::_mm_lfence();
        Some(std::arch::x86_64::_rdtsc())
    }
    #[cfg(not(target_arch = "x86_64"))]
    None
}

/// Idle cycles per logical processor. Only for machines with a single
/// processor group (up to 64 logical processors), where the plain query
/// returns every processor; larger machines use the time counters.
fn idle_cycles() -> Option<Vec<u64>> {
    if unsafe { GetActiveProcessorGroupCount() } != 1 {
        return None;
    }
    let n = unsafe { GetActiveProcessorCount(0) } as usize;
    if !(1..=64).contains(&n) {
        return None;
    }
    let mut v = vec![0u64; n];
    let bytes = (n * 8) as u32;
    let mut ret = 0u32;
    let st = unsafe { NtQuerySystemInformation(IDLE_CYCLES, v.as_mut_ptr() as *mut c_void, bytes, &mut ret) };
    (st.0 >= 0 && ret == bytes).then_some(v)
}

/// A reading of the clock and the idle cycles taken back to back.
pub struct Stamp {
    tsc: u64,
    at: Instant,
    idle: Vec<u64>,
}

impl Stamp {
    pub fn capture() -> Option<Self> {
        let tsc = tsc()?;
        let at = Instant::now();
        let idle = idle_cycles()?;
        Some(Self { tsc, at, idle })
    }
}

/// Usage for one interval, measured in cycles.
pub struct CycleUsage {
    /// Clock cycles available to all processors together over the interval.
    pub capacity: f64,
    pub total: f32,
    pub cores: Vec<f32>,
}

#[derive(Default)]
pub struct CycleClock {
    prev: Option<Stamp>,
    rate: Option<f64>,
    verified: bool,
}

impl CycleClock {
    /// Usage since the previous stamp, if the clock can be trusted.
    /// `time_idle` is the idle fraction from the time counters over (about)
    /// the same interval; `process_cycles` the sum of all process cycle
    /// deltas, which can never exceed the capacity.
    pub fn usage(&mut self, now: Stamp, time_idle: Option<f64>, process_cycles: u128) -> Option<CycleUsage> {
        let prev = self.prev.replace(now);
        let (prev, now) = (prev?, self.prev.as_ref()?);
        let seconds = now.at.duration_since(prev.at).as_secs_f64();
        let ticks = now.tsc.checked_sub(prev.tsc)? as f64;
        if seconds <= 0.05 || ticks <= 0.0 || now.idle.len() != prev.idle.len() {
            self.verified = false;
            return None;
        }
        let n = now.idle.len() as f64;
        let capacity = ticks * n;

        // A clock whose rate jumps (sleep, migration to an unsynchronised
        // counter) is re-validated before use.
        let rate = ticks / seconds;
        if self.rate.is_some_and(|r| (rate / r - 1.0).abs() > 0.02) {
            self.rate = Some(rate);
            self.verified = false;
            return None;
        }
        self.rate = Some(rate);

        let idle: Vec<u64> =
            now.idle.iter().zip(&prev.idle).map(|(a, b)| a.checked_sub(*b)).collect::<Option<_>>()?;
        let idle_sum: f64 = idle.iter().map(|&c| c as f64).sum();

        // Adjacent queries are not atomic: allow a little skew, no more.
        if process_cycles as f64 > capacity * 1.03 {
            self.verified = false;
            return None;
        }
        let tolerance = (0.03125 / seconds).clamp(0.03, 0.25);
        if let Some(fraction) = time_idle
            && fraction >= tolerance * 2.0
        {
            if (idle_sum / capacity - fraction).abs() > tolerance {
                self.verified = false;
                return None;
            }
            self.verified = true;
        }
        if !self.verified {
            return None;
        }
        let busy = |idle: f64, of: f64| ((1.0 - idle / of) * 100.0).clamp(0.0, 100.0) as f32;
        Some(CycleUsage {
            capacity,
            total: busy(idle_sum, capacity),
            cores: idle.iter().map(|&c| busy(c as f64, ticks)).collect(),
        })
    }
}
