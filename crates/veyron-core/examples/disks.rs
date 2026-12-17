//! Prints each physical disk's health, as the Disk page shows it.
fn main() {
    let t = std::time::Instant::now();
    for d in veyron_core::health::disks() {
        println!("{d:#?}");
    }
    println!("took {:?}", t.elapsed());
}
