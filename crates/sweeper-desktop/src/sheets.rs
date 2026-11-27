//! The scheduler and download-groups sheets. Both edit a draft; Save applies it.

use std::collections::BTreeSet;

use eframe::egui::{self, Color32, RichText, Ui, vec2};
use sweeper_core::{DownloadGroup, Engine, JobPriority, SchedulerAction, SchedulerSettings};
use uuid::Uuid;

use crate::dialogs::{sheet, sheet_buttons, sheet_header};
use crate::prefs::folder_row;
use crate::theme::{Palette, palette_color, parse_hex, to_hex};
use crate::widgets::{pill_widget, section_title};

pub struct SchedulerState {
    scheduler: SchedulerSettings,
}

const DAYS: [(u8, &str); 7] = [(2, "Monday"), (3, "Tuesday"), (4, "Wednesday"), (5, "Thursday"), (6, "Friday"), (7, "Saturday"), (1, "Sunday")];

fn presets() -> [(&'static str, BTreeSet<u8>); 3] {
    [("All Days", (1..=7).collect()), ("Weekdays", [2, 3, 4, 5, 6].into()), ("Weekend", [1, 7].into())]
}

/// Hours and minutes of a time of day kept as minutes after midnight.
fn time_field(ui: &mut Ui, label: &str, minutes: &mut i64) {
    ui.label(label);
    let mut h = *minutes / 60;
    let mut m = *minutes % 60;
    let hours = ui.add(egui::DragValue::new(&mut h).range(0..=23).custom_formatter(|v, _| format!("{v:02}")));
    ui.label(":");
    let mins = ui.add(egui::DragValue::new(&mut m).range(0..=59).custom_formatter(|v, _| format!("{v:02}")));
    if hours.changed() || mins.changed() {
        *minutes = h * 60 + m;
    }
}

impl SchedulerState {
    pub fn new(scheduler: SchedulerSettings) -> Self {
        SchedulerState { scheduler }
    }

    pub fn show(&mut self, ctx: &egui::Context, engine: &Engine, p: &Palette) -> bool {
        let s = &mut self.scheduler;
        let ((cancel, save), escape) = sheet(ctx, "scheduler", vec2(560.0, 440.0), |ui| {
            sheet_header(ui, "Scheduler", "Specify moments when to limit or stop downloads", p);
            ui.add_space(6.0);
            crate::widgets::checkbox(ui, &mut s.enabled, "Enable scheduler");
            ui.add_space(6.0);
            ui.add_enabled_ui(s.enabled, |ui| {
                section_title(ui, "Days");
                ui.indent("days", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Presets:");
                        let current = presets().iter().find(|(_, days)| *days == s.weekdays).map_or("Custom", |(name, _)| *name);
                        egui::ComboBox::from_id_salt("preset").selected_text(current).show_ui(ui, |ui| {
                            let _ = ui.selectable_label(current == "Custom", "Custom");
                            for (name, days) in presets() {
                                if ui.selectable_label(current == name, name).clicked() {
                                    s.weekdays = days;
                                }
                            }
                        });
                    });
                    egui::Grid::new("weekdays").num_columns(4).spacing(vec2(18.0, 6.0)).show(ui, |ui| {
                        for (i, (day, name)) in DAYS.iter().enumerate() {
                            let mut on = s.weekdays.contains(day);
                            if crate::widgets::checkbox(ui, &mut on, *name).changed() {
                                if on {
                                    s.weekdays.insert(*day);
                                } else {
                                    s.weekdays.remove(day);
                                }
                            }
                            if i == 3 {
                                ui.end_row();
                            }
                        }
                        ui.end_row();
                    });
                });
                ui.add_space(8.0);
                section_title(ui, "Time of Day");
                ui.indent("time", |ui| {
                    ui.horizontal(|ui| {
                        time_field(ui, "From:", &mut s.from_minutes);
                        ui.add_space(24.0);
                        time_field(ui, "To:", &mut s.to_minutes);
                    });
                });
                ui.add_space(8.0);
                section_title(ui, "Limit");
                ui.indent("limit", |ui| {
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut s.action, SchedulerAction::SpeedLimit, "Enable Speed Limit:");
                        ui.add_enabled(s.action == SchedulerAction::SpeedLimit, egui::DragValue::new(&mut s.speed_limit_kb).range(0..=1_000_000).speed(10.0));
                        ui.label(RichText::new("KB/s").color(p.secondary));
                    });
                    ui.radio_value(&mut s.action, SchedulerAction::Pause, "Pause All Transfers");
                });
            });
            ui.add_space(12.0);
            sheet_buttons(ui, "Save")
        });
        if save {
            let scheduler = self.scheduler.clone();
            engine.update_settings(|settings| settings.scheduler = scheduler);
            return false;
        }
        !(cancel || escape)
    }
}

pub struct GroupsState {
    groups: Vec<DownloadGroup>,
    selection: Option<Uuid>,
}

fn group_display_color(group: &DownloadGroup) -> Color32 {
    group.color.as_deref().and_then(parse_hex).unwrap_or_else(|| palette_color(&group.name))
}

/// An optional whole number typed into a text field; empty means none.
fn optional_number(ui: &mut Ui, value: &mut Option<i64>, id: &str) {
    let key = egui::Id::unique(id);
    let mut text = ui.data_mut(|d| d.get_temp::<String>(key)).unwrap_or_else(|| value.map(|v| v.to_string()).unwrap_or_default());
    let response = ui.add(egui::TextEdit::singleline(&mut text).hint_text("None").desired_width(70.0));
    if response.changed() {
        *value = text.trim().parse().ok();
    }
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(key, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(key));
    }
}

impl GroupsState {
    pub fn new(groups: Vec<DownloadGroup>) -> Self {
        let selection = groups.first().map(|g| g.id);
        GroupsState { groups, selection }
    }

    fn unique_name(&self, base: &str) -> String {
        let mut name = base.to_string();
        let mut n = 2;
        while self.groups.iter().any(|g| g.name.eq_ignore_ascii_case(&name)) {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }

    pub fn show(&mut self, ctx: &egui::Context, engine: &Engine, p: &Palette) -> bool {
        let default_folder = engine.settings().completed_folder;
        let ((cancel, save), escape) = sheet(ctx, "groups", vec2(720.0, 500.0), |ui| {
            sheet_header(ui, "Download groups", "Group downloads and move to specific location", p);
            ui.add_space(8.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(220.0);
                    egui::Frame::new().fill(p.row).stroke(egui::Stroke::new(1.0, crate::widgets::with_alpha(p.text, 0.15))).show(ui, |ui| {
                        ui.set_min_size(vec2(218.0, 330.0));
                        let list = ui.min_rect();
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, group) in self.groups.iter_mut().enumerate() {
                            let selected = self.selection == Some(group.id);
                            let fill = if selected { p.selection } else if i % 2 == 0 { p.row } else { p.row_alt };
                            egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
                                ui.set_width(206.0);
                                ui.horizontal(|ui| {
                                    pill_widget(ui, group_display_color(group), vec2(26.0, 14.0));
                                    let color = if selected { p.selection_text } else { p.text };
                                    let name = egui::TextEdit::singleline(&mut group.name).frame(egui::Frame::NONE).text_color(color).desired_width(150.0);
                                    let response = ui.add(name);
                                    if response.gained_focus() || response.clicked() {
                                        self.selection = Some(group.id);
                                    }
                                });
                            });
                        }
                        // Empty stripes fill the rest of the list.
                        let mut y = ui.cursor().top();
                        let mut i = self.groups.len();
                        while y < list.bottom() {
                            let h = 26.0f32.min(list.bottom() - y);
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
                            let mut group = DownloadGroup::new(&self.unique_name("New Group"));
                            group.color = Some(to_hex(palette_color(&self.groups.len().to_string())));
                            self.selection = Some(group.id);
                            self.groups.push(group);
                        }
                        if ui.add_enabled(self.selection.is_some(), egui::Button::new(" − ")).on_hover_text("Remove").clicked() {
                            self.groups.retain(|g| Some(g.id) != self.selection);
                            self.selection = self.groups.first().map(|g| g.id);
                        }
                    });
                });
                ui.add_space(12.0);
                let Some(group) = self.selection.and_then(|id| self.groups.iter_mut().find(|g| g.id == id)) else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(120.0);
                        ui.label(RichText::new("No Group Selected").size(16.0));
                        ui.label(RichText::new("Add a group with the + button, e.g. TV Shows or Movies.").color(p.secondary));
                    });
                    return;
                };
                ui.vertical(|ui| group_editor(ui, group, &default_folder, p));
            });
            ui.add_space(10.0);
            sheet_buttons(ui, "Save")
        });
        if save {
            // Names identify groups on jobs: no blanks, no two the same.
            let mut seen = std::collections::HashSet::new();
            let cleaned: Vec<DownloadGroup> = self
                .groups
                .iter()
                .cloned()
                .map(|mut g| {
                    let name = if g.name.trim().is_empty() { "New Group".to_string() } else { g.name.trim().to_string() };
                    let mut candidate = name.clone();
                    let mut n = 2;
                    while !seen.insert(candidate.to_lowercase()) {
                        candidate = format!("{name} {n}");
                        n += 1;
                    }
                    g.name = candidate;
                    g
                })
                .collect();
            engine.update_groups(cleaned);
            return false;
        }
        !(cancel || escape)
    }
}

fn group_editor(ui: &mut Ui, group: &mut DownloadGroup, default_folder: &std::path::Path, p: &Palette) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Processing Options").size(13.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let color = group_display_color(group);
            let mut rgb = [color.r(), color.g(), color.b()];
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                group.color = Some(to_hex(Color32::from_rgb(rgb[0], rgb[1], rgb[2])));
            }
            ui.label("Color:");
        });
    });
    ui.separator();
    ui.horizontal(|ui| {
        let mut moves = group.move_completed_to.is_some();
        if crate::widgets::checkbox(ui, &mut moves, "Move Completed To:").changed() {
            group.move_completed_to = moves.then(|| default_folder.to_path_buf());
        }
        let mut folder = group.move_completed_to.clone().unwrap_or_else(|| default_folder.to_path_buf());
        if folder_row(ui, &mut folder, moves) {
            group.move_completed_to = Some(folder);
        }
    });
    crate::widgets::checkbox(ui, &mut group.cleanup, "Cleanup After Download");
    ui.add_space(8.0);
    section_title(ui, "Priority and scheduling");
    ui.horizontal(|ui| {
        ui.label("Download Priority");
        egui::ComboBox::from_id_salt("group-priority").selected_text(group.priority.label()).show_ui(ui, |ui| {
            for priority in JobPriority::ALL {
                ui.selectable_value(&mut group.priority, priority, priority.label());
            }
        });
    });
    ui.add_space(8.0);
    crate::widgets::checkbox(ui, &mut group.auto_assign, "Auto Assign Group to NZBs Matching:");
    ui.separator();
    ui.add_enabled_ui(group.auto_assign, |ui| {
        egui::Grid::new("group-rules").num_columns(2).min_col_width(104.0).spacing(vec2(8.0, 8.0)).show(ui, |ui| {
            crate::widgets::form_label(ui, "Name includes:", 100.0);
            ui.add(egui::TextEdit::singleline(&mut group.name_includes).hint_text(r"TV or /S\d+E\d+/").desired_width(260.0));
            ui.end_row();
            crate::widgets::form_label(ui, "Name excludes:", 100.0);
            ui.add(egui::TextEdit::singleline(&mut group.name_excludes).hint_text("Optional").desired_width(260.0));
            ui.end_row();
            crate::widgets::form_label(ui, "Size (MB):", 100.0);
            ui.horizontal(|ui| {
                ui.label("Min");
                optional_number(ui, &mut group.min_size_mb, &format!("min-{}", group.id));
                ui.label("Max");
                optional_number(ui, &mut group.max_size_mb, &format!("max-{}", group.id));
            });
            ui.end_row();
        });
    });
    ui.label(
        RichText::new("NZBs join the first group whose rules match when they are added. A group named by the NZB or the remote API always wins.")
            .small()
            .color(p.secondary),
    );
}
