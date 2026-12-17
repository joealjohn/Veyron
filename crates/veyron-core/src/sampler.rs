use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::System::Power::{CallNtPowerInformation, POWER_INFORMATION_LEVEL};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::{GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::w;

use crate::nt::{self, CoreTimes, ProcessBuffer, RawProcess};
use crate::cycles::{CycleClock, Stamp};
use crate::gpu::{AdapterUse, Gpu, GpuStat, ProcEngine};
use crate::meta::MetaStore;
use crate::paths::{self, DeviceMap};
use crate::{net, windows_of};

pub const HISTORY_LEN: usize = 60;

#[derive(Clone)]
pub struct ProcInfo {
    pub pid: u32,
    pub parent: u32,
    /// Creation time (FILETIME, 100 ns); orders parents before children.
    pub create: i64,
    pub name: String,
    pub threads: u32,
    pub handles: u32,
    pub cpu: f32, // % of the whole machine
    pub mem: u64, // working set
    pub disk_r: f64, // I/O bytes/s
    pub disk_w: f64,
    /// Busiest GPU engine share, percent, and that engine's type.
    pub gpu: f32,
    pub gpu_engine: Option<Arc<str>>,
    /// Resident GPU memory: adapter-local (dedicated) and system (shared).
    pub gpu_dedicated: u64,
    pub gpu_shared: u64,
    pub gpu_per_adapter: Vec<AdapterUse>,
    pub gpu_engines: Vec<ProcEngine>,
    pub has_window: bool,
    pub path: Option<Arc<str>>,
    pub description: Option<Arc<str>>,
    pub icon: Option<u32>,
    pub category: Category,
}

/// Task Manager's grouping: windowed apps, other user processes, and the
/// processes that belong to Windows itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    App,
    Background,
    Windows,
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub procs: Vec<ProcInfo>,
    pub cpu_total: f32,
    pub cores: Vec<f32>,
    /// "cycles" or "time": which counters CPU usage came from.
    pub cpu_source: &'static str,
    pub freq_mhz: u32,
    pub cpu_brand: String,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disk_r: f64,
    pub disk_w: f64,
    pub net_rx: f64,
    pub net_tx: f64,
    pub gpus: Vec<GpuStat>,
    pub threads: u64,
    pub handles: u64,
    pub uptime_s: u64,
    /// CPU package temperature, deg C, when PawnIO can read it (see cputemp).
    pub cpu_temp: Option<f32>,
}

#[derive(Default, Clone)]
pub struct History {
    pub cpu: VecDeque<f32>,
    pub mem: VecDeque<f32>,
    pub disk: VecDeque<f32>,
    pub net: VecDeque<f32>,
    pub cores: Vec<VecDeque<f32>>,
    pub gpus: Vec<VecDeque<f32>>,
    /// Per adapter: each engine's utilization, keyed by (physical index, node).
    pub gpu_engines: Vec<Vec<((u32, u32), VecDeque<f32>)>>,
    /// Per adapter: dedicated and shared memory in use, bytes.
    pub gpu_dedicated: Vec<VecDeque<f32>>,
    pub gpu_shared: Vec<VecDeque<f32>>,
}

pub struct Frame {
    pub snapshot: Snapshot,
    pub history: History,
}

fn push(q: &mut VecDeque<f32>, v: f32) {
    if q.len() >= HISTORY_LEN {
        q.pop_front();
    }
    q.push_back(v);
}

struct Prev {
    cpu: u64,
    cycles: u64,
    read: u64,
    write: u64,
    create: i64,
}
/// Facts about a process that never change while it runs.
struct Known {
    create: i64,
    path: Option<Arc<str>>,
    critical: bool,
}


struct Sampler {
    buf: ProcessBuffer,
    raw: Vec<RawProcess>,
    prev: HashMap<u32, Prev>,
    prev_cores: Vec<CoreTimes>,
    prev_net: (u64, u64),
    last: Instant,
    /// When the file-metadata cache was last pruned (see `MetaStore::retain`).
    meta_pruned: Instant,
    brand: String,
    known: HashMap<u32, Known>,
    devices: DeviceMap,
    store: Arc<MetaStore>,
    clock: Option<crate::clock::Clock>,
    gpu: Option<Gpu>,
    /// The PDH counters while a helper thread opens them: the first PDH
    /// use in a process loads Windows' counter database (~250 ms here), and
    /// the first process list should not wait for it.
    pdh: Option<std::sync::mpsc::Receiver<(Option<crate::clock::Clock>, Option<Gpu>)>>,
    cycle_clock: CycleClock,
    cpu_source: &'static str,
    history: History,
}

impl Sampler {
    fn new(store: Arc<MetaStore>) -> Self {
        let (pdh_tx, pdh_rx) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("veyron-pdh-open".into()).spawn(move || {
            let _ = pdh_tx.send((crate::clock::Clock::open(), Gpu::open()));
        });
        let devices = DeviceMap::new();
        let brand = cpu_brand();
        Self {
            pdh: Some(pdh_rx),
            buf: ProcessBuffer::new(),
            raw: Vec::new(),
            prev: HashMap::new(),
            prev_cores: nt::core_times(),
            prev_net: net::octets(),
            last: Instant::now(),
            meta_pruned: Instant::now(),
            brand,
            known: HashMap::new(),
            devices,
            store,
            clock: None,
            gpu: None,
            cycle_clock: CycleClock::default(),
            cpu_source: "time",
            history: History::default(),
        }
    }

    fn sample(&mut self) -> Snapshot {
        if let Some(rx) = &self.pdh {
            match rx.try_recv() {
                Ok((clock, gpu)) => {
                    (self.clock, self.gpu) = (clock, gpu);
                    self.pdh = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.pdh = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        // ---- GPU (one PDH collection for all processes and adapters) ----
        let (gpus, mut gpu_procs) = self.gpu.as_mut().map(|g| g.sample()).unwrap_or_default();
        let windows = windows_of::windowed_pids();

        // ---- clock, per-core times and processes, read back to back ----
        let stamp = Stamp::capture();
        let cores_now = nt::core_times();
        self.buf.query(&mut self.raw);
        let dt = self.last.elapsed().as_secs_f64().max(0.1);
        self.last = Instant::now();

        // Time counters: the fallback, and the check on the cycle clock.
        let (mut busy_t, mut all_t) = (0i64, 0i64);
        let mut cores: Vec<f32> = cores_now
            .iter()
            .zip(&self.prev_cores)
            .map(|(n, p)| {
                let total = (n.kernel + n.user) - (p.kernel + p.user);
                let idle = n.idle - p.idle;
                busy_t += (total - idle).max(0);
                all_t += total.max(0);
                if total <= 0 { 0.0 } else { ((total - idle) as f64 / total as f64 * 100.0).clamp(0.0, 100.0) as f32 }
            })
            .collect();
        self.prev_cores = cores_now;
        let ncpu = cores.len().max(1) as f64;
        let mut cpu_total = if all_t > 0 { (busy_t as f64 / all_t as f64 * 100.0) as f32 } else { 0.0 };
        let time_idle = (all_t > 0).then(|| 1.0 - busy_t as f64 / all_t as f64);

        // ---- processes ----
        let mut procs = Vec::with_capacity(self.raw.len());
        let mut cycle_deltas = Vec::with_capacity(self.raw.len());
        let mut process_cycles: u128 = 0;
        let mut next_prev = HashMap::with_capacity(self.raw.len());
        let (mut dr, mut dw, mut threads, mut handles) = (0.0, 0.0, 0u64, 0u64);
        for r in &self.raw {
            let (mut cpu, mut rr, mut ww, mut dc) = (0.0, 0.0, 0.0, 0u64);
            if let Some(p) = self.prev.get(&r.pid) {
                if p.create == r.create_time {
                    cpu = (r.cpu_time_100ns.saturating_sub(p.cpu) as f64 / (dt * 1e7 * ncpu) * 100.0) as f32;
                    rr = r.read_bytes.saturating_sub(p.read) as f64 / dt;
                    ww = r.write_bytes.saturating_sub(p.write) as f64 / dt;
                    dc = r.cycles.saturating_sub(p.cycles);
                }
            }
            if r.pid != 0 {
                dr += rr;
                dw += ww;
                process_cycles += dc as u128;
            }
            cycle_deltas.push(dc);
            threads += r.threads as u64;
            handles += r.handles as u64;
            next_prev.insert(
                r.pid,
                Prev { cpu: r.cpu_time_100ns, cycles: r.cycles, read: r.read_bytes, write: r.write_bytes, create: r.create_time },
            );
            // Path and criticality are fixed for a process's lifetime: look
            // them up once per (pid, start time), not every second.
            let stale = self.known.get(&r.pid).is_none_or(|k| k.create != r.create_time);
            if stale {
                let path = paths::nt_image_path(r.pid).map(|nt| Arc::<str>::from(self.devices.to_win32(&nt)));
                let critical = r.pid > 4 && paths::is_critical(r.pid);
                self.known.insert(r.pid, Known { create: r.create_time, path, critical });
            }
            let known = &self.known[&r.pid];
            let meta = known.path.as_deref().and_then(|p| self.store.get_or_request(p));
            let has_window = windows.contains(&r.pid);
            let g = gpu_procs.remove(&r.pid).unwrap_or_default();
            let category = if has_window {
                Category::App
            } else if known.critical
                || known.path.is_none()
                || known.path.as_deref().is_some_and(paths::is_system_exe)
            {
                Category::Windows
            } else {
                Category::Background
            };
            procs.push(ProcInfo {
                pid: r.pid,
                parent: r.parent,
                create: r.create_time,
                name: r.name.clone(),
                threads: r.threads,
                handles: r.handles,
                cpu,
                mem: r.working_set,
                disk_r: rr,
                disk_w: ww,
                gpu: g.util,
                gpu_engine: g.engine,
                gpu_dedicated: g.dedicated,
                gpu_shared: g.shared,
                gpu_per_adapter: g.per_adapter,
                gpu_engines: g.engines,
                has_window,
                path: known.path.clone(),
                description: meta.as_ref().and_then(|m| m.description.clone()),
                icon: meta.as_ref().and_then(|m| m.icon),
                category,
            });
        }
        self.prev = next_prev;

        // Cycle accounting replaces the time figures once its clock is trusted.
        self.cpu_source = "time";
        if let Some(stamp) = stamp
            && let Some(u) = self.cycle_clock.usage(stamp, time_idle, process_cycles)
            && u.cores.len() == cores.len()
        {
            cpu_total = u.total;
            cores = u.cores;
            for (p, &dc) in procs.iter_mut().zip(&cycle_deltas) {
                p.cpu = (dc as f64 / u.capacity * 100.0).clamp(0.0, 100.0) as f32;
            }
            self.cpu_source = "cycles";
        }

        // Forget processes that have exited.
        self.known.retain(|pid, _| self.prev.contains_key(pid));
        if self.meta_pruned.elapsed() >= Duration::from_secs(60) {
            self.meta_pruned = Instant::now();
            let live: HashSet<&str> = self.known.values().filter_map(|k| k.path.as_deref()).collect();
            self.store.retain(|p| live.contains(p));
        }

        // ---- memory / net ----
        let mut ms = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        let _ = unsafe { GlobalMemoryStatusEx(&mut ms) };
        let n = net::octets();
        let rx = n.0.saturating_sub(self.prev_net.0) as f64 / dt;
        let tx = n.1.saturating_sub(self.prev_net.1) as f64 / dt;
        self.prev_net = n;

        let snap = Snapshot {
            procs,
            cpu_total,
            cores,
            cpu_source: self.cpu_source,
            freq_mhz: self.clock.as_mut().and_then(|c| c.sample()).unwrap_or_else(cpu_mhz),
            cpu_brand: self.brand.clone(),
            mem_used: ms.ullTotalPhys - ms.ullAvailPhys,
            mem_total: ms.ullTotalPhys,
            disk_r: dr,
            disk_w: dw,
            net_rx: rx,
            net_tx: tx,
            gpus,
            threads,
            handles,
            uptime_s: unsafe { GetTickCount64() } / 1000,
            cpu_temp: crate::cputemp::read(),
        };

        let h = &mut self.history;
        push(&mut h.cpu, snap.cpu_total);
        push(&mut h.mem, snap.mem_used as f32 / snap.mem_total.max(1) as f32 * 100.0);
        push(&mut h.disk, (snap.disk_r + snap.disk_w) as f32);
        push(&mut h.net, (snap.net_rx + snap.net_tx) as f32);
        if h.cores.len() != snap.cores.len() {
            h.cores = vec![VecDeque::new(); snap.cores.len()];
        }
        if h.gpus.len() != snap.gpus.len() {
            h.gpus = vec![VecDeque::new(); snap.gpus.len()];
        }
        if h.gpu_engines.len() != snap.gpus.len() {
            h.gpu_engines = vec![Vec::new(); snap.gpus.len()];
            h.gpu_dedicated = vec![VecDeque::new(); snap.gpus.len()];
            h.gpu_shared = vec![VecDeque::new(); snap.gpus.len()];
        }
        for (k, g) in snap.gpus.iter().enumerate() {
            push(&mut h.gpu_dedicated[k], g.dedicated_used as f32);
            push(&mut h.gpu_shared[k], g.shared_used as f32);
            for e in &g.engines {
                let key = (e.phys, e.node);
                match h.gpu_engines[k].iter_mut().find(|(id, _)| *id == key) {
                    Some((_, q)) => push(q, e.util),
                    None => h.gpu_engines[k].push((key, VecDeque::from([e.util]))),
                }
            }
        }
        for (q, g) in h.gpus.iter_mut().zip(&snap.gpus) {
            push(q, g.util);
        }
        for (q, v) in h.cores.iter_mut().zip(&snap.cores) {
            push(q, *v);
        }
        snap
    }
}

/// The newest frame, for the UI to take when it next draws. A slot rather
/// than a queue: while the window is hidden nothing piles up, and the UI
/// never works through stale frames.
#[derive(Default)]
pub struct FrameSlot {
    frame: std::sync::Mutex<Option<Frame>>,
    /// The newest readings, for the tray tooltip and the monitors, which
    /// must not take the UI's frame.
    readings: std::sync::Mutex<Readings>,
}

/// The headline numbers of one sample.
#[derive(Clone, Copy, Default, Debug)]
pub struct Readings {
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    /// The busiest GPU's utilization (as Task Manager's GPU column).
    pub gpu: f32,
    pub disk_r: f64,
    pub disk_w: f64,
    pub net_rx: f64,
    pub net_tx: f64,
    pub cpu_temp: Option<f32>,
}

/// Set while a desktop or taskbar monitor is shown: sampling then keeps
/// its normal rate while the window is hidden, so the monitor stays live.
pub static MONITORS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl FrameSlot {
    pub fn take(&self) -> Option<Frame> {
        self.frame.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
    }

    /// Blocks up to `timeout` for the next frame (examples and tools).
    pub fn wait(&self, timeout: std::time::Duration) -> Option<Frame> {
        let end = std::time::Instant::now() + timeout;
        loop {
            if let Some(f) = self.take() {
                return Some(f);
            }
            if std::time::Instant::now() >= end {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    pub fn summary(&self) -> (f32, u64, u64) {
        let r = self.readings();
        (r.cpu, r.mem_used, r.mem_total)
    }

    pub fn readings(&self) -> Readings {
        *self.readings.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn put(&self, f: Frame) {
        let s = &f.snapshot;
        *self.readings.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Readings {
            cpu: s.cpu_total,
            mem_used: s.mem_used,
            mem_total: s.mem_total,
            gpu: s.gpus.iter().map(|g| g.util).fold(0.0, f32::max),
            disk_r: s.disk_r,
            disk_w: s.disk_w,
            net_rx: s.net_rx,
            net_tx: s.net_tx,
            cpu_temp: s.cpu_temp,
        };
        *self.frame.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(f);
    }
}

/// Set while the window is hidden in the notification area: sampling then
/// slows to Argus's background rate (5 s) unless the interval is longer.
pub static HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Working-set cap in MB (0 = off). Set from Settings ("Keep memory low").
pub static MEMORY_CAP_MB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(48);

/// Sampling interval, changed from Settings while Veyron runs (ms).
pub static INTERVAL_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1000);

fn interval() -> Duration {
    let ms = INTERVAL_MS.load(std::sync::atomic::Ordering::Relaxed).clamp(250, 10_000);
    let hidden = HIDDEN.load(std::sync::atomic::Ordering::Relaxed) && !MONITORS.load(std::sync::atomic::Ordering::Relaxed);
    Duration::from_millis(if hidden { ms.max(5000) } else { ms })
}

/// Run sampling on a worker thread once per interval (1 s by default). `wake` is called after
/// each frame (e.g. `ctx.request_repaint()`), so the UI sleeps between samples.
/// Also returns the metadata store, which the UI asks for icon pixels.
pub fn spawn_sampler(wake: impl Fn() + Send + 'static) -> (Arc<FrameSlot>, Arc<MetaStore>) {
    let slot = Arc::new(FrameSlot::default());
    let tx = slot.clone();
    let store = MetaStore::new();
    let sampler_store = store.clone();
    std::thread::Builder::new()
        .name("veyron-sampler".into())
        .spawn(move || {
            let mut s = Sampler::new(sampler_store);
            let mut recorder = crate::history::Recorder::default();
            let me = std::process::id();
            let mut last_trim = Instant::now();
            crate::actions::dev_mark("sampler-ready");
            std::thread::sleep(Duration::from_millis(300));
            loop {
                // A bug in one sample skips that second instead of ending the thread.
                let Ok(snapshot) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.sample())) else {
                    std::thread::sleep(interval());
                    continue;
                };
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| recorder.add(&snapshot)));
                if s.history.cpu.len() <= 1 {
                    crate::actions::dev_mark("first-sample");
                }
                // Memory cap: when Veyron's own working set passes the cap, hand
                // pages back to Windows (they return from the standby list
                // cheaply if touched again). At most every 10 s, so a page that
                // really needs more memory never thrashes.
                let cap = MEMORY_CAP_MB.load(std::sync::atomic::Ordering::Relaxed) * 1048576;
                if cap > 0
                    && last_trim.elapsed() >= Duration::from_secs(10)
                    && snapshot.procs.iter().find(|p| p.pid == me).is_some_and(|p| p.mem > cap)
                {
                    last_trim = Instant::now();
                    crate::actions::trim_own_memory();
                }
                tx.put(Frame { snapshot, history: s.history.clone() });
                wake();
                std::thread::sleep(interval());
            }
        })
        .expect("spawn sampler");
    (slot, store)
}

fn cpu_mhz() -> u32 {
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct ProcPower {
        number: u32,
        max_mhz: u32,
        current_mhz: u32,
        mhz_limit: u32,
        max_idle: u32,
        cur_idle: u32,
    }
    let mut out = [ProcPower::default(); 256];
    let st = unsafe {
        CallNtPowerInformation(
            POWER_INFORMATION_LEVEL(11), // ProcessorInformation
            None,
            0,
            Some(out.as_mut_ptr() as *mut c_void),
            std::mem::size_of_val(&out) as u32,
        )
    };
    if st.0 < 0 { 0 } else { out[0].current_mhz }
}

fn cpu_brand() -> String {
    let mut buf = [0u16; 128];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if err.0 != 0 {
        return String::new();
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}
