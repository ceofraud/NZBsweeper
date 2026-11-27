//! Adding NZBs and everything the user (or the remote API) does to the queue.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use uuid::Uuid;

use super::{Core, EngineError, State};
use crate::model::{Article, Job, JobFile, JobPriority, JobState};
use crate::naming::{password_in_file_name, recovery_blocks_in_par2_name, title_from_nzb_file_name, valid_filename};
use crate::nzb::{NzbDocument, NzbError};
use crate::settings::DownloadGroup;

/// Options for adding an NZB. Defaults: title from the NZB, normal priority, paused per settings.
#[derive(Debug, Clone, Default)]
pub struct AddOptions {
    pub title: Option<String>,
    pub priority: JobPriority,
    pub paused: Option<bool>,
    pub category: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Age,
    Remaining,
}

static SAMPLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(^|[^a-z0-9])sample([^a-z0-9]|$)").unwrap());
static DISPOSITION_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"filename="?([^";]+)"?"#).unwrap());

impl Core {
    // MARK: - Adding

    /// Adds an NZB to the queue and returns the new job's id.
    pub fn add_nzb_data(&self, data: &[u8], file_name: &str, options: AddOptions) -> Result<Uuid, EngineError> {
        self.mutate(|st| st.add_nzb_data(data, file_name, options))
    }

    /// Adds an `.nzb` file from disk (moved to the trash afterwards when the settings say so).
    pub fn add_nzb_file(&self, path: &Path, options: AddOptions) -> Result<Uuid, EngineError> {
        let data = std::fs::read(path).map_err(|e| EngineError(format!("{}: {e}", path.display())))?;
        let id = self.add_nzb_data(&data, &crate::util::file_name(path), options)?;
        if self.state.lock().settings.delete_nzb_after_add {
            let _ = trash::delete(path);
        }
        Ok(id)
    }

    /// Adds an NZB from an http(s) URL, a `file://` URL or a path. Runs on the engine's runtime, so
    /// it can be awaited from any executor.
    pub async fn add_nzb_url(&self, url: &str, options: AddOptions) -> Result<Uuid, EngineError> {
        if let Some(path) = local_path(url) {
            return self.add_nzb_file(&path, options);
        }
        let url = url.to_string();
        let (data, file_name) = self
            .handle
            .spawn(async move { download_nzb(&url).await })
            .await
            .map_err(|e| EngineError(e.to_string()))??;
        self.add_nzb_data(&data, &file_name, options)
    }

    /// Starts adding from a URL in the background; failures land in `last_error`.
    pub fn spawn_add_nzb_url(self: &std::sync::Arc<Self>, url: String, options: AddOptions) {
        let core = self.clone();
        self.handle.spawn(async move {
            if let Err(e) = core.add_nzb_url(&url, options).await {
                core.mutate(|st| st.report(format!("Could not add {url}: {e}")));
            }
        });
    }

    // MARK: - Queue control

    pub fn pause(&self, job: Uuid) {
        self.mutate(|st| st.pause(job));
    }

    pub fn resume(&self, job: Uuid) {
        self.mutate(|st| st.resume(job));
    }

    pub fn pause_all(&self) {
        self.mutate(|st| {
            for job in st.jobs.iter_mut().filter(|j| !j.state.is_finished()) {
                job.is_paused = true;
            }
            st.mark_dirty();
        });
    }

    pub fn resume_all(&self) {
        self.mutate(|st| {
            let paused: Vec<Uuid> = st.jobs.iter().filter(|j| j.is_paused).map(|j| j.id).collect();
            for id in paused {
                st.resume(id);
            }
        });
    }

    /// Files the job under a group (category); `None` or an empty name removes it from its group.
    pub fn set_category(&self, job: Uuid, category: Option<&str>) {
        self.mutate(|st| st.set_category(job, category));
    }

    /// The configured groups in their order, then other groups jobs are filed under, sorted by name.
    pub fn categories(&self) -> Vec<String> {
        self.state.lock().categories()
    }

    /// Applies an edited group list: jobs follow renamed groups and leave removed ones.
    pub fn update_groups(&self, groups: Vec<DownloadGroup>) {
        self.mutate(|st| st.update_groups(groups));
    }

    pub fn set_job_password(&self, job: Uuid, password: &str) {
        self.mutate(|st| {
            if let Some(j) = st.job_mut(job) {
                j.password = Some(password.to_string());
            }
            st.resume(job);
        });
    }

    pub fn remove(&self, job: Uuid, delete_files: bool) {
        self.mutate(|st| st.remove(job, delete_files));
    }

    pub fn clear_finished(&self) {
        self.mutate(|st| {
            st.jobs.retain(|j| !j.state.is_finished());
            st.mark_dirty();
        });
    }

    pub fn move_job(&self, job: Uuid, to: usize) {
        self.mutate(|st| st.move_job(job, to as isize));
    }

    pub fn move_up(&self, job: Uuid) {
        self.mutate(|st| {
            if let Some(i) = st.job_index(job) {
                st.move_job(job, i as isize - 1);
            }
        });
    }

    pub fn move_down(&self, job: Uuid) {
        self.mutate(|st| {
            if let Some(i) = st.job_index(job) {
                st.move_job(job, i as isize + 1);
            }
        });
    }

    pub fn move_to_top(&self, job: Uuid) {
        self.mutate(|st| st.move_job(job, 0));
    }

    pub fn move_to_bottom(&self, job: Uuid) {
        self.mutate(|st| {
            let end = st.jobs.len() as isize;
            st.move_job(job, end);
        });
    }

    pub fn set_priority(&self, job: Uuid, priority: JobPriority) {
        self.mutate(|st| st.set_priority(job, priority));
    }

    pub fn sort_queue(&self, key: SortKey) {
        self.mutate(|st| st.sort_queue(key));
    }

    /// Skips a file, or fetches a held-back one (e.g. a PAR2 volume).
    pub fn set_skipped(&self, job: Uuid, file: Uuid, skipped: bool) {
        self.mutate(|st| st.set_skipped(job, file, skipped));
    }

    /// Fetches every held-back PAR2 file of a job.
    pub fn fetch_recovery_files(&self, job: Uuid) {
        self.mutate(|st| {
            let files: Vec<Uuid> = st
                .job_mut(job)
                .map(|j| j.files.iter().filter(|f| f.is_par2() && f.is_skipped).map(|f| f.id).collect())
                .unwrap_or_default();
            for file in files {
                st.set_skipped(job, file, false);
            }
        });
    }

    pub fn can_change_files(&self, job: Uuid) -> bool {
        let st = self.state.lock();
        st.jobs.iter().find(|j| j.id == job).is_some_and(|j| st.can_change_files(j))
    }
}

/// `file://` URLs and plain paths point at local files.
fn local_path(url: &str) -> Option<PathBuf> {
    if url.starts_with("file://") {
        return Some(crate::settings::file_url::from_url(url));
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return None;
    }
    Some(PathBuf::from(url))
}

/// Even NZBs of huge season packs stay far below this.
const MAX_NZB_BYTES: usize = 256 << 20;

async fn download_nzb(url: &str) -> Result<(Vec<u8>, String), EngineError> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("NZBsweeper/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| EngineError(e.to_string()))?;
    let response = client.get(url).send().await.map_err(|e| EngineError(NzbError::Download(e.to_string()).to_string()))?;
    let status = response.status();
    if !status.is_success() {
        let host = response.url().host_str().unwrap_or(url).to_string();
        return Err(NzbError::Download(format!("{host} answered HTTP {}", status.as_u16())).into());
    }
    let disposition = response
        .headers()
        .get(reqwest::header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let last_segment = response
        .url()
        .path_segments()
        .and_then(|mut s| s.next_back().map(str::to_string))
        .filter(|s| !s.is_empty())
        .map(|s| percent_encoding::percent_decode_str(&s).decode_utf8_lossy().into_owned())
        .unwrap_or_else(|| "download".into());
    let mut file_name = DISPOSITION_NAME.captures(&disposition).map(|c| c[1].to_string()).unwrap_or(last_segment);
    if !crate::naming::has_suffix_ignore_case(&file_name, ".nzb") {
        file_name.push_str(".nzb");
    }
    // Read in chunks so a link to something that is not an NZB cannot fill the memory.
    if response.content_length().is_some_and(|n| n > MAX_NZB_BYTES as u64) {
        return Err(NzbError::Download("the file is too large to be an NZB".into()).into());
    }
    let mut response = response;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| EngineError(NzbError::Download(e.to_string()).to_string()))? {
        if data.len() + chunk.len() > MAX_NZB_BYTES {
            return Err(NzbError::Download("the file is too large to be an NZB".into()).into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok((data, file_name))
}

impl State {
    pub(crate) fn add_nzb_data(&mut self, data: &[u8], file_name: &str, options: AddOptions) -> Result<Uuid, EngineError> {
        let document = NzbDocument::parse(data)?;
        let title = options
            .title
            .filter(|t| !t.is_empty())
            .or_else(|| document.title().map(str::to_string))
            .unwrap_or_else(|| title_from_nzb_file_name(file_name, !self.settings.dont_replace_dots_with_spaces));
        let working_directory = self.make_working_directory(&title)?;
        // Keep the NZB next to the download; the default cleanup rules remove it at the end.
        let _ = std::fs::write(working_directory.join(valid_filename(file_name)), data);

        let files = self.make_files(&document);
        let bytes: i64 = files.iter().filter(|f| !f.is_skipped).map(|f| f.total_bytes).sum();
        // A group named by the caller wins, then the NZB's category when a group of that name exists
        // (indexers put their own categories there, like "Books - DE > Mags"), then the
        // first group whose rules match.
        let from_nzb = document.category().and_then(|name| self.settings.group_named(Some(name))).map(|g| g.name.clone());
        let group = match options.category.as_deref() {
            Some(name) => Some(self.settings.group_named(Some(name)).map_or(name.to_string(), |g| g.name.clone())),
            None => from_nzb.or_else(|| self.settings.groups.iter().find(|g| g.matches(&title, file_name, bytes)).map(|g| g.name.clone())),
        };
        let mut job = Job::new(title, file_name.to_string(), files, working_directory);
        job.priority = if options.priority == JobPriority::Normal {
            self.settings.group_named(group.as_deref()).map_or(JobPriority::Normal, |g| g.priority)
        } else {
            options.priority
        };
        job.is_paused = options.paused.unwrap_or(self.settings.pause_added_downloads);
        job.password = document.password().map(str::to_string).or_else(|| password_in_file_name(file_name));
        job.category = group;
        let id = job.id;
        // Higher priorities go ahead of lower ones; within a priority, new jobs go last.
        let index = self.jobs.iter().position(|j| j.priority < job.priority && !j.state.is_finished()).unwrap_or(self.jobs.len());
        self.jobs.insert(index, job);
        self.mark_dirty();
        self.reconcile(id); // an NZB with nothing left to download goes straight on
        Ok(id)
    }

    fn make_working_directory(&self, title: &str) -> Result<PathBuf, EngineError> {
        let taken: std::collections::HashSet<&Path> =
            self.jobs.iter().map(|j| j.working_directory.as_path()).chain(self.retired_directories.iter().map(PathBuf::as_path)).collect();
        let name = valid_filename(title);
        let base = self.settings.download_folder.join(&name);
        let mut candidate = base.clone();
        let mut n = 2;
        while candidate.exists() || taken.contains(candidate.as_path()) {
            candidate = self.settings.download_folder.join(format!("{name} ({n})"));
            n += 1;
        }
        std::fs::create_dir_all(&candidate).map_err(|e| EngineError(format!("Could not create {}: {e}", candidate.display())))?;
        Ok(candidate)
    }

    fn make_files(&self, document: &NzbDocument) -> Vec<JobFile> {
        let mut used = std::collections::HashSet::new();
        // The biggest file is the release itself, even when its name looks like a sample ("Free Samples").
        let biggest = document.files.iter().enumerate().max_by_key(|(_, f)| f.total_bytes()).map(|(i, _)| i);
        let mut files: Vec<JobFile> = document
            .files
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let mut name = valid_filename(&entry.file_name());
                while !used.insert(name.to_lowercase()) {
                    name.insert(0, '_');
                }
                let is_volume = recovery_blocks_in_par2_name(&name).is_some();
                let is_sample = self.settings.skip_sample_files && SAMPLE.is_match(&name) && Some(i) != biggest;
                let articles = entry.segments.iter().map(|s| Article::new(s.message_id.clone(), s.number, s.bytes)).collect();
                // Smart downloading: recovery volumes are fetched only when verification asks for them.
                JobFile::new(
                    name.clone(),
                    format!("{name}.partial"),
                    entry.subject.clone(),
                    entry.groups.clone(),
                    entry.date,
                    articles,
                    (self.settings.smart_downloading && is_volume) || is_sample,
                )
            })
            .collect();
        // Without a plain .par2 index, the smallest volume has to serve as one.
        if !files.iter().any(|f| f.is_par2() && !f.is_par2_volume())
            && let Some(smallest) = files.iter_mut().filter(|f| f.is_par2_volume()).min_by_key(|f| f.total_bytes) {
                smallest.is_skipped = false;
            }
        // Download the PAR2 index first so verification can start as early as possible; keep the NZB order otherwise.
        let (index, rest): (Vec<JobFile>, Vec<JobFile>) = files.into_iter().partition(|f| f.is_par2() && !f.is_par2_volume());
        index.into_iter().chain(rest).collect()
    }

    pub(crate) fn pause(&mut self, job: Uuid) {
        if let Some(j) = self.job_mut(job) {
            j.is_paused = true;
        }
        self.mark_dirty();
    }

    /// Resumes a paused job. Jobs stopped by a failure, a missing password or manual processing retry their next step;
    /// a download where nothing arrived retries its articles.
    pub(crate) fn resume(&mut self, id: Uuid) {
        let Some(job) = self.job_mut(id) else { return };
        job.is_paused = false;
        if job.state == JobState::BadlyEncoded {
            self.retry_failed_articles(id);
            if let Some(job) = self.job_mut(id) {
                job.state = JobState::Queued;
                job.status_detail = None;
            }
            self.reconcile(id); // with nothing to retry, it settles again right away
        } else if job.state == JobState::WaitingForUser || job.state == JobState::PasswordProtected || job.state.is_failure() {
            job.state = if job.all_files_settled() { JobState::WaitingForProcessing } else { JobState::Queued };
            job.status_detail = None;
        }
        self.mark_dirty();
        self.schedule_post_processing();
    }

    fn set_category(&mut self, id: Uuid, category: Option<&str>) {
        let name = category.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
        if let Some(job) = self.job_mut(id) {
            job.category = name;
        }
        self.mark_dirty();
    }

    pub(crate) fn categories(&self) -> Vec<String> {
        let configured: Vec<String> = self.settings.groups.iter().map(|g| g.name.clone()).collect();
        let mut ad_hoc: Vec<String> = self
            .jobs
            .iter()
            .filter_map(|j| j.category.clone())
            .filter(|name| self.settings.group_named(Some(name)).is_none())
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        ad_hoc.sort_by_key(|n| n.to_lowercase());
        configured.into_iter().chain(ad_hoc).collect()
    }

    fn update_groups(&mut self, groups: Vec<DownloadGroup>) {
        let old: Vec<(Uuid, String)> = self.settings.groups.iter().map(|g| (g.id, g.name.to_lowercase())).collect();
        for job in &mut self.jobs {
            let Some(category) = job.category.as_ref().map(|c| c.to_lowercase()) else { continue };
            let Some((id, _)) = old.iter().find(|(_, name)| *name == category) else { continue };
            job.category = groups.iter().find(|g| g.id == *id).map(|g| g.name.clone());
        }
        let mut settings = self.settings.clone();
        settings.groups = groups;
        self.set_settings(settings);
        self.mark_dirty();
    }

    pub(crate) fn remove(&mut self, id: Uuid, delete_files: bool) {
        let Some(index) = self.job_index(id) else { return };
        let job = self.jobs.remove(index);
        if self.processing.as_ref().is_some_and(|p| p.job_id == id) {
            if let Some(run) = self.processing.take() {
                run.task.abort();
            }
            self.schedule_post_processing();
        }
        let dir = job.working_directory.clone();
        self.retired_directories.insert(dir.clone());
        // A finished job's files are where it moved them; the working folder is gone by then. Never one of
        // the configured folders themselves, whatever an old queue may have stored.
        let roots: Vec<PathBuf> = [&self.settings.download_folder, &self.settings.completed_folder]
            .into_iter()
            .cloned()
            .chain(self.settings.groups.iter().filter_map(|g| g.move_completed_to.clone()))
            .collect();
        let result = job.completed_path.clone().filter(|p| delete_files && *p != dir && !roots.contains(p));
        if let Some(core) = self.core() {
            let writer = core.writer.clone();
            self.handle.spawn_blocking(move || {
                writer.discard(&dir);
                if delete_files {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                if let Some(result) = result {
                    let _ = if result.is_dir() { std::fs::remove_dir_all(&result) } else { std::fs::remove_file(&result) };
                }
            });
        }
        self.mark_dirty();
    }

    fn move_job(&mut self, id: Uuid, to: isize) {
        let Some(from) = self.job_index(id) else { return };
        let job = self.jobs.remove(from);
        let to = to.clamp(0, self.jobs.len() as isize) as usize;
        self.jobs.insert(to, job);
        self.mark_dirty();
    }

    fn set_priority(&mut self, id: Uuid, priority: JobPriority) {
        if let Some(job) = self.job_mut(id) {
            job.priority = priority;
        }
        // Stable: the user's order within a priority is kept.
        self.reorder_active(|active| active.sort_by_key(|j| std::cmp::Reverse(j.priority)));
    }

    fn sort_queue(&mut self, key: SortKey) {
        self.reorder_active(|active| match key {
            SortKey::Name => active.sort_by_key(|j| j.title.to_lowercase()),
            SortKey::Size => active.sort_by_key(|j| j.total_bytes()),
            SortKey::Age => active.sort_by_key(|j| std::cmp::Reverse(j.post_date)),
            SortKey::Remaining => active.sort_by_key(|j| j.remaining_bytes()),
        });
    }

    /// Reorders unfinished jobs; finished ones stay at the end in their current order.
    fn reorder_active(&mut self, sort: impl FnOnce(&mut Vec<Job>)) {
        let (mut active, finished): (Vec<Job>, Vec<Job>) = std::mem::take(&mut self.jobs).into_iter().partition(|j| !j.state.is_finished());
        sort(&mut active);
        active.extend(finished);
        self.jobs = active;
        self.mark_dirty();
    }

    /// Not possible while the job is being processed or after it is done, since its folder may already have moved.
    pub(crate) fn set_skipped(&mut self, job_id: Uuid, file_id: Uuid, skipped: bool) {
        let Some(index) = self.job_index(job_id) else { return };
        if !self.can_change_files(&self.jobs[index]) {
            return;
        }
        let job = &mut self.jobs[index];
        let Some(file) = job.files.iter_mut().find(|f| f.id == file_id) else { return };
        if file.is_complete || file.is_finalizing || file.is_skipped == skipped {
            return;
        }
        file.is_skipped = skipped;
        if !skipped && !job.state.is_download_phase() {
            job.state = JobState::Queued;
            job.status_detail = None;
        }
        self.mark_dirty();
        self.reconcile(job_id);
    }

    pub(crate) fn can_change_files(&self, job: &Job) -> bool {
        job.state != JobState::Done && !self.processing.as_ref().is_some_and(|p| p.job_id == job.id)
    }
}
