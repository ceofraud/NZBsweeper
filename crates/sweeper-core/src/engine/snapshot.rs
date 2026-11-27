//! Immutable views of the engine state for frontends.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::{Core, ServerStatus, State, VpnStatus};
use crate::model::{Job, JobPriority, JobState};
use crate::tools::ExternalTools;

#[derive(Debug, Clone, PartialEq)]
pub struct JobSummary {
    pub id: Uuid,
    /// The integer id the remote API uses.
    pub api_id: i64,
    pub title: String,
    pub nzb_file_name: String,
    pub state: JobState,
    pub status_text: String,
    pub is_paused: bool,
    pub priority: JobPriority,
    pub password: Option<String>,
    pub category: Option<String>,
    pub added_date: DateTime<Utc>,
    pub post_date: Option<DateTime<Utc>>,
    pub working_directory: PathBuf,
    pub completed_path: Option<PathBuf>,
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
    /// Extra PAR2 volumes are being fetched for a repair.
    pub awaiting_repair_blocks: bool,
    /// Some downloaded article had a bad size or CRC.
    pub has_damaged_files: bool,
    /// The biggest file to download, which names the release's type.
    pub main_file_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileSummary {
    pub id: Uuid,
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

impl FileSummary {
    pub fn progress(&self) -> f64 {
        if self.total_bytes > 0 { (self.downloaded_bytes as f64 / self.total_bytes as f64).min(1.0) } else { 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub version: u64,
    pub jobs: Vec<JobSummary>,
    /// Bytes per second over all connections, averaged over a few seconds.
    pub speed: i64,
    /// `speed` once per second over the last two minutes, oldest first.
    pub speed_graph: Vec<i64>,
    /// Bytes received from news servers in the current calendar month.
    pub transferred_this_month: i64,
    pub server_status: HashMap<Uuid, ServerStatus>,
    pub tools: ExternalTools,
    pub last_error: Option<String>,
    pub is_downloading: bool,
    pub is_running: bool,
    pub remaining_bytes: i64,
    pub active_connections: i64,
    pub total_connections: i64,
    pub categories: Vec<String>,
    /// Changes whenever the settings change, so frontends re-read them only then.
    pub settings_revision: u64,
    /// Whether downloads go through a VPN (with the VPN check or "only through a VPN" on).
    pub vpn: VpnStatus,
    /// What the file lists show besides the job summaries.
    files_fingerprint: u64,
}

impl Snapshot {
    /// Equal apart from `version`: nothing a frontend shows has changed.
    pub(crate) fn same_content(&self, other: &Snapshot) -> bool {
        // Destructured so a new field cannot be forgotten here.
        let Snapshot {
            version: _,
            jobs,
            speed,
            speed_graph,
            transferred_this_month,
            server_status,
            tools,
            last_error,
            is_downloading,
            is_running,
            remaining_bytes,
            active_connections,
            total_connections,
            categories,
            settings_revision,
            vpn,
            files_fingerprint,
        } = self;
        *settings_revision == other.settings_revision
            && *vpn == other.vpn
            && *files_fingerprint == other.files_fingerprint
            && *speed == other.speed
            && *transferred_this_month == other.transferred_this_month
            && *is_downloading == other.is_downloading
            && *is_running == other.is_running
            && *remaining_bytes == other.remaining_bytes
            && *active_connections == other.active_connections
            && *total_connections == other.total_connections
            && *last_error == other.last_error
            && *speed_graph == other.speed_graph
            && *server_status == other.server_status
            && *tools == other.tools
            && *categories == other.categories
            && *jobs == other.jobs
    }
}

/// The parts of every file the file lists show that the job summaries do not already cover.
fn files_fingerprint(jobs: &[Job]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for job in jobs {
        job.id.hash(&mut hasher);
        for f in &job.files {
            (&f.name, f.downloaded_bytes, f.is_skipped, f.is_complete, f.crc_failed).hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Stable 31-bit id derived from the job's UUID (clients such as Sonarr parse it as a signed 32-bit int).
pub fn api_id(id: Uuid) -> i64 {
    let b = id.as_bytes();
    (i64::from(b[0]) << 24 | i64::from(b[1]) << 16 | i64::from(b[2]) << 8 | i64::from(b[3])) & 0x7FFF_FFFF
}

pub(crate) fn summarize(job: &Job, state: &State) -> JobSummary {
    JobSummary {
        id: job.id,
        api_id: api_id(job.id),
        title: job.title.clone(),
        nzb_file_name: job.nzb_file_name.clone(),
        state: job.state,
        status_text: job.status_text(),
        is_paused: job.is_paused,
        priority: job.priority,
        password: job.password.clone(),
        category: job.category.clone(),
        added_date: job.added_date,
        post_date: job.post_date,
        working_directory: job.working_directory.clone(),
        completed_path: job.completed_path.clone(),
        status_detail: job.status_detail.clone(),
        progress: job.progress(),
        speed: job.speed,
        total_bytes: job.total_bytes(),
        downloaded_bytes: job.downloaded_bytes(),
        remaining_bytes: job.remaining_bytes(),
        total_article_count: job.total_article_count() as i64,
        failed_article_count: job.failed_article_count,
        file_count: job.files.len() as i64,
        skipped_file_count: job.files.iter().filter(|f| f.is_skipped).count() as i64,
        has_skipped_par2: job.files.iter().any(|f| f.is_par2() && f.is_skipped),
        can_change_files: state.can_change_files(job),
        used_smart_par2_skip: job.used_smart_par2_skip,
        awaiting_repair_blocks: job.awaiting_repair_blocks,
        has_damaged_files: job.downloadable_files().any(|f| f.crc_failed),
        main_file_name: job.downloadable_files().max_by_key(|f| f.total_bytes).map(|f| f.name.clone()),
    }
}

impl State {
    pub(crate) fn snapshot(&self, version: u64) -> Snapshot {
        Snapshot {
            version,
            jobs: self.jobs.iter().map(|j| summarize(j, self)).collect(),
            speed: self.speed,
            speed_graph: self.speed_graph.clone(),
            transferred_this_month: self.transferred_this_month,
            server_status: self.server_status.clone(),
            tools: self.tools.clone(),
            last_error: self.last_error.clone(),
            is_downloading: self.is_downloading(),
            is_running: self.is_running,
            remaining_bytes: self.remaining_bytes(),
            active_connections: self.active_connections(),
            total_connections: self.total_connections(),
            categories: self.categories(),
            settings_revision: self.settings_revision,
            vpn: self.vpn.clone(),
            files_fingerprint: files_fingerprint(&self.jobs),
        }
    }
}

impl Core {
    /// The files of one job, in download order.
    /// The job's files. Once done, the files it left behind on disk: the
    /// cleaned-up PAR2s, NFOs and extracted archives are gone, renamed files show their new names, and
    /// sizes are the sizes on disk, biggest first.
    pub fn job_files(&self, job: Uuid) -> Vec<FileSummary> {
        let done_folder = {
            let st = self.state.lock();
            st.jobs.iter().find(|j| j.id == job && j.state == JobState::Done).map(|j| j.completed_path.clone().unwrap_or_else(|| j.working_directory.clone()))
        };
        if let Some(folder) = done_folder {
            let result = self.done_files(&folder);
            if !result.is_empty() {
                return result;
            }
        }
        let st = self.state.lock();
        let Some(job) = st.jobs.iter().find(|j| j.id == job) else { return Vec::new() };
        job.files
            .iter()
            .map(|f| FileSummary {
                id: f.id,
                name: f.name.clone(),
                subject: f.subject.clone(),
                total_bytes: f.total_bytes,
                downloaded_bytes: f.downloaded_bytes,
                is_skipped: f.is_skipped,
                is_complete: f.is_complete,
                is_par2: f.is_par2(),
                is_par2_volume: f.is_par2_volume(),
                crc_failed: f.crc_failed,
                article_count: f.articles.len() as i64,
                failed_articles: f.failed_articles() as i64,
            })
            .collect()
    }

    /// A finished job's files on disk, read again at most every few seconds. Frontends ask on every
    /// snapshot change (several times a second while another job downloads), and walking the folder
    /// each time would keep the disk busy from their UI thread.
    fn done_files(&self, folder: &std::path::Path) -> Vec<FileSummary> {
        const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(2);
        let mut cache = self.done_files.lock();
        if let Some((cached, read, files)) = cache.as_ref()
            && cached == folder
            && read.elapsed() < FRESH_FOR
        {
            return files.clone();
        }
        let files = result_files(folder);
        *cache = Some((folder.to_path_buf(), std::time::Instant::now(), files.clone()));
        files
    }

    pub fn job(&self, job: Uuid) -> Option<JobSummary> {
        let st = self.state.lock();
        st.jobs.iter().find(|j| j.id == job).map(|j| summarize(j, &st))
    }
}

/// The files of a finished download, read from disk (the folder, or the single file it was unwrapped to).
fn result_files(path: &std::path::Path) -> Vec<FileSummary> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, i64)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                walk(&path, root, out);
            } else if !entry.file_name().to_string_lossy().starts_with('.') {
                let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
                out.push((name, meta.len() as i64));
            }
        }
    }
    let mut found = Vec::new();
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => walk(path, path, &mut found),
        Ok(meta) => found.push((path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), meta.len() as i64)),
        Err(_) => return Vec::new(),
    }
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    found
        .into_iter()
        .map(|(name, size)| {
            // Stable ids, so a list that redraws keeps its rows.
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            name.hash(&mut h);
            let lower = name.to_lowercase();
            FileSummary {
                id: Uuid::from_u64_pair(h.finish(), size as u64),
                is_par2: lower.ends_with(".par2"),
                is_par2_volume: lower.ends_with(".par2") && lower.contains(".vol"),
                name,
                subject: String::new(),
                total_bytes: size,
                downloaded_bytes: size,
                is_skipped: false,
                is_complete: true,
                crc_failed: false,
                article_count: 0,
                failed_articles: 0,
            }
        })
        .collect()
}
