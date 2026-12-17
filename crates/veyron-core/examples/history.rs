//! Prints the recorded history for a range: `history [seconds]`.
fn main() {
    let secs = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(300);
    let t = std::time::Instant::now();
    let pts = veyron_core::history::load(secs);
    println!("{} points in {:?} (offset {} s)", pts.len(), t.elapsed(), veyron_core::history::local_offset());
    for p in pts.iter().rev().take(3) {
        println!("{} cpu {:.1} mem {:.1} top {:?}", p.ts, p.cpu, p.mem, p.top_cpu.first());
    }
}
