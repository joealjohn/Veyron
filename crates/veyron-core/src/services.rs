//! Windows services through the Service Control Manager, the way Argus reads
//! them: every service's status in one `EnumServicesStatusExW` call, and the
//! static configuration (start type, binary path, account, description),
//! which costs several RPCs per service, cached and refreshed once a minute.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_NOT_ACTIVE};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService, ENUM_SERVICE_STATUS_PROCESSW,
    ENUM_SERVICE_TYPE, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfig2W,
    QueryServiceConfigW, QueryServiceStatusEx, SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_ENUMERATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_ACCEPT_STOP, SERVICE_CHANGE_CONFIG, SERVICE_CONFIG,
    SERVICE_CONFIG_DELAYED_AUTO_START_INFO, SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTROL_STOP,
    SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DESCRIPTIONW, SERVICE_ERROR, SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG,
    SERVICE_QUERY_STATUS, SERVICE_START, SERVICE_START_TYPE, SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STATUS_PROCESS,
    SERVICE_STOP, SERVICE_STOPPED, SERVICE_WIN32, SERVICE_WIN32_SHARE_PROCESS, StartServiceW,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

const CONFIG_TTL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ServiceState {
    Running,
    StartPending,
    StopPending,
    ContinuePending,
    PausePending,
    Paused,
    Stopped,
}

impl ServiceState {
    fn from_raw(v: u32) -> Self {
        match v {
            2 => Self::StartPending,
            3 => Self::StopPending,
            4 => Self::Running,
            5 => Self::ContinuePending,
            6 => Self::PausePending,
            7 => Self::Paused,
            _ => Self::Stopped,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::StartPending => "Starting",
            Self::StopPending => "Stopping",
            Self::ContinuePending => "Resuming",
            Self::PausePending => "Pausing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StartType {
    Boot,
    System,
    Automatic,
    AutomaticDelayed,
    Manual,
    Disabled,
}

impl StartType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Boot => "Boot",
            Self::System => "System",
            Self::Automatic => "Automatic",
            Self::AutomaticDelayed => "Automatic (Delayed Start)",
            Self::Manual => "Manual",
            Self::Disabled => "Disabled",
        }
    }

    /// The types a user can choose, as in Services and Task Manager.
    pub const CHOICES: [StartType; 4] = [Self::Automatic, Self::AutomaticDelayed, Self::Manual, Self::Disabled];

    fn from_raw(start: u32, delayed: bool) -> Option<Self> {
        match (start, delayed) {
            (0, _) => Some(Self::Boot),
            (1, _) => Some(Self::System),
            (2, true) => Some(Self::AutomaticDelayed),
            (2, false) => Some(Self::Automatic),
            (3, _) => Some(Self::Manual),
            (4, _) => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ServiceInfo {
    /// Key name, e.g. `Dnscache`.
    pub name: String,
    pub display_name: String,
    pub description: Option<Arc<str>>,
    pub state: ServiceState,
    pub start_type: Option<StartType>,
    /// Hosting process; 0 when not running.
    pub pid: u32,
    /// Command line of the service binary.
    pub path: Option<Arc<str>>,
    pub account: Option<Arc<str>>,
    pub can_stop: bool,
    /// Shares its process with other services (svchost).
    pub shared: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

/// Closes a service or SCM handle on drop.
struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe fn pwstr(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let s = String::from_utf16_lossy(unsafe { p.as_wide() });
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn open_scm(access: u32) -> windows::core::Result<Handle> {
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }.map(Handle)
}

fn open_service(scm: &Handle, name: &str, access: u32) -> windows::core::Result<Handle> {
    let w = wide(name);
    unsafe { OpenServiceW(scm.0, PCWSTR(w.as_ptr()), access) }.map(Handle)
}

/// A `QueryServiceConfig2W` result in an 8-byte aligned buffer.
fn query_config2(svc: &Handle, level: SERVICE_CONFIG) -> Option<Vec<u64>> {
    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfig2W(svc.0, level, None, &mut needed) };
    if needed == 0 {
        return None;
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8) };
    unsafe { QueryServiceConfig2W(svc.0, level, Some(bytes), &mut needed) }.ok()?;
    Some(buf)
}

#[derive(Default)]
struct Config {
    start_type: Option<StartType>,
    path: Option<Arc<str>>,
    account: Option<Arc<str>>,
    description: Option<Arc<str>>,
}

fn query_config(scm: &Handle, name: &str) -> Option<Config> {
    let svc = open_service(scm, name, SERVICE_QUERY_CONFIG).ok()?;
    let mut config = Config::default();
    // QueryServiceConfigW documents an 8 KiB maximum including its strings.
    let mut buf = vec![0u64; 8192 / 8];
    let mut needed = 0u32;
    if unsafe { QueryServiceConfigW(svc.0, Some(buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>()), 8192, &mut needed) }.is_ok() {
        let c = unsafe { &*buf.as_ptr().cast::<QUERY_SERVICE_CONFIGW>() };
        config.start_type = StartType::from_raw(c.dwStartType.0, false);
        config.path = unsafe { pwstr(c.lpBinaryPathName) }.map(Into::into);
        config.account = unsafe { pwstr(c.lpServiceStartName) }.map(Into::into);
    }
    if let Some(buf) = query_config2(&svc, SERVICE_CONFIG_DESCRIPTION) {
        let d = unsafe { &*buf.as_ptr().cast::<SERVICE_DESCRIPTIONW>() };
        config.description = unsafe { pwstr(d.lpDescription) }.map(Into::into);
    }
    // "Automatic" is delayed when the delayed-start flag is set.
    if config.start_type == Some(StartType::Automatic)
        && let Some(buf) = query_config2(&svc, SERVICE_CONFIG_DELAYED_AUTO_START_INFO)
    {
        let info = unsafe { &*buf.as_ptr().cast::<SERVICE_DELAYED_AUTO_START_INFO>() };
        if info.fDelayedAutostart.as_bool() {
            config.start_type = Some(StartType::AutomaticDelayed);
        }
    }
    Some(config)
}

/// The service list, with a cache for per-service configuration.
#[derive(Default)]
pub struct ServiceCatalog {
    configs: HashMap<String, Arc<Config>>,
    loaded: Option<Instant>,
}

impl ServiceCatalog {
    pub fn list(&mut self) -> windows::core::Result<Vec<ServiceInfo>> {
        if self.loaded.is_none_or(|t| t.elapsed() > CONFIG_TTL) {
            self.configs.clear();
            self.loaded = Some(Instant::now());
        }
        let scm = open_scm(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
        let mut buf = vec![0u64; 256 * 1024 / 8];
        let mut out = Vec::new();
        let mut resume = 0u32;
        loop {
            let (mut needed, mut count) = (0u32, 0u32);
            let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8) };
            let r = unsafe {
                EnumServicesStatusExW(
                    scm.0,
                    SC_ENUM_PROCESS_INFO,
                    SERVICE_WIN32,
                    SERVICE_STATE_ALL,
                    Some(bytes),
                    &mut needed,
                    &mut count,
                    Some(&mut resume),
                    PCWSTR::null(),
                )
            };
            let entries = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize) };
            for e in entries {
                let Some(name) = (unsafe { pwstr(e.lpServiceName) }) else { continue };
                let st = &e.ServiceStatusProcess;
                let config = match self.configs.get(&name) {
                    Some(c) => c.clone(),
                    None => {
                        let c = Arc::new(query_config(&scm, &name).unwrap_or_default());
                        self.configs.insert(name.clone(), c.clone());
                        c
                    }
                };
                out.push(ServiceInfo {
                    display_name: unsafe { pwstr(e.lpDisplayName) }.unwrap_or_else(|| name.clone()),
                    description: config.description.clone(),
                    state: ServiceState::from_raw(st.dwCurrentState.0),
                    start_type: config.start_type,
                    pid: st.dwProcessId,
                    path: config.path.clone(),
                    account: config.account.clone(),
                    can_stop: st.dwControlsAccepted & SERVICE_ACCEPT_STOP != 0,
                    shared: st.dwServiceType.0 & SERVICE_WIN32_SHARE_PROCESS.0 != 0,
                    name,
                });
            }
            match r {
                Ok(()) => break,
                // More entries: the next call continues from `resume`.
                Err(e) if e.code() == ERROR_MORE_DATA.to_hresult() => {
                    let words = (needed as usize).div_ceil(8) + 512;
                    if buf.len() < words {
                        buf.resize(words, 0);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        out.sort_by_cached_key(|s| s.display_name.to_lowercase());
        Ok(out)
    }

    /// Forgets a service's cached configuration (after changing it).
    pub fn invalidate(&mut self, name: &str) {
        self.configs.remove(name);
    }
}

fn start(scm: &Handle, name: &str) -> windows::core::Result<()> {
    let svc = open_service(scm, name, SERVICE_START)?;
    match unsafe { StartServiceW(svc.0, None) } {
        Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(()),
        r => r,
    }
}

/// Sends a stop request; with `wait`, blocks (up to 20 s) until stopped,
/// which a restart needs before it can start the service again.
fn stop(scm: &Handle, name: &str, wait: bool) -> windows::core::Result<()> {
    let svc = open_service(scm, name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    let mut status = SERVICE_STATUS::default();
    match unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut status) } {
        Err(e) if e.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult() => return Ok(()),
        r => r?,
    }
    if !wait {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let mut buf = [0u8; size_of::<SERVICE_STATUS_PROCESS>()];
        let mut needed = 0u32;
        unsafe { QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, Some(&mut buf), &mut needed) }?;
        let st = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<SERVICE_STATUS_PROCESS>()) };
        if st.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(windows::core::Error::new(windows::Win32::Foundation::ERROR_TIMEOUT.to_hresult(), "The service did not stop within 20 seconds"))
}

pub fn control(name: &str, action: ServiceAction) -> windows::core::Result<()> {
    let scm = open_scm(SC_MANAGER_CONNECT)?;
    match action {
        ServiceAction::Start => start(&scm, name),
        ServiceAction::Stop => stop(&scm, name, false),
        ServiceAction::Restart => {
            stop(&scm, name, true)?;
            start(&scm, name)
        }
    }
}

/// Changes the start type through the SCM, including the delayed-start flag
/// that separates "Automatic" from "Automatic (Delayed Start)".
pub fn set_start_type(name: &str, start: StartType) -> windows::core::Result<()> {
    let (code, delayed) = match start {
        StartType::Automatic => (2, Some(false)),
        StartType::AutomaticDelayed => (2, Some(true)),
        StartType::Manual => (3, None),
        StartType::Disabled => (4, None),
        StartType::Boot | StartType::System => return Ok(()), // drivers only
    };
    let scm = open_scm(SC_MANAGER_CONNECT)?;
    let svc = open_service(&scm, name, SERVICE_CHANGE_CONFIG)?;
    unsafe {
        ChangeServiceConfigW(
            svc.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            SERVICE_START_TYPE(code),
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }?;
    if let Some(delayed) = delayed {
        let info = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: BOOL::from(delayed) };
        unsafe {
            ChangeServiceConfig2W(
                svc.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                Some((&info as *const SERVICE_DELAYED_AUTO_START_INFO).cast()),
            )
        }?;
    }
    Ok(())
}
