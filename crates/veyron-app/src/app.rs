mod chrome;
mod extra;
mod details;
mod gpu_page;
mod lists;
mod perf;
mod table;
mod timing;

use std::collections::{HashMap, HashSet};

use eframe::egui;
use veyron_core::{Category, History, ProcEngine, ProcInfo, Snapshot, SystemInfo, system_info};

use crate::icons::Icons;

#[derive(PartialEq, Clone, Copy)]
pub enum Tab {
    Processes,
    Performance,
    Services,
    Startup,
    Connections,
    History,
    Components,
    Settings,
    About,
}

/// How the process list is arranged, as in Argus's toolbar switch.
#[derive(PartialEq, Clone, Copy)]
pub enum View {
    Apps,
    Tree,
    List,
}

#[derive(PartialEq, Clone, Copy)]
pub enum SortCol {
    Name,
    Pid,
    Cpu,
    Mem,
    DiskR,
    DiskW,
    Gpu,
}

#[derive(PartialEq, Clone, Copy)]
pub enum Kind {
    Section,
    Group,
    Proc,
}

/// One line of the process list.
pub struct Row {
    pub kind: Kind,
    pub key: String,
    pub label: String,
    pub sub: String,
    pub pid: Option<u32>,
    pub pids: Vec<u32>,
    pub depth: u8,
    pub expandable: bool,
    pub open: bool,
    pub icon: Option<u32>,
    pub category: Category,
    pub cpu: f32,
    pub mem: u64,
    pub disk_r: f64,
    pub disk_w: f64,
    /// Busiest-engine GPU share (groups sum their members, capped at 100).
    pub gpu: f32,
    pub gpu_mem: u64,
    /// Engine shares by identity, so a group sums per engine (Argus's rule).
    pub gpu_engines: Vec<ProcEngine>,
}

impl Row {
    /// Adds engine shares by full identity (adapter, physical GPU, node), then
    /// takes the busiest engine: two processes on different engines do not add up.
    fn merge_gpu(&mut self, engines: &[ProcEngine]) {
        for e in engines {
            match self.gpu_engines.iter_mut().find(|x| (x.adapter, x.phys, x.node) == (e.adapter, e.phys, e.node)) {
                Some(x) => x.util += e.util,
                None => self.gpu_engines.push(*e),
            }
        }
        self.gpu = self.gpu_engines.iter().map(|e| e.util).fold(0.0, f32::max).min(100.0);
    }

    fn add(&mut self, p: &ProcInfo) {
        self.cpu += p.cpu;
        self.mem += p.mem;
        self.disk_r += p.disk_r;
        self.disk_w += p.disk_w;
        self.merge_gpu(&p.gpu_engines);
        self.gpu_mem += p.gpu_dedicated;
        self.pids.push(p.pid);
    }
}

pub fn display_name(p: &ProcInfo) -> String {
    match &p.description {
        Some(d) => d.to_string(),
        None => strip_exe(&p.name).to_string(),
    }
}

fn strip_exe(name: &str) -> &str {
    if name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".exe") { &name[..name.len() - 4] } else { name }
}

fn empty_row() -> Row {
    Row {
        kind: Kind::Proc,
        key: String::new(),
        label: String::new(),
        sub: String::new(),
        pid: None,
        pids: Vec::new(),
        depth: 0,
        expandable: false,
        open: false,
        icon: None,
        category: Category::Background,
        cpu: 0.0,
        mem: 0,
        disk_r: 0.0,
        disk_w: 0.0,
        gpu: 0.0,
        gpu_mem: 0,
        gpu_engines: Vec::new(),
    }
}

fn proc_row(p: &ProcInfo, depth: u8) -> Row {
    Row {
        kind: Kind::Proc,
        key: format!("pid:{}", p.pid),
        label: display_name(p),
        sub: p.name.clone(),
        pid: Some(p.pid),
        pids: vec![p.pid],
        depth,
        icon: p.icon,
        category: p.category,
        cpu: p.cpu,
        mem: p.mem,
        disk_r: p.disk_r,
        disk_w: p.disk_w,
        gpu: p.gpu,
        gpu_mem: p.gpu_dedicated,
        gpu_engines: p.gpu_engines.clone(),
        ..empty_row()
    }
}

pub struct App {
    rx: std::sync::Arc<veyron_core::FrameSlot>,
    pub(crate) settings: veyron_core::settings::Settings,
    /// Settings page: start-with-Windows as last read from the registry.
    login_start: Option<bool>,
    snap: Snapshot,
    history: History,
    icons: Icons,
    sys: Option<SystemInfo>,
    tab: Tab,
    view: View,
    perf: perf::Device,
    search: String,
    search_id: egui::Id,
    sort: SortCol,
    desc: bool,
    /// Groups the user opened (Apps view).
    expanded: HashSet<String>,
    /// Sections and tree nodes the user closed.
    collapsed: HashSet<String>,
    selected: Option<String>,
    show_details: bool,
    /// The window is wide enough for the details panel this frame.
    details_fit: bool,
    status: String,
    pages: lists::Pages,
    timing: Option<timing::Timing>,
    shot_frames: u32,
    started: std::time::Instant,
    /// When the last frame began, for the frame cap (see `cap_frame_rate`).
    last_frame: std::time::Instant,
    trimmed: bool,
    minimized: bool,
    frames_drawn: u32,
    parked_done: bool,
}

impl App {
    /// `sampler` is started before the window (see main), so its first
    /// reading overlaps window and graphics setup.
    pub fn new(ctx: &egui::Context, sampler: (std::sync::Arc<veyron_core::FrameSlot>, std::sync::Arc<veyron_core::MetaStore>), settings: veyron_core::settings::Settings) -> Self {
        let (rx, store) = sampler;
        if settings.tray {
            crate::tray::start(rx.clone());
        }
        crate::monitors::init(rx.clone());
        crate::monitors::apply(&settings);
        let view = match settings.process_view {
            1 => View::Tree,
            2 => View::List,
            _ => View::Apps,
        };
        let show_details = settings.details;
        Self {
            rx,
            settings,
            login_start: None,
            snap: Snapshot::default(),
            history: History::default(),
            icons: Icons::new(store),
            sys: None,
            tab: Tab::Processes,
            view,
            perf: perf::Device::Cpu,
            search: String::new(),
            search_id: egui::Id::unique("veyron-search"),
            sort: SortCol::Name,
            desc: false,
            expanded: HashSet::new(),
            collapsed: HashSet::new(),
            selected: None,
            show_details,
            details_fit: true,
            status: String::new(),
            pages: lists::Pages::new(ctx),
            timing: timing::Timing::from_env(),
            shot_frames: 0,
            started: std::time::Instant::now(),
            last_frame: std::time::Instant::now(),
            trimmed: false,
            minimized: false,
            frames_drawn: 0,
            parked_done: false,
        }
    }

    fn visible_procs(&self) -> Vec<&ProcInfo> {
        let q = self.search.trim().to_lowercase();
        self.snap
            .procs
            .iter()
            .filter(|p| p.pid != 0)
            .filter(|p| {
                q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.pid.to_string() == q
                    || p.description.as_deref().is_some_and(|d| d.to_lowercase().contains(&q))
                    || p.path.as_deref().is_some_and(|d| d.to_lowercase().contains(&q))
            })
            .collect()
    }

    fn sort_rows(&self, rows: &mut [Row]) {
        let (sort, desc) = (self.sort, self.desc);
        rows.sort_by(|a, b| {
            let o = match sort {
                SortCol::Name => a.label.to_lowercase().cmp(&b.label.to_lowercase()),
                SortCol::Pid => a.pids.iter().min().cmp(&b.pids.iter().min()),
                SortCol::Cpu => a.cpu.total_cmp(&b.cpu),
                SortCol::Mem => a.mem.cmp(&b.mem),
                SortCol::DiskR => a.disk_r.total_cmp(&b.disk_r),
                SortCol::DiskW => a.disk_w.total_cmp(&b.disk_w),
                SortCol::Gpu => a.gpu.total_cmp(&b.gpu).then(a.gpu_mem.cmp(&b.gpu_mem)),
            };
            let o = if desc { o.reverse() } else { o };
            o.then(a.pid.cmp(&b.pid))
        });
    }

    pub fn build_rows(&self) -> Vec<Row> {
        let procs = self.visible_procs();
        match self.view {
            View::Apps => self.rows_by_app(&procs),
            View::Tree if self.search.trim().is_empty() => self.rows_tree(&procs),
            // A filtered tree has holes; show the matches flat.
            View::Tree | View::List => {
                let mut rows: Vec<Row> = procs.iter().map(|p| proc_row(p, 0)).collect();
                self.sort_rows(&mut rows);
                rows
            }
        }
    }

    /// Apps view: sections by category, one group per executable.
    fn rows_by_app(&self, procs: &[&ProcInfo]) -> Vec<Row> {
        let mut groups: HashMap<String, Row> = HashMap::new();
        let mut members: HashMap<String, Vec<&ProcInfo>> = HashMap::new();
        for p in procs {
            let key = format!("grp:{}", p.path.as_deref().unwrap_or(&p.name).to_lowercase());
            let g = groups.entry(key.clone()).or_insert_with(|| Row {
                kind: Kind::Group,
                key: key.clone(),
                pids: Vec::new(),
                cpu: 0.0,
                mem: 0,
                disk_r: 0.0,
                disk_w: 0.0,
                gpu: 0.0,
                gpu_mem: 0,
                gpu_engines: Vec::new(),
                ..proc_row(p, 0)
            });
            g.add(p);
            // A group is an app if any of its processes has a window.
            if p.category == Category::App || (g.category == Category::Windows && p.category == Category::Background) {
                g.category = p.category;
            }
            if g.icon.is_none() {
                g.icon = p.icon;
            }
            members.entry(key).or_default().push(p);
        }

        let mut out = Vec::new();
        for (cat, title) in
            [(Category::App, "Apps"), (Category::Background, "Background processes"), (Category::Windows, "Windows processes")]
        {
            let keys: Vec<String> = groups.iter().filter(|(_, g)| g.category == cat).map(|(k, _)| k.clone()).collect();
            if keys.is_empty() {
                continue;
            }
            let mut rows: Vec<Row> = keys.iter().filter_map(|k| groups.remove(k)).collect();
            let key = format!("sec:{title}");
            let open = !self.collapsed.contains(&key);
            let mut sec = Row { kind: Kind::Section, key, label: title.into(), expandable: true, open, category: cat, ..empty_row() };
            for r in &rows {
                sec.cpu += r.cpu;
                sec.mem += r.mem;
                sec.disk_r += r.disk_r;
                sec.disk_w += r.disk_w;
                sec.merge_gpu(&r.gpu_engines);
                sec.gpu_mem += r.gpu_mem;
            }
            sec.sub = rows.len().to_string();
            out.push(sec);
            if !open {
                continue;
            }
            self.sort_rows(&mut rows);
            for mut g in rows {
                let n = g.pids.len();
                g.pid = (n == 1).then(|| g.pids[0]);
                g.expandable = n > 1;
                g.open = n > 1 && self.expanded.contains(&g.key);
                let (key, open) = (g.key.clone(), g.open);
                out.push(g);
                if open {
                    let mut kids: Vec<Row> = members[&key].iter().map(|p| proc_row(p, 1)).collect();
                    self.sort_rows(&mut kids);
                    out.extend(kids);
                }
            }
        }
        out
    }

    /// Tree view: each process under the one that started it.
    fn rows_tree(&self, procs: &[&ProcInfo]) -> Vec<Row> {
        let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, *p)).collect();
        let mut children: HashMap<u32, Vec<&ProcInfo>> = HashMap::new();
        let mut roots = Vec::new();
        for p in procs {
            // The parent must have started first: Windows reuses PIDs, so a
            // dead parent's PID can belong to a newer, unrelated process.
            // Ordering by (start, PID) also rules out cycles, so every process
            // is reachable from a root and none drops out of the tree.
            let real_parent = by_pid.get(&p.parent).is_some_and(|q| q.pid != p.pid && (q.create, q.pid) < (p.create, p.pid));
            if real_parent {
                children.entry(p.parent).or_default().push(p);
            } else {
                roots.push(*p);
            }
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        self.tree_level(&roots, 0, &children, &mut seen, &mut out);
        out
    }

    fn tree_level(
        &self,
        level: &[&ProcInfo],
        depth: u8,
        children: &HashMap<u32, Vec<&ProcInfo>>,
        seen: &mut HashSet<u32>,
        out: &mut Vec<Row>,
    ) {
        let mut rows: Vec<Row> = level.iter().map(|p| proc_row(p, depth)).collect();
        self.sort_rows(&mut rows);
        for mut r in rows {
            let pid = r.pid.unwrap_or(0);
            // A reused parent PID can form a cycle; visit each process once.
            if !seen.insert(pid) {
                continue;
            }
            let kids = children.get(&pid);
            r.expandable = kids.is_some();
            r.open = r.expandable && !self.collapsed.contains(&r.key);
            let open = r.open;
            out.push(r);
            if let (true, Some(k)) = (open, kids) {
                self.tree_level(k, depth.saturating_add(1), children, seen, out);
            }
        }
    }

    pub fn toggle(&mut self, key: &str, kind: Kind) {
        let set = if kind == Kind::Group { &mut self.expanded } else { &mut self.collapsed };
        if !set.remove(key) {
            set.insert(key.to_string());
        }
    }

    pub fn end(&mut self, pids: &[u32], tree: bool) {
        let mut ok = 0;
        for &pid in pids {
            if tree {
                ok += veyron_core::actions::terminate_tree(pid, &self.snap.procs);
            } else if veyron_core::actions::terminate(pid) {
                ok += 1;
            }
        }
        self.status = if ok > 0 {
            format!("Ended {ok} process{}", if ok == 1 { "" } else { "es" })
        } else {
            "Access denied: run Veyron as administrator to end this process".into()
        };
    }

    /// Shows a process in the Processes list, selected (from a connection).
    pub fn go_to_process(&mut self, pid: u32) {
        self.tab = Tab::Processes;
        self.view = View::List;
        self.search = pid.to_string();
        self.selected = Some(format!("pid:{pid}"));
        self.show_details = true;
    }

    fn receive(&mut self) {
        if let Some(msg) = self.pages.poll().pop() {
            self.status = msg;
        }
        let mut got = false;
        if let Some(f) = self.rx.take() {
            self.snap = f.snapshot;
            self.history = f.history;
            got = true;
        }
        if got {
            if self.sys.is_none() && self.snap.mem_total > 0 {
                self.sys = Some(system_info(self.snap.cpu_brand.clone(), self.snap.cores.len(), self.snap.mem_total));
            }
            let live: HashSet<u32> = self.snap.procs.iter().filter_map(|p| p.icon).collect();
            self.icons.retain(&live);
        }
    }

    /// At most 60 frames a second. egui redraws on every input event, and a
    /// mouse reports 500-1000 moves a second; vsync should hold that to the
    /// refresh rate, but on laptops with two GPUs (the frame is copied from
    /// one to the other) and while the window is covered, OpenGL's vsync
    /// often does not wait, and Veyron drew 270+ full-window frames a second
    /// (51 % GPU) just from the pointer moving over it. Waiting out the rest of
    /// 1/60 s here caps it whatever the driver does; at 1 frame a second when
    /// idle it never waits.
    fn cap_frame_rate(&mut self) {
        const MIN_FRAME: std::time::Duration = std::time::Duration::from_micros(16_667);
        let since = self.last_frame.elapsed();
        if since < MIN_FRAME {
            std::thread::sleep(MIN_FRAME - since);
        }
        self.last_frame = std::time::Instant::now();
    }

    /// Dev aid: `VEYRON_SHOT=<png>` saves the window once data has arrived, then exits.
    fn dev_screenshot(&mut self, ctx: &egui::Context) {
        // Dev aid: `VEYRON_CYCLE=1` visits every page in turn, 5 s each, for
        // soak-testing memory across pages.
        // `VEYRON_CYCLE=<n>` (1-5) stays on that page instead.
        if let Some(v) = std::env::var_os("VEYRON_CYCLE") {
            let tabs = [Tab::Processes, Tab::Performance, Tab::Services, Tab::Startup, Tab::Connections, Tab::History, Tab::Components, Tab::Settings, Tab::About];
            let pinned = v.to_str().and_then(|s| s.parse::<usize>().ok()).filter(|n| (1..=tabs.len()).contains(n));
            self.tab = match pinned {
                Some(n) => tabs[n - 1],
                None => tabs[(self.started.elapsed().as_secs() / 5) as usize % tabs.len()],
            };
            // Frames drawn and why, every 5 s, to %TEMP%\veyron-fps.txt.
            self.shot_frames += 1;
            let secs = self.started.elapsed().as_secs();
            if secs >= 5 && secs % 5 == 0 && self.shot_frames > 1 {
                let causes: Vec<String> = ctx.repaint_causes().iter().map(|c| c.to_string()).collect();
                let line = format!("t={secs}s frames={} causes={causes:?}\n", self.shot_frames);
                let path = std::env::temp_dir().join("veyron-fps.txt");
                let _ = std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
                self.shot_frames = 1;
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        let Ok(path) = std::env::var("VEYRON_SHOT") else { return };
        match std::env::var("VEYRON_TAB").as_deref() {
            Ok("perf") => self.tab = Tab::Performance,
            Ok("disk") => {
                self.tab = Tab::Performance;
                self.perf = perf::Device::Disk;
            }
            Ok("gpu") => {
                self.tab = Tab::Performance;
                if let Some(i) = primary_gpu(&self.snap) {
                    self.perf = perf::Device::Gpu(i);
                }
            }
            Ok("services") => self.tab = Tab::Services,
            Ok("startup") => self.tab = Tab::Startup,
            Ok("connections") => self.tab = Tab::Connections,
            Ok("history") => self.tab = Tab::History,
            Ok("components") => self.tab = Tab::Components,
            Ok("settings") => self.tab = Tab::Settings,
            Ok("about") => self.tab = Tab::About,
            Ok("tree") => self.view = View::Tree,
            Ok("list") => self.view = View::List,
            _ => {}
        }
        self.shot_frames += 1;
        ctx.request_repaint();
        // VEYRON_SHOT_SAMPLES: readings to collect first, so charts fill in.
        let want = std::env::var("VEYRON_SHOT_SAMPLES").ok().and_then(|v| v.parse().ok()).unwrap_or(6usize);
        if self.history.cpu.len() >= want && self.shot_frames > 10 {
            self.shot_frames = 0;
            ctx.request_screenshot(move |img| {
                let [w, h] = img.resolution();
                let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                let _ = image::save_buffer(&path, &raw, w as u32, h as u32, image::ColorType::Rgba8);
                std::process::exit(0);
            });
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        use crate::theme::{DETAILS_W, TOOLBAR_H, VITALS_H, WINDOW};
        let ctx = ui.ctx().clone();
        self.cap_frame_rate();
        crate::tray::frame_started();
        self.receive();
        // The monitors' own menus and dragging change settings too.
        if crate::monitors::sync(&mut self.settings) {
            self.save_settings();
        }
        // "Always run as administrator" took effect (or not): remember it
        // for the next launch.
        if !self.pages.admin_busy
            && let Some(on) = self.pages.admin_result
            && on != self.settings.admin_start
        {
            self.settings.admin_start = on;
            self.save_settings();
        }
        // Hidden start (--hidden): eframe shows the window after the first
        // frame, so hide it on the second; it waits off-screen until shown.
        if !self.parked_done {
            self.frames_drawn += 1;
            if !veyron_core::HIDDEN.load(std::sync::atomic::Ordering::Relaxed) {
                self.parked_done = true;
            } else if self.frames_drawn >= 2 {
                crate::tray::park();
                self.parked_done = true;
            } else {
                ctx.request_repaint();
            }
        }
        self.dev_screenshot(&ctx);
        self.timing_begin(&ctx);
        self.shortcuts(&ctx);
        // Release one-time startup memory once the window is up, and again
        // whenever it is minimized.
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if self.settings.trim_memory
            && ((!self.trimmed && self.started.elapsed() > std::time::Duration::from_secs(2)) || (minimized && !self.minimized))
        {
            self.trimmed = true;
            veyron_core::actions::trim_own_memory();
        }
        // Alt+F4 and the taskbar's Close: to the tray when that is chosen.
        if ctx.input(|i| i.viewport().close_requested()) && self.settings.close_to_tray && crate::tray::is_active() && !crate::tray::quitting() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            crate::tray::hide_main();
            veyron_core::actions::trim_own_memory();
        }
        self.minimized = minimized;
        let bg = egui::Frame::new().fill(WINDOW);

        egui::Panel::top("toolbar").exact_size(TOOLBAR_H).frame(bg).show_separator_line(false).show(ui, |ui| self.toolbar(ui));
        egui::Panel::top("nav")
            .frame(bg.inner_margin(egui::Margin { left: 16, right: 16, top: 0, bottom: 8 }))
            .show_separator_line(false)
            .show(ui, |ui| self.nav(ui));
        egui::Panel::bottom("status")
            .frame(bg.inner_margin(egui::Margin { left: 16, right: 16, top: 6, bottom: 8 }))
            .show_separator_line(false)
            .show(ui, |ui| self.status_bar(ui));

        match self.tab {
            Tab::Processes => {
                egui::Panel::top("vitals")
                    .exact_size(VITALS_H + 8.0)
                    .frame(bg.inner_margin(egui::Margin { left: 16, right: 16, top: 0, bottom: 8 }))
                    .show_separator_line(false)
                    .show(ui, |ui| self.vitals(ui));
                // The table needs ~800 px (fixed columns plus a readable Name);
                // narrower windows hide the panel until there is room again.
                // The saved choice is kept.
                self.details_fit = ui.available_width() - DETAILS_W >= 800.0;
                if self.show_details && self.details_fit {
                    egui::Panel::right("details")
                        .exact_size(DETAILS_W)
                        .frame(bg.inner_margin(egui::Margin { left: 0, right: 16, top: 0, bottom: 0 }))
                        .show_separator_line(false)
                        .show(ui, |ui| self.details(ui));
                }
                egui::CentralPanel::default()
                    .frame(bg.inner_margin(egui::Margin { left: 16, right: 8, top: 0, bottom: 0 }))
                    .show(ui, |ui| self.table(ui));
            }
            Tab::Performance => {
                egui::CentralPanel::default()
                    .frame(bg.inner_margin(egui::Margin { left: 16, right: 16, top: 0, bottom: 0 }))
                    .show(ui, |ui| self.performance(ui));
            }
            Tab::History | Tab::Components | Tab::Settings | Tab::About => {
                egui::CentralPanel::default()
                    .frame(bg.inner_margin(egui::Margin { left: 16, right: 16, top: 0, bottom: 0 }))
                    .show(ui, |ui| match self.tab {
                        Tab::History => self.history_page(ui),
                        Tab::Components => self.components_page(ui),
                        Tab::Settings => self.settings_page(ui),
                        _ => self.about_page(ui),
                    });
            }
            Tab::Services | Tab::Startup | Tab::Connections => {
                egui::CentralPanel::default()
                    .frame(bg.inner_margin(egui::Margin { left: 16, right: 16, top: 0, bottom: 0 }))
                    .show(ui, |ui| match self.tab {
                        Tab::Services => self.services_page(ui),
                        Tab::Startup => self.startup_page(ui),
                        _ => self.connections_page(ui),
                    });
            }
        }
        chrome::resize_edges(&ctx);
        self.timing_end();
    }
}

/// The adapter Argus's GPU card follows: the one with the most dedicated
/// memory (the discrete GPU on hybrid laptops), so the card stays on one
/// device instead of jumping between adapters.
pub fn primary_gpu(s: &Snapshot) -> Option<usize> {
    (0..s.gpus.len()).max_by_key(|&i| s.gpus[i].dedicated_total)
}

/// System-wide GPU figure, as Task Manager's column header shows it: the
/// busiest adapter.
pub fn gpu_total(s: &Snapshot) -> f32 {
    s.gpus.iter().map(|g| g.util).fold(0.0, f32::max)
}
