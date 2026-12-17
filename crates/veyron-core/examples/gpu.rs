//! Prints CPU and GPU figures each second next to Windows' own counters
//! (`% Processor Time`, `GPU Engine`, `GPU Adapter Memory`), read through
//! PDH right after each sample so both cover the same interval.
//! `cargo run -p veyron-core --example gpu`
use windows::Win32::System::Performance::*;
use windows::core::{PCWSTR, w};

fn main() {
    let (rx, _store) = veyron_core::spawn_sampler(|| {});
    let mb = |b: u64| b as f64 / 1048576.0;
    let (mut query, mut time, mut util) = (PDH_HQUERY::default(), PDH_HCOUNTER::default(), PDH_HCOUNTER::default());
    unsafe {
        PdhOpenQueryW(PCWSTR::null(), 0, &mut query);
        PdhAddEnglishCounterW(query, w!(r"\Processor Information(_Total)\% Processor Time"), 0, &mut time);
        PdhAddEnglishCounterW(query, w!(r"\Processor Information(_Total)\% Processor Utility"), 0, &mut util);
    }
    let read = |c: PDH_HCOUNTER| unsafe {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE, None, &mut v);
        v.Anonymous.doubleValue
    };
    let (mut sum_ours, mut sum_pdh, mut n) = (0.0, 0.0, 0);
    for i in 0..12 {
        let s = rx.wait(std::time::Duration::from_secs(10)).unwrap().snapshot;
        unsafe { PdhCollectQueryData(query) };
        if i < 2 {
            continue; // no baseline yet on either side
        }
        let (t, u) = (read(time), read(util));
        sum_ours += s.cpu_total as f64;
        sum_pdh += t;
        n += 1;
        let procs: f32 = s.procs.iter().filter(|p| p.pid != 0).map(|p| p.cpu).sum();
        println!(
            "cpu[{}] {:5.1}%  | % Processor Time {:5.1}%  | % Processor Utility {:5.1}%  | sum of processes {:5.1}%",
            s.cpu_source, s.cpu_total, t, u, procs
        );
        if i == 11 {
            for g in &s.gpus {
                println!("  [{}] driver {:?} unified={} engines: {}", g.vendor, g.driver, g.unified, g.engines.iter().map(|e| format!("{}#{}={:.1}%", e.name, e.node, e.util)).collect::<Vec<_>>().join(", "));
                println!(
                    "  gpu '{}': util {:.1}%  dedicated {:.0}/{:.0} MB  shared {:.0}/{:.0} MB",
                    g.name, g.util, mb(g.dedicated_used), mb(g.dedicated_total), mb(g.shared_used), mb(g.shared_total)
                );
            }
            let mut ps: Vec<_> = s.procs.iter().filter(|p| p.gpu > 0.0 || p.gpu_dedicated > 0).collect();
            ps.sort_by(|a, b| b.gpu.total_cmp(&a.gpu).then(b.gpu_dedicated.cmp(&a.gpu_dedicated)));
            for p in ps.iter().take(5) {
                println!(
                    "    {:>6} {:<24} gpu {:>5.1}% {:<10} ded {:>7.1} MB shared {:>6.1} MB",
                    p.pid, p.name, p.gpu, p.gpu_engine.as_deref().unwrap_or("-"), mb(p.gpu_dedicated), mb(p.gpu_shared)
                );
            }
        }
    }
    println!("average over {n} s: ours {:.1}%  % Processor Time {:.1}%", sum_ours / n as f64, sum_pdh / n as f64);
}
