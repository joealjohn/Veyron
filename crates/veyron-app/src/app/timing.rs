//! Dev aid: `VEYRON_TIMING=<file>` measures how fast Veyron responds, the
//! way Argus states its own figures, and appends the results to `<file>`:
//!
//! - `start`: from Windows creating the process to the end of the first
//!   frame that shows the process list.
//! - `switch <page>`: from changing page to the end of the first frame that
//!   shows that page with its data (a list page waits for its list).
//! - `sort <column>`: from changing the sort to the end of the frame that
//!   draws the re-sorted list.
//!
//! Times stop when Veyron has finished drawing a frame, before the GPU
//! shows it (at most one display refresh later, ~16 ms at 60 Hz). After
//! the script Veyron exits.

use std::time::Instant;

use super::{App, SortCol, Tab};

enum Step {
    Switch(Tab, &'static str),
    Sort(SortCol, &'static str),
}

pub struct Timing {
    path: String,
    started: bool,
    steps: Vec<Step>,
    next: usize,
    /// The step in flight and when it began.
    pending: Option<(usize, Instant)>,
    lines: Vec<String>,
}

impl Timing {
    pub fn from_env() -> Option<Self> {
        let path = std::env::var("VEYRON_TIMING").ok()?;
        let mut steps = Vec::new();
        for _ in 0..10 {
            for (t, n) in [
                (Tab::Performance, "Performance"),
                (Tab::Services, "Services"),
                (Tab::Startup, "Startup"),
                (Tab::Connections, "Connections"),
                (Tab::Processes, "Processes"),
            ] {
                steps.push(Step::Switch(t, n));
            }
            for (c, n) in [(SortCol::Cpu, "CPU"), (SortCol::Mem, "Memory"), (SortCol::Pid, "PID"), (SortCol::Name, "Name")] {
                steps.push(Step::Sort(c, n));
            }
        }
        Some(Self { path, started: false, steps, next: 0, pending: None, lines: Vec::new() })
    }
}

impl App {
    /// Called at the start of a frame: begins the next step.
    pub(super) fn timing_begin(&mut self, ctx: &eframe::egui::Context) {
        let Some(t) = self.timing.as_mut() else { return };
        ctx.request_repaint();
        if !t.started || t.pending.is_some() {
            return;
        }
        if t.next >= t.steps.len() {
            let mut text = t.lines.join("\n");
            text.push('\n');
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&t.path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
            std::process::exit(0);
        }
        let i = t.next;
        t.next += 1;
        t.pending = Some((i, Instant::now()));
        match t.steps[i] {
            Step::Switch(tab, _) => self.tab = tab,
            Step::Sort(col, _) => {
                self.sort = col;
                self.desc = col != SortCol::Name && col != SortCol::Pid;
            }
        }
    }

    /// Called at the end of a frame: finishes the step if its screen is complete.
    pub(super) fn timing_end(&mut self) {
        let ready_list = |app: &App| app.snap.procs.len() > 1;
        let Some(t) = self.timing.as_ref() else { return };
        if !t.started {
            if t.lines.is_empty() {
                let ms = veyron_core::actions::process_age_ms();
                self.timing.as_mut().unwrap().lines.push(format!("first-frame {ms:.1}"));
            }
            if ready_list(self) {
                let ms = veyron_core::actions::process_age_ms();
                let t = self.timing.as_mut().unwrap();
                t.lines.push(format!("start {ms:.1}"));
                t.started = true;
            }
            return;
        }
        let Some((i, at)) = t.pending else { return };
        let done = match t.steps[i] {
            Step::Switch(Tab::Services, _) => self.pages.loaded(0),
            Step::Switch(Tab::Startup, _) => self.pages.loaded(1),
            Step::Switch(Tab::Connections, _) => self.pages.loaded(2),
            _ => true,
        };
        if done {
            let ms = at.elapsed().as_secs_f64() * 1000.0;
            let label = match t.steps[i] {
                Step::Switch(_, n) => format!("switch {n}"),
                Step::Sort(_, n) => format!("sort {n}"),
            };
            let t = self.timing.as_mut().unwrap();
            t.lines.push(format!("{label} {ms:.2}"));
            t.pending = None;
        }
    }
}
