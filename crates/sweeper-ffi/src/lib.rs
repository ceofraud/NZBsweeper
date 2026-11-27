//! The engine as seen from Swift. UniFFI generates the Swift side (`sweeper_ffi.swift`).
//!
//! Ids cross as UUID strings, paths as plain strings, dates as `Date`. Settings and groups cross as
//! JSON in the format the Swift app's `Codable` models use, so the SwiftUI views keep their models.

use std::sync::Arc;
use std::time::SystemTime;

use sweeper_core::{
    AddOptions, Engine, EngineEvent, EngineSettings, FileSummary, JobPriority, JobSummary, ServerConfig, SortKey, VpnState, VpnStatus,
};
use uuid::Uuid;

uniffi::setup_scaffolding!();

#[derive(Debug, uniffi::Error)]
pub enum FfiError {
    Message { message: String },
}

impl std::fmt::Display for FfiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let FfiError::Message { message } = self;
        f.write_str(message)
    }
}

impl std::error::Error for FfiError {}

fn error(message: impl ToString) -> FfiError {
    FfiError::Message { message: message.to_string() }
}

fn id(text: &str) -> Option<Uuid> {
    Uuid::parse_str(text).ok()
}

fn upper(id: Uuid) -> String {
    id.hyphenated().encode_upper(&mut Uuid::encode_buffer()).to_string()
}

fn time(date: chrono::DateTime<chrono::Utc>) -> SystemTime {
    SystemTime::from(date)
}

#[derive(uniffi::Record)]
pub struct FfiJob {
    pub id: String,
    pub api_id: i64,
    pub title: String,
    pub nzb_file_name: String,
    /// `JobState` raw value.
    pub state: i32,
    pub status_text: String,
    pub is_paused: bool,
    /// `JobPriority` raw value.
    pub priority: i32,
    pub password: Option<String>,
    pub category: Option<String>,
    pub added_date: SystemTime,
    pub post_date: Option<SystemTime>,
    pub working_directory: String,
    pub completed_path: Option<String>,
    pub status_detail: Option<String>,
    pub progress: f64,
    pub speed: i64,
    pub total_bytes: i64,
    pub downloaded_bytes: i64,
    pub remaining_bytes: i64,
    pub total_article_count: i64,
    pub failed_article_count: i64,
    pub file_count: i64,
    pub skipped_file_count: i64,
    pub has_skipped_par2: bool,
    pub can_change_files: bool,
    pub used_smart_par2_skip: bool,
    pub awaiting_repair_blocks: bool,
    pub has_damaged_files: bool,
    pub main_file_name: Option<String>,
}

impl From<&JobSummary> for FfiJob {
    fn from(j: &JobSummary) -> Self {
        FfiJob {
            id: upper(j.id),
            api_id: j.api_id,
            title: j.title.clone(),
            nzb_file_name: j.nzb_file_name.clone(),
            state: j.state.raw(),
            status_text: j.status_text.clone(),
            is_paused: j.is_paused,
            priority: j.priority.raw(),
            password: j.password.clone(),
            category: j.category.clone(),
            added_date: time(j.added_date),
            post_date: j.post_date.map(time),
            working_directory: j.working_directory.to_string_lossy().into_owned(),
            completed_path: j.completed_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            status_detail: j.status_detail.clone(),
            progress: j.progress,
            speed: j.speed,
            total_bytes: j.total_bytes,
            downloaded_bytes: j.downloaded_bytes,
            remaining_bytes: j.remaining_bytes,
            total_article_count: j.total_article_count,
            failed_article_count: j.failed_article_count,
            file_count: j.file_count,
            skipped_file_count: j.skipped_file_count,
            has_skipped_par2: j.has_skipped_par2,
            can_change_files: j.can_change_files,
            used_smart_par2_skip: j.used_smart_par2_skip,
            awaiting_repair_blocks: j.awaiting_repair_blocks,
            has_damaged_files: j.has_damaged_files,
            main_file_name: j.main_file_name.clone(),
        }
    }
}

#[derive(uniffi::Record)]
pub struct FfiFile {
    pub id: String,
    pub name: String,
    pub subject: String,
    pub total_bytes: i64,
    pub downloaded_bytes: i64,
    pub is_skipped: bool,
    pub is_complete: bool,
    pub is_par2: bool,
    pub is_par2_volume: bool,
    pub crc_failed: bool,
    pub article_count: i64,
    pub failed_articles: i64,
}

impl From<&FileSummary> for FfiFile {
    fn from(f: &FileSummary) -> Self {
        FfiFile {
            id: upper(f.id),
            name: f.name.clone(),
            subject: f.subject.clone(),
            total_bytes: f.total_bytes,
            downloaded_bytes: f.downloaded_bytes,
            is_skipped: f.is_skipped,
            is_complete: f.is_complete,
            is_par2: f.is_par2,
            is_par2_volume: f.is_par2_volume,
            crc_failed: f.crc_failed,
            article_count: f.article_count,
            failed_articles: f.failed_articles,
        }
    }
}

#[derive(uniffi::Record)]
pub struct FfiServerStatus {
    pub server_id: String,
    pub active_connections: i64,
    pub last_error: Option<String>,
}

#[derive(uniffi::Record)]
pub struct FfiTools {
    pub par2: Option<String>,
    pub seven_zip: Option<String>,
    pub unrar: Option<String>,
    pub missing: Vec<String>,
    pub install_hint: String,
}

#[derive(uniffi::Record)]
pub struct FfiSnapshot {
    pub version: u64,
    pub jobs: Vec<FfiJob>,
    pub speed: i64,
    pub speed_graph: Vec<i64>,
    pub transferred_this_month: i64,
    pub server_status: Vec<FfiServerStatus>,
    pub tools: FfiTools,
    pub last_error: Option<String>,
    pub is_downloading: bool,
    pub remaining_bytes: i64,
    pub active_connections: i64,
    pub total_connections: i64,
    pub categories: Vec<String>,
    /// Changes whenever the settings change, so they are re-read only then.
    pub settings_revision: u64,
    pub vpn: FfiVpnStatus,
}

#[derive(uniffi::Enum)]
pub enum FfiVpnState {
    Off,
    Checking,
    Protected,
    Exposed,
    Blocked,
    Unknown,
}

#[derive(uniffi::Record)]
pub struct FfiVpnStatus {
    pub state: FfiVpnState,
    pub summary: String,
    pub details: Vec<String>,
}

impl From<&VpnStatus> for FfiVpnStatus {
    fn from(v: &VpnStatus) -> Self {
        FfiVpnStatus {
            state: match v.state {
                VpnState::Off => FfiVpnState::Off,
                VpnState::Checking => FfiVpnState::Checking,
                VpnState::Protected => FfiVpnState::Protected,
                VpnState::Exposed => FfiVpnState::Exposed,
                VpnState::Blocked => FfiVpnState::Blocked,
                VpnState::Unknown => FfiVpnState::Unknown,
            },
            summary: v.summary.clone(),
            details: v.details.clone(),
        }
    }
}

#[derive(uniffi::Record)]
pub struct FfiNetworkInterface {
    pub name: String,
    /// On Windows the adapter's description; else empty. (Not `description`, which Swift types use for printing.)
    pub detail: String,
    pub label: String,
    pub addresses: Vec<String>,
    pub is_vpn: bool,
}

#[derive(uniffi::Enum)]
pub enum FfiSortKey {
    Name,
    Size,
    Age,
    Remaining,
}

/// Implemented in Swift. Called on engine threads: hop to the main actor before touching UI state.
#[uniffi::export(with_foreign)]
pub trait EngineListener: Send + Sync {
    /// Something changed; at most four times a second.
    fn changed(&self);
    /// A job reached Done or a failure state.
    fn job_finished(&self, job: FfiJob);
}

#[derive(uniffi::Object)]
pub struct SweeperEngine {
    engine: Engine,
}

fn path_text(p: &Option<std::path::PathBuf>) -> Option<String> {
    p.as_ref().map(|p| p.to_string_lossy().into_owned())
}

#[uniffi::export]
impl SweeperEngine {
    /// Opens the engine on `support_directory` (default: `~/Library/Application Support/NZBsweeper`,
    /// or `NZBSWEEPER_SUPPORT_DIR`). Nothing connects before `start()`.
    #[uniffi::constructor]
    pub fn new(support_directory: Option<String>) -> Arc<Self> {
        Arc::new(SweeperEngine { engine: Engine::new(support_directory.map(Into::into)) })
    }

    pub fn set_listener(&self, listener: Arc<dyn EngineListener>) {
        let l = listener.clone();
        self.engine.add_listener(move || l.changed());
        self.engine.add_event_handler(move |event| {
            let EngineEvent::JobFinished(job) = event;
            listener.job_finished(job.into());
        });
    }

    pub fn start(&self) {
        self.engine.start();
    }

    /// Stops downloading and processing and writes the queue. Blocks until it is stored.
    pub fn stop(&self) {
        self.engine.stop();
    }

    pub fn snapshot(&self) -> FfiSnapshot {
        let s = self.engine.snapshot();
        FfiSnapshot {
            version: s.version,
            jobs: s.jobs.iter().map(Into::into).collect(),
            speed: s.speed,
            speed_graph: s.speed_graph.clone(),
            transferred_this_month: s.transferred_this_month,
            server_status: s
                .server_status
                .iter()
                .map(|(id, st)| FfiServerStatus { server_id: upper(*id), active_connections: st.active_connections, last_error: st.last_error.clone() })
                .collect(),
            tools: FfiTools {
                par2: path_text(&s.tools.par2),
                seven_zip: path_text(&s.tools.seven_zip),
                unrar: path_text(&s.tools.unrar),
                missing: s.tools.missing().into_iter().map(str::to_string).collect(),
                install_hint: sweeper_core::ExternalTools::install_hint().to_string(),
            },
            last_error: s.last_error.clone(),
            is_downloading: s.is_downloading,
            remaining_bytes: s.remaining_bytes,
            active_connections: s.active_connections,
            total_connections: s.total_connections,
            categories: s.categories.clone(),
            settings_revision: s.settings_revision,
            vpn: (&s.vpn).into(),
        }
    }

    /// The network interfaces that are up, VPNs first, for choosing the one downloads go through.
    pub fn network_interfaces(&self) -> Vec<FfiNetworkInterface> {
        self.engine
            .network_interfaces()
            .into_iter()
            .map(|i| FfiNetworkInterface {
                label: i.label(),
                addresses: i.addresses.iter().map(ToString::to_string).collect(),
                name: i.name,
                detail: i.description,
                is_vpn: i.is_vpn,
            })
            .collect()
    }

    pub fn job_files(&self, job: String) -> Vec<FfiFile> {
        id(&job).map(|j| self.engine.job_files(j).iter().map(Into::into).collect()).unwrap_or_default()
    }

    // MARK: - Settings

    /// The settings in the Swift app's `Codable` JSON format.
    pub fn settings_json(&self) -> String {
        serde_json::to_string(&self.engine.settings()).unwrap_or_else(|_| "{}".into())
    }

    pub fn set_settings_json(&self, json: String) -> Result<(), FfiError> {
        let settings: EngineSettings = serde_json::from_str(&json).map_err(error)?;
        self.engine.set_settings(settings);
        Ok(())
    }

    /// Applies an edited group list (JSON array of groups): jobs follow renamed groups and leave removed ones.
    pub fn update_groups_json(&self, json: String) -> Result<(), FfiError> {
        self.engine.update_groups(serde_json::from_str(&json).map_err(error)?);
        Ok(())
    }

    pub fn password(&self, server: String) -> String {
        id(&server).map(|s| self.engine.password(s)).unwrap_or_default()
    }

    /// Stores (or, when empty, removes) a server password and reconnects that server.
    pub fn set_password(&self, server: String, password: String) -> Result<(), FfiError> {
        let server = id(&server).ok_or_else(|| error("invalid server id"))?;
        self.engine.set_password(server, &password).map_err(error)
    }

    pub fn credential_store_name(&self) -> String {
        self.engine.credential_store_name().to_string()
    }

    /// The folder with the settings and the queue.
    pub fn support_directory(&self) -> String {
        self.engine.support_directory().to_string_lossy().into_owned()
    }

    /// Connects and logs in once with the server (JSON `ServerConfig`) and password.
    pub async fn test_connection(&self, server_json: String, password: String) -> Result<(), FfiError> {
        let server: ServerConfig = serde_json::from_str(&server_json).map_err(error)?;
        self.engine.test_connection(server, password).await.map_err(error)
    }

    pub fn clear_error(&self) {
        self.engine.clear_error();
    }

    pub fn refresh_tools(&self) {
        self.engine.refresh_tools();
    }

    pub fn reload_server(&self, server: String) {
        if let Some(s) = id(&server) {
            self.engine.reload_server(s);
        }
    }

    // MARK: - Adding

    pub fn add_nzb_file(&self, path: String) -> Result<String, FfiError> {
        self.engine.add_nzb_file(std::path::Path::new(&path), AddOptions::default()).map(upper).map_err(error)
    }

    pub fn add_nzb_data(&self, data: Vec<u8>, file_name: String) -> Result<String, FfiError> {
        self.engine.add_nzb_data(&data, &file_name, AddOptions::default()).map(upper).map_err(error)
    }

    /// http(s) or file URL.
    pub async fn add_nzb_url(&self, url: String) -> Result<String, FfiError> {
        self.engine.add_nzb_url(&url, AddOptions::default()).await.map(upper).map_err(error)
    }

    // MARK: - Queue

    pub fn pause(&self, job: String) {
        if let Some(j) = id(&job) {
            self.engine.pause(j);
        }
    }

    pub fn resume(&self, job: String) {
        if let Some(j) = id(&job) {
            self.engine.resume(j);
        }
    }

    pub fn pause_all(&self) {
        self.engine.pause_all();
    }

    pub fn resume_all(&self) {
        self.engine.resume_all();
    }

    pub fn start_processing(&self, job: String) {
        if let Some(j) = id(&job) {
            self.engine.start_processing(j);
        }
    }

    pub fn set_category(&self, job: String, category: Option<String>) {
        if let Some(j) = id(&job) {
            self.engine.set_category(j, category.as_deref());
        }
    }

    pub fn set_job_password(&self, job: String, password: String) {
        if let Some(j) = id(&job) {
            self.engine.set_job_password(j, &password);
        }
    }

    pub fn remove(&self, job: String, delete_files: bool) {
        if let Some(j) = id(&job) {
            self.engine.remove(j, delete_files);
        }
    }

    pub fn clear_finished(&self) {
        self.engine.clear_finished();
    }

    pub fn move_job(&self, job: String, to: u32) {
        if let Some(j) = id(&job) {
            self.engine.move_job(j, to as usize);
        }
    }

    pub fn move_up(&self, job: String) {
        if let Some(j) = id(&job) {
            self.engine.move_up(j);
        }
    }

    pub fn move_down(&self, job: String) {
        if let Some(j) = id(&job) {
            self.engine.move_down(j);
        }
    }

    pub fn move_to_top(&self, job: String) {
        if let Some(j) = id(&job) {
            self.engine.move_to_top(j);
        }
    }

    pub fn move_to_bottom(&self, job: String) {
        if let Some(j) = id(&job) {
            self.engine.move_to_bottom(j);
        }
    }

    pub fn set_priority(&self, job: String, priority: i32) {
        if let (Some(j), Some(p)) = (id(&job), JobPriority::from_raw(priority as i64)) {
            self.engine.set_priority(j, p);
        }
    }

    pub fn sort_queue(&self, key: FfiSortKey) {
        self.engine.sort_queue(match key {
            FfiSortKey::Name => SortKey::Name,
            FfiSortKey::Size => SortKey::Size,
            FfiSortKey::Age => SortKey::Age,
            FfiSortKey::Remaining => SortKey::Remaining,
        });
    }

    pub fn set_skipped(&self, job: String, file: String, skipped: bool) {
        if let (Some(j), Some(f)) = (id(&job), id(&file)) {
            self.engine.set_skipped(j, f, skipped);
        }
    }

    pub fn fetch_recovery_files(&self, job: String) {
        if let Some(j) = id(&job) {
            self.engine.fetch_recovery_files(j);
        }
    }

    pub fn can_change_files(&self, job: String) -> bool {
        id(&job).is_some_and(|j| self.engine.can_change_files(j))
    }
}
