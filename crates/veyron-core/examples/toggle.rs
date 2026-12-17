//! Enables or disables a current-user Run entry through Veyron's own code,
//! then prints how Veyron now lists it.
//! `cargo run -p veyron-core --example toggle -- <entry> on|off`
use veyron_core::startup::{Location, list, set_enabled};

fn main() {
    let mut args = std::env::args().skip(1);
    let entry = args.next().expect("entry name");
    let on = args.next().as_deref() == Some("on");
    set_enabled(Location::UserRun, &entry, on).expect("set_enabled");
    match list().into_iter().find(|i| i.entry == entry && i.location == Location::UserRun) {
        Some(i) => println!("{} -> listed as {}, exists={}, name={}", entry, if i.enabled { "enabled" } else { "disabled" }, i.exists, i.name),
        None => println!("{entry} not listed"),
    }
}
