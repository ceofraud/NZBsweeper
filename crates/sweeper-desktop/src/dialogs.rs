//! Modal dialogs: alerts, confirmations, the archive password, new group, speed limit, about, and the
//! preferences, scheduler and groups sheets.

use eframe::egui::{self, Id, RichText, Ui};
use sweeper_core::{Engine, Snapshot};
use uuid::Uuid;

use crate::prefs::PrefsState;
use crate::sheets::{GroupsState, SchedulerState};
use crate::theme::Palette;

pub struct Alert {
    pub title: String,
    pub message: String,
}

#[derive(Default)]
pub struct Dialogs {
    pub alerts: Vec<Alert>,
    pub confirm_cancel_all: bool,
    pub confirm_cancel_job: Option<(Uuid, String)>,
    /// Job, its title, the password typed so far.
    pub password: Option<(Uuid, String, String)>,
    /// Job, the group name typed so far.
    pub new_group: Option<(Uuid, String)>,
    pub about: bool,
    pub speed_limit: Option<u32>,
    pub prefs: Option<PrefsState>,
    pub scheduler: Option<SchedulerState>,
    pub groups: Option<GroupsState>,
}

/// The title block every sheet starts with: a name and what it is for.
pub fn sheet_header(ui: &mut Ui, title: &str, subtitle: &str, p: &Palette) {
    ui.label(RichText::new(title).size(15.0).color(p.text));
    ui.label(RichText::new(subtitle).color(p.text));
    ui.add_space(4.0);
    ui.separator();
}

/// Buttons right-aligned in one row of their own height. A plain right-to-left layout takes all the
/// height left in a dialog and centers its buttons in it, which floated them mid-sheet.
pub fn button_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = egui::vec2(ui.available_width(), 28.0);
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), add).inner
}

/// Cancel and a default button at the bottom right. Returns (cancelled, confirmed).
pub fn sheet_buttons(ui: &mut Ui, confirm: &str) -> (bool, bool) {
    let mut result = (false, false);
    button_row(ui, |ui| {
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter)) && ui.memory(|m| m.focused().is_none());
        // The default button is blue, as on macOS.
        let p = crate::theme::palette_ui(ui);
        let default = egui::Button::new(RichText::new(confirm).color(egui::Color32::WHITE)).fill(p.accent).min_size(egui::vec2(80.0, 24.0));
        if ui.add(default).clicked() || enter {
            result.1 = true;
        }
        if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(80.0, 24.0))).clicked() {
            result.0 = true;
        }
    });
    result
}

/// The remove question: the explanation, then "Yes and delete files", "Yes" and "No" as full-width
/// buttons. Returns None while open, Some(None) for No, Some(Some(delete_files)) for the two yeses.
/// Enter answers nothing, so deleting files always takes a click.
fn remove_question(ui: &mut Ui, question: &str, what: &str, p: &Palette) -> Option<Option<bool>> {
    ui.label(RichText::new(question).font(crate::theme::bold(13.0)).color(p.text));
    ui.add_space(4.0);
    ui.label(format!("Choose “Yes” to remove the {what} from the queue.\nUse “Yes and delete files” to delete downloaded files as well."));
    ui.add_space(10.0);
    // Sized rather than given a min size, which centers the label as in an alert.
    let size = egui::vec2(ui.available_width(), 26.0);
    let wide = |text: RichText| egui::Button::new(text).corner_radius(egui::CornerRadius::same(8));
    let mut answer = None;
    if ui.add_sized(size, wide(RichText::new("Yes and delete files").color(egui::Color32::WHITE)).fill(p.accent)).clicked() {
        answer = Some(Some(true));
    }
    if ui.add_sized(size, wide(RichText::new("Yes"))).clicked() {
        answer = Some(Some(false));
    }
    if ui.add_sized(size, wide(RichText::new("No"))).clicked() {
        answer = Some(None);
    }
    answer
}

/// A modal of a fixed size that never grows past the window.
pub fn sheet<R>(ctx: &egui::Context, id: &str, size: egui::Vec2, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let screen = ctx.content_rect().size();
    let size = egui::vec2(size.x.min(screen.x - 32.0), size.y.min(screen.y - 32.0));
    // White sheets; the pane boxes inside them are light gray.
    let fill = crate::theme::palette(ctx).row;
    let frame = egui::Frame::popup(&ctx.global_style()).fill(fill).inner_margin(egui::Margin::same(20));
    let response = egui::Modal::new(Id::unique(id)).frame(frame).show(ctx, |ui| {
        ui.set_width(size.x);
        ui.set_max_height(size.y);
        add(ui)
    });
    let escape = response.should_close();
    (response.inner, escape)
}

impl Dialogs {
    pub fn any_open(&self) -> bool {
        !self.alerts.is_empty()
            || self.confirm_cancel_all
            || self.confirm_cancel_job.is_some()
            || self.password.is_some()
            || self.new_group.is_some()
            || self.about
            || self.speed_limit.is_some()
            || self.prefs.is_some()
            || self.scheduler.is_some()
            || self.groups.is_some()
    }

    pub fn open_preferences(&mut self, engine: &Engine) {
        self.prefs = Some(PrefsState::new(engine));
    }

    pub fn open_preferences_at(&mut self, engine: &Engine, pane: crate::prefs::Pane) {
        self.prefs = Some(PrefsState::new(engine).on(pane));
    }

    pub fn open_scheduler(&mut self, engine: &Engine) {
        self.scheduler = Some(SchedulerState::new(engine.settings().scheduler));
    }

    pub fn open_groups(&mut self, engine: &Engine) {
        self.groups = Some(GroupsState::new(engine.settings().groups));
    }

    pub fn open_speed_limit(&mut self, engine: &Engine) {
        let minutes = engine
            .settings()
            .speed_limit_until
            .map(|until| ((until - chrono::Utc::now()).num_minutes().max(1)) as u32)
            .unwrap_or(10);
        self.speed_limit = Some(minutes);
    }

    pub fn show(&mut self, ctx: &egui::Context, engine: &Engine, snapshot: &Snapshot, p: &Palette) {
        if let Some(state) = &mut self.prefs
            && !state.show(ctx, engine, snapshot, p) {
                self.prefs = None;
            }
        if let Some(state) = &mut self.scheduler
            && !state.show(ctx, engine, p) {
                self.scheduler = None;
            }
        if let Some(state) = &mut self.groups
            && !state.show(ctx, engine, p) {
                self.groups = None;
            }
        self.speed_limit_sheet(ctx, engine, p);
        self.small_dialogs(ctx, engine, snapshot, p);
    }

    fn small_dialogs(&mut self, ctx: &egui::Context, engine: &Engine, snapshot: &Snapshot, p: &Palette) {
        if let Some(alert) = self.alerts.first() {
            let (ok, escape) = sheet(ctx, "alert", egui::vec2(380.0, 200.0), |ui| {
                ui.label(RichText::new(&alert.title).strong());
                ui.label(&alert.message);
                ui.add_space(8.0);
                button_row(ui, |ui| ui.button("OK").clicked())
            });
            if ok || escape {
                self.alerts.remove(0);
            }
            return;
        }

        // Asks with three answers: remove and delete the files, only remove, or keep.
        if self.confirm_cancel_all {
            let active: Vec<Uuid> = snapshot.jobs.iter().filter(|j| !j.state.is_finished()).map(|j| j.id).collect();
            let what = if active.len() == 1 { "the unfinished transfer".to_string() } else { format!("all {} unfinished transfers", active.len()) };
            let (choice, escape) = sheet(ctx, "cancel-all", egui::vec2(300.0, 260.0), |ui| {
                remove_question(ui, &format!("Are you sure you want to remove {what}?"), "NZBs", p)
            });
            if let Some(Some(delete_files)) = choice {
                for id in active {
                    engine.remove(id, delete_files);
                }
            }
            if choice.is_some() || escape {
                self.confirm_cancel_all = false;
            }
        }

        if let Some((id, title)) = self.confirm_cancel_job.clone() {
            let (choice, escape) = sheet(ctx, "cancel-job", egui::vec2(300.0, 260.0), |ui| {
                remove_question(ui, &format!("Are you sure you want to remove “{title}”?"), "NZB", p)
            });
            if let Some(Some(delete_files)) = choice {
                engine.remove(id, delete_files);
            }
            if choice.is_some() || escape {
                self.confirm_cancel_job = None;
            }
        }

        if let Some((id, title, password)) = &mut self.password {
            let (choice, escape) = sheet(ctx, "password", egui::vec2(360.0, 180.0), |ui| {
                ui.label(RichText::new("Archive Password").strong());
                ui.label(RichText::new(format!("“{title}” contains password-protected archives.")).color(p.secondary));
                let field = ui.add(egui::TextEdit::singleline(password).password(true).hint_text("Password").desired_width(f32::INFINITY));
                field.request_focus();
                let submitted = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(6.0);
                button_row(ui, |ui| {
                    let extract = ui.add_enabled(!password.is_empty(), egui::Button::new("Extract")).clicked();
                    if extract || submitted && !password.is_empty() {
                        return Some(true);
                    }
                    ui.button("Cancel").clicked().then_some(false)
                })
            });
            if choice == Some(true) {
                engine.set_job_password(*id, password);
            }
            if choice.is_some() || escape {
                self.password = None;
            }
        }

        if let Some((id, name)) = &mut self.new_group {
            let (choice, escape) = sheet(ctx, "new-group", egui::vec2(320.0, 170.0), |ui| {
                ui.label(RichText::new("New Group").strong());
                ui.label(RichText::new("Downloads in a group share its color and can be shown on their own.").color(p.secondary));
                let field = ui.add(egui::TextEdit::singleline(name).hint_text("TV Shows").desired_width(f32::INFINITY));
                field.request_focus();
                let submitted = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                button_row(ui, |ui| {
                    if ui.button("Create").clicked() || submitted {
                        return Some(true);
                    }
                    ui.button("Cancel").clicked().then_some(false)
                })
            });
            if choice == Some(true) && !name.trim().is_empty() {
                engine.set_category(*id, Some(name.trim()));
            }
            if choice.is_some() || escape {
                self.new_group = None;
            }
        }

        if self.about {
            let (ok, escape) = sheet(ctx, "about", egui::vec2(340.0, 210.0), |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("NZBsweeper").size(20.0));
                    ui.label(format!("Version {} ({})", env!("CARGO_PKG_VERSION"), env!("NZBSWEEPER_COMMIT")));
                    ui.label(RichText::new("A Usenet downloader for Linux, Windows and macOS.").color(p.secondary));
                    ui.label(RichText::new("User interface: egui (eframe)").color(p.secondary));
                    ui.hyperlink("https://github.com/ceofraud/NZBsweeper");
                    ui.add_space(8.0);
                    ui.button("OK").clicked()
                })
                .inner
            });
            if ok || escape {
                self.about = false;
            }
        }
    }

    /// Speed limit settings: they apply right away.
    fn speed_limit_sheet(&mut self, ctx: &egui::Context, engine: &Engine, p: &Palette) {
        let Some(minutes) = &mut self.speed_limit else { return };
        let mut settings = engine.settings();
        let before = settings.clone();
        let (close, escape) = sheet(ctx, "speed-limit", egui::vec2(300.0, 260.0), |ui| {
            sheet_header(ui, "Speed Limit", "Applies right away", p);
            ui.add_space(4.0);
            crate::widgets::checkbox(ui, &mut settings.speed_limit_enabled, "Enable Speed Limit");
            // The popover: fields right after right-aligned labels, the countdown next to Close.
            ui.add_enabled_ui(settings.speed_limit_enabled, |ui| {
                ui.horizontal(|ui| {
                    crate::widgets::form_label(ui, "Speed (KB/s):", 110.0);
                    ui.add(egui::DragValue::new(&mut settings.speed_limit_kb).range(1..=1_000_000).speed(10.0));
                });
                let mut auto = settings.speed_limit_until.is_some();
                if crate::widgets::checkbox(ui, &mut auto, "Automatic Disable After").changed() {
                    settings.speed_limit_until = auto.then(|| chrono::Utc::now() + chrono::Duration::minutes(*minutes as i64));
                }
                ui.horizontal(|ui| {
                    crate::widgets::form_label(ui, "Minutes:", 110.0);
                    let changed = ui.add_enabled(auto, egui::DragValue::new(minutes).range(1..=1440).speed(1.0)).changed();
                    // Changing the minutes restarts the countdown from now.
                    if changed && settings.speed_limit_until.is_some() {
                        settings.speed_limit_until = Some(chrono::Utc::now() + chrono::Duration::minutes(*minutes as i64));
                    }
                });
            });
            ui.add_space(4.0);
            button_row(ui, |ui| {
                let close = ui.button("Close").clicked();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if let (Some(until), true) = (settings.speed_limit_until, settings.speed_limit_enabled) {
                        let left = (until - chrono::Utc::now()).num_minutes().max(0);
                        ui.label(RichText::new(format!("{left} minutes left")).small());
                    }
                });
                close
            })
        });
        if settings != before {
            engine.set_settings(settings);
        }
        if close || escape {
            self.speed_limit = None;
        }
    }
}
