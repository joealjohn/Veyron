//! The process list, laid out like Argus's: a header with column totals,
//! coloured section rows, icon + name + exe per row, heat-shaded cells.

use eframe::egui::{self, Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use veyron_core::Category;

use super::{App, Kind, Row, SortCol};
use crate::theme;
use crate::widgets::{self, fmt_bytes, fmt_rate};

const COLS: [(&str, SortCol, f32); 6] = [
    ("PID", SortCol::Pid, 72.0),
    ("CPU", SortCol::Cpu, 84.0),
    ("Memory", SortCol::Mem, 100.0),
    ("Disk read", SortCol::DiskR, 106.0),
    ("Disk write", SortCol::DiskW, 106.0),
    ("GPU", SortCol::Gpu, 80.0),
];
const PAD: f32 = 16.0;
const HEADER_H: f32 = 56.0;

pub fn group_color(c: Category) -> Color32 {
    match c {
        Category::App => theme::GROUP_APPS,
        Category::Background => theme::GROUP_BACKGROUND,
        Category::Windows => theme::GROUP_WINDOWS,
    }
}

enum Action {
    Toggle(String, Kind),
    Select(String),
    End(Vec<u32>, bool),
    Reveal(String),
    Copy(String),
}

impl App {
    pub(super) fn table(&mut self, ui: &mut egui::Ui) {
        let rows = self.build_rows();
        let outer = ui.max_rect();
        ui.painter().rect_filled(outer, theme::RADIUS, theme::LAYER);
        ui.painter().rect_stroke(outer, theme::RADIUS, Stroke::new(1.0, theme::STROKE), StrokeKind::Inside);

        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(outer.shrink2(vec2(1.0, 1.0))));
        let mut actions = Vec::new();
        self.header(&mut ui, &mut actions);
        ui.painter().line_segment(
            [pos2(outer.left() + 1.0, ui.cursor().top()), pos2(outer.right() - 1.0, ui.cursor().top())],
            Stroke::new(1.0, theme::STROKE),
        );

        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(&mut ui, theme::ROW_H, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in &rows[range] {
                self.row(ui, &ctx, row, &mut actions);
            }
        });

        for a in actions {
            match a {
                Action::Toggle(k, kind) => self.toggle(&k, kind),
                Action::Select(k) => self.selected = if self.selected.as_deref() == Some(&k) { None } else { Some(k) },
                Action::End(pids, tree) => self.end(&pids, tree),
                Action::Reveal(path) => {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
                }
                Action::Copy(t) => ui.ctx().copy_text(t),
            }
        }
    }

    fn header(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let _ = actions;
        let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::hover());
        let p = ui.painter().clone();
        let s = &self.snap;
        let count = s.procs.iter().filter(|p| p.pid != 0).count();
        let mem_pct = s.mem_used as f64 / s.mem_total.max(1) as f64 * 100.0;

        let mut clicked = None;
        let mut right = hr.right() - PAD;
        for (name, col, w) in COLS.iter().rev() {
            let r = Rect::from_min_max(pos2(right - w, hr.top()), pos2(right, hr.bottom()));
            let resp = ui.interact(r, egui::Id::unique(("col", *name)), Sense::click());
            if resp.hovered() {
                p.rect_filled(r.shrink(3.0), CornerRadius::same(4), theme::HOVER);
            }
            let total = match col {
                SortCol::Cpu => format!("{:.0}%", s.cpu_total),
                SortCol::Mem => format!("{mem_pct:.0}%"),
                SortCol::DiskR => fmt_rate(s.disk_r),
                SortCol::DiskW => fmt_rate(s.disk_w),
                SortCol::Gpu if !s.gpus.is_empty() => format!("{:.0}%", super::gpu_total(s)),
                _ => String::new(),
            };
            p.text(pos2(right - 8.0, hr.top() + 20.0), Align2::RIGHT_CENTER, total, theme::strong(16.0), theme::INK);
            let on = self.sort == *col;
            let lr = p.text(pos2(right - 8.0, hr.top() + 41.0), Align2::RIGHT_CENTER, *name, theme::text(12.0), if on { theme::INK } else { theme::INK2 });
            if on {
                widgets::sort_arrow(&p, pos2(lr.left() - 8.0, lr.center().y), self.desc, theme::INK2);
            }
            if resp.clicked() {
                clicked = Some(*col);
            }
            right -= w;
        }

        p.text(pos2(hr.left() + PAD, hr.top() + 20.0), Align2::LEFT_CENTER, format!("{count} processes"), theme::strong(16.0), theme::INK);
        let nr = Rect::from_min_max(pos2(hr.left() + 8.0, hr.top() + 30.0), pos2(hr.left() + 90.0, hr.bottom() - 4.0));
        let resp = ui.interact(nr, egui::Id::unique("col-name"), Sense::click());
        let on = self.sort == SortCol::Name;
        let lr = p.text(pos2(hr.left() + PAD, hr.top() + 41.0), Align2::LEFT_CENTER, "Name", theme::text(12.0), if on { theme::INK } else { theme::INK2 });
        if on {
            widgets::sort_arrow(&p, pos2(lr.right() + 8.0, lr.center().y), self.desc, theme::INK2);
        }
        if resp.clicked() {
            clicked = Some(SortCol::Name);
        }

        if let Some(c) = clicked {
            if self.sort == c {
                self.desc = !self.desc;
            } else {
                self.sort = c;
                // Names read A→Z; numbers are most useful largest first.
                self.desc = c != SortCol::Name && c != SortCol::Pid;
            }
        }
    }

    fn row(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, row: &Row, actions: &mut Vec<Action>) {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_H), Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let p = ui.painter().clone();
        let selected = self.selected.as_deref() == Some(row.key.as_str());
        let color = group_color(row.category);

        if row.kind == Kind::Section {
            p.rect_filled(rect, CornerRadius::ZERO, theme::alpha(color, 0.07));
        } else if selected {
            p.rect_filled(rect, CornerRadius::ZERO, theme::alpha(theme::ACCENT, 0.16));
        } else if resp.hovered() {
            p.rect_filled(rect, CornerRadius::ZERO, theme::HOVER);
        }

        // ---- numeric cells, right to left ----
        let mut right = rect.right() - PAD;
        let cells: [(Color32, String); 6] = [
            (Color32::TRANSPARENT, row.pid.map(|x| x.to_string()).unwrap_or_default()),
            (theme::heat_percent(row.cpu), format!("{:.1}%", row.cpu)),
            (theme::heat_memory(row.mem), fmt_bytes(row.mem)),
            (theme::heat_rate(row.disk_r), fmt_rate(row.disk_r)),
            (theme::heat_rate(row.disk_w), fmt_rate(row.disk_w)),
            (theme::heat_percent(row.gpu), format!("{:.1}%", row.gpu)),
        ];
        for (i, ((_, _, w), (heat, text))) in COLS.iter().zip(cells.iter()).enumerate().rev() {
            let cell = Rect::from_min_max(pos2(right - w + 2.0, rect.top()), pos2(right, rect.bottom()));
            if row.kind != Kind::Section && *heat != Color32::TRANSPARENT {
                p.rect_filled(cell, CornerRadius::ZERO, *heat);
            }
            let dim = row.kind == Kind::Section || i == 0 || text == "0" || text == "0.0%";
            p.text(pos2(right - 8.0, rect.center().y), Align2::RIGHT_CENTER, text, theme::text(13.0), if dim { theme::INK3 } else { theme::INK });
            right -= w;
        }

        // ---- name cell ----
        let name_clip = Rect::from_min_max(rect.min, pos2(right - 8.0, rect.bottom()));
        let np = p.with_clip_rect(name_clip);
        let indent = row.depth as f32 * 20.0;
        let x0 = rect.left() + PAD + indent;
        let chevron = Rect::from_center_size(pos2(x0 + 6.0, rect.center().y), vec2(22.0, 26.0));
        if row.expandable {
            let hovered = ui.rect_contains_pointer(chevron);
            if hovered {
                np.rect_filled(chevron, CornerRadius::same(4), theme::HOVER_STRONG);
            }
            widgets::chevron(&np, chevron.center(), row.open, theme::INK2);
        }

        if row.kind == Kind::Section {
            let dot = Rect::from_center_size(pos2(x0 + 28.0, rect.center().y), vec2(9.0, 9.0));
            np.rect_filled(dot, CornerRadius::same(2), color);
            let t = np.text(pos2(x0 + 42.0, rect.center().y), Align2::LEFT_CENTER, &row.label, theme::strong(15.0), theme::INK);
            let end = widgets::badge(&np, pos2(t.right() + 10.0, rect.center().y), row.sub.parse().unwrap_or(0));
            np.line_segment([pos2(end + 12.0, rect.center().y), pos2(name_clip.right() - 8.0, rect.center().y)], Stroke::new(1.0, theme::alpha(color, 0.25)));
        } else {
            let ir = Rect::from_center_size(pos2(x0 + 30.0, rect.center().y), vec2(theme::ICON, theme::ICON));
            match row.icon.and_then(|id| self.icons.get(ctx, id)) {
                Some(tex) => {
                    np.image(tex, ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => widgets::generic_exe(&np, ir),
            }
            let t = np.text(pos2(x0 + 48.0, rect.center().y), Align2::LEFT_CENTER, &row.label, theme::text(13.5), theme::INK);
            let mut x = t.right() + 8.0;
            if row.kind == Kind::Group && row.pids.len() > 1 {
                x = widgets::badge(&np, pos2(x, rect.center().y), row.pids.len()) + 8.0;
            }
            // The exe name only when it adds something to the label.
            if !row.sub.is_empty() && !row.sub.to_lowercase().starts_with(&row.label.to_lowercase()) || row.kind == Kind::Group {
                np.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, &row.sub, theme::text(12.5), theme::INK3);
            }
        }

        // ---- interaction ----
        if resp.clicked() {
            let on_chevron = row.expandable && resp.interact_pointer_pos().is_some_and(|pos| chevron.contains(pos));
            if row.kind == Kind::Section || on_chevron {
                actions.push(Action::Toggle(row.key.clone(), row.kind));
            } else {
                actions.push(Action::Select(row.key.clone()));
            }
        }
        if resp.double_clicked() && row.expandable && row.kind != Kind::Section {
            actions.push(Action::Toggle(row.key.clone(), row.kind));
        }
        if row.kind != Kind::Section {
            let path = row.pids.first().and_then(|pid| self.snap.procs.iter().find(|p| p.pid == *pid)).and_then(|p| p.path.clone());
            resp.context_menu(|ui| {
                ui.set_min_width(190.0);
                let n = row.pids.len();
                if ui.button(if n > 1 { format!("End task ({n} processes)") } else { "End task".into() }).clicked() {
                    actions.push(Action::End(row.pids.clone(), false));
                    ui.close();
                }
                if ui.button("End process tree").clicked() {
                    actions.push(Action::End(row.pids.clone(), true));
                    ui.close();
                }
                ui.separator();
                if let Some(path) = &path {
                    if ui.button("Open file location").clicked() {
                        actions.push(Action::Reveal(path.to_string()));
                        ui.close();
                    }
                    if ui.button("Copy path").clicked() {
                        actions.push(Action::Copy(path.to_string()));
                        ui.close();
                    }
                }
                if ui.button("Copy name").clicked() {
                    actions.push(Action::Copy(row.label.clone()));
                    ui.close();
                }
            });
        }
    }
}
