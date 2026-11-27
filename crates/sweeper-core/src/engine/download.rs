//! Article dispatch and the connection workers.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;
use uuid::Uuid;

use super::{Core, ServerStatus, State};
use crate::disk_writer::DiskWriter;
use crate::model::{ArticleState, JobFile, JobState};
use crate::naming::valid_filename;
use crate::nntp::{NntpConnection, NntpError, NntpServerAddress};
use crate::settings::ServerConfig;

/// Work handed to a connection: one article of one file.
#[derive(Debug, Clone)]
pub struct ArticleTicket {
    pub job_id: Uuid,
    pub file_id: Uuid,
    pub index: usize,
    pub message_id: String,
    pub groups: Vec<String>,
    pub partial_path: PathBuf,
    pub server_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ArticleOutcome {
    /// `intact` is false when the size or CRC did not match what the poster announced.
    Decoded { name: String, intact: bool },
    /// The server sent something that is not valid yEnc.
    Corrupt,
    /// The server does not have the article (430 and friends).
    Missing,
    /// The article arrived but could not be written (disk full, folder gone, …).
    WriteFailed(String),
}

/// The connections of one server. `generation` tells reports from replaced workers apart.
pub(crate) struct WorkerPool {
    pub(crate) config: ServerConfig,
    pub(crate) generation: u64,
    tasks: Vec<JoinHandle<()>>,
}

impl WorkerPool {
    fn cancel(&self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl State {
    // MARK: - Server selection

    pub(crate) fn enabled_server_ids(&self) -> HashSet<Uuid> {
        self.settings.servers.iter().filter(|s| s.is_usable()).map(|s| s.id).collect()
    }

    /// Servers that get first pick at every article. With only backups configured, they act as primaries.
    pub(crate) fn primary_server_ids(&self) -> HashSet<Uuid> {
        let usable: Vec<&ServerConfig> = self.settings.servers.iter().filter(|s| s.is_usable()).collect();
        let primaries: Vec<&&ServerConfig> = usable.iter().filter(|s| !s.is_backup).collect();
        if primaries.is_empty() { usable.iter().map(|s| s.id).collect() } else { primaries.iter().map(|s| s.id).collect() }
    }

    pub(crate) fn active_connections(&self) -> i64 {
        self.server_status.values().map(|s| s.active_connections).sum()
    }

    pub(crate) fn total_connections(&self) -> i64 {
        self.settings.servers.iter().filter(|s| s.is_usable()).map(|s| s.connections).sum()
    }

    // MARK: - Dispatch

    /// Requeues the articles of cancelled workers; true if there were any.
    pub(crate) fn release_orphans(&mut self) -> bool {
        let Some(core) = self.core() else { return false };
        let orphans = std::mem::take(&mut *core.orphaned_tickets.lock());
        for ticket in &orphans {
            self.release(ticket);
        }
        !orphans.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn claim(&mut self, server_id: Uuid) -> Option<ArticleTicket> {
        self.claim_reporting_changes(server_id).0
    }

    /// The next article for this server, and whether the state changed (an article was handed out or
    /// one of a cancelled worker put back).
    pub(crate) fn claim_reporting_changes(&mut self, server_id: Uuid) -> (Option<ArticleTicket>, bool) {
        let released = self.release_orphans();
        let ticket = self.claim_next(server_id);
        let changed = released || ticket.is_some();
        (ticket, changed)
    }

    /// Picks the next article this server may download, in queue order.
    /// Primary servers walk each file front to back; backup servers only see articles a primary missed.
    fn claim_next(&mut self, server_id: Uuid) -> Option<ArticleTicket> {
        if self.settings.scheduler_pauses_downloads() || self.vpn_blocks_downloads() || !self.enabled_server_ids().contains(&server_id) {
            return None;
        }
        let primaries = self.primary_server_ids();
        let is_primary = primaries.contains(&server_id);
        for job in self.jobs.iter_mut().filter(|j| !j.is_paused && j.state.is_download_phase()) {
            for file in job.files.iter_mut().filter(|f| !f.is_skipped && !f.is_complete) {
                let index = if is_primary {
                    next_article(file, server_id)
                } else {
                    file.retries.iter().copied().find(|&i| {
                        let a = &file.articles[i];
                        a.state == ArticleState::Queued && !a.was_tried_by(server_id) && a.tried_by_all(primaries.iter())
                    })
                };
                let Some(index) = index else { continue };
                file.articles[index].state = ArticleState::Downloading;
                file.retries.remove(&index);
                if job.state == JobState::Queued {
                    job.state = JobState::Downloading;
                }
                return Some(ArticleTicket {
                    job_id: job.id,
                    file_id: file.id,
                    index,
                    message_id: file.articles[index].message_id.clone(),
                    groups: file.groups.clone(),
                    partial_path: job.working_directory.join(&file.partial_name),
                    server_id,
                });
            }
        }
        None
    }

    fn locate(&mut self, ticket: &ArticleTicket) -> Option<(usize, usize)> {
        let job = self.job_index(ticket.job_id)?;
        let file = self.jobs[job].files.iter().position(|f| f.id == ticket.file_id)?;
        (ticket.index < self.jobs[job].files[file].articles.len()).then_some((job, file))
    }

    /// Puts an article back untouched, e.g. when the connection dropped mid-transfer.
    pub(crate) fn release(&mut self, ticket: &ArticleTicket) {
        let Some((j, f)) = self.locate(ticket) else { return };
        let file = &mut self.jobs[j].files[f];
        if file.articles[ticket.index].state == ArticleState::Downloading {
            requeue(file, ticket.index);
        }
    }

    pub(crate) fn complete(&mut self, ticket: &ArticleTicket, outcome: ArticleOutcome, wire_bytes: i64) {
        self.bytes_this_tick += wire_bytes;
        *self.job_bytes_this_tick.entry(ticket.job_id).or_default() += wire_bytes;
        let Some((j, f)) = self.locate(ticket) else { return };
        if self.jobs[j].files[f].articles[ticket.index].state != ArticleState::Downloading {
            return;
        }
        let i = ticket.index;
        let enabled = self.enabled_server_ids();
        match outcome {
            ArticleOutcome::Decoded { name, intact } => {
                self.adopt_yenc_name(&name, j, f);
                let file = &mut self.jobs[j].files[f];
                file.articles[i].mark_tried(ticket.server_id);
                if !intact && !file.articles[i].tried_by_all(enabled.iter()) {
                    // Another server may have a clean copy; it overwrites the same byte range.
                    requeue(file, i);
                } else {
                    // Damaged data still beats none: PAR2 repairs it block by block.
                    file.articles[i].state = ArticleState::Done;
                    file.articles[i].crc_valid = intact;
                    if !intact {
                        file.crc_failed = true;
                    }
                    self.settle(j, f, i);
                }
            }
            ArticleOutcome::Corrupt | ArticleOutcome::Missing => {
                let file = &mut self.jobs[j].files[f];
                file.articles[i].mark_tried(ticket.server_id);
                // With no server left the article waits for one, as in `fail_articles_no_server_can_deliver`.
                if !enabled.is_empty() && file.articles[i].tried_by_all(enabled.iter()) {
                    self.fail(j, f, i);
                } else {
                    requeue(file, i);
                }
            }
            ArticleOutcome::WriteFailed(reason) => {
                let job = &mut self.jobs[j];
                requeue(&mut job.files[f], i);
                job.is_paused = true;
                let name = job.files[f].name.clone();
                self.report(format!("Could not write {name}: {reason}"));
            }
        }
        self.mark_dirty();
    }

    fn fail(&mut self, j: usize, f: usize, i: usize) {
        let job = &mut self.jobs[j];
        let file = &mut job.files[f];
        file.articles[i].state = ArticleState::Failed;
        file.retries.remove(&i);
        file.crc_failed = true;
        job.failed_article_count += 1;
        self.settle(j, f, i);
    }

    /// Counts a done or failed article toward progress; failed bytes count too so the bar reaches 100%.
    fn settle(&mut self, j: usize, f: usize, i: usize) {
        let file = &mut self.jobs[j].files[f];
        file.downloaded_bytes += file.articles[i].bytes;
        file.settled_articles += 1;
        if file.is_settled() {
            let file_id = file.id;
            let job_id = self.jobs[j].id;
            self.finalize(job_id, file_id);
        }
    }

    /// Prefer the yEnc `name=` over the subject's guess, unless the yEnc name is an obfuscated one.
    fn adopt_yenc_name(&mut self, name: &str, j: usize, f: usize) {
        let job = &mut self.jobs[j];
        if job.files[f].name_from_yenc || name.is_empty() {
            return;
        }
        job.files[f].name_from_yenc = true;
        let clean = valid_filename(name);
        if !prefers_yenc_name(&clean, &job.files[f].name) {
            return;
        }
        let id = job.files[f].id;
        // Case-insensitive like `make_files`: on macOS and Windows `A.rar` and `a.rar` are the same file,
        // and two files finalizing onto one name would overwrite each other.
        let lower = clean.to_lowercase();
        if clean != job.files[f].name && !job.files.iter().any(|other| other.id != id && other.name.to_lowercase() == lower) {
            job.files[f].name = clean;
        }
    }

    /// After the server list changed, articles that every remaining server already missed can never arrive.
    pub(crate) fn fail_articles_no_server_can_deliver(&mut self) {
        let enabled = self.enabled_server_ids();
        if enabled.is_empty() {
            return;
        }
        for j in 0..self.jobs.len() {
            if !self.jobs[j].state.is_download_phase() {
                continue;
            }
            for f in 0..self.jobs[j].files.len() {
                let file = &self.jobs[j].files[f];
                if file.is_skipped {
                    continue;
                }
                let doomed: Vec<usize> =
                    file.retries.iter().copied().filter(|&i| file.articles[i].tried_by_all(enabled.iter())).collect();
                for i in doomed {
                    self.fail(j, f, i);
                }
            }
        }
        self.mark_dirty();
    }

    /// Queues every failed article again with a clean slate, e.g. after the server list changed.
    pub(crate) fn retry_failed_articles(&mut self, id: Uuid) {
        let Some(job) = self.job_mut(id) else { return };
        let dir = job.working_directory.clone();
        let mut failed_total = 0;
        for file in job.files.iter_mut().filter(|f| !f.is_skipped) {
            let failed: Vec<usize> = (0..file.articles.len()).filter(|&i| file.articles[i].state == ArticleState::Failed).collect();
            let Some(&first) = failed.first() else { continue };
            for &i in &failed {
                file.articles[i].state = ArticleState::Queued;
                file.articles[i].tried_servers.clear();
                file.settled_articles -= 1;
                file.downloaded_bytes -= file.articles[i].bytes;
                failed_total += 1;
            }
            file.next_article = file.next_article.min(first);
            file.crc_failed = file.articles.iter().any(|a| a.state == ArticleState::Done && !a.crc_valid);
            if file.is_complete {
                // New parts must land in the same file as the ones that already arrived.
                let _ = std::fs::rename(dir.join(&file.name), dir.join(&file.partial_name));
                file.is_complete = false;
            }
        }
        job.failed_article_count -= failed_total;
        self.mark_dirty();
    }

    // MARK: - Finishing files and jobs

    /// Renames the `.partial` file once every article is settled. The file only counts as complete
    /// after the rename, so post-processing never sees half-finished names.
    fn finalize(&mut self, job_id: Uuid, file_id: Uuid) {
        let Some(job) = self.job_mut(job_id) else { return };
        let dir = job.working_directory.clone();
        let Some(file) = job.files.iter_mut().find(|f| f.id == file_id) else { return };
        if file.is_complete || file.is_finalizing {
            return;
        }
        file.is_finalizing = true;
        let partial = dir.join(&file.partial_name);
        let target = dir.join(&file.name);
        let nothing_arrived = file.articles.iter().all(|a| a.state == ArticleState::Failed);
        let Some(core) = self.core() else { return };
        self.handle.spawn(async move {
            let writer = core.writer.clone();
            let result = tokio::task::spawn_blocking(move || {
                if nothing_arrived {
                    writer.close(&partial);
                    let _ = std::fs::remove_file(&partial);
                    Ok(None)
                } else {
                    writer.finalize(&partial, &target).map(Some)
                }
            })
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())));
            core.mutate(|st| {
                let Some(job) = st.job_mut(job_id) else { return }; // removed meanwhile; its folder may be gone
                let Some(file) = job.files.iter_mut().find(|f| f.id == file_id) else { return };
                match result {
                    Ok(Some(path)) => file.name = crate::util::file_name(&path),
                    Ok(None) => {}
                    Err(e) => {
                        let message = format!("Could not save {}: {e}", file.name);
                        file.is_finalizing = false;
                        file.is_complete = true;
                        st.report(message);
                        st.mark_dirty();
                        st.check_download_finished(job_id);
                        return;
                    }
                }
                file.is_finalizing = false;
                file.is_complete = true;
                st.mark_dirty();
                st.check_download_finished(job_id);
            });
        });
    }

    /// Finalizes files that are settled but not yet renamed (e.g. after a restart) and moves the job on
    /// when nothing is left to download.
    pub(crate) fn reconcile(&mut self, job_id: Uuid) {
        let settled: Vec<Uuid> = self
            .job_mut(job_id)
            .map(|j| j.files.iter().filter(|f| !f.is_skipped && !f.is_complete && f.is_settled()).map(|f| f.id).collect())
            .unwrap_or_default();
        for file in settled {
            self.finalize(job_id, file);
        }
        self.check_download_finished(job_id);
    }

    fn check_download_finished(&mut self, job_id: Uuid) {
        let automatic = self.settings.post_processing_automatic;
        let Some(job) = self.job_mut(job_id) else { return };
        if !job.state.is_download_phase() || !job.all_files_settled() {
            return;
        }
        job.speed = 0;
        let downloadable: Vec<&JobFile> = job.downloadable_files().collect();
        let articles: usize = downloadable.iter().map(|f| f.articles.len()).sum();
        if articles == 0 || downloadable.iter().all(|f| f.failed_articles() == f.articles.len()) {
            job.state = JobState::BadlyEncoded;
            job.status_detail = Some(if articles == 0 { "Nothing to download" } else { "No articles could be downloaded" }.into());
            self.finish(job_id);
            return;
        }
        job.state = if automatic { JobState::WaitingForProcessing } else { JobState::WaitingForUser };
        self.mark_dirty();
        self.schedule_post_processing();
    }

    // MARK: - Connection workers

    pub(crate) fn restart_workers(&mut self) {
        if !self.is_running {
            return;
        }
        let wanted: std::collections::HashMap<Uuid, ServerConfig> =
            self.settings.servers.iter().filter(|s| s.is_usable()).map(|s| (s.id, s.clone())).collect();
        let stale: Vec<Uuid> = self
            .pools
            .iter()
            .filter(|(id, pool)| wanted.get(id).is_none_or(|w| !w.connects_like(&pool.config)))
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            if let Some(pool) = self.pools.remove(&id) {
                pool.cancel();
            }
            self.server_status.remove(&id);
        }
        let Some(core) = self.core() else { return };
        let credentials = core.credentials();
        for (id, server) in wanted {
            if self.pools.contains_key(&id) {
                continue;
            }
            self.next_pool_generation += 1;
            let generation = self.next_pool_generation;
            let address = NntpServerAddress {
                host: server.host.clone(),
                port: u16::try_from(server.port).unwrap_or(0),
                use_tls: server.use_tls,
                username: server.username.clone(),
                password: credentials.password(id),
            };
            let timeout = Duration::from_secs_f64(self.settings.socket_timeout.clamp(1.0, 3600.0));
            let tasks = (0..server.connections.max(1))
                .map(|_| self.handle.spawn(run_connection(core.clone(), id, generation, address.clone(), timeout)))
                .collect();
            self.pools.insert(id, WorkerPool { config: server, generation, tasks });
            self.server_status.insert(id, ServerStatus::default());
        }
    }

    pub(crate) fn stop_workers(&mut self) {
        for pool in self.pools.values() {
            pool.cancel();
        }
        self.pools.clear();
        self.server_status.clear();
    }

    /// Reports from a pool that has since been replaced are ignored, so counts never drift.
    fn connection_changed(&mut self, server_id: Uuid, generation: u64, delta: i64, error: Option<String>) {
        if self.pools.get(&server_id).map(|p| p.generation) != Some(generation) {
            return;
        }
        let status = self.server_status.entry(server_id).or_default();
        status.active_connections = (status.active_connections + delta).max(0);
        status.last_error = error;
    }
}

impl Core {
    /// Reconnects a server's workers, e.g. after its password changed.
    pub fn reload_server(&self, id: Uuid) {
        self.mutate(|st| {
            if let Some(pool) = st.pools.remove(&id) {
                pool.cancel();
            }
            st.restart_workers();
        });
    }
}

fn next_article(file: &mut JobFile, server_id: Uuid) -> Option<usize> {
    let mut advancing = true;
    for i in file.next_article..file.articles.len() {
        let article = &file.articles[i];
        if article.state == ArticleState::Queued {
            if !article.was_tried_by(server_id) {
                if advancing {
                    file.next_article = i + 1;
                }
                return Some(i);
            }
            // This server missed it but another one may not; leave the cursor here for them.
            advancing = false;
        } else if advancing {
            file.next_article = i + 1;
        }
    }
    None
}

fn requeue(file: &mut JobFile, i: usize) {
    file.articles[i].state = ArticleState::Queued;
    if !file.articles[i].tried_servers.is_empty() {
        file.retries.insert(i);
    }
    file.next_article = file.next_article.min(i);
}

/// Puts the ticket back if the worker is cancelled before it reported.
struct TicketGuard {
    core: Arc<Core>,
    ticket: Option<ArticleTicket>,
}

impl TicketGuard {
    fn take(&mut self) -> ArticleTicket {
        self.ticket.take().expect("ticket already taken")
    }

    fn ticket(&self) -> &ArticleTicket {
        self.ticket.as_ref().expect("ticket already taken")
    }
}

impl Drop for TicketGuard {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket.take() {
            // Never lock the state here: this may run while it is held (a task aborted under the lock).
            self.core.orphaned_tickets.lock().push(ticket);
        }
    }
}

/// Requests a connection keeps in flight. While one article arrives the server already has the next
/// request, so no round trip is spent waiting between articles (RFC 3977 pipelining).
pub(crate) const PIPELINE_DEPTH: usize = 2;

/// An article handed to the connection; `sent` once its `BODY` is on the wire.
struct InFlight {
    guard: TicketGuard,
    sent: bool,
}

/// One connection's loop: claim articles, fetch, decode, write, report, repeat.
async fn run_connection(core: Arc<Core>, server_id: Uuid, generation: u64, address: NntpServerAddress, timeout: Duration) {
    let mut connection = NntpConnection::new(address, timeout);
    let mut connected = false;
    let mut idle_since: Option<Instant> = None;
    // Servers that want a group selected before serving articles (412) get one request at a time,
    // so `body` can select the group and ask again.
    let mut pipelined = true;
    let mut in_flight: VecDeque<InFlight> = VecDeque::new();

    let set_connected = |core: &Core, connected: &mut bool, value: bool, error: Option<String>| {
        let delta = if value == *connected { 0 } else if value { 1 } else { -1 };
        *connected = value;
        core.mutate(|st| st.connection_changed(server_id, generation, delta, error));
    };
    // Puts every article back untouched, e.g. when the connection broke.
    let release_all = |core: &Core, in_flight: &mut VecDeque<InFlight>| {
        let tickets: Vec<ArticleTicket> = in_flight.drain(..).map(|mut f| f.guard.take()).collect();
        if !tickets.is_empty() {
            core.mutate(|st| tickets.iter().for_each(|t| st.release(t)));
        }
    };

    loop {
        // Keep the pipeline full.
        let depth = if pipelined { PIPELINE_DEPTH } else { 1 };
        // A connection the server dropped while we were idle fails on first use: reconnect at once.
        let after_idle = idle_since.is_some();
        let mut broken = None;
        while in_flight.len() < depth {
            let Some(ticket) = core.mutate_if_changed(|st| st.claim_reporting_changes(server_id)) else { break };
            let guard = TicketGuard { core: core.clone(), ticket: Some(ticket) };
            idle_since = None;
            if !connected {
                // Asked on every connect: "only through a VPN" ties it to the VPN, or refuses while it is down.
                let route = core.state.lock().connection_route();
                let opened = match route {
                    Ok(route) => {
                        connection.set_route(route);
                        connection.connect().await
                    }
                    Err(why) => Err(NntpError::ConnectFailed(why)),
                };
                if let Err(e) = opened {
                    in_flight.push_back(InFlight { guard, sent: false });
                    broken = Some((e, false));
                    break;
                }
                set_connected(&core, &mut connected, true, None);
            }
            if !pipelined {
                in_flight.push_back(InFlight { guard, sent: false });
                break;
            }
            let sent = connection.send_body(&guard.ticket().message_id).await;
            in_flight.push_back(InFlight { guard, sent: sent.is_ok() });
            if let Err(e) = sent {
                broken = Some((e, after_idle));
                break;
            }
        }
        if let Some((e, retry_now)) = broken {
            release_all(&core, &mut in_flight);
            connection.close();
            set_connected(&core, &mut connected, false, Some(e.to_string()));
            if !retry_now {
                // Back off before trying this server again.
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            continue;
        }

        let Some(mut next) = in_flight.pop_front() else {
            // Servers drop idle sessions anyway; close ours after a minute without work.
            let since = *idle_since.get_or_insert_with(Instant::now);
            if connected && since.elapsed() > Duration::from_secs(60) {
                connection.quit().await;
                set_connected(&core, &mut connected, false, None);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        };
        let result = if next.sent {
            connection.read_body().await
        } else {
            let ticket = next.guard.ticket();
            connection.body(&ticket.message_id, &ticket.groups).await
        };
        match result {
            Ok(body) => {
                let wire_bytes = connection.take_bytes_received();
                core.limiter.consume(wire_bytes).await;
                let writer = core.writer.clone();
                let path = next.guard.ticket().partial_path.clone();
                let outcome = tokio::task::spawn_blocking(move || decode_and_write(&body, &path, &writer))
                    .await
                    .unwrap_or_else(|e| ArticleOutcome::WriteFailed(e.to_string()));
                let ticket = next.guard.take();
                core.mutate(|st| st.complete(&ticket, outcome, wire_bytes as i64));
            }
            Err(NntpError::ArticleNotFound) => {
                let wire_bytes = connection.take_bytes_received() as i64;
                let ticket = next.guard.take();
                core.mutate(|st| st.complete(&ticket, ArticleOutcome::Missing, wire_bytes));
            }
            Err(NntpError::UnexpectedResponse(412, _)) if next.sent => {
                // The server wants a group selected first. The connection is still in sync: put the
                // article back and continue one request at a time, which selects the group.
                let ticket = next.guard.take();
                core.mutate(|st| st.release(&ticket));
                pipelined = false;
            }
            Err(e) => {
                in_flight.push_front(next);
                release_all(&core, &mut in_flight);
                connection.close();
                set_connected(&core, &mut connected, false, Some(e.to_string()));
                if !after_idle || !matches!(e, NntpError::Closed | NntpError::ConnectFailed(_)) {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            }
        }
    }
}

fn decode_and_write(body: &[u8], path: &std::path::Path, writer: &DiskWriter) -> ArticleOutcome {
    let Ok(part) = crate::yenc::decode(body) else { return ArticleOutcome::Corrupt };
    if let Err(e) = writer.write(&part.data, part.offset, path) {
        return ArticleOutcome::WriteFailed(e.to_string());
    }
    ArticleOutcome::Decoded { intact: part.is_intact(), name: part.name }
}

/// Obfuscated posts put random names in the yEnc header (`b421275e4004cc93…`, no extension) while the
/// subject still names the file (`Release.par2`). Taking those would hide the .par2 index from
/// post-processing, so par2 never renames the files back, and leave the files without extensions.
pub(crate) fn prefers_yenc_name(yenc: &str, subject: &str) -> bool {
    if yenc == subject {
        return false;
    }
    let extension = |name: &str| std::path::Path::new(name).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let yenc_extension = extension(yenc);
    if yenc_extension.is_empty() && !extension(subject).is_empty() {
        return false;
    }
    let stem = if yenc_extension.is_empty() { yenc } else { &yenc[..yenc.len() - yenc_extension.len() - 1] };
    !crate::postprocess::looks_obfuscated(stem)
}
