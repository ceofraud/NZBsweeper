//! macOS: the app's menus in the system menu bar (elsewhere the app draws a menu bar in the
//! window), and an sRGB window.

use std::sync::mpsc::{self, Receiver};

use eframe::egui;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use sweeper_core::SortKey;

use crate::app::Command;

const COMMANDS: &[(&str, Command)] = &[
    ("open", Command::OpenNzb),
    ("pause-all", Command::PauseAll),
    ("resume-all", Command::ResumeAll),
    ("sort-age", Command::Sort(SortKey::Age)),
    ("sort-size", Command::Sort(SortKey::Size)),
    ("sort-name", Command::Sort(SortKey::Name)),
    ("sort-remaining", Command::Sort(SortKey::Remaining)),
    ("clear-finished", Command::ClearFinished),
    ("cancel-all", Command::CancelAll),
    ("remove", Command::Remove),
    ("toggle-files", Command::ToggleView(0)),
    ("toggle-filter", Command::ToggleView(1)),
    ("toggle-stats", Command::ToggleView(2)),
    ("toggle-info", Command::ToggleView(3)),
    ("toolbar-menu", Command::ToolbarMenu),
    ("settings", Command::Settings),
    ("scheduler", Command::Scheduler),
    ("groups", Command::Groups),
    ("support", Command::Support),
];

pub struct NativeMenu {
    /// The menu lives as long as the app; dropping it would empty the menu bar.
    _menu: Menu,
    cancel_all: MenuItem,
    remove: MenuItem,
    commands: Receiver<Command>,
}

fn cmd(code: Code) -> Option<Accelerator> {
    Some(Accelerator::new(Some(Modifiers::SUPER), code))
}

fn item(id: &str, text: &str, accelerator: Option<Accelerator>) -> MenuItem {
    MenuItem::with_id(id, text, true, accelerator)
}

impl NativeMenu {
    /// Installs the menu bar. Call after the app finished launching: winit sets its
    /// own menu then.
    pub fn install(ctx: &egui::Context) -> NativeMenu {
        let separator = PredefinedMenuItem::separator;
        let app = Submenu::new("NZBsweeper", true);
        let _ = app.append_items(&[
            &PredefinedMenuItem::about(Some("About NZBsweeper"), None),
            &separator(),
            &item("settings", "Settings…", cmd(Code::Comma)),
            &separator(),
            &PredefinedMenuItem::services(None),
            &separator(),
            &PredefinedMenuItem::hide(Some("Hide NZBsweeper")),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &separator(),
            &PredefinedMenuItem::quit(Some("Quit NZBsweeper")),
        ]);

        let sort = Submenu::new("Sort Queue", true);
        let _ = sort.append_items(&[
            &item("sort-age", "Age", None),
            &item("sort-size", "Size", None),
            &item("sort-name", "Name", None),
            &item("sort-remaining", "Remaining", None),
        ]);
        let cancel_all = item("cancel-all", "Cancel All", cmd(Code::KeyK));
        let transfers = Submenu::new("Transfers", true);
        let _ = transfers.append_items(&[
            &item("open", "Open NZB File...", cmd(Code::KeyO)),
            &separator(),
            &item("pause-all", "Pause All", cmd(Code::KeyP)),
            &item("resume-all", "Resume All Paused", cmd(Code::KeyR)),
            &separator(),
            &sort,
            &separator(),
            &item("clear-finished", "Clear Finished", cmd(Code::KeyE)),
            &cancel_all,
        ]);

        // ⌫ and ⌘⌫ stay with the window (App::handle_input): as key equivalents they would also fire
        // while typing in a text field.
        let remove = item("remove", "Remove", None);
        let edit = Submenu::new("Edit", true);
        let _ = edit.append_items(&[&item("clear-finished", "Delete Finished", None), &remove]);

        let view = Submenu::new("View", true);
        let _ = view.append_items(&[
            &item("toggle-files", "Toggle Filelist", cmd(Code::KeyD)),
            &item("toggle-filter", "Toggle Filter Bar", cmd(Code::KeyI)),
            &item("toggle-stats", "Toggle Stats Bar", cmd(Code::KeyS)),
            &item("toggle-info", "Toggle Info Panel", cmd(Code::KeyJ)),
            &separator(),
            &PredefinedMenuItem::fullscreen(Some("Enter Full Screen")),
            &item("toolbar-menu", "Hamburger menu", cmd(Code::KeyB)),
        ]);

        let window = Submenu::new("Window", true);
        let _ = window.append_items(&[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::maximize(Some("Zoom")),
            &separator(),
            &item("settings", "Preferences", cmd(Code::Comma)),
            &item("scheduler", "Scheduler", cmd(Code::KeyY)),
            &item("groups", "Groups", cmd(Code::KeyG)),
            &separator(),
            &PredefinedMenuItem::bring_all_to_front(None),
        ]);

        let help = Submenu::new("Help", true);
        // Without ⌘?: muda can only bind ⇧⌘/, which AppKit shows differently.
        let _ = help.append(&item("support", "NZBsweeper Support", None));

        let menu = Menu::new();
        let _ = menu.append_items(&[&app, &transfers, &edit, &view, &window, &help]);
        menu.init_for_nsapp();
        window.set_as_windows_menu_for_nsapp();
        help.set_as_help_menu_for_nsapp();
        add_symbols();

        let (sender, commands) = mpsc::channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some((_, command)) = COMMANDS.iter().find(|(id, _)| event.id == *id) {
                let _ = sender.send(*command);
                ctx.request_repaint();
            }
        }));
        NativeMenu { _menu: menu, cancel_all, remove, commands }
    }

    /// The commands chosen since the last call; items that cannot apply are greyed out first.
    pub fn poll(&self, can_cancel_all: bool, can_remove: bool) -> Vec<Command> {
        if self.cancel_all.is_enabled() != can_cancel_all {
            self.cancel_all.set_enabled(can_cancel_all);
        }
        if self.remove.is_enabled() != can_remove {
            self.remove.set_enabled(can_remove);
        }
        self.commands.try_iter().collect()
    }
}

/// The SF Symbols of the menu items, by title: the icons the menu bar of Linux and Windows draws
/// (App::menu_bar), as the SwiftUI app shows them. The system's own items keep what AppKit gives them.
const SYMBOLS: &[(&str, &str)] = &[
    ("Settings…", "gear"),
    ("Open NZB File...", "folder"),
    ("Pause All", "pause"),
    ("Resume All Paused", "arrow.clockwise"),
    ("Sort Queue", "arrow.up.arrow.down"),
    ("Clear Finished", "trash"),
    ("Cancel All", "xmark"),
    ("Delete Finished", "trash"),
    ("Remove", "xmark.square"),
    ("Toggle Filelist", "doc"),
    ("Toggle Filter Bar", "magnifyingglass"),
    ("Toggle Stats Bar", "chart.bar"),
    ("Toggle Info Panel", "info.circle"),
    ("Hamburger menu", "line.3.horizontal"),
    ("Preferences", "gear"),
    ("Scheduler", "clock"),
    ("Groups", "tag"),
    ("NZBsweeper Support", "questionmark.circle"),
];

/// Gives the menu items their icons; muda only takes bitmaps, so this sets the symbols on the AppKit menu.
fn add_symbols() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage, NSMenu};
    use objc2_foundation::NSString;

    fn walk(menu: &NSMenu) {
        for item in menu.itemArray().iter() {
            let title = item.title().to_string();
            if let Some((_, symbol)) = SYMBOLS.iter().find(|(t, _)| *t == title)
                && let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), None)
            {
                item.setImage(Some(&image));
            }
            if let Some(submenu) = item.submenu() {
                walk(&submenu);
            }
        }
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    if let Some(menu) = NSApplication::sharedApplication(mtm).mainMenu() {
        walk(&menu);
    }
}

/// Draws the window in sRGB, as AppKit apps are: without it the window server takes egui's colors
/// as the display's own (Display P3 on recent Macs), and every color comes out more saturated.
pub fn use_srgb() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSColorSpace};
    let Some(mtm) = MainThreadMarker::new() else { return };
    let srgb = NSColorSpace::sRGBColorSpace();
    for window in NSApplication::sharedApplication(mtm).windows().iter() {
        window.setColorSpace(Some(&srgb));
    }
}
