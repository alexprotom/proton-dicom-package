//! The window: a menu bar, a tab per tool, the tab's files, options and
//! settings in the middle, the log of its last run and the Run button at
//! the bottom.
//!
//! It looks like Rust DICOM Station because it is made the same way: egui's
//! own dark theme, sections that fold, two-column forms whose labels line
//! up, the explanations in tooltips, the same glyphs on the buttons.

use crate::run::{self, Job, Kind, Log, Outcome};
use crate::settings::{self, Field, Settings, Value};
use crate::state::{self, Session, ToolSession};
use crate::tools::{self, Files, TOOLS, Tool};
use eframe::egui;
use egui::{Color32, RichText};
use rds_pct_core::config::Format;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Width of a text or list field.
const TEXT_W: f32 = 360.0;

pub struct App {
    tabs: Vec<Tab>,
    current: usize,
    theme: egui::ThemePreference,
    /// The run in progress and the tab it belongs to. One at a time: a tool
    /// takes all processors but two, or the graphics card.
    job: Option<(usize, Job)>,
    /// Where the window keeps its settings ([`state`]).
    dir: PathBuf,
    /// The question whether to stop the run and close is on screen.
    confirm_close: bool,
    /// The answer was yes: the next close request goes through.
    closing: bool,
}

struct Tab {
    tool: &'static Tool,
    settings: Settings,
    files: Files,
    /// The settings file last loaded or saved.
    source: Option<PathBuf>,
    /// The settings as they were in `source`.
    saved: Option<toml::Table>,
    log: Log,
    last: Option<Outcome>,
    exe: Option<PathBuf>,
    /// Width of the label column: the longest name of the tab, so that the
    /// forms of all its sections share one left edge.
    label_w: Option<f32>,
}

/// What a click asks for, done once the drawing has let go of the tab.
enum Action {
    Load,
    SaveAs,
    Reset,
}

impl App {
    pub fn new(ctx: &egui::Context) -> App {
        let dir = state::dir();
        let (session, note) = Session::load(&dir);
        let theme = state::theme_of(&session.theme);
        ctx.set_theme(theme);
        let mut tabs: Vec<Tab> = TOOLS
            .iter()
            .map(|tool| Tab::new(tool, &dir, session.tools.get(tool.name)))
            .collect();
        let current = tabs
            .iter()
            .position(|t| t.tool.name == session.tab)
            .unwrap_or(0);
        if let Some(note) = note {
            tabs[current].log.push(Kind::Err, note);
        }
        App {
            tabs,
            current,
            theme,
            job: None,
            dir,
            confirm_close: false,
            closing: false,
        }
    }

    fn running(&self) -> Option<usize> {
        self.job.as_ref().map(|(i, _)| *i)
    }

    /// Hand the run's output to its tab; note how it ended.
    fn poll(&mut self, ctx: &egui::Context) {
        let Some((i, job)) = &mut self.job else {
            return;
        };
        let tab = &mut self.tabs[*i];
        let Some(outcome) = job.poll(&mut tab.log) else {
            // The clock on the run bar goes on.
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        };
        let name = tab.tool.name;
        let (kind, text) = match outcome {
            Outcome::Finished(t) => (Kind::Good, format!("{name} finished in {}", run::clock(t))),
            Outcome::Failed(status, t) => (
                Kind::Bad,
                format!(
                    "{name} failed ({}) after {}",
                    status
                        .code()
                        .map_or("ended by a signal".to_string(), |c| format!(
                            "exit code {c}"
                        )),
                    run::clock(t)
                ),
            ),
            Outcome::Stopped(t) => (
                Kind::Bad,
                format!("{name} was stopped after {}", run::clock(t)),
            ),
        };
        tab.log.push(kind, text);
        tab.last = Some(outcome);
        self.job = None;
    }

    /// Why the current tab cannot run now; empty: it can.
    fn blockers(&self) -> Vec<String> {
        let tab = &self.tabs[self.current];
        let mut out = Vec::new();
        if let Some(i) = self.running().filter(|i| *i != self.current) {
            out.push(format!(
                "{} is running: one tool at a time",
                self.tabs[i].tool.name
            ));
        }
        if tab.exe.is_none() {
            out.push(format!(
                "{} was not found next to rds-pct-gui or on the PATH",
                tab.tool.name
            ));
        }
        if tab.files.inputs.is_empty() {
            out.push("No input: add files or folders, or drop them onto the window".into());
        }
        let out_dir = tab.files.out_dir.trim();
        if !out_dir.is_empty() && Path::new(out_dir).is_relative() {
            out.push(format!(
                "The output folder {out_dir} is not a full path: choose it with the folder button"
            ));
        }
        out.extend(tab.settings.problems());
        out
    }

    /// Write the settings and start the tool.
    fn run(&mut self, ctx: &egui::Context) {
        if self.job.is_some() || !self.blockers().is_empty() {
            return;
        }
        let i = self.current;
        let config = self.dir.join(self.tabs[i].tool.config_file_name());
        let tab = &mut self.tabs[i];
        tab.log.clear();
        tab.last = None;
        // Looked for at start; checked again here, where it matters.
        let missing: Vec<String> = tab
            .files
            .inputs
            .iter()
            .filter(|p| !p.exists())
            .map(|p| format!("{} does not exist", p.display()))
            .collect();
        if !missing.is_empty() {
            for m in missing {
                tab.log.push(Kind::Bad, m);
            }
            return;
        }
        let written = tab
            .settings
            .render(tab.tool.name, tab.tool.format)
            .and_then(|text| state::write(&config, &text));
        if let Err(e) = written {
            tab.log
                .push(Kind::Bad, format!("The settings could not be written: {e}"));
            return;
        }
        let exe = tab.exe.clone().expect("a blocker without it");
        let args = tab.tool.args(&config, &tab.files);
        tab.log.push(
            Kind::Note,
            format!("> {}", tools::command_line(&exe, &args)),
        );
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match Job::start(&exe, &args, wake) {
            Ok(job) => self.job = Some((i, job)),
            Err(e) => tab.log.push(Kind::Bad, e),
        }
        self.save_session();
    }

    fn stop(&mut self) {
        if let Some((_, job)) = &mut self.job {
            job.stop();
        }
    }

    fn save_session(&self) {
        let mut session = Session {
            tab: self.tabs[self.current].tool.name.to_string(),
            theme: state::theme_name(self.theme).to_string(),
            ..Session::default()
        };
        for tab in &self.tabs {
            session.tools.insert(
                tab.tool.name.to_string(),
                ToolSession {
                    files: tab.files.clone(),
                    source: tab.source.clone(),
                },
            );
        }
        if let Err(e) = session.save(&self.dir) {
            eprintln!("rds-pct-gui: the session was not saved: {e}");
        }
    }

    /// Everything, for the next session: the files and options, and the
    /// settings of every tab (those that can be written: a list that is
    /// not TOML keeps the last good file).
    fn save_all(&self) {
        self.save_session();
        for tab in &self.tabs {
            let path = self.dir.join(tab.tool.config_file_name());
            let written = tab
                .settings
                .render(tab.tool.name, tab.tool.format)
                .and_then(|text| state::write(&path, &text));
            if let Err(e) = written {
                eprintln!(
                    "rds-pct-gui: the {} settings were not saved: {e}",
                    tab.tool.name
                );
            }
        }
    }

    fn act(&mut self, action: Action) {
        let tab = &mut self.tabs[self.current];
        match action {
            Action::Load => tab.load(),
            Action::SaveAs => tab.save_as(),
            Action::Reset => {
                tab.settings.reset();
                tab.source = None;
                tab.saved = None;
            }
        }
    }

    // -- Menu bar ---------------------------------------------------------
    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let mut action = None;
        let mut quit = false;
        let mut theme = self.theme;
        let tab = &self.tabs[self.current];
        let name = tab.tool.name;
        let changed = tab.settings.changed();
        egui::Panel::top(egui::Id::new("menu_bar")).show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui
                        .button(format!("📂 Load {name} settings…"))
                        .on_hover_text("Read a configuration file of the tool over its defaults")
                        .clicked()
                    {
                        action = Some(Action::Load);
                        ui.close();
                    }
                    if ui
                        .button(format!("💾 Save {name} settings as…"))
                        .on_hover_text(
                            "Write the settings of this tab as a configuration file the tool \
                             reads (--config)",
                        )
                        .clicked()
                    {
                        action = Some(Action::SaveAs);
                        ui.close();
                    }
                    ui.add_enabled_ui(changed > 0, |ui| {
                        ui.menu_button("⟲ Back to the defaults", |ui| {
                            if reset_confirm(ui, name, changed) {
                                action = Some(Action::Reset);
                            }
                        });
                    });
                    ui.separator();
                    if ui.button("Quit").clicked() {
                        quit = true;
                        ui.close();
                    }
                });
                ui.menu_button("View", |ui| {
                    ui.label("Appearance:");
                    theme.radio_buttons(ui);
                });
                ui.menu_button("Help", |ui| self.help(ui));
            });
        });
        if let Some(a) = action {
            self.act(a);
        }
        if theme != self.theme {
            self.theme = theme;
            ui.ctx().set_theme(theme);
            self.save_session();
        }
        if quit {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn help(&self, ui: &mut egui::Ui) {
        ui.set_max_width(430.0);
        ui.label("A tab for each tool of the package:");
        let version = env!("CARGO_PKG_VERSION");
        for t in &TOOLS {
            ui.horizontal(|ui| {
                ui.hyperlink_to(
                    t.name,
                    format!(
                        "https://github.com/alexprotom/rust-dicom-station-pct-package/blob/v{version}/docs/{}.md",
                        t.name
                    ),
                )
                .on_hover_text("Its documentation");
                ui.weak(t.summary);
            });
        }
        ui.separator();
        ui.weak(
            "The settings are the keys of the tool's configuration file. Hover a name for what \
             it means; a value that is not the default is marked, and ⟲ beside it puts the \
             default back.",
        );
        ui.weak(
            "Run (F5) writes the settings to a configuration file and starts the tool with it. \
             The tool checks them as it checks any file, and says so in the log.",
        );
        ui.weak(format!(
            "The window's own settings, and the configuration of the last run: {}",
            self.dir.display()
        ));
        ui.separator();
        ui.weak(format!(
            "Rust DICOM Station: pCT package {version} - research / QA software, not a medical device"
        ));
    }

    // -- Tabs -------------------------------------------------------------
    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let running = self.running();
        egui::Panel::top(egui::Id::new("tabs")).show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (i, tab) in self.tabs.iter().enumerate() {
                    let mut text = RichText::new(tab.tool.name).size(15.0);
                    if i == self.current {
                        text = text.strong();
                    }
                    if running == Some(i) {
                        text = RichText::new(format!("⏳ {}", tab.tool.name))
                            .size(15.0)
                            .strong();
                    }
                    if ui
                        .add(
                            egui::Button::selectable(self.current == i, text)
                                .min_size(egui::vec2(140.0, 28.0)),
                        )
                        .on_hover_text(tab.tool.summary)
                        .clicked()
                    {
                        self.current = i;
                    }
                }
            });
            ui.weak(self.tabs[self.current].tool.summary);
            ui.add_space(2.0);
        });
    }

    // -- Run bar ----------------------------------------------------------
    fn run_bar(&mut self, ui: &mut egui::Ui) {
        let blockers = self.blockers();
        let running_here = self.running() == Some(self.current);
        let tab = &self.tabs[self.current];
        let name = tab.tool.name;
        let elapsed = self.job.as_ref().map(|(_, j)| j.elapsed());
        let (mut run, mut stop) = (false, false);
        egui::Panel::bottom(egui::Id::new("run_bar")).show(ui, |ui| {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if running_here {
                        stop = ui
                            .add(
                                egui::Button::new(RichText::new("⏹ Stop").size(15.0))
                                    .min_size(egui::vec2(150.0, 30.0)),
                            )
                            .on_hover_text(format!(
                                "Stop {name}. What it has written so far stays."
                            ))
                            .clicked();
                    } else {
                        let can = blockers.is_empty();
                        let mut button =
                            egui::Button::new(RichText::new(format!("▶ Run {name}")).size(15.0))
                                .min_size(egui::vec2(150.0, 30.0));
                        if can {
                            button = button.fill(ui.visuals().selection.bg_fill);
                        }
                        let r = ui.add_enabled(can, button);
                        run = r
                            .on_hover_text("Write the settings and start the tool (F5)")
                            .on_disabled_hover_text(blockers.join("\n"))
                            .clicked();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let v = ui.visuals().clone();
                        if running_here {
                            ui.spinner();
                            ui.label(format!(
                                "Running {name} · {}",
                                run::clock(elapsed.unwrap_or_default())
                            ));
                        } else if let Some(first) = blockers.first() {
                            let more = if blockers.len() > 1 {
                                format!("  (+{} more)", blockers.len() - 1)
                            } else {
                                String::new()
                            };
                            ui.label(
                                RichText::new(format!("⚠ {first}{more}")).color(warn_color(&v)),
                            )
                            .on_hover_text(blockers.join("\n"));
                        } else {
                            match tab.last {
                                Some(Outcome::Finished(t)) => ui.label(
                                    RichText::new(format!("✔ Finished in {}", run::clock(t)))
                                        .color(good_color(&v)),
                                ),
                                Some(Outcome::Failed(_, t)) => ui.label(
                                    RichText::new(format!(
                                        "✖ Failed after {}: see the log",
                                        run::clock(t)
                                    ))
                                    .color(alert_color(&v)),
                                ),
                                Some(Outcome::Stopped(t)) => ui.label(
                                    RichText::new(format!("⏹ Stopped after {}", run::clock(t)))
                                        .color(alert_color(&v)),
                                ),
                                None => ui.weak("Ready"),
                            };
                        }
                    });
                });
            });
            ui.add_space(5.0);
        });
        if run {
            self.run(ui.ctx());
        }
        if stop {
            self.stop();
        }
    }

    // -- Log --------------------------------------------------------------
    fn log_panel(&mut self, ui: &mut egui::Ui) {
        let dir = self.dir.clone();
        let tab = &mut self.tabs[self.current];
        egui::Panel::bottom(egui::Id::new("log"))
            .resizable(true)
            .default_size(240.0)
            .min_size(90.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Log").strong());
                    ui.weak(format!("what {} prints", tab.tool.name));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!tab.log.lines.is_empty(), egui::Button::new("🗑"))
                            .on_hover_text("Clear the log")
                            .clicked()
                        {
                            tab.log.clear();
                        }
                        if ui
                            .add_enabled(!tab.log.lines.is_empty(), egui::Button::new("📋 Log"))
                            .on_hover_text("Copy the log")
                            .clicked()
                        {
                            ui.ctx().copy_text(tab.log.text());
                        }
                        let config = dir.join(tab.tool.config_file_name());
                        let command = tools::command_line(
                            tab.exe.as_deref().unwrap_or(Path::new(tab.tool.name)),
                            &tab.tool.args(&config, &tab.files),
                        );
                        if ui
                            .button("📋 Command")
                            .on_hover_text(format!(
                                "Copy the command line Run starts:\n{command}\n\n(Run writes the \
                                 settings file first.)"
                            ))
                            .clicked()
                        {
                            ui.ctx().copy_text(command);
                        }
                    });
                });
                ui.separator();
                let v = ui.visuals().clone();
                let log = &tab.log;
                let live: Vec<&String> = log.live.iter().flatten().collect();
                let rows = log.lines.len() + live.len();
                if rows == 0 {
                    ui.weak("What the tool prints comes here when it runs.");
                    return;
                }
                let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
                egui::ScrollArea::both()
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .show_rows(ui, row_h, rows, |ui, range| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        for i in range {
                            let (kind, text) = match log.lines.get(i) {
                                Some((k, t)) => (*k, t.as_str()),
                                None => (Kind::Out, live[i - log.lines.len()].as_str()),
                            };
                            let color = match kind {
                                Kind::Out => v.text_color(),
                                Kind::Err => warn_color(&v),
                                Kind::Note => v.weak_text_color(),
                                Kind::Good => good_color(&v),
                                Kind::Bad => alert_color(&v),
                            };
                            ui.label(RichText::new(text).monospace().color(color));
                        }
                    });
            });
    }

    // -- The tab ----------------------------------------------------------
    fn tab_body(&mut self, ui: &mut egui::Ui) {
        let tab = &mut self.tabs[self.current];
        let label_w = match tab.label_w {
            Some(w) => w,
            None => {
                let w = label_width(ui, tab);
                tab.label_w = Some(w);
                w
            }
        };
        files_ui(ui, tab, label_w);
        ui.add_space(8.0);
        let action = settings_header(ui, tab);
        ui.add_space(2.0);
        let name = tab.tool.name;
        let open = tab.tool.open;
        for section in &mut tab.settings.sections {
            section_ui(ui, name, open, section, label_w);
        }
        if let Some(a) = action {
            self.act(a);
        }
    }

    /// Files dropped onto the window are inputs of the tab on screen.
    fn take_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        add_inputs(&mut self.tabs[self.current].files, dropped);
    }

    fn drop_hint(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("drop_hint"),
        ));
        let rect = ctx.content_rect();
        painter.rect_filled(rect, 0.0, Color32::from_black_alpha(170));
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            format!(
                "Drop to add as inputs of {}",
                self.tabs[self.current].tool.name
            ),
            egui::FontId::proportional(20.0),
            Color32::WHITE,
        );
    }

    /// Closing while a tool runs would stop it: ask first.
    fn close_request(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.job.is_some() && !self.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        if !self.confirm_close {
            return;
        }
        let Some(i) = self.running() else {
            self.confirm_close = false;
            return;
        };
        let name = self.tabs[i].tool.name;
        let (mut stop, mut keep) = (false, false);
        let modal = egui::Modal::new(egui::Id::new("confirm_close")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.label(RichText::new(format!("{name} is running")).strong());
            ui.label("Closing the window stops it. What it has written so far stays.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                stop = ui.button("⏹ Stop it and close").clicked();
                keep = ui.button("Keep it running").clicked();
            });
        });
        if stop {
            self.stop();
            self.closing = true;
            self.confirm_close = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if keep || modal.should_close() {
            self.confirm_close = false;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.take_dropped_files(&ctx);
        if !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.run(&ctx);
        }
        self.menu_bar(ui);
        self.tab_bar(ui);
        self.run_bar(ui);
        self.log_panel(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.tab_body(ui));
        });
        self.close_request(&ctx);
        self.drop_hint(&ctx);
    }

    fn on_exit(&mut self) {
        // However the window went, a tool it started does not outlive it.
        self.stop();
        self.save_all();
    }
}

impl Tab {
    fn new(tool: &'static Tool, dir: &Path, session: Option<&ToolSession>) -> Tab {
        let mut settings = Settings::from_template(tool.template, tool.format)
            .expect("every template is read by the tests");
        let mut log = Log::default();
        // The settings of the last session, which the window wrote itself.
        let path = dir.join(tool.config_file_name());
        if path.is_file() {
            match settings.load(&path) {
                Ok(notes) => {
                    for n in notes {
                        log.push(Kind::Err, format!("The last session's settings: {n}"));
                    }
                }
                Err(e) => log.push(
                    Kind::Err,
                    format!("The last session's settings were not read: {e}"),
                ),
            }
        }
        let session = session.cloned().unwrap_or_default();
        // What the source file holds now, to tell whether the tab differs.
        let saved = session.source.as_ref().and_then(|p| {
            let mut s = Settings::from_template(tool.template, tool.format).ok()?;
            s.load(p).ok()?;
            s.to_table().ok()
        });
        Tab {
            tool,
            settings,
            files: session.files,
            source: session.source,
            saved,
            log,
            last: None,
            exe: tools::executable(tool.name),
            label_w: None,
        }
    }

    fn start_dir(&self) -> Option<PathBuf> {
        self.source
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    }

    fn load(&mut self) {
        let mut d = rfd::FileDialog::new()
            .set_title(format!("Load {} settings", self.tool.name))
            .add_filter("Configuration", &["md", "toml"])
            .add_filter("All files", &["*"]);
        if let Some(dir) = self.start_dir() {
            d = d.set_directory(dir);
        }
        let Some(path) = d.pick_file() else {
            return;
        };
        match self.settings.load(&path) {
            Ok(notes) => {
                self.log
                    .push(Kind::Note, format!("Settings read from {}", path.display()));
                for n in notes {
                    self.log.push(Kind::Err, n);
                }
                self.saved = self.settings.to_table().ok();
                self.source = Some(path);
            }
            Err(e) => self
                .log
                .push(Kind::Bad, format!("The settings were not read: {e}")),
        }
    }

    fn save_as(&mut self) {
        let (first, second) = match self.tool.format {
            Format::Markdown => (("Markdown", "md"), ("TOML", "toml")),
            Format::Toml => (("TOML", "toml"), ("Markdown", "md")),
        };
        let mut d = rfd::FileDialog::new()
            .set_title(format!("Save {} settings", self.tool.name))
            .set_file_name(self.tool.config_file_name())
            .add_filter(first.0, &[first.1])
            .add_filter(second.0, &[second.1]);
        if let Some(dir) = self.start_dir() {
            d = d.set_directory(dir);
        }
        let Some(path) = d.save_file() else {
            return;
        };
        // The extension decides, as it does for the tool reading it.
        let written = self
            .settings
            .render(self.tool.name, Format::of(&path))
            .and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string()));
        match written {
            Ok(()) => {
                self.log
                    .push(Kind::Note, format!("Settings saved as {}", path.display()));
                self.saved = self.settings.to_table().ok();
                self.source = Some(path);
            }
            Err(e) => self
                .log
                .push(Kind::Bad, format!("The settings were not saved: {e}")),
        }
    }
}

/// Add paths to the inputs, each once.
fn add_inputs(files: &mut Files, paths: impl IntoIterator<Item = PathBuf>) {
    for p in paths {
        if !files.inputs.contains(&p) {
            files.inputs.push(p);
        }
    }
}

/// The widest name of the tab: setting keys and the labels of the files
/// block.
fn label_width(ui: &egui::Ui, tab: &Tab) -> f32 {
    let names = tab
        .settings
        .sections
        .iter()
        .flat_map(|s| s.fields.iter().map(|f| f.key.as_str()))
        .chain(["Inputs", "Output folder", "Options"])
        .chain(
            tab.tool
                .options
                .iter()
                .filter(|o| o.takes_text)
                .map(|o| o.label),
        );
    names
        .map(|n| {
            egui::WidgetText::from(RichText::new(n).strong())
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Body,
                )
                .size()
                .x
        })
        .fold(100.0, f32::max)
        + 6.0
}

/// A label in the first column of a form, at the width all forms of the
/// tab share.
fn form_label(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>, w: f32) -> egui::Response {
    ui.scope(|ui| {
        ui.set_min_width(w);
        ui.label(text)
    })
    .inner
}

fn files_ui(ui: &mut egui::Ui, tab: &mut Tab, label_w: f32) {
    let tool = tab.tool;
    let files = &mut tab.files;
    let id = ui.make_persistent_id((tool.name, "files"));
    let patterns: Vec<String> = tool.extensions.iter().map(|e| format!("*.{e}")).collect();
    let patterns = patterns.join(" and ");
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
        .show_header(ui, |ui| {
            ui.label(RichText::new("Files").strong());
            ui.weak(match files.inputs.len() {
                0 => "no input yet".to_string(),
                1 => "1 input".to_string(),
                n => format!("{n} inputs"),
            });
        })
        .body(|ui| {
            egui::Grid::new((tool.name, "files_grid"))
                .num_columns(2)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    form_label(ui, "Inputs", label_w).on_hover_text(format!(
                        "{patterns} files, and folders: a folder gives every {patterns} file in \
                         it"
                    ));
                    ui.vertical(|ui| {
                        let mut remove = None;
                        if files.inputs.is_empty() {
                            ui.weak(
                                "None yet: add files or folders, or drop them onto the window.",
                            );
                        }
                        for (i, p) in files.inputs.iter().enumerate() {
                            ui.horizontal(|ui| {
                                if ui
                                    .small_button("✖")
                                    .on_hover_text("Leave this input out")
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                                // A folder has no extension, as a rule.
                                let icon = if p.extension().is_some() {
                                    "📄"
                                } else {
                                    "📁"
                                };
                                ui.label(format!("{icon} {}", p.display()));
                            });
                        }
                        if let Some(i) = remove {
                            files.inputs.remove(i);
                        }
                        ui.horizontal(|ui| {
                            let last_dir = files
                                .inputs
                                .last()
                                .and_then(|p| p.parent())
                                .map(Path::to_path_buf);
                            if ui
                                .button("📄 Add files…")
                                .on_hover_text(format!("Choose {patterns} files"))
                                .clicked()
                            {
                                let mut d = rfd::FileDialog::new()
                                    .set_title(format!("Inputs of {}", tool.name))
                                    .add_filter(patterns.clone(), tool.extensions)
                                    .add_filter("All files", &["*"]);
                                if let Some(dir) = &last_dir {
                                    d = d.set_directory(dir);
                                }
                                if let Some(paths) = d.pick_files() {
                                    add_inputs(files, paths);
                                }
                            }
                            if ui
                                .button("📁 Add folder…")
                                .on_hover_text(format!("Every {patterns} file in a folder"))
                                .clicked()
                            {
                                let mut d = rfd::FileDialog::new()
                                    .set_title(format!("Input folder of {}", tool.name));
                                if let Some(dir) = &last_dir {
                                    d = d.set_directory(dir);
                                }
                                if let Some(dir) = d.pick_folder() {
                                    add_inputs(files, [dir]);
                                }
                            }
                            if !files.inputs.is_empty()
                                && ui
                                    .button("Clear")
                                    .on_hover_text("Leave every input out")
                                    .clicked()
                            {
                                files.inputs.clear();
                            }
                        });
                    });
                    ui.end_row();

                    form_label(ui, "Output folder", label_w).on_hover_text(format!(
                        "Where the output goes; empty: {}",
                        tool.out_default
                    ));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut files.out_dir)
                                .hint_text(tool.out_default)
                                .desired_width(TEXT_W),
                        );
                        if ui
                            .button("📁")
                            .on_hover_text("Choose the output folder")
                            .clicked()
                        {
                            let mut d = rfd::FileDialog::new().set_title("Output folder");
                            let current = PathBuf::from(files.out_dir.trim());
                            if current.is_dir() {
                                d = d.set_directory(current);
                            }
                            if let Some(dir) = d.pick_folder() {
                                files.out_dir = dir.display().to_string();
                            }
                        }
                        if !files.out_dir.is_empty()
                            && ui
                                .small_button("✖")
                                .on_hover_text(format!("Back to {}", tool.out_default))
                                .clicked()
                        {
                            files.out_dir.clear();
                        }
                    });
                    ui.end_row();

                    form_label(ui, "Options", label_w);
                    ui.horizontal_wrapped(|ui| {
                        for opt in tool.options.iter().filter(|o| !o.takes_text) {
                            let on = files.switches.entry(opt.flag.to_string()).or_default();
                            ui.checkbox(on, opt.label)
                                .on_hover_text(format!("{}\n\n{}", opt.flag, opt.tip));
                        }
                    });
                    ui.end_row();
                    for opt in tool.options.iter().filter(|o| o.takes_text) {
                        form_label(ui, opt.label, label_w)
                            .on_hover_text(format!("{} NAME\n\n{}", opt.flag, opt.tip));
                        let text = files.texts.entry(opt.flag.to_string()).or_default();
                        ui.add(
                            egui::TextEdit::singleline(text)
                                .hint_text("empty: one per file")
                                .desired_width(200.0),
                        );
                        ui.end_row();
                    }
                });
        });
}

/// The settings' heading: where they come from, how many differ from the
/// defaults, and the buttons that load, save and reset them.
fn settings_header(ui: &mut egui::Ui, tab: &Tab) -> Option<Action> {
    let mut action = None;
    let changed = tab.settings.changed();
    let total: usize = tab.settings.sections.iter().map(|s| s.fields.len()).sum();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Settings").strong());
        let from = match &tab.source {
            None => "the built-in defaults".to_string(),
            Some(p) => {
                let name = p.file_name().map_or_else(
                    || p.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                let since = tab.saved.as_ref() != tab.settings.to_table().ok().as_ref();
                format!("{name}{}", if since { ", changed since" } else { "" })
            }
        };
        let r = ui.weak(format!(
            "from {from} · {changed} of {total} changed from the defaults"
        ));
        if let Some(p) = &tab.source {
            r.on_hover_text(p.display().to_string());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(changed > 0, |ui| {
                ui.menu_button("⟲ Defaults", |ui| {
                    if reset_confirm(ui, tab.tool.name, changed) {
                        action = Some(Action::Reset);
                    }
                })
                .response
                .on_hover_text("Put every value back to the default");
            });
            if ui
                .button("💾 Save as…")
                .on_hover_text("Write these settings as a configuration file the tool reads")
                .clicked()
            {
                action = Some(Action::SaveAs);
            }
            if ui
                .button("📂 Load…")
                .on_hover_text("Read a configuration file of the tool over its defaults")
                .clicked()
            {
                action = Some(Action::Load);
            }
        });
    });
    action
}

/// The inside of a menu that asks before every value goes back to its
/// default: there is no undo.
fn reset_confirm(ui: &mut egui::Ui, tool: &str, changed: usize) -> bool {
    ui.label(format!(
        "Put the {changed} changed {} of {tool} back to the defaults?",
        if changed == 1 { "value" } else { "values" }
    ));
    let yes = ui.button("⟲ Back to the defaults").clicked();
    if yes {
        ui.close();
    }
    yes
}

/// `reconstruction` -> `Reconstruction`, `png` -> `PNG`.
fn title(section: &str) -> String {
    match section {
        "png" | "mlp" => section.to_uppercase(),
        _ => {
            let mut c = section.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

fn section_ui(
    ui: &mut egui::Ui,
    tool: &str,
    open: &[&str],
    section: &mut settings::Section,
    label_w: f32,
) {
    let changed = section.fields.iter().filter(|f| !f.is_default()).count();
    let id = ui.make_persistent_id((tool, "section", &section.name));
    let intro = settings::prose(&section.intro);
    egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        open.contains(&section.name.as_str()),
    )
    .show_header(ui, |ui| {
        let r = ui.label(RichText::new(title(&section.name)).strong());
        let tip = if intro.is_empty() {
            format!("[{}]", section.name)
        } else {
            format!("[{}]\n\n{intro}", section.name)
        };
        r.on_hover_text(&tip);
        if !intro.is_empty() {
            // Rust DICOM Station's "?": looks like a button, answers the
            // pointer, has nothing to click.
            ui.add(egui::Button::new("?").small().sense(egui::Sense::hover()))
                .on_hover_text(&tip);
        }
        if changed > 0 {
            let v = ui.visuals().clone();
            ui.label(RichText::new(format!("{changed} changed")).color(changed_color(&v)));
        }
    })
    .body(|ui| {
        egui::Grid::new(id.with("grid"))
            .num_columns(2)
            .spacing([8.0, 3.0])
            .show(ui, |ui| {
                for f in &mut section.fields {
                    field_row(ui, &section.name, f, label_w);
                    ui.end_row();
                }
            });
    });
}

fn field_row(ui: &mut egui::Ui, section: &str, f: &mut Field, label_w: f32) {
    let changed = !f.is_default();
    let v = ui.visuals().clone();
    let name = if changed {
        RichText::new(&f.key).strong().color(changed_color(&v))
    } else {
        RichText::new(&f.key)
    };
    let doc = settings::prose(&f.doc);
    let mut tip = format!("[{section}] {}", f.key);
    if !doc.is_empty() {
        tip.push_str("\n\n");
        tip.push_str(&doc);
    }
    tip.push_str(&format!("\n\nDefault: {}", f.default));
    form_label(ui, name, label_w).on_hover_text(tip);
    ui.horizontal(|ui| {
        value_ui(ui, section, f);
        if changed
            && ui
                .small_button("⟲")
                .on_hover_text(format!("Back to the default: {}", f.default))
                .clicked()
        {
            f.reset();
        }
    });
}

/// How fast a number changes when dragged: about a hundredth of its
/// default per pixel, in steps of a power of ten.
fn speed(default: &toml::Value) -> f64 {
    let v = default.as_float().unwrap_or(0.0).abs();
    if v == 0.0 {
        0.01
    } else {
        10f64.powf(v.log10().floor() - 2.0)
    }
}

fn value_ui(ui: &mut egui::Ui, section: &str, f: &mut Field) {
    let id = egui::Id::new((section, f.key.as_str()));
    let speed = speed(&f.default);
    match &mut f.value {
        Value::Bool(b) => {
            ui.add(egui::Checkbox::without_text(b));
        }
        Value::Int(i) => {
            ui.add(egui::DragValue::new(i).speed(0.25));
        }
        Value::Float(x) => {
            // The value as it is, not rounded to the decimals of the speed:
            // a field that shows 0.01 must not hold 0.0101.
            ui.add(
                egui::DragValue::new(x)
                    .speed(speed)
                    .custom_formatter(|n, _| format!("{n}")),
            );
        }
        Value::Text(s) => {
            ui.add(egui::TextEdit::singleline(s).desired_width(TEXT_W));
        }
        Value::Choice(s, words) => {
            let shown = |w: &str| {
                if w.is_empty() {
                    "(none)".to_string()
                } else {
                    w.to_string()
                }
            };
            egui::ComboBox::from_id_salt(id)
                .selected_text(shown(s))
                .show_ui(ui, |ui| {
                    for w in words.iter() {
                        ui.selectable_value(s, w.to_string(), shown(w));
                    }
                });
        }
        Value::File(s, ext) => {
            ui.add(
                egui::TextEdit::singleline(s)
                    .hint_text("none")
                    .desired_width(TEXT_W),
            );
            if ui.button("📂").on_hover_text("Choose the file").clicked() {
                let mut d = rfd::FileDialog::new().add_filter("Geometry", ext);
                if let Some(dir) = Path::new(s.as_str()).parent().filter(|d| d.is_dir()) {
                    d = d.set_directory(dir);
                }
                if let Some(p) = d.pick_file() {
                    *s = p.display().to_string();
                }
            }
        }
        Value::Toml(t) => {
            let error = settings::parse_value(t).err();
            ui.add(
                egui::TextEdit::singleline(t)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(TEXT_W),
            );
            if let Some(e) = error {
                let v = ui.visuals().clone();
                ui.label(RichText::new("⚠").color(alert_color(&v)))
                    .on_hover_text(e);
            }
        }
    }
}

// -- Colours ----------------------------------------------------------------
// The accents of Rust DICOM Station (app/theme.rs there), darkened in the
// light theme where the pale ones would not read.

fn warn_color(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(240, 190, 60)
    } else {
        Color32::from_rgb(146, 98, 0)
    }
}

fn alert_color(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(240, 120, 60)
    } else {
        Color32::from_rgb(176, 56, 8)
    }
}

fn good_color(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(110, 205, 120)
    } else {
        Color32::from_rgb(20, 118, 40)
    }
}

/// A value that is not the default.
fn changed_color(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(110, 180, 255)
    } else {
        Color32::from_rgb(0, 90, 170)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Relative luminance per WCAG 2.1.
    fn luminance(c: Color32) -> f64 {
        let ch = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    }

    /// The accents are text on the panels of both themes: 4.5 is the WCAG
    /// AA threshold for body text.
    #[test]
    fn the_accent_colours_are_legible_in_both_themes() {
        for v in [egui::Visuals::dark(), egui::Visuals::light()] {
            let bg = luminance(v.panel_fill);
            for c in [
                warn_color(&v),
                alert_color(&v),
                good_color(&v),
                changed_color(&v),
            ] {
                let l = luminance(c);
                let ratio = (l.max(bg) + 0.05) / (l.min(bg) + 0.05);
                assert!(ratio >= 4.5, "{c:?} on {:?}: {ratio:.2}", v.panel_fill);
            }
        }
    }

    #[test]
    fn a_number_is_dragged_in_steps_of_about_a_hundredth_of_its_default() {
        assert_eq!(speed(&toml::Value::Float(660.0)), 1.0);
        assert!((speed(&toml::Value::Float(0.15)) - 0.001).abs() < 1e-12);
        assert_eq!(speed(&toml::Value::Float(0.0)), 0.01);
    }

    #[test]
    fn section_names_read_as_titles() {
        assert_eq!(title("reconstruction"), "Reconstruction");
        assert_eq!(title("png"), "PNG");
        assert_eq!(title("mlp"), "MLP");
    }

    #[test]
    fn an_input_is_added_once() {
        let mut files = Files::default();
        add_inputs(&mut files, [PathBuf::from("a.root"), "b.root".into()]);
        add_inputs(&mut files, [PathBuf::from("a.root")]);
        assert_eq!(files.inputs, [PathBuf::from("a.root"), "b.root".into()]);
    }
}
