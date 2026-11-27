//! Desktop integration that differs per OS: revealing files, folder names.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else if cfg!(windows) {
    "Show in Explorer"
} else {
    "Show in File Manager"
};

/// Shows `path` in the file manager, selected where the platform supports it.
pub fn reveal(path: &Path) {
    let result = if cfg!(target_os = "macos") {
        Command::new("open").arg("-R").arg(path).spawn().map(|_| ())
    } else if cfg!(windows) {
        reveal_windows(path)
    } else {
        // Most Linux file managers cannot select a file; open its folder instead.
        let folder = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        open::that_detached(folder)
    };
    if let Err(e) = result {
        eprintln!("could not reveal {}: {e}", path.display());
    }
}

/// Opens the folder itself in the file manager (made first if it is not there yet).
pub fn open_folder(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    if let Err(e) = open::that_detached(path) {
        eprintln!("could not open {}: {e}", path.display());
    }
}

/// `explorer /select,"C:\path"`. Explorer parses its own command line: given the whole argument in quotes,
/// as Rust writes `/select,C:\a b` when the path has a space, it ignores it and opens Documents. So the path
/// alone goes in quotes, with backslashes, and a path that is gone falls back to the nearest folder left.
#[cfg(windows)]
fn reveal_windows(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let path: PathBuf = path.components().collect();
    let mut target = path.as_path();
    while !target.exists() {
        match target.parent() {
            Some(parent) => target = parent,
            None => break,
        }
    }
    let text = target.as_os_str().to_string_lossy().replace('/', "\\");
    let mut command = Command::new("explorer");
    // Selected in its folder like Finder's Reveal; a stand-in folder is opened instead.
    if target == path.as_path() {
        command.raw_arg(format!("/select,\"{text}\""));
    } else {
        command.raw_arg(format!("\"{text}\""));
    }
    command.spawn().map(|_| ())
}

#[cfg(not(windows))]
fn reveal_windows(_path: &Path) -> std::io::Result<()> {
    unreachable!()
}

/// A file dialog owned by the main window where that needs saying: on Windows an unowned dialog opens
/// at the screen's top left, behind nothing in particular. macOS and the Linux portal place it well.
pub fn file_dialog() -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    #[cfg(windows)]
    if let Some(owner) = owner::get() {
        return dialog.set_parent(&owner);
    }
    dialog
}

/// Remembers the main window (see [`file_dialog`]); called with every frame, it only stores the first.
pub fn remember_main_window(_frame: &eframe::Frame) {
    #[cfg(windows)]
    owner::remember(_frame);
}

#[cfg(windows)]
mod owner {
    use std::num::NonZeroIsize;
    use std::sync::OnceLock;

    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };

    /// The main window's HWND, which lives as long as the app.
    static MAIN_WINDOW: OnceLock<NonZeroIsize> = OnceLock::new();

    pub struct Owner(NonZeroIsize);

    impl HasWindowHandle for Owner {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY: the main window outlives every dialog it owns.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(self.0))) })
        }
    }

    impl HasDisplayHandle for Owner {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(DisplayHandle::windows())
        }
    }

    pub fn remember(frame: &eframe::Frame) {
        if MAIN_WINDOW.get().is_none()
            && let Ok(handle) = frame.window_handle()
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            let _ = MAIN_WINDOW.set(win32.hwnd);
        }
    }

    pub fn get() -> Option<Owner> {
        MAIN_WINDOW.get().copied().map(Owner)
    }
}

/// `~/Downloads/Usenet` instead of `/home/me/Downloads/Usenet`.
pub fn tilde(path: &Path) -> String {
    let text = path.display().to_string();
    match std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        // Whole components only: `/home/me2` is not inside `/home/me`.
        Some(home) if !home.is_empty() && path.starts_with(&home) => {
            let home = home.to_string_lossy();
            format!("~{}", text.get(home.trim_end_matches(['/', '\\']).len()..).unwrap_or(""))
        }
        _ => text,
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn tilde_matches_whole_components() {
        let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else { return };
        let home = std::path::PathBuf::from(home);
        assert_eq!(super::tilde(&home.join("Downloads")), "~/Downloads");
        let sibling = format!("{}2/x", home.display());
        assert_eq!(super::tilde(std::path::Path::new(&sibling)), sibling);
    }
}

pub fn downloads_folder() -> PathBuf {
    sweeper_core::paths::default_folder("")
}

/// Keeps the theme in step with Windows' app mode (Settings > Personalization > Colors). winit reads it
/// once: the uxtheme call it uses keeps answering what the mode was at launch, so neither the window
/// nor its title bar followed a change. This reads the registry value instead, now and whenever it
/// changes, and hands it to the theme, which egui also passes on to the title bar (unless Settings > View
/// chooses light or dark).
#[cfg(windows)]
pub fn follow_windows_theme(ctx: &eframe::egui::Context) {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_QUERY_VALUE, REG_NOTIFY_CHANGE_LAST_SET, RRF_RT_REG_DWORD, RegCloseKey,
        RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW,
    };

    const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let subkey = wide(PERSONALIZE);
    let apply = move |ctx: &eframe::egui::Context| {
        let value = wide("AppsUseLightTheme");
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: the strings are NUL-terminated and `data` holds the DWORD that RRF_RT_REG_DWORD allows.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut data).cast(),
                &mut size,
            )
        };
        // Without the value (older Windows) the theme stays with what winit reports.
        if status == 0 {
            crate::theme::set_system_dark(ctx, data == 0);
        }
    };
    apply(ctx);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let path = wide(PERSONALIZE);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: `path` is NUL-terminated and `key` receives the opened handle, closed below.
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_NOTIFY | KEY_QUERY_VALUE, &mut key) } != 0 {
            return;
        }
        // Blocks until a value under the key changes (synchronous, so no event handle).
        while unsafe { RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, std::ptr::null_mut(), 0) } == 0 {
            apply(&ctx);
        }
        unsafe { RegCloseKey(key) };
    });
}

/// Keeps the theme in step with the desktop's light/dark preference, which winit does not report on
/// Linux: the XDG settings portal's `color-scheme` (GNOME, KDE), read now and on every change.
#[cfg(target_os = "linux")]
pub fn follow_linux_theme(ctx: &eframe::egui::Context) {
    use std::io::BufRead;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    // 1 means dark, 0 (no preference) and 2 light.
    let apply = crate::theme::set_system_dark;
    let current = Command::new("dbus-send")
        .args([
            "--session",
            "--reply-timeout=200",
            "--print-reply=literal",
            "--dest=org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings.Read",
            "string:org.freedesktop.appearance",
            "string:color-scheme",
        ])
        .output();
    // Without the portal the theme stays light (theme::install).
    let Ok(current) = current else { return };
    apply(ctx, String::from_utf8_lossy(&current.stdout).trim().ends_with("uint32 1"));

    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut command = Command::new("dbus-monitor");
        command
            .args([
                "--session",
                "type='signal',interface='org.freedesktop.portal.Settings',member='SettingChanged',\
                 arg0='org.freedesktop.appearance',arg1='color-scheme'",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // SAFETY: prctl is async-signal-safe. It ends dbus-monitor with the app (strictly, with this
        // thread, which lives as long as the app), so no monitor is left behind.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let Ok(mut child) = command.spawn() else { return };
        let Some(stdout) = child.stdout.take() else { return };
        // A change prints the signal with its arguments, the new value last: `variant uint32 1`.
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            let line = line.trim();
            if line.starts_with("variant") && line.contains("uint32") {
                apply(&ctx, line.ends_with("uint32 1"));
            }
        }
        let _ = child.wait();
    });
}

/// Gives the window its icon on Linux when the app was not installed from a package (a bare binary, a
/// development build, an AppImage without desktop integration). GNOME and other Wayland desktops take a
/// window's icon only from the .desktop file named after its app id, not from the window, so without one
/// the dock shows a generic icon. Writes the .desktop file and the icon to ~/.local/share, the same files
/// the .deb installs, unless a desktop file for the app is already installed elsewhere.
#[cfg(target_os = "linux")]
pub fn install_desktop_entry(app_id: &str) {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
    let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".local/share"));
    let file_name = format!("{app_id}.desktop");
    let data_dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let data_dirs = if data_dirs.is_empty() { "/usr/local/share:/usr/share".to_string() } else { data_dirs };
    if data_dirs.split(':').filter(|d| !d.is_empty()).any(|d| Path::new(d).join("applications").join(&file_name).exists()) {
        return;
    }
    // An AppImage runs from a temporary mount; the launcher has to start the AppImage itself.
    let Some(exe) = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok()) else { return };
    let exe = exe.to_string_lossy();
    let mut quoted = String::from("\"");
    for c in exe.chars() {
        match c {
            '"' | '`' | '$' | '\\' => quoted.extend(['\\', c]),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    // The packaged entry with this binary as its command. The .nzb file type is left to installed
    // packages, which also register the MIME type.
    let entry: String = include_str!("../../../packaging/linux/com.ceofraud.nzbsweeper.desktop")
        .lines()
        .filter(|l| !l.starts_with("MimeType="))
        .map(|l| if l.starts_with("Exec=") { format!("Exec={quoted} %F\n") } else { format!("{l}\n") })
        .collect();
    let write = |path: PathBuf, bytes: &[u8]| {
        if std::fs::read(&path).is_ok_and(|old| old == bytes) {
            return;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, bytes);
    };
    // The icon first: the desktop reads it as soon as the entry appears.
    let icon = include_bytes!("../../../packaging/icons/nzbsweeper-256.png");
    write(data_home.join(format!("icons/hicolor/256x256/apps/{app_id}.png")), icon);
    write(data_home.join("applications").join(&file_name), entry.as_bytes());
}
