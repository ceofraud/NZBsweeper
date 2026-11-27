//! NZBsweeper desktop app: the egui frontend for Linux, Windows and macOS.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod dialogs;
mod format;
mod icon;
mod ipc;
#[cfg(target_os = "macos")]
mod native_menu;
mod platform;
mod prefs;
mod sheets;
mod theme;
mod widgets;

use std::sync::mpsc;

use eframe::egui;
use sweeper_core::{Engine, EngineEvent, JobState};

use crate::app::{App, Incoming};

/// Matches the Linux .desktop file name (Wayland and X11 match windows to it by this id) and the
/// macOS bundle identifier.
const APP_ID: &str = "com.ceofraud.nzbsweeper";

/// Files and links from the command line (and from the OS when an .nzb is opened with the app).
fn arguments() -> Vec<Incoming> {
    std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("-psn_") && !a.starts_with("--"))
        .map(|a| {
            let lower = a.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                Incoming::Url(a)
            } else {
                // A running instance resolves relative paths against its own working directory.
                let path = std::path::PathBuf::from(&a);
                Incoming::Path(std::path::absolute(&path).unwrap_or(path))
            }
        })
        .collect()
}

fn notify(event: &EngineEvent) {
    let EngineEvent::JobFinished(job) = event;
    let (title, body) = if job.state == JobState::Done {
        ("Download finished".to_string(), job.title.clone())
    } else {
        ("Download failed".to_string(), format!("{}: {}", job.title, job.status_text))
    };
    std::thread::spawn(move || {
        // Without this, mac-notification-sys looks up an app called "use_default" with AppleScript
        // and macOS asks the user "Where is use_default?". Tell it who we are. Only the first call
        // takes effect; later ones return an error that is fine to ignore.
        #[cfg(target_os = "macos")]
        let _ = notify_rust::set_application("com.ceofraud.nzbsweeper");
        let _ = notify_rust::Notification::new().appname("NZBsweeper").summary(&title).body(&body).show();
    });
}

fn icon() -> egui::IconData {
    let size = 256;
    egui::IconData { rgba: icon::rgba(size, icon::Plate::Disc), width: size, height: size }
}

/// `--version`: the version and where the post-processing tools were found, so a packaged install
/// can be checked from a shell (the Windows release build has no console, so redirect its output).
fn print_version() {
    let tools = sweeper_core::tools::ExternalTools::discover();
    let show = |p: &Option<std::path::PathBuf>| p.as_ref().map_or("not found".to_string(), |p| p.display().to_string());
    println!("NZBsweeper {}", env!("CARGO_PKG_VERSION"));
    println!("par2: {}", show(&tools.par2));
    println!("7-Zip: {}", show(&tools.seven_zip));
    println!("unrar: {}", show(&tools.unrar));
}

fn main() -> eframe::Result {
    if std::env::args().skip(1).any(|a| a == "--version" || a == "-V") {
        print_version();
        return Ok(());
    }
    let items = arguments();
    let support = sweeper_core::paths::support_directory();
    if ipc::forward(&support, &items) {
        return Ok(());
    }
    let (sender, incoming) = mpsc::channel();
    let waker = ipc::listen(&support, sender.clone());
    for item in items {
        let _ = sender.send(item);
    }

    let engine = Engine::new(Some(support.clone()));
    engine.add_event_handler(notify);
    engine.start();

    #[cfg(target_os = "linux")]
    platform::install_desktop_entry(APP_ID);

    let viewport = egui::ViewportBuilder::default()
        .with_title("NZBsweeper")
        .with_app_id(APP_ID)
        .with_inner_size([900.0, 560.0])
        .with_min_inner_size([640.0, 400.0])
        .with_drag_and_drop(true)
        // macOS: the toolbar sits in the title bar (see App::toolbar).
        .with_fullsize_content_view(cfg!(target_os = "macos"))
        .with_titlebar_shown(!cfg!(target_os = "macos"))
        .with_title_shown(!cfg!(target_os = "macos"))
        // macOS takes the Dock icon from the bundle's NZBsweeper.icns, as the SwiftUI app does. A window icon
        // would replace it at runtime, and no icon at all gets eframe's egui logo; an empty one means neither.
        .with_icon(if cfg!(target_os = "macos") { egui::IconData::default() } else { icon() });
    let options = eframe::NativeOptions {
        viewport,
        persist_window: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        "NZBsweeper",
        options,
        Box::new(move |cc| {
            *waker.lock().unwrap() = Some(cc.egui_ctx.clone());
            Ok(Box::new(App::new(cc, engine, incoming)))
        }),
    );
    ipc::release(&support);
    result
}
