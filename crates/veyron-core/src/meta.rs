//! Per-executable metadata (description and icon), resolved on a worker
//! thread and cached by path, so the sampler never waits on the shell.
//!
//! Icons are stored once per distinct image: most executables share a few
//! (the generic program icon above all), so identical pixels get one ID.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, Weak};

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW,
    HBITMAP, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAGS_AND_ATTRIBUTES, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::PCWSTR;

const MAX_PENDING: usize = 512;

#[derive(Debug, Default)]
pub struct FileMeta {
    pub description: Option<Arc<str>>,
    pub icon: Option<u32>,
}

/// Straight-alpha RGBA pixels.
#[derive(Clone)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

#[derive(Default)]
struct Inner {
    by_path: HashMap<String, Arc<FileMeta>>,
    pending: HashSet<String>,
    icons: HashMap<u32, IconImage>,
    icon_ids: HashMap<u64, u32>,
    next_icon: u32,
}

pub struct MetaStore {
    inner: Mutex<Inner>,
    queue: SyncSender<String>,
}

impl MetaStore {
    pub fn new() -> Arc<Self> {
        let (tx, rx) = sync_channel(MAX_PENDING);
        let store = Arc::new(Self { inner: Mutex::default(), queue: tx });
        let weak = Arc::downgrade(&store);
        std::thread::Builder::new()
            .name("veyron-meta".into())
            .spawn(move || worker(weak, rx))
            .expect("spawn meta worker");
        store
    }

    /// Cached metadata for `path`, or `None` while it is being resolved.
    pub fn get_or_request(&self, path: &str) -> Option<Arc<FileMeta>> {
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(m) = inner.by_path.get(path) {
            return Some(m.clone());
        }
        if inner.pending.insert(path.to_string()) && self.queue.try_send(path.to_string()).is_err() {
            // Queue full: forget it so a later sample asks again.
            inner.pending.remove(path);
        }
        None
    }

    /// Forgets programs no longer running (`live` says which paths are),
    /// and icons nothing refers to any more, so the cache follows what runs
    /// now instead of growing with every program ever seen. A program that
    /// starts again is simply looked up again.
    pub fn retain(&self, live: impl Fn(&str) -> bool) {
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.by_path.retain(|p, _| live(p));
        let used: HashSet<u32> = inner.by_path.values().filter_map(|m| m.icon).collect();
        inner.icons.retain(|id, _| used.contains(id));
        let Inner { icons, icon_ids, .. } = &mut *inner;
        icon_ids.retain(|_, id| icons.contains_key(id));
    }

    pub fn icon(&self, id: u32) -> Option<IconImage> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).icons.get(&id).cloned()
    }

    fn insert(&self, path: String, description: Option<String>, icon: Option<IconImage>) {
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let icon_id = icon.map(|img| {
            let mut h = DefaultHasher::new();
            (img.width, img.height, &img.rgba[..]).hash(&mut h);
            let key = h.finish();
            if let Some(&id) = inner.icon_ids.get(&key) {
                return id;
            }
            inner.next_icon += 1;
            let id = inner.next_icon;
            inner.icon_ids.insert(key, id);
            inner.icons.insert(id, img);
            id
        });
        inner.pending.remove(&path);
        inner.by_path.insert(
            path,
            Arc::new(FileMeta { description: description.map(Into::into), icon: icon_id }),
        );
    }
}

fn worker(store: Weak<MetaStore>, rx: Receiver<String>) {
    // The shell's icon lookup expects COM on the calling thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    while let Ok(path) = rx.recv() {
        let Some(store) = store.upgrade() else { break };
        // A bad file yields no icon, never a dead worker.
        let (description, icon) = std::panic::catch_unwind(|| (file_description(&path), extract_icon(&path))).unwrap_or((None, None));
        store.insert(path, description, icon);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// `FileDescription` from the version resource ("Paint" for mspaint.exe).
pub fn file_description(path: &str) -> Option<String> {
    version_strings(path, &["FileDescription"]).pop().flatten()
}

/// Strings from the version resource, in the order asked for (e.g.
/// `["FileDescription", "CompanyName"]`). One file read for all of them.
pub fn version_strings(path: &str, keys: &[&str]) -> Vec<Option<String>> {
    let mut out = vec![None; keys.len()];
    let w = wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None);
        if size == 0 {
            return out;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(PCWSTR(w.as_ptr()), None, size, data.as_mut_ptr().cast()).is_err() {
            return out;
        }

        let query = |sub: &str| -> Option<(*const u8, u32)> {
            let ws = wide(sub);
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            VerQueryValueW(data.as_ptr().cast(), PCWSTR(ws.as_ptr()), &mut ptr, &mut len)
                .as_bool()
                .then_some((ptr as *const u8, len))
        };

        // Declared translations first, then the usual English code pages.
        let mut langs = Vec::new();
        if let Some((ptr, len)) = query(r"\VarFileInfo\Translation") {
            let pairs = std::slice::from_raw_parts(ptr as *const u16, len as usize / 2);
            for p in pairs.chunks_exact(2) {
                langs.push(format!("{:04x}{:04x}", p[0], p[1]));
            }
        }
        langs.extend(["040904b0".into(), "040904e4".into()]);

        for (slot, key) in out.iter_mut().zip(keys) {
            for lang in &langs {
                let Some((ptr, len)) = query(&format!(r"\StringFileInfo\{lang}\{key}")) else { continue };
                if len == 0 {
                    continue;
                }
                let s = std::slice::from_raw_parts(ptr as *const u16, len as usize);
                let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                let text = String::from_utf16_lossy(&s[..end]).trim().to_string();
                if !text.is_empty() {
                    *slot = Some(text);
                    break;
                }
            }
        }
        out
    }
}

/// The shell's large icon for `path`, as straight-alpha RGBA.
pub fn extract_icon(path: &str) -> Option<IconImage> {
    let w = wide(path);
    let mut info = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if ok == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let img = unsafe { icon_rgba(info.hIcon) };
    unsafe {
        let _ = DestroyIcon(info.hIcon);
    }
    img
}

unsafe fn icon_rgba(icon: HICON) -> Option<IconImage> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(icon, &mut ii).ok()?;
        let img = read_bitmaps(ii.hbmColor, ii.hbmMask);
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor.into());
        }
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask.into());
        }
        img
    }
}

unsafe fn read_bitmaps(color: HBITMAP, mask: HBITMAP) -> Option<IconImage> {
    unsafe {
        if color.is_invalid() {
            return None; // monochrome icon
        }
        let mut bm = BITMAP::default();
        if GetObjectW(color.into(), std::mem::size_of::<BITMAP>() as i32, Some((&mut bm as *mut BITMAP).cast()))
            == 0
        {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        if w <= 0 || h <= 0 || w > 256 || h > 256 {
            return None;
        }
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let hdc = GetDC(None);
        let read = |bmp: HBITMAP| -> Option<Vec<u8>> {
            let mut px = vec![0u8; (w * h * 4) as usize];
            let mut bmi = BITMAPINFO { bmiHeader: header, ..Default::default() };
            let lines = GetDIBits(hdc, bmp, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut bmi, DIB_RGB_COLORS);
            (lines == h).then_some(px)
        };
        let mut px = read(color);
        if let Some(px) = px.as_mut() {
            if px.chunks_exact(4).all(|p| p[3] == 0) {
                // Old icon with no alpha channel: opacity comes from the AND mask.
                let m = if mask.is_invalid() { None } else { read(mask) };
                for (i, p) in px.chunks_exact_mut(4).enumerate() {
                    p[3] = match &m {
                        Some(m) if m[i * 4] != 0 => 0,
                        _ => 255,
                    };
                }
            }
        }
        ReleaseDC(None, hdc);
        let mut px = px?;
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2); // BGRA -> RGBA
        }
        Some(IconImage { width: w as u32, height: h as u32, rgba: px.into() })
    }
}
