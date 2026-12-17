//! Runs the sampler with no window for 20 s, or `VEYRON_IDLE_SECS` (to
//! measure the core from outside, e.g. for leaks), printing when CPU speed
//! and GPU readings first arrive.
fn main() {
    let secs = std::env::var("VEYRON_IDLE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    let t0 = std::time::Instant::now();
    let (rx, _store) = veyron_core::spawn_sampler(|| {});
    let (mut freq, mut gpu) = (false, false);
    while t0.elapsed() < std::time::Duration::from_secs(secs) {
        let Some(f) = rx.wait(std::time::Duration::from_secs(1)) else { continue };
        let s = &f.snapshot;
        if !freq && s.freq_mhz > 0 {
            freq = true;
            println!("{:>6} ms  CPU speed {} MHz", t0.elapsed().as_millis(), s.freq_mhz);
        }
        if !gpu && s.gpus.iter().any(|g| g.dedicated_used > 0 || g.shared_used > 0) {
            gpu = true;
            println!("{:>6} ms  GPUs: {}", t0.elapsed().as_millis(), s.gpus.iter().map(|g| format!("{} {:.0}%", g.name, g.util)).collect::<Vec<_>>().join(", "));
        }
        if freq && gpu && std::env::args().any(|a| a == "--once") {
            return;
        }
    }
}
