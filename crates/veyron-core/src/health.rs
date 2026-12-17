//! Disk health: each physical disk's identity and SMART / NVMe health log.
//!
//! NVMe drives answer the standard health log (log page 02h) through
//! `IOCTL_STORAGE_QUERY_PROPERTY` on a handle opened with no access rights,
//! so it works without administrator rights (as Argus does). ATA / SATA
//! drives answer SMART READ DATA / READ THRESHOLDS only on a read-write
//! handle, which needs administrator rights; without them Windows' own
//! failure prediction is shown. Nothing here writes to a disk, enables
//! SMART or starts a self-test. A hard disk that is spun down is left
//! asleep (Argus #566): it is reported as asleep, not woken to be read.
//!
//! Layouts: NVMe Base Specification "SMART / Health Information" log page,
//! Microsoft "Working with NVMe drives", and ATA/ATAPI-8 SMART (as used by
//! smartmontools and CrystalDiskInfo).

use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BusTypeAta, BusTypeNvme, BusTypeRAID, BusTypeSas, BusTypeSata, BusTypeScsi, BusTypeUsb, CreateFileW, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_STORAGE_PREDICT_FAILURE, IOCTL_STORAGE_QUERY_PROPERTY, NVMeDataTypeLogPage,
    PropertyStandardQuery, ProtocolTypeNvme, READ_ATTRIBUTES, READ_THRESHOLDS, SMART_CMD, SMART_CYL_HI, SMART_CYL_LOW,
    SMART_RCV_DRIVE_DATA, StorageAdapterProtocolSpecificProperty, StorageDeviceProperty, StorageDeviceProtocolSpecificProperty,
    StorageDeviceSeekPenaltyProperty,
};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Health {
    Good,
    Caution,
    Bad,
    #[default]
    Unknown,
}

impl Health {
    pub fn label(self) -> &'static str {
        match self {
            Health::Good => "Good",
            Health::Caution => "Caution",
            Health::Bad => "Bad",
            Health::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DiskHealth {
    pub index: u32,
    pub model: String,
    pub bus: &'static str,
    pub size: u64,
    /// `Some(true)` for a spinning disk.
    pub rotational: Option<bool>,
    pub health: Health,
    /// Why health is unknown or limited (needs administrator, asleep, ...).
    pub note: Option<String>,
    /// Set warnings, in words.
    pub warnings: Vec<String>,
    pub temp_c: Option<i32>,
    /// Remaining life estimate, percent.
    pub life_left: Option<u8>,
    pub spare: Option<(u8, u8)>,
    pub power_on_hours: Option<u64>,
    pub power_cycles: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub media_errors: Option<u64>,
    pub read_bytes: Option<u128>,
    pub written_bytes: Option<u128>,
    pub reallocated: Option<u64>,
    pub pending: Option<u64>,
    pub uncorrectable: Option<u64>,
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(index: u32, access: u32) -> Option<Handle> {
    let path: Vec<u16> = format!("\\\\.\\PhysicalDrive{index}").encode_utf16().chain([0]).collect();
    unsafe {
        CreateFileW(PCWSTR(path.as_ptr()), access, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)
    }
    .ok()
    .map(Handle)
}

fn ioctl(h: &Handle, code: u32, input: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut n = 0u32;
    unsafe {
        DeviceIoControl(
            h.0,
            code,
            (!input.is_empty()).then_some(input.as_ptr().cast()),
            input.len() as u32,
            Some(out.as_mut_ptr().cast()),
            out.len() as u32,
            Some(&mut n),
            None,
        )
    }
    .ok()
    .map(|_| n as usize)
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
}

fn u128_at(b: &[u8], o: usize) -> u128 {
    b.get(o..o + 16).map_or(0, |s| u128::from_le_bytes(s.try_into().unwrap()))
}

/// STORAGE_PROPERTY_QUERY for a property, standard query, no parameters.
fn query(property: i32) -> [u8; 12] {
    let mut q = [0u8; 12];
    q[0..4].copy_from_slice(&property.to_le_bytes());
    q[4..8].copy_from_slice(&PropertyStandardQuery.0.to_le_bytes());
    q
}

fn c_string(b: &[u8], offset: u32) -> String {
    let o = offset as usize;
    if o == 0 || o >= b.len() {
        return String::new();
    }
    let end = b[o..].iter().position(|&c| c == 0).map_or(b.len(), |e| o + e);
    String::from_utf8_lossy(&b[o..end]).trim().to_string()
}

fn bus_name(bus: i32) -> &'static str {
    match bus {
        x if x == BusTypeNvme.0 => "NVMe",
        x if x == BusTypeSata.0 => "SATA",
        x if x == BusTypeAta.0 => "ATA",
        x if x == BusTypeUsb.0 => "USB",
        x if x == BusTypeScsi.0 => "SCSI",
        x if x == BusTypeSas.0 => "SAS",
        x if x == BusTypeRAID.0 => "RAID",
        _ => "Other",
    }
}

/// Every physical disk, with whatever health data it gives.
pub fn disks() -> Vec<DiskHealth> {
    let mut out = Vec::new();
    let mut misses = 0;
    for index in 0..64u32 {
        // Numbers can have gaps (a removed USB disk); stop after a run of 8.
        let Some(h) = open(index, 0) else {
            misses += 1;
            if misses >= 8 {
                break;
            }
            continue;
        };
        misses = 0;
        out.push(read_disk(index, &h));
    }
    out
}

fn read_disk(index: u32, h: &Handle) -> DiskHealth {
    let mut d = DiskHealth { index, ..Default::default() };
    // STORAGE_DEVICE_DESCRIPTOR: offsets of vendor (12) and product (16)
    // strings, bus type at 28.
    let mut desc = vec![0u8; 1024];
    let mut bus = 0;
    if ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, &query(StorageDeviceProperty.0), &mut desc).is_some_and(|n| n >= 32) {
        let vendor = c_string(&desc, u32_at(&desc, 12));
        let product = c_string(&desc, u32_at(&desc, 16));
        d.model = if vendor.is_empty() || product.starts_with(&vendor) { product } else { format!("{vendor} {product}") };
        bus = u32_at(&desc, 28) as i32;
    }
    d.bus = bus_name(bus);
    // DISK_GEOMETRY_EX: DISK_GEOMETRY (24 bytes), then DiskSize.
    let mut geo = [0u8; 64];
    if ioctl(h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut geo).is_some_and(|n| n >= 32) {
        d.size = u64::from_le_bytes(geo[24..32].try_into().unwrap());
    }
    // DEVICE_SEEK_PENALTY_DESCRIPTOR: IncursSeekPenalty at 8.
    let mut seek = [0u8; 12];
    if ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, &query(StorageDeviceSeekPenaltyProperty.0), &mut seek).is_some_and(|n| n >= 9) {
        d.rotational = Some(seek[8] != 0);
    }

    if bus == BusTypeNvme.0 {
        // Controller-level first (stornvme), then the device-level property.
        let log = nvme_health_log(h, StorageAdapterProtocolSpecificProperty.0).or_else(|| nvme_health_log(h, StorageDeviceProtocolSpecificProperty.0));
        match log {
            Some(log) => apply_nvme(&mut d, &log),
            None => d.note = Some("This drive did not return its health log".into()),
        }
        return d;
    }
    if bus == BusTypeSata.0 || bus == BusTypeAta.0 {
        if d.rotational == Some(true) && asleep(h) {
            d.note = Some("Asleep: not woken to read its health".into());
            return d;
        }
        match open(index, GENERIC_READ.0 | GENERIC_WRITE.0) {
            Some(rw) => match (smart(&rw, READ_ATTRIBUTES as u8), smart(&rw, READ_THRESHOLDS as u8)) {
                (Some(attrs), thresholds) => apply_ata(&mut d, &attrs, thresholds.as_deref()),
                (None, _) => d.note = Some("This drive did not return SMART data".into()),
            },
            None => {
                predict_failure(&mut d, h);
                d.note = Some("Run as administrator to read SMART details".into());
            }
        }
        return d;
    }
    // USB bridges, RAID and SCSI: only Windows' own prediction, when given.
    predict_failure(&mut d, h);
    if d.health == Health::Unknown {
        d.note = Some(format!("Health is not available for {} disks", d.bus));
    }
    d
}

fn asleep(h: &Handle) -> bool {
    use windows::Win32::System::Power::GetDevicePowerState;
    let mut on = windows::core::BOOL(1);
    unsafe { GetDevicePowerState(h.0, &mut on) }.as_bool() && !on.as_bool()
}

fn predict_failure(d: &mut DiskHealth, h: &Handle) {
    // STORAGE_PREDICT_FAILURE: PredictFailure (u32), 512 vendor bytes.
    let mut out = vec![0u8; 516];
    if ioctl(h, IOCTL_STORAGE_PREDICT_FAILURE, &[], &mut out).is_some_and(|n| n >= 4) {
        if u32_at(&out, 0) != 0 {
            d.health = Health::Bad;
            d.warnings.push("Windows predicts this drive will fail".into());
        } else {
            d.health = Health::Good;
        }
    }
}

/// The 512-byte NVMe SMART / Health Information log (02h).
fn nvme_health_log(h: &Handle, property: i32) -> Option<Vec<u8>> {
    // STORAGE_PROPERTY_QUERY header (8 bytes), STORAGE_PROTOCOL_SPECIFIC_DATA
    // (40 bytes) in AdditionalParameters, then room for the 512-byte log.
    const SPEC: usize = 40;
    const LOG: usize = 512;
    let mut buf = vec![0u8; 8 + SPEC + LOG];
    buf[0..4].copy_from_slice(&property.to_le_bytes());
    buf[4..8].copy_from_slice(&PropertyStandardQuery.0.to_le_bytes());
    let spec = 8;
    buf[spec..spec + 4].copy_from_slice(&ProtocolTypeNvme.0.to_le_bytes());
    buf[spec + 4..spec + 8].copy_from_slice(&(NVMeDataTypeLogPage.0 as u32).to_le_bytes());
    buf[spec + 8..spec + 12].copy_from_slice(&2u32.to_le_bytes()); // NVME_LOG_PAGE_HEALTH_INFO
    buf[spec + 12..spec + 16].copy_from_slice(&0u32.to_le_bytes());
    buf[spec + 16..spec + 20].copy_from_slice(&(SPEC as u32).to_le_bytes()); // data offset, from the spec
    buf[spec + 20..spec + 24].copy_from_slice(&(LOG as u32).to_le_bytes());
    let input = buf.clone();
    let n = ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, &input, &mut buf)?;
    // Returned as STORAGE_PROTOCOL_DATA_DESCRIPTOR: Version, Size (both 48),
    // then the protocol data whose offset and length locate the log.
    if u32_at(&buf, 0) != 48 || u32_at(&buf, 4) != 48 {
        return None;
    }
    let off = u32_at(&buf, spec + 16) as usize;
    let len = u32_at(&buf, spec + 20) as usize;
    let start = spec + off;
    if len < LOG || start + LOG > n.min(buf.len()) {
        return None;
    }
    let log = buf[start..start + LOG].to_vec();
    // An all-zero log means the drive gave nothing useful.
    (log.iter().any(|&b| b != 0)).then_some(log)
}

fn apply_nvme(d: &mut DiskHealth, log: &[u8]) {
    let warn = log[0];
    let kelvin = u16::from_le_bytes([log[1], log[2]]) as i32;
    if kelvin > 0 {
        d.temp_c = Some(kelvin - 273);
    }
    let (spare, threshold, used) = (log[3], log[4], log[5]);
    d.spare = Some((spare, threshold));
    d.life_left = Some(100u8.saturating_sub(used.min(100)));
    // Data units are thousands of 512-byte units.
    d.read_bytes = u128_at(log, 32).checked_mul(512_000);
    d.written_bytes = u128_at(log, 48).checked_mul(512_000);
    let sat = |v: u128| u64::try_from(v).unwrap_or(u64::MAX);
    d.power_cycles = Some(sat(u128_at(log, 112)));
    d.power_on_hours = Some(sat(u128_at(log, 128)));
    d.unsafe_shutdowns = Some(sat(u128_at(log, 144)));
    d.media_errors = Some(sat(u128_at(log, 160)));

    const BITS: [&str; 6] = [
        "Spare space is below its threshold",
        "Temperature is outside its limits",
        "Reliability is degraded",
        "The drive is read-only",
        "The volatile memory backup has failed",
        "Persistent memory region is read-only",
    ];
    for (i, text) in BITS.iter().enumerate() {
        if warn & (1 << i) != 0 {
            d.warnings.push((*text).into());
        }
    }
    if warn & 0xC0 != 0 {
        d.warnings.push("Other critical warning".into());
    }
    d.health = if warn & 0b0000_1101 != 0 || (threshold > 0 && spare < threshold) {
        Health::Bad
    } else if warn != 0 || used >= 90 || d.media_errors.is_some_and(|e| e > 0) {
        Health::Caution
    } else {
        Health::Good
    };
}

/// One SMART READ DATA / READ THRESHOLDS sector through SMART_RCV_DRIVE_DATA.
fn smart(h: &Handle, feature: u8) -> Option<Vec<u8>> {
    // SENDCMDINPARAMS (packed): cBufferSize u32, IDEREGS (8), bDriveNumber,
    // 3 reserved, 4 reserved u32; sent without its 1-byte bBuffer.
    let mut input = [0u8; 32];
    input[0..4].copy_from_slice(&512u32.to_le_bytes());
    input[4] = feature; // bFeaturesReg
    input[5] = 1; // bSectorCountReg
    input[6] = 1; // bSectorNumberReg
    input[7] = SMART_CYL_LOW as u8;
    input[8] = SMART_CYL_HI as u8;
    input[9] = 0xA0; // bDriveHeadReg
    input[10] = SMART_CMD as u8;
    // SENDCMDOUTPARAMS (packed): cBufferSize u32, DRIVERSTATUS (12), data.
    let mut out = vec![0u8; 16 + 512];
    let n = ioctl(h, SMART_RCV_DRIVE_DATA, &input, &mut out)?;
    if n < 16 + 362 || out[4] != 0 {
        return None;
    }
    let sector = out[16..16 + 512].to_vec();
    // A valid sector checksums to zero (ATA-8 SMART data structure).
    (sector.iter().fold(0u8, |a, &b| a.wrapping_add(b)) == 0).then_some(sector)
}

fn apply_ata(d: &mut DiskHealth, attrs: &[u8], thresholds: Option<&[u8]>) {
    let threshold_of = |id: u8| -> Option<u8> {
        let t = thresholds?;
        (0..30).map(|i| 2 + i * 12).find(|&o| t[o] == id).map(|o| t[o + 1])
    };
    let mut failing = false;
    let mut seen = [false; 256];
    for i in 0..30 {
        let o = 2 + i * 12;
        let id = attrs[o];
        if id == 0 || seen[id as usize] {
            continue;
        }
        seen[id as usize] = true;
        let flags = u16::from_le_bytes([attrs[o + 1], attrs[o + 2]]);
        let current = attrs[o + 3];
        let raw = &attrs[o + 5..o + 11];
        let raw48 = raw.iter().rev().fold(0u64, |a, &b| (a << 8) | b as u64);
        let raw32 = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as u64;
        // Only pre-failure attributes (flag bit 0) at or under a non-zero
        // threshold predict failure, as smartmontools judges.
        if flags & 1 != 0
            && let Some(t) = threshold_of(id)
            && t > 0
            && current <= t
        {
            failing = true;
        }
        match id {
            0x05 => d.reallocated = Some(raw48),
            0x09 => d.power_on_hours = Some(raw32),
            0x0C => d.power_cycles = Some(raw48),
            0xC2 => d.temp_c = Some(raw[0] as i32).filter(|t| (1..=125).contains(t)),
            0xBE if d.temp_c.is_none() => d.temp_c = Some(raw[0] as i32).filter(|t| (1..=125).contains(t)),
            0xC5 => d.pending = Some(raw48),
            0xC6 => d.uncorrectable = Some(raw48),
            0xC0 => d.unsafe_shutdowns = Some(raw48),
            _ => {}
        }
    }
    if failing {
        d.warnings.push("A SMART attribute is at its failure threshold".into());
    }
    for (v, text) in [(d.reallocated, "reallocated sectors"), (d.pending, "sectors pending reallocation"), (d.uncorrectable, "uncorrectable sectors")] {
        if let Some(n) = v.filter(|n| *n > 0) {
            d.warnings.push(format!("{n} {text}"));
        }
    }
    d.health = if failing {
        Health::Bad
    } else if d.reallocated.unwrap_or(0) + d.pending.unwrap_or(0) + d.uncorrectable.unwrap_or(0) > 0 {
        Health::Caution
    } else if thresholds.is_some() {
        Health::Good
    } else {
        Health::Unknown
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvme_log_is_decoded() {
        let mut log = vec![0u8; 512];
        log[1..3].copy_from_slice(&(273u16 + 41).to_le_bytes());
        log[3] = 100;
        log[4] = 10;
        log[5] = 3;
        log[32] = 10; // 10 data units read
        log[128] = 0x10;
        log[129] = 0x27; // 10000 hours
        let mut d = DiskHealth::default();
        apply_nvme(&mut d, &log);
        assert_eq!(d.temp_c, Some(41));
        assert_eq!(d.life_left, Some(97));
        assert_eq!(d.read_bytes, Some(5_120_000));
        assert_eq!(d.power_on_hours, Some(10_000));
        assert_eq!(d.health, Health::Good);
        log[0] = 0b100;
        let mut d = DiskHealth::default();
        apply_nvme(&mut d, &log);
        assert_eq!(d.health, Health::Bad);
        assert_eq!(d.warnings, vec!["Reliability is degraded".to_string()]);
    }

    #[test]
    fn ata_threshold_and_counts() {
        let mut attrs = vec![0u8; 512];
        let mut thr = vec![0u8; 512];
        let mut put = |i: usize, id: u8, flags: u16, cur: u8, raw: u64, t: u8| {
            let o = 2 + i * 12;
            attrs[o] = id;
            attrs[o + 1..o + 3].copy_from_slice(&flags.to_le_bytes());
            attrs[o + 3] = cur;
            attrs[o + 5..o + 11].copy_from_slice(&raw.to_le_bytes()[..6]);
            thr[o] = id;
            thr[o + 1] = t;
        };
        put(0, 0x05, 0x33, 100, 0, 10);
        put(1, 0x09, 0x32, 99, 1234, 0);
        put(2, 0xC2, 0x22, 60, 38, 0);
        let mut d = DiskHealth::default();
        apply_ata(&mut d, &attrs, Some(&thr));
        assert_eq!((d.power_on_hours, d.temp_c, d.health), (Some(1234), Some(38), Health::Good));
        // Pre-failure attribute at its threshold: failing.
        let o = 2;
        attrs[o + 3] = 10;
        let mut d = DiskHealth::default();
        apply_ata(&mut d, &attrs, Some(&thr));
        assert_eq!(d.health, Health::Bad);
    }
}
