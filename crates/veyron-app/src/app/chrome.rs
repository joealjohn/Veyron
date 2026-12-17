//! Window chrome: custom title bar, tabs, the vitals strip and the status bar.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Key, Layout, Modifiers, Rect, ResizeDirection, Sense,
    Stroke, StrokeKind, ViewportCommand, pos2, vec2,
};

use super::{App, Tab, View};
use crate::theme;
use crate::widgets::{self, Glyph, fmt_bytes, fmt_count, fmt_rate, fmt_uptime};

const EDGE: f32 = 5.0;

/// Which window edge the pointer is on, if any (the window has no system frame).
fn edge_at(ctx: &egui::Context) -> Option<ResizeDirection> {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return None;
    }
    let pos = ctx.input(|i| i.pointer.hover_pos())?;
    let r = ctx.viewport_rect();
    let (l, rt, t, b) = (pos.x < r.left() + EDGE, pos.x > r.right() - EDGE, pos.y < r.top() + EDGE, pos.y > r.bottom() - EDGE);
    Some(match (l, rt, t, b) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::West,
        (_, true, ..) => ResizeDirection::East,
        (_, _, true, _) => ResizeDirection::North,
        (_, _, _, true) => ResizeDirection::South,
        _ => return None,
    })
}

pub fn resize_edges(ctx: &egui::Context) {
    let Some(dir) = edge_at(ctx) else { return };
    ctx.set_cursor_icon(match dir {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

/// The pages in Argus's order; Ctrl+1… selects them.
const TABS: [(Tab, &str); 9] = [
    (Tab::Processes, "Processes"),
    (Tab::Performance, "Performance"),
    (Tab::Services, "Services"),
    (Tab::Startup, "Startup"),
    (Tab::Connections, "Connections"),
    (Tab::History, "History"),
    (Tab::Components, "Components"),
    (Tab::Settings, "Settings"),
    (Tab::About, "About"),
];

impl App {
    /// Each page has its own search, so a query does not follow to the next.
    fn switch_tab(&mut self, t: Tab) {
        if self.tab != t {
            self.tab = t;
            self.search.clear();
        }
    }

    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        for (k, (t, _)) in keys.into_iter().zip(TABS) {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, k)) {
                self.switch_tab(t);
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            ctx.memory_mut(|m| m.request_focus(self.search_id));
        }
        if ctx.memory(|m| m.has_focus(self.search_id)) && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.search.clear();
        }
    }

    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        // The whole bar drags the window; widgets added later take their own clicks.
        let bar = ui.interact(rect, egui::Id::unique("titlebar"), Sense::click_and_drag());
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if bar.drag_started() && edge_at(&ctx).is_none() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if bar.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }

        let p = ui.painter();
        // Logo (see theme::logo_rgba): the V line on its tile.
        widgets::logo(p, Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), vec2(18.0, 18.0)));
        p.text(pos2(rect.left() + 40.0, rect.center().y), Align2::LEFT_CENTER, "Veyron", theme::text(14.0), theme::INK);

        // Window buttons, right-aligned and as tall as Windows' own (46 x 32).
        let mut x = rect.right();
        for g in [Glyph::Close, if maximized { Glyph::Restore } else { Glyph::Maximize }, Glyph::Minimize] {
            let r = Rect::from_min_size(pos2(x - 46.0, rect.top()), vec2(46.0, 32.0));
            let resp = ui.interact(r, egui::Id::unique(("winbtn", g as u8)), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, CornerRadius::ZERO, if g == Glyph::Close { theme::CLOSE_HOVER } else { theme::HOVER_STRONG });
            }
            widgets::glyph(ui.painter(), r.center(), g, theme::INK);
            if resp.clicked() {
                ctx.send_viewport_cmd(match g {
                    Glyph::Close if self.settings.close_to_tray && crate::tray::is_active() => {
                        crate::tray::hide_main();
                        x -= 46.0;
                        continue;
                    }
                    Glyph::Close => ViewportCommand::Close,
                    Glyph::Minimize => ViewportCommand::Minimized(true),
                    _ => ViewportCommand::Maximized(!maximized),
                });
            }
            x -= 46.0;
        }

        // Search box, centred.
        let w = theme::SEARCH_W.min(rect.width() - 2.0 * 170.0).max(160.0);
        let sr = Rect::from_center_size(pos2(rect.center().x, rect.center().y), vec2(w, 32.0));
        let focused = ctx.memory(|m| m.has_focus(self.search_id));
        ui.painter().rect_filled(sr, CornerRadius::same(6), theme::CONTROL);
        ui.painter().rect_stroke(
            sr,
            CornerRadius::same(6),
            Stroke::new(1.0, if focused { theme::ACCENT } else { theme::STROKE }),
            StrokeKind::Inside,
        );
        widgets::magnifier(ui.painter(), pos2(sr.left() + 17.0, sr.center().y), theme::INK2);
        let edit = egui::TextEdit::singleline(&mut self.search)
            .id(self.search_id)
            .hint_text(
                egui::RichText::new(match self.tab {
                    Tab::Services => "Search services, name, PID or description",
                    Tab::Startup => "Search startup apps, publisher or command",
                    Tab::Connections => "Search process, address, or exact port",
                    _ => "Search name, PID or path",
                })
                .color(theme::INK3),
            )
            .frame(egui::Frame::NONE)
            .background_color(Color32::TRANSPARENT)
            .font(theme::text(13.0))
            .margin(egui::Margin::ZERO);
        ui.put(Rect::from_min_max(pos2(sr.left() + 32.0, sr.top() + 7.0), pos2(sr.right() - 64.0, sr.bottom() - 6.0)), edit);
        if !focused && self.search.is_empty() {
            let kr = Rect::from_min_size(pos2(sr.right() - 52.0, sr.center().y - 9.0), vec2(44.0, 18.0));
            ui.painter().rect_stroke(kr, CornerRadius::same(4), Stroke::new(1.0, theme::STROKE_STRONG), StrokeKind::Inside);
            ui.painter().text(kr.center(), Align2::CENTER_CENTER, "Ctrl+F", theme::text(11.0), theme::INK3);
        }
    }

    pub(super) fn nav(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Tabs tighten when the view buttons (Processes page) would
            // otherwise run into them in a narrow window.
            let labels: f32 = TABS.iter().map(|(_, n)| ui.painter().layout_no_wrap((*n).into(), theme::text(14.0), theme::INK).size().x + 2.0).sum();
            let tools = if self.tab == Tab::Processes { 190.0 } else { 0.0 };
            let pad = ((ui.available_width() - tools - labels) / TABS.len() as f32).clamp(10.0, 24.0);
            for (t, name) in TABS {
                let galley = ui.painter().layout_no_wrap(name.into(), theme::text(14.0), theme::INK);
                let (r, resp) = ui.allocate_exact_size(vec2(galley.size().x + pad, 36.0), Sense::click());
                let on = self.tab == t;
                if resp.hovered() && !on {
                    ui.painter().rect_filled(r.shrink2(vec2(0.0, 2.0)), CornerRadius::same(4), theme::HOVER);
                }
                ui.painter().galley(
                    pos2(r.center().x - galley.size().x / 2.0, r.center().y - galley.size().y / 2.0 - 2.0),
                    galley,
                    if on { theme::INK } else { theme::INK2 },
                );
                if on {
                    // Argus's indicator: 16 x 3, centred under the label.
                    let ind = Rect::from_center_size(pos2(r.center().x, r.bottom() - 3.0), vec2(16.0, 3.0));
                    ui.painter().rect_filled(ind, CornerRadius::same(2), theme::ACCENT);
                }
                if resp.clicked() {
                    self.switch_tab(t);
                }
            }

            if self.tab == Tab::Processes {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let tip = if self.details_fit { "Details panel" } else { "Details panel (widen the window to show it)" };
                    if widgets::icon_button(ui, Glyph::Panel, self.show_details && self.details_fit, tip).clicked() && self.details_fit {
                        self.show_details = !self.show_details;
                        // Remembered (Argus #551); a details view opened from a
                        // connection does not change the saved choice.
                        self.settings.details = self.show_details;
                        self.save_settings();
                    }
                    ui.add_space(4.0);
                    // Segmented view switch.
                    let seg = egui::Frame::new()
                        .fill(theme::LAYER)
                        .stroke(Stroke::new(1.0, theme::STROKE))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(2));
                    seg.show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (v, g, tip) in [(View::List, Glyph::List, "List"), (View::Tree, Glyph::Tree, "Process tree"), (View::Apps, Glyph::Apps, "By app")] {
                            if widgets::icon_button(ui, g, self.view == v, tip).clicked() {
                                self.view = v;
                                self.settings.process_view = match v {
                                    View::Apps => 0,
                                    View::Tree => 1,
                                    View::List => 2,
                                };
                                self.save_settings();
                            }
                        }
                    });
                });
            }
        });
    }

    pub(super) fn vitals(&self, ui: &mut egui::Ui) {
        let s = &self.snap;
        let h = &self.history;
        let rect = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(rect, theme::RADIUS, theme::LAYER);
        p.rect_stroke(rect, theme::RADIUS, Stroke::new(1.0, theme::STROKE), StrokeKind::Inside);

        let gb = |b: u64| b as f64 / 1073741824.0;
        let mem_pct = s.mem_used as f64 / s.mem_total.max(1) as f64 * 100.0;
        let disk_max = widgets::scale(&h.disk, 1048576.0);
        let net_max = widgets::scale(&h.net, 131072.0);
        let mut cells: Vec<(&str, Color32, String, String, String, String, &std::collections::VecDeque<f32>, f32)> = vec![
            (
                "CPU",
                theme::CPU,
                format!("{:.0}", s.cpu_total),
                "%".into(),
                format!("{:.2} GHz", s.freq_mhz as f64 / 1000.0),
                "100%".into(),
                &h.cpu,
                100.0,
            ),
            (
                "Memory",
                theme::MEM,
                format!("{:.1}", gb(s.mem_used)),
                format!("/ {:.1} GB", gb(s.mem_total)),
                format!("{mem_pct:.0}%"),
                format!("{:.1} GB", gb(s.mem_total)),
                &h.mem,
                100.0,
            ),
            (
                "Disk",
                theme::IO,
                format!("{:.1}", (s.disk_r + s.disk_w) / 1048576.0),
                "MB/s".into(),
                format!("R: {}  W: {}", fmt_rate(s.disk_r), fmt_rate(s.disk_w)),
                format!("{:.0} MB/s", disk_max / 1048576.0),
                &h.disk,
                disk_max,
            ),
            (
                "Network",
                theme::NET,
                format!("{:.1}", (s.net_rx + s.net_tx) / 1048576.0),
                "MB/s".into(),
                format!("R: {}  S: {}", fmt_rate(s.net_rx), fmt_rate(s.net_tx)),
                format!("{:.1} MB/s", net_max / 1048576.0),
                &h.net,
                net_max,
            ),
        ];
        // The discrete GPU when there is one, as Argus's GPU card shows.
        if let Some(g) = super::primary_gpu(s)
            && let Some(hist) = h.gpus.get(g)
        {
            let a = &s.gpus[g];
            cells.push((
                "GPU",
                theme::GPU,
                format!("{:.0}", a.util),
                "%".into(),
                format!("{:.1} / {:.1} GB", gb(a.dedicated_used), gb(a.dedicated_total)),
                "100%".into(),
                hist,
                100.0,
            ));
        }
        let w = rect.width() / cells.len() as f32;
        for (i, (label, color, big, unit, sub, scale_label, data, max)) in cells.iter().enumerate() {
            let c = Rect::from_min_size(pos2(rect.left() + w * i as f32, rect.top()), vec2(w, rect.height()));
            if i > 0 {
                p.line_segment([pos2(c.left(), c.top() + 1.0), pos2(c.left(), c.bottom() - 1.0)], Stroke::new(1.0, theme::STROKE));
            }
            // Argus's card: label and scale on a header line drawn in the
            // card's colour (the chart's top), the figure and detail line on
            // the left, and the chart filling the rest of the card to its
            // right and bottom edges, fading in where the text ends.
            let text_x = c.left() + 16.0;
            let line_y = c.top() + 30.0;
            let fig_g = p.layout_no_wrap(big.clone(), theme::text(theme::FIGURE), theme::INK);
            let unit_g = p.layout_no_wrap(unit.clone(), theme::text(14.0), theme::INK2);
            let room = c.right() - 12.0 - text_x;
            let mut job = egui::text::LayoutJob::simple_singleline(sub.clone(), theme::text(12.0), theme::INK2);
            job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(20.0));
            let sub_g = p.layout_job(job);
            let fig_right = text_x + fig_g.size().x + 4.0 + unit_g.size().x;
            let sub_right = text_x + sub_g.size().x;
            const FADE: f32 = 36.0;
            // The chart begins under the end of the text (the fade covers
            // the join) and never takes less than the right 55 % of the card.
            let start = |text_end: f32| (text_end - FADE * 0.5).clamp(c.left() + 1.0, c.left() + w * 0.45);
            let chart = if c.right() - (sub_right + 8.0) >= 70.0 {
                Rect::from_min_max(pos2(start(fig_right.max(sub_right)), line_y), pos2(c.right() - 1.0, c.bottom() - 1.0))
            } else {
                // Detail line too wide to share: the chart ends above it.
                Rect::from_min_max(pos2(start(fig_right), line_y), pos2(c.right() - 1.0, c.bottom() - 34.0))
            };
            let pc = p.with_clip_rect(c.shrink(1.0));
            pc.line_segment([pos2(text_x, line_y), pos2(c.right() - 1.0, line_y)], Stroke::new(1.0, theme::alpha(*color, 0.35)));
            widgets::chart_faded(&pc, chart, data, *max, *color, veyron_core::HISTORY_LEN, FADE);

            p.circle_filled(pos2(text_x + 3.0, c.top() + 17.0), 3.0, *color);
            p.text(pos2(text_x + 12.0, c.top() + 17.0), Align2::LEFT_CENTER, *label, theme::text(13.0), theme::INK2);
            p.text(pos2(c.right() - 12.0, c.top() + 17.0), Align2::RIGHT_CENTER, scale_label, theme::text(11.0), theme::INK3);
            let fig = Rect::from_min_size(pos2(text_x, c.top() + 60.0 - fig_g.size().y / 2.0), fig_g.size());
            p.galley(fig.min, fig_g, theme::INK);
            p.galley(pos2(fig.right() + 4.0, fig.bottom() - 7.0 - unit_g.size().y), unit_g, theme::INK2);
            p.galley(pos2(text_x, c.bottom() - 20.0 - sub_g.size().y / 2.0), sub_g, theme::INK2);
        }
    }

    pub(super) fn status_bar(&self, ui: &mut egui::Ui) {
        fn pill(ui: &mut egui::Ui, text: &str, dot: Option<Color32>) {
            let galley = ui.painter().layout_no_wrap(text.into(), theme::text(12.0), theme::INK2);
            let extra = if dot.is_some() { 12.0 } else { 0.0 };
            let (r, _) = ui.allocate_exact_size(vec2(galley.size().x + 20.0 + extra, 24.0), Sense::hover());
            ui.painter().rect_stroke(r, CornerRadius::same(12), Stroke::new(1.0, theme::STROKE_STRONG), StrokeKind::Inside);
            if let Some(c) = dot {
                ui.painter().circle_filled(pos2(r.left() + 12.0, r.center().y), 3.0, c);
            }
            ui.painter().galley(pos2(r.left() + 10.0 + extra, r.center().y - galley.size().y / 2.0), galley, theme::INK2);
        }
        let s = &self.snap;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            pill(ui, &format!("v{}", env!("CARGO_PKG_VERSION")), None);
            pill(ui, &format!("Threads {}", fmt_count(s.threads)), None);
            pill(ui, &format!("Handles {}", fmt_count(s.handles)), None);
            pill(ui, &format!("Memory {} / {}", fmt_bytes(s.mem_used), fmt_bytes(s.mem_total)), None);
            pill(ui, &format!("Up {}", fmt_uptime(s.uptime_s)), None);
            if !self.status.is_empty() {
                ui.label(egui::RichText::new(&self.status).size(12.0).color(theme::INK2));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let admin = self.sys.as_ref().is_some_and(|s| s.elevated);
                pill(ui, if admin { "Administrator" } else { "Standard privileges" }, None);
                pill(ui, "Every 1 s", Some(theme::ACCENT));
            });
        });
    }
}

