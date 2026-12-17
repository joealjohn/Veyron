//! Actual CPU speed, as Task Manager shows it.
//!
//! `CallNtPowerInformation` reports the nominal (base) clock on current
//! CPUs, so a turbo-boosting chip reads 2.00 GHz forever. Task Manager
//! instead scales the nominal frequency by "% Processor Performance" from
//! the Processor Information counter set; this reads the same counters
//! through PDH, by their English names so any Windows language works.

use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

pub struct Clock {
    query: PDH_HQUERY,
    performance: PDH_HCOUNTER,
    nominal: PDH_HCOUNTER,
}

// The query is only used from the sampler thread that owns it.
unsafe impl Send for Clock {}

impl Clock {
    pub fn open() -> Option<Self> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut performance = PDH_HCOUNTER::default();
            let mut nominal = PDH_HCOUNTER::default();
            let ok = PdhAddEnglishCounterW(query, w!(r"\Processor Information(_Total)\% Processor Performance"), 0, &mut performance) == 0
                && PdhAddEnglishCounterW(query, w!(r"\Processor Information(_Total)\Processor Frequency"), 0, &mut nominal) == 0;
            if !ok {
                PdhCloseQuery(query);
                return None;
            }
            // "% Processor Performance" is a rate: it needs a first sample to diff against.
            PdhCollectQueryData(query);
            Some(Self { query, performance, nominal })
        }
    }

    /// Current average clock in MHz, or `None` until two samples exist.
    pub fn sample(&mut self) -> Option<u32> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let read = |c: PDH_HCOUNTER| -> Option<f64> {
                let mut v = PDH_FMT_COUNTERVALUE::default();
                (PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE, None, &mut v) == 0).then(|| v.Anonymous.doubleValue)
            };
            let mhz = read(self.nominal)? * read(self.performance)? / 100.0;
            (mhz > 100.0 && mhz < 10_000.0).then_some(mhz.round() as u32)
        }
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}
