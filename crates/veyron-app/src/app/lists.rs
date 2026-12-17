//! The Services, Startup and Connections pages. Their lists come from the
//! core's page worker (`veyron_core::pages`), refreshed while the page is
//! visible: services and connections every 2 s, as Argus does, startup
//! entries every 10 s (they only change when something installs). All three
//! share one table: a page bar with the count, filters and actions, then a
//! header with sortable columns and the rows.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, TextureId, pos2, text::LayoutJob, vec2,
};
use veyron_core::connections::{Connection, Protocol, TcpState};
use veyron_core::services::{ServiceAction, ServiceInfo, ServiceState, StartType};
use veyron_core::startup::{Location, StartupItem};
use veyron_core::{Reply, Request};

use super::App;
use crate::theme;
use crate::widgets;

const PAD: f32 = 16.0;
const HEADER_H: f32 = 40.0;
const BAR_H: f32 = 48.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Services = 0,
    Startup = 1,
    Connections = 2,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter3 {
    All,
    A,
    B,
}

pub struct Pages {
    tx: Sender<Request>,
    rx: Receiver<Reply>,
    services: Vec<ServiceInfo>,
    services_error: Option<String>,
    startup: Vec<StartupItem>,
    connections: Vec<Connection>,
    loaded: [bool; 3],
    asked: [Option<Instant>; 3],
    waiting: [bool; 3],
    /// Column index and descending, per page.
    sort: [(usize, bool); 3],
    selected: [Option<String>; 3],
    /// Services: running / stopped. Startup: enabled / disabled.
    /// Connections: listening / connected.
    filter: [Filter3; 3],
    location: Option<Location>,
    protocol: Option<Protocol>,
    /// Services with an action in flight.
    busy: HashSet<String>,
    /// History page: points of the chosen range, the range asked for
    /// (seconds) and when.
    pub history: Vec<veyron_core::history::Point>,
    pub history_range: u64,
    pub history_asked: Option<(u64, Instant)>,
    /// Whether Veyron replaces Task Manager; `None` until read.
    pub taskmgr: Option<veyron_core::taskmgr::Status>,
    pub taskmgr_busy: bool,
    /// Disk page: health of each disk, and when it was last asked for.
    pub disks: Vec<veyron_core::health::DiskHealth>,
    pub disks_asked: Option<Instant>,
    /// "Always run as administrator": a change in flight, and its outcome.
    pub admin_busy: bool,
    pub admin_result: Option<bool>,
}

impl Pages {
    pub fn new(ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        let (tx, rx) = veyron_core::spawn_pages(move || ctx.request_repaint());
        Self {
            tx,
            rx,
            services: Vec::new(),
            services_error: None,
            startup: Vec::new(),
            connections: Vec::new(),
            loaded: [false; 3],
            asked: [None; 3],
            waiting: [false; 3],
            // Connections start sorted by local port, as in Argus.
            sort: [(0, false), (0, false), (4, false)],
            selected: [None, None, None],
            filter: [Filter3::All; 3],
            location: None,
            protocol: None,
            busy: HashSet::new(),
            history: Vec::new(),
            history_range: 300,
            history_asked: None,
            taskmgr: None,
            taskmgr_busy: false,
            disks: Vec::new(),
            disks_asked: None,
            admin_busy: false,
            admin_result: None,
        }
    }

    pub fn send(&self, r: Request) {
        let _ = self.tx.send(r);
    }

    /// Takes the worker's replies; returns action outcomes for the status bar.
    pub fn poll(&mut self) -> Vec<String> {
        let mut done = Vec::new();
        while let Ok(r) = self.rx.try_recv() {
            match r {
                Reply::Services(list) => {
                    self.waiting[0] = false;
                    self.loaded[0] = true;
                    match list {
                        Ok(l) => {
                            self.services = l;
                            self.services_error = None;
                        }
                        Err(e) => self.services_error = Some(e),
                    }
                }
                Reply::Startup(l) => {
                    self.waiting[1] = false;
                    self.loaded[1] = true;
                    self.startup = l;
                }
                Reply::Connections(l) => {
                    self.waiting[2] = false;
                    self.loaded[2] = true;
                    self.connections = l;
                }
                Reply::History(l) => self.history = l,
                Reply::DiskHealth(d) => self.disks = d,
                Reply::AdminStart(on) => {
                    self.admin_busy = false;
                    self.admin_result = Some(on);
                }
                Reply::TaskManager(s) => {
                    self.taskmgr = Some(s);
                    self.taskmgr_busy = false;
                }
                Reply::Done(msg) => {
                    self.busy.clear();
                    done.push(msg);
                }
            }
        }
        done
    }

    /// Asks for a fresh list when the last one is older than the page's
    /// interval and no request is outstanding.
    /// Whether a list page has received its first list (index of `Page`).
    pub fn loaded(&self, page: usize) -> bool {
        self.loaded.get(page).copied().unwrap_or(false)
    }

    fn refresh(&mut self, page: Page) {
        let i = page as usize;
        let every = if page == Page::Startup { Duration::from_secs(10) } else { Duration::from_secs(2) };
        if self.waiting[i] || self.asked[i].is_some_and(|t| t.elapsed() < every) {
            return;
        }
        let req = match page {
            Page::Services => Request::Services,
            Page::Startup => Request::Startup,
            Page::Connections => Request::Connections,
        };
        if self.tx.send(req).is_ok() {
            self.waiting[i] = true;
            self.asked[i] = Some(Instant::now());
        }
    }
}

// ---------------------------------------------------------------- table ----

struct Col {
    name: &'static str,
    /// Fixed width, or for flexible columns their share of the rest.
    w: f32,
    flex: bool,
    right: bool,
}

const fn fixed(name: &'static str, w: f32) -> Col {
    Col { name, w, flex: false, right: false }
}
const fn num(name: &'static str, w: f32) -> Col {
    Col { name, w, flex: false, right: true }
}
const fn flex(name: &'static str, w: f32) -> Col {
    Col { name, w, flex: true, right: false }
}

#[derive(Default)]
struct Cell {
    text: String,
    color: Option<Color32>,
    dot: Option<Color32>,
    icon: Option<Option<TextureId>>,
}

fn cell(text: impl Into<String>) -> Cell {
    Cell { text: text.into(), ..Default::default() }
}

struct TableRow {
    key: String,
    cells: Vec<Cell>,
}

#[derive(Default)]
struct TableOut {
    sort: Option<usize>,
    select: Option<usize>,
    double: Option<usize>,
}

fn widths(cols: &[Col], total: f32) -> Vec<f32> {
    let fixed: f32 = cols.iter().filter(|c| !c.flex).map(|c| c.w).sum();
    let shares: f32 = cols.iter().filter(|c| c.flex).map(|c| c.w).sum();
    let rest = (total - fixed).max(0.0);
    cols.iter().map(|c| if c.flex { (rest * c.w / shares.max(0.001)).max(90.0) } else { c.w }).collect()
}

/// One line of text, cut with an ellipsis to `max_w`.
fn fit(ui: &egui::Ui, text: &str, font: egui::FontId, color: Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(8.0));
    ui.painter().layout_job(job)
}

fn table(
    ui: &mut egui::Ui,
    id: &str,
    cols: &[Col],
    rows: &[TableRow],
    sort: (usize, bool),
    selected: Option<&str>,
    empty: &str,
    menu: &mut dyn FnMut(&mut egui::Ui, usize),
) -> TableOut {
    let mut out = TableOut::default();
    let outer = ui.available_rect_before_wrap();
    ui.painter().rect_filled(outer, theme::RADIUS, theme::LAYER);
    ui.painter().rect_stroke(outer, theme::RADIUS, Stroke::new(1.0, theme::STROKE), StrokeKind::Inside);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(outer.shrink2(vec2(1.0, 1.0))));
    let ws = widths(cols, ui.available_width() - 2.0 * PAD - 12.0);

    // ---- header ----
    let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::hover());
    let p = ui.painter().clone();
    let mut x = hr.left() + PAD;
    for (i, (c, w)) in cols.iter().zip(&ws).enumerate() {
        let r = Rect::from_min_max(pos2(x - 6.0, hr.top() + 4.0), pos2(x + w - 2.0, hr.bottom() - 4.0));
        let resp = ui.interact(r, egui::Id::unique((id, "col", i)), Sense::click());
        if resp.hovered() {
            p.rect_filled(r, CornerRadius::same(4), theme::HOVER);
        }
        let on = sort.0 == i;
        let color = if on { theme::INK } else { theme::INK2 };
        let lr = if c.right {
            p.text(pos2(x + w - 10.0, hr.center().y), Align2::RIGHT_CENTER, c.name, theme::text(12.0), color)
        } else {
            p.text(pos2(x, hr.center().y), Align2::LEFT_CENTER, c.name, theme::text(12.0), color)
        };
        if on {
            let ax = if c.right { lr.left() - 8.0 } else { lr.right() + 8.0 };
            widgets::sort_arrow(&p, pos2(ax, lr.center().y), sort.1, theme::INK2);
        }
        if resp.clicked() {
            out.sort = Some(i);
        }
        x += w;
    }
    p.line_segment([pos2(outer.left() + 1.0, hr.bottom()), pos2(outer.right() - 1.0, hr.bottom())], Stroke::new(1.0, theme::STROKE));

    if rows.is_empty() {
        let r = ui.available_rect_before_wrap();
        p.text(pos2(r.center().x, r.top() + 48.0), Align2::CENTER_CENTER, empty, theme::text(13.0), theme::INK3);
        return out;
    }

    // ---- rows ----
    egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show_rows(&mut ui, theme::ROW_H, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for i in range {
            let row = &rows[i];
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_H), Sense::click());
            let p = ui.painter().clone();
            let on = selected == Some(row.key.as_str());
            if on {
                p.rect_filled(rect, CornerRadius::ZERO, theme::alpha(theme::ACCENT, 0.16));
            } else if resp.hovered() || resp.context_menu_opened() {
                p.rect_filled(rect, CornerRadius::ZERO, theme::HOVER);
            }
            let mut x = rect.left() + PAD;
            for ((c, w), cell) in cols.iter().zip(&ws).zip(&row.cells) {
                let mut tx = x;
                if let Some(icon) = cell.icon {
                    let ir = Rect::from_center_size(pos2(x + theme::ICON / 2.0, rect.center().y), vec2(theme::ICON, theme::ICON));
                    match icon {
                        Some(tex) => {
                            p.image(tex, ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        None => widgets::generic_exe(&p, ir),
                    }
                    tx += theme::ICON + 10.0;
                }
                if let Some(d) = cell.dot {
                    p.circle_filled(pos2(tx + 4.0, rect.center().y), 3.5, d);
                    tx += 14.0;
                }
                let room = x + w - tx - 12.0;
                let g = fit(ui, &cell.text, theme::text(13.0), cell.color.unwrap_or(theme::INK), room);
                let gx = if c.right { x + w - 10.0 - g.size().x } else { tx };
                p.galley(pos2(gx, rect.center().y - g.size().y / 2.0), g, theme::INK);
                x += w;
            }
            if resp.clicked() || resp.secondary_clicked() {
                out.select = Some(i);
            }
            if resp.double_clicked() {
                out.double = Some(i);
            }
            resp.context_menu(|ui| {
                ui.set_min_width(200.0);
                menu(ui, i);
            });
        }
    });
    out
}

/// A filter chip in the page bar.
pub(super) fn chip(ui: &mut egui::Ui, label: &str, on: bool) -> bool {
    let g = ui.painter().layout_no_wrap(label.into(), theme::text(12.5), theme::INK);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 22.0, 28.0), Sense::click());
    let fill = if on {
        theme::alpha(theme::ACCENT, 0.18)
    } else if resp.hovered() {
        theme::HOVER_STRONG
    } else {
        theme::CONTROL
    };
    ui.painter().rect_filled(r, CornerRadius::same(14), fill);
    ui.painter().rect_stroke(
        r,
        CornerRadius::same(14),
        Stroke::new(1.0, if on { theme::alpha(theme::ACCENT, 0.55) } else { theme::STROKE }),
        StrokeKind::Inside,
    );
    ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, if on { theme::INK } else { theme::INK2 });
    resp.clicked()
}

/// An action button in the page bar; greyed out when it cannot apply.
pub(super) fn action(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    let g = ui.painter().layout_no_wrap(label.into(), theme::text(13.0), theme::INK);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 28.0, 32.0), if enabled { Sense::click() } else { Sense::hover() });
    let fill = if enabled && resp.hovered() { theme::HOVER_STRONG } else { theme::CONTROL };
    ui.painter().rect_filled(r, CornerRadius::same(6), fill);
    ui.painter().rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, theme::STROKE), StrokeKind::Inside);
    ui.painter().galley(
        pos2(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0),
        g,
        if enabled { theme::INK } else { theme::INK3 },
    );
    enabled && resp.clicked()
}

/// The bar above a table: title and filters on the left, actions on the right.
pub(super) fn page_bar(ui: &mut egui::Ui, left: impl FnOnce(&mut egui::Ui), right: impl FnOnce(&mut egui::Ui)) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR_H), Sense::hover());
    let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(2.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    bar.spacing_mut().item_spacing.x = 6.0;
    left(&mut bar);
    bar.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        right(ui);
    });
}

fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(theme::strong(16.0)).color(theme::INK));
    ui.add_space(10.0);
}

fn separator(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(9.0, 20.0), Sense::hover());
    ui.painter().line_segment([pos2(r.center().x, r.top()), pos2(r.center().x, r.bottom())], Stroke::new(1.0, theme::STROKE_STRONG));
}

/// Sort helper: case-insensitive text compare.
fn text_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

fn toggle_sort(sort: &mut (usize, bool), col: usize, numeric: bool) {
    if sort.0 == col {
        sort.1 = !sort.1;
    } else {
        *sort = (col, numeric);
    }
}

fn state_color(s: ServiceState) -> Color32 {
    match s {
        ServiceState::Running => theme::NET,
        ServiceState::Stopped => theme::INK3,
        ServiceState::Paused => theme::INK2,
        _ => theme::IO,
    }
}

fn copy(ui: &mut egui::Ui, label: &str, text: &str) {
    if ui.button(label).clicked() {
        ui.ctx().copy_text(text.to_owned());
        ui.close();
    }
}

fn reveal(path: &str) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
}

// ------------------------------------------------------------- services ----

const SERVICE_COLS: [Col; 6] = [
    flex("Name", 1.3),
    fixed("Service name", 170.0),
    num("PID", 76.0),
    fixed("Status", 118.0),
    fixed("Startup type", 196.0),
    flex("Description", 1.7),
];

impl App {
    pub(super) fn services_page(&mut self, ui: &mut egui::Ui) {
        self.pages.refresh(Page::Services);
        let pg = &mut self.pages;
        let q = self.search.trim().to_lowercase();
        let filter = pg.filter[0];
        let mut list: Vec<&ServiceInfo> = pg
            .services
            .iter()
            .filter(|s| match filter {
                Filter3::All => true,
                Filter3::A => s.state == ServiceState::Running,
                Filter3::B => s.state == ServiceState::Stopped,
            })
            .filter(|s| {
                q.is_empty()
                    || s.display_name.to_lowercase().contains(&q)
                    || s.name.to_lowercase().contains(&q)
                    || s.description.as_deref().is_some_and(|d| d.to_lowercase().contains(&q))
                    || (s.pid != 0 && s.pid.to_string() == q)
            })
            .collect();
        let (col, desc) = pg.sort[0];
        list.sort_by(|a, b| {
            let o = match col {
                1 => text_cmp(&a.name, &b.name),
                2 => a.pid.cmp(&b.pid),
                3 => a.state.cmp(&b.state),
                4 => a.start_type.cmp(&b.start_type),
                5 => text_cmp(a.description.as_deref().unwrap_or("~"), b.description.as_deref().unwrap_or("~")),
                _ => Ordering::Equal,
            }
            .then_with(|| text_cmp(&a.display_name, &b.display_name));
            if desc { o.reverse() } else { o }
        });

        let running = pg.services.iter().filter(|s| s.state == ServiceState::Running).count();
        let sel = pg.selected[0].clone();
        let chosen = sel.as_deref().and_then(|k| pg.services.iter().find(|s| s.name == k)).cloned();
        let busy = chosen.as_ref().is_some_and(|s| pg.busy.contains(&s.name));
        let mut req: Option<Request> = None;

        page_bar(
            ui,
            |ui| {
                title(ui, &format!("{} services", pg.services.len()));
                for (f, label) in [(Filter3::All, "All".to_string()), (Filter3::A, format!("Running {running}")), (Filter3::B, "Stopped".to_string())] {
                    if chip(ui, &label, pg.filter[0] == f) {
                        pg.filter[0] = f;
                    }
                }
            },
            |ui| {
                let s = chosen.as_ref();
                let stoppable = s.is_some_and(|s| s.state == ServiceState::Running && s.can_stop) && !busy;
                if action(ui, "Restart", stoppable) {
                    req = s.map(|s| Request::Service(s.name.clone(), ServiceAction::Restart));
                }
                if action(ui, "Stop", stoppable) {
                    req = s.map(|s| Request::Service(s.name.clone(), ServiceAction::Stop));
                }
                if action(ui, "Start", s.is_some_and(|s| s.state == ServiceState::Stopped) && !busy) {
                    req = s.map(|s| Request::Service(s.name.clone(), ServiceAction::Start));
                }
            },
        );
        ui.add_space(4.0);

        let rows: Vec<TableRow> = list
            .iter()
            .map(|s| {
                let pending = pg.busy.contains(&s.name);
                TableRow {
                    key: s.name.clone(),
                    cells: vec![
                        cell(&s.display_name),
                        Cell { color: Some(theme::INK2), ..cell(&s.name) },
                        Cell { color: Some(theme::INK2), ..cell(if s.pid != 0 { s.pid.to_string() } else { String::new() }) },
                        Cell {
                            dot: Some(if pending { theme::IO } else { state_color(s.state) }),
                            color: Some(if s.state == ServiceState::Stopped { theme::INK2 } else { theme::INK }),
                            ..cell(if pending { "Working…" } else { s.state.label() })
                        },
                        Cell {
                            color: Some(if s.start_type == Some(StartType::Disabled) { theme::INK3 } else { theme::INK2 }),
                            ..cell(s.start_type.map(|t| t.label()).unwrap_or("—"))
                        },
                        Cell { color: Some(theme::INK3), ..cell(s.description.as_deref().unwrap_or("")) },
                    ],
                }
            })
            .collect();

        let empty = match (&pg.services_error, pg.loaded[0]) {
            (Some(e), _) => e.as_str(),
            (None, false) => "Loading services…",
            _ => "No services match",
        };
        let mut menu = |ui: &mut egui::Ui, i: usize| {
            let s = list[i];
            let stoppable = s.state == ServiceState::Running && s.can_stop;
            if ui.add_enabled(s.state == ServiceState::Stopped, egui::Button::new("Start")).clicked() {
                req = Some(Request::Service(s.name.clone(), ServiceAction::Start));
                ui.close();
            }
            if ui.add_enabled(stoppable, egui::Button::new("Stop")).clicked() {
                req = Some(Request::Service(s.name.clone(), ServiceAction::Stop));
                ui.close();
            }
            if ui.add_enabled(stoppable, egui::Button::new("Restart")).clicked() {
                req = Some(Request::Service(s.name.clone(), ServiceAction::Restart));
                ui.close();
            }
            let editable = !matches!(s.start_type, Some(StartType::Boot | StartType::System));
            ui.add_enabled_ui(editable, |ui| {
                ui.menu_button("Startup type", |ui| {
                    for t in StartType::CHOICES {
                        if ui.radio(s.start_type == Some(t), t.label()).clicked() {
                            if s.start_type != Some(t) {
                                req = Some(Request::StartType(s.name.clone(), t));
                            }
                            ui.close();
                        }
                    }
                });
            });
            ui.separator();
            copy(ui, "Copy name", &s.name);
            if let Some(path) = &s.path {
                copy(ui, "Copy binary path", path);
            }
            if s.shared {
                ui.label(egui::RichText::new("Shares its process (svchost)").size(11.5).color(theme::INK3));
            }
        };
        let out = table(ui, "services", &SERVICE_COLS, &rows, pg.sort[0], sel.as_deref(), empty, &mut menu);
        if let Some(c) = out.sort {
            toggle_sort(&mut pg.sort[0], c, c == 2);
        }
        if let Some(i) = out.select {
            pg.selected[0] = Some(rows[i].key.clone());
        }
        if let Some(r) = req {
            if let Request::Service(name, _) | Request::StartType(name, _) = &r {
                pg.busy.insert(name.clone());
                pg.selected[0] = Some(name.clone());
            }
            pg.send(r);
        }
    }

    // ---------------------------------------------------------- startup ----

    pub(super) fn startup_page(&mut self, ui: &mut egui::Ui) {
        const COLS: [Col; 5] = [flex("Name", 1.4), flex("Publisher", 1.0), fixed("Status", 112.0), fixed("Location", 236.0), flex("Command", 1.8)];
        self.pages.refresh(Page::Startup);
        let ctx = ui.ctx().clone();
        let pg = &mut self.pages;
        let q = self.search.trim().to_lowercase();
        let (filter, location) = (pg.filter[1], pg.location);
        let key = |i: &StartupItem| format!("{:?}|{}", i.location, i.entry);
        let mut list: Vec<&StartupItem> = pg
            .startup
            .iter()
            .filter(|i| match filter {
                Filter3::All => true,
                Filter3::A => i.enabled,
                Filter3::B => !i.enabled,
            })
            .filter(|i| location.is_none_or(|l| l == i.location))
            .filter(|i| {
                q.is_empty()
                    || i.name.to_lowercase().contains(&q)
                    || i.entry.to_lowercase().contains(&q)
                    || i.command.to_lowercase().contains(&q)
                    || i.publisher.as_deref().is_some_and(|p| p.to_lowercase().contains(&q))
            })
            .collect();
        let (col, desc) = pg.sort[1];
        list.sort_by(|a, b| {
            let o = match col {
                1 => text_cmp(a.publisher.as_deref().unwrap_or("~"), b.publisher.as_deref().unwrap_or("~")),
                2 => b.enabled.cmp(&a.enabled),
                3 => a.location.cmp(&b.location),
                4 => text_cmp(&a.command, &b.command),
                _ => Ordering::Equal,
            }
            .then_with(|| text_cmp(&a.name, &b.name));
            if desc { o.reverse() } else { o }
        });

        let enabled = pg.startup.iter().filter(|i| i.enabled).count();
        let sel = pg.selected[1].clone();
        let chosen = sel.as_deref().and_then(|k| pg.startup.iter().find(|i| key(i) == k)).cloned();
        let mut req: Option<Request> = None;

        page_bar(
            ui,
            |ui| {
                title(ui, &format!("{} startup apps", pg.startup.len()));
                for (f, label) in [(Filter3::All, "All".to_string()), (Filter3::A, format!("Enabled {enabled}")), (Filter3::B, "Disabled".to_string())] {
                    if chip(ui, &label, pg.filter[1] == f) {
                        pg.filter[1] = f;
                    }
                }
                separator(ui);
                let current = pg.location.map(|l| l.label()).unwrap_or("All locations");
                egui::ComboBox::from_id_salt("startup-location").selected_text(current).width(230.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut pg.location, None, "All locations");
                    for l in Location::ALL {
                        ui.selectable_value(&mut pg.location, Some(l), l.label());
                    }
                });
            },
            |ui| {
                let s = chosen.as_ref();
                if action(ui, "Disable", s.is_some_and(|s| s.enabled)) {
                    req = s.map(|s| Request::Toggle(s.location, s.entry.clone(), false));
                }
                if action(ui, "Enable", s.is_some_and(|s| !s.enabled)) {
                    req = s.map(|s| Request::Toggle(s.location, s.entry.clone(), true));
                }
            },
        );
        ui.add_space(4.0);

        let icons = &mut self.icons;
        let rows: Vec<TableRow> = list
            .iter()
            .map(|i| {
                let icon = i.path.as_deref().filter(|_| i.exists).and_then(|p| icons.for_path(&ctx, p));
                TableRow {
                    key: key(i),
                    cells: vec![
                        Cell { icon: Some(icon), color: Some(if i.enabled { theme::INK } else { theme::INK2 }), ..cell(&i.name) },
                        if i.exists {
                            Cell { color: Some(theme::INK2), ..cell(i.publisher.as_deref().unwrap_or("")) }
                        } else {
                            Cell { color: Some(theme::DANGER), ..cell("File not found") }
                        },
                        Cell {
                            dot: Some(if i.enabled { theme::NET } else { theme::INK3 }),
                            color: Some(if i.enabled { theme::INK } else { theme::INK2 }),
                            ..cell(if i.enabled { "Enabled" } else { "Disabled" })
                        },
                        Cell { color: Some(theme::INK2), ..cell(i.location.label()) },
                        Cell { color: Some(theme::INK3), ..cell(&i.command) },
                    ],
                }
            })
            .collect();

        let empty = if pg.loaded[1] { "No startup apps match" } else { "Loading startup apps…" };
        let mut menu = |ui: &mut egui::Ui, n: usize| {
            let i = list[n];
            if ui.button(if i.enabled { "Disable" } else { "Enable" }).clicked() {
                req = Some(Request::Toggle(i.location, i.entry.clone(), !i.enabled));
                ui.close();
            }
            ui.separator();
            if let Some(path) = i.path.as_deref().filter(|_| i.exists)
                && ui.button("Open file location").clicked()
            {
                reveal(path);
                ui.close();
            }
            copy(ui, "Copy command", &i.command);
            copy(ui, "Copy name", &i.entry);
        };
        let out = table(ui, "startup", &COLS, &rows, pg.sort[1], sel.as_deref(), empty, &mut menu);
        if let Some(c) = out.sort {
            toggle_sort(&mut pg.sort[1], c, false);
        }
        if let Some(i) = out.select {
            pg.selected[1] = Some(rows[i].key.clone());
        }
        if let Some(i) = out.double {
            let it = list[i];
            req = Some(Request::Toggle(it.location, it.entry.clone(), !it.enabled));
        }
        if let Some(r) = req {
            pg.send(r);
        }
    }

    // ------------------------------------------------------ connections ----

    pub(super) fn connections_page(&mut self, ui: &mut egui::Ui) {
        const COLS: [Col; 8] = [
            flex("Process", 1.2),
            num("PID", 76.0),
            fixed("Protocol", 84.0),
            flex("Local address", 1.0),
            num("Local port", 96.0),
            flex("Remote address", 1.0),
            num("Remote port", 104.0),
            fixed("State", 124.0),
        ];
        self.pages.refresh(Page::Connections);
        let ctx = ui.ctx().clone();
        let procs: std::collections::HashMap<u32, &veyron_core::ProcInfo> = self.snap.procs.iter().map(|p| (p.pid, p)).collect();
        let name_of = |pid: u32| -> String {
            match pid {
                0 => "No owning process".into(),
                _ => procs
                    .get(&pid)
                    .map(|p| p.description.as_deref().unwrap_or(&p.name).to_string())
                    .unwrap_or_else(|| format!("PID {pid}")),
            }
        };
        let pg = &mut self.pages;
        let q = self.search.trim().to_lowercase();
        // A number searches ports exactly (and PIDs), as in Argus.
        let port_q: Option<u32> = q.parse().ok();
        let (filter, proto) = (pg.filter[2], pg.protocol);
        let mut list: Vec<(&Connection, String)> = pg
            .connections
            .iter()
            .filter(|c| match filter {
                Filter3::All => true,
                Filter3::A => c.listening(),
                Filter3::B => !c.listening(),
            })
            .filter(|c| proto.is_none_or(|p| p == c.protocol))
            .map(|c| (c, name_of(c.pid)))
            .filter(|(c, name)| match port_q {
                _ if q.is_empty() => true,
                Some(n) => u32::from(c.local_port) == n || (c.remote_port != 0 && u32::from(c.remote_port) == n) || c.pid == n,
                None => name.to_lowercase().contains(&q) || c.local.contains(&q) || c.remote.contains(&q),
            })
            .collect();
        let (col, desc) = pg.sort[2];
        list.sort_by(|(a, an), (b, bn)| {
            let o = match col {
                0 => text_cmp(an, bn),
                1 => a.pid.cmp(&b.pid),
                2 => a.protocol.cmp(&b.protocol),
                3 => a.local.cmp(&b.local),
                5 => a.remote.cmp(&b.remote).then(a.remote_port.cmp(&b.remote_port)),
                6 => a.remote_port.cmp(&b.remote_port),
                7 => a.state.cmp(&b.state),
                _ => Ordering::Equal,
            }
            .then(a.local_port.cmp(&b.local_port))
            .then(a.protocol.cmp(&b.protocol));
            if desc { o.reverse() } else { o }
        });

        let key = |c: &Connection| format!("{:?} {}:{} {}:{} {}", c.protocol, c.local, c.local_port, c.remote, c.remote_port, c.pid);
        let listening = pg.connections.iter().filter(|c| c.listening()).count();
        let sel = pg.selected[2].clone();
        let chosen = sel.as_deref().and_then(|k| pg.connections.iter().find(|c| key(c) == k)).cloned();
        let mut req: Option<Request> = None;

        page_bar(
            ui,
            |ui| {
                title(ui, &format!("{} connections", pg.connections.len()));
                let open = pg.connections.len() - listening;
                for (f, label) in [(Filter3::All, "All".to_string()), (Filter3::A, format!("Listening {listening}")), (Filter3::B, format!("Connected {open}"))] {
                    if chip(ui, &label, pg.filter[2] == f) {
                        pg.filter[2] = f;
                    }
                }
                separator(ui);
                if chip(ui, "Any protocol", pg.protocol.is_none()) {
                    pg.protocol = None;
                }
                for p in [Protocol::Tcp, Protocol::Tcp6, Protocol::Udp, Protocol::Udp6] {
                    if chip(ui, p.label(), pg.protocol == Some(p)) {
                        pg.protocol = Some(p);
                    }
                }
            },
            |ui| {
                let c = chosen.as_ref();
                if action(ui, "Close connection", c.is_some_and(|c| c.can_close())) {
                    req = c.map(|c| Request::CloseConnection(c.clone()));
                }
            },
        );
        ui.add_space(4.0);

        let icons = &mut self.icons;
        let rows: Vec<TableRow> = list
            .iter()
            .map(|(c, name)| {
                let icon = procs.get(&c.pid).and_then(|p| p.icon).and_then(|id| icons.get(&ctx, id));
                let (state, dot) = match c.state {
                    None => (String::new(), None),
                    Some(s) => (
                        s.label().to_string(),
                        Some(match s {
                            TcpState::Established => theme::NET,
                            TcpState::Listen => theme::ACCENT,
                            _ => theme::INK3,
                        }),
                    ),
                };
                TableRow {
                    key: key(c),
                    cells: vec![
                        Cell { icon: Some(icon), color: Some(if c.pid == 0 { theme::INK3 } else { theme::INK }), ..cell(name) },
                        Cell { color: Some(theme::INK2), ..cell(c.pid.to_string()) },
                        Cell { color: Some(theme::INK2), ..cell(c.protocol.label()) },
                        cell(&c.local),
                        cell(c.local_port.to_string()),
                        Cell { color: Some(theme::INK2), ..cell(&c.remote) },
                        Cell { color: Some(theme::INK2), ..cell(if c.remote.is_empty() { String::new() } else { c.remote_port.to_string() }) },
                        Cell { dot, color: Some(theme::INK2), ..cell(state) },
                    ],
                }
            })
            .collect();

        let empty = if pg.loaded[2] { "No connections match" } else { "Loading connections…" };
        let mut goto: Option<u32> = None;
        let mut menu = |ui: &mut egui::Ui, n: usize| {
            let c = list[n].0;
            if ui.add_enabled(c.can_close(), egui::Button::new("Close connection")).clicked() {
                req = Some(Request::CloseConnection(c.clone()));
                ui.close();
            }
            if c.pid != 0 && ui.button("Go to process").clicked() {
                goto = Some(c.pid);
                ui.close();
            }
            ui.separator();
            copy(ui, "Copy local address", &format!("{}:{}", c.local, c.local_port));
            if !c.remote.is_empty() {
                copy(ui, "Copy remote address", &format!("{}:{}", c.remote, c.remote_port));
            }
        };
        let out = table(ui, "connections", &COLS, &rows, pg.sort[2], sel.as_deref(), empty, &mut menu);
        if let Some(c) = out.sort {
            toggle_sort(&mut pg.sort[2], c, false);
        }
        if let Some(i) = out.select {
            pg.selected[2] = Some(rows[i].key.clone());
        }
        // Double-click jumps to the owning process, as in Argus.
        if let Some(i) = out.double
            && list[i].0.pid != 0
        {
            goto = Some(list[i].0.pid);
        }
        if let Some(r) = req {
            pg.send(r);
        }
        drop(procs);
        if let Some(pid) = goto {
            self.go_to_process(pid);
        }
    }
}
