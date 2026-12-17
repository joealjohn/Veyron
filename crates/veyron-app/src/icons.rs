//! GPU textures for process icons. The core hands out icon IDs (identical
//! images share one); textures are uploaded the first time a row shows one
//! and dropped once no running process uses that icon any more.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui::{self, ColorImage, TextureHandle, TextureId, TextureOptions};
use veyron_core::MetaStore;

pub struct Icons {
    store: Arc<MetaStore>,
    textures: HashMap<u32, TextureHandle>,
    missing: HashSet<u32>,
    pinned: HashSet<u32>,
}

impl Icons {
    pub fn new(store: Arc<MetaStore>) -> Self {
        Self { store, textures: HashMap::new(), missing: HashSet::new(), pinned: HashSet::new() }
    }

    pub fn get(&mut self, ctx: &egui::Context, id: u32) -> Option<TextureId> {
        if let Some(t) = self.textures.get(&id) {
            return Some(t.id());
        }
        if self.missing.contains(&id) {
            return None;
        }
        let Some(img) = self.store.icon(id) else {
            self.missing.insert(id);
            return None;
        };
        let color = ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba);
        let tex = ctx.load_texture(format!("icon-{id}"), color, TextureOptions::LINEAR);
        let tid = tex.id();
        self.textures.insert(id, tex);
        Some(tid)
    }

    /// The icon of a file that may not be running (a startup entry);
    /// `None` while the shell is still extracting it.
    pub fn for_path(&mut self, ctx: &egui::Context, path: &str) -> Option<TextureId> {
        let id = self.store.get_or_request(path)?.icon?;
        self.pinned.insert(id);
        self.get(ctx, id)
    }

    /// Keep only icons some running process still shows, or a page asked
    /// for by path.
    pub fn retain(&mut self, live: &HashSet<u32>) {
        let keep = |id: &u32| live.contains(id) || self.pinned.contains(id);
        self.textures.retain(|id, _| keep(id));
        self.missing.retain(|id| keep(id));
    }
}
