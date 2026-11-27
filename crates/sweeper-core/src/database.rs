//! Queue state in SQLite. Tables: `NZB`, `File`, `FileArticle`, `FileGroup`, `Parameters`.
//! The schema and SQL match the Swift app, so an existing `NZBsweeper.sqlite` loads unchanged.

use std::path::Path;
use std::sync::mpsc;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::model::{Article, ArticleState, JobState};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS NZB (
 id INTEGER PRIMARY KEY, uiTitle TEXT, destinationPath TEXT, nzbFileName TEXT, statusText TEXT,
 isPaused INTEGER, state INTEGER, totalDownloadSize INTEGER, downloadedSize INTEGER, progress INTEGER,
 usedSmartPar2Skip INTEGER, nzbHash TEXT, usedPauseOnPasswordProtectedNZB INTEGER, queuePosition INTEGER,
 totalArticleCount INTEGER, failedArticleCount INTEGER, downloadedArticleCount INTEGER, downloadArticleCount INTEGER,
 usedPauseOnTooManyFailedArticles INTEGER, downloadGroudUUID TEXT, usedPauseOnSFVChecksumFailed INTEGER,
 addedViaRSSWatchName TEXT, invalidFileSubjectsInNZB INTEGER, addNZBHTTPHeaders TEXT, uniqueID TEXT,
 usedPauseOnJunkDownload INTEGER, explicitlySetUITitle INTEGER, corruptedArticleBytes INTEGER,
 priority INTEGER, password TEXT, category TEXT, addedDate REAL, completedPath TEXT,
 awaitingRepairBlocks INTEGER, statusDetail TEXT);
CREATE TABLE IF NOT EXISTS File (
 id INTEGER PRIMARY KEY, nzbid INTEGER, path TEXT, fileName TEXT, state INTEGER, fileSize INTEGER,
 downloadedSize INTEGER, totalDownloadSize INTEGER, extractPasswordRequired INTEGER, extractPasswordHasHintFiles INTEGER,
 extractPassword TEXT, isSmartCheckable INTEGER, postDate INTEGER, crc32 INTEGER, crc32CheckFailed INTEGER,
 isUUEncoded INTEGER, uuencodeSegmentSize INTEGER, uniqueID TEXT, dontCopyFilenameFromUsenet INTEGER,
 totalArticleCount INTEGER, downloadedArticleCount INTEGER, failedArticleCount INTEGER,
 subject TEXT, isSkipped INTEGER, partialName TEXT,
 FOREIGN KEY (nzbid) REFERENCES NZB(id));
CREATE TABLE IF NOT EXISTS FileArticle (
 id INTEGER PRIMARY KEY, fileid INTEGER, articleId TEXT, state INTEGER, articleSize INTEGER,
 downloadedArticleSize INTEGER, fileStartIndex INTEGER, fileEndIndex INTEGER, hasValidCRC INTEGER, segmentNumber INTEGER,
 FOREIGN KEY (fileid) REFERENCES File(id));
CREATE TABLE IF NOT EXISTS FileGroup (fileid INTEGER, groupName TEXT, FOREIGN KEY (fileid) REFERENCES File(id));
CREATE TABLE IF NOT EXISTS Parameters (key TEXT PRIMARY KEY, value TEXT);
CREATE INDEX IF NOT EXISTS idx_File_nzbid ON File(nzbid);
CREATE INDEX IF NOT EXISTS idx_FileArticle_fileid ON FileArticle(fileid);
CREATE INDEX IF NOT EXISTS idx_FileGroup_fileid ON FileGroup(fileid);
"#;

#[derive(Debug, Clone)]
pub struct JobRecord {
    pub unique_id: Uuid,
    pub title: String,
    pub nzb_file_name: String,
    pub working_directory: String,
    pub state: i64,
    pub is_paused: bool,
    pub priority: i64,
    pub password: Option<String>,
    pub category: Option<String>,
    pub added_date: DateTime<Utc>,
    pub completed_path: Option<String>,
    pub status_detail: Option<String>,
    pub downloaded_bytes: i64,
    pub failed_article_count: i64,
    pub awaiting_repair_blocks: bool,
    pub used_smart_par2_skip: bool,
    pub files: Vec<FileRecord>,
}

#[derive(Debug, Clone)]
pub struct FileRecord {
    pub name: String,
    pub partial_name: String,
    pub subject: String,
    pub groups: Vec<String>,
    pub post_date: Option<DateTime<Utc>>,
    pub is_skipped: bool,
    pub is_complete: bool,
    pub crc_failed: bool,
    pub downloaded_bytes: i64,
    pub articles: Vec<Article>,
}

/// An article as the database stores it: in-flight articles are stored as queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredArticle {
    pub state: ArticleState,
    pub crc_valid: bool,
}

impl StoredArticle {
    pub fn of(article: &Article) -> StoredArticle {
        let state = if article.state == ArticleState::Downloading { ArticleState::Queued } else { article.state };
        StoredArticle { state, crc_valid: article.crc_valid }
    }
}

/// The parts of a stored job that can change after it was added. Its files and articles never change
/// in number, and subjects, groups, message ids and sizes are fixed, so an update leaves those rows be.
#[derive(Debug, Clone)]
pub struct JobUpdate {
    pub unique_id: Uuid,
    pub title: String,
    pub state: i64,
    pub is_paused: bool,
    pub priority: i64,
    pub password: Option<String>,
    pub category: Option<String>,
    pub completed_path: Option<String>,
    pub status_detail: Option<String>,
    /// Of the files that are not skipped.
    pub total_bytes: i64,
    pub downloaded_bytes: i64,
    pub failed_article_count: i64,
    pub awaiting_repair_blocks: bool,
    pub used_smart_par2_skip: bool,
    pub files: Vec<FileUpdate>,
}

#[derive(Debug, Clone)]
pub struct FileUpdate {
    pub name: String,
    pub is_skipped: bool,
    pub is_complete: bool,
    pub crc_failed: bool,
    pub downloaded_bytes: i64,
    pub articles: Vec<StoredArticle>,
}

/// One job for [`StateDatabase::save_changes`].
#[derive(Debug, Clone)]
pub enum JobChange {
    /// Written from scratch (a new job, or every job again after a failed write).
    Full(JobRecord),
    /// A job that is stored already: only what changed is written.
    Update(JobUpdate),
}

impl JobChange {
    fn id(&self) -> Uuid {
        match self {
            JobChange::Full(r) => r.unique_id,
            JobChange::Update(u) => u.unique_id,
        }
    }

    /// Folds a newer change of the same job into this one. A full record that was not written yet
    /// takes the update's values, so the job is still inserted.
    fn merge(&mut self, newer: JobChange) {
        match (&mut *self, newer) {
            (JobChange::Full(record), JobChange::Update(update)) => record.apply(&update),
            (_, newer) => *self = newer,
        }
    }
}

impl JobRecord {
    fn apply(&mut self, u: &JobUpdate) {
        self.title.clone_from(&u.title);
        self.state = u.state;
        self.is_paused = u.is_paused;
        self.priority = u.priority;
        self.password.clone_from(&u.password);
        self.category.clone_from(&u.category);
        self.completed_path.clone_from(&u.completed_path);
        self.status_detail.clone_from(&u.status_detail);
        self.downloaded_bytes = u.downloaded_bytes;
        self.failed_article_count = u.failed_article_count;
        self.awaiting_repair_blocks = u.awaiting_repair_blocks;
        self.used_smart_par2_skip = u.used_smart_par2_skip;
        for (file, update) in self.files.iter_mut().zip(&u.files) {
            file.name.clone_from(&update.name);
            file.is_skipped = update.is_skipped;
            file.is_complete = update.is_complete;
            file.crc_failed = update.crc_failed;
            file.downloaded_bytes = update.downloaded_bytes;
            for (article, stored) in file.articles.iter_mut().zip(&update.articles) {
                article.state = stored.state;
                article.crc_valid = stored.crc_valid;
            }
        }
    }
}

/// Row ids and stored values of a job's files and articles, so updates touch only the rows that changed.
struct StoredFile {
    row: i64,
    /// Per article: row id, size and what is stored.
    articles: Vec<(i64, i64, StoredArticle)>,
}

fn mismatch(message: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(message.into())
}

pub struct StateDatabase {
    db: Connection,
    /// Rows of jobs written or read this session; dropped when a write fails, since it rolled back.
    rows: std::collections::HashMap<Uuid, Vec<StoredFile>>,
}

fn upper(id: Uuid) -> String {
    id.hyphenated().encode_upper(&mut Uuid::encode_buffer()).to_string()
}

fn seconds(date: DateTime<Utc>) -> f64 {
    date.timestamp_millis() as f64 / 1000.0
}

fn from_seconds(secs: f64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis((secs * 1000.0) as i64).unwrap_or_default()
}

impl StateDatabase {
    pub fn open(path: &Path) -> rusqlite::Result<StateDatabase> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let db = Connection::open(path)?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
        db.execute_batch(SCHEMA)?;
        Ok(StateDatabase { db, rows: std::collections::HashMap::new() })
    }

    /// Replaces the stored queue with `jobs` in one transaction.
    pub fn save(&mut self, jobs: &[JobRecord]) -> rusqlite::Result<()> {
        let order: Vec<Uuid> = jobs.iter().map(|j| j.unique_id).collect();
        let changes: Vec<JobChange> = jobs.iter().cloned().map(JobChange::Full).collect();
        self.save_changes(&order, &changes)
    }

    /// Brings the stored queue to `order` (every job, in queue order) in one transaction, writing only
    /// the jobs in `changed`. Jobs missing from `order` are deleted; the others keep their rows. An
    /// update of a job that is not stored as expected fails the whole write.
    pub fn save_changes(&mut self, order: &[Uuid], changed: &[JobChange]) -> rusqlite::Result<()> {
        let result = self.write_changes(order, changed);
        if result.is_err() {
            self.rows.clear();
        }
        result
    }

    fn write_changes(&mut self, order: &[Uuid], changed: &[JobChange]) -> rusqlite::Result<()> {
        let rows = &mut self.rows;
        let tx = self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let position: std::collections::HashMap<Uuid, usize> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        let rewritten: std::collections::HashSet<Uuid> =
            changed.iter().filter(|c| matches!(c, JobChange::Full(_))).map(JobChange::id).collect();
        // Existing rows: drop removed and rewritten jobs (and rows whose id cannot be read), keep the rest.
        let existing: Vec<(i64, Option<Uuid>)> = {
            let mut rows = tx.prepare("SELECT id, uniqueID FROM NZB")?;
            rows.query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.and_then(|s| Uuid::parse_str(&s).ok()))))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut kept: Vec<(i64, usize)> = Vec::new();
        let mut kept_rows: std::collections::HashMap<Uuid, i64> = std::collections::HashMap::new();
        {
            let mut delete_groups = tx.prepare("DELETE FROM FileGroup WHERE fileid IN (SELECT id FROM File WHERE nzbid = ?)")?;
            let mut delete_articles = tx.prepare("DELETE FROM FileArticle WHERE fileid IN (SELECT id FROM File WHERE nzbid = ?)")?;
            let mut delete_files = tx.prepare("DELETE FROM File WHERE nzbid = ?")?;
            let mut delete_nzb = tx.prepare("DELETE FROM NZB WHERE id = ?")?;
            let mut seen = std::collections::HashSet::new();
            for (row, id) in existing {
                // A job stored twice (never written that way, but cheap to repair) keeps one copy.
                match id.and_then(|id| position.get(&id).map(|p| (id, *p))) {
                    Some((id, pos)) if !rewritten.contains(&id) && seen.insert(id) => {
                        kept.push((row, pos));
                        kept_rows.insert(id, row);
                    }
                    _ => {
                        if let Some(id) = id {
                            rows.remove(&id);
                        }
                        delete_groups.execute([row])?;
                        delete_articles.execute([row])?;
                        delete_files.execute([row])?;
                        delete_nzb.execute([row])?;
                    }
                }
            }
            let mut move_nzb = tx.prepare("UPDATE NZB SET queuePosition = ? WHERE id = ? AND queuePosition IS NOT ?")?;
            for (row, pos) in &kept {
                move_nzb.execute(params![*pos as i64, row, *pos as i64])?;
            }
        }
        {
            let mut nzb = tx.prepare(
                "INSERT INTO NZB (uiTitle, destinationPath, nzbFileName, statusText, isPaused, state, totalDownloadSize,
                 downloadedSize, failedArticleCount, totalArticleCount, uniqueID, queuePosition, priority,
                 password, category, addedDate, completedPath, awaitingRepairBlocks, statusDetail, usedSmartPar2Skip)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )?;
            let mut file = tx.prepare(
                "INSERT INTO File (nzbid, path, fileName, state, fileSize, downloadedSize, totalDownloadSize, postDate,
                 crc32CheckFailed, totalArticleCount, subject, isSkipped, partialName) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )?;
            let mut article = tx.prepare(
                "INSERT INTO FileArticle (fileid, articleId, state, articleSize, downloadedArticleSize, hasValidCRC, segmentNumber)
                 VALUES (?,?,?,?,?,?,?)",
            )?;
            let mut group = tx.prepare("INSERT INTO FileGroup (fileid, groupName) VALUES (?,?)")?;

            let full = changed.iter().filter_map(|c| match c {
                JobChange::Full(r) => Some(r),
                JobChange::Update(_) => None,
            });
            for job in full.filter(|j| position.contains_key(&j.unique_id)) {
                let position = position[&job.unique_id];
                let total: i64 =
                    job.files.iter().filter(|f| !f.is_skipped).map(|f| f.articles.iter().map(|a| a.bytes).sum::<i64>()).sum();
                let article_count: usize = job.files.iter().map(|f| f.articles.len()).sum();
                let label = JobState::from_raw(job.state).map(|s| s.label());
                nzb.execute(params![
                    job.title,
                    job.working_directory,
                    job.nzb_file_name,
                    label,
                    job.is_paused,
                    job.state,
                    total,
                    job.downloaded_bytes,
                    job.failed_article_count,
                    article_count as i64,
                    upper(job.unique_id),
                    position as i64,
                    job.priority,
                    job.password,
                    job.category,
                    seconds(job.added_date),
                    job.completed_path,
                    job.awaiting_repair_blocks,
                    job.status_detail,
                    job.used_smart_par2_skip,
                ])?;
                let nzb_id = tx.last_insert_rowid();
                let mut stored_files = Vec::with_capacity(job.files.len());
                for f in &job.files {
                    let size: i64 = f.articles.iter().map(|a| a.bytes).sum();
                    file.execute(params![
                        nzb_id,
                        job.working_directory,
                        f.name,
                        if f.is_complete { 2 } else { 0 },
                        size,
                        f.downloaded_bytes,
                        size,
                        f.post_date.map(|d| d.timestamp()),
                        f.crc_failed,
                        f.articles.len() as i64,
                        f.subject,
                        f.is_skipped,
                        f.partial_name,
                    ])?;
                    let file_id = tx.last_insert_rowid();
                    for g in &f.groups {
                        group.execute(params![file_id, g])?;
                    }
                    let mut stored_articles = Vec::with_capacity(f.articles.len());
                    for a in &f.articles {
                        // In-flight articles are re-queued on the next launch.
                        let stored = StoredArticle::of(a);
                        let downloaded = if stored.state == ArticleState::Done { a.bytes } else { 0 };
                        article.execute(params![file_id, a.message_id, stored.state as i32, a.bytes, downloaded, stored.crc_valid, a.number])?;
                        stored_articles.push((tx.last_insert_rowid(), a.bytes, stored));
                    }
                    stored_files.push(StoredFile { row: file_id, articles: stored_articles });
                }
                rows.insert(job.unique_id, stored_files);
            }
        }
        {
            let mut nzb = tx.prepare(
                "UPDATE NZB SET uiTitle = ?, statusText = ?, isPaused = ?, state = ?, totalDownloadSize = ?, downloadedSize = ?,
                 failedArticleCount = ?, priority = ?, password = ?, category = ?, completedPath = ?, awaitingRepairBlocks = ?,
                 statusDetail = ?, usedSmartPar2Skip = ? WHERE id = ?",
            )?;
            let mut file = tx.prepare(
                "UPDATE File SET fileName = ?, state = ?, downloadedSize = ?, crc32CheckFailed = ?, isSkipped = ? WHERE id = ?",
            )?;
            let mut article = tx.prepare("UPDATE FileArticle SET state = ?, downloadedArticleSize = ?, hasValidCRC = ? WHERE id = ?")?;
            let mut file_rows = tx.prepare("SELECT id FROM File WHERE nzbid = ? ORDER BY id")?;
            let mut article_rows = tx.prepare("SELECT id, articleSize, state, hasValidCRC FROM FileArticle WHERE fileid = ? ORDER BY id")?;
            let updates = changed.iter().filter_map(|c| match c {
                JobChange::Update(u) => Some(u),
                JobChange::Full(_) => None,
            });
            for job in updates {
                if !position.contains_key(&job.unique_id) {
                    continue; // removed from the queue meanwhile
                }
                // Not stored after all: fail, so the engine sends every job again in full.
                let Some(&nzb_id) = kept_rows.get(&job.unique_id) else {
                    return Err(mismatch(format!("“{}” is missing from the database", job.title)));
                };
                if let std::collections::hash_map::Entry::Vacant(entry) = rows.entry(job.unique_id) {
                    // Stored by an earlier session: read the row ids once, in the order `load` reads them.
                    let file_ids: Vec<i64> = file_rows.query_map([nzb_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                    let mut stored_files = Vec::with_capacity(file_ids.len());
                    for row in file_ids {
                        let articles = article_rows
                            .query_map([row], |r| {
                                let state = ArticleState::from_raw(r.get::<_, Option<i64>>(2)?.unwrap_or(0));
                                let crc_valid = r.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0;
                                Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0), StoredArticle { state, crc_valid }))
                            })?
                            .collect::<rusqlite::Result<_>>()?;
                        stored_files.push(StoredFile { row, articles });
                    }
                    entry.insert(stored_files);
                }
                let stored_files = rows.get_mut(&job.unique_id).expect("just inserted");
                if stored_files.len() != job.files.len()
                    || stored_files.iter().zip(&job.files).any(|(s, f)| s.articles.len() != f.articles.len())
                {
                    return Err(mismatch(format!("the stored copy of “{}” does not match the queue", job.title)));
                }
                nzb.execute(params![
                    job.title,
                    JobState::from_raw(job.state).map(|s| s.label()),
                    job.is_paused,
                    job.state,
                    job.total_bytes,
                    job.downloaded_bytes,
                    job.failed_article_count,
                    job.priority,
                    job.password,
                    job.category,
                    job.completed_path,
                    job.awaiting_repair_blocks,
                    job.status_detail,
                    job.used_smart_par2_skip,
                    nzb_id,
                ])?;
                for (stored, f) in stored_files.iter_mut().zip(&job.files) {
                    file.execute(params![
                        f.name,
                        if f.is_complete { 2 } else { 0 },
                        f.downloaded_bytes,
                        f.crc_failed,
                        f.is_skipped,
                        stored.row
                    ])?;
                    for ((row, bytes, was), now) in stored.articles.iter_mut().zip(&f.articles) {
                        if was != now {
                            let downloaded = if now.state == ArticleState::Done { *bytes } else { 0 };
                            article.execute(params![now.state as i32, downloaded, now.crc_valid, *row])?;
                            *was = *now;
                        }
                    }
                }
            }
        }
        tx.commit()
    }

    pub fn load(&self) -> rusqlite::Result<Vec<JobRecord>> {
        let mut nzb = self.db.prepare(
            "SELECT id, uniqueID, uiTitle, nzbFileName, destinationPath, state, isPaused, priority, password, category,
             addedDate, completedPath, statusDetail, downloadedSize, failedArticleCount, awaitingRepairBlocks,
             usedSmartPar2Skip FROM NZB ORDER BY queuePosition",
        )?;
        let mut file = self.db.prepare(
            "SELECT id, fileName, partialName, subject, postDate, isSkipped, state, crc32CheckFailed, downloadedSize
             FROM File WHERE nzbid = ? ORDER BY id",
        )?;
        let mut article = self.db.prepare(
            "SELECT articleId, segmentNumber, articleSize, state, hasValidCRC FROM FileArticle WHERE fileid = ? ORDER BY id",
        )?;
        let mut group = self.db.prepare("SELECT groupName FROM FileGroup WHERE fileid = ?")?;

        let int = |row: &rusqlite::Row, i: usize| -> rusqlite::Result<i64> { Ok(row.get::<_, Option<i64>>(i)?.unwrap_or(0)) };
        let mut jobs = Vec::new();
        let mut rows = nzb.query([])?;
        while let Some(row) = rows.next()? {
            let nzb_id: i64 = row.get(0)?;
            let mut files = Vec::new();
            let mut file_rows = file.query([nzb_id])?;
            while let Some(f) = file_rows.next()? {
                let file_id: i64 = f.get(0)?;
                let groups: Vec<String> = group
                    .query_map([file_id], |r| Ok(r.get::<_, Option<String>>(0)?.unwrap_or_default()))?
                    .collect::<rusqlite::Result<_>>()?;
                let articles: Vec<Article> = article
                    .query_map([file_id], |r| {
                        let mut a = Article::new(r.get::<_, Option<String>>(0)?.unwrap_or_default(), int(r, 1)?, int(r, 2)?);
                        a.state = ArticleState::from_raw(int(r, 3)?);
                        if a.state == ArticleState::Downloading {
                            a.state = ArticleState::Queued;
                        }
                        a.crc_valid = int(r, 4)? != 0;
                        Ok(a)
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let name: String = f.get::<_, Option<String>>(1)?.unwrap_or_else(|| "file".into());
                files.push(FileRecord {
                    partial_name: f.get::<_, Option<String>>(2)?.unwrap_or_else(|| format!("{name}.partial")),
                    name,
                    subject: f.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    groups,
                    post_date: f.get::<_, Option<f64>>(4)?.map(from_seconds),
                    is_skipped: int(f, 5)? != 0,
                    is_complete: int(f, 6)? == 2,
                    crc_failed: int(f, 7)? != 0,
                    downloaded_bytes: int(f, 8)?,
                    articles,
                });
            }
            let unique_id = row
                .get::<_, Option<String>>(1)?
                .and_then(|s| Uuid::parse_str(&s).ok())
                .unwrap_or_else(Uuid::new_v4);
            jobs.push(JobRecord {
                unique_id,
                title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                nzb_file_name: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                working_directory: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                state: int(row, 5)?,
                is_paused: int(row, 6)? != 0,
                priority: int(row, 7)?,
                password: row.get(8)?,
                category: row.get(9)?,
                added_date: from_seconds(row.get::<_, Option<f64>>(10)?.unwrap_or(0.0)),
                completed_path: row.get(11)?,
                status_detail: row.get(12)?,
                downloaded_bytes: int(row, 13)?,
                failed_article_count: int(row, 14)?,
                awaiting_repair_blocks: int(row, 15)? != 0,
                used_smart_par2_skip: int(row, 16)? != 0,
                files,
            });
        }
        Ok(jobs)
    }

    pub fn parameter(&self, key: &str) -> Option<String> {
        self.db
            .query_row("SELECT value FROM Parameters WHERE key = ?", [key], |r| r.get::<_, Option<String>>(0))
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    pub fn set_parameter(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.db.execute("INSERT OR REPLACE INTO Parameters (key, value) VALUES (?, ?)", [key, value]).map(|_| ())
    }
}

/// Queue changes for the store thread: the full queue order plus the jobs that changed.
struct Changes {
    order: Vec<Uuid>,
    changed: std::collections::HashMap<Uuid, JobChange>,
}

impl Changes {
    /// Folds newer changes into these: the newest order and the newest values of each job win.
    fn merge(&mut self, newer: Changes) {
        self.order = newer.order;
        for (id, change) in newer.changed {
            match self.changed.get_mut(&id) {
                Some(older) => older.merge(change),
                None => {
                    self.changed.insert(id, change);
                }
            }
        }
    }
}

enum StoreMessage {
    Save(Changes),
    SetParameter(String, String),
    Flush(std::sync::mpsc::Sender<()>),
}

/// Owns the database after startup on its own thread, so queue writes never block the engine and
/// always land in the order they were sent.
#[derive(Clone)]
pub struct QueueStore {
    sender: mpsc::Sender<StoreMessage>,
}

impl QueueStore {
    pub fn spawn(mut database: StateDatabase, on_error: impl Fn(String) + Send + 'static) -> QueueStore {
        let (sender, receiver) = mpsc::channel::<StoreMessage>();
        std::thread::Builder::new()
            .name("queue-store".into())
            .spawn(move || {
                while let Ok(message) = receiver.recv() {
                    match message {
                        StoreMessage::Save(changes) => {
                            // Saves that queued up meanwhile are written together.
                            let mut pending = Some(changes);
                            while let Ok(next) = receiver.try_recv() {
                                match next {
                                    StoreMessage::Save(newer) => match pending.as_mut() {
                                        Some(p) => p.merge(newer),
                                        None => pending = Some(newer),
                                    },
                                    other => {
                                        if let Some(changes) = pending.take() {
                                            Self::write(&mut database, changes, &on_error);
                                        }
                                        Self::handle(&database, other, &on_error);
                                    }
                                }
                            }
                            if let Some(changes) = pending {
                                Self::write(&mut database, changes, &on_error);
                            }
                        }
                        other => Self::handle(&database, other, &on_error),
                    }
                }
            })
            .expect("spawn queue store thread");
        QueueStore { sender }
    }

    fn write(database: &mut StateDatabase, changes: Changes, on_error: &impl Fn(String)) {
        let changed: Vec<JobChange> = changes.changed.into_values().collect();
        if let Err(e) = database.save_changes(&changes.order, &changed) {
            on_error(format!("Database error: {e}"));
        }
    }

    fn handle(database: &StateDatabase, message: StoreMessage, on_error: &impl Fn(String)) {
        match message {
            StoreMessage::SetParameter(key, value) => {
                if let Err(e) = database.set_parameter(&key, &value) {
                    on_error(format!("Database error: {e}"));
                }
            }
            StoreMessage::Flush(done) => {
                let _ = done.send(());
            }
            StoreMessage::Save(_) => unreachable!(),
        }
    }

    /// Stores the queue in `order`, writing the jobs in `changed` (see [`StateDatabase::save_changes`]).
    /// `on_error` runs when a write fails; the caller should then send every job again, in full.
    pub fn save(&self, order: Vec<Uuid>, changed: Vec<JobChange>) {
        let changed = changed.into_iter().map(|c| (c.id(), c)).collect();
        let _ = self.sender.send(StoreMessage::Save(Changes { order, changed }));
    }

    pub fn set_parameter(&self, key: &str, value: &str) {
        let _ = self.sender.send(StoreMessage::SetParameter(key.into(), value.into()));
    }

    /// Blocks until everything sent before has been written.
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.sender.send(StoreMessage::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(title: &str, articles: i64) -> JobRecord {
        JobRecord {
            unique_id: Uuid::new_v4(),
            title: title.into(),
            nzb_file_name: format!("{title}.nzb"),
            working_directory: format!("/tmp/{title}"),
            state: 0,
            is_paused: false,
            priority: 0,
            password: None,
            category: None,
            added_date: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
            completed_path: None,
            status_detail: None,
            downloaded_bytes: 0,
            failed_article_count: 0,
            awaiting_repair_blocks: false,
            used_smart_par2_skip: false,
            files: vec![FileRecord {
                name: format!("{title}.bin"),
                partial_name: format!("{title}.bin.partial"),
                subject: title.into(),
                groups: vec!["a.b".into()],
                post_date: None,
                is_skipped: false,
                is_complete: false,
                crc_failed: false,
                downloaded_bytes: 0,
                articles: (1..=articles).map(|n| Article::new(format!("{title}{n}@x"), n, 100)).collect(),
            }],
        }
    }

    fn row_id(db: &StateDatabase, id: Uuid) -> i64 {
        db.db.query_row("SELECT id FROM NZB WHERE uniqueID = ?", [upper(id)], |r| r.get(0)).unwrap()
    }

    #[test]
    fn saves_only_changed_jobs_and_keeps_the_order() {
        let dir = sweeper_testkit::temp_dir("incremental_save");
        let mut db = StateDatabase::open(&dir.join("q.sqlite")).unwrap();
        let (a, b, c) = (job("a", 3), job("b", 2), job("c", 1));
        db.save(&[a.clone(), b.clone(), c.clone()]).unwrap();
        let b_row = row_id(&db, b.unique_id);

        // Reorder to b, a; a got an article done; c was removed; b is unchanged.
        let mut a2 = a.clone();
        a2.files[0].articles[1].state = ArticleState::Done;
        a2.is_paused = true;
        db.save_changes(&[b.unique_id, a.unique_id], &[JobChange::Full(a2)]).unwrap();

        let loaded = db.load().unwrap();
        assert_eq!(loaded.iter().map(|j| j.title.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert!(loaded[1].is_paused);
        assert_eq!(loaded[1].files[0].articles[1].state, ArticleState::Done);
        assert_eq!(loaded[0].files[0].articles.len(), 2);
        assert_eq!(row_id(&db, b.unique_id), b_row, "an unchanged job keeps its rows");
        let orphans: i64 = db.db.query_row("SELECT COUNT(*) FROM FileArticle WHERE fileid NOT IN (SELECT id FROM File)", [], |r| r.get(0)).unwrap();
        assert_eq!(orphans, 0);
    }

    fn update_of(record: &JobRecord) -> JobUpdate {
        JobUpdate {
            unique_id: record.unique_id,
            title: record.title.clone(),
            state: record.state,
            is_paused: record.is_paused,
            priority: record.priority,
            password: record.password.clone(),
            category: record.category.clone(),
            completed_path: record.completed_path.clone(),
            status_detail: record.status_detail.clone(),
            total_bytes: 0,
            downloaded_bytes: record.downloaded_bytes,
            failed_article_count: record.failed_article_count,
            awaiting_repair_blocks: record.awaiting_repair_blocks,
            used_smart_par2_skip: record.used_smart_par2_skip,
            files: record
                .files
                .iter()
                .map(|f| FileUpdate {
                    name: f.name.clone(),
                    is_skipped: f.is_skipped,
                    is_complete: f.is_complete,
                    crc_failed: f.crc_failed,
                    downloaded_bytes: f.downloaded_bytes,
                    articles: f.articles.iter().map(StoredArticle::of).collect(),
                })
                .collect(),
        }
    }

    fn article_rows(db: &StateDatabase) -> Vec<i64> {
        let mut rows = db.db.prepare("SELECT id FROM FileArticle ORDER BY id").unwrap();
        rows.query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn updates_a_job_stored_by_an_earlier_session_in_place() {
        let dir = sweeper_testkit::temp_dir("update_in_place");
        let path = dir.join("q.sqlite");
        let a = job("a", 3);
        StateDatabase::open(&path).unwrap().save(std::slice::from_ref(&a)).unwrap();

        // A new session: the row ids are read from the database.
        let mut db = StateDatabase::open(&path).unwrap();
        let before = article_rows(&db);
        let mut u = update_of(&a);
        u.title = "renamed".into();
        u.files[0].name = "real.bin".into();
        u.files[0].is_complete = true;
        u.files[0].articles[0] = StoredArticle { state: ArticleState::Done, crc_valid: true };
        u.files[0].articles[2] = StoredArticle { state: ArticleState::Failed, crc_valid: false };
        db.save_changes(&[a.unique_id], &[JobChange::Update(u.clone())]).unwrap();
        // A second update in the same session uses the remembered rows.
        u.files[0].articles[1] = StoredArticle { state: ArticleState::Done, crc_valid: false };
        db.save_changes(&[a.unique_id], &[JobChange::Update(u)]).unwrap();

        assert_eq!(article_rows(&db), before, "articles are updated, not rewritten");
        let loaded = &db.load().unwrap()[0];
        assert_eq!(loaded.title, "renamed");
        assert_eq!(loaded.files[0].name, "real.bin");
        assert!(loaded.files[0].is_complete);
        let states: Vec<(ArticleState, bool)> = loaded.files[0].articles.iter().map(|a| (a.state, a.crc_valid)).collect();
        assert_eq!(states, [(ArticleState::Done, true), (ArticleState::Done, false), (ArticleState::Failed, false)]);
        assert_eq!(loaded.files[0].articles[0].message_id, "a1@x");
        let downloaded: i64 = db.db.query_row("SELECT SUM(downloadedArticleSize) FROM FileArticle", [], |r| r.get(0)).unwrap();
        assert_eq!(downloaded, 200);
    }

    #[test]
    fn an_update_folds_into_a_job_not_written_yet() {
        let a = job("a", 2);
        let mut u = update_of(&a);
        u.is_paused = true;
        u.files[0].articles[1] = StoredArticle { state: ArticleState::Done, crc_valid: true };
        let mut change = JobChange::Full(a.clone());
        change.merge(JobChange::Update(u));
        let JobChange::Full(merged) = change else { panic!("must stay a full record") };
        assert!(merged.is_paused);
        assert_eq!(merged.files[0].articles[1].state, ArticleState::Done);
        assert_eq!(merged.files[0].articles[1].message_id, "a2@x");
    }

    #[test]
    fn a_mismatched_update_fails_without_writing() {
        let dir = sweeper_testkit::temp_dir("update_mismatch");
        let mut db = StateDatabase::open(&dir.join("q.sqlite")).unwrap();
        let (a, b) = (job("a", 2), job("b", 1));
        db.save(&[a.clone(), b.clone()]).unwrap();
        let mut bad = update_of(&a);
        bad.files[0].articles.pop();
        let mut paused = update_of(&b);
        paused.is_paused = true;
        assert!(db.save_changes(&[a.unique_id, b.unique_id], &[JobChange::Update(bad), JobChange::Update(paused)]).is_err());
        assert!(!db.load().unwrap()[1].is_paused, "the whole write rolled back");
        // An update of a job the database lost fails too, instead of leaving it unsaved.
        db.db.execute_batch("DELETE FROM FileArticle; DELETE FROM FileGroup; DELETE FROM File; DELETE FROM NZB;").unwrap();
        assert!(db.save_changes(&[a.unique_id], &[JobChange::Update(update_of(&a))]).is_err());
        // Sent again in full, as the engine does after an error.
        db.save(&[a.clone(), b.clone()]).unwrap();
        assert_eq!(db.load().unwrap().len(), 2);
    }

    #[test]
    fn rows_without_a_readable_id_are_dropped() {
        let dir = sweeper_testkit::temp_dir("incremental_save_bad_id");
        let mut db = StateDatabase::open(&dir.join("q.sqlite")).unwrap();
        let a = job("a", 1);
        db.save(std::slice::from_ref(&a)).unwrap();
        db.db.execute("INSERT INTO NZB (uiTitle, uniqueID) VALUES ('stray', 'not-a-uuid')", []).unwrap();
        db.save_changes(&[a.unique_id], &[]).unwrap();
        assert_eq!(db.load().unwrap().iter().map(|j| j.title.as_str()).collect::<Vec<_>>(), ["a"]);
    }
}
