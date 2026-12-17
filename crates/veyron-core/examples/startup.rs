//! Lists startup entries as Veyron sees them.
//! `cargo run -p veyron-core --example startup`
fn main() {
    for i in veyron_core::startup::list() {
        println!(
            "{:<8} {:<30} entry={:<28} exists={:<5} publisher={:<24} [{}]\n         {}",
            if i.enabled { "enabled" } else { "DISABLED" },
            i.name,
            i.entry,
            i.exists,
            i.publisher.as_deref().unwrap_or("-"),
            i.location.label(),
            i.command
        );
    }
}
