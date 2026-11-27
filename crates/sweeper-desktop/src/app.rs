//! The main window: menu bar, toolbar, stats and filter bars, the queue, the info panel and the file list.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontId, Key, KeyboardShortcut, Layout, Modifiers, RichText, Sense, Stroke, Ui, vec2};
use serde::{Deserialize, Serialize};
use sweeper_core::{Engine, EngineSettings, FileSummary, JobPriority, JobState, JobSummary, SchedulerAction, Snapshot, SortKey, VpnState, VpnStatus};
use uuid::Uuid;

use crate::dialogs::{Alert, Dialogs};
use crate::format;
use crate::theme::{self, Palette, group_color};
use crate::widgets::{self, Icon, ShieldMark, StatIcon, circle_button, with_alpha};

const ROW_HEIGHT: f32 = 66.0;
const VIEW_KEY: &str = "view-options";
const APPEARANCE_KEY: &str = "appearance";
const SUPPORT_URL: &str = "https://github.com/ceofraud/NZBsweeper/issues";

/// What a menu item (or its shortcut) asks the app to do.
/// Elsewhere the window's own menu bar runs some of these directly.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Command {
    OpenNzb,
    PauseAll,
    ResumeAll,
    Sort(SortKey),
    ClearFinished,
    CancelAll,
    Remove,
    /// The [`App::toggle_view`] flag: file list, filter bar, stats bar, info panel.
    ToggleView(u8),
    ToolbarMenu,
    Settings,
    Scheduler,
    Groups,
    Support,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewOptions {
    pub file_list: bool,
    pub filter_bar: bool,
    pub stats_bar: bool,
    pub info_panel: bool,
}

impl Default for ViewOptions {
    fn default() -> Self {
        ViewOptions { file_list: true, filter_bar: false, stats_bar: false, info_panel: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueFilter {
    All,
    Paused,
    Downloading,
    Processing,
    Finished,
    Error,
}

impl QueueFilter {
    const ALL: [QueueFilter; 6] =
        [QueueFilter::All, QueueFilter::Paused, QueueFilter::Downloading, QueueFilter::Processing, QueueFilter::Finished, QueueFilter::Error];

    fn label(self) -> &'static str {
        match self {
            QueueFilter::All => "All",
            QueueFilter::Paused => "Paused",
            QueueFilter::Downloading => "Downloading",
            QueueFilter::Processing => "Processing",
            QueueFilter::Finished => "Finished",
            QueueFilter::Error => "Error",
        }
    }

    fn includes(self, job: &JobSummary) -> bool {
        match self {
            QueueFilter::All => true,
            QueueFilter::Paused => job.is_paused,
            QueueFilter::Downloading => job.state.is_download_phase() && !job.is_paused,
            QueueFilter::Processing => job.state.is_processing() && !job.is_paused,
            QueueFilter::Finished => job.state == JobState::Done,
            QueueFilter::Error => job.state.is_failure() || job.state == JobState::PasswordProtected,
        }
    }
}

/// The group (category) the queue shows, picked from the filter bar's color pill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupFilter {
    All,
    NoGroup,
    Named(String),
}

impl GroupFilter {
    fn includes(&self, job: &JobSummary) -> bool {
        match self {
            GroupFilter::All => true,
            GroupFilter::NoGroup => job.category.is_none(),
            GroupFilter::Named(name) => job.category.as_deref() == Some(name.as_str()),
        }
    }
}

/// Something to add: a file from the command line, a drop, the open dialog or another instance.
pub enum Incoming {
    Path(PathBuf),
    Url(String),
    Show,
}

struct DragState {
    job: Uuid,
    from: usize,
}

pub struct App {
    pub engine: Engine,
    snapshot: Arc<Snapshot>,
    view: ViewOptions,
    filter: QueueFilter,
    group: GroupFilter,
    search: String,
    selection: BTreeSet<Uuid>,
    anchor: Option<Uuid>,
    files: Option<(Uuid, u64, Arc<[FileSummary]>)>,
    dialogs: Dialogs,
    drag: Option<DragState>,
    incoming: Receiver<Incoming>,
    opened_preferences: bool,
    last_visible: Vec<Uuid>,
    /// Indices into the snapshot's jobs that the filters and the search let through, in queue order,
    /// and what they were worked out for (see [`App::refresh_visible`]).
    visible: Vec<usize>,
    visible_key: Option<(u64, QueueFilter, GroupFilter, String)>,
    /// Set by the shortcut that opens the toolbar menu (⌘B).
    open_toolbar_menu: bool,
    /// Whether the window has had focus yet (see theme::resend_window_theme).
    #[cfg(windows)]
    focused_once: bool,
    #[cfg(target_os = "macos")]
    native_menu: crate::native_menu::NativeMenu,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, engine: Engine, incoming: Receiver<Incoming>) -> App {
        theme::install(&cc.egui_ctx);
        let appearance = cc.storage.and_then(|s| eframe::get_value(s, APPEARANCE_KEY)).unwrap_or_default();
        theme::set_appearance(&cc.egui_ctx, appearance);
        #[cfg(windows)]
        crate::platform::follow_windows_theme(&cc.egui_ctx);
        #[cfg(target_os = "linux")]
        crate::platform::follow_linux_theme(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        engine.add_listener(move || ctx.request_repaint());
        let view = cc.storage.and_then(|s| eframe::get_value(s, VIEW_KEY)).unwrap_or_default();
        #[cfg(target_os = "macos")]
        crate::native_menu::use_srgb();
        App {
            #[cfg(target_os = "macos")]
            native_menu: crate::native_menu::NativeMenu::install(&cc.egui_ctx),
            snapshot: engine.snapshot(),
            engine,
            view,
            filter: QueueFilter::All,
            group: GroupFilter::All,
            search: String::new(),
            selection: BTreeSet::new(),
            anchor: None,
            files: None,
            dialogs: Dialogs::default(),
            drag: None,
            incoming,
            opened_preferences: false,
            last_visible: Vec::new(),
            visible: Vec::new(),
            visible_key: None,
            open_toolbar_menu: false,
            #[cfg(windows)]
            focused_once: false,
        }
    }

    /// Works out which downloads the queue lists, only when the snapshot, a filter or the search changed:
    /// several parts of every frame ask, and a long queue made that a lot of lower-casing.
    fn refresh_visible(&mut self) {
        let key = (self.snapshot.version, self.filter, self.group.clone(), self.search.clone());
        if self.visible_key.as_ref() == Some(&key) {
            return;
        }
        let search = self.search.to_lowercase();
        self.visible = (self.snapshot.jobs.iter().enumerate())
            .filter(|(_, j)| self.filter.includes(j) && self.group.includes(j) && (search.is_empty() || j.title.to_lowercase().contains(&search)))
            .map(|(i, _)| i)
            .collect();
        self.visible_key = Some(key);
    }

    /// The ids of the downloads the queue lists, in queue order.
    fn visible_ids(&mut self) -> Vec<Uuid> {
        self.refresh_visible();
        self.visible.iter().map(|&i| self.snapshot.jobs[i].id).collect()
    }

    /// The download the info panel and file list show: the topmost selected one, also when several are.
    fn selected_job(&mut self) -> Option<JobSummary> {
        self.refresh_visible();
        self.visible.iter().map(|&i| &self.snapshot.jobs[i]).find(|j| self.selection.contains(&j.id)).cloned()
    }

    /// As in the macOS app, the queue always has a download selected while it lists any: the selection
    /// keeps only listed downloads, and when nothing is left the first one is selected. Clicking empty
    /// space below the downloads or ⌘-clicking the selection still clears it until the list changes.
    fn reconcile_selection(&mut self) {
        let visible = self.visible_ids();
        if visible == self.last_visible {
            return;
        }
        self.selection.retain(|id| visible.contains(id));
        if self.selection.is_empty()
            && let Some(first) = visible.first() {
                self.selection.insert(*first);
                self.anchor = Some(*first);
            }
        self.last_visible = visible;
    }

    fn job_files(&mut self, job: Uuid) -> Arc<[FileSummary]> {
        let version = self.snapshot.version;
        match &self.files {
            Some((id, v, files)) if *id == job && *v == version => files.clone(),
            _ => {
                let files: Arc<[FileSummary]> = self.engine.job_files(job).into();
                self.files = Some((job, version, files.clone()));
                files
            }
        }
    }

    pub fn add_paths(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if let Err(e) = self.engine.add_nzb_file(&path, Default::default()) {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.dialogs.alerts.push(Alert { title: format!("Could not add {name}"), message: e.to_string() });
            }
        }
    }

    fn open_nzb_dialog(&mut self) {
        if let Some(paths) = crate::platform::file_dialog().add_filter("NZB files", &["nzb", "NZB"]).set_title("Open NZB File").pick_files() {
            self.add_paths(paths);
        }
    }

    fn remove_selected(&mut self) {
        for id in self.selection.clone() {
            self.engine.remove(id, false);
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        while let Ok(item) = self.incoming.try_recv() {
            match item {
                Incoming::Path(path) => self.add_paths(vec![path]),
                Incoming::Url(url) => self.engine.core().spawn_add_nzb_url(url, Default::default()),
                Incoming::Show => ctx.send_viewport_cmd(egui::ViewportCommand::Focus),
            }
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nzb"))).collect()
        });
        if !dropped.is_empty() {
            self.add_paths(dropped);
        }
        if self.dialogs.any_open() {
            return;
        }
        let shortcut = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        let cmd = Modifiers::COMMAND;
        // The menus' shortcuts; on macOS the menu bar's key equivalents take them.
        if !cfg!(target_os = "macos") {
            let keys = [
                (Key::O, Command::OpenNzb),
                (Key::Comma, Command::Settings),
                (Key::P, Command::PauseAll),
                (Key::R, Command::ResumeAll),
                (Key::E, Command::ClearFinished),
                (Key::K, Command::CancelAll),
                (Key::Y, Command::Scheduler),
                (Key::G, Command::Groups),
                (Key::B, Command::ToolbarMenu),
                (Key::D, Command::ToggleView(0)),
                (Key::I, Command::ToggleView(1)),
                (Key::S, Command::ToggleView(2)),
                (Key::J, Command::ToggleView(3)),
            ];
            for (key, command) in keys {
                if shortcut(cmd, key) {
                    self.run(command, ctx);
                }
            }
        }
        let typing = ctx.memory(|m| m.focused().is_some());
        if !typing {
            // ⌫ removes the selection, ⌘⌫ clears the finished downloads.
            if shortcut(cmd, Key::Backspace) {
                self.engine.clear_finished();
            }
            if shortcut(Modifiers::NONE, Key::Backspace) || shortcut(Modifiers::NONE, Key::Delete) {
                self.remove_selected();
            }
            let up = shortcut(Modifiers::NONE, Key::ArrowUp);
            let down = shortcut(Modifiers::NONE, Key::ArrowDown);
            if up || down {
                let visible = self.visible_ids();
                let current = visible.iter().position(|id| self.selection.contains(id));
                let next = match current {
                    Some(i) if up => i.saturating_sub(1),
                    Some(i) => (i + 1).min(visible.len().saturating_sub(1)),
                    None => 0,
                };
                if let Some(id) = visible.get(next) {
                    self.selection = [*id].into();
                    self.anchor = Some(*id);
                }
            }
        }
    }

    /// A menu item or its shortcut.
    fn run(&mut self, command: Command, ctx: &egui::Context) {
        match command {
            Command::OpenNzb => self.open_nzb_dialog(),
            Command::PauseAll => self.engine.pause_all(),
            Command::ResumeAll => self.engine.resume_all(),
            Command::Sort(key) => self.engine.sort_queue(key),
            Command::ClearFinished => self.engine.clear_finished(),
            Command::CancelAll => {
                if self.snapshot.jobs.iter().any(|j| !j.state.is_finished()) {
                    self.dialogs.confirm_cancel_all = true;
                }
            }
            Command::Remove => self.remove_selected(),
            Command::ToggleView(flag) => self.toggle_view(flag),
            Command::ToolbarMenu => self.open_toolbar_menu = true,
            Command::Settings => self.dialogs.open_preferences(&self.engine),
            Command::Scheduler => self.dialogs.open_scheduler(&self.engine),
            Command::Groups => self.dialogs.open_groups(&self.engine),
            Command::Support => ctx.open_url(egui::OpenUrl::new_tab(SUPPORT_URL)),
        }
    }

    fn toggle_view(&mut self, flag: u8) {
        match flag {
            0 => self.view.file_list = !self.view.file_list,
            1 => {
                self.view.filter_bar = !self.view.filter_bar;
                // A hidden bar must not keep filtering the queue invisibly.
                if !self.view.filter_bar {
                    self.filter = QueueFilter::All;
                    self.group = GroupFilter::All;
                    self.search.clear();
                }
            }
            2 => self.view.stats_bar = !self.view.stats_bar,
            _ => self.view.info_panel = !self.view.info_panel,
        }
    }

    // MARK: - Menu bar and toolbar

    /// The menu bar of Linux and Windows. It also holds the toolbar's actions on its right side, so the window
    /// has one row above the filter bar instead of two.
    fn menu_bar(&mut self, ui: &mut Ui, p: &Palette) {
        let snapshot = self.snapshot.clone();
        let jobs = &snapshot.jobs;
        {
            // In the light theme a light gradient over a gray hairline, as the macOS title bar.
            let full = ui.max_rect().expand2(vec2(10.0, 2.0));
            if !ui.visuals().dark_mode {
                widgets::vertical_gradient(ui.painter(), full, MENU_BAR_LIGHT, Color32::from_gray(0xE6));
                // With the filter bar showing, the line goes below it instead.
                if !self.view.filter_bar {
                    ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0, Color32::from_gray(0xB3)));
                }
            }
        }
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Transfers", |ui| {
                if ui.add(menu_item(ui, "🗁", "Open NZB File…").shortcut_text(shortcut_text("O"))).clicked() {
                    ui.close();
                    self.open_nzb_dialog();
                }
                ui.separator();
                if ui.add(menu_item(ui, "⏸", "Pause All").shortcut_text(shortcut_text("P"))).clicked() {
                    self.engine.pause_all();
                    ui.close();
                }
                if ui.add(menu_item(ui, "⟳", "Resume All Paused").shortcut_text(shortcut_text("R"))).clicked() {
                    self.engine.resume_all();
                    ui.close();
                }
                ui.separator();
                let sort = (menu_icon(ui, "⬍"), "Sort Queue");
                ui.menu_button(sort, |ui| {
                    for (label, key) in [("Age", SortKey::Age), ("Size", SortKey::Size), ("Name", SortKey::Name), ("Remaining", SortKey::Remaining)] {
                        if ui.button(label).clicked() {
                            self.engine.sort_queue(key);
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if ui.add(menu_item(ui, "🗑", "Clear Finished").shortcut_text(shortcut_text("E"))).clicked() {
                    self.engine.clear_finished();
                    ui.close();
                }
                if ui.add_enabled(jobs.iter().any(|j| !j.state.is_finished()), menu_item(ui, "✖", "Cancel All…").shortcut_text(shortcut_text("K"))).clicked() {
                    self.dialogs.confirm_cancel_all = true;
                    ui.close();
                }
                ui.separator();
                if ui.add(menu_item(ui, "🚪", "Quit")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                let backspace = if cfg!(target_os = "macos") { "⌫" } else { "Backspace" };
                if ui.add_enabled(!self.selection.is_empty(), menu_item(ui, "🗙", "Remove").shortcut_text(backspace)).clicked() {
                    self.remove_selected();
                    ui.close();
                }
                // It only clears the list (files stay), as the same item under Transfers says.
                if ui.add(menu_item(ui, "🗑", "Clear Finished").shortcut_text(shortcut_text("⌫"))).clicked() {
                    self.engine.clear_finished();
                    ui.close();
                }
            });
            ui.menu_button("View", |ui| {
                let view = self.view;
                for (icon, label, flag, on, key) in [
                    ("📄", "File List", 0u8, view.file_list, "D"),
                    ("🔍", "Filter Bar", 1, view.filter_bar, "I"),
                    ("📊", "Stats Bar", 2, view.stats_bar, "S"),
                    ("ℹ", "Info Panel", 3, view.info_panel, "J"),
                ] {
                    // A check mark in its own column before the icon, so the icons line up with the rest.
                    let atoms = (menu_icon(ui, if on { "✔" } else { "" }), menu_icon(ui, icon), label);
                    if ui.add(egui::Button::new(atoms).shortcut_text(shortcut_text(key))).clicked() {
                        self.toggle_view(flag);
                        ui.close();
                    }
                }
                ui.separator();
                if ui.add(egui::Button::new((menu_icon(ui, ""), menu_icon(ui, "☰"), "Toolbar Menu")).shortcut_text(shortcut_text("B"))).clicked() {
                    self.open_toolbar_menu = true;
                    ui.close();
                }
            });
            ui.menu_button("Window", |ui| {
                if ui.add(menu_item(ui, "⚙", "Settings…").shortcut_text(shortcut_text(","))).clicked() {
                    self.dialogs.open_preferences(&self.engine);
                    ui.close();
                }
                if ui.add(menu_item(ui, "🕐", "Scheduler…").shortcut_text(shortcut_text("Y"))).clicked() {
                    self.dialogs.open_scheduler(&self.engine);
                    ui.close();
                }
                if ui.add(menu_item(ui, "🏷", "Groups…").shortcut_text(shortcut_text("G"))).clicked() {
                    self.dialogs.open_groups(&self.engine);
                    ui.close();
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.add(menu_item(ui, "ℹ", "About NZBsweeper")).clicked() {
                    self.dialogs.about = true;
                    ui.close();
                }
            });
            // Right of Help, where it is seen at a glance.
            self.vpn_item(ui, p);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.command_strip(ui, p));
        });
    }

    /// The right side of the menu bar: a blue Add pill and, at the window edge, the toolbar's ☰ menu
    /// (pause, resume, cancel or clear all downloads, the scheduler and the speed limit).
    fn command_strip(&mut self, ui: &mut Ui, p: &Palette) {
        let settings = self.engine.settings();
        let dark = ui.visuals().dark_mode;
        ui.spacing_mut().item_spacing.x = 2.0;

        // The toolbar's menu, right of the Add pill at the window edge. View ▸ Toolbar Menu (Ctrl+B) opens it.
        let symbol = if dark { p.secondary } else { Color32::from_gray(0x55) };
        let menu = egui::Button::new(RichText::new("☰").size(14.0).color(symbol)).corner_radius(10).min_size(vec2(26.0, 20.0)).frame_when_inactive(false);
        let response = ui.add(menu);
        if std::mem::take(&mut self.open_toolbar_menu) {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
        }
        let response = response.on_hover_text("Other Actions: pause, resume or cancel all downloads, scheduler and speed limit");
        // Centered under the button it would be cut off at the window edge, so it lines up with its right side.
        let menu_fill = if dark { p.bar } else { Color32::from_gray(0xF6) };
        let frame = egui::Frame::menu(ui.style()).fill(menu_fill).corner_radius(10).inner_margin(egui::Margin::symmetric(6, 6));
        egui::Popup::menu(&response).align(egui::RectAlign::BOTTOM_END).frame(frame).show(|ui| self.other_actions(ui, &settings, p));

        // Room between the pill and the menu button.
        ui.add_space(crate::widgets::BUTTON_GAP - ui.spacing().item_spacing.x);
        let add = egui::Button::new(RichText::new("+  Add NZB").font(theme::bold(12.0)).color(Color32::WHITE))
            .fill(p.accent)
            .stroke(Stroke::NONE)
            .corner_radius(10)
            .min_size(vec2(0.0, 20.0));
        // Room inside the pill between its round ends and the text.
        let added = ui.scope(|ui| {
            ui.spacing_mut().button_padding.x = 8.0;
            ui.add(add)
        });
        if added.inner.on_hover_text(format!("Add NZB ({})", shortcut_text("O"))).clicked() {
            self.open_nzb_dialog();
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, p: &Palette) {
        let settings = self.engine.settings();
        // The empty toolbar moves the window, since on macOS it is the title bar.
        let background = ui.interact(ui.max_rect(), ui.scope_id().with("toolbar-drag"), Sense::click_and_drag());
        if background.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if background.double_clicked() {
            let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        let focused = ui.ctx().input(|i| i.focused);
        {
            // The title bar: a light gradient over a gray hairline, paler when the window is inactive.
            // Only macOS has the toolbar; elsewhere its actions are in the menu bar (App::command_strip).
            let inner = ui.max_rect();
            let top_margin = if cfg!(target_os = "macos") { 5.0 } else { 6.0 };
            let full = egui::Rect::from_min_max(inner.min - vec2(8.0, top_margin), inner.max + vec2(8.0, 6.0));
            let (top, bottom, line) = if ui.visuals().dark_mode {
                (p.bar, p.bar, p.separator)
            } else if focused {
                (Color32::from_gray(0xFE), Color32::from_gray(0xE3), Color32::from_gray(0xB3))
            } else {
                (Color32::from_gray(0xF4), Color32::from_gray(0xE2), Color32::from_gray(0xB3))
            };
            widgets::vertical_gradient(ui.painter(), full, top, bottom);
            // With the filter bar showing, the line goes below it instead.
            if !self.view.filter_bar {
                ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0, line));
            }
        }
        ui.horizontal(|ui| {
            ui.set_height(26.0);
            if cfg!(target_os = "macos") {
                ui.add_space(70.0); // the window buttons
            }
            // Rounded buttons barely set off from the bar, with dark gray symbols.
            let symbol = if ui.visuals().dark_mode { p.text } else { Color32::from_gray(0x55) };
            let face = if ui.visuals().dark_mode { Color32::from_white_alpha(12) } else { Color32::from_white_alpha(70) };
            let border = if ui.visuals().dark_mode { Color32::from_white_alpha(30) } else { Color32::from_black_alpha(22) };
            let tool = |text: &str| {
                egui::Button::new(RichText::new(text).font(theme::bold(17.0)).color(symbol))
                    .min_size(vec2(33.0, 20.0))
                    .fill(face)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(6)
            };
            if cfg!(target_os = "macos") {
                // The window's title, which the title bar it replaces would show. Elsewhere the window has its own.
                let rect = ui.max_rect();
                let title_color = if focused { p.text } else { p.secondary };
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "NZBsweeper", FontId::proportional(13.0), title_color);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let response = ui.add(tool("☰"));
                if std::mem::take(&mut self.open_toolbar_menu) {
                    egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
                }
                let response = response.on_hover_text("Other Actions: pause, resume or cancel all downloads, scheduler and speed limit");
                // The menu: light, with large rounded corners. Centered under the button it would be cut off at
                // the window edge, so it lines up with the button's right side.
                let menu_fill = if ui.visuals().dark_mode { p.bar } else { Color32::from_gray(0xF6) };
                let frame = egui::Frame::menu(ui.style()).fill(menu_fill).corner_radius(10).inner_margin(egui::Margin::symmetric(6, 6));
                egui::Popup::menu(&response).align(egui::RectAlign::BOTTOM_END).frame(frame).show(|ui| self.other_actions(ui, &settings, p));
                // Add, left of the menu, as the Add pill sits in the menu bar of Linux and Windows.
                ui.add_space(crate::widgets::BUTTON_GAP);
                if ui.add(tool("+")).on_hover_text("Add NZB").clicked() {
                    self.open_nzb_dialog();
                }
                ui.add_space(crate::widgets::BUTTON_GAP);
                self.vpn_item(ui, p);
            });
        });
    }

    /// "● VPN" right of the menu bar's Help (on macOS, whose menu bar is the system's, in the toolbar)
    /// while the VPN check or the kill switch is on: a green dot through a VPN, red when not or while
    /// downloads wait for it, gray during the first check. A click opens the VPN settings.
    fn vpn_item(&mut self, ui: &mut Ui, p: &Palette) {
        let vpn = self.snapshot.vpn.clone();
        if vpn.state == VpnState::Off {
            return;
        }
        let color = match vpn.state {
            VpnState::Protected => p.green,
            VpnState::Checking => p.secondary,
            _ => p.red,
        };
        // "VPN" in the menu titles' text style (font and size), so it reads like Help next to it.
        let button = egui::Button::new((RichText::new("●").size(11.0).color(color), RichText::new("VPN")))
            .frame_when_inactive(false)
            .corner_radius(10)
            .min_size(vec2(0.0, 20.0));
        if ui.add(button).on_hover_text(vpn_details(&vpn)).clicked() {
            self.dialogs.open_preferences_at(&self.engine, crate::prefs::Pane::Vpn);
        }
    }

    /// The banner above the queue while the kill switch holds downloads back (see [`kill_switch_holds`]).
    fn kill_switch_banner(&mut self, ui: &mut Ui, p: &Palette) {
        let summary = self.snapshot.vpn.summary.clone();
        ui.horizontal(|ui| {
            widgets::shield_icon(ui, ShieldMark::Cross, p.red);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("Kill switch is on and the VPN is off").font(theme::bold(13.0)).color(p.text));
                ui.label(RichText::new("No download starts until the VPN is connected again; then they continue on their own.").small().color(p.secondary));
            })
            .response
            .on_hover_text(&summary);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("VPN Settings…").clicked() {
                    self.dialogs.open_preferences_at(&self.engine, crate::prefs::Pane::Vpn);
                }
            });
        });
    }

    /// Pause, resume, cancel or clear all downloads, the scheduler and the speed limit: the toolbar's menu.
    fn other_actions(&mut self, ui: &mut Ui, settings: &EngineSettings, p: &Palette) {
        ui.set_min_width(130.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.spacing_mut().button_padding.y = 3.0;
        let jobs = &self.snapshot.jobs;
        if ui.add_enabled(jobs.iter().any(|j| !j.is_paused && !j.state.is_finished()), egui::Button::new("⏸  Pause All")).clicked() {
            self.engine.pause_all();
            ui.close();
        }
        if ui.add_enabled(jobs.iter().any(|j| j.is_paused), egui::Button::new("⟳  Resume All")).clicked() {
            self.engine.resume_all();
            ui.close();
        }
        if ui.add_enabled(jobs.iter().any(|j| !j.state.is_finished()), egui::Button::new("✖  Cancel All")).clicked() {
            self.dialogs.confirm_cancel_all = true;
            ui.close();
        }
        // Takes the finished downloads off the list; their files stay.
        let any_finished = jobs.iter().any(|j| j.state.is_finished());
        if ui.add_enabled(any_finished, egui::Button::new("🗑  Clear download list")).on_hover_text("Remove finished downloads from the list").clicked() {
            self.engine.clear_finished();
            ui.close();
        }
        ui.separator();
        let command_held = ui.input(|i| i.modifiers.command);
        let scheduler = if settings.scheduler.enabled { "🕐  Scheduler (On)" } else { "🕐  Scheduler" };
        if ui.button(scheduler).clicked() {
            if command_held {
                self.engine.update_settings(|s| s.scheduler.enabled = !s.scheduler.enabled);
            } else {
                self.dialogs.open_scheduler(&self.engine);
            }
            ui.close();
        }
        let limit = if settings.speed_limit_enabled { "🐢  Speed Limit (On)" } else { "🐢  Speed Limit" };
        if ui.button(limit).clicked() {
            if command_held {
                self.engine.update_settings(|s| s.speed_limit_enabled = !s.speed_limit_enabled);
            } else {
                self.dialogs.open_speed_limit(&self.engine);
            }
            ui.close();
        }
        let hint = format!("{}-click to toggle", if cfg!(target_os = "macos") { "CMD" } else { "Ctrl" });
        ui.vertical_centered(|ui| ui.label(RichText::new(hint).small().color(p.secondary)));
    }

    // MARK: - Stats and filter bars

    fn stats_bar(&mut self, ui: &mut Ui, settings: &EngineSettings, p: &Palette) {
        let s = self.snapshot.clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            // The stats start a little in from the edge.
            ui.add_space(19.0);
            let stat = |ui: &mut Ui, icon: StatIcon, value: String, help: String, width: f32| {
                ui.allocate_ui_with_layout(vec2(width, 18.0), Layout::left_to_right(Align::Center), |ui| {
                    // Fixed slots, the stats about 100 points apart.
                    ui.set_min_width(width);
                    widgets::stat_icon(ui, icon, p.text);
                    ui.add_space(2.0);
                    ui.label(RichText::new(value).color(with_alpha(p.text, 0.87)));
                })
                .response
                .on_hover_text(help);
            };
            let eta = if s.speed > 0 && s.remaining_bytes > 0 { format::duration(s.remaining_bytes as f64 / s.speed as f64) } else { "-".into() };
            stat(ui, StatIcon::Clock, eta, "Download Time Remaining".into(), 100.0);
            let limit = settings.effective_speed_limit();
            let speed = if s.speed > 0 { format::speed(s.speed) } else { "-".into() };
            let speed = if limit.is_some() { format!("{speed}  🐢") } else { speed };
            let help = limit.map_or("Download speed".into(), |l| format!("Download speed, limited to {}", format::speed(l)));
            stat(ui, StatIcon::Download, speed, help, 100.0);
            let remaining = if s.remaining_bytes > 0 { format::bytes(s.remaining_bytes) } else { "-".into() };
            stat(ui, StatIcon::Remaining, remaining, "Remaining Queue Size".into(), 100.0);
            let month = if s.transferred_this_month > 0 { format::bytes(s.transferred_this_month) } else { "-".into() };
            stat(ui, StatIcon::Calendar, month, format!("Transferred this month: {}", format::bytes(s.transferred_this_month)), 110.0);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let usable: Vec<_> = settings.servers.iter().filter(|s| s.is_usable()).collect();
                if !usable.is_empty() {
                    let all_tls = usable.iter().all(|s| s.use_tls);
                    ui.label(if all_tls { "🔒" } else { "🔓" })
                        .on_hover_text(if all_tls { "All connections use SSL" } else { "Some connections are not encrypted" });
                }
                if s.vpn.state != VpnState::Off {
                    let (mark, color) = match s.vpn.state {
                        VpnState::Protected => (ShieldMark::Check, p.green),
                        VpnState::Exposed => (ShieldMark::Exclamation, p.orange),
                        VpnState::Blocked => (ShieldMark::Cross, p.red),
                        _ => (ShieldMark::Empty, p.secondary),
                    };
                    widgets::shield_icon(ui, mark, color).on_hover_text(vpn_details(&s.vpn));
                }
                let server_error = settings.servers.iter().find_map(|sv| s.server_status.get(&sv.id).and_then(|st| st.last_error.clone()));
                let color = if server_error.is_some() { p.orange } else { p.text };
                ui.label(RichText::new(format!("🔌 {}/{}", s.active_connections, s.total_connections)).color(color))
                    .on_hover_text(connection_details(settings, &s));
                ui.add_space(8.0);
                self.notice(ui, settings, p);
            });
        });
    }

    /// Engine errors, a scheduler window, or missing post-processing tools take the free space in the middle.
    fn notice(&mut self, ui: &mut Ui, settings: &EngineSettings, p: &Palette) {
        let s = &self.snapshot;
        if let Some(error) = &s.last_error {
            if ui.add(egui::Button::new("✖").frame(false)).on_hover_text("Dismiss").clicked() {
                self.engine.clear_error();
            }
            ui.add(egui::Label::new(RichText::new(format!("⚠ {error}")).color(p.orange)).truncate()).on_hover_text(error);
        } else if settings.scheduler_pauses_downloads() {
            ui.label(RichText::new("🕐 Paused by scheduler").color(p.orange));
        } else if s.vpn.state == VpnState::Blocked {
            ui.add(egui::Label::new(RichText::new("⚠ Kill switch: waiting for the VPN").color(p.orange)).truncate()).on_hover_text(&s.vpn.summary);
        } else if settings.scheduler.enabled && settings.scheduler.action == SchedulerAction::SpeedLimit && settings.scheduler.is_active_now() {
            ui.label(RichText::new("🕐 Limited by scheduler").color(p.secondary));
        } else if !s.tools.missing().is_empty() {
            ui.add(egui::Label::new(RichText::new(format!("⚠ Missing {}", s.tools.missing().join(", "))).color(p.orange)).truncate())
                .on_hover_text(format!("Post-processing needs these tools: {}", sweeper_core::ExternalTools::install_hint()));
        }
    }

    fn filter_bar(&mut self, ui: &mut Ui, settings: &EngineSettings, p: &Palette) {
        let snapshot = self.snapshot.clone();
        let (jobs, categories) = (&snapshot.jobs, &snapshot.categories);
        // A group that emptied out would leave the queue looking empty.
        if let GroupFilter::Named(name) = &self.group
            && !categories.contains(name) {
                self.group = GroupFilter::All;
            }
        ui.horizontal(|ui| {
            // The tabs: small text, wide highlight, close together.
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding.x = 8.0;
            self.group_menu(ui, settings, categories, p);
            // A short vertical line sets the group choice apart from the state tabs.
            ui.add_space(6.0);
            let (line, _) = ui.allocate_exact_size(vec2(1.0, 14.0), Sense::hover());
            ui.painter().vline(line.center().x, line.y_range(), Stroke::new(1.0, with_alpha(p.text, 0.25)));
            ui.add_space(6.0);
            for f in QueueFilter::ALL {
                let count = jobs.iter().filter(|j| f.includes(j)).count();
                // Error only shows up when something failed.
                if f == QueueFilter::Error && count == 0 && self.filter != QueueFilter::Error {
                    continue;
                }
                let text = if count > 0 { format!("{} ({count})", f.label()) } else { f.label().to_string() };
                let selected = self.filter == f;
                let text = RichText::new(text).size(10.2).color(if selected { p.text } else { with_alpha(p.text, 0.52) });
                let fill = if selected { with_alpha(p.text, 0.15) } else { Color32::TRANSPARENT };
                let button = egui::Button::new(text).fill(fill).stroke(Stroke::NONE);
                if ui.add(button).clicked() {
                    self.filter = f;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let width = ui.available_width().clamp(80.0, 130.0);
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("🔍 Name").desired_width(width));
            });
        });
    }

    fn group_menu(&mut self, ui: &mut Ui, settings: &EngineSettings, categories: &[String], p: &Palette) {
        let pill_color = match &self.group {
            GroupFilter::All => Color32::from_gray(0xF0),
            GroupFilter::NoGroup => group_color(None, settings, p),
            GroupFilter::Named(name) => group_color(Some(name), settings, p),
        };
        let name = match &self.group {
            GroupFilter::All => "All".to_string(),
            GroupFilter::NoGroup => "No group".to_string(),
            GroupFilter::Named(n) => n.clone(),
        };
        // The chosen group's name ("All" without one) follows the symbol, in the tabs' text.
        let label = ui.painter().layout_no_wrap(name.clone(), FontId::proportional(10.2), p.text);
        let label_width = label.size().x + 4.0;
        let (rect, response) = ui.allocate_exact_size(vec2(34.0 + label_width, 18.0), Sense::click());
        let pill = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 6.0), vec2(19.0, 12.0));
        widgets::pill(ui.painter(), pill, pill_color);
        ui.painter().text(egui::pos2(pill.right() + 7.0, rect.center().y), Align2::CENTER_CENTER, "⬍", FontId::proportional(10.0), p.secondary);
        let pos = egui::pos2(rect.left() + 32.0, rect.center().y - label.size().y / 2.0);
        ui.painter().galley(pos, label, p.text);
        let response = response.on_hover_text(format!("Show one group ({name})"));
        egui::Popup::menu(&response).show(|ui| {
            ui.set_min_width(180.0);
            let mut item = |ui: &mut Ui, label: &str, color: Color32, value: GroupFilter| {
                ui.horizontal(|ui| {
                    widgets::pill_widget(ui, color, vec2(22.0, 12.0));
                    if ui.selectable_label(self.group == value, label).clicked() {
                        self.group = value;
                        ui.close();
                    }
                });
            };
            item(ui, "All", Color32::WHITE, GroupFilter::All);
            for c in categories {
                item(ui, c, group_color(Some(c), settings, p), GroupFilter::Named(c.clone()));
            }
            item(ui, "No group", group_color(None, settings, p), GroupFilter::NoGroup);
            ui.separator();
            if ui.button("Configure…").clicked() {
                self.dialogs.open_groups(&self.engine);
                ui.close();
            }
        });
    }

    // MARK: - Queue

    fn queue(&mut self, ui: &mut Ui, settings: &EngineSettings, p: &Palette) {
        self.refresh_visible();
        let snapshot = self.snapshot.clone();
        let visible: Vec<&JobSummary> = self.visible.iter().map(|&i| &snapshot.jobs[i]).collect();
        let reorderable = self.filter == QueueFilter::All && self.group == GroupFilter::All && self.search.is_empty();
        let mut row_rects: Vec<(usize, egui::Rect)> = Vec::new();
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_HEIGHT, visible.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for index in range.clone() {
                let rect = self.job_row(ui, visible[index], index, settings, p);
                row_rects.push((index, rect));
            }
            // The queue looks the same with or without downloads: empty space keeps its striped rows.
            let clip = ui.clip_rect();
            let mut top = row_rects.last().map_or(ui.max_rect().top(), |(_, r)| r.bottom());
            let mut i = range.end;
            if range.end >= visible.len() {
                // A click on the empty space below the downloads clears the selection, as in the macOS app.
                if top < clip.bottom() {
                    let empty = egui::Rect::from_min_max(egui::pos2(clip.left(), top), clip.right_bottom());
                    if ui.interact(empty, ui.scope_id().with("queue-empty-space"), Sense::click()).clicked() {
                        self.selection.clear();
                        self.anchor = None;
                    }
                }
                while top < clip.bottom() {
                    let r = egui::Rect::from_min_max(egui::pos2(clip.left(), top), egui::pos2(clip.right(), top + ROW_HEIGHT));
                    ui.painter().rect_filled(r, CornerRadius::ZERO, if i % 2 == 0 { p.row } else { p.row_alt });
                    top += ROW_HEIGHT;
                    i += 1;
                }
            }
        });

        // Reordering by drag: a line marks where the download lands.
        let Some(drag) = &self.drag else { return };
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let target = pointer.and_then(|pos| {
            row_rects.iter().find(|(_, r)| pos.y < r.center().y).map(|(i, _)| *i).or_else(|| row_rects.last().map(|(i, _)| i + 1))
        });
        if let (Some(target), true) = (target, reorderable) {
            let y = row_rects
                .iter()
                .find(|(i, _)| *i == target)
                .map(|(_, r)| r.top())
                .or_else(|| row_rects.last().map(|(_, r)| r.bottom()));
            if let Some(y) = y {
                let x = ui.max_rect().x_range();
                ui.painter().hline(x, y, Stroke::new(2.0, p.accent));
            }
        }
        if ui.input(|i| i.pointer.any_released()) {
            if let (Some(target), true) = (target, reorderable) {
                let to = if target > drag.from { target - 1 } else { target };
                if to != drag.from {
                    // Visible order equals queue order here (no filter), so the index carries over.
                    self.engine.move_job(drag.job, to);
                }
            }
            self.drag = None;
        }
    }

    /// One queue entry: the state and cancel buttons on the left with the
    /// priority mark under them, then group dot and title, a striped progress bar, and the status
    /// with remaining time, size and percentage underneath.
    fn job_row(&mut self, ui: &mut Ui, job: &JobSummary, index: usize, settings: &EngineSettings, p: &Palette) -> egui::Rect {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click_and_drag());
        let selected = self.selection.contains(&job.id);
        if selected {
            widgets::vertical_gradient(ui.painter(), rect, p.selection_top, p.selection);
        } else {
            ui.painter().rect_filled(rect, CornerRadius::ZERO, if index.is_multiple_of(2) { p.row } else { p.row_alt });
        }
        let text = if selected { p.selection_text } else { p.text };
        let secondary = if selected { p.selection_detail } else { p.secondary };

        if response.clicked() || response.secondary_clicked() && !selected {
            self.select(job.id, ui.input(|i| i.modifiers));
        }
        if response.drag_started() {
            self.drag = Some(DragState { job: job.id, from: index });
        }
        response.context_menu(|ui| self.job_context_menu(ui, job));

        let at = |x: f32, y: f32, w: f32, h: f32| egui::Rect::from_min_size(rect.min + vec2(x, y), vec2(w, h));
        let right = rect.width() - 12.0;
        let place = |ui: &mut Ui, r: egui::Rect, align: Align, add: &mut dyn FnMut(&mut Ui)| {
            let layout = if align == Align::Max { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
            // A child, not a scope: the row already took its space, nothing here may move the cursor.
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(layout));
            child.spacing_mut().item_spacing.x = 4.0;
            add(&mut child);
            child.min_rect()
        };

        // Left: the state button and cancel (show files and remove once done), the priority while it waits.
        // 5 points apart, with the title, bar and status 5 points further right to make room.
        place(ui, at(7.0, 25.0, 41.0, 18.0), Align::Min, &mut |ui| {
            ui.spacing_mut().item_spacing.x = crate::widgets::BUTTON_GAP;
            self.state_button(ui, job, p);
            self.cancel_button(ui, job, p);
        });
        if job.state.is_download_phase() {
            let mark = at(7.0, 48.0, 20.0, 10.0);
            widgets::priority_mark(ui.painter(), mark, job.priority, p);
            ui.interact(mark, ui.scope_id().with(("priority", job.id)), Sense::hover()).on_hover_text(format!("{} priority", job.priority.label()));
        }

        // Title row: group dot, the lock of a password-protected download, the name.
        let password = job.state == JobState::PasswordProtected;
        place(ui, at(54.0, 2.0, right - 54.0, 25.0), Align::Min, &mut |ui| {
            widgets::group_dot(ui, group_color(job.category.as_deref(), settings, p)).on_hover_text(job.category.as_deref().unwrap_or("No group"));
            if password {
                let (r, lock) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::click());
                widgets::paint_icon(ui.painter(), r, Icon::Lock, text);
                if lock.on_hover_text("Enter archive password").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.dialogs.password = Some((job.id, job.title.clone(), String::new()));
                }
            }
            // Cut in the middle, so the release group at the end stays visible.
            let title = widgets::elide_middle(ui, &job.title, FontId::proportional(13.0), ui.available_width());
            ui.add(egui::Label::new(RichText::new(title).size(13.0).color(text)).truncate())
                .on_hover_text(format!("{} ({} priority)", job.title, job.priority.label()));
        });

        let (color, track) = bar_colors(job, p);
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(at(55.0, 28.0, right - 55.0, 13.0)));
        widgets::striped_progress_bar(&mut bar, job.progress, color, track, p);

        // Bottom row: status on the left, remaining time and size with the percentage on the right.
        let percent = format!("{}%", (job.progress * 100.0).min(100.0) as i64);
        let percent = place(ui, at(right - 40.0, 44.0, 40.0, 15.0), Align::Max, &mut |ui| {
            ui.label(RichText::new(&percent).size(10.0).color(if selected { p.selection_percent } else { secondary }));
        });
        let detail_right = percent.left() - rect.left() - 4.0;
        let detail = place(ui, at(right - 260.0, 44.0, detail_right - (right - 260.0), 15.0), Align::Max, &mut |ui| {
            if password {
                if ui.add(egui::Button::new(RichText::new("Enter password").size(10.0)).small()).clicked() {
                    self.dialogs.password = Some((job.id, job.title.clone(), String::new()));
                }
            } else {
                ui.add(egui::Label::new(RichText::new(detail_text(job)).size(10.0).color(secondary)).truncate());
            }
        });
        let status_color = if job.state.is_failure() && !selected { p.red } else { text };
        let status_width = (detail.left() - rect.left() - 61.0).max(40.0);
        place(ui, at(53.0, 44.0, status_width, 15.0), Align::Min, &mut |ui| {
            ui.add(egui::Label::new(RichText::new(&job.status_text).size(10.0).color(status_color)).truncate());
        });
        rect
    }

    fn select(&mut self, id: Uuid, modifiers: Modifiers) {
        if modifiers.command {
            if !self.selection.remove(&id) {
                self.selection.insert(id);
            }
            self.anchor = Some(id);
        } else if modifiers.shift {
            let visible = self.visible_ids();
            let a = self.anchor.and_then(|a| visible.iter().position(|v| *v == a)).unwrap_or(0);
            let b = visible.iter().position(|v| *v == id).unwrap_or(0);
            self.selection = visible[a.min(b)..=a.max(b)].iter().copied().collect();
        } else {
            self.selection = [id].into();
            self.anchor = Some(id);
        }
    }

    /// Pause or resume; once done, show the files.
    fn state_button(&mut self, ui: &mut Ui, job: &JobSummary, p: &Palette) {
        if job.state == JobState::Done {
            if circle_button(ui, Icon::Magnifier, p.gray, "Show files", true).clicked() {
                crate::platform::reveal(job.completed_path.as_ref().unwrap_or(&job.working_directory));
            }
        } else if job.is_paused || job.state == JobState::WaitingForUser || job.state.is_failure() {
            let help = if job.state == JobState::WaitingForUser { "Start processing" } else { "Resume" };
            if circle_button(ui, Icon::Retry, p.gray, help, true).clicked() {
                self.engine.resume(job.id);
            }
        } else if circle_button(ui, Icon::Pause, p.gray, "Pause", true).clicked() {
            self.engine.pause(job.id);
        }
    }

    /// Cancel (asks, since it deletes the files); once done, remove from the list.
    fn cancel_button(&mut self, ui: &mut Ui, job: &JobSummary, p: &Palette) {
        if job.state == JobState::Done {
            if circle_button(ui, Icon::Check, p.gray, "Remove", true).clicked() {
                self.engine.remove(job.id, false);
            }
        } else if circle_button(ui, Icon::Close, p.gray, "Cancel", true).clicked() {
            self.dialogs.confirm_cancel_job = Some((job.id, job.title.clone()));
        }
    }
    /// The row's menu; items that don't apply are disabled rather than hidden.
    fn job_context_menu(&mut self, ui: &mut Ui, job: &JobSummary) {
        ui.set_min_width(190.0);
        let id = job.id;
        let position = self.snapshot.jobs.iter().position(|j| j.id == id);
        let first = position == Some(0);
        let last = position.is_some_and(|i| i + 1 == self.snapshot.jobs.len());
        let item = |ui: &mut Ui, enabled: bool, label: &str| {
            let clicked = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if item(ui, !first, "Move Up") {
            self.engine.move_up(id);
        }
        if item(ui, !last, "Move Down") {
            self.engine.move_down(id);
        }
        ui.separator();
        if item(ui, !first, "Move to Top") {
            self.engine.move_to_top(id);
        }
        if item(ui, !last, "Move to Bottom") {
            self.engine.move_to_bottom(id);
        }
        if item(ui, !first && !job.state.is_finished(), "Download Next") {
            self.engine.move_to_top(id);
        }
        ui.separator();
        if item(ui, true, crate::platform::REVEAL_LABEL) {
            crate::platform::reveal(job.completed_path.as_ref().unwrap_or(&job.working_directory));
        }
        if item(ui, !job.is_paused && !job.state.is_finished(), "Pause") {
            self.engine.pause(id);
        }
        if item(ui, job.is_paused, "Resume") {
            self.engine.resume(id);
        }
        if job.state == JobState::WaitingForUser && item(ui, true, "Start Processing") {
            self.engine.start_processing(id);
        }
        ui.separator();
        ui.menu_button("Sort Queue", |ui| {
            for (label, key) in [("Age", SortKey::Age), ("Size", SortKey::Size), ("Name", SortKey::Name), ("Remaining", SortKey::Remaining)] {
                if ui.button(label).clicked() {
                    self.engine.sort_queue(key);
                    ui.close();
                }
            }
        });
        ui.add_enabled_ui(!job.state.is_finished(), |ui| {
            ui.menu_button("Priority", |ui| {
                for priority in JobPriority::ALL {
                    if ui.selectable_label(job.priority == priority, priority.label()).clicked() {
                        self.engine.set_priority(id, priority);
                        ui.close();
                    }
                }
            });
        });
        let settings = self.engine.settings();
        let p = theme::palette_ui(ui);
        ui.menu_button("Group", |ui| {
            for name in &self.snapshot.categories {
                ui.horizontal(|ui| {
                    widgets::pill_widget(ui, group_color(Some(name), &settings, &p), vec2(22.0, 12.0));
                    if ui.selectable_label(job.category.as_deref() == Some(name), name).clicked() {
                        self.engine.set_category(id, Some(name));
                        ui.close();
                    }
                });
            }
            ui.horizontal(|ui| {
                widgets::pill_widget(ui, group_color(None, &settings, &p), vec2(22.0, 12.0));
                if ui.selectable_label(job.category.is_none(), "No group").clicked() {
                    self.engine.set_category(id, None);
                    ui.close();
                }
            });
            ui.separator();
            if ui.button("New Group…").clicked() {
                self.dialogs.new_group = Some((id, String::new()));
                ui.close();
            }
        });
        ui.menu_button("Advanced", |ui| {
            if ui.add_enabled(job.can_change_files && job.has_skipped_par2, egui::Button::new("Download All PAR2s")).clicked() {
                self.engine.fetch_recovery_files(id);
                ui.close();
            }
        });
        ui.separator();
        let any_finished = self.snapshot.jobs.iter().any(|j| j.state.is_finished());
        if ui.add_enabled(any_finished, egui::Button::new("Clear Finished")).clicked() {
            self.engine.clear_finished();
            ui.close();
        }
        if ui.button("Remove").clicked() {
            self.engine.remove(id, false);
            ui.close();
        }
        // Deleting is not undoable: ask first, as the row's cancel button does.
        if ui.button("Remove and Delete Files…").clicked() {
            self.dialogs.confirm_cancel_job = Some((id, job.title.clone()));
            ui.close();
        }
    }

    // MARK: - Info panel and file list

    fn info_panel(&mut self, ui: &mut Ui, p: &Palette) {
        let job = self.selected_job();
        let files = job.as_ref().map(|j| self.job_files(j.id)).unwrap_or_else(|| Arc::new([]));
        let snapshot = self.snapshot.clone();
        let samples = &snapshot.speed_graph;
        // Top-aligned: centered, the taller icon column pushed the last row out of the panel.
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            // The icon's column is reserved first and the icon drawn once the rows are laid out, centered
            // on them: top-aligned it sat high next to the four rows.
            let icon_size = 46.0;
            let icon_column = ui.allocate_space(vec2(icon_size, 0.0)).1;
            let rows = ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 1.0);
                ui.spacing_mut().interact_size.y = 15.0;
                // Labels right-aligned against their values.
                let row = |ui: &mut Ui, label: &str, value: Option<String>| {
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(vec2(44.0, 15.0), Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(label).font(theme::bold(11.0)).color(p.text));
                        });
                        ui.add(egui::Label::new(RichText::new(value.unwrap_or_else(|| "-".into())).size(11.0)).truncate());
                    });
                };
                // The lines: the state (with the size while downloading), the PAR2 files and the
                // recovery blocks they hold, and the files (what is left on disk once done).
                row(ui, "State", Some(job.as_ref().map_or("No NZB Selected".into(), |j| {
                    if j.state == JobState::Downloading {
                        format!("{} ({})", j.status_text, format::size_pair(j.downloaded_bytes, j.total_bytes))
                    } else {
                        j.status_text.clone()
                    }
                })));
                row(ui, "Repair", job.as_ref().map(|j| repair_text(j, &files)));
                row(ui, "Files", job.as_ref().map(|j| files_text(j, &files)));
                row(ui, "Age", job.as_ref().and_then(|j| j.post_date).map(|d| format::age(d, chrono::Utc::now())));
            });
            let icon_rect = egui::Rect::from_center_size(egui::pos2(icon_column.center().x, rows.response.rect.center().y), vec2(icon_size, icon_size));
            let mut icon_ui = ui.new_child(egui::UiBuilder::new().max_rect(icon_rect));
            widgets::file_icon(&mut icon_ui, icon_size, job.as_ref().and_then(|j| j.main_file_name.as_deref()), false, p);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                widgets::speed_graph(ui, samples, vec2(100.0, 64.0), p).on_hover_text("Download speed of the last two minutes");
            });
        });
    }

    fn file_list(&mut self, ui: &mut Ui, p: &Palette) {
        let Some(job) = self.selected_job() else {
            ui.painter().rect_filled(ui.max_rect(), CornerRadius::ZERO, p.row);
            return;
        };
        let files = self.job_files(job.id);
        let row_height = 33.0;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, row_height, files.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut last = ui.max_rect().top();
            for i in range.clone() {
                let file = &files[i];
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                last = rect.bottom();
                ui.painter().rect_filled(rect, CornerRadius::ZERO, if i % 2 == 0 { p.row } else { p.row_alt });
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(3.0, 1.0))).layout(Layout::left_to_right(Align::Center)));
                child.spacing_mut().item_spacing.x = 3.0;
                widgets::file_icon(&mut child, 24.0, Some(&file.name), file.is_skipped, p);
                child.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let name_color = if file.is_skipped { p.secondary } else { p.text };
                    ui.add(egui::Label::new(RichText::new(&file.name).size(11.0).color(name_color)).truncate());
                    let detail_color = if file.crc_failed && file.is_complete { p.orange } else { name_color };
                    ui.add(egui::Label::new(RichText::new(file_detail(file)).size(10.0).color(detail_color)).truncate());
                });
                // Once done, a double click shows the file in the file manager.
                if response.double_clicked()
                    && let Some(path) = done_file_path(&job, file)
                {
                    crate::platform::reveal(&path);
                }
                response.on_hover_text(&file.name).context_menu(|ui| {
                    if !job.can_change_files {
                        ui.label("Files can't change while processing or once done");
                    } else if file.is_skipped {
                        if ui.button("Unskip").clicked() {
                            self.engine.set_skipped(job.id, file.id, false);
                            ui.close();
                        }
                    } else if !file.is_complete && ui.button("Skip").clicked() {
                        self.engine.set_skipped(job.id, file.id, true);
                        ui.close();
                    }
                });
            }
            let clip = ui.clip_rect();
            let mut i = range.end;
            if range.end >= files.len() {
                while last < clip.bottom() {
                    let r = egui::Rect::from_min_max(egui::pos2(clip.left(), last), egui::pos2(clip.right(), last + row_height));
                    ui.painter().rect_filled(r, CornerRadius::ZERO, if i % 2 == 0 { p.row } else { p.row_alt });
                    last += row_height;
                    i += 1;
                }
            }
        });
    }
}

/// The menu bar of the Linux and Windows app in the light theme, where the toolbar's gradient starts.
const MENU_BAR_LIGHT: Color32 = Color32::from_gray(0xFA);

/// A menu item's icon, a symbol from the bundled monochrome emoji fonts, in a fixed-width slot so
/// the labels after it line up. "" leaves the slot empty.
fn menu_icon(ui: &Ui, glyph: &'static str) -> egui::Atom<'static> {
    use egui::AtomExt;
    let height = ui.text_style_height(&egui::TextStyle::Button);
    RichText::new(glyph).atom_size(vec2(16.0, height))
}

/// A menu bar item: its icon, then its label.
fn menu_item(ui: &Ui, icon: &'static str, label: &'static str) -> egui::Button<'static> {
    egui::Button::new((menu_icon(ui, icon), label))
}

fn shortcut_text(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        let key = key.replace('⇧', "Shift+").replace('⌥', "Alt+").replace('⌫', "Backspace");
        format!("Ctrl+{key}")
    }
}

/// The bar colors: blue while downloading, green while processing and done, gray when
/// paused (light blue when it waits for Resume to start processing), red when it failed; the track
/// darkens when paused.
fn bar_colors(job: &JobSummary, p: &Palette) -> (Color32, Color32) {
    use JobState::*;
    let paused_track = with_alpha(Color32::from_gray(179), 0.5);
    if job.state.is_failure() {
        return (Color32::from_rgb(0xFF, 0x80, 0x80), p.track);
    }
    if job.is_paused {
        let color = if job.state == WaitingForUser { Color32::from_rgb(0x66, 0xB3, 0xFF) } else { Color32::from_gray(204) };
        return (color, paused_track);
    }
    let color = match job.state {
        Checking | Repairing | WaitingForFurtherProcessing | Joining | JoiningSplitFiles | WaitingForDecompress | Decompressing
        | DecompressFinished | CheckingObfuscation | CleaningUp | CleanedUp | MovingToCompleted => Color32::from_rgb(0x00, 0xCC, 0x1A),
        Done => Color32::from_rgb(0x00, 0xE6, 0x33),
        _ => Color32::from_rgb(0x4D, 0xB3, 0xFF),
    };
    (color, p.track)
}

/// "(2m 10s) 1.2/5.6 GB" while it waits or downloads (the time only while data arrives), the size otherwise.
fn detail_text(job: &JobSummary) -> String {
    let eta = if job.speed > 0 { format!("({}) ", format::duration(job.remaining_bytes as f64 / job.speed as f64)) } else { String::new() };
    if job.state.is_download_phase() {
        format!("{eta}{}", format::size_pair(job.downloaded_bytes, job.total_bytes))
    } else {
        format!("{eta}{}", format::bytes(job.total_bytes))
    }
}
/// "2 files (7 blocks)": the PAR2 files and the recovery blocks they hold; "-" once done.
fn repair_text(job: &JobSummary, files: &[FileSummary]) -> String {
    if job.state == JobState::Done {
        return "-".into();
    }
    let par2: Vec<&FileSummary> = files.iter().filter(|f| f.is_par2).collect();
    if par2.is_empty() {
        return format::files(0);
    }
    let blocks: i64 = par2.iter().map(|f| format::par2_blocks(&f.name)).sum();
    format!("{} ({blocks} blocks)", format::files(par2.len()))
}

/// "9 files (4 skipped)" while it runs, "3 files" (what is left on disk) once done.
fn files_text(job: &JobSummary, files: &[FileSummary]) -> String {
    let skipped = files.iter().filter(|f| f.is_skipped).count();
    if job.state == JobState::Done || files.is_empty() {
        format::files(files.len())
    } else {
        format!("{} ({skipped} skipped)", format::files(files.len()))
    }
}

/// Where a finished job's file is on disk: inside its folder, or the single file the download was
/// unwrapped to. None while the job runs, when the file list still shows the NZB's files.
fn done_file_path(job: &JobSummary, file: &FileSummary) -> Option<PathBuf> {
    if job.state != JobState::Done {
        return None;
    }
    let base = job.completed_path.as_ref().unwrap_or(&job.working_directory);
    Some(if base.is_dir() { base.join(&file.name) } else { base.clone() })
}

/// "Done (5.6 GB)", "Downloading 40% (1.2 GB)", "Skipped (300 MB)".
fn file_detail(file: &FileSummary) -> String {
    let size = format::bytes(file.total_bytes);
    if file.is_skipped {
        return format!("Skipped ({size})");
    }
    if file.is_complete {
        return if file.failed_articles > 0 {
            format!("Done, {} articles missing ({size})", file.failed_articles)
        } else {
            format!("Done ({size})")
        };
    }
    if file.downloaded_bytes <= 0 || file.total_bytes <= 0 {
        return format!("Queued ({size})");
    }
    format!("Downloading {}% ({size})", (file.progress() * 100.0) as i64)
}

/// With the VPN check and the kill switch both on: the VPN is not connected, so downloads are held back.
fn kill_switch_holds(settings: &EngineSettings, s: &Snapshot) -> bool {
    settings.vpn_check && settings.vpn_only && s.vpn.state == VpnState::Blocked
}

/// "VPN", what the check found, then where each server's connections go.
fn vpn_details(vpn: &VpnStatus) -> String {
    let mut text = format!("VPN\n{}", vpn.summary);
    if !vpn.details.is_empty() {
        text += "\n\n";
        text += &vpn.details.join("\n");
    }
    text
}

/// "Connection details", then each server's active/maximum connections under Primary and Backup.
fn connection_details(settings: &EngineSettings, s: &Snapshot) -> String {
    let usable: Vec<_> = settings.servers.iter().filter(|s| s.is_usable()).collect();
    let section = |title: &str, backup: bool| -> Option<String> {
        let lines: Vec<String> = usable
            .iter()
            .filter(|sv| sv.is_backup == backup)
            .map(|sv| {
                let status = s.server_status.get(&sv.id);
                let line = format!("{}: {}/{}", sv.display_name(), status.map_or(0, |st| st.active_connections), sv.connections);
                match status.and_then(|st| st.last_error.as_ref()) {
                    Some(e) => format!("{line} – {e}"),
                    None => line,
                }
            })
            .collect();
        (!lines.is_empty()).then(|| format!("{title}\n{}", lines.join("\n")))
    };
    let mut parts = vec!["Connection details".to_string()];
    parts.extend(section("Primary", false));
    parts.extend(section("Backup", true));
    parts.join("\n\n")
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        crate::platform::remember_main_window(frame);
        let ctx = ui.ctx().clone();
        self.snapshot = self.engine.snapshot();
        let settings = self.engine.settings();
        let p = theme::palette(&ctx);
        self.handle_input(&ctx);
        #[cfg(windows)]
        if !self.focused_once && ctx.input(|i| i.viewport().focused) == Some(true) {
            self.focused_once = true;
            theme::resend_window_theme(&ctx);
        }
        #[cfg(target_os = "macos")]
        {
            let can_cancel = self.snapshot.jobs.iter().any(|j| !j.state.is_finished());
            for command in self.native_menu.poll(can_cancel, !self.selection.is_empty()) {
                // Like their shortcuts, menu items wait while a sheet is open.
                if !self.dialogs.any_open() {
                    self.run(command, &ctx);
                }
            }
        }
        self.reconcile_selection();
        // Nothing works without a news server, so a first launch starts in the preferences.
        if !self.opened_preferences {
            self.opened_preferences = true;
            if settings.servers.is_empty() {
                self.dialogs.open_preferences(&self.engine);
            }
        }

        let bar = egui::Frame::new().fill(p.bar).inner_margin(egui::Margin::symmetric(10, 2));
        // On macOS the toolbar is the title bar (the window has no separate one), so it comes first.
        if cfg!(target_os = "macos") {
            // The menus are in the system menu bar (native_menu).
            egui::Panel::top("toolbar").frame(egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 5, bottom: 6 })).show_separator_line(false).show(ui, |ui| self.toolbar(ui, &p));
        } else {
            // The toolbar's actions are in the menu bar (App::command_strip). In the light theme the menu bar
            // and the filter bar make one header; the menu bar paints its own gradient.
            let light = ctx.theme() != egui::Theme::Dark;
            let menu_frame = if light { bar.fill(MENU_BAR_LIGHT) } else { bar };
            egui::Panel::top("menu").frame(menu_frame).show_separator_line(!light).show(ui, |ui| self.menu_bar(ui, &p));
        }
        // Thin bars: 11-point text in rows about 20 points high.
        let thin_bar = |ui: &mut Ui| {
            let style = ui.style_mut();
            for text_style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                style.text_styles.insert(text_style, FontId::proportional(11.0));
            }
            style.spacing.interact_size.y = 18.0;
            style.spacing.button_padding = vec2(8.0, 1.0);
            style.spacing.item_spacing.y = 5.0;
        };
        let light = ctx.theme() != egui::Theme::Dark;
        // The hairlines between the bars and the content, darker in the light theme.
        let hairline = Stroke::new(1.0, if light { Color32::from_gray(0xB3) } else { p.separator });
        if self.view.filter_bar {
            // The filter bar continues the title bar: one header with a hairline below it.
            let bars_frame = if light { bar.fill(Color32::from_gray(0xE1)) } else { bar };
            let bars = egui::Panel::top("bars")
                .frame(bars_frame.inner_margin(egui::Margin { left: 6, right: 10, top: 0, bottom: 0 }))
                .show_separator_line(false)
                .show(ui, |ui| {
                    thin_bar(ui);
                    self.filter_bar(ui, &settings, &p);
                })
                .response
                .rect;
            ui.painter().hline(bars.x_range(), bars.bottom() - 0.5, hairline);
        }
        if kill_switch_holds(&settings, &self.snapshot) {
            // Above the queue, so it is seen with the stats bar hidden too.
            let banner = egui::Panel::top("vpn-banner")
                .frame(egui::Frame::new().fill(with_alpha(p.red, 0.12)).inner_margin(egui::Margin { left: 12, right: 10, top: 6, bottom: 6 }))
                .show_separator_line(false)
                .show(ui, |ui| self.kill_switch_banner(ui, &p))
                .response
                .rect;
            ui.painter().hline(banner.x_range(), banner.bottom() - 0.5, hairline);
        }
        if self.view.stats_bar {
            // The stats bar is the window's footer, across the queue and the file list, like a status bar.
            let footer_frame = if light { bar.fill(Color32::from_gray(0xE8)) } else { bar };
            let footer = egui::Panel::bottom("stats")
                .frame(footer_frame.inner_margin(egui::Margin { left: 0, right: 10, top: 2, bottom: 2 }))
                .show_separator_line(false)
                .show(ui, |ui| {
                    thin_bar(ui);
                    // The stats read a little larger than the filter tabs.
                    ui.style_mut().text_styles.insert(egui::TextStyle::Body, FontId::proportional(12.5));
                    self.stats_bar(ui, &settings, &p);
                })
                .response
                .rect;
            ui.painter().hline(footer.x_range(), footer.top() + 0.5, hairline);
        }
        if self.view.file_list {
            egui::Panel::right("files")
                .resizable(true)
                .default_size(230.0)
                .size_range(200.0..=460.0)
                .frame(egui::Frame::new().fill(p.row))
                .show(ui, |ui| self.file_list(ui, &p));
        }
        if self.view.info_panel {
            // The info panel: a lighter gray than the bars, the speed graph close to the edge.
            let info_fill = if ctx.theme() == egui::Theme::Dark { p.bar } else { Color32::from_gray(0xF0) };
            let info = egui::Panel::bottom("info")
                .exact_size(76.0)
                .frame(egui::Frame::new().fill(info_fill).inner_margin(egui::Margin { left: 12, right: 5, top: 4, bottom: 4 }))
                .show_separator_line(false)
                .show(ui, |ui| self.info_panel(ui, &p))
                .response
                .rect;
            // A darker hairline above it.
            let line = if ctx.theme() == egui::Theme::Dark { p.separator } else { Color32::from_gray(0xB3) };
            ui.painter().hline(info.x_range(), info.top() + 0.5, Stroke::new(1.0, line));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.row)).show(ui, |ui| self.queue(ui, &settings, &p));

        // Dropping files highlights the window.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let rect = ctx.content_rect().shrink(4.0);
            ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")))
                .rect_stroke(rect, CornerRadius::same(8), Stroke::new(3.0, p.accent), egui::StrokeKind::Inside);
        }

        let mut dialogs = std::mem::take(&mut self.dialogs);
        dialogs.show(&ctx, &self.engine, &self.snapshot, &p);
        self.dialogs = dialogs;
    }

    /// The window color behind the panels: eframe's default is near black, which made the hairlines
    /// between the panels (drawn over it with little alpha) black in the light theme.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, VIEW_KEY, &self.view);
        eframe::set_value(storage, APPEARANCE_KEY, &theme::appearance());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine.stop();
    }
}
