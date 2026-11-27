//! Colors, fonts and widget style, modeled on the macOS app so all versions look alike.

use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};
use sweeper_core::EngineSettings;

#[derive(Clone, Copy)]
pub struct Palette {
    pub window: Color32,
    pub row: Color32,
    pub row_alt: Color32,
    pub bar: Color32,
    pub separator: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub accent: Color32,
    /// A selected queue row is a gradient from `selection_top` down to `selection`.
    pub selection: Color32,
    pub selection_top: Color32,
    pub selection_text: Color32,
    /// Size and percentage on a selected queue row.
    pub selection_detail: Color32,
    pub selection_percent: Color32,
    pub field: Color32,
    pub green: Color32,
    pub red: Color32,
    pub gray: Color32,
    pub orange: Color32,
    pub track: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const LIGHT: Palette = Palette {
    window: hex(0xECECEC),
    row: hex(0xFFFFFF),
    row_alt: hex(0xF4F5F5),
    bar: hex(0xE7E7E7),
    separator: Color32::from_rgba_premultiplied(0, 0, 0, 30),
    // Labels in plain black, details in a light gray.
    text: Color32::BLACK,
    secondary: Color32::from_rgba_premultiplied(0, 0, 0, 115),
    accent: hex(0x007AFF),
    selection: hex(0x3876D7),
    selection_top: hex(0x88ACE7),
    selection_text: Color32::WHITE,
    selection_detail: hex(0xABE8FF),
    selection_percent: hex(0x9EDBFF),
    field: hex(0xFFFFFF),
    green: hex(0x28CD41),
    red: hex(0xFF3B30),
    gray: hex(0x8E8E93),
    orange: hex(0xFF9500),
    track: Color32::from_rgba_premultiplied(0, 0, 0, 18),
};

pub const DARK: Palette = Palette {
    window: hex(0x262626),
    row: hex(0x1E1E1E),
    row_alt: hex(0x262628),
    bar: hex(0x2C2C2E),
    separator: Color32::from_rgba_premultiplied(30, 30, 30, 30),
    text: Color32::from_rgba_premultiplied(217, 217, 217, 217),
    secondary: Color32::from_rgba_premultiplied(140, 140, 140, 140),
    accent: hex(0x0A84FF),
    selection: hex(0x2A5CB0),
    selection_top: hex(0x4A7BC8),
    selection_text: Color32::WHITE,
    selection_detail: hex(0xABE8FF),
    selection_percent: hex(0x9EDBFF),
    field: hex(0x1E1E1E),
    green: hex(0x32D74B),
    red: hex(0xFF453A),
    gray: hex(0x98989D),
    orange: hex(0xFF9F0A),
    track: Color32::from_rgba_premultiplied(18, 18, 18, 18),
};

/// The appearance chosen in Settings > View: the system's light/dark mode, or always one of them.
#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

/// The chosen appearance (as `Appearance as u8`).
static APPEARANCE: AtomicU8 = AtomicU8::new(Appearance::System as u8);
/// The desktop's mode where the app reads it itself (Windows, Linux): 0 unknown, 1 light, 2 dark.
/// On macOS winit reports it to egui, which follows it under `ThemePreference::System`.
static SYSTEM_MODE: AtomicU8 = AtomicU8::new(0);

pub fn appearance() -> Appearance {
    match APPEARANCE.load(Ordering::Relaxed) {
        1 => Appearance::Light,
        2 => Appearance::Dark,
        _ => Appearance::System,
    }
}

pub fn set_appearance(ctx: &egui::Context, appearance: Appearance) {
    APPEARANCE.store(appearance as u8, Ordering::Relaxed);
    apply_appearance(ctx);
}

/// Records the desktop's light/dark mode, read by the platform code now and on every change.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn set_system_dark(ctx: &egui::Context, dark: bool) {
    SYSTEM_MODE.store(if dark { 2 } else { 1 }, Ordering::Relaxed);
    apply_appearance(ctx);
}

/// Sets egui's theme from the chosen appearance; egui passes it on to the window and its title bar.
fn apply_appearance(ctx: &egui::Context) {
    let preference = match (appearance(), SYSTEM_MODE.load(Ordering::Relaxed)) {
        (Appearance::Light, _) => egui::ThemePreference::Light,
        (Appearance::Dark, _) => egui::ThemePreference::Dark,
        (Appearance::System, 1) => egui::ThemePreference::Light,
        (Appearance::System, 2) => egui::ThemePreference::Dark,
        (Appearance::System, _) => egui::ThemePreference::System,
    };
    ctx.set_theme(preference);
    ctx.request_repaint();
}

/// Sends the theme to the window again. On Windows the title bar set to a theme other than the system's
/// while the window first appears (before it has focus) stayed light; once focused it takes it.
#[cfg(windows)]
pub fn resend_window_theme(ctx: &egui::Context) {
    let theme = match ctx.options(|o| o.theme_preference) {
        egui::ThemePreference::System => egui::SystemTheme::SystemDefault,
        egui::ThemePreference::Light => egui::SystemTheme::Light,
        egui::ThemePreference::Dark => egui::SystemTheme::Dark,
    };
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(theme));
}

pub fn palette(ctx: &egui::Context) -> Palette {
    if ctx.theme() == egui::Theme::Dark { DARK } else { LIGHT }
}

pub fn palette_ui(ui: &egui::Ui) -> Palette {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

/// The group palette (macOS system colors) in the order the Swift app uses, so a group gets the same
/// color in every version.
const GROUP_PALETTE: [u32; 10] = [0x007AFF, 0xFF3B30, 0x28CD41, 0xFF9500, 0xAF52DE, 0x59ADC4, 0xFF2D55, 0xFFCC00, 0x5856D6, 0xA2845E];

/// djb2 over the lower-cased name: stable across launches and platforms.
pub fn palette_color(name: &str) -> Color32 {
    let mut hash: u64 = 5381;
    for b in name.to_lowercase().bytes() {
        hash = hash.wrapping_mul(33).wrapping_add(b as u64);
    }
    hex(GROUP_PALETTE[(hash % GROUP_PALETTE.len() as u64) as usize])
}

pub fn parse_hex(text: &str) -> Option<Color32> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    (digits.len() == 6).then(|| u32::from_str_radix(digits, 16).ok().map(hex)).flatten()
}

pub fn to_hex(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

/// The color of "No group": a light gray dot.
pub const NO_GROUP: Color32 = hex(0xDCDCDC);

/// The group's own color, else its palette color; no group is light gray.
pub fn group_color(category: Option<&str>, settings: &EngineSettings, _p: &Palette) -> Color32 {
    let Some(category) = category else { return NO_GROUP };
    let group = settings.group_named(Some(category));
    if let Some(color) = group.and_then(|g| g.color.as_deref()).and_then(parse_hex) {
        return color;
    }
    palette_color(group.map_or(category, |g| g.name.as_str()))
}

/// The font family of bold labels (the info panel); see [`bold`].
const BOLD: &str = "bold";

/// A bold font of `size`: the platform's bold UI font, or the regular one where there is none.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// The bold face of the platform's UI font, and whether it is the variable SF font that needs its weight set.
fn system_bold_font() -> Option<(Vec<u8>, bool)> {
    let candidates: &[(&str, bool)] = if cfg!(target_os = "macos") {
        &[("/System/Library/Fonts/SFNS.ttf", true)]
    } else if cfg!(windows) {
        &[("C:\\Windows\\Fonts\\segoeuib.ttf", false), ("C:\\Windows\\Fonts\\arialbd.ttf", false)]
    } else {
        &[
            ("/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf", false),
            ("/usr/share/fonts/noto/NotoSans-Bold.ttf", false),
            ("/usr/share/fonts/google-noto/NotoSans-Bold.ttf", false),
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", false),
            ("/usr/share/fonts/TTF/DejaVuSans-Bold.ttf", false),
        ]
    };
    candidates.iter().find_map(|(p, variable)| std::fs::read(p).ok().map(|d| (d, *variable)))
}

/// The platform's UI font when it can be found, so text looks native; egui's built-in font otherwise.
fn system_font() -> Option<Vec<u8>> {
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/Helvetica.ttc"]
    } else if cfg!(windows) {
        &["C:\\Windows\\Fonts\\segoeui.ttf", "C:\\Windows\\Fonts\\arial.ttf"]
    } else {
        &[
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/cantarell/Cantarell-Regular.otf",
            "/usr/share/fonts/cantarell/Cantarell-VF.otf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
        ]
    };
    candidates.iter().find_map(|p| std::fs::read(p).ok())
}

/// The optical size AppKit draws its system font with at UI sizes (SF Text): the variable font's
/// default is SF Display's, whose narrower letters and spacing made every label shorter than AppKit's.
const SF_OPTICAL_SIZE: f32 = 17.0;

pub fn install(ctx: &egui::Context) {
    // The theme used when the window system reports none (egui's default is dark): light;
    // Linux, where winit reports none, gets the desktop's own setting (platform::follow_linux_theme).
    ctx.options_mut(|o| o.fallback_theme = egui::Theme::Light);
    let mut fonts = FontDefinitions::default();
    if let Some(data) = system_font() {
        let mut font = FontData::from_owned(data);
        if cfg!(target_os = "macos") {
            font.tweak.coords = egui::epaint::text::VariationCoords::new([(b"opsz", SF_OPTICAL_SIZE)]);
        }
        fonts.font_data.insert("system".into(), font.into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system".into());
    }
    // Bold falls back to the regular fonts, so the family always exists.
    let mut bold_family = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some((data, variable)) = system_bold_font() {
        let mut font = FontData::from_owned(data);
        if variable {
            font.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", 700.0), (b"opsz", SF_OPTICAL_SIZE)]);
        }
        fonts.font_data.insert("system-bold".into(), font.into());
        bold_family.insert(0, "system-bold".into());
    }
    fonts.families.insert(FontFamily::Name(BOLD.into()), bold_family);
    ctx.set_fonts(fonts);

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Heading, FontId::proportional(17.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 3.0);
        style.spacing.interact_size.y = 22.0;
        style.spacing.menu_margin = egui::Margin::same(6);
        style.interaction.selectable_labels = false;
    });
    for (theme, p) in [(egui::Theme::Light, LIGHT), (egui::Theme::Dark, DARK)] {
        ctx.style_mut_of(theme, |style| {
            let v = &mut style.visuals;
            v.panel_fill = p.window;
            v.window_fill = p.window;
            v.extreme_bg_color = p.field;
            v.faint_bg_color = p.row_alt;
            v.selection.bg_fill = p.accent;
            v.hyperlink_color = p.accent;
            v.window_corner_radius = egui::CornerRadius::same(10);
            // Indented options without egui's guide line, as AppKit lays them out.
            v.indent_has_left_vline = false;
            v.menu_corner_radius = egui::CornerRadius::same(6);
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.corner_radius = egui::CornerRadius::same(5);
            }
            // Controls stand out from the window like native ones: a filled face with a hairline border.
            v.selection.stroke.color = Color32::WHITE;
            let face = if theme == egui::Theme::Dark { hex(0x3A3A3C) } else { hex(0xFFFFFF) };
            let border = if theme == egui::Theme::Dark { Color32::from_white_alpha(40) } else { Color32::from_black_alpha(48) };
            v.widgets.inactive.bg_fill = face;
            v.widgets.inactive.weak_bg_fill = face;
            v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, border);
            v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, border.gamma_multiply(1.6));
            v.widgets.noninteractive.bg_stroke.color = p.separator;
            // Labels in the text color, as AppKit draws them (egui's default is a dimmed gray).
            v.widgets.noninteractive.fg_stroke.color = p.text;
            v.window_stroke.color = p.separator;
        });
    }
}
