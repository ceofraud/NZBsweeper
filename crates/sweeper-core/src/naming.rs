//! Titles and file names derived from NZB names, subjects and yEnc headers.

use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

/// File names may hold 255 UTF-8 bytes; the rest is left for `.partial`, ` (2)` and extensions.
pub const MAX_NAME_BYTES: usize = 230;

static DOTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[._]").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static SEPARATORS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[/:]").unwrap());
static CONTROL_WHITESPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\t\r\n]").unwrap());
static PASSWORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{(.+?)\}\}").unwrap());
static RECOVERY_BLOCKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.vol\d+\+(\d+)\.par2$").unwrap());

/// Display title derived from the NZB filename (`Some.Show.S01E02.nzb` → `Some Show S01E02`).
pub fn title_from_nzb_file_name(file_name: &str, replace_dots: bool) -> String {
    let decoded = percent_encoding::percent_decode_str(file_name)
        .decode_utf8()
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| file_name.to_string());
    let mut title: String = decoded.nfkc().collect();
    if has_suffix_ignore_case(&title, ".nzb") {
        title.truncate(title.len() - 4);
    }
    if replace_dots {
        title = DOTS.replace_all(&title, " ").into_owned();
    }
    let title = SPACES.replace_all(&title, " ").trim().to_string();
    truncate_utf8(if title.is_empty() { "Untitled" } else { &title }, MAX_NAME_BYTES).to_string()
}

/// Strips characters that are invalid or awkward in file names.
pub fn valid_filename(name: &str) -> String {
    let mut cleaned = SEPARATORS.replace_all(name, "-").into_owned();
    cleaned = CONTROL_WHITESPACE.replace_all(&cleaned, " ").into_owned();
    // Other control characters (an NZB can spell NUL as `&#0;`) make every file system call fail.
    cleaned = cleaned.chars().map(|c| if c.is_control() { '-' } else { c }).collect();
    if cfg!(windows) {
        cleaned = cleaned.chars().map(|c| if matches!(c, '<' | '>' | '"' | '\\' | '|' | '?' | '*') { '-' } else { c }).collect();
    }
    let mut cleaned = cleaned.trim().trim_start_matches('.').to_string();
    if cfg!(windows) {
        // Windows drops trailing dots and spaces and reserves a few device names.
        cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
        let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
        let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
        if reserved {
            cleaned.insert(0, '_');
        }
    }
    truncate_utf8(if cleaned.is_empty() { "Untitled" } else { &cleaned }, MAX_NAME_BYTES).to_string()
}

/// ASCII-case-insensitive `ends_with`.
pub fn has_suffix_ignore_case(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len()
        && text.is_char_boundary(text.len() - suffix.len())
        && text[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The longest prefix of whole characters that fits in `limit` UTF-8 bytes.
pub fn truncate_utf8(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `Movie {{secret}}.nzb` carries the archive password in braces, a common indexer convention.
pub fn password_in_file_name(name: &str) -> Option<String> {
    PASSWORD.captures(name).map(|c| c[1].to_string())
}

/// `name.vol07+08.par2` holds 8 recovery blocks.
pub fn recovery_blocks_in_par2_name(name: &str) -> Option<i64> {
    RECOVERY_BLOCKS.captures(name).and_then(|c| c[1].parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_from_file_name() {
        assert_eq!(title_from_nzb_file_name("Some.Show.S01E02.1080p_WEB.nzb", true), "Some Show S01E02 1080p WEB");
        assert_eq!(title_from_nzb_file_name("Some.Show.nzb", false), "Some.Show");
        assert_eq!(title_from_nzb_file_name("My%20Movie.nzb", true), "My Movie");
    }

    #[test]
    fn valid_filenames() {
        assert_eq!(valid_filename("a/b:c"), "a-b-c");
        assert_eq!(valid_filename("..hidden"), "hidden");
        assert_eq!(valid_filename("a\0b\u{7f}c"), "a-b-c");
    }

    #[test]
    fn names_fit_the_file_system_limit_in_bytes() {
        let long = "映画".repeat(200); // 3 bytes per character
        for name in [valid_filename(&long), title_from_nzb_file_name(&(long.clone() + ".nzb"), true)] {
            assert!(name.len() <= 230);
            assert!(name.starts_with("映画映画"));
        }
        assert_eq!(valid_filename(&"a".repeat(300)).len(), 230);
    }

    #[test]
    fn recovery_blocks() {
        assert_eq!(recovery_blocks_in_par2_name("x.vol07+08.par2"), Some(8));
        assert_eq!(recovery_blocks_in_par2_name("x.VOL000+1.PAR2"), Some(1));
        assert_eq!(recovery_blocks_in_par2_name("x.par2"), None);
    }

    #[test]
    fn password_in_name() {
        assert_eq!(password_in_file_name("Movie {{pw123}}.nzb").as_deref(), Some("pw123"));
        assert_eq!(password_in_file_name("Movie.nzb"), None);
    }
}
