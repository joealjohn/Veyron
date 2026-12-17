//! Prints what the sampler sees: category, PID, description, icon, path.
//! `cargo run -p veyron-core --example dump`
use std::collections::BTreeMap;

fn main() {
    let (rx, store) = veyron_core::spawn_sampler(|| {});
    // Let a few samples arrive so metadata and icons resolve.
    let mut frame = rx.wait(std::time::Duration::from_secs(10)).unwrap();
    for _ in 0..3 {
        frame = rx.wait(std::time::Duration::from_secs(10)).unwrap();
    }
    let s = frame.snapshot;
    let mut by_cat: BTreeMap<String, Vec<&veyron_core::ProcInfo>> = BTreeMap::new();
    for p in &s.procs {
        by_cat.entry(format!("{:?}", p.category)).or_default().push(p);
    }
    for (cat, ps) in &by_cat {
        println!("== {cat}: {}", ps.len());
        for p in ps.iter().take(12) {
            let icon = p.icon.and_then(|i| store.icon(i)).map(|i| format!("{}x{}", i.width, i.height));
            println!(
                "  {:>6} {:<28} desc={:<32} icon={:<7} {}",
                p.pid,
                p.name,
                p.description.as_deref().unwrap_or("-"),
                icon.unwrap_or("-".into()),
                p.path.as_deref().unwrap_or("-")
            );
        }
    }
    let with_path = s.procs.iter().filter(|p| p.path.is_some()).count();
    let with_icon = s.procs.iter().filter(|p| p.icon.is_some()).count();
    println!("\n{} processes, {} with path, {} with icon", s.procs.len(), with_path, with_icon);
    println!("cpu speed: {} MHz", s.freq_mhz);
}
