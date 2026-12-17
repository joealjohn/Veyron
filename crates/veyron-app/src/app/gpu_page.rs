//! The GPU view of the Performance page, laid out like Argus's: a header with
//! the adapter's figures, a grid of engine charts (only engines active in
//! the last minute, "smart display"), dedicated and shared memory charts, the
//! adapter's facts, and the processes using it.

use std::collections::VecDeque;

use eframe::egui::{self, Align2, Color32, CornerRadius, Painter, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use veyron_core::{AdapterUse, History, HISTORY_LEN, ProcInfo, Snapshot};

use super::App;
use crate::theme;
use crate::widgets::{self, fmt_bytes};

const GAP: f32 = 8.0;
const ENGINE_H: f32 = 124.0;
const ENGINE_MIN_W: f32 = 220.0;
const MEMORY_H: f32 = 150.0;
const ROW_H: f32 = 34.0;

fn card(p: &Painter, r: Rect) {
    p.rect_filled(r, theme::RADIUS, theme::LAYER);
    p.rect_stroke(r, theme::RADIUS, Stroke::new(1.0, theme::STROKE), StrokeKind::Inside);
}

/// Faint 4 x 6 grid behind a chart, as on Argus's charts.
fn grid(p: &Painter, r: Rect, rows: usize, cols: usize) {
    let s = Stroke::new(1.0, theme::alpha(Color32::WHITE, 0.035));
    for i in 1..rows {
        let y = r.top() + r.height() * i as f32 / rows as f32;
        p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], s);
    }
    for i in 1..cols {
        let x = r.left() + r.width() * i as f32 / cols as f32;
        p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], s);
    }
}

/// A titled chart card: label at the top left, value at the top right, the
/// chart filling the rest, clipped to the card's rounded corners.
fn chart_card(p: &Painter, r: Rect, label: &str, value: &str, sub: &str, data: &VecDeque<f32>, max: f32, color: Color32) {
    card(p, r);
    p.text(r.left_top() + vec2(14.0, 18.0), Align2::LEFT_CENTER, label, theme::text(13.0), theme::INK2);
    let v = p.text(r.right_top() + vec2(-14.0, 18.0), Align2::RIGHT_CENTER, value, theme::strong(15.0), theme::INK);
    if !sub.is_empty() {
        p.text(pos2(v.left() - 8.0, v.center().y + 1.0), Align2::RIGHT_CENTER, sub, theme::text(12.0), theme::INK3);
    }
    let plot = Rect::from_min_max(pos2(r.left() + 1.0, r.top() + 36.0), pos2(r.right() - 1.0, r.bottom() - 1.0));
    grid(p, plot, 4, 6);
    p.line_segment([pos2(plot.left(), plot.top()), pos2(plot.right(), plot.top())], Stroke::new(1.0, theme::STROKE));
    widgets::chart(&p.with_clip_rect(plot.shrink2(vec2(0.0, 0.5))), plot, data, max, color, HISTORY_LEN);
}

/// Places `n` cells in rows of at most `cols`; when they do not fill an even
/// grid, the first cell spans the spare columns of the first row (Argus's
/// "Grid" layout). Returns (row, column, span) per cell and the row count.
fn layout(n: usize, cols: usize) -> (Vec<(usize, usize, usize)>, usize) {
    let cols = cols.clamp(1, n.max(1));
    let rows = n.div_ceil(cols);
    let first_row = n - cols * (rows - 1);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if i < first_row {
            let span = if i == 0 { cols - first_row + 1 } else { 1 };
            let col = if i == 0 { 0 } else { cols - first_row + i };
            out.push((0, col, span));
        } else {
            let j = i - first_row;
            out.push((1 + j / cols, j % cols, 1));
        }
    }
    (out, rows)
}

impl App {
    pub(super) fn gpu_page(&mut self, ui: &mut egui::Ui, i: usize, s: &Snapshot, h: &History) {
        let g = &s.gpus[i];
        let page = ui.max_rect();
        let empty = VecDeque::new();

        // ---- title ----
        let (tr, _) = ui.allocate_exact_size(vec2(page.width(), 40.0), Sense::hover());
        let p = ui.painter();
        let t = p.text(pos2(tr.left(), tr.center().y), Align2::LEFT_CENTER, format!("GPU {i}"), theme::strong(26.0), theme::INK);
        let n = p.text(pos2(t.right() + 14.0, tr.center().y + 4.0), Align2::LEFT_CENTER, &g.name, theme::text(13.0), theme::INK2);
        let kind = if g.unified { "Integrated" } else { "Discrete" };
        let pill = p.layout_no_wrap(kind.into(), theme::text(11.5), theme::INK2);
        let pr = Rect::from_min_size(pos2(n.right() + 10.0, tr.center().y - 7.0), vec2(pill.size().x + 16.0, 20.0));
        p.rect_stroke(pr, CornerRadius::same(10), Stroke::new(1.0, theme::STROKE_STRONG), StrokeKind::Inside);
        p.galley(pr.center() - pill.size() / 2.0, pill, theme::INK2);

        // ---- figures ----
        let stats = [
            ("Utilization", format!("{:.0}%", g.util)),
            ("Dedicated GPU memory", format!("{} / {}", fmt_bytes(g.dedicated_used), fmt_bytes(g.dedicated_total))),
            ("Shared GPU memory", format!("{} / {}", fmt_bytes(g.shared_used), fmt_bytes(g.shared_total))),
            ("GPU memory", format!("{} / {}", fmt_bytes(g.dedicated_used + g.shared_used), fmt_bytes(g.dedicated_total + g.shared_total))),
        ];
        let (sr, _) = ui.allocate_exact_size(vec2(page.width(), 56.0), Sense::hover());
        let mut x = sr.left();
        for (k, v) in &stats {
            let p = ui.painter();
            p.text(pos2(x, sr.top() + 10.0), Align2::LEFT_CENTER, *k, theme::text(12.0), theme::INK2);
            let vr = p.text(pos2(x, sr.top() + 35.0), Align2::LEFT_CENTER, v, theme::text(20.0), theme::INK);
            x = vr.right().max(x + 90.0) + 32.0;
        }
        ui.add_space(4.0);

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let w = ui.available_width();

            // ---- engine charts: engines active in the last minute ----
            let hist = h.gpu_engines.get(i);
            let series = |phys: u32, node: u32| -> &VecDeque<f32> {
                hist.and_then(|v| v.iter().find(|(k, _)| *k == (phys, node))).map(|(_, q)| q).unwrap_or(&empty)
            };
            let mut shown: Vec<_> =
                g.engines.iter().filter(|e| e.util >= 0.5 || series(e.phys, e.node).iter().any(|&v| v >= 0.5)).collect();
            if shown.is_empty() {
                shown = g.engines.iter().take(1).collect();
            }
            // Same-named engines (two Copy nodes) are told apart by number.
            let label = |e: &veyron_core::EngineStat| -> String {
                let same: Vec<_> = shown.iter().filter(|o| o.name == e.name).collect();
                match same.iter().position(|o| (o.phys, o.node) == (e.phys, e.node)) {
                    Some(at) if same.len() > 1 => format!("{} {}", e.name, at + 1),
                    _ => e.name.to_string(),
                }
            };
            if shown.is_empty() {
                let (r, _) = ui.allocate_exact_size(vec2(w, ENGINE_H), Sense::hover());
                chart_card(ui.painter(), r, "Utilization", &format!("{:.0}%", g.util), "", h.gpus.get(i).unwrap_or(&empty), 100.0, theme::GPU);
            } else {
                let cols = (((w + GAP) / (ENGINE_MIN_W + GAP)).floor() as usize).clamp(1, 4);
                let (cells, rows) = layout(shown.len(), cols);
                let cols = cols.min(shown.len());
                let cw = (w - GAP * (cols - 1) as f32) / cols as f32;
                let (area, _) = ui.allocate_exact_size(vec2(w, rows as f32 * ENGINE_H + (rows - 1) as f32 * GAP), Sense::hover());
                let p = ui.painter();
                for (e, (row, col, span)) in shown.iter().zip(cells) {
                    let r = Rect::from_min_size(
                        pos2(area.left() + col as f32 * (cw + GAP), area.top() + row as f32 * (ENGINE_H + GAP)),
                        vec2(cw * span as f32 + GAP * (span - 1) as f32, ENGINE_H),
                    );
                    chart_card(p, r, &label(e), &format!("{:.0}%", e.util), "", series(e.phys, e.node), 100.0, theme::GPU);
                }
            }
            ui.add_space(GAP);

            // ---- memory charts ----
            let mw = (w - GAP) / 2.0;
            let (mr, _) = ui.allocate_exact_size(vec2(w, MEMORY_H), Sense::hover());
            let p = ui.painter();
            for (k, (label, used, total, data)) in [
                ("Dedicated GPU memory", g.dedicated_used, g.dedicated_total, h.gpu_dedicated.get(i)),
                ("Shared GPU memory", g.shared_used, g.shared_total, h.gpu_shared.get(i)),
            ]
            .into_iter()
            .enumerate()
            {
                let r = Rect::from_min_size(pos2(mr.left() + k as f32 * (mw + GAP), mr.top()), vec2(mw, MEMORY_H));
                chart_card(p, r, label, &fmt_bytes(used), &format!("of {}", fmt_bytes(total)), data.unwrap_or(&empty), total.max(1) as f32, theme::GPU);
            }
            ui.add_space(GAP);

            // ---- facts ----
            let facts = [
                ("Vendor", if g.vendor.is_empty() { "Unknown".to_string() } else { g.vendor.to_string() }),
                ("Driver version", g.driver.clone().unwrap_or_else(|| "Unknown".into())),
                ("Type", if g.unified { "Integrated (shares system memory)".into() } else { "Discrete (own video memory)".into() }),
                ("Engines", g.engines.len().to_string()),
            ];
            let fh = 64.0;
            let (fr, _) = ui.allocate_exact_size(vec2(w, fh), Sense::hover());
            let p = ui.painter();
            card(p, fr);
            let fw = (fr.width() - 16.0) / facts.len() as f32;
            for (k, (key, val)) in facts.iter().enumerate() {
                let x = fr.left() + 16.0 + k as f32 * fw;
                if k > 0 {
                    p.line_segment([pos2(x - 12.0, fr.top() + 14.0), pos2(x - 12.0, fr.bottom() - 14.0)], Stroke::new(1.0, theme::STROKE));
                }
                p.text(pos2(x, fr.top() + 22.0), Align2::LEFT_CENTER, *key, theme::text(12.0), theme::INK2);
                p.with_clip_rect(Rect::from_min_max(pos2(x, fr.top()), pos2(x + fw - 20.0, fr.bottom())))
                    .text(pos2(x, fr.top() + 43.0), Align2::LEFT_CENTER, val, theme::text(13.5), theme::INK);
            }
            ui.add_space(GAP);

            // ---- processes on this adapter ----
            self.gpu_processes(ui, i, s, w);
        });
    }

    fn gpu_processes(&mut self, ui: &mut egui::Ui, i: usize, s: &Snapshot, w: f32) {
        let mut top: Vec<(&ProcInfo, AdapterUse)> = s
            .procs
            .iter()
            .filter_map(|p| p.gpu_per_adapter.iter().find(|a| a.adapter == i).map(|a| (p, *a)))
            .filter(|(_, a)| a.util >= 0.1 || a.dedicated > 0)
            .collect();
        top.sort_by(|a, b| b.1.util.total_cmp(&a.1.util).then(b.1.dedicated.cmp(&a.1.dedicated)));
        top.truncate(10);

        let header = 44.0;
        let h = header + ROW_H * top.len().max(1) as f32 + 6.0;
        let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        card(&p, r);
        // Columns, right to left: dedicated memory, GPU, engine.
        let c_mem = r.right() - 16.0;
        let c_gpu = c_mem - 130.0;
        let c_eng = c_gpu - 190.0;
        p.text(pos2(r.left() + 16.0, r.top() + 22.0), Align2::LEFT_CENTER, "Processes using this GPU", theme::strong(14.0), theme::INK);
        for (x, label) in [(c_eng, "Engine"), (c_gpu, "GPU"), (c_mem, "Dedicated memory")] {
            let align = if label == "Engine" { Align2::LEFT_CENTER } else { Align2::RIGHT_CENTER };
            p.text(pos2(x, r.top() + 22.0), align, label, theme::text(12.0), theme::INK2);
        }
        p.line_segment([pos2(r.left() + 1.0, r.top() + header), pos2(r.right() - 1.0, r.top() + header)], Stroke::new(1.0, theme::STROKE));
        if top.is_empty() {
            p.text(pos2(r.left() + 16.0, r.top() + header + ROW_H / 2.0), Align2::LEFT_CENTER, "No process is using this GPU.", theme::text(13.0), theme::INK3);
            return;
        }
        for (k, (proc_, a)) in top.iter().enumerate() {
            let row = Rect::from_min_size(pos2(r.left() + 1.0, r.top() + header + k as f32 * ROW_H), vec2(r.width() - 2.0, ROW_H));
            let cy = row.center().y;
            // Heat behind the GPU figure, as in the process table.
            let heat = theme::heat_percent(a.util);
            if heat != Color32::TRANSPARENT {
                p.rect_filled(Rect::from_min_max(pos2(c_gpu - 84.0, row.top() + 1.0), pos2(c_gpu + 8.0, row.bottom() - 1.0)), CornerRadius::same(4), heat);
            }
            let ir = Rect::from_center_size(pos2(r.left() + 26.0, cy), vec2(theme::ICON, theme::ICON));
            match proc_.icon.and_then(|id| self.icons.get(&ctx, id)) {
                Some(tex) => {
                    p.image(tex, ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => widgets::generic_exe(&p, ir),
            }
            let name = p.with_clip_rect(Rect::from_min_max(row.min, pos2(c_eng - 16.0, row.bottom())));
            let t = name.text(pos2(r.left() + 46.0, cy), Align2::LEFT_CENTER, super::display_name(proc_), theme::text(13.5), theme::INK);
            name.text(pos2(t.right() + 8.0, cy), Align2::LEFT_CENTER, proc_.pid.to_string(), theme::text(12.0), theme::INK3);
            // The engine this process is busiest on, on this adapter.
            let engine = proc_
                .gpu_engines
                .iter()
                .filter(|e| e.adapter == i && e.util > 0.0)
                .max_by(|x, y| x.util.total_cmp(&y.util))
                .and_then(|e| s.gpus[i].engines.iter().find(|g| (g.phys, g.node) == (e.phys, e.node)))
                .map(|e| e.name.to_string())
                .unwrap_or_else(|| "—".into());
            p.text(pos2(c_eng, cy), Align2::LEFT_CENTER, engine, theme::text(12.5), theme::INK2);
            let dim = a.util < 0.05;
            p.text(pos2(c_gpu, cy), Align2::RIGHT_CENTER, format!("{:.1}%", a.util), theme::text(13.0), if dim { theme::INK3 } else { theme::INK });
            p.text(pos2(c_mem, cy), Align2::RIGHT_CENTER, fmt_bytes(a.dedicated), theme::text(13.0), theme::INK);
            if k + 1 < top.len() {
                p.line_segment([pos2(r.left() + 16.0, row.bottom()), pos2(r.right() - 16.0, row.bottom())], Stroke::new(1.0, theme::alpha(Color32::WHITE, 0.03)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::layout;

    #[test]
    fn first_engine_spans_the_spare_cells() {
        // 3 engines in 2 columns: the first fills row 0, two below.
        assert_eq!(layout(3, 2), (vec![(0, 0, 2), (1, 0, 1), (1, 1, 1)], 2));
        // 4 in 4: one even row.
        assert_eq!(layout(4, 4).1, 1);
        // 5 in 4: first row has 1 cell spanning all 4.
        assert_eq!(layout(5, 4).0[0], (0, 0, 4));
        // Fewer engines than columns: one row, no span.
        assert_eq!(layout(2, 4), (vec![(0, 0, 1), (0, 1, 1)], 1));
    }
}
