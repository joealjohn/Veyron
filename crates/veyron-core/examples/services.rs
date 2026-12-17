//! Lists services as Veyron sees them, one per line as
//! `name|state|start type|pid`, for comparison with `sc.exe`.
//! `cargo run -p veyron-core --example services`
fn main() {
    let mut catalog = veyron_core::services::ServiceCatalog::default();
    let t = std::time::Instant::now();
    let list = catalog.list().expect("service list");
    let first = t.elapsed();
    let t = std::time::Instant::now();
    let _ = catalog.list().expect("service list");
    let cached = t.elapsed();
    for s in &list {
        println!(
            "{}|{}|{}|{}",
            s.name,
            s.state.label(),
            s.start_type.map(|t| t.label()).unwrap_or("?"),
            s.pid
        );
    }
    eprintln!("{} services; first list {:?}, cached list {:?}", list.len(), first, cached);
    let described = list.iter().filter(|s| s.description.is_some()).count();
    eprintln!("{described} with description, {} with path", list.iter().filter(|s| s.path.is_some()).count());
}
