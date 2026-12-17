//! Lists connections as `proto local:port remote:port state pid`, for
//! comparison with `netstat -ano`.
//! `cargo run -p veyron-core --example connections`
fn main() {
    for c in veyron_core::connections::list() {
        let fmt = |a: &str, p: u16, v6: bool| if v6 { format!("[{a}]:{p}") } else { format!("{a}:{p}") };
        let v6 = matches!(c.protocol, veyron_core::connections::Protocol::Tcp6 | veyron_core::connections::Protocol::Udp6);
        let tcp = c.state.is_some();
        println!(
            "{} {} {} {}",
            if tcp { "TCP" } else { "UDP" },
            fmt(&c.local, c.local_port, v6),
            c.state.map(|s| s.label()).unwrap_or("-"),
            c.pid
        );
    }
}
