//! Engine settings, stored as `Settings.json` in the support directory.
//!
//! The JSON format is the one the Swift app wrote with `Codable`, so existing settings load unchanged:
//! camelCase keys, URLs as `file://` strings, dates as seconds since 2001-01-01, UUIDs in upper case.
//! Keys missing from the file take their default values.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::JobPriority;
use crate::util::unique_path;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServerConfig {
    #[serde(with = "upper_uuid")]
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub port: i64,
    #[serde(rename = "useTLS")]
    pub use_tls: bool,
    pub username: String,
    pub connections: i64,
    pub enabled: bool,
    /// Backup servers only receive articles that every primary server failed to deliver.
    pub is_backup: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            id: Uuid::new_v4(),
            name: "News Server".into(),
            host: String::new(),
            port: 563,
            use_tls: true,
            username: String::new(),
            connections: 10,
            enabled: true,
            is_backup: false,
        }
    }
}

impl ServerConfig {
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() { &self.host } else { &self.name }
    }

    pub fn is_usable(&self) -> bool {
        self.enabled && !self.host.is_empty()
    }

    /// Same connection parameters: renaming a server or toggling backup must not drop its connections.
    pub fn connects_like(&self, other: &ServerConfig) -> bool {
        self.host == other.host
            && self.port == other.port
            && self.use_tls == other.use_tls
            && self.username == other.username
            && self.connections == other.connections
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CleanupExpression {
    #[serde(with = "upper_uuid")]
    pub id: Uuid,
    pub name: String,
    /// A glob (`*.nfo`) or a regular expression wrapped in slashes (`/.*sample.*/`), matched case-insensitively.
    pub expression: String,
    pub enabled: bool,
}

impl Default for CleanupExpression {
    fn default() -> Self {
        CleanupExpression::new("", "")
    }
}

impl CleanupExpression {
    pub fn new(name: &str, expression: &str) -> Self {
        CleanupExpression { id: Uuid::new_v4(), name: name.into(), expression: expression.into(), enabled: true }
    }

    pub fn matches(&self, file_name: &str) -> bool {
        if !self.enabled || self.expression.is_empty() {
            return false;
        }
        if let Some(inner) = slash_regex(&self.expression) {
            // Group before anchoring so alternation (`a|b`) applies to the whole name.
            return regex::RegexBuilder::new(&format!("^(?:{inner})$"))
                .case_insensitive(true)
                .build()
                .is_ok_and(|r| r.is_match(file_name));
        }
        let options = glob::MatchOptions {
            case_sensitive: false,
            require_literal_separator: false,
            require_literal_leading_dot: false,
        };
        glob::Pattern::new(&self.expression.to_lowercase())
            .is_ok_and(|p| p.matches_with(&file_name.to_lowercase(), options))
    }

    pub fn defaults() -> Vec<CleanupExpression> {
        [
            ("Sample files", "/(.*[^a-zA-Z0-9]+)?samples?[^a-zA-Z0-9]+.*/"),
            ("NZB files", "*.nzb"),
            ("Repair backups", r"/.*?\.\w{1,4}\.\d{1}/"),
            ("Image thumbs", "thumbs.db"),
            ("OSX attribute files", ".DS_Store"),
            ("NFO files", "*.nfo"),
            ("Archive info", "file_id*.diz"),
            ("MD5 files", "*.md5"),
            ("SFV files", "*.sfv"),
            ("ReScene files", "*.srr"),
            ("HTML files", "*.htm?"),
            ("Weblink files", "*.url"),
            ("GIF files", "*.gif"),
            ("BMP files", "*.bmp"),
            ("Partial files", "*.partial"),
        ]
        .into_iter()
        .map(|(name, expression)| CleanupExpression::new(name, expression))
        .collect()
    }
}

/// The pattern inside `/…/`, if `text` is written that way.
fn slash_regex(text: &str) -> Option<&str> {
    (text.chars().count() > 2 && text.starts_with('/') && text.ends_with('/')).then(|| &text[1..text.len() - 1])
}

/// A download group: jobs in it share a color, where they end up, cleanup and priority, and NZBs
/// matching its rules join it when they are added. Jobs refer to their group by name (`Job::category`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DownloadGroup {
    #[serde(with = "upper_uuid")]
    pub id: Uuid,
    pub name: String,
    /// `#RRGGBB`; `None` derives a color from the name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Completed downloads of this group move here instead of the global completed folder.
    #[serde(with = "file_url_opt", skip_serializing_if = "Option::is_none")]
    pub move_completed_to: Option<PathBuf>,
    pub cleanup: bool,
    pub priority: JobPriority,
    pub auto_assign: bool,
    /// A case-insensitive substring, or a regular expression in slashes (`/S\d+E\d+/`).
    pub name_includes: String,
    pub name_excludes: String,
    #[serde(rename = "minSizeMB", skip_serializing_if = "Option::is_none")]
    pub min_size_mb: Option<i64>,
    #[serde(rename = "maxSizeMB", skip_serializing_if = "Option::is_none")]
    pub max_size_mb: Option<i64>,
}

impl Default for DownloadGroup {
    fn default() -> Self {
        DownloadGroup::new("New Group")
    }
}

impl DownloadGroup {
    pub fn new(name: &str) -> Self {
        DownloadGroup {
            id: Uuid::new_v4(),
            name: name.into(),
            color: None,
            move_completed_to: None,
            cleanup: true,
            priority: JobPriority::Normal,
            auto_assign: false,
            name_includes: String::new(),
            name_excludes: String::new(),
            min_size_mb: None,
            max_size_mb: None,
        }
    }

    /// Whether an NZB with this title (or file name) and download size belongs here by the auto-assign rules.
    pub fn matches(&self, title: &str, file_name: &str, bytes: i64) -> bool {
        if !self.auto_assign || (self.name_includes.is_empty() && self.min_size_mb.is_none() && self.max_size_mb.is_none()) {
            return false;
        }
        let names = [title, file_name];
        if !self.name_includes.is_empty() && !names.iter().any(|n| pattern_matches(&self.name_includes, n)) {
            return false;
        }
        if !self.name_excludes.is_empty() && names.iter().any(|n| pattern_matches(&self.name_excludes, n)) {
            return false;
        }
        let megabytes = bytes / 1_048_576;
        if self.min_size_mb.is_some_and(|min| megabytes < min) {
            return false;
        }
        if self.max_size_mb.is_some_and(|max| megabytes > max) {
            return false;
        }
        true
    }
}

fn pattern_matches(pattern: &str, text: &str) -> bool {
    if let Some(inner) = slash_regex(pattern) {
        return regex::RegexBuilder::new(inner).case_insensitive(true).build().is_ok_and(|r| r.is_match(text));
    }
    text.to_lowercase().contains(&pattern.to_lowercase())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SchedulerAction {
    Pause,
    SpeedLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SchedulerSettings {
    pub enabled: bool,
    pub action: SchedulerAction,
    /// Calendar weekday numbers (1 = Sunday … 7 = Saturday) on which the window applies.
    pub weekdays: BTreeSet<u8>,
    pub from_minutes: i64,
    pub to_minutes: i64,
    #[serde(rename = "speedLimitKB")]
    pub speed_limit_kb: i64,
}

impl Default for SchedulerSettings {
    fn default() -> Self {
        SchedulerSettings {
            enabled: false,
            action: SchedulerAction::Pause,
            weekdays: (1..=7).collect(),
            from_minutes: 9 * 60,
            to_minutes: 17 * 60,
            speed_limit_kb: 1000,
        }
    }
}

impl SchedulerSettings {
    /// Whether `date` falls inside the window; windows may wrap past midnight.
    pub fn is_active<T: Datelike + Timelike>(&self, date: &T) -> bool {
        if !self.enabled {
            return false;
        }
        let minutes = date.hour() as i64 * 60 + date.minute() as i64;
        let weekday = date.weekday().num_days_from_sunday() as u8 + 1;
        if self.from_minutes <= self.to_minutes {
            return self.weekdays.contains(&weekday) && minutes >= self.from_minutes && minutes < self.to_minutes;
        }
        // Overnight window: the part after midnight belongs to the previous day's schedule.
        if minutes >= self.from_minutes {
            return self.weekdays.contains(&weekday);
        }
        let previous = if weekday == 1 { 7 } else { weekday - 1 };
        minutes < self.to_minutes && self.weekdays.contains(&previous)
    }

    pub fn is_active_now(&self) -> bool {
        self.is_active(&Local::now())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EngineSettings {
    pub servers: Vec<ServerConfig>,
    pub groups: Vec<DownloadGroup>,

    #[serde(with = "file_url")]
    pub download_folder: PathBuf,
    #[serde(with = "file_url")]
    pub completed_folder: PathBuf,
    pub move_to_completed: bool,
    #[serde(with = "file_url_opt", skip_serializing_if = "Option::is_none")]
    pub watch_folder: Option<PathBuf>,
    pub watch_folder_enabled: bool,
    #[serde(rename = "deleteNZBAfterAdd")]
    pub delete_nzb_after_add: bool,
    pub no_folder_for_one_file_result: bool,
    pub dont_replace_dots_with_spaces: bool,

    pub smart_downloading: bool,
    pub smart_check: bool,
    pub skip_sample_files: bool,
    pub post_processing_automatic: bool,
    pub recursive_extraction: bool,
    pub low_priority_post_processing: bool,
    pub cleanup_files: bool,
    pub cleanup_empty_folders: bool,
    pub cleanup_expressions: Vec<CleanupExpression>,

    pub pause_added_downloads: bool,
    pub pause_password_protected: bool,
    pub auto_remove_completed: bool,

    pub speed_limit_enabled: bool,
    #[serde(rename = "speedLimitKB")]
    pub speed_limit_kb: i64,
    #[serde(with = "swift_date_opt", skip_serializing_if = "Option::is_none")]
    pub speed_limit_until: Option<DateTime<Utc>>,
    pub scheduler: SchedulerSettings,

    /// Seconds.
    pub socket_timeout: f64,
    pub prevent_sleep_while_downloading: bool,

    /// par2 and 7-Zip shipped with the app (or else installed on the computer); off uses the two
    /// files below where they are set.
    pub use_bundled_tools: bool,
    #[serde(with = "file_url_opt", skip_serializing_if = "Option::is_none")]
    pub par2_path: Option<PathBuf>,
    #[serde(with = "file_url_opt", skip_serializing_if = "Option::is_none")]
    pub seven_zip_path: Option<PathBuf>,

    pub remote_control_enabled: bool,
    pub remote_port: i64,
    #[serde(rename = "remoteAPIKey")]
    pub remote_api_key: String,
    pub remote_whitelist: String,

    /// Checks every few seconds which network interface leads to each server, for the status bar.
    pub vpn_check: bool,
    /// Downloads go through `vpn_interface` alone, and wait while it is not connected.
    pub vpn_only: bool,
    /// The interface `vpn_only` ties connections to; empty for the first VPN found.
    pub vpn_interface: String,
}

impl Default for EngineSettings {
    fn default() -> Self {
        EngineSettings {
            servers: Vec::new(),
            groups: Vec::new(),
            download_folder: crate::paths::default_folder("Usenet Downloads"),
            completed_folder: crate::paths::default_folder("Usenet Completed"),
            move_to_completed: true,
            watch_folder: None,
            watch_folder_enabled: false,
            delete_nzb_after_add: false,
            no_folder_for_one_file_result: false,
            dont_replace_dots_with_spaces: false,
            smart_downloading: true,
            smart_check: true,
            skip_sample_files: false,
            post_processing_automatic: true,
            recursive_extraction: true,
            low_priority_post_processing: true,
            cleanup_files: true,
            cleanup_empty_folders: true,
            cleanup_expressions: CleanupExpression::defaults(),
            pause_added_downloads: false,
            pause_password_protected: true,
            auto_remove_completed: false,
            speed_limit_enabled: false,
            speed_limit_kb: 5000,
            speed_limit_until: None,
            scheduler: SchedulerSettings::default(),
            socket_timeout: 60.0,
            prevent_sleep_while_downloading: true,
            use_bundled_tools: true,
            par2_path: None,
            seven_zip_path: None,
            remote_control_enabled: false,
            remote_port: 4321,
            remote_api_key: generate_api_key(),
            remote_whitelist: String::new(),
            vpn_check: false,
            vpn_only: false,
            vpn_interface: String::new(),
        }
    }
}

pub fn generate_api_key() -> String {
    Uuid::new_v4().simple().to_string()
}

impl EngineSettings {
    /// Bytes per second, or `None` for unlimited. A limit of 0 KB/s counts as no limit.
    pub fn effective_speed_limit(&self) -> Option<i64> {
        let s = &self.scheduler;
        if s.enabled && s.action == SchedulerAction::SpeedLimit && s.speed_limit_kb > 0 && s.is_active_now() {
            return Some(bytes_per_second(s.speed_limit_kb));
        }
        if !self.speed_limit_enabled || self.speed_limit_kb <= 0 {
            return None;
        }
        if self.speed_limit_until.is_some_and(|until| until < Utc::now()) {
            return None;
        }
        Some(bytes_per_second(self.speed_limit_kb))
    }

    /// The configured group a job's category names, ignoring case.
    pub fn group_named(&self, name: Option<&str>) -> Option<&DownloadGroup> {
        let name = name?.to_lowercase();
        self.groups.iter().find(|g| g.name.to_lowercase() == name)
    }

    pub fn scheduler_pauses_downloads(&self) -> bool {
        self.scheduler.enabled && self.scheduler.action == SchedulerAction::Pause && self.scheduler.is_active_now()
    }

    /// Whether the engine looks at the network interfaces at all.
    pub fn watches_vpn(&self) -> bool {
        self.vpn_check || self.vpn_only
    }
}

/// The limits are typed into number fields, so any value can arrive here.
fn bytes_per_second(kilobytes: i64) -> i64 {
    kilobytes.min(i64::MAX / 1024) * 1024
}

/// Loads and saves settings as JSON; server passwords live in the credential store.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    pub path: PathBuf,
}

impl SettingsStore {
    pub fn new(directory: &Path) -> Self {
        SettingsStore { path: directory.join("Settings.json") }
    }

    pub fn load(&self) -> EngineSettings {
        let Ok(data) = std::fs::read(&self.path) else { return EngineSettings::default() };
        match Self::decode(&data) {
            Ok(settings) => settings,
            Err(_) => {
                // Keep the unreadable file for inspection rather than silently overwriting it.
                let mut corrupt = self.path.clone().into_os_string();
                corrupt.push(".corrupt");
                let _ = std::fs::rename(&self.path, unique_path(Path::new(&corrupt)));
                EngineSettings::default()
            }
        }
    }

    /// Decodes settings written by any version: keys missing from the file take their default values.
    pub fn decode(data: &[u8]) -> Result<EngineSettings, serde_json::Error> {
        serde_json::from_slice(data)
    }

    pub fn save(&self, settings: &EngineSettings) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Through `Value` so keys come out sorted, as the Swift app wrote them.
        let value = serde_json::to_value(settings).map_err(std::io::Error::other)?;
        let text = serde_json::to_string_pretty(&value).map_err(std::io::Error::other)?;
        crate::util::write_atomic(&self.path, text.as_bytes())
    }
}

// MARK: - Swift-compatible encodings

/// Seconds between 1970-01-01 and 2001-01-01, Foundation's reference date.
const SWIFT_EPOCH_OFFSET: f64 = 978_307_200.0;

mod swift_date_opt {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(date: &Option<DateTime<Utc>>, s: S) -> Result<S::Ok, S::Error> {
        match date {
            Some(d) => s.serialize_f64(d.timestamp_millis() as f64 / 1000.0 - SWIFT_EPOCH_OFFSET),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
        let value: Option<f64> = Option::deserialize(d)?;
        Ok(value.and_then(|secs| DateTime::from_timestamp_millis(((secs + SWIFT_EPOCH_OFFSET) * 1000.0) as i64)))
    }
}

mod upper_uuid {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(id: &Uuid, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(id.hyphenated().encode_upper(&mut Uuid::encode_buffer()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Uuid, D::Error> {
        let text = String::deserialize(d)?;
        Uuid::parse_str(&text).map_err(serde::de::Error::custom)
    }
}

/// `file:///Users/me/Usenet%20Downloads/` ↔ a path. Plain paths are accepted too.
pub mod file_url {
    use super::*;
    use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
    use serde::{Deserializer, Serializer};

    const PATH: &AsciiSet = &CONTROLS.add(b' ').add(b'"').add(b'#').add(b'%').add(b'<').add(b'>').add(b'?')
        .add(b'[').add(b']').add(b'\\').add(b'^').add(b'`').add(b'{').add(b'|').add(b'}');

    pub fn to_url(path: &Path) -> String {
        let mut text = path.to_string_lossy().replace('\\', "/");
        if !text.starts_with('/') {
            text.insert(0, '/'); // C:/Users → /C:/Users
        }
        if !text.ends_with('/') {
            text.push('/');
        }
        format!("file://{}", utf8_percent_encode(&text, PATH))
    }

    pub fn from_url(text: &str) -> PathBuf {
        let Some(rest) = text.strip_prefix("file://") else { return PathBuf::from(text) };
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        let mut decoded = percent_decode_str(rest).decode_utf8_lossy().into_owned();
        if decoded.len() > 1 && decoded.ends_with('/') {
            decoded.pop();
        }
        if cfg!(windows) {
            // /C:/Users → C:\Users
            let bytes = decoded.as_bytes();
            if bytes.len() >= 3 && bytes[0] == b'/' && bytes[2] == b':' {
                decoded.remove(0);
            }
            decoded = decoded.replace('/', "\\");
            // `C:` alone means "the current folder on drive C", not its root.
            if decoded.len() == 2 && decoded.ends_with(':') {
                decoded.push('\\');
            }
        }
        PathBuf::from(decoded)
    }

    pub fn serialize<S: Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&to_url(path))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
        Ok(from_url(&String::deserialize(d)?))
    }
}

mod file_url_opt {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(path: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
        match path {
            Some(p) => s.serialize_str(&file_url::to_url(p)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
        Ok(Option::<String>::deserialize(d)?.map(|t| file_url::from_url(&t)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn cleanup_expressions() {
        let defaults = CleanupExpression::defaults();
        let junk = |name: &str| defaults.iter().any(|e| e.matches(name));
        assert!(junk("release.nfo"));
        assert!(junk("Release-Sample.mkv"));
        assert!(junk("movie.mkv.1"));
        assert!(junk("index.html"));
        assert!(junk("Thumbs.db"));
        assert!(!junk("movie.mkv"));
        assert!(!junk("example.mkv"));
    }

    #[test]
    fn cleanup_regex_with_alternation_is_anchored_as_a_whole() {
        let rule = CleanupExpression::new("junk", r"/.*\.txt|.*\.log/");
        assert!(rule.matches("notes.txt"));
        assert!(rule.matches("run.log"));
        assert!(!rule.matches("movie.txt.mkv"));
    }

    #[test]
    fn second_corrupt_settings_file_is_kept_too() {
        let dir = sweeper_testkit::temp_dir("corrupt_settings");
        let store = SettingsStore::new(&dir);
        for _ in 0..2 {
            std::fs::write(&store.path, "{ not json").unwrap();
            let _ = store.load();
            store.save(&EngineSettings::default()).unwrap();
        }
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains("corrupt"))
            .count();
        assert_eq!(kept, 2);
    }

    #[test]
    fn speed_limits_never_overflow_or_report_zero() {
        let mut settings = EngineSettings { speed_limit_enabled: true, speed_limit_kb: i64::MAX, ..Default::default() };
        assert_eq!(settings.effective_speed_limit(), Some(i64::MAX / 1024 * 1024));
        settings.speed_limit_enabled = false;
        settings.scheduler = SchedulerSettings {
            enabled: true,
            action: SchedulerAction::SpeedLimit,
            from_minutes: 0,
            to_minutes: 24 * 60,
            speed_limit_kb: 0,
            ..Default::default()
        };
        assert_eq!(settings.effective_speed_limit(), None);
    }

    #[test]
    fn overnight_scheduler() {
        let s = SchedulerSettings {
            enabled: true,
            from_minutes: 22 * 60,
            to_minutes: 6 * 60,
            weekdays: [2].into(), // Monday
            ..Default::default()
        };
        let at = |day, hour| Utc.with_ymd_and_hms(2026, 10, day, hour, 0, 0).unwrap();
        // 2026-10-12 is a Monday.
        assert!(s.is_active(&at(12, 23)));
        assert!(s.is_active(&at(13, 3))); // Tuesday early morning, Monday's window
        assert!(!s.is_active(&at(13, 23))); // Tuesday night not scheduled
        assert!(!s.is_active(&at(12, 12)));
    }

    #[test]
    fn settings_from_older_version_keep_defaults_for_new_keys() {
        let json = r#"{"speedLimitKB": 1234, "servers": [{"host": "news.example.com", "id": "8E0A6C1E-6F0B-4A43-9A39-0F8D9C2B1A11"}], "scheduler": {"enabled": true}}"#;
        let settings = SettingsStore::decode(json.as_bytes()).unwrap();
        assert_eq!(settings.speed_limit_kb, 1234);
        assert!(settings.smart_downloading);
        assert_eq!(settings.servers[0].host, "news.example.com");
        assert_eq!(settings.servers[0].port, 563);
        assert!(settings.scheduler.enabled);
        assert_eq!(settings.scheduler.to_minutes, 17 * 60);
        assert_eq!(settings.cleanup_expressions.len(), CleanupExpression::defaults().len());
    }

    #[test]
    fn group_settings_from_older_files_keep_defaults() {
        let json = r#"{"groups": [{"id": "6F9619FF-8B86-D011-B42D-00C04FC964FF", "name": "TV"}]}"#;
        let settings = SettingsStore::decode(json.as_bytes()).unwrap();
        assert_eq!(settings.groups[0].name, "TV");
        assert!(settings.groups[0].cleanup);
        assert_eq!(settings.groups[0].priority, JobPriority::Normal);
    }

    #[test]
    fn reads_what_the_swift_app_wrote() {
        let json = r#"{
            "downloadFolder": "file:///Users/me/Downloads/Usenet%20Downloads/",
            "completedFolder": "file:///Volumes/Big%20Disk/%E6%98%A0%E7%94%BB/",
            "speedLimitUntil": 800000000.5,
            "servers": [{"id": "51e760cd-10d5-49eb-b85b-fb4eb0c45b36", "host": "news.example.com", "useTLS": false,
                         "retentionDays": null}],
            "unknownKey": [1, 2, 3]
        }"#;
        let settings = SettingsStore::decode(json.as_bytes()).unwrap();
        if cfg!(unix) {
            assert_eq!(settings.download_folder, PathBuf::from("/Users/me/Downloads/Usenet Downloads"));
            assert_eq!(settings.completed_folder, PathBuf::from("/Volumes/Big Disk/映画"));
        }
        assert_eq!(settings.speed_limit_until.unwrap().timestamp(), 1_778_307_200);
        assert!(!settings.servers[0].use_tls);

        let written = serde_json::to_value(&settings).unwrap();
        if cfg!(unix) {
            assert_eq!(written["completedFolder"], "file:///Volumes/Big%20Disk/%E6%98%A0%E7%94%BB/");
        }
        assert_eq!(written["servers"][0]["id"], "51E760CD-10D5-49EB-B85B-FB4EB0C45B36");
        assert_eq!(written["speedLimitUntil"], 800000000.5);
        let again = SettingsStore::decode(written.to_string().as_bytes()).unwrap();
        assert_eq!(again, settings);
    }
}
