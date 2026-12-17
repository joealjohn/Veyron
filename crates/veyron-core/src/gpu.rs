//! GPU usage from the `GPU Engine`, `GPU Process Memory` and `GPU Adapter
//! Memory` performance counters, the data Task Manager's GPU columns read.
//! Windows publishes them for every process to standard users, and one PDH
//! collection per sample covers all processes and adapters.
//!
//! Instance names carry the owner:
//! `pid_1234_luid_0x00000000_0x0000D1F3_phys_0_eng_3_engtype_VideoDecode`.
//! A process's GPU figure is its busiest engine, and an adapter's is its
//! busiest engine summed over processes, as in Task Manager.

use std::collections::HashMap;
use std::sync::Arc;

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

/// One real (non-software) adapter, as DXGI lists it.
#[derive(Clone, Debug)]
pub struct Adapter {
    pub luid: u64,
    pub name: String,
    pub dedicated_total: u64,
    pub shared_total: u64,
    /// Integrated GPU with unified memory: Windows groups all of its memory,
    /// system memory included, as "local" and the non-local group is empty.
    pub unified: bool,
    pub vendor: &'static str,
    /// User-mode driver version, e.g. "32.0.15.6094".
    pub driver: Option<String>,
}

/// Whether the adapter's non-local segment group is empty, read with the
/// same kernel query (`KMTQAITYPE_GETSEGMENTGROUPSIZE`) that Argus uses.
fn is_unified(luid: LUID) -> bool {
    use windows::Wdk::Graphics::Direct3D::{
        D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, D3DKMT_SEGMENTGROUPSIZEINFO,
        D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, KMTQAITYPE_GETSEGMENTGROUPSIZE,
    };
    let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
    if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_err() {
        return false;
    }
    let mut groups = D3DKMT_SEGMENTGROUPSIZEINFO::default();
    let mut q = D3DKMT_QUERYADAPTERINFO {
        hAdapter: open.hAdapter,
        Type: KMTQAITYPE_GETSEGMENTGROUPSIZE,
        pPrivateDriverData: (&mut groups as *mut D3DKMT_SEGMENTGROUPSIZEINFO).cast(),
        PrivateDriverDataSize: size_of::<D3DKMT_SEGMENTGROUPSIZEINFO>() as u32,
    };
    let ok = unsafe { D3DKMTQueryAdapterInfo(&mut q) }.is_ok();
    unsafe {
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter });
    }
    ok && groups.NonLocalMemory == 0
}

#[derive(Clone, Debug, Default)]
pub struct GpuStat {
    pub name: String,
    pub util: f32,
    pub dedicated_used: u64,
    pub dedicated_total: u64,
    pub shared_used: u64,
    pub shared_total: u64,
    pub vendor: &'static str,
    pub driver: Option<String>,
    pub unified: bool,
    /// Every engine this adapter has used since start, in node order, with
    /// its utilization this sample (all processes summed).
    pub engines: Vec<EngineStat>,
}

/// One engine node of an adapter (3D, Copy, Video Decode, ...).
#[derive(Clone, Debug)]
pub struct EngineStat {
    pub phys: u32,
    pub node: u32,
    pub name: Arc<str>,
    pub util: f32,
}

/// A process's share of one engine, by full identity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcEngine {
    pub adapter: usize,
    pub phys: u32,
    pub node: u32,
    pub util: f32,
}

/// `VideoDecode` -> `Video Decode`; numbered types such as `Compute_1` keep
/// their number ("Compute 1").
fn pretty_engine(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 4);
    let mut prev_lower = false;
    for c in raw.chars() {
        if c == '_' {
            out.push(' ');
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower {
            out.push(' ');
        }
        prev_lower = c.is_ascii_lowercase();
        out.push(c);
    }
    if out.is_empty() { "Engine".into() } else { out }
}

fn vendor_name(id: u32) -> &'static str {
    match id {
        0x10DE => "NVIDIA",
        0x1002 | 0x1022 => "AMD",
        0x8086 => "Intel",
        0x5143 => "Qualcomm",
        0x1414 => "Microsoft",
        _ => "",
    }
}

/// The user-mode driver version DXGI reports for the adapter.
/// The adapter's `DriverVersion`, read from its driver key through the
/// kernel thunk. `IDXGIAdapter::CheckInterfaceSupport` gives the same
/// number but loads the Direct3D user-mode driver and its shader compiler
/// (well over 100 MB on NVIDIA + Intel) just to answer.
fn driver_version(luid: LUID) -> Option<String> {
    use windows::Wdk::Graphics::Direct3D::{
        D3DDDI_QUERYREGISTRY_ADAPTERKEY, D3DDDI_QUERYREGISTRY_INFO, D3DDDI_QUERYREGISTRY_STATUS_SUCCESS, D3DKMT_CLOSEADAPTER,
        D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo,
        KMTQAITYPE_QUERYREGISTRY,
    };
    const REG_SZ: u32 = 1;
    let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
    if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_err() {
        return None;
    }
    // The string follows the struct in place of its one-element output array.
    let mut buf = vec![0u64; (size_of::<D3DDDI_QUERYREGISTRY_INFO>() + 512).div_ceil(8)];
    let info = buf.as_mut_ptr().cast::<D3DDDI_QUERYREGISTRY_INFO>();
    unsafe {
        (*info).QueryType = D3DDDI_QUERYREGISTRY_ADAPTERKEY;
        (*info).ValueType = REG_SZ;
        for (d, s) in (*info).ValueName.iter_mut().zip("DriverVersion".encode_utf16()) {
            *d = s;
        }
    }
    let mut q = D3DKMT_QUERYADAPTERINFO {
        hAdapter: open.hAdapter,
        Type: KMTQAITYPE_QUERYREGISTRY,
        pPrivateDriverData: info.cast(),
        PrivateDriverDataSize: (buf.len() * 8) as u32,
    };
    let ok = unsafe { D3DKMTQueryAdapterInfo(&mut q) }.is_ok();
    unsafe {
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter });
    }
    let info = unsafe { &*info };
    if !ok || info.Status != D3DDDI_QUERYREGISTRY_STATUS_SUCCESS {
        return None;
    }
    let at = std::mem::offset_of!(D3DDDI_QUERYREGISTRY_INFO, Anonymous);
    let room = (buf.len() * 8 - at) / 2;
    let len = (info.OutputValueSize as usize / 2).min(room);
    let s = unsafe { std::slice::from_raw_parts((buf.as_ptr() as *const u8).add(at).cast::<u16>(), len) };
    let end = s.iter().position(|&c| c == 0).unwrap_or(len);
    let v = String::from_utf16_lossy(&s[..end]);
    (!v.is_empty()).then_some(v)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AdapterUse {
    pub adapter: usize,
    pub util: f32,
    pub dedicated: u64,
}

impl ProcessGpu {
    fn on(&mut self, adapter: usize) -> &mut AdapterUse {
        let at = match self.per_adapter.iter().position(|a| a.adapter == adapter) {
            Some(at) => at,
            None => {
                self.per_adapter.push(AdapterUse { adapter, ..Default::default() });
                self.per_adapter.len() - 1
            }
        };
        &mut self.per_adapter[at]
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProcessGpu {
    pub util: f32,
    pub engine: Option<Arc<str>>,
    pub dedicated: u64,
    pub shared: u64,
    /// Per adapter (index into the adapter list): busiest engine share and
    /// dedicated memory there. Only adapters the process uses.
    pub per_adapter: Vec<AdapterUse>,
    /// Utilization per engine (full identity), so groups can sum processes
    /// per engine and then take the busiest, as Argus does.
    pub engines: Vec<ProcEngine>,
}

/// Adapter LUIDs in D3DKMT enumeration order: the order Windows Task Manager
/// numbers GPU 0, GPU 1 by (Argus #516 and #602; DXGI's order puts the GPU
/// driving the main display first and differs on hybrid laptops).
fn kmt_order() -> Vec<u64> {
    use windows::Wdk::Graphics::Direct3D::{D3DKMT_ADAPTERINFO, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2, D3DKMTCloseAdapter, D3DKMTEnumAdapters2};
    let mut e = D3DKMT_ENUMADAPTERS2 { NumAdapters: 0, pAdapters: std::ptr::null_mut() };
    if unsafe { D3DKMTEnumAdapters2(&mut e) }.is_err() || e.NumAdapters == 0 {
        return Vec::new();
    }
    let mut list = vec![D3DKMT_ADAPTERINFO::default(); e.NumAdapters as usize + 4];
    e.NumAdapters = list.len() as u32;
    e.pAdapters = list.as_mut_ptr();
    if unsafe { D3DKMTEnumAdapters2(&mut e) }.is_err() {
        return Vec::new();
    }
    let n = (e.NumAdapters as usize).min(list.len());
    list[..n]
        .iter()
        .map(|a| {
            unsafe {
                let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter });
            }
            ((a.AdapterLuid.HighPart as u32 as u64) << 32) | a.AdapterLuid.LowPart as u64
        })
        .collect()
}

/// Adapters numbered as Windows Task Manager numbers them (D3DKMT order;
/// DXGI order if that is unavailable), without the Microsoft Basic Render
/// Driver and other software renderers.
pub fn adapters() -> Vec<Adapter> {
    let mut out = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return out };
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        let Ok(d) = (unsafe { adapter.GetDesc1() }) else { continue };
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let luid = ((d.AdapterLuid.HighPart as u32 as u64) << 32) | d.AdapterLuid.LowPart as u64;
        if out.iter().any(|a: &Adapter| a.luid == luid) {
            continue;
        }
        let end = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
        out.push(Adapter {
            luid,
            name: String::from_utf16_lossy(&d.Description[..end]).trim().to_string(),
            dedicated_total: d.DedicatedVideoMemory as u64,
            shared_total: d.SharedSystemMemory as u64,
            unified: is_unified(d.AdapterLuid),
            vendor: vendor_name(d.VendorId),
            driver: driver_version(d.AdapterLuid),
        });
    }
    let order = kmt_order();
    // Unknown to D3DKMT (should not happen): after the known ones, in DXGI order.
    out.sort_by_key(|a| order.iter().position(|l| *l == a.luid).unwrap_or(usize::MAX));
    out
}

/// What an instance name says: optional pid, adapter LUID, optional engine.
struct Instance<'a> {
    pid: Option<u32>,
    luid: u64,
    phys: u32,
    engine: Option<(u32, &'a str)>,
}

fn parse(s: &str) -> Option<Instance<'_>> {
    let (pid, rest) = match s.strip_prefix("pid_") {
        Some(r) => {
            let (pid, r) = r.split_once('_')?;
            (Some(pid.parse().ok()?), r)
        }
        None => (None, s),
    };
    let rest = rest.strip_prefix("luid_0x")?;
    let (high, rest) = rest.split_once("_0x")?;
    let (low, rest) = rest.split_once('_')?;
    let luid = (u64::from_str_radix(high, 16).ok()? << 32) | u64::from_str_radix(low, 16).ok()?;
    let rest = rest.strip_prefix("phys_")?;
    let (phys, rest) = match rest.split_once('_') {
        Some((p, r)) => (p, Some(r)),
        None => (rest, None),
    };
    let engine = match rest {
        Some(r) => {
            let (node, kind) = r.strip_prefix("eng_")?.split_once("_engtype_")?;
            Some((node.parse().ok()?, kind))
        }
        None => None,
    };
    Some(Instance { pid, luid, phys: phys.parse().ok()?, engine })
}

pub struct Gpu {
    query: PDH_HQUERY,
    engines: PDH_HCOUNTER,
    proc_local: PDH_HCOUNTER,
    proc_non_local: PDH_HCOUNTER,
    proc_committed: PDH_HCOUNTER,
    adapter_dedicated: PDH_HCOUNTER,
    adapter_shared: PDH_HCOUNTER,
    buf: Vec<u64>,
    pub adapters: Vec<Adapter>,
    /// Engines each adapter has used since start (per adapter, node order).
    engines_seen: Vec<Vec<EngineStat>>,
}

// Used only from the sampler thread that owns it.
unsafe impl Send for Gpu {}

impl Gpu {
    pub fn open() -> Option<Self> {
        let adapters = adapters();
        if adapters.is_empty() {
            return None;
        }
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let add = |path: PCWSTR| -> PDH_HCOUNTER {
                let mut c = PDH_HCOUNTER::default();
                if PdhAddEnglishCounterW(query, path, 0, &mut c) != 0 {
                    return PDH_HCOUNTER::default();
                }
                c
            };
            let engines = add(w!(r"\GPU Engine(*)\Utilization Percentage"));
            if engines.is_invalid() {
                PdhCloseQuery(query);
                return None;
            }
            let gpu = Self {
                query,
                engines,
                proc_local: add(w!(r"\GPU Process Memory(*)\Local Usage")),
                proc_non_local: add(w!(r"\GPU Process Memory(*)\Non Local Usage")),
                proc_committed: add(w!(r"\GPU Process Memory(*)\Dedicated Usage")),
                adapter_dedicated: add(w!(r"\GPU Adapter Memory(*)\Dedicated Usage")),
                adapter_shared: add(w!(r"\GPU Adapter Memory(*)\Shared Usage")),
                buf: Vec::new(),
                engines_seen: vec![Vec::new(); adapters.len()],
                adapters,
            };
            // Utilization is a rate: prime it so the first real sample has a baseline.
            PdhCollectQueryData(query);
            Some(gpu)
        }
    }

    /// Calls `f(instance, value)` for every valid instance of a wildcard counter.
    fn each(buf: &mut Vec<u64>, counter: PDH_HCOUNTER, positive_only: bool, mut f: impl FnMut(&str, f64)) {
        if counter.is_invalid() {
            return;
        }
        for _ in 0..3 {
            let (mut size, mut count) = (0u32, 0u32);
            let st = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None) };
            if st != PDH_MORE_DATA {
                return;
            }
            let words = (size as usize).div_ceil(8) + 64;
            if buf.len() < words {
                buf.resize(words, 0);
            }
            let mut size = (buf.len() * 8) as u32;
            let st = unsafe {
                PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(buf.as_mut_ptr().cast()))
            };
            if st == PDH_MORE_DATA {
                continue; // instances appeared between the two calls
            }
            if st != 0 {
                return;
            }
            let items = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, count as usize) };
            for it in items {
                if it.FmtValue.CStatus > PDH_CSTATUS_NEW_DATA {
                    continue;
                }
                let v = unsafe { it.FmtValue.Anonymous.doubleValue };
                if !v.is_finite() || (positive_only && v <= 0.0) {
                    continue;
                }
                let name = String::from_utf16_lossy(unsafe { it.szName.as_wide() });
                f(&name, v);
            }
            return;
        }
    }

    pub fn sample(&mut self) -> (Vec<GpuStat>, HashMap<u32, ProcessGpu>) {
        let mut procs: HashMap<u32, ProcessGpu> = HashMap::new();
        let mut stats: Vec<GpuStat> = self
            .adapters
            .iter()
            .map(|a| GpuStat {
                name: a.name.clone(),
                dedicated_total: a.dedicated_total,
                shared_total: a.shared_total,
                vendor: a.vendor,
                driver: a.driver.clone(),
                unified: a.unified,
                ..Default::default()
            })
            .collect();
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return (stats, procs);
        }
        let index: HashMap<u64, usize> = self.adapters.iter().enumerate().map(|(i, a)| (a.luid, i)).collect();

        // Engine utilization: per process the busiest engine; per adapter
        // each engine summed over processes, then the busiest engine. Only
        // positive instances are decoded (most of the thousands are idle).
        let mut engine_load: HashMap<(usize, u32, u32), f64> = HashMap::new();
        let known = &mut self.engines_seen;
        Self::each(&mut self.buf, self.engines, true, |inst, v| {
            let Some(i) = parse(inst) else { return };
            let (Some(pid), Some((node, kind))) = (i.pid, i.engine) else { return };
            let Some(&k) = index.get(&i.luid) else {
                return; // software renderer or an adapter DXGI did not list
            };
            *engine_load.entry((k, i.phys, node)).or_default() += v;
            let name = match known[k].iter().find(|e| (e.phys, e.node) == (i.phys, node)) {
                Some(e) => e.name.clone(),
                None => {
                    let name: Arc<str> = pretty_engine(kind).into();
                    known[k].push(EngineStat { phys: i.phys, node, name: name.clone(), util: 0.0 });
                    known[k].sort_by_key(|e| (e.phys, e.node));
                    name
                }
            };
            let util = v.min(100.0) as f32;
            let e = procs.entry(pid).or_default();
            match e.engines.iter_mut().find(|x| (x.adapter, x.phys, x.node) == (k, i.phys, node)) {
                Some(x) => x.util = x.util.max(util),
                None => e.engines.push(ProcEngine { adapter: k, phys: i.phys, node, util }),
            }
            let a = e.on(k);
            a.util = a.util.max(util);
            if util > e.util {
                e.util = util;
                e.engine = Some(name);
            }
        });
        for (k, s) in stats.iter_mut().enumerate() {
            s.engines = self.engines_seen[k].clone();
            for e in &mut s.engines {
                e.util = engine_load.get(&(k, e.phys, e.node)).map_or(0.0, |&l| l.min(100.0) as f32);
                s.util = s.util.max(e.util);
            }
        }

        // Per-process memory: residency (Local / Non Local Usage), deduplicated
        // by (pid, adapter, physical index). Discrete: local is VRAM, non-local
        // is shared system memory. Unified: local holds both, so only the part
        // up to the committed Dedicated Usage counts as dedicated.
        type Key = (u32, u64, u32);
        let read = |counter: PDH_HCOUNTER, buf: &mut Vec<u64>| -> HashMap<Key, u64> {
            let mut m: HashMap<Key, u64> = HashMap::new();
            Self::each(buf, counter, false, |inst, v| {
                let Some(i) = parse(inst) else { return };
                let (Some(pid), None) = (i.pid, i.engine) else { return };
                if v < 0.0 || !index.contains_key(&i.luid) {
                    return;
                }
                let e = m.entry((pid, i.luid, i.phys)).or_default();
                *e = (*e).max(v as u64);
            });
            m
        };
        let local = read(self.proc_local, &mut self.buf);
        let non_local = read(self.proc_non_local, &mut self.buf);
        let committed =
            if self.adapters.iter().any(|a| a.unified) { read(self.proc_committed, &mut self.buf) } else { HashMap::new() };
        for (&key, &l) in &local {
            let (pid, luid, _) = key;
            let n = non_local.get(&key).copied().unwrap_or(0);
            let (dedicated, shared) = if self.adapters[index[&luid]].unified {
                let d = committed.get(&key).copied().unwrap_or(0).min(l);
                (d, l - d + n)
            } else {
                (l, n)
            };
            let p = procs.entry(pid).or_default();
            p.dedicated += dedicated;
            p.on(index[&luid]).dedicated += dedicated;
            p.shared += shared;
        }
        for (&key, &n) in &non_local {
            if !local.contains_key(&key) {
                procs.entry(key.0).or_default().shared += n;
            }
        }

        Self::each(&mut self.buf, self.adapter_dedicated, false, |inst, v| {
            if let Some(&k) = parse(inst).and_then(|i| index.get(&i.luid)) {
                stats[k].dedicated_used += v as u64;
            }
        });
        Self::each(&mut self.buf, self.adapter_shared, false, |inst, v| {
            if let Some(&k) = parse(inst).and_then(|i| index.get(&i.luid)) {
                stats[k].shared_used += v as u64;
            }
        });
        (stats, procs)
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn parses_engine_and_memory_instances() {
        let e = parse("pid_1234_luid_0x00000001_0x0000D1F3_phys_0_eng_3_engtype_VideoDecode").unwrap();
        assert_eq!(e.pid, Some(1234));
        assert_eq!(e.luid, (1u64 << 32) | 0xD1F3);
        assert_eq!(e.engine, Some((3, "VideoDecode")));
        let m = parse("pid_42_luid_0x00000000_0x00010A2B_phys_0").unwrap();
        assert_eq!((m.pid, m.phys, m.engine), (Some(42), 0, None));
        let a = parse("luid_0x00000000_0x00010A2B_phys_0").unwrap();
        assert_eq!((a.pid, a.luid), (None, 0x10A2B));
        assert!(parse("pid_8_luid_0x00000000_0x0000D1F3_phys_0_eng_bad_engtype_Copy").is_none());
    }
}

