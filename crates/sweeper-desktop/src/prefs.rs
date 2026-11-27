//! Preferences: segmented panes edit a draft of the settings, which Save applies at once and Cancel
//! throws away.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui::{self, RichText, Ui, vec2};
use sweeper_core::settings::generate_api_key;
use sweeper_core::{CleanupExpression, Engine, EngineSettings, NetworkInterface, ServerConfig, Snapshot, VpnState};
use uuid::Uuid;

use crate::dialogs::{sheet, sheet_buttons, sheet_header};
use crate::theme::{Appearance, Palette};
use crate::widgets::{form_label, preference_box, segmented, with_alpha};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Servers,
    Locations,
    Cleanup,
    Remote,
    Vpn,
    View,
    Advanced,
}

pub struct PrefsState {
    draft: EngineSettings,
    /// The app's own setting, kept with the window state rather than the engine's settings.
    appearance: Appearance,
    /// Passwords of the servers shown so far; written to the credential store on Save.
    passwords: HashMap<Uuid, String>,
    pane: Pane,
    server: Option<Uuid>,
    cleanup_selection: Option<Uuid>,
    /// Test Connection: running while empty, then what the server said (Ok when it logged in).
    test: Option<Arc<Mutex<Option<Result<String, String>>>>>,
    /// The network interfaces for the VPN pane, read when it is first shown and on Refresh.
    interfaces: Option<Vec<NetworkInterface>>,
}

/// A folder chooser: shows the folder, "Choose…" picks a new one.
/// The height of the pane area in the sheet.
const PANE_HEIGHT: f32 = 370.0;

pub fn folder_row(ui: &mut Ui, path: &mut PathBuf, enabled: bool) -> bool {
    let mut changed = false;
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            let shown = crate::platform::tilde(path);
            // Left-aligned in a fixed width, so the Choose… buttons line up and paths don't float.
            // As wide as the row allows up to 260, leaving room for the button.
            let width = (ui.available_width() - 90.0).clamp(120.0, 260.0);
            ui.allocate_ui_with_layout(vec2(width, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_width(width);
                crate::widgets::file_icon(ui, 16.0, None, !enabled, &crate::theme::palette_ui(ui));
                // Its own tooltip only: a truncated label would show a second one with the short path.
                ui.add(egui::Label::new(RichText::new(shown)).truncate().show_tooltip_when_elided(false)).on_hover_text(path.display().to_string());
            });
            if ui.button("Choose…").clicked()
                && let Some(folder) = crate::platform::file_dialog().set_directory(&*path).pick_folder() {
                    *path = folder;
                    changed = true;
                }
        });
    });
    changed
}

/// The folder with the settings and the queue: shown like a folder chooser, but it cannot be changed;
/// "Open Folder" opens it in the file manager.
fn config_folder_row(ui: &mut Ui, path: &std::path::Path) {
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 90.0).clamp(120.0, 260.0);
        ui.allocate_ui_with_layout(vec2(width, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(width);
            crate::widgets::file_icon(ui, 16.0, None, false, &crate::theme::palette_ui(ui));
            ui.add(egui::Label::new(RichText::new(crate::platform::tilde(path))).truncate().show_tooltip_when_elided(false))
                .on_hover_text(path.display().to_string());
        });
        if ui.button("Open Folder").on_hover_text("Where NZBsweeper keeps its settings and the queue").clicked() {
            crate::platform::open_folder(path);
        }
    });
}

/// A program chooser for the Tools box: the file in use ("Not found" in orange when there is none or
/// it is not a program), and "Choose…". Returns the newly chosen file.
fn tool_row(ui: &mut Ui, path: Option<&std::path::Path>, enabled: bool, p: &Palette) -> Option<PathBuf> {
    let mut chosen = None;
    let usable = path.is_some_and(sweeper_core::tools::is_executable);
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 90.0).clamp(120.0, 260.0);
            ui.allocate_ui_with_layout(vec2(width, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_width(width);
                let name = path.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
                crate::widgets::file_icon(ui, 16.0, Some(name.as_deref().unwrap_or("tool")), !enabled, &crate::theme::palette_ui(ui));
                let text = match path {
                    Some(path) => RichText::new(crate::platform::tilde(path)),
                    None => RichText::new("Not found"),
                };
                let text = if usable { text } else { text.color(p.orange) };
                let label = ui.add(egui::Label::new(text).truncate().show_tooltip_when_elided(false));
                match path {
                    Some(path) if usable => label.on_hover_text(path.display().to_string()),
                    Some(path) => label.on_hover_text(format!("{} is not a program", path.display())),
                    None => label.on_hover_text(format!("To install it: {}", sweeper_core::ExternalTools::install_hint())),
                };
            });
            if ui.button("Choose…").clicked() {
                let mut dialog = crate::platform::file_dialog();
                if let Some(folder) = path.and_then(|p| p.parent()) {
                    dialog = dialog.set_directory(folder);
                }
                if cfg!(windows) {
                    dialog = dialog.add_filter("Programs", &["exe"]);
                }
                chosen = dialog.pick_file();
            }
        });
    });
    chosen
}

impl PrefsState {
    pub fn new(engine: &Engine) -> PrefsState {
        let draft = engine.settings();
        let server = draft.servers.first().map(|s| s.id);
        let mut state = PrefsState {
            draft,
            appearance: crate::theme::appearance(),
            passwords: HashMap::new(),
            pane: Pane::Servers,
            server,
            cleanup_selection: None,
            test: None,
            interfaces: None,
        };
        state.load_password(engine);
        state
    }

    /// Opens on `pane` instead of Servers (the menu bar's VPN item opens the VPN pane).
    pub fn on(mut self, pane: Pane) -> PrefsState {
        self.pane = pane;
        self
    }

    /// Each server's password is read from the store once; edits stay in the draft until Save.
    fn load_password(&mut self, engine: &Engine) {
        if let Some(id) = self.server {
            self.passwords.entry(id).or_insert_with(|| engine.password(id));
        }
    }

    /// Returns whether the sheet stays open.
    pub fn show(&mut self, ctx: &egui::Context, engine: &Engine, snapshot: &Snapshot, p: &Palette) -> bool {
        let ((cancel, save), escape) = sheet(ctx, "preferences", vec2(680.0, 540.0), |ui| {
            sheet_header(ui, "Settings", "Change the way the application is configured", p);
            ui.add_space(10.0);
            // The tabs sit centered on the top edge of the light pane box.
            let backdrop = ui.painter().add(egui::Shape::Noop);
            let tabs = ui
                .vertical_centered(|ui| {
                    segmented(
                        ui,
                        &mut self.pane,
                        &[(Pane::Servers, "Servers"), (Pane::Locations, "Locations"), (Pane::Cleanup, "Cleanup"), (Pane::Remote, "Remote"), (Pane::Vpn, "VPN"), (Pane::View, "View"), (Pane::Advanced, "Advanced")],
                    )
                })
                .inner
                .rect;
            let pane = egui::Frame::new()
                .inner_margin(egui::Margin { left: 14, right: 14, top: 8, bottom: 14 })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // One height for every pane, so the sheet does not jump when switching panes.
                    ui.set_min_height(PANE_HEIGHT);
                    egui::ScrollArea::vertical().max_height(PANE_HEIGHT).auto_shrink([false, true]).show(ui, |ui| match self.pane {
                        Pane::Servers => self.servers_pane(ui, engine, snapshot, p),
                        Pane::Locations => self.locations_pane(ui, engine, snapshot, p),
                        Pane::Cleanup => self.cleanup_pane(ui, p),
                        Pane::Remote => self.remote_pane(ui, p),
                        Pane::Vpn => self.vpn_pane(ui, engine, snapshot, p),
                        Pane::View => self.view_pane(ui, p),
                        Pane::Advanced => self.advanced_pane(ui, p),
                    });
                })
                .response
                .rect;
            let box_rect = egui::Rect::from_min_max(egui::pos2(pane.left(), tabs.center().y), pane.max);
            // The tabs' track is translucent: an opaque patch of the sheet's color under it keeps the box's
            // top edge from showing through the tabs.
            ui.painter().set(
                backdrop,
                egui::Shape::Vec(vec![
                    egui::epaint::RectShape::new(
                        box_rect,
                        egui::CornerRadius::same(6),
                        with_alpha(p.text, 0.035),
                        egui::Stroke::new(1.0, with_alpha(p.text, 0.08)),
                        egui::StrokeKind::Inside,
                    )
                    .into(),
                    egui::epaint::RectShape::filled(tabs, egui::CornerRadius::same(6), p.row).into(),
                ]),
            );
            ui.add_space(8.0);
            sheet_buttons(ui, "Save")
        });
        if save {
            crate::theme::set_appearance(ctx, self.appearance);
            self.save(engine);
            return false;
        }
        !(cancel || escape)
    }

    fn save(&mut self, engine: &Engine) {
        let kept: Vec<Uuid> = self.draft.servers.iter().map(|s| s.id).collect();
        for server in engine.settings().servers.iter().filter(|s| !kept.contains(&s.id)) {
            let _ = engine.set_password(server.id, "");
        }
        let changed: Vec<(Uuid, String)> = self
            .passwords
            .iter()
            .filter(|(id, pw)| kept.contains(id) && **pw != engine.password(**id))
            .map(|(id, pw)| (*id, pw.clone()))
            .collect();
        // The draft is a copy from when the sheet opened. Settings it does not edit may have changed
        // since (the speed limit timer ran out, the remote API set a limit); keep their current values.
        let current = engine.settings();
        let mut settings = self.draft.clone();
        settings.groups = current.groups;
        settings.speed_limit_enabled = current.speed_limit_enabled;
        settings.speed_limit_kb = current.speed_limit_kb;
        settings.speed_limit_until = current.speed_limit_until;
        settings.scheduler = current.scheduler;
        settings.socket_timeout = current.socket_timeout;
        engine.set_settings(settings);
        // Connections pick up a new password only when they reconnect; set_password reconnects.
        for (id, password) in changed {
            if let Err(e) = engine.set_password(id, &password) {
                eprintln!("could not store the password: {e}");
            }
        }
    }

    // MARK: - Servers

    fn servers_pane(&mut self, ui: &mut Ui, engine: &Engine, snapshot: &Snapshot, p: &Palette) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(190.0);
                egui::Frame::new().fill(p.row).stroke(egui::Stroke::new(1.0, with_alpha(p.text, 0.15))).show(ui, |ui| {
                    ui.set_min_size(vec2(188.0, 280.0));
                    let list = ui.min_rect();
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 6, top: 4, bottom: 4 }).show(ui, |ui| {
                        ui.set_width(154.0);
                        ui.label(RichText::new("Server Name").size(12.0));
                    });
                    let top = ui.min_rect().bottom();
                    ui.painter().hline(ui.max_rect().x_range(), top, egui::Stroke::new(1.0, with_alpha(p.text, 0.12)));
                    for (i, server) in self.draft.servers.iter_mut().enumerate() {
                        let selected = self.server == Some(server.id);
                        let fill = if selected { p.selection } else if i % 2 == 0 { p.row } else { p.row_alt };
                        egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
                            ui.set_width(176.0);
                            ui.horizontal(|ui| {
                                crate::widgets::checkbox(ui, &mut server.enabled, "").on_hover_text("Use this server");
                                let name = if server.display_name().is_empty() { "New Server".to_string() } else { server.display_name().to_string() };
                                let text = RichText::new(name).color(if selected { p.selection_text } else { p.text });
                                if ui.add(egui::Label::new(text).sense(egui::Sense::click()).truncate()).clicked() {
                                    self.server = Some(server.id);
                                    self.test = None;
                                }
                            });
                        });
                    }
                    // Empty stripes fill the rest of the list.
                    let mut y = ui.cursor().top();
                    let mut i = self.draft.servers.len();
                    let bottom = list.bottom();
                    while y < bottom {
                        let h = 26.0f32.min(bottom - y);
                        let r = egui::Rect::from_min_size(egui::pos2(list.left(), y), vec2(list.width(), h));
                        ui.painter().rect_filled(r, egui::CornerRadius::ZERO, if i.is_multiple_of(2) { p.row } else { p.row_alt });
                        y += h;
                        i += 1;
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = crate::widgets::BUTTON_GAP;
                    if ui.button(" + ").on_hover_text("Add").clicked() {
                        let server = ServerConfig::default();
                        self.passwords.insert(server.id, String::new());
                        self.server = Some(server.id);
                        self.draft.servers.push(server);
                    }
                    if ui.add_enabled(self.server.is_some(), egui::Button::new(" − ")).on_hover_text("Remove").clicked()
                        && let Some(id) = self.server {
                            self.draft.servers.retain(|s| s.id != id);
                            self.passwords.remove(&id);
                            self.server = self.draft.servers.first().map(|s| s.id);
                        }
                });
            });
            self.load_password(engine);
            let Some(id) = self.server.filter(|id| self.draft.servers.iter().any(|s| s.id == *id)) else {
                ui.vertical_centered(|ui| {
                    ui.add_space(100.0);
                    ui.label(RichText::new("No Server Selected").size(16.0));
                    ui.label(RichText::new("Add your Usenet provider with the + button.").color(p.secondary));
                });
                return;
            };
            // One form: the name first, the connection, the switches and Test Connection last.
            ui.vertical(|ui| {
                let status = snapshot.server_status.get(&id).cloned();
                let password = self.passwords.entry(id).or_default();
                let server = self.draft.servers.iter_mut().find(|s| s.id == id).unwrap();
                egui::Grid::new("server").num_columns(2).min_col_width(90.0).spacing(vec2(10.0, 10.0)).show(ui, |ui| {
                    form_label(ui, "Server Name", 84.0);
                    ui.add(egui::TextEdit::singleline(&mut server.name).desired_width(220.0));
                    ui.end_row();
                    form_label(ui, "Server URL", 84.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut server.host).hint_text("news.example.com").desired_width(220.0));
                        if let Some(error) = status.as_ref().and_then(|s| s.last_error.clone()) {
                            ui.label(RichText::new("✖").color(p.red)).on_hover_text(error);
                        } else if status.as_ref().is_some_and(|s| s.active_connections > 0) {
                            ui.label(RichText::new("✔").color(p.green)).on_hover_text("Connected");
                        }
                    });
                    ui.end_row();
                    form_label(ui, "Port", 84.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut server.port).range(1..=65535));
                        if crate::widgets::checkbox(ui, &mut server.use_tls, "Use SSL").changed() {
                            if server.use_tls && server.port == 119 {
                                server.port = 563;
                            }
                            if !server.use_tls && server.port == 563 {
                                server.port = 119;
                            }
                        }
                    });
                    ui.end_row();
                    form_label(ui, "Username", 84.0);
                    ui.add(egui::TextEdit::singleline(&mut server.username).desired_width(220.0));
                    ui.end_row();
                    form_label(ui, "Password", 84.0);
                    ui.add(egui::TextEdit::singleline(password).password(true).desired_width(220.0));
                    ui.end_row();
                    form_label(ui, "Connections", 84.0);
                    ui.add(egui::DragValue::new(&mut server.connections).range(1..=100));
                    ui.end_row();
                    form_label(ui, "", 84.0);
                    ui.horizontal(|ui| {
                        crate::widgets::checkbox(ui, &mut server.enabled, "Enabled");
                        ui.add_space(8.0);
                        crate::widgets::checkbox(ui, &mut server.is_backup, "Backup Server").on_hover_text("Only used for articles the primary servers don't have");
                    });
                    ui.end_row();
                    ui.label("");
                    ui.vertical(|ui| {
                        let testing = self.test.as_ref().is_some_and(|t| t.lock().unwrap().is_none());
                        let label = if testing { "Testing…" } else { "Test Connection" };
                        if ui.add_enabled(!testing && !server.host.is_empty(), egui::Button::new(label)).clicked() {
                            let result = Arc::new(Mutex::new(None));
                            self.test = Some(result.clone());
                            let (engine, server, password, ctx) = (engine.clone(), server.clone(), password.clone(), ui.ctx().clone());
                            std::thread::spawn(move || {
                                let outcome = engine.test_connection_blocking(server, password).map(|()| "Connected and logged in.".to_string());
                                *result.lock().unwrap() = Some(outcome);
                                ctx.request_repaint();
                            });
                        }
                        // Green when it logged in, red when it failed.
                        if let Some(outcome) = self.test.as_ref().and_then(|t| t.lock().unwrap().clone()) {
                            let (text, color) = match outcome {
                                Ok(text) => (text, p.green),
                                Err(text) => (text, p.red),
                            };
                            ui.label(RichText::new(text).small().color(color));
                        }
                    });
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.label(RichText::new(format!("Passwords are kept in the {}.", engine.credential_store_name())).small().color(p.secondary));
            });
        });
    }

    // MARK: - Locations

    fn locations_pane(&mut self, ui: &mut Ui, engine: &Engine, snapshot: &Snapshot, p: &Palette) {
        let s = &mut self.draft;
        ui.add_space(20.0);
        // Where the grid's second column starts, so the Configuration Files row below lines up with it.
        let mut path_x = 0.0;
        egui::Grid::new("locations").num_columns(2).spacing(vec2(14.0, 14.0)).show(ui, |ui| {
            ui.label("Download Files To:");
            path_x = ui.cursor().min.x;
            folder_row(ui, &mut s.download_folder, true);
            ui.end_row();
            ui.label("");
            ui.label(RichText::new("Tip: don't use a network drive").small());
            ui.end_row();
            crate::widgets::checkbox(ui, &mut s.move_to_completed, "Move Completed To:");
            folder_row(ui, &mut s.completed_folder, s.move_to_completed);
            ui.end_row();
            if crate::widgets::checkbox(ui, &mut s.watch_folder_enabled, "Auto Add NZBs From:").changed() && s.watch_folder_enabled && s.watch_folder.is_none() {
                // The row shows the Downloads folder until one is chosen; make that the real setting.
                s.watch_folder = Some(crate::platform::downloads_folder());
            }
            let mut watch = s.watch_folder.clone().unwrap_or_else(crate::platform::downloads_folder);
            if folder_row(ui, &mut watch, s.watch_folder_enabled) {
                s.watch_folder = Some(watch);
            }
            ui.end_row();

            // par2 and 7-Zip: the bundled ones by default; turned off, the rows choose other files.
            let tools = &snapshot.tools;
            let bundled = crate::widgets::checkbox(ui, &mut s.use_bundled_tools, "Use Bundled Tools")
                .on_hover_text("The par2 and 7-Zip that come with NZBsweeper, or else the ones installed on this computer");
            if bundled.changed() && !s.use_bundled_tools {
                // The rows show the tools in use until others are chosen; make those the real settings.
                s.par2_path = s.par2_path.take().or_else(|| tools.par2.clone());
                s.seven_zip_path = s.seven_zip_path.take().or_else(|| tools.seven_zip.clone());
            }
            if s.use_bundled_tools && !tools.missing().is_empty() {
                let hint = format!("To install the missing tools: {}", sweeper_core::ExternalTools::install_hint());
                if ui.button("Check Again").on_hover_text(hint).clicked() {
                    engine.refresh_tools();
                }
            } else {
                ui.label("");
            }
            ui.end_row();
            let custom = !s.use_bundled_tools;
            for (name, chosen, found) in [("par2:", &mut s.par2_path, &tools.par2), ("7-Zip:", &mut s.seven_zip_path, &tools.seven_zip)] {
                ui.horizontal(|ui| {
                    ui.add_space(26.0);
                    ui.add_enabled(custom, egui::Label::new(name));
                });
                let shown = if custom { chosen.clone().or_else(|| found.clone()) } else { found.clone() };
                if let Some(file) = tool_row(ui, shown.as_deref(), custom, p) {
                    *chosen = Some(file);
                }
                ui.end_row();
            }
        });
        ui.add_space(18.0);
        crate::widgets::checkbox(ui, &mut s.dont_replace_dots_with_spaces, "Don't Replace Dots With Spaces in Name");

        // Where settings and the queue are kept: shown, not chosen.
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.label("Configuration Files:");
            ui.add_space((path_x - ui.cursor().min.x).max(14.0));
            config_folder_row(ui, engine.support_directory());
        });
    }

    // MARK: - Cleanup

    fn cleanup_pane(&mut self, ui: &mut Ui, p: &Palette) {
        let s = &mut self.draft;
        crate::widgets::checkbox(ui, &mut s.cleanup_files, "Cleanup Files After Download");
        ui.add_enabled_ui(s.cleanup_files, |ui| {
            egui::Frame::new().fill(p.row).stroke(egui::Stroke::new(1.0, p.separator)).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, false]).show(ui, |ui| {
                    // The checkbox column: 22 wide with the box centered, the name right after it.
                    let check_column = 22.0;
                    let column_gap = 4.0;
                    // What is left next to the checkbox and the name, minus spacing and the scroll bar.
                    let expression_width = (ui.available_width() - check_column - 160.0 - 2.0 * column_gap - 12.0).max(120.0);
                    // No minimum column width: egui's default (40) pushed the names away from their checkboxes.
                    egui::Grid::new("cleanup").num_columns(3).striped(true).min_col_width(0.0).spacing(vec2(column_gap, 4.0)).show(ui, |ui| {
                        ui.label("");
                        ui.label(RichText::new("Name").size(12.0));
                        ui.label(RichText::new("Expression").size(12.0));
                        ui.end_row();
                        for rule in &mut s.cleanup_expressions {
                            ui.allocate_ui_with_layout(vec2(check_column, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                let inset = (check_column - 14.0) / 2.0;
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.add_space(inset);
                                crate::widgets::checkbox(ui, &mut rule.enabled, "");
                                ui.add_space(inset);
                            });
                            // Sized explicitly: in a grid a text field only gets its column header's width.
                            let name = ui.add_sized(vec2(160.0, 20.0), egui::TextEdit::singleline(&mut rule.name).frame(egui::Frame::NONE));
                            let expr = ui.add_sized(vec2(expression_width, 20.0), egui::TextEdit::singleline(&mut rule.expression).frame(egui::Frame::NONE));
                            if name.gained_focus() || expr.gained_focus() {
                                self.cleanup_selection = Some(rule.id);
                            }
                            ui.end_row();
                        }
                    });
                });
            });
            ui.horizontal(|ui| {
                crate::widgets::checkbox(ui, &mut s.cleanup_empty_folders, "Cleanup Empty Folders");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = crate::widgets::BUTTON_GAP;
                    let selected = self.cleanup_selection;
                    if ui.add_enabled(selected.is_some(), egui::Button::new(" − ")).on_hover_text("Remove the rule being edited").clicked() {
                        s.cleanup_expressions.retain(|r| Some(r.id) != selected);
                        self.cleanup_selection = None;
                    }
                    if ui.button(" + ").on_hover_text("Add").clicked() {
                        let rule = CleanupExpression::new("New rule", "*.ext");
                        self.cleanup_selection = Some(rule.id);
                        s.cleanup_expressions.push(rule);
                    }
                    if ui.button("Restore Defaults").clicked() {
                        s.cleanup_expressions = CleanupExpression::defaults();
                    }
                    ui.label(RichText::new("Globs like *.nfo, or /regex/").small().color(p.secondary));
                });
            });
        });
    }

    // MARK: - Remote

    fn remote_pane(&mut self, ui: &mut Ui, p: &Palette) {
        let s = &mut self.draft;
        preference_box(ui, Some("Remote Application Control"), p, |ui| {
            egui::Grid::new("remote").num_columns(2).min_col_width(146.0).spacing(vec2(10.0, 10.0)).show(ui, |ui| {
                form_label(ui, "Remote Applications:", 140.0);
                crate::widgets::checkbox(ui, &mut s.remote_control_enabled, "Allow Remote Control");
                ui.end_row();
                ui.add_enabled_ui(s.remote_control_enabled, |ui| form_label(ui, "Remote API Key:", 140.0));
                ui.add_enabled_ui(s.remote_control_enabled, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(&s.remote_api_key).monospace()).selectable(true));
                        if ui.button("Generate").clicked() {
                            s.remote_api_key = generate_api_key();
                        }
                    });
                });
                ui.end_row();
                ui.add_enabled_ui(s.remote_control_enabled, |ui| form_label(ui, "Remote Server Port:", 140.0));
                ui.add_enabled(s.remote_control_enabled, egui::DragValue::new(&mut s.remote_port).range(1..=65535));
                ui.end_row();
                ui.add_enabled_ui(s.remote_control_enabled, |ui| form_label(ui, "Security:", 140.0));
                ui.add_enabled_ui(s.remote_control_enabled, |ui| {
                    ui.vertical(|ui| {
                        ui.label("Only accept connections from IP addresses:");
                        ui.add(egui::TextEdit::singleline(&mut s.remote_whitelist).hint_text("Any address").desired_width(300.0));
                        ui.label(RichText::new("Comma separated. Supported formats: 10.0.0.1, 10.0.*.* or 10.0.0.1/24").small().color(p.secondary));
                    });
                });
                ui.end_row();
            });
        });
        ui.add_space(12.0);
        ui.label(
            RichText::new(format!(
                "Exposes the remote API (level 2.3) over HTTP for Sonarr, Radarr and other tools. Use this computer's address, port {} and the API key above.",
                s.remote_port
            ))
            .color(p.secondary),
        );
    }

    // MARK: - VPN

    fn vpn_pane(&mut self, ui: &mut Ui, engine: &Engine, snapshot: &Snapshot, p: &Palette) {
        let interfaces = self.interfaces.get_or_insert_with(|| engine.network_interfaces()).clone();
        let mut refresh = false;
        let s = &mut self.draft;
        preference_box(ui, Some("VPN"), p, |ui| {
            crate::widgets::checkbox(ui, &mut s.vpn_check, "Show Whether Downloads Go Through a VPN");
            ui.indent("vpn_check", |ui| {
                ui.label(
                    RichText::new("The VPN item next to Help in the menu bar (in the toolbar on macOS) and a shield in the status bar show whether the connections to your servers go through a VPN. Checked every few seconds.")
                        .small()
                        .color(p.secondary),
                );
            });
            ui.add_space(6.0);
            crate::widgets::checkbox(ui, &mut s.vpn_only, "Kill Switch: Only Download Through a VPN")
                .on_hover_text("No download starts while the VPN is not connected; with it connected, downloads go through it alone");
            ui.indent("vpn_only", |ui| {
                ui.add_enabled_ui(s.vpn_only, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Connection:");
                        let selected = if s.vpn_interface.is_empty() {
                            "Any VPN".to_string()
                        } else {
                            interfaces.iter().find(|i| i.is_named(&s.vpn_interface)).map_or_else(|| format!("{} (not connected)", s.vpn_interface), |i| i.label())
                        };
                        egui::ComboBox::from_id_salt("vpn-interface").selected_text(selected).width(300.0).show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.vpn_interface, String::new(), "Any VPN");
                            for i in &interfaces {
                                let text = if i.is_vpn { format!("{}  –  VPN", i.label()) } else { i.label() };
                                ui.selectable_value(&mut s.vpn_interface, i.name.clone(), text);
                            }
                        });
                        refresh = ui.button("Refresh").on_hover_text("Look for network connections again").clicked();
                    });
                    ui.label(
                        RichText::new("Connections are tied to this network connection. While it is not connected, downloads wait, so nothing goes out over your normal connection.")
                            .small()
                            .color(p.secondary),
                    );
                });
            });
        });
        if refresh {
            self.interfaces = Some(engine.network_interfaces());
        }

        // What the engine found with the saved settings.
        if snapshot.vpn.state != VpnState::Off {
            ui.add_space(10.0);
            let color = match snapshot.vpn.state {
                VpnState::Protected => p.green,
                VpnState::Exposed => p.orange,
                VpnState::Blocked => p.red,
                _ => p.secondary,
            };
            ui.label(RichText::new(&snapshot.vpn.summary).color(color));
            for line in &snapshot.vpn.details {
                ui.label(RichText::new(line).small().color(p.secondary));
            }
        }

        ui.add_space(10.0);
        preference_box(ui, Some("Network Connections"), p, |ui| {
            if interfaces.is_empty() {
                ui.label(RichText::new("None found").color(p.secondary));
            }
            // Fixed columns that cut long names short: Windows adapter names and IPv6 addresses would
            // otherwise widen the sheet past the window.
            let width = ui.available_width();
            let tag_width = 30.0;
            let name_width = ((width - tag_width) * 0.55).max(80.0);
            let address_width = (width - tag_width - name_width - 16.0).max(60.0);
            for i in &interfaces {
                let addresses: Vec<String> = i.addresses.iter().map(ToString::to_string).collect();
                let addresses = addresses.join(", ");
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let column = |ui: &mut Ui, w: f32, text: RichText, help: &str| {
                        ui.allocate_ui_with_layout(vec2(w, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_width(w);
                            ui.add(egui::Label::new(text).truncate().show_tooltip_when_elided(false)).on_hover_text(help);
                        });
                    };
                    column(ui, name_width, RichText::new(i.label()), &i.label());
                    column(ui, address_width, RichText::new(&addresses).small().color(p.secondary), &addresses.replace(", ", "\n"));
                    if i.is_vpn {
                        ui.label(RichText::new("VPN").small().color(p.green));
                    }
                });
            }
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new("Whether a connection is a VPN is told from its kind and name (WireGuard, OpenVPN, tunnels). Looking up server names (DNS) goes the way the system sends it.")
                .small()
                .color(p.secondary),
        );
    }

    // MARK: - View

    fn view_pane(&mut self, ui: &mut Ui, p: &Palette) {
        preference_box(ui, Some("Appearance"), p, |ui| {
            egui::Grid::new("view").num_columns(2).min_col_width(146.0).spacing(vec2(10.0, 10.0)).show(ui, |ui| {
                form_label(ui, "Mode:", 140.0);
                segmented(ui, &mut self.appearance, &[(Appearance::System, "System"), (Appearance::Light, "Light"), (Appearance::Dark, "Dark")]);
                ui.end_row();
            });
        });
        ui.add_space(12.0);
        ui.label(RichText::new("System follows the light or dark mode of the operating system, also when it changes.").color(p.secondary));
    }

    // MARK: - Advanced

    fn advanced_pane(&mut self, ui: &mut Ui, p: &Palette) {
        let s = &mut self.draft;
        ui.columns(2, |cols| {
            preference_box(&mut cols[0], Some("Smart Downloading"), p, |ui| {
                crate::widgets::checkbox(ui, &mut s.smart_downloading, RichText::new("Smart Downloading").font(crate::theme::bold(13.0)));
                ui.indent("smart", |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for line in ["Minimizes download size", "Verification and Repair", "Join and Extract archives", "Cleanup of junk files", "Move to desired location"] {
                        ui.label(format!("• {line}"));
                    }
                    ui.add_space(4.0);
                    crate::widgets::checkbox(ui, &mut s.post_processing_automatic, "Automatically Start Processing");
                    crate::widgets::checkbox(ui, &mut s.low_priority_post_processing, "Low CPU Priority Processing");
                    crate::widgets::checkbox(ui, &mut s.recursive_extraction, "Recursive Extraction");
                    crate::widgets::checkbox(ui, &mut s.smart_check, "Skip PAR2 check if not damaged");
                });
                crate::widgets::checkbox(ui, &mut s.skip_sample_files, "Do Not Download Video Samples");
            });
            preference_box(&mut cols[1], Some("Automatic Pause Downloads"), p, |ui| {
                crate::widgets::checkbox(ui, &mut s.pause_added_downloads, "Pause All Added Downloads");
                crate::widgets::checkbox(ui, &mut s.pause_password_protected, "With password");
            });
            cols[1].add_space(10.0);
            preference_box(&mut cols[1], Some("Other tweaks"), p, |ui| {
                crate::widgets::checkbox(ui, &mut s.no_folder_for_one_file_result, "Don't Create Folder For One File");
                crate::widgets::checkbox(ui, &mut s.delete_nzb_after_add, "Delete NZB File After Add");
                crate::widgets::checkbox(ui, &mut s.auto_remove_completed, "Auto Remove Completed");
                crate::widgets::checkbox(ui, &mut s.prevent_sleep_while_downloading, "Prevent Sleep While Downloading");
            });
        });
    }
}
