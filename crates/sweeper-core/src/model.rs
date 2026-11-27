//! Queue model: jobs (one per NZB), their files and the articles (yEnc parts) of each file.

use std::collections::BTreeSet;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::naming::recovery_blocks_in_par2_name;

/// NZB lifecycle states. Raw values are persisted in the queue database and exposed by the remote API,
/// so they must stay stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum JobState {
    Adding = -1,
    Queued = 0,
    Downloading = 1,
    WaitingForSave = 2,
    Saving = 3,
    WaitingForProcessing = 4,
    PasswordProtected = 5,
    QueuedForProcessing = 6,
    WaitingForUser = 7,
    Checking = 8,
    Repairing = 9,
    Joining = 10,
    WaitingForFurtherProcessing = 11,
    JoiningSplitFiles = 12,
    WaitingForDecompress = 13,
    Decompressing = 14,
    DecompressFinished = 15,
    CheckingObfuscation = 16,
    WaitingForCleanup = 17,
    CleaningUp = 18,
    CleanedUp = 19,
    MovingToCompleted = 20,
    MovedToCompleted = 21,
    Done = 22,
    DecompressFailed = 23,
    CheckFailed = 24,
    MoveFailed = 25,
    BadlyEncoded = 26,
}

impl JobState {
    pub const ALL: [JobState; 28] = [
        JobState::Adding,
        JobState::Queued,
        JobState::Downloading,
        JobState::WaitingForSave,
        JobState::Saving,
        JobState::WaitingForProcessing,
        JobState::PasswordProtected,
        JobState::QueuedForProcessing,
        JobState::WaitingForUser,
        JobState::Checking,
        JobState::Repairing,
        JobState::Joining,
        JobState::WaitingForFurtherProcessing,
        JobState::JoiningSplitFiles,
        JobState::WaitingForDecompress,
        JobState::Decompressing,
        JobState::DecompressFinished,
        JobState::CheckingObfuscation,
        JobState::WaitingForCleanup,
        JobState::CleaningUp,
        JobState::CleanedUp,
        JobState::MovingToCompleted,
        JobState::MovedToCompleted,
        JobState::Done,
        JobState::DecompressFailed,
        JobState::CheckFailed,
        JobState::MoveFailed,
        JobState::BadlyEncoded,
    ];

    pub fn raw(self) -> i32 {
        self as i32
    }

    pub fn from_raw(raw: i64) -> Option<JobState> {
        JobState::ALL.into_iter().find(|s| s.raw() as i64 == raw)
    }

    pub fn label(self) -> &'static str {
        use JobState::*;
        match self {
            Adding => "Adding to Queue",
            Queued => "Waiting for download",
            Downloading => "Downloading",
            WaitingForSave => "Waiting for save",
            Saving => "Saving",
            WaitingForProcessing => "Waiting for processing",
            PasswordProtected => "Password protected archives found",
            QueuedForProcessing => "Queued for processing",
            WaitingForUser => "Press Resume for processing",
            Checking => "Checking",
            Repairing => "Repairing",
            Joining | JoiningSplitFiles => "Joining",
            WaitingForFurtherProcessing => "Waiting for further processing",
            WaitingForDecompress => "Waiting for decompress",
            Decompressing => "Decompressing",
            DecompressFinished => "Decompress finished",
            CheckingObfuscation => "Checking for obfuscation",
            WaitingForCleanup => "Waiting for cleanup",
            CleaningUp => "Cleaning up",
            CleanedUp => "Cleaned up",
            MovingToCompleted => "Moving to Completed",
            MovedToCompleted => "Moved to Completed",
            Done => "Done",
            DecompressFailed => "Decompress failed",
            CheckFailed => "Check failed, data corrupt",
            MoveFailed => "Move failed (disk full?)",
            BadlyEncoded => "Badly encoded download",
        }
    }

    pub fn is_download_phase(self) -> bool {
        matches!(self, JobState::Queued | JobState::Downloading)
    }

    pub fn is_finished(self) -> bool {
        self == JobState::Done || self.is_failure()
    }

    pub fn is_failure(self) -> bool {
        matches!(self, JobState::DecompressFailed | JobState::CheckFailed | JobState::MoveFailed | JobState::BadlyEncoded)
    }

    pub fn is_processing(self) -> bool {
        self.raw() >= JobState::WaitingForProcessing.raw() && !self.is_finished() && self != JobState::PasswordProtected
    }

    /// States in which `processing_progress` drives the progress bar.
    pub fn shows_processing_progress(self) -> bool {
        use JobState::*;
        matches!(
            self,
            Checking | Repairing | Joining | JoiningSplitFiles | Decompressing | CheckingObfuscation | CleaningUp | MovingToCompleted
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[repr(i32)]
pub enum JobPriority {
    Low = -1,
    #[default]
    Normal = 0,
    High = 1,
}

impl JobPriority {
    pub const ALL: [JobPriority; 3] = [JobPriority::High, JobPriority::Normal, JobPriority::Low];

    pub fn raw(self) -> i32 {
        self as i32
    }

    pub fn from_raw(raw: i64) -> Option<JobPriority> {
        match raw {
            -1 => Some(JobPriority::Low),
            0 => Some(JobPriority::Normal),
            1 => Some(JobPriority::High),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            JobPriority::Low => "Low",
            JobPriority::Normal => "Normal",
            JobPriority::High => "High",
        }
    }
}

impl Serialize for JobPriority {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i32(self.raw())
    }
}

impl<'de> Deserialize<'de> for JobPriority {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(JobPriority::from_raw(i64::deserialize(d)?).unwrap_or_default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ArticleState {
    Queued = 0,
    Downloading = 1,
    Done = 2,
    Failed = 3,
}

impl ArticleState {
    pub fn from_raw(raw: i64) -> ArticleState {
        match raw {
            1 => ArticleState::Downloading,
            2 => ArticleState::Done,
            3 => ArticleState::Failed,
            _ => ArticleState::Queued,
        }
    }

    pub fn is_settled(self) -> bool {
        matches!(self, ArticleState::Done | ArticleState::Failed)
    }
}

/// One NNTP article (yEnc part).
#[derive(Debug, Clone)]
pub struct Article {
    pub message_id: String,
    pub number: i64,
    pub bytes: i64,
    pub state: ArticleState,
    /// Servers that already tried (and missed) this article.
    pub tried_servers: Vec<Uuid>,
    pub crc_valid: bool,
}

impl Article {
    pub fn new(message_id: String, number: i64, bytes: i64) -> Article {
        Article { message_id, number, bytes, state: ArticleState::Queued, tried_servers: Vec::new(), crc_valid: false }
    }

    pub fn was_tried_by(&self, server: Uuid) -> bool {
        self.tried_servers.contains(&server)
    }

    pub fn mark_tried(&mut self, server: Uuid) {
        if !self.was_tried_by(server) {
            self.tried_servers.push(server);
        }
    }

    /// Every server in `servers` already tried this article.
    pub fn tried_by_all<'a>(&self, mut servers: impl Iterator<Item = &'a Uuid>) -> bool {
        servers.all(|s| self.was_tried_by(*s))
    }
}

#[derive(Debug, Clone)]
pub struct JobFile {
    pub id: Uuid,
    pub name: String,
    /// On-disk name while downloading; fixed at creation so renames never orphan in-flight writes.
    pub partial_name: String,
    pub subject: String,
    pub groups: Vec<String>,
    pub post_date: Option<DateTime<Utc>>,
    pub total_bytes: i64,
    /// Held back by smart downloading (PAR2 recovery volumes) or skipped by the user.
    pub is_skipped: bool,
    pub downloaded_bytes: i64,
    /// Every article is settled and the `.partial` file has been renamed to its final name.
    pub is_complete: bool,
    pub crc_failed: bool,
    pub articles: Vec<Article>,
    /// Primary servers scan forward from here; everything before it is taken or settled.
    pub(crate) next_article: usize,
    /// Queued articles that some server already missed: the only ones backup servers look at.
    pub(crate) retries: BTreeSet<usize>,
    pub(crate) settled_articles: usize,
    pub(crate) is_finalizing: bool,
    pub(crate) name_from_yenc: bool,
}

impl JobFile {
    pub fn new(
        name: String,
        partial_name: String,
        subject: String,
        groups: Vec<String>,
        post_date: Option<DateTime<Utc>>,
        articles: Vec<Article>,
        is_skipped: bool,
    ) -> JobFile {
        let total_bytes = articles.iter().map(|a| a.bytes).sum();
        let settled_articles = articles.iter().filter(|a| a.state.is_settled()).count();
        let retries = articles
            .iter()
            .enumerate()
            .filter(|(_, a)| a.state == ArticleState::Queued && !a.tried_servers.is_empty())
            .map(|(i, _)| i)
            .collect();
        JobFile {
            id: Uuid::new_v4(),
            name,
            partial_name,
            subject,
            groups,
            post_date,
            total_bytes,
            is_skipped,
            downloaded_bytes: 0,
            is_complete: false,
            crc_failed: false,
            articles,
            next_article: 0,
            retries,
            settled_articles,
            is_finalizing: false,
            name_from_yenc: false,
        }
    }

    pub fn is_settled(&self) -> bool {
        self.settled_articles == self.articles.len()
    }

    pub fn failed_articles(&self) -> usize {
        self.articles.iter().filter(|a| a.state == ArticleState::Failed).count()
    }

    pub fn is_par2(&self) -> bool {
        crate::naming::has_suffix_ignore_case(&self.name, ".par2")
    }

    pub fn is_par2_volume(&self) -> bool {
        self.is_par2() && recovery_blocks_in_par2_name(&self.name).is_some()
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: Uuid,
    pub title: String,
    pub nzb_file_name: String,
    pub state: JobState,
    pub is_paused: bool,
    pub priority: JobPriority,
    pub password: Option<String>,
    pub category: Option<String>,
    pub added_date: DateTime<Utc>,
    pub post_date: Option<DateTime<Utc>>,
    /// Where articles are written while downloading and processing.
    pub working_directory: PathBuf,
    /// Final location after "Move to Completed".
    pub completed_path: Option<PathBuf>,
    pub status_detail: Option<String>,
    pub processing_progress: f64,
    /// Bytes per second.
    pub speed: i64,
    pub files: Vec<JobFile>,
    pub failed_article_count: i64,
    /// Set once post-processing asked for extra PAR2 volumes; the next processing pass repairs.
    pub awaiting_repair_blocks: bool,
    pub used_smart_par2_skip: bool,
}

impl Job {
    pub fn new(title: String, nzb_file_name: String, files: Vec<JobFile>, working_directory: PathBuf) -> Job {
        let post_date = files.iter().filter_map(|f| f.post_date).min();
        Job {
            id: Uuid::new_v4(),
            title,
            nzb_file_name,
            state: JobState::Queued,
            is_paused: false,
            priority: JobPriority::Normal,
            password: None,
            category: None,
            added_date: Utc::now(),
            post_date,
            working_directory,
            completed_path: None,
            status_detail: None,
            processing_progress: 0.0,
            speed: 0,
            files,
            failed_article_count: 0,
            awaiting_repair_blocks: false,
            used_smart_par2_skip: false,
        }
    }

    /// Files that will be downloaded (skipped PAR2 volumes and samples excluded).
    pub fn downloadable_files(&self) -> impl Iterator<Item = &JobFile> {
        self.files.iter().filter(|f| !f.is_skipped)
    }

    pub fn total_bytes(&self) -> i64 {
        self.downloadable_files().map(|f| f.total_bytes).sum()
    }

    /// Derived from the same files as `total_bytes`, so skipping a half-downloaded file keeps progress honest.
    pub fn downloaded_bytes(&self) -> i64 {
        self.downloadable_files().map(|f| f.downloaded_bytes).sum()
    }

    pub fn remaining_bytes(&self) -> i64 {
        (self.total_bytes() - self.downloaded_bytes()).max(0)
    }

    pub fn total_article_count(&self) -> usize {
        self.files.iter().map(|f| f.articles.len()).sum()
    }

    /// Download progress until a processing step runs, then that step's progress.
    pub fn progress(&self) -> f64 {
        if self.state == JobState::Done {
            1.0
        } else if self.state.shows_processing_progress() {
            self.processing_progress
        } else {
            let total = self.total_bytes();
            if total > 0 { (self.downloaded_bytes() as f64 / total as f64).min(1.0) } else { 0.0 }
        }
    }

    pub fn status_text(&self) -> String {
        let base = if self.state == JobState::Downloading && self.speed == 0 && self.progress() >= 1.0 {
            JobState::Saving.label().to_string()
        } else if let Some(detail) = self
            .status_detail
            .as_ref()
            .filter(|_| self.state.is_processing() || self.state.is_failure() || self.state == JobState::PasswordProtected)
        {
            format!("{}: {detail}", self.state.label())
        } else {
            self.state.label().to_string()
        };
        if self.is_paused { format!("Paused, {base}") } else { base }
    }

    pub(crate) fn all_files_settled(&self) -> bool {
        self.files.iter().all(|f| f.is_skipped || f.is_complete)
    }

    /// All articles decoded with a matching yEnc CRC and nothing failed — PAR2 verification can be skipped.
    pub fn looks_intact(&self) -> bool {
        self.failed_article_count == 0 && self.downloadable_files().all(|f| !f.crc_failed)
    }

    pub fn file(&self, id: Uuid) -> Option<&JobFile> {
        self.files.iter().find(|f| f.id == id)
    }
}
