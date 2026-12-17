//! CPU package temperature through PawnIO, the signed driver that Argus
//! and LibreHardwareMonitor use. Windows exposes no CPU temperature to
//! programs; it lives in model-specific registers (Intel) or the SMU
//! (AMD), which only a kernel driver can read. PawnIO runs small verified
//! modules that allow just a fixed list of reads; Veyron embeds two
//! (unmodified, LGPL-2.1, see assets/pawnio):
//!
//! - Intel (`IntelMSR`): package temperature = TjMax (IA32_TEMPERATURE_TARGET
//!   0x1A2, bits 23:16) minus the digital readout of
//!   IA32_PACKAGE_THERM_STATUS (0x1B1, bits 22:16), per the Intel SDM.
//! - AMD Zen, families 17h to 1Ah (`AMDFamily17`): Tctl from the SMN
//!   register THM_TCON_CUR_TMP (0x59800): bits 31:21 in 1/8 °C, less 49 °C
//!   when the range-select bit 19 is set. Read under the shared
//!   `Global\Access_PCI` mutex, as hardware tools agree to.
//!
//! The driver only opens for administrators, so without administrator
//! rights this reports why instead. A failure is remembered and retried
//! after a minute; nothing here can stop sampling.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{HRESULT, PCSTR, PCWSTR, s};

static INTEL_MSR: &[u8] = include_bytes!("../assets/pawnio/IntelMSR.bin");
static AMD_17: &[u8] = include_bytes!("../assets/pawnio/AMDFamily17.bin");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Not tried yet.
    Pending,
    Ok,
    /// The PawnIO driver is not installed.
    NotInstalled,
    NeedsAdmin,
    /// A CPU these modules do not cover (ARM, older AMD, other vendors).
    Unsupported,
    Failed(String),
}

impl Status {
    pub fn describe(&self) -> &str {
        match self {
            Status::Pending => "Starting…",
            Status::Ok => "Reading",
            Status::NotInstalled => "Needs the PawnIO driver",
            Status::NeedsAdmin => "Run as administrator to read it",
            Status::Unsupported => "Not available for this processor",
            Status::Failed(m) => m,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Intel,
    Amd,
}

type OpenFn = unsafe extern "system" fn(*mut HANDLE) -> HRESULT;
type LoadFn = unsafe extern "system" fn(HANDLE, *const u8, usize) -> HRESULT;
type ExecFn = unsafe extern "system" fn(HANDLE, PCSTR, *const u64, usize, *mut u64, usize, *mut usize) -> HRESULT;
type CloseFn = unsafe extern "system" fn(HANDLE) -> HRESULT;

struct Reader {
    _lib: HMODULE,
    handle: HANDLE,
    exec: ExecFn,
    close: CloseFn,
    kind: Kind,
    tjmax: f32,
    pci_mutex: Option<HANDLE>,
}

// The handle and function pointers are only used under the mutex below.
unsafe impl Send for Reader {}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.close)(self.handle);
            if let Some(m) = self.pci_mutex {
                let _ = CloseHandle(m);
            }
        }
    }
}

struct State {
    reader: Option<Reader>,
    status: Status,
    retry_at: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { reader: None, status: Status::Pending, retry_at: None });

/// For the UI: never waits on the sampler or the opening thread; while
/// either holds the state it reports Pending.
pub fn status() -> Status {
    STATE.try_lock().map(|s| s.status.clone()).unwrap_or(Status::Pending)
}

/// Whether the PawnIO driver's library is installed.
pub fn installed() -> bool {
    library_path().is_some_and(|p| p.exists())
}

/// PawnIOLib.dll from PawnIO's install folder (the uninstall entry's
/// InstallLocation, else %ProgramFiles%\PawnIO). Only an absolute path in
/// an administrator-only folder is loaded, never one found by searching.
fn library_path() -> Option<std::path::PathBuf> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let mut buf = [0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO"),
            windows::core::w!("InstallLocation"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let dir = if r.is_ok() {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
        std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n]).trim().trim_matches('"'))
    } else {
        std::path::PathBuf::from(std::env::var_os("ProgramFiles")?).join("PawnIO")
    };
    if !dir.is_absolute() {
        return None;
    }
    Some(dir.join("PawnIOLib.dll"))
}

fn cpu_kind() -> Option<Kind> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let v = __cpuid(0);
        let mut vendor = [0u8; 12];
        vendor[0..4].copy_from_slice(&v.ebx.to_le_bytes());
        vendor[4..8].copy_from_slice(&v.edx.to_le_bytes());
        vendor[8..12].copy_from_slice(&v.ecx.to_le_bytes());
        let f = __cpuid(1).eax;
        let family = ((f >> 8) & 0xF) + if (f >> 8) & 0xF == 0xF { (f >> 20) & 0xFF } else { 0 };
        match &vendor {
            b"GenuineIntel" => Some(Kind::Intel),
            b"AuthenticAMD" if (0x17..=0x1A).contains(&family) => Some(Kind::Amd),
            _ => None,
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        None
    }
}

fn hr(h: HRESULT) -> Result<(), String> {
    if h.is_ok() { Ok(()) } else { Err(format!("PawnIO error {:#010x}", h.0)) }
}

fn open() -> Result<Reader, Status> {
    let kind = cpu_kind().ok_or(Status::Unsupported)?;
    let path = library_path().filter(|p| p.exists()).ok_or(Status::NotInstalled)?;
    if !crate::system::is_elevated() {
        return Err(Status::NeedsAdmin);
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide_z();
    let lib = unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|e| Status::Failed(format!("Could not load PawnIO: {}", e.message())))?;
    let get = |name: PCSTR| unsafe { GetProcAddress(lib, name) };
    let (Some(o), Some(l), Some(x), Some(c)) = (get(s!("pawnio_open")), get(s!("pawnio_load")), get(s!("pawnio_execute")), get(s!("pawnio_close"))) else {
        return Err(Status::Failed("This PawnIO version is not supported".into()));
    };
    // SAFETY: the signatures are PawnIOLib.h's (HRESULT, STDAPICALLTYPE).
    let (open, load, exec, close): (OpenFn, LoadFn, ExecFn, CloseFn) = unsafe { (std::mem::transmute(o), std::mem::transmute(l), std::mem::transmute(x), std::mem::transmute(c)) };
    let mut handle = HANDLE::default();
    unsafe { hr(open(&mut handle)) }.map_err(|_| Status::Failed("The PawnIO driver is not running".into()))?;
    let blob = if kind == Kind::Intel { INTEL_MSR } else { AMD_17 };
    if let Err(e) = unsafe { hr(load(handle, blob.as_ptr(), blob.len())) } {
        unsafe {
            let _ = close(handle);
        }
        return Err(Status::Failed(e));
    }
    let pci_mutex = if kind == Kind::Amd {
        unsafe { windows::Win32::System::Threading::CreateMutexW(None, false, windows::core::w!(r"Global\Access_PCI")) }.ok()
    } else {
        None
    };
    let mut r = Reader { _lib: lib, handle, exec, close, kind, tjmax: 100.0, pci_mutex };
    if kind == Kind::Intel {
        // TjMax, bits 23:16; 0 means not reported (100 °C is the usual value).
        let target = r.call(s!("ioctl_read_msr"), 0x1A2).map_err(Status::Failed)?;
        let t = ((target >> 16) & 0xFF) as f32;
        if t > 0.0 {
            r.tjmax = t;
        }
    }
    Ok(r)
}

trait WideZ {
    fn encode_wide_z(&self) -> Vec<u16>;
}
impl WideZ for std::ffi::OsStr {
    fn encode_wide_z(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain([0]).collect()
    }
}

impl Reader {
    fn call(&mut self, name: PCSTR, arg: u64) -> Result<u64, String> {
        let input = [arg];
        let mut out = [0u64; 1];
        let mut n = 0usize;
        unsafe { hr((self.exec)(self.handle, name, input.as_ptr(), 1, out.as_mut_ptr(), 1, &mut n)) }?;
        if n < 1 {
            return Err("PawnIO returned nothing".into());
        }
        Ok(out[0])
    }

    fn read(&mut self) -> Result<f32, String> {
        match self.kind {
            Kind::Intel => {
                let v = self.call(s!("ioctl_read_msr"), 0x1B1)?;
                let readout = ((v >> 16) & 0x7F) as f32;
                Ok(self.tjmax - readout)
            }
            Kind::Amd => {
                use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
                use windows::Win32::System::Threading::{ReleaseMutex, WaitForSingleObject};
                let m = self.pci_mutex;
                if let Some(m) = m {
                    let w = unsafe { WaitForSingleObject(m, 50) };
                    if w != WAIT_OBJECT_0 && w != WAIT_ABANDONED {
                        return Err("Another program is using the sensors".into());
                    }
                }
                let v = self.call(s!("ioctl_read_smn"), 0x0005_9800);
                if let Some(m) = m {
                    unsafe {
                        let _ = ReleaseMutex(m);
                    }
                }
                let v = v? as u32;
                let mut t = ((v >> 21) & 0x7FF) as f32 / 8.0;
                if v & (1 << 19) != 0 {
                    t -= 49.0;
                }
                Ok(t)
            }
        }
    }
}


/// Set while a thread is opening the driver, so only one tries at a time.
static OPENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The CPU package temperature in °C, or `None` (see `status`). Never
/// waits: opening the driver (loading PawnIOLib and its module, which can
/// take a while on a cold start) runs on its own thread, and samples read
/// `None` until it is ready. Once open, one driver call per sample.
pub fn read() -> Option<f32> {
    use std::sync::atomic::Ordering;
    let mut st = STATE.try_lock().ok()?;
    if st.reader.is_none() {
        if st.retry_at.is_some_and(|t| Instant::now() < t) || OPENING.swap(true, Ordering::AcqRel) {
            return None;
        }
        drop(st);
        let spawned = std::thread::Builder::new().name("cputemp-open".into()).spawn(|| {
            let r = open();
            let mut st = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match r {
                Ok(r) => {
                    st.reader = Some(r);
                    st.status = Status::Ok;
                }
                Err(e) => {
                    st.status = e;
                    st.retry_at = Some(Instant::now() + Duration::from_secs(60));
                }
            }
            OPENING.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            OPENING.store(false, Ordering::Release);
        }
        return None;
    }
    let r = st.reader.as_mut()?;
    match r.read() {
        // Outside any real range: a bad read, not a temperature.
        Ok(t) if (1.0..=150.0).contains(&t) => Some(t),
        Ok(_) => None,
        Err(e) => {
            st.reader = None;
            st.status = Status::Failed(e);
            st.retry_at = Some(Instant::now() + Duration::from_secs(60));
            None
        }
    }
}
