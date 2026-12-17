//! Performance page: a device rail on the left, the chosen device on the right.

use std::collections::VecDeque;

use eframe::egui::{self, Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use veyron_core::HISTORY_LEN;

use super::App;
use crate::theme;
use crate::widgets::{self, fmt_bytes, fmt_count, fmt_rate, fmt_uptime};

#[derive(PartialEq, Clone, Copy)]
pub enum Device {
    Cpu,
    Memory,
    Disk,
    Network,
    /// Index into `Snapshot::gpus`.
    Gpu(usize),
}

const RAIL_W: f32 = 248.0;

fn card(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, CornerRadius::same(6), theme::LAYER);
    p.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, theme::STROKE), StrokeKind::Inside);
}

/// Chart with Argus's 4 x 6 grid behind it.
fn grid_chart(p: &egui::Painter, r: Rect, data: &VecDeque<f32>, max: f32, color: Color32) {
    card(p, r);
    let inner = r.shrink(1.0);
    for i in 1..4 {
        let y = inner.top() + inner.height() * i as f32 / 4.0;
        p.line_segment([pos2(inner.left(), y), pos2(inner.right(), y)], Stroke::new(1.0, theme::STROKE));
    }
    for i in 1..6 {
        let x = inner.left() + inner.width() * i as f32 / 6.0;
        p.line_segment([pos2(x, inner.top()), pos2(x, inner.bottom())], Stroke::new(1.0, theme::STROKE));
    }
    widgets::chart(&p.with_clip_rect(inner), inner, data, max, color, HISTORY_LEN);
}

impl App {
    pub(super) fn performance(&mut self, ui: &mut egui::Ui) {
        let s = self.snap.clone();
        let h = self.history.clone();
        let full = ui.max_rect();
        let disk_max = widgets::scale(&h.disk, 1048576.0);
        let net_max = widgets::scale(&h.net, 131072.0);

        // ---- rail ----
        let rail = Rect::from_min_size(full.min, vec2(RAIL_W, full.height()));
        let mut rail_ui = ui.new_child(egui::UiBuilder::new().max_rect(rail));
        let mut items: Vec<(Device, String, String, &VecDeque<f32>, f32, Color32)> = vec![
            (Device::Cpu, "CPU".into(), format!("{:.0}%  {:.2} GHz", s.cpu_total, s.freq_mhz as f64 / 1000.0), &h.cpu, 100.0, theme::CPU),
            (
                Device::Memory,
                "Memory".into(),
                format!("{:.1} / {:.1} GB", s.mem_used as f64 / 1073741824.0, s.mem_total as f64 / 1073741824.0),
                &h.mem,
                100.0,
                theme::MEM,
            ),
            (Device::Disk, "Disk".into(), fmt_rate(s.disk_r + s.disk_w), &h.disk, disk_max, theme::IO),
            (Device::Network, "Network".into(), fmt_rate(s.net_rx + s.net_tx), &h.net, net_max, theme::NET),
        ];
        // One entry per adapter, as Task Manager and Argus list them.
        for (i, (g, q)) in s.gpus.iter().zip(&h.gpus).enumerate() {
            items.push((Device::Gpu(i), format!("GPU {i}"), format!("{:.0}%  {}", g.util, g.name), q, 100.0, theme::GPU));
        }
        // A GPU that went away (driver restart) falls back to the CPU page.
        if let Device::Gpu(i) = self.perf
            && i >= s.gpus.len()
        {
            self.perf = Device::Cpu;
        }
        rail_ui.spacing_mut().item_spacing.y = 4.0;
        for (id, name, val, data, max, color) in items {
            let (r, resp) = rail_ui.allocate_exact_size(vec2(RAIL_W - 8.0, 58.0), Sense::click());
            let p = rail_ui.painter();
            let on = self.perf == id;
            if on {
                p.rect_filled(r, CornerRadius::same(6), theme::LAYER_STRONG);
                p.rect_filled(Rect::from_center_size(pos2(r.left() + 2.0, r.center().y), vec2(3.0, 16.0)), CornerRadius::same(2), theme::ACCENT);
            } else if resp.hovered() {
                p.rect_filled(r, CornerRadius::same(6), theme::HOVER);
            }
            p.text(pos2(r.left() + 14.0, r.top() + 19.0), Align2::LEFT_CENTER, &name, theme::text(14.0), theme::INK);
            p.with_clip_rect(Rect::from_min_max(r.min, pos2(r.right() - 92.0, r.bottom())))
                .text(pos2(r.left() + 14.0, r.top() + 40.0), Align2::LEFT_CENTER, val, theme::text(12.0), theme::INK2);
            widgets::chart(p, Rect::from_min_size(pos2(r.right() - 84.0, r.top() + 16.0), vec2(72.0, 28.0)), data, max, color, HISTORY_LEN);
            if resp.clicked() {
                self.perf = id;
            }
        }

        // ---- page ----
        let page = Rect::from_min_max(pos2(rail.right() + 16.0, full.top()), full.max);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(page));
        if let Device::Gpu(i) = self.perf {
            self.gpu_page(&mut ui, i, &s, &h);
            return;
        }
        let empty = VecDeque::new();
        let (title, subtitle, color, data, max): (String, &str, Color32, &VecDeque<f32>, f32) = match self.perf {
            Device::Cpu => ("CPU".into(), &s.cpu_brand, theme::CPU, &h.cpu, 100.0),
            Device::Memory => ("Memory".into(), "", theme::MEM, &h.mem, 100.0),
            Device::Disk => ("Disk".into(), "", theme::IO, &h.disk, disk_max),
            Device::Network => ("Network".into(), "", theme::NET, &h.net, net_max),
            Device::Gpu(i) => (format!("GPU {i}"), &s.gpus[i].name, theme::GPU, h.gpus.get(i).unwrap_or(&empty), 100.0),
        };
        let (tr, _) = ui.allocate_exact_size(vec2(page.width(), 40.0), Sense::hover());
        let t = ui.painter().text(pos2(tr.left(), tr.center().y), Align2::LEFT_CENTER, &title, theme::strong(26.0), theme::INK);
        if !subtitle.is_empty() {
            ui.painter().text(pos2(t.right() + 14.0, tr.center().y + 4.0), Align2::LEFT_CENTER, subtitle, theme::text(13.0), theme::INK2);
        }

        let stats: Vec<(&str, String)> = match self.perf {
            Device::Cpu => {
                let mut v = vec![("Utilization", format!("{:.0}%", s.cpu_total)), ("Speed", format!("{:.2} GHz", s.freq_mhz as f64 / 1000.0))];
                // The reading needs PawnIO and administrator rights; say which
                // is missing rather than hide it (Settings explains more).
                use veyron_core::cputemp::Status as T;
                match (s.cpu_temp, veyron_core::cputemp::status()) {
                    (Some(t), _) => v.push(("Temperature", format!("{t:.0} \u{b0}C"))),
                    (None, T::NeedsAdmin) => v.push(("Temperature", "Admin only".into())),
                    (None, T::NotInstalled) => v.push(("Temperature", "Needs PawnIO".into())),
                    _ => {}
                }
                v.extend([
                ("Processes", s.procs.len().saturating_sub(1).to_string()),
                ("Threads", fmt_count(s.threads)),
                ("Handles", fmt_count(s.handles)),
                ("Up time", fmt_uptime(s.uptime_s)),
                ]);
                v
            }
            Device::Memory => vec![
                ("In use", fmt_bytes(s.mem_used)),
                ("Available", fmt_bytes(s.mem_total.saturating_sub(s.mem_used))),
                ("Total", fmt_bytes(s.mem_total)),
            ],
            Device::Disk => vec![("Read", fmt_rate(s.disk_r)), ("Write", fmt_rate(s.disk_w))],
            Device::Network => vec![("Receive", fmt_rate(s.net_rx)), ("Send", fmt_rate(s.net_tx))],
            Device::Gpu(i) => {
                let g = &s.gpus[i];
                vec![
                    ("Utilization", format!("{:.0}%", g.util)),
                    ("Dedicated memory", format!("{} / {}", fmt_bytes(g.dedicated_used), fmt_bytes(g.dedicated_total))),
                    ("Shared memory", format!("{} / {}", fmt_bytes(g.shared_used), fmt_bytes(g.shared_total))),
                ]
            }
        };
        let (sr, _) = ui.allocate_exact_size(vec2(page.width(), 54.0), Sense::hover());
        let mut x = sr.left();
        for (k, v) in &stats {
            ui.painter().text(pos2(x, sr.top() + 10.0), Align2::LEFT_CENTER, *k, theme::text(12.0), theme::INK2);
            let vr = ui.painter().text(pos2(x, sr.top() + 34.0), Align2::LEFT_CENTER, v, theme::text(20.0), theme::INK);
            x = vr.right().max(x + 70.0) + 28.0;
        }
        ui.add_space(6.0);
        // Measured before the scroll area, whose content height is unbounded.
        let avail = (ui.available_height() - 8.0).max(0.0);
        let n = h.cores.len().max(1);
        let gap = 6.0;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut ui, |ui| {
            let w = ui.available_width();
            // CPU: the fewest rows whose tiles are still 150 px wide, so the
            // grid is even (6 x 2 for 12 threads); the chart takes 45 % of the
            // height and the tiles share the rest. Other devices: the chart
            // fills the page. Minimum sizes keep small windows readable.
            let rows = (1..=n).find(|r| {
                let cols = n.div_ceil(*r);
                (w - gap * (cols - 1) as f32) / cols as f32 >= 150.0
            }).unwrap_or(n);
            let cols = n.div_ceil(rows);
            let (chart_h, tile_h) = if self.perf == Device::Cpu {
                let chart_h = (avail * 0.45).max(168.0);
                let tile_h = ((avail - chart_h - 10.0 - gap * (rows - 1) as f32) / rows as f32).clamp(80.0, 220.0);
                (chart_h, tile_h)
            } else if self.perf == Device::Disk {
                ((avail * 0.42).max(180.0), 0.0)
            } else {
                (avail.max(260.0), 0.0)
            };
            let (cr, _) = ui.allocate_exact_size(vec2(w, chart_h), Sense::hover());
            grid_chart(ui.painter(), cr, data, max, color);
            ui.painter().text(cr.left_top() + vec2(10.0, 12.0), Align2::LEFT_CENTER, "60 seconds", theme::text(11.0), theme::INK3);
            if self.perf == Device::Disk {
                self.disk_health(ui, w);
                return;
            }
            if self.perf != Device::Cpu {
                return;
            }
            ui.add_space(10.0);
            let cw = (w - gap * (cols - 1) as f32) / cols as f32;
            for chunk in (0..h.cores.len()).collect::<Vec<_>>().chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &i in chunk {
                        let (r, _) = ui.allocate_exact_size(vec2(cw, tile_h), Sense::hover());
                        let p = ui.painter();
                        card(p, r);
                        let plot = Rect::from_min_max(pos2(r.left() + 1.0, r.top() + 22.0), pos2(r.right() - 1.0, r.bottom() - 1.0));
                        widgets::chart(&p.with_clip_rect(plot), plot, &h.cores[i], 100.0, theme::CPU, HISTORY_LEN);
                        p.text(r.left_top() + vec2(8.0, 11.0), Align2::LEFT_CENTER, format!("CPU {i}"), theme::text(11.0), theme::INK2);
                        p.text(
                            r.right_top() + vec2(-8.0, 11.0),
                            Align2::RIGHT_CENTER,
                            format!("{:.0}%", s.cores.get(i).copied().unwrap_or(0.0)),
                            theme::text(11.0),
                            theme::INK,
                        );
                    }
                });
                ui.add_space(gap - ui.spacing().item_spacing.y);
            }
        });
    }
}

/// Sizes and amounts as drive makers state them (decimal: 512 GB, 75 TB).
fn fmt_decimal(b: u128) -> String {
    let b = b as f64;
    let (v, unit) = if b >= 1e15 {
        (b / 1e15, "PB")
    } else if b >= 1e12 {
        (b / 1e12, "TB")
    } else if b >= 1e9 {
        (b / 1e9, "GB")
    } else {
        (b / 1e6, "MB")
    };
    if v >= 100.0 { format!("{v:.0} {unit}") } else { format!("{v:.1} {unit}") }
}

fn health_color(h: veyron_core::health::Health) -> Color32 {
    use veyron_core::health::Health;
    match h {
        Health::Good => theme::NET,
        Health::Caution => theme::IO,
        Health::Bad => theme::DANGER,
        Health::Unknown => theme::INK3,
    }
}

impl App {
    /// Disk page, under the chart: one card per physical disk with its
    /// health (NVMe health log or SMART), refreshed once a minute while the
    /// page is open.
    fn disk_health(&mut self, ui: &mut egui::Ui, w: f32) {
        let stale = self.pages.disks_asked.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60));
        if stale {
            self.pages.disks_asked = Some(std::time::Instant::now());
            self.pages.send(veyron_core::Request::DiskHealth);
        }
        ui.add_space(14.0);
        ui.label(egui::RichText::new("Drives").font(theme::strong(16.0)).color(theme::INK));
        ui.add_space(4.0);
        if self.pages.disks.is_empty() {
            ui.label(egui::RichText::new("Reading drive health…").font(theme::text(12.0)).color(theme::INK2));
            return;
        }
        for d in &self.pages.disks {
            let mut stats: Vec<(&str, String)> = Vec::new();
            if let Some(t) = d.temp_c {
                stats.push(("Temperature", format!("{t} °C")));
            }
            if let Some(l) = d.life_left {
                stats.push(("Life left", format!("{l}%")));
            }
            if let Some((s, t)) = d.spare {
                stats.push(("Spare", format!("{s}% (min {t}%)")));
            }
            if let Some(h) = d.power_on_hours {
                stats.push(("Powered on", format!("{} h", fmt_count(h))));
            }
            if let Some(c) = d.power_cycles {
                stats.push(("Power cycles", fmt_count(c)));
            }
            if let Some(b) = d.read_bytes {
                stats.push(("Data read", fmt_decimal(b)));
            }
            if let Some(b) = d.written_bytes {
                stats.push(("Data written", fmt_decimal(b)));
            }
            if let Some(n) = d.unsafe_shutdowns {
                stats.push(("Unsafe shutdowns", fmt_count(n)));
            }
            for (label, v) in [("Media errors", d.media_errors), ("Reallocated", d.reallocated), ("Pending", d.pending), ("Uncorrectable", d.uncorrectable)] {
                if let Some(n) = v {
                    stats.push((label, fmt_count(n)));
                }
            }
            let cell_w = 150.0;
            let per_row = ((w - 32.0) / cell_w).floor().max(1.0) as usize;
            let rows = stats.len().div_ceil(per_row);
            let lines = d.warnings.len() + d.note.is_some() as usize;
            let h = 58.0 + rows as f32 * 44.0 + lines as f32 * 18.0 + if lines > 0 { 6.0 } else { 0.0 };
            let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
            let p = ui.painter();
            card(p, r);
            let left = r.left() + 16.0;
            p.text(pos2(left, r.top() + 20.0), Align2::LEFT_CENTER, if d.model.is_empty() { "Disk" } else { &d.model }, theme::strong(14.0), theme::INK);
            let kind = match d.rotational {
                Some(true) => " · HDD",
                Some(false) => " · SSD",
                None => "",
            };
            let size = if d.size > 0 { format!(" · {}", fmt_decimal(d.size as u128)) } else { String::new() };
            p.text(pos2(left, r.top() + 40.0), Align2::LEFT_CENTER, format!("Disk {} · {}{size}{kind}", d.index, d.bus), theme::text(12.0), theme::INK2);
            // Health badge, top right.
            let color = health_color(d.health);
            let label = d.health.label();
            let galley = p.layout_no_wrap(label.into(), theme::strong(12.0), color);
            let badge = Rect::from_min_size(pos2(r.right() - 16.0 - galley.size().x - 26.0, r.top() + 10.0), vec2(galley.size().x + 26.0, 22.0));
            p.rect_filled(badge, CornerRadius::same(11), color.gamma_multiply(0.16));
            p.circle_filled(pos2(badge.left() + 11.0, badge.center().y), 3.5, color);
            p.galley(pos2(badge.left() + 19.0, badge.center().y - galley.size().y / 2.0), galley, color);
            let mut y = r.top() + 58.0;
            for chunk in stats.chunks(per_row) {
                let mut x = left;
                for (k, v) in chunk {
                    p.text(pos2(x, y + 8.0), Align2::LEFT_CENTER, *k, theme::text(11.0), theme::INK3);
                    p.text(pos2(x, y + 27.0), Align2::LEFT_CENTER, v, theme::text(15.0), theme::INK);
                    x += cell_w;
                }
                y += 44.0;
            }
            if lines > 0 {
                y += 6.0;
            }
            for wtext in &d.warnings {
                p.text(pos2(left, y + 8.0), Align2::LEFT_CENTER, format!("⚠ {wtext}"), theme::text(12.0), color);
                y += 18.0;
            }
            if let Some(n) = &d.note {
                p.text(pos2(left, y + 8.0), Align2::LEFT_CENTER, n, theme::text(12.0), theme::INK2);
            }
            ui.add_space(8.0);
        }
    }
}
