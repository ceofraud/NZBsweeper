//! Runs the post-processor on finished downloads, one job at a time in queue order.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::task::JoinHandle;
use uuid::Uuid;

use super::{Core, EngineEvent, State};
use crate::model::JobState;
use crate::naming::recovery_blocks_in_par2_name;
use crate::postprocess::{PostProcessor, ProcessingInput, ProcessingResult};
use crate::settings::EngineSettings;

pub(crate) struct ProcessingRun {
    pub(crate) job_id: Uuid,
    pub(crate) token: Uuid,
    pub(crate) task: JoinHandle<()>,
}

impl Core {
    /// Starts processing a job that waits for the user ("Automatically Start Processing" off).
    pub fn start_processing(&self, job: Uuid) {
        self.mutate(|st| {
            let Some(j) = st.job_mut(job) else { return };
            if j.state != JobState::WaitingForUser {
                return;
            }
            j.state = JobState::WaitingForProcessing;
            st.mark_dirty();
            st.schedule_post_processing();
        });
    }
}

impl State {
    pub(crate) fn schedule_post_processing(&mut self) {
        if !self.is_running || self.processing.is_some() {
            return;
        }
        let Some(index) = self.jobs.iter().position(|j| j.state == JobState::WaitingForProcessing && !j.is_paused) else { return };
        let Some(core) = self.core() else { return };
        let token = Uuid::new_v4();
        let (completed_folder, settings) = self.processing_options(index);
        let job = &mut self.jobs[index];
        job.state = JobState::QueuedForProcessing;
        job.processing_progress = 0.0;
        let job_id = job.id;
        let input = ProcessingInput {
            title: job.title.clone(),
            working_directory: job.working_directory.clone(),
            password: job.password.clone(),
            looks_intact: job.looks_intact(),
            awaiting_repair: job.awaiting_repair_blocks,
            completed_folder,
            settings,
        };
        let weak = Arc::downgrade(&core);
        let processor = PostProcessor::new(
            self.tools.clone(),
            Arc::new(move |state, fraction, detail| {
                if let Some(core) = weak.upgrade() {
                    core.mutate(|st| st.apply_progress(token, state, fraction, detail));
                }
            }),
        );
        let task = self.handle.spawn(async move {
            // External tools must see every file flushed and closed.
            let writer = core.writer.clone();
            let dir = input.working_directory.clone();
            let _ = tokio::task::spawn_blocking(move || writer.close_all_under(&dir)).await;
            let result = processor.process(input).await;
            core.mutate(|st| st.handle_processing_result(token, job_id, result));
        });
        self.processing = Some(ProcessingRun { job_id, token, task });
    }

    /// The settings post-processing runs with: the job's group may name its own completed folder and skip cleanup.
    pub(crate) fn processing_options(&self, index: usize) -> (PathBuf, EngineSettings) {
        let mut options = self.settings.clone();
        let Some(group) = self.settings.group_named(self.jobs[index].category.as_deref()) else {
            return (self.settings.completed_folder.clone(), options);
        };
        if group.move_completed_to.is_some() {
            options.move_to_completed = true;
        }
        if !group.cleanup {
            options.cleanup_files = false;
        }
        (group.move_completed_to.clone().unwrap_or_else(|| self.settings.completed_folder.clone()), options)
    }

    /// Progress arrives asynchronously; updates from a run that already ended are dropped so they
    /// cannot overwrite the final state.
    fn apply_progress(&mut self, token: Uuid, state: JobState, fraction: f64, detail: Option<String>) {
        let Some(run) = self.processing.as_ref().filter(|r| r.token == token) else { return };
        let id = run.job_id;
        if let Some(job) = self.job_mut(id) {
            job.state = state;
            job.processing_progress = fraction;
            job.status_detail = detail;
        }
    }

    fn handle_processing_result(&mut self, token: Uuid, job_id: Uuid, result: ProcessingResult) {
        if self.processing.as_ref().is_none_or(|r| r.token != token) {
            return;
        }
        self.processing = None;
        if !self.is_running {
            return;
        }
        self.apply_result(job_id, result);
        self.mark_dirty();
        self.schedule_post_processing();
    }

    fn apply_result(&mut self, job_id: Uuid, result: ProcessingResult) {
        let pause_password_protected = self.settings.pause_password_protected;
        let auto_remove = self.settings.auto_remove_completed;
        let Some(job) = self.job_mut(job_id) else { return };
        job.status_detail = None;
        match result {
            ProcessingResult::Done { path, used_smart_par2_skip } => {
                job.completed_path = Some(path);
                job.used_smart_par2_skip = used_smart_par2_skip;
                job.awaiting_repair_blocks = false;
                job.state = JobState::Done;
                job.processing_progress = 1.0;
                self.finish(job_id);
                if auto_remove {
                    self.jobs.retain(|j| j.id != job_id);
                }
            }
            ProcessingResult::NeedsRecoveryBlocks(needed) => {
                if self.unskip_recovery_volumes(job_id, needed) {
                    if let Some(job) = self.job_mut(job_id) {
                        job.awaiting_repair_blocks = true;
                        job.state = JobState::Queued;
                    }
                    // Volumes with nothing left to fetch would otherwise leave the job queued for good.
                    self.reconcile(job_id);
                } else {
                    self.fail_job(job_id, JobState::CheckFailed, format!("cannot repair, need {needed} more blocks"));
                }
            }
            ProcessingResult::PasswordRequired => {
                job.state = JobState::PasswordProtected;
                job.status_detail =
                    Some(if job.password.is_none() { "enter the archive password" } else { "wrong password" }.into());
                job.is_paused = pause_password_protected;
            }
            ProcessingResult::Failed(state, message) => self.fail_job(job_id, state, message),
        }
    }

    fn fail_job(&mut self, job_id: Uuid, state: JobState, detail: String) {
        if let Some(job) = self.job_mut(job_id) {
            job.state = state;
            job.status_detail = Some(detail);
            job.is_paused = true;
        }
        self.finish(job_id);
    }

    pub(crate) fn finish(&mut self, job_id: Uuid) {
        self.mark_dirty();
        if let Some(job) = self.jobs.iter().find(|j| j.id == job_id) {
            let summary = super::snapshot::summarize(job, self);
            self.emit(EngineEvent::JobFinished(summary));
        }
    }

    /// Unskips the fewest held-back PAR2 volumes that cover `needed` blocks. False if the NZB lacks enough.
    fn unskip_recovery_volumes(&mut self, job_id: Uuid, needed: i64) -> bool {
        let Some(job) = self.job_mut(job_id) else { return false };
        let mut pool: Vec<(usize, i64)> = job
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.is_skipped && f.is_par2_volume())
            .map(|(i, f)| (i, recovery_blocks_in_par2_name(&f.name).unwrap_or(0)))
            .collect();
        pool.sort_by_key(|(_, blocks)| *blocks);
        if pool.iter().map(|(_, b)| b).sum::<i64>() < needed {
            return false;
        }
        let mut remaining = needed;
        while remaining > 0 && !pool.is_empty() {
            // The smallest single volume that covers the rest; otherwise take the largest and continue.
            if let Some(pos) = pool.iter().position(|(_, blocks)| *blocks >= remaining) {
                job.files[pool[pos].0].is_skipped = false;
                remaining = 0;
            } else {
                let (file, blocks) = pool.pop().unwrap();
                job.files[file].is_skipped = false;
                remaining -= blocks;
            }
        }
        true
    }
}
