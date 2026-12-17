//! A worker thread for the list pages (Services, Startup, Connections).
//! Listing services costs ~0.4 s the first time and actions can block for
//! seconds (a restart waits for the service to stop), so none of it runs on
//! the UI thread. The UI sends requests and is woken when a reply is ready.

use std::sync::mpsc::{Receiver, Sender, channel};

use crate::connections::{self, Connection};
use crate::services::{self, ServiceAction, ServiceCatalog, ServiceInfo, StartType};
use crate::startup::{self, Location, StartupItem};

pub enum Request {
    Services,
    Startup,
    Connections,
    Service(String, ServiceAction),
    StartType(String, StartType),
    Toggle(Location, String, bool),
    CloseConnection(Connection),
    /// History points for the last N seconds.
    History(u64),
    /// Replace (`true`) or restore Task Manager.
    ReplaceTaskManager(bool),
    /// Open Windows' own Task Manager, also while Veyron replaces it.
    OpenWindowsTaskManager,
    /// Health of every physical disk (Disk page).
    DiskHealth,
    /// Turn "Always run as administrator" on or off (asks Windows once).
    AdminStart(bool),
}

pub enum Reply {
    Services(Result<Vec<ServiceInfo>, String>),
    Startup(Vec<StartupItem>),
    Connections(Vec<Connection>),
    History(Vec<crate::history::Point>),
    TaskManager(crate::taskmgr::Status),
    DiskHealth(Vec<crate::health::DiskHealth>),
    /// Whether the administrator start task now exists.
    AdminStart(bool),
    /// The outcome of an action, as a line for the status bar.
    Done(String),
}

fn describe(e: &windows::core::Error) -> String {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
        "Access denied: run Veyron as administrator for this".into()
    } else {
        let m = e.message();
        if m.trim().is_empty() { format!("Failed ({:#010x})", e.code().0) } else { m.trim().to_string() }
    }
}

pub fn spawn_pages(wake: impl Fn() + Send + 'static) -> (Sender<Request>, Receiver<Reply>) {
    let (req_tx, req_rx) = channel::<Request>();
    let (rep_tx, rep_rx) = channel::<Reply>();
    std::thread::Builder::new()
        .name("veyron-pages".into())
        .spawn(move || {
            let mut catalog = ServiceCatalog::default();
            let list_services = |catalog: &mut ServiceCatalog| Reply::Services(catalog.list().map_err(|e| describe(&e)));
            while let Ok(req) = req_rx.recv() {
                // A failing request is reported, not fatal to the worker.
                let replies = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match req {
                    Request::Services => vec![list_services(&mut catalog)],
                    Request::Startup => vec![Reply::Startup(startup::list())],
                    Request::Connections => vec![Reply::Connections(connections::list())],
                    Request::History(secs) => vec![Reply::History(crate::history::load(secs))],
                    Request::DiskHealth => vec![Reply::DiskHealth(crate::health::disks())],
                    Request::AdminStart(on) => {
                        let done = match crate::admin::set(on) {
                            Ok(m) | Err(m) => m,
                        };
                        vec![Reply::Done(done), Reply::AdminStart(crate::admin::task_exists())]
                    }
                    Request::OpenWindowsTaskManager => {
                        let done = match crate::taskmgr::open_original() {
                            Ok(m) | Err(m) => m,
                        };
                        vec![Reply::Done(done), Reply::TaskManager(crate::taskmgr::status())]
                    }
                    Request::ReplaceTaskManager(on) => {
                        // Blocks while Windows shows its consent prompt.
                        let done = match crate::taskmgr::set_replaced(on) {
                            Ok(m) | Err(m) => m,
                        };
                        vec![Reply::Done(done), Reply::TaskManager(crate::taskmgr::status())]
                    }
                    Request::Service(name, action) => {
                        let verb = match action {
                            ServiceAction::Start => "Started",
                            ServiceAction::Stop => "Stop requested for",
                            ServiceAction::Restart => "Restarted",
                        };
                        let done = match services::control(&name, action) {
                            Ok(()) => format!("{verb} {name}"),
                            Err(e) => format!("{name}: {}", describe(&e)),
                        };
                        vec![Reply::Done(done), list_services(&mut catalog)]
                    }
                    Request::StartType(name, start) => {
                        let done = match services::set_start_type(&name, start) {
                            Ok(()) => format!("{name} now starts {}", start.label()),
                            Err(e) => format!("{name}: {}", describe(&e)),
                        };
                        catalog.invalidate(&name);
                        vec![Reply::Done(done), list_services(&mut catalog)]
                    }
                    Request::Toggle(loc, entry, enabled) => {
                        let done = match startup::set_enabled(loc, &entry, enabled) {
                            Ok(()) => format!("{} {entry}", if enabled { "Enabled" } else { "Disabled" }),
                            Err(e) => format!("{entry}: {}", describe(&e)),
                        };
                        vec![Reply::Done(done), Reply::Startup(startup::list())]
                    }
                    Request::CloseConnection(c) => {
                        let done = match connections::close(&c) {
                            Ok(()) => format!("Closed {}:{} → {}:{}", c.local, c.local_port, c.remote, c.remote_port),
                            Err(e) => describe(&e),
                        };
                        vec![Reply::Done(done), Reply::Connections(connections::list())]
                    }
                }))
                .unwrap_or_else(|_| vec![Reply::Done("That request failed unexpectedly".into())]);
                for r in replies {
                    if rep_tx.send(r).is_err() {
                        return;
                    }
                }
                wake();
            }
        })
        .expect("spawn pages worker");
    (req_tx, rep_rx)
}
