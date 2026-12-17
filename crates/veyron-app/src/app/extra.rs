//! The History, Components, Settings and About pages.
//!
//! History reads Veyron's own record (`veyron_core::history`, one frame
//! every 5 s as in Argus) through the page worker, so even a 3-day range
//! never blocks drawing. Components holds the resident parts (notification
//! icon, start at sign-in), Settings the sampling, memory, history and
//! Task Manager options, About the version and the projects Veyron is
//! built on.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Align, Align2, Color32, CornerRadius, Layout, Mesh, Rect, RichText, Sense, Shape, Stroke, StrokeKind, pos2, vec2};
use veyron_core::Request;
use veyron_core::history::Point;
use veyron_core::settings::{HISTORY_CHOICES, REFRESH_CHOICES};
use veyron_core::taskmgr::Status;

use super::App;
use super::lists::{action, chip, page_bar};
use crate::theme;
use crate::widgets::{fmt_bytes, fmt_rate};

const RANGES: [(u64, &str); 4] = [(300, "5 minutes"), (3 * 3600, "3 hours"), (86_400, "1 day"), (3 * 86_400, "3 days")];
/// Wider than this, Settings and Components lay their groups out in two
/// columns instead of one column with empty space beside it.
const TWO_COLUMNS_FROM: f32 = 1100.0;
const GAP: f32 = 16.0;

/// Two column areas: side by side when wide, stacked otherwise. Draw into
/// the first, call `second` for the other, then `finish` to take the space.
struct Columns {
    origin: egui::Pos2,
    width: f32,
    wide: bool,
}

impl Columns {
    fn new(ui: &egui::Ui) -> Self {
        let width = ui.available_width();
        Self { origin: ui.cursor().min, width, wide: width >= TWO_COLUMNS_FROM }
    }

    fn col_width(&self) -> f32 {
        if self.wide { (self.width - GAP) / 2.0 } else { self.width }
    }

    fn child(&self, ui: &mut egui::Ui, at: egui::Pos2) -> egui::Ui {
        let r = Rect::from_min_size(at, vec2(self.col_width(), 100_000.0));
        ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)))
    }

    fn first(&self, ui: &mut egui::Ui) -> egui::Ui {
        self.child(ui, self.origin)
    }

    fn second(&self, ui: &mut egui::Ui, first: &egui::Ui) -> egui::Ui {
        let at = if self.wide { self.origin + vec2(self.col_width() + GAP, 0.0) } else { pos2(self.origin.x, first.min_rect().bottom()) };
        self.child(ui, at)
    }

    fn finish(&self, ui: &mut egui::Ui, a: &egui::Ui, b: &egui::Ui) {
        let bottom = a.min_rect().bottom().max(b.min_rect().bottom());
        ui.allocate_space(vec2(self.width, bottom - self.origin.y));
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Local "HH:MM", with the day of the month for ranges over a day.
fn clock(ts: u64, offset: i64, with_day: bool) -> String {
    let t = ts as i64 + offset;
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let hm = format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60);
    if !with_day {
        return hm;
    }
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{d} {} {hm}", MONTHS[(m as usize).clamp(1, 12) - 1])
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(text).font(theme::text(15.0)).color(theme::INK));
    ui.add_space(6.0);
}

/// A rounded group of setting rows, Argus's card.
fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme::LAYER)
        .stroke(Stroke::new(1.0, theme::STROKE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(16, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Title and description on the left, the control on the right.
fn row(ui: &mut egui::Ui, title: &str, desc: &str, control: impl FnOnce(&mut egui::Ui)) {
    let w = ui.available_width();
    ui.allocate_ui_with_layout(vec2(w, 50.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_height(50.0);
        ui.vertical(|ui| {
            ui.set_max_width((w - 300.0).max(200.0));
            ui.add_space(7.0);
            ui.label(RichText::new(title).font(theme::text(13.5)).color(theme::INK));
            if !desc.is_empty() {
                ui.label(RichText::new(desc).font(theme::text(12.0)).color(theme::INK3));
            }
            ui.add_space(7.0);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

/// The readings a monitor shows, as chips under its switch; one stays on.
fn items_row(ui: &mut egui::Ui, items: &mut u8, enabled: bool) {
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (bit, name) in crate::monitors::ITEMS {
                if chip(ui, name, *items & bit != 0) && *items ^ bit != 0 {
                    *items ^= bit;
                }
            }
        });
    });
    ui.add_space(10.0);
}

fn divider(ui: &mut egui::Ui) {
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, theme::STROKE));
}

/// Windows-style switch; returns `true` when flipped.
fn toggle(ui: &mut egui::Ui, on: &mut bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(40.0, 20.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let fill = if *on { theme::ACCENT } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(r, CornerRadius::same(10), fill);
    if !*on {
        ui.painter().rect_stroke(r, CornerRadius::same(10), Stroke::new(1.0, theme::INK2), StrokeKind::Inside);
    }
    let x = egui::lerp(r.left() + 10.0..=r.right() - 10.0, t);
    let knob = if *on { Color32::from_rgb(0x0b, 0x14, 0x1c) } else { theme::INK2 };
    ui.painter().circle_filled(pos2(x, r.center().y), if resp.hovered() { 7.0 } else { 6.0 }, knob);
    if resp.clicked() {
        *on = !*on;
        return true;
    }
    false
}

/// One History track: the series by time, bucketed per pixel column so a
/// long range draws no more than the track is wide, with breaks where
/// Veyron was not running.
fn track(p: &egui::Painter, r: Rect, pts: &[Point], t0: u64, span: u64, value: impl Fn(&Point) -> f32, max: f32, color: Color32) {
    p.rect_filled(r, CornerRadius::same(4), theme::LAYER);
    for i in 1..4 {
        let y = r.top() + r.height() * i as f32 / 4.0;
        p.hline(r.x_range(), y, Stroke::new(1.0, theme::STROKE));
    }
    if pts.is_empty() || max <= 0.0 || span == 0 {
        return;
    }
    let cols = r.width().max(1.0) as usize;
    let mut col: Vec<Option<f32>> = vec![None; cols];
    for q in pts {
        let f = (q.ts.saturating_sub(t0)) as f32 / span as f32;
        let i = ((f * cols as f32) as usize).min(cols - 1);
        let v = value(q);
        col[i] = Some(col[i].map_or(v, |c: f32| c.max(v)));
    }
    // Longest silence still joined: three record windows, or three columns.
    let secs_per_col = span as f32 / cols as f32;
    let join = ((15.0 / secs_per_col).ceil() as usize).max(3);
    let y = |v: f32| r.bottom() - (v / max).clamp(0.0, 1.0) * (r.height() - 2.0);
    let mut seg: Vec<egui::Pos2> = Vec::new();
    let mut gap = 0usize;
    let flush = |seg: &mut Vec<egui::Pos2>| {
        if seg.len() >= 2 {
            let mut mesh = Mesh::default();
            let top = theme::alpha(color, 0.22);
            for w in seg.windows(2) {
                let i = mesh.vertices.len() as u32;
                mesh.colored_vertex(w[0], top);
                mesh.colored_vertex(w[1], top);
                mesh.colored_vertex(pos2(w[1].x, r.bottom()), Color32::TRANSPARENT);
                mesh.colored_vertex(pos2(w[0].x, r.bottom()), Color32::TRANSPARENT);
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i, i + 2, i + 3);
            }
            p.add(mesh);
            p.add(Shape::line(std::mem::take(seg), Stroke::new(theme::CHART_STROKE, color)));
        } else if let Some(q) = seg.pop() {
            p.circle_filled(q, 1.5, color);
        }
        seg.clear();
    };
    for (i, c) in col.iter().enumerate() {
        match c {
            Some(v) => {
                if gap > join {
                    flush(&mut seg);
                }
                gap = 0;
                seg.push(pos2(r.left() + i as f32 + 0.5, y(*v)));
            }
            None => gap += 1,
        }
    }
    flush(&mut seg);
}

impl App {
    pub(super) fn history_page(&mut self, ui: &mut egui::Ui) {
        let range = self.pages.history_range;
        // The record grows every 5 s; long ranges change slowly.
        let refresh = Duration::from_secs(match range {
            0..=300 => 5,
            301..=10_800 => 15,
            _ => 60,
        });
        let due = self.pages.history_asked.is_none_or(|(r, at)| r != range || at.elapsed() >= refresh);
        if due {
            self.pages.send(Request::History(range));
            self.pages.history_asked = Some((range, Instant::now()));
        }
        ui.ctx().request_repaint_after(refresh);

        let enabled = self.settings.history;
        let mut new_range = None;
        page_bar(
            ui,
            |ui| {
                for (secs, label) in RANGES {
                    if chip(ui, label, range == secs) {
                        new_range = Some(secs);
                    }
                }
            },
            |ui| {
                let n = self.pages.history.len();
                let text = if !enabled {
                    "Recording is off (Settings)".to_string()
                } else if n == 0 {
                    "Recording: the first frame appears within 5 s".to_string()
                } else {
                    "Recorded every 5 s".to_string()
                };
                ui.label(RichText::new(text).font(theme::text(12.0)).color(theme::INK3));
            },
        );
        if let Some(r) = new_range {
            self.pages.history_range = r;
            self.pages.history.clear();
        }

        let pts = &self.pages.history;
        let now = now_secs();
        let span = self.pages.history_range;
        let t0 = now.saturating_sub(span);
        let offset = veyron_core::history::local_offset();
        let with_day = span > 86_400 / 2;
        let peak_rate = |f: fn(&Point) -> f32| pts.iter().map(f).fold(0.0f32, f32::max).max(1_048_576.0) * 1.1;
        let tracks: [(&str, Color32, fn(&Point) -> f32, f32, bool); 5] = [
            ("CPU", theme::CPU, |q| q.cpu, 100.0, false),
            ("Memory", theme::MEM, |q| q.mem, 100.0, false),
            ("GPU", theme::GPU, |q| q.gpu, 100.0, false),
            ("Disk", theme::IO, |q| q.disk, peak_rate(|q| q.disk), true),
            ("Network", theme::NET, |q| q.net, peak_rate(|q| q.net), true),
        ];
        egui::ScrollArea::vertical().id_salt("history").auto_shrink([false, false]).show(ui, |ui| {
            let w = ui.available_width() - 4.0;
            let (area, resp) = ui.allocate_exact_size(vec2(w, 5.0 * 92.0 + 24.0), Sense::hover());
            let p = ui.painter();
            let label_w = 150.0;
            let chart_x = area.left() + label_w;
            let hover_ts = resp.hover_pos().filter(|h| h.x >= chart_x).map(|h| t0 + ((h.x - chart_x) / (area.right() - chart_x) * span as f32) as u64);
            let nearest = hover_ts.and_then(|t| pts.iter().min_by_key(|q| q.ts.abs_diff(t))).filter(|q| hover_ts.is_some_and(|t| q.ts.abs_diff(t) <= (span / 60).max(15)));
            for (i, (name, color, value, max, rate)) in tracks.iter().enumerate() {
                let top = area.top() + i as f32 * 92.0;
                let r = Rect::from_min_max(pos2(chart_x, top + 6.0), pos2(area.right(), top + 86.0));
                track(p, r, pts, t0, span, value, *max, *color);
                let (avg, peak) = if pts.is_empty() {
                    (0.0, 0.0)
                } else {
                    (pts.iter().map(value).sum::<f32>() / pts.len() as f32, pts.iter().map(value).fold(0.0, f32::max))
                };
                let fmt = |v: f32| if *rate { fmt_rate(v as f64) } else { format!("{v:.0}%") };
                p.circle_filled(pos2(area.left() + 4.0, top + 20.0), 3.0, *color);
                p.text(pos2(area.left() + 14.0, top + 20.0), Align2::LEFT_CENTER, *name, theme::text(13.0), theme::INK);
                p.text(pos2(area.left() + 14.0, top + 42.0), Align2::LEFT_CENTER, format!("Average {}", fmt(avg)), theme::text(11.5), theme::INK2);
                p.text(pos2(area.left() + 14.0, top + 60.0), Align2::LEFT_CENTER, format!("Peak {}", fmt(peak)), theme::text(11.5), theme::INK3);
                if let Some(q) = nearest {
                    p.text(pos2(r.right() - 8.0, r.top() + 12.0), Align2::RIGHT_CENTER, fmt(value(q)), theme::text(12.0), *color);
                }
            }
            // Time axis.
            let axis_y = area.top() + 5.0 * 92.0 + 10.0;
            for k in 0..=4 {
                let f = k as f32 / 4.0;
                let x = chart_x + f * (area.right() - chart_x);
                let align = match k {
                    0 => Align2::LEFT_CENTER,
                    4 => Align2::RIGHT_CENTER,
                    _ => Align2::CENTER_CENTER,
                };
                p.text(pos2(x, axis_y), align, clock(t0 + (f * span as f32) as u64, offset, with_day), theme::text(11.0), theme::INK3);
            }
            if let Some(q) = nearest {
                let x = chart_x + (q.ts.saturating_sub(t0)) as f32 / span as f32 * (area.right() - chart_x);
                p.vline(x, area.top()..=area.top() + 5.0 * 92.0, Stroke::new(1.0, theme::STROKE_STRONG));
                // Hover card: time and the busiest processes then.
                let mut lines = vec![clock(q.ts, offset, true)];
                lines.extend(q.top_cpu.iter().take(5).map(|(n, v)| format!("{n}  {v:.1}%")));
                let text = lines.join("\n");
                let g = p.layout_no_wrap(text, theme::text(12.0), theme::INK);
                let mut at = pos2(x + 12.0, area.top() + 8.0);
                if at.x + g.size().x + 20.0 > area.right() {
                    at.x = x - 12.0 - g.size().x - 20.0;
                }
                let card = Rect::from_min_size(at, g.size() + vec2(20.0, 16.0));
                p.rect_filled(card, CornerRadius::same(6), theme::WINDOW);
                p.rect_stroke(card, CornerRadius::same(6), Stroke::new(1.0, theme::STROKE_STRONG), StrokeKind::Inside);
                p.galley(at + vec2(10.0, 8.0), g, theme::INK);
            }

            // Busiest programs over the range: average CPU, peak memory.
            let mut cpu: HashMap<&str, f32> = HashMap::new();
            let mut mem: HashMap<&str, u64> = HashMap::new();
            for q in pts {
                for (n, v) in &q.top_cpu {
                    *cpu.entry(n).or_default() += v;
                }
                for (n, v) in &q.top_mem {
                    let e = mem.entry(n).or_default();
                    *e = (*e).max(*v);
                }
            }
            let count = pts.len().max(1) as f32;
            let mut cpu: Vec<(&str, f32)> = cpu.into_iter().map(|(n, v)| (n, v / count)).collect();
            cpu.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut mem: Vec<(&str, u64)> = mem.into_iter().collect();
            mem.sort_by(|a, b| b.1.cmp(&a.1));
            heading(ui, "Busiest programs in this range");
            ui.columns(2, |c| {
                card(&mut c[0], |ui| {
                    ui.label(RichText::new("By average CPU").font(theme::text(12.0)).color(theme::INK3));
                    for (n, v) in cpu.iter().take(10) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(*n).font(theme::text(13.0)).color(theme::INK));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(format!("{v:.1}%")).font(theme::text(13.0)).color(theme::CPU));
                            });
                        });
                    }
                    if cpu.is_empty() {
                        ui.label(RichText::new("Nothing recorded yet").font(theme::text(12.5)).color(theme::INK3));
                    }
                });
                card(&mut c[1], |ui| {
                    ui.label(RichText::new("By peak memory").font(theme::text(12.0)).color(theme::INK3));
                    for (n, v) in mem.iter().take(10) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(*n).font(theme::text(13.0)).color(theme::INK));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(fmt_bytes(*v)).font(theme::text(13.0)).color(theme::MEM));
                            });
                        });
                    }
                    if mem.is_empty() {
                        ui.label(RichText::new("Nothing recorded yet").font(theme::text(12.5)).color(theme::INK3));
                    }
                });
            });
            ui.add_space(16.0);
        });
    }

    pub(super) fn save_settings(&mut self) {
        let s = &self.settings;
        veyron_core::INTERVAL_MS.store(s.refresh_ms, Ordering::Relaxed);
        veyron_core::MEMORY_CAP_MB.store(if s.trim_memory { 48 } else { 0 }, Ordering::Relaxed);
        veyron_core::history::ENABLED.store(s.history, Ordering::Relaxed);
        veyron_core::history::KEEP_DAYS.store(s.history_days, Ordering::Relaxed);
        if let Err(e) = s.save() {
            self.status = format!("Settings could not be saved: {e}");
        }
    }

    pub(super) fn components_page(&mut self, ui: &mut egui::Ui) {
        let login = *self.login_start.get_or_insert_with(veyron_core::settings::starts_with_windows);
        egui::ScrollArea::vertical().id_salt("components").auto_shrink([false, false]).show(ui, |ui| {
            let cols = Columns::new(ui);
            let mut a = cols.first(ui);
            {
            let ui = &mut a;
            heading(ui, "Notification area");
            let mut changed = false;
            card(ui, |ui| {
                let mut tray = self.settings.tray;
                row(ui, "Show Veyron in the notification area", "Click the icon to show or hide Veyron; right-click for Show and Quit", |ui| {
                    if toggle(ui, &mut tray) {
                        changed = true;
                    }
                });
                if tray != self.settings.tray {
                    self.settings.tray = tray;
                    if tray {
                        crate::tray::start(self.rx.clone());
                    } else {
                        crate::tray::remove();
                    }
                }
                divider(ui);
                let mut close = self.settings.close_to_tray;
                row(ui, "Close to the notification area", "Closing the window keeps Veyron running there, still recording history", |ui| {
                    ui.add_enabled_ui(self.settings.tray, |ui| {
                        if toggle(ui, &mut close) {
                            changed = true;
                        }
                    });
                });
                self.settings.close_to_tray = close;
            });
            if changed {
                self.save_settings();
            }
            }
            let mut b = cols.second(ui, &a);
            {
            let ui = &mut b;
            heading(ui, "Start-up");
            card(ui, |ui| {
                let mut on = login;
                row(ui, "Start with Windows", "Veyron starts hidden in the notification area when you sign in", |ui| {
                    if toggle(ui, &mut on) {
                        match veyron_core::settings::set_starts_with_windows(on) {
                            Ok(()) => self.login_start = Some(on),
                            Err(e) => self.status = format!("Could not change start-up: {e}"),
                        }
                    }
                });
            });
            }
            cols.finish(ui, &a, &b);
            ui.add_space(16.0);
        });
    }

    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui) {
        if self.pages.taskmgr.is_none() {
            self.pages.taskmgr = Some(veyron_core::taskmgr::status());
        }
        let elevated = self.sys.as_ref().is_some_and(|s| s.elevated);
        egui::ScrollArea::vertical().id_salt("settings").auto_shrink([false, false]).show(ui, |ui| {
            let mut changed = false;
            let cols = Columns::new(ui);
            let mut a = cols.first(ui);
            {
            let ui = &mut a;
            heading(ui, "Data");
            card(ui, |ui| {
                row(ui, "Refresh interval", "How often readings update; hidden in the notification area Veyron reads every 5 s", |ui| {
                    for ms in REFRESH_CHOICES.iter().rev() {
                        let label = if *ms < 1000 { format!("{:.1} s", *ms as f32 / 1000.0) } else { format!("{} s", ms / 1000) };
                        if chip(ui, &label, self.settings.refresh_ms == *ms) {
                            self.settings.refresh_ms = *ms;
                            changed = true;
                        }
                    }
                });
                divider(ui);
                row(ui, "Keep memory low", "Holds Veyron under 50 MB of RAM by giving unused pages back to Windows, also after start and on minimise", |ui| {
                    changed |= toggle(ui, &mut self.settings.trim_memory);
                });
            });

            heading(ui, "History");
            card(ui, |ui| {
                row(ui, "Record history", "CPU, memory, GPU, disk, network and the busiest programs, every 5 s", |ui| {
                    changed |= toggle(ui, &mut self.settings.history);
                });
                divider(ui);
                row(ui, "Keep history for", "Older days are deleted automatically (about 4 MB a day)", |ui| {
                    for d in HISTORY_CHOICES.iter().rev() {
                        let label = if *d == 1 { "1 day".to_string() } else { format!("{d} days") };
                        if chip(ui, &label, self.settings.history_days == *d) {
                            self.settings.history_days = *d;
                            changed = true;
                        }
                    }
                });
                divider(ui);
                row(ui, "History folder", "%LOCALAPPDATA%\\Veyron\\history", |ui| {
                    if action(ui, "Open", true)
                        && let Some(d) = veyron_core::history::dir()
                    {
                        let _ = std::fs::create_dir_all(&d);
                        veyron_core::actions::open(&d.to_string_lossy());
                    }
                });
            });
            heading(ui, "Monitors");
            let before = self.settings.clone();
            card(ui, |ui| {
                let s = &mut self.settings;
                row(ui, "Desktop monitor", "A small panel on the desktop; drag it anywhere, double-click to open Veyron, right-click for options", |ui| {
                    toggle(ui, &mut s.desktop_monitor);
                });
                items_row(ui, &mut s.desktop_items, s.desktop_monitor);
                divider(ui);
                row(ui, "Keep it on top", "Above other windows; it steps aside for full-screen apps and games", |ui| {
                    ui.add_enabled_ui(s.desktop_monitor, |ui| {
                        toggle(ui, &mut s.desktop_topmost);
                    });
                });
                divider(ui);
                row(ui, "Lock its position", "Stops it being dragged by accident", |ui| {
                    ui.add_enabled_ui(s.desktop_monitor, |ui| {
                        toggle(ui, &mut s.desktop_locked);
                    });
                });
                divider(ui);
                row(ui, "Taskbar monitor", "Readings on the taskbar beside the notification area, never over its buttons; click to open Veyron", |ui| {
                    toggle(ui, &mut s.taskbar_monitor);
                });
                items_row(ui, &mut s.taskbar_items, s.taskbar_monitor);
            });
            if self.settings != before {
                crate::monitors::apply(&self.settings);
                changed = true;
            }
            }
            let mut b = cols.second(ui, &a);
            {
            let ui = &mut b;
            heading(ui, "Task Manager");
            let status = self.pages.taskmgr.clone().unwrap_or(Status::Original);
            let busy = self.pages.taskmgr_busy;
            card(ui, |ui| {
                let (title, desc) = match &status {
                    Status::Original => ("Replace Task Manager", "Ctrl+Shift+Esc, Ctrl+Alt+Del and the taskbar menu open Veyron instead. Nothing in Windows is removed; restoring puts Task Manager back exactly."),
                    Status::Replaced => ("Veyron replaces Task Manager", "Restore to make Ctrl+Shift+Esc open Windows Task Manager again."),
                    Status::OtherVeyron(_) => ("Another copy of Veyron replaces Task Manager", "Replace to point it at this copy, or restore Windows Task Manager."),
                    Status::Other(_) => ("Another program replaces Task Manager", "Veyron leaves another program's replacement alone."),
                };
                row(ui, title, desc, |ui| match &status {
                    Status::Original | Status::OtherVeyron(_) => {
                        if action(ui, if busy { "Waiting for Windows…" } else { "Replace" }, !busy) {
                            self.pages.taskmgr_busy = true;
                            self.pages.send(Request::ReplaceTaskManager(true));
                        }
                        if matches!(status, Status::OtherVeyron(_)) && action(ui, "Restore", !busy) {
                            self.pages.taskmgr_busy = true;
                            self.pages.send(Request::ReplaceTaskManager(false));
                        }
                    }
                    Status::Replaced => {
                        if action(ui, if busy { "Waiting for Windows…" } else { "Restore Task Manager" }, !busy) {
                            self.pages.taskmgr_busy = true;
                            self.pages.send(Request::ReplaceTaskManager(false));
                        }
                    }
                    Status::Other(_) => {}
                });
                if let Status::Other(exe) | Status::OtherVeyron(exe) = &status {
                    ui.label(RichText::new(exe).font(theme::text(11.5)).color(theme::INK3));
                    ui.add_space(6.0);
                }
                if !matches!(status, Status::Original) {
                    divider(ui);
                    row(ui, "Windows Task Manager", "Open Windows' own Task Manager now, without undoing the replacement", |ui| {
                        if action(ui, "Open", !busy) {
                            self.pages.taskmgr_busy = true;
                            self.pages.send(Request::OpenWindowsTaskManager);
                        }
                    });
                }
                divider(ui);
                let restore = veyron_core::taskmgr::restore_file();
                row(ui, "If Veyron cannot start", "Double-click \"Restore Windows Task Manager.reg\" in Veyron's folder to undo the replacement", |ui| {
                    let exists = restore.as_ref().is_some_and(|p| p.exists());
                    if action(ui, "Show file", exists)
                        && let Some(d) = restore.as_ref().and_then(|p| p.parent())
                    {
                        veyron_core::actions::open(&d.to_string_lossy());
                    }
                });
            });

            heading(ui, "Permissions");
            card(ui, |ui| {
                row(
                    ui,
                    if elevated { "Running as administrator" } else { "Run as administrator" },
                    "Needed to control services, close connections and change machine-wide start-up apps",
                    |ui| {
                        if !elevated && action(ui, "Restart as administrator", true) {
                            if veyron_core::actions::restart_elevated() {
                                crate::tray::quit();
                            } else {
                                self.status = "Administrator permission was not given".into();
                            }
                        }
                    },
                );
                divider(ui);
                // The task decides, not the setting: Settings can only say
                // "on" once Task Scheduler has accepted it.
                let admin_on = *self.pages.admin_result.get_or_insert_with(veyron_core::admin::task_exists);
                // After an update the copy in Program Files is the old build.
                let stale = admin_on && !veyron_core::admin::protected_is_current();
                let admin_desc = if stale {
                    "Veyron was updated: press Update so the administrator copy is this version (Windows asks once)"
                } else {
                    "Opens as administrator every time, without asking. Windows asks once to set it up"
                };
                row(ui, "Always run as administrator", admin_desc, |ui| {
                    let mut on = admin_on;
                    let busy = self.pages.admin_busy;
                    ui.add_enabled_ui(!busy, |ui| {
                        if toggle(ui, &mut on) {
                            self.pages.admin_busy = true;
                            self.pages.send(Request::AdminStart(on));
                        }
                        if stale && action(ui, "Update", true) {
                            self.pages.admin_busy = true;
                            self.pages.send(Request::AdminStart(true));
                        }
                    });
                });
                divider(ui);
                let temp = veyron_core::cputemp::status();
                let temp_desc = match (&temp, self.snap.cpu_temp) {
                    (veyron_core::cputemp::Status::Ok, Some(t)) => format!("{t:.0} °C now, read through the PawnIO driver"),
                    (veyron_core::cputemp::Status::NotInstalled, _) => "Needs PawnIO, a free signed driver (the one Argus and LibreHardwareMonitor use)".to_string(),
                    (veyron_core::cputemp::Status::NeedsAdmin, _) => "PawnIO is installed; it works when Veyron runs as administrator".to_string(),
                    (other, _) => other.describe().to_string(),
                };
                row(ui, "CPU temperature", &temp_desc, |ui| {
                    if matches!(temp, veyron_core::cputemp::Status::NotInstalled) && action(ui, "Get PawnIO", true) {
                        veyron_core::actions::open("https://pawnio.eu/");
                    }
                });
            });
            }
            cols.finish(ui, &a, &b);
            if changed {
                self.save_settings();
            }
            ui.add_space(16.0);
        });
    }

    pub(super) fn about_page(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().id_salt("about").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                crate::widgets::logo(ui.painter(), r);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Veyron").font(theme::text(24.0)).color(theme::INK));
                    ui.label(
                        RichText::new(format!("Version {}  ·  {}  ·  Windows 10 22H2 and Windows 11", env!("CARGO_PKG_VERSION"), std::env::consts::ARCH))
                            .font(theme::text(12.5))
                            .color(theme::INK2),
                    );
                });
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("A light, fast task manager for Windows: processes, performance, services, start-up apps, connections and history, in one native window.")
                    .font(theme::text(13.0))
                    .color(theme::INK2),
            );

            heading(ui, "Acknowledgements");
            ui.label(RichText::new("Veyron is built on these open-source projects, with thanks:").font(theme::text(13.0)).color(theme::INK2));
            ui.add_space(8.0);
            const CREDITS: [(&str, &str, &str); 7] = [
                ("egui / eframe", "https://github.com/emilk/egui", "The window, widgets, tables and charts"),
                ("windows-rs", "https://github.com/microsoft/windows-rs", "Rust bindings for the Windows APIs behind every reading"),
                ("glow, glutin, winit", "https://github.com/rust-windowing", "OpenGL drawing and the native window"),
                ("image", "https://github.com/image-rs/image", "PNG encoding"),
                ("Rust", "https://www.rust-lang.org", "Language, compiler and standard library"),
                ("PawnIO", "https://pawnio.eu", "The signed driver and modules behind the CPU temperature (LGPL-2.1)"),
                ("Argus", "https://github.com/Ray-lea/Argus", "Design reference for the pages and their layout (no Argus code is included)"),
            ];
            card(ui, |ui| {
                for (i, (name, url, what)) in CREDITS.iter().enumerate() {
                    if i > 0 {
                        divider(ui);
                    }
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 38.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_height(38.0);
                        let link = ui.add_sized(
                            [200.0, 20.0],
                            egui::Label::new(RichText::new(*name).font(theme::text(13.0)).color(theme::ACCENT)).sense(Sense::click()),
                        );
                        if link.clicked() {
                            veyron_core::actions::open(url);
                        }
                        link.on_hover_text(*url);
                        ui.label(RichText::new(*what).font(theme::text(13.0)).color(theme::INK2));
                    });
                }
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new("Licences of all third-party components are listed in THIRD-PARTY-NOTICES.txt next to veyron.exe.")
                    .font(theme::text(12.0))
                    .color(theme::INK3),
            );
            ui.add_space(16.0);
        });
    }
}
