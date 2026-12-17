//! Right-hand panel: "This PC" by default, or the selected process.

use eframe::egui::{self, Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use super::{App, display_name};
use crate::theme;
use crate::widgets::{self, Glyph, fmt_bytes, fmt_count, fmt_rate};

fn tile(ui: &mut egui::Ui, g: Glyph, color: Color32, label: &str, name: &str, detail: &str) {
    let w = ui.available_width();
    let name_g = ui.painter().layout(name.into(), theme::strong(14.0), theme::INK, w - 56.0);
    let detail_g = ui.painter().layout(detail.into(), theme::text(12.0), theme::INK2, w - 56.0);
    let h = (18.0 + name_g.size().y + detail_g.size().y + 14.0).max(56.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter();
    let t = Rect::from_min_size(r.left_top() + vec2(4.0, 6.0), vec2(36.0, 36.0));
    p.rect_filled(t, CornerRadius::same(8), theme::alpha(color, 0.14));
    widgets::glyph(p, t.center(), g, color);
    let x = r.left() + 52.0;
    p.text(pos2(x, r.top() + 12.0), Align2::LEFT_CENTER, label, theme::text(12.0), theme::INK2);
    let ny = r.top() + 22.0;
    let nh = name_g.size().y;
    p.galley(pos2(x, ny), name_g, theme::INK);
    p.galley(pos2(x, ny + nh + 2.0), detail_g, theme::INK2);
}

fn kv(ui: &mut egui::Ui, k: &str, v: &str) {
    let w = ui.available_width();
    let vg = ui.painter().layout(v.into(), theme::text(13.0), theme::INK, w - 110.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, vg.size().y.max(18.0) + 10.0), Sense::hover());
    ui.painter().text(pos2(r.left() + 4.0, r.top() + 5.0), Align2::LEFT_TOP, k, theme::text(12.5), theme::INK2);
    ui.painter().galley(pos2(r.left() + 104.0, r.top() + 5.0), vg, theme::INK);
}

impl App {
    pub(super) fn details(&mut self, ui: &mut egui::Ui) {
        let outer = ui.max_rect();
        ui.painter().rect_filled(outer, theme::RADIUS, theme::LAYER);
        ui.painter().rect_stroke(outer, theme::RADIUS, Stroke::new(1.0, theme::STROKE), StrokeKind::Inside);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(outer.shrink2(vec2(16.0, 14.0))));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut ui, |ui| {
            let pids: Option<Vec<u32>> = self.selected.as_ref().and_then(|key| {
                let rows = self.build_rows();
                rows.into_iter().find(|r| &r.key == key).map(|r| r.pids)
            });
            match pids {
                Some(pids) if !pids.is_empty() => self.process_details(ui, &pids),
                _ => self.this_pc(ui),
            }
        });
    }

    fn this_pc(&self, ui: &mut egui::Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        widgets::glyph(ui.painter(), pos2(r.left() + 14.0, r.center().y), Glyph::Monitor, theme::INK);
        ui.painter().text(pos2(r.left() + 36.0, r.center().y), Align2::LEFT_CENTER, "This PC", theme::strong(20.0), theme::INK);
        ui.add_space(8.0);

        // Tips card.
        egui::Frame::new()
            .fill(theme::LAYER)
            .stroke(Stroke::new(1.0, theme::STROKE))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new("Tips").size(13.0).color(theme::INK));
                ui.add_space(2.0);
                for t in [
                    "Click an app or process to see its details; click it again to clear the selection.",
                    "Right-click a process to end it or open its file location.",
                    "Press Ctrl+F to search by name, PID or path.",
                ] {
                    ui.label(egui::RichText::new(t).size(12.0).color(theme::INK2));
                }
            });
        ui.add_space(12.0);

        let Some(sys) = &self.sys else { return };
        tile(
            ui,
            Glyph::Cpu,
            theme::CPU,
            "Processor",
            if sys.cpu_brand.is_empty() { "Unknown processor" } else { &sys.cpu_brand },
            &format!("{} logical processors · {:.2} GHz", sys.logical_cores, self.snap.freq_mhz as f64 / 1000.0),
        );
        tile(
            ui,
            Glyph::Memory,
            theme::MEM,
            "Memory",
            &format!("{:.0} GB", sys.mem_total as f64 / 1073741824.0),
            &format!("{} in use · {} available", fmt_bytes(self.snap.mem_used), fmt_bytes(self.snap.mem_total.saturating_sub(self.snap.mem_used))),
        );
        for d in &sys.drives {
            tile(
                ui,
                Glyph::Disk,
                theme::IO,
                "Storage",
                &format!("Local disk ({})", d.letter),
                &format!("{} · {} free", fmt_bytes(d.total), fmt_bytes(d.free)),
            );
        }
        for g in &self.snap.gpus {
            tile(
                ui,
                Glyph::Monitor,
                theme::GPU,
                "Graphics",
                &g.name,
                &format!("{:.0}% · {} / {} dedicated", g.util, fmt_bytes(g.dedicated_used), fmt_bytes(g.dedicated_total)),
            );
        }
        tile(
            ui,
            Glyph::Network,
            theme::NET,
            "Network",
            "All adapters",
            &format!("Receive {} · Send {}", fmt_rate(self.snap.net_rx), fmt_rate(self.snap.net_tx)),
        );
    }

    fn process_details(&mut self, ui: &mut egui::Ui, pids: &[u32]) {
        let procs: Vec<_> = self.snap.procs.iter().filter(|p| pids.contains(&p.pid)).cloned().collect();
        let Some(first) = procs.first() else {
            ui.label(egui::RichText::new("This process has exited.").color(theme::INK2));
            return;
        };
        let ctx = ui.ctx().clone();

        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
        let ir = Rect::from_min_size(r.left_top() + vec2(0.0, 8.0), vec2(32.0, 32.0));
        match first.icon.and_then(|id| self.icons.get(&ctx, id)) {
            Some(t) => {
                ui.painter().image(t, ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => widgets::generic_exe(ui.painter(), ir),
        }
        let clip = ui.painter().with_clip_rect(r);
        clip.text(pos2(r.left() + 44.0, r.top() + 16.0), Align2::LEFT_CENTER, display_name(first), theme::strong(17.0), theme::INK);
        clip.text(pos2(r.left() + 44.0, r.top() + 36.0), Align2::LEFT_CENTER, &first.name, theme::text(12.0), theme::INK2);
        ui.add_space(10.0);

        let cpu: f32 = procs.iter().map(|p| p.cpu).sum();
        let mem: u64 = procs.iter().map(|p| p.mem).sum();
        let dr: f64 = procs.iter().map(|p| p.disk_r).sum();
        let dw: f64 = procs.iter().map(|p| p.disk_w).sum();
        let gpu: f32 = procs.iter().map(|p| p.gpu).sum::<f32>().min(100.0);
        let gpu_ded: u64 = procs.iter().map(|p| p.gpu_dedicated).sum();
        let gpu_sh: u64 = procs.iter().map(|p| p.gpu_shared).sum();
        let engine = procs.iter().filter(|p| p.gpu > 0.0).max_by(|a, b| a.gpu.total_cmp(&b.gpu)).and_then(|p| p.gpu_engine.clone());
        let threads: u64 = procs.iter().map(|p| p.threads as u64).sum();
        let handles: u64 = procs.iter().map(|p| p.handles as u64).sum();
        let pid_text = if procs.len() == 1 { first.pid.to_string() } else { format!("{} processes", procs.len()) };
        let cat = match first.category {
            veyron_core::Category::App => "App",
            veyron_core::Category::Background => "Background process",
            veyron_core::Category::Windows => "Windows process",
        };
        kv(ui, "PID", &pid_text);
        kv(ui, "Type", cat);
        kv(ui, "CPU", &format!("{cpu:.1}%"));
        kv(ui, "Memory", &fmt_bytes(mem));
        kv(ui, "Disk", &format!("Read {} · Write {}", fmt_rate(dr), fmt_rate(dw)));
        if !self.snap.gpus.is_empty() {
            let e = engine.map(|e| format!(" · {e}")).unwrap_or_default();
            kv(ui, "GPU", &format!("{gpu:.1}%{e}"));
            kv(ui, "GPU memory", &format!("{} dedicated · {} shared", fmt_bytes(gpu_ded), fmt_bytes(gpu_sh)));
        }
        kv(ui, "Threads", &fmt_count(threads));
        kv(ui, "Handles", &fmt_count(handles));
        if procs.len() == 1 {
            let parent = self.snap.procs.iter().find(|p| p.pid == first.parent);
            kv(ui, "Parent", &parent.map(|p| format!("{} ({})", p.name, p.pid)).unwrap_or_else(|| format!("{} (exited)", first.parent)));
        }
        if let Some(path) = &first.path {
            kv(ui, "Path", path);
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let end = ui.add(egui::Button::new(egui::RichText::new("End task").color(theme::DANGER)).stroke(Stroke::new(1.0, theme::alpha(theme::DANGER, 0.5))));
            if end.clicked() {
                let pids: Vec<u32> = procs.iter().map(|p| p.pid).collect();
                self.end(&pids, false);
            }
            if let Some(path) = first.path.clone() {
                if ui.button("Open file location").clicked() {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
                }
            }
        });
    }
}
