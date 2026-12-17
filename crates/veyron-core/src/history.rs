//! The History page's record: every 5 s (as Argus), the window's average CPU, memory,
//! disk, network and GPU, plus the busiest processes by average CPU and by
//! memory. One tab-separated line per window in a file per local day under
//! `%LOCALAPPDATA%\Veyron\history`, about 4 MB a day; files past the
//! retention period are deleted. Each line is appended and the file closed
//! again, so a crash loses at most the window in progress.
//!
//! Line: `unix_secs cpu mem% disk_Bps net_Bps gpu% top_cpu top_mem`, the
//! top lists as `name|value;name|value;...`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

use crate::Snapshot;

pub const WINDOW: Duration = Duration::from_secs(5);
const TOP: usize = 5;

/// Set from Settings while Veyron runs.
pub static ENABLED: AtomicBool = AtomicBool::new(true);
pub static KEEP_DAYS: AtomicU32 = AtomicU32::new(30);

#[derive(Clone, Debug, Default)]
pub struct Point {
    pub ts: u64,
    pub cpu: f32,
    pub mem: f32,
    pub disk: f32,
    pub net: f32,
    pub gpu: f32,
    pub top_cpu: Vec<(String, f32)>,
    pub top_mem: Vec<(String, u64)>,
}

pub fn dir() -> Option<PathBuf> {
    crate::settings::data_dir().map(|d| d.join("history"))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn st_secs(t: &SYSTEMTIME) -> i64 {
    days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86_400
        + t.wHour as i64 * 3600
        + t.wMinute as i64 * 60
        + t.wSecond as i64
}

/// Local time minus UTC, in seconds (includes daylight saving now).
pub fn local_offset() -> i64 {
    let (local, utc) = unsafe { (GetLocalTime(), GetSystemTime()) };
    // Round to the nearest quarter hour: the two calls are microseconds apart.
    let d = st_secs(&local) - st_secs(&utc);
    (d as f64 / 900.0).round() as i64 * 900
}

fn day_file(local: &SYSTEMTIME) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("{:04}-{:02}-{:02}.tsv", local.wYear, local.wMonth, local.wDay)))
}

fn clean(name: &str) -> String {
    name.chars().filter(|c| !matches!(c, '\t' | '|' | ';' | '\n' | '\r')).collect()
}

/// Collects one window's samples and writes it when the window ends.
pub struct Recorder {
    started: Instant,
    samples: u32,
    sum: [f64; 5],
    cpu_by_name: HashMap<String, f64>,
    mem_by_name: HashMap<String, u64>,
    pruned: Option<Instant>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            samples: 0,
            sum: [0.0; 5],
            cpu_by_name: HashMap::new(),
            mem_by_name: HashMap::new(),
            pruned: None,
        }
    }
}

impl Recorder {
    pub fn add(&mut self, s: &Snapshot) {
        if !ENABLED.load(Ordering::Relaxed) {
            self.samples = 0;
            return;
        }
        let gpu = s.gpus.iter().map(|g| g.util).fold(0.0, f32::max);
        let mem = s.mem_used as f64 / s.mem_total.max(1) as f64 * 100.0;
        for (acc, v) in self.sum.iter_mut().zip([s.cpu_total as f64, mem, s.disk_r + s.disk_w, s.net_rx + s.net_tx, gpu as f64]) {
            *acc += v;
        }
        // Per program name: instances of one program count together, as the
        // Apps view groups them.
        let mut mem_now: HashMap<&str, u64> = HashMap::new();
        for p in s.procs.iter().filter(|p| p.pid > 4) {
            *self.cpu_by_name.entry(p.name.clone()).or_default() += p.cpu as f64;
            *mem_now.entry(p.name.as_str()).or_default() += p.mem;
        }
        for (name, m) in mem_now {
            let e = self.mem_by_name.entry(name.to_string()).or_default();
            *e = (*e).max(m);
        }
        self.samples += 1;
        if self.started.elapsed() >= WINDOW {
            let _ = self.flush();
            *self = Self { pruned: self.pruned, ..Self::default() };
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.samples == 0 {
            return Ok(());
        }
        let n = self.samples as f64;
        let mut cpu: Vec<(&String, f64)> = self.cpu_by_name.iter().map(|(k, v)| (k, v / n)).filter(|(_, v)| *v >= 0.05).collect();
        cpu.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut mem: Vec<(&String, u64)> = self.mem_by_name.iter().map(|(k, v)| (k, *v)).collect();
        mem.sort_by(|a, b| b.1.cmp(&a.1));
        let top_cpu: Vec<String> = cpu.iter().take(TOP).map(|(k, v)| format!("{}|{v:.1}", clean(k))).collect();
        let top_mem: Vec<String> = mem.iter().take(TOP).map(|(k, v)| format!("{}|{v}", clean(k))).collect();
        let a = self.sum.map(|v| v / n);
        let line = format!(
            "{}\t{:.1}\t{:.1}\t{:.0}\t{:.0}\t{:.1}\t{}\t{}\n",
            now_secs(),
            a[0],
            a[1],
            a[2],
            a[3],
            a[4],
            top_cpu.join(";"),
            top_mem.join(";")
        );
        let local = unsafe { GetLocalTime() };
        let path = day_file(&local).ok_or_else(|| std::io::Error::other("no data folder"))?;
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        use std::io::Write;
        std::fs::OpenOptions::new().create(true).append(true).open(&path)?.write_all(line.as_bytes())?;
        if self.pruned.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
            self.pruned = Some(Instant::now());
            prune();
        }
        Ok(())
    }
}

/// Deletes day files older than the retention period (by their date name).
fn prune() {
    let Some(dir) = dir() else { return };
    let Ok(read) = std::fs::read_dir(&dir) else { return };
    let today = (now_secs() as i64 + local_offset()).div_euclid(86_400);
    let keep = KEEP_DAYS.load(Ordering::Relaxed) as i64;
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(day) = parse_day(&name)
            && today - day >= keep
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Days since 1970 for a `YYYY-MM-DD.tsv` name.
fn parse_day(name: &str) -> Option<i64> {
    let stem = name.strip_suffix(".tsv")?;
    let mut it = stem.split('-');
    let (y, m, d) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    (it.next().is_none() && (1..=12).contains(&m) && (1..=31).contains(&d)).then(|| days_from_civil(y, m, d))
}

fn parse_line(line: &str) -> Option<Point> {
    let f: Vec<&str> = line.split('\t').collect();
    if f.len() < 6 {
        return None;
    }
    let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let list = |i: usize| -> Vec<(String, String)> {
        f.get(i)
            .map(|s| s.split(';').filter_map(|e| e.split_once('|')).map(|(a, b)| (a.to_string(), b.to_string())).collect())
            .unwrap_or_default()
    };
    Some(Point {
        ts: f[0].parse().ok()?,
        cpu: num(1),
        mem: num(2),
        disk: num(3),
        net: num(4),
        gpu: num(5),
        top_cpu: list(6).into_iter().filter_map(|(n, v)| Some((n, v.parse().ok()?))).collect(),
        top_mem: list(7).into_iter().filter_map(|(n, v)| Some((n, v.parse().ok()?))).collect(),
    })
}

/// Most points `load` returns: long ranges are merged into equal time
/// buckets (averages, the busiest processes by average CPU and by peak
/// memory), as Argus merges old records, so a 3-day view stays small.
pub const MAX_POINTS: u64 = 1440;

/// Merges a bucket's points into one.
fn merge(bucket: &mut Vec<Point>) -> Option<Point> {
    let n = bucket.len() as f32;
    let last = bucket.last()?.ts;
    let mut cpu: HashMap<String, f32> = HashMap::new();
    let mut mem: HashMap<String, u64> = HashMap::new();
    let mut p = Point { ts: last, ..Point::default() };
    for q in bucket.drain(..) {
        p.cpu += q.cpu / n;
        p.mem += q.mem / n;
        p.disk += q.disk / n;
        p.net += q.net / n;
        p.gpu += q.gpu / n;
        for (k, v) in q.top_cpu {
            *cpu.entry(k).or_default() += v / n;
        }
        for (k, v) in q.top_mem {
            let e = mem.entry(k).or_default();
            *e = (*e).max(v);
        }
    }
    p.top_cpu = cpu.into_iter().collect();
    p.top_cpu.sort_by(|a, b| b.1.total_cmp(&a.1));
    p.top_cpu.truncate(TOP);
    p.top_mem = mem.into_iter().collect();
    p.top_mem.sort_by(|a, b| b.1.cmp(&a.1));
    p.top_mem.truncate(TOP);
    Some(p)
}

/// Points of the last `secs` seconds, oldest first, at most `MAX_POINTS`.
pub fn load(secs: u64) -> Vec<Point> {
    let Some(dir) = dir() else { return Vec::new() };
    let Ok(read) = std::fs::read_dir(&dir) else { return Vec::new() };
    let now = now_secs();
    let since = now.saturating_sub(secs);
    let first_day = (since as i64 + local_offset()).div_euclid(86_400) - 1;
    let mut files: Vec<(i64, PathBuf)> = read
        .flatten()
        .filter_map(|e| Some((parse_day(&e.file_name().to_string_lossy())?, e.path())))
        .filter(|(d, _)| *d >= first_day)
        .collect();
    files.sort();
    let width = (secs / MAX_POINTS).max(WINDOW.as_secs());
    let mut out = Vec::new();
    let mut bucket: Vec<Point> = Vec::new();
    let mut bucket_id = u64::MAX;
    for (_, path) in files {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for p in text.lines().filter_map(parse_line).filter(|p| p.ts >= since && p.ts <= now + 60) {
            let id = (p.ts - since) / width;
            if id != bucket_id && !bucket.is_empty() {
                out.extend(merge(&mut bucket));
            }
            bucket_id = id;
            bucket.push(p);
        }
    }
    out.extend(merge(&mut bucket));
    out.sort_by_key(|p| p.ts);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days_match_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(parse_day("2026-12-16.tsv"), Some(days_from_civil(2026, 12, 16)));
        assert_eq!(parse_day("notes.txt"), None);
    }

    #[test]
    fn lines_round_trip() {
        let p = parse_line("1765000000\t12.5\t61.0\t1048576\t2048\t3.0\tchrome.exe|4.2;code.exe|1.0\tchrome.exe|900000000").unwrap();
        assert_eq!(p.ts, 1_765_000_000);
        assert_eq!(p.top_cpu, vec![("chrome.exe".into(), 4.2), ("code.exe".into(), 1.0)]);
        assert_eq!(p.top_mem, vec![("chrome.exe".into(), 900_000_000)]);
        assert!(parse_line("garbage").is_none());
    }
}
