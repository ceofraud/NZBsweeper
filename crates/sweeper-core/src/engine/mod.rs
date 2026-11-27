//! The download engine: queue, connection workers, post-processing and persistence.
//!
//! All mutable state lives in one `State` behind a mutex; every operation locks it briefly and never
//! across an `.await`. Network I/O and yEnc decoding run in worker tasks (`download.rs`), external tools
//! in the post-processor, database writes on the queue store's thread. Frontends read immutable
//! [`Snapshot`]s and get a callback when something changed.

mod download;
mod processing;
mod queue;
mod snapshot;
mod vpn;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local};
use parking_lot::Mutex;
use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::api::ApiServer;
use crate::credentials::CredentialStore;
use crate::database::{FileRecord, FileUpdate, JobChange, JobRecord, JobUpdate, QueueStore, StateDatabase, StoredArticle};
use crate::disk_writer::DiskWriter;
use crate::model::{Job, JobFile, JobPriority, JobState};
use crate::rate_limiter::RateLimiter;
use crate::settings::{EngineSettings, SettingsStore};
use crate::tools::ExternalTools;

pub use download::ArticleTicket;
pub use queue::{AddOptions, SortKey};
pub use snapshot::{FileSummary, JobSummary, Snapshot, api_id};
pub use vpn::{VpnState, VpnStatus};

#[cfg(test)]
pub(crate) use download::ArticleOutcome;
pub(crate) use download::WorkerPool;
pub(crate) use processing::ProcessingRun;

/// Live status of one configured server, for the status bar and settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerStatus {
    pub active_connections: i64,
    pub last_error: Option<String>,
}

/// Something frontends may want to tell the user about.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    /// A job reached Done or a failure state.
    JobFinished(JobSummary),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError(pub String);

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EngineError {}

impl From<crate::nzb::NzbError> for EngineError {
    fn from(e: crate::nzb::NzbError) -> Self {
        EngineError(e.to_string())
    }
}

impl From<std::io::Error> for EngineError {
    fn from(e: std::io::Error) -> Self {
        EngineError(e.to_string())
    }
}

/// Shuts the engine's runtime down once the last `Engine` handle is gone.
struct RuntimeOwner(Option<Runtime>);

impl Drop for RuntimeOwner {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}

/// A handle to the engine. Cheap to clone; the engine and its runtime shut down when the last handle
/// is dropped (call [`Core::stop`] first to save the queue).
#[derive(Clone)]
pub struct Engine {
    core: Arc<Core>,
    _runtime: Arc<RuntimeOwner>,
}

impl std::ops::Deref for Engine {
    type Target = Core;
    fn deref(&self) -> &Core {
        &self.core
    }
}

impl Engine {
    /// Opens the engine on `support_directory` (default: the platform location, see
    /// [`crate::paths::support_directory`]). Nothing connects before [`Core::start`].
    pub fn new(support_directory: Option<PathBuf>) -> Engine {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("sweeper-engine")
            .enable_all()
            .build()
            .expect("start engine runtime");
        let handle = runtime.handle().clone();
        let dir = support_directory.unwrap_or_else(crate::paths::support_directory);
        let credentials = CredentialStore::new(&dir);
        let core = Core::new(dir, handle, credentials);
        Engine { core, _runtime: Arc::new(RuntimeOwner(Some(runtime))) }
    }

    /// Like [`Engine::new`] with passwords kept in memory instead of the system store.
    #[cfg(test)]
    pub fn with_memory_credentials(support_directory: PathBuf) -> Engine {
        let engine = Engine::new(Some(support_directory));
        *engine.core.credentials.lock() = Arc::new(CredentialStore::in_memory());
        engine
    }

    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }
}

type Listener = Arc<dyn Fn() + Send + Sync>;
type EventHandler = Arc<dyn Fn(&EngineEvent) + Send + Sync>;

/// The engine itself. Reached through [`Engine`]; the remote API holds it weakly.
pub struct Core {
    pub(crate) state: Mutex<State>,
    pub(crate) handle: Handle,
    pub(crate) writer: Arc<DiskWriter>,
    pub(crate) limiter: Arc<RateLimiter>,
    pub(crate) credentials: Mutex<Arc<CredentialStore>>,
    pub(crate) support_directory: PathBuf,
    settings_store: SettingsStore,
    version: AtomicU64,
    published_version: AtomicU64,
    listeners: Mutex<Vec<Listener>>,
    event_handlers: Mutex<Vec<EventHandler>>,
    /// The last snapshot and the engine version it was checked against.
    snapshot_cache: Mutex<Option<(u64, Arc<Snapshot>)>>,
    /// Tickets of worker tasks that were cancelled mid-article; requeued on the next claim.
    pub(crate) orphaned_tickets: Mutex<Vec<ArticleTicket>>,
    /// The last finished job's files read from disk, with the folder and when (see `Core::job_files`).
    done_files: Mutex<Option<(PathBuf, Instant, Vec<FileSummary>)>>,
}

pub(crate) struct State {
    pub(crate) core: Weak<Core>,
    pub(crate) handle: Handle,
    pub(crate) jobs: Vec<Job>,
    pub(crate) settings: EngineSettings,
    pub(crate) speed: i64,
    pub(crate) speed_graph: Vec<i64>,
    pub(crate) transferred_this_month: i64,
    pub(crate) server_status: HashMap<Uuid, ServerStatus>,
    pub(crate) tools: ExternalTools,
    pub(crate) last_error: Option<String>,
    pub(crate) is_running: bool,

    // Downloading
    pub(crate) pools: HashMap<Uuid, WorkerPool>,
    pub(crate) next_pool_generation: u64,
    pub(crate) bytes_this_tick: i64,
    pub(crate) job_bytes_this_tick: HashMap<Uuid, i64>,
    /// Folders of jobs removed this session; never reused, since late writes to them are discarded.
    pub(crate) retired_directories: HashSet<PathBuf>,

    // Post-processing
    pub(crate) processing: Option<ProcessingRun>,

    // Housekeeping
    store: Option<QueueStore>,
    dirty: bool,
    last_save: Instant,
    ticker: Option<JoinHandle<()>>,
    publisher: Option<JoinHandle<()>>,
    tick_count: u64,
    speed_history: Vec<i64>,
    applied_speed_limit: Option<Option<i64>>,
    settings_apply: Option<JoinHandle<()>>,
    api: Option<ApiServer>,
    api_config: Option<ApiConfig>,
    sleep_guard: Option<keepawake::KeepAwake>,
    watched_files: HashSet<String>,
    watch_scan_running: bool,
    /// Whether the user was told the watch folder can't be read; told again only after it worked.
    watch_folder_failed: bool,
    /// The month `transferred_this_month` counts, as "2026-10".
    pub(crate) transfer_month: String,
    /// The monthly total as last written to the database, so unchanged totals are not rewritten.
    stored_transfer: String,
    pending_events: Vec<EngineEvent>,
    /// Per job, a fingerprint of what the last save stored (see [`fingerprint`]).
    saved_fingerprints: HashMap<Uuid, u64>,
    /// Bumped whenever the settings change, so snapshots tell frontends to re-read them.
    pub(crate) settings_revision: u64,

    // VPN check (vpn.rs)
    pub(crate) vpn: VpnStatus,
    /// With "only through a VPN": the interface connections are tied to, while it is connected.
    pub(crate) vpn_binding: Option<crate::network::NetworkInterface>,
    vpn_check_running: bool,
    /// Bumped when the VPN settings change, so a check that started before is not taken.
    vpn_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ApiConfig {
    port: i64,
    key: String,
    whitelist: String,
}

const TRANSFER_PARAMETER: &str = "monthlyTransferred";
const SPEED_GRAPH_SECONDS: usize = 120;

impl Core {
    fn new(support_directory: PathBuf, handle: Handle, credentials: CredentialStore) -> Arc<Core> {
        let settings_store = SettingsStore::new(&support_directory);
        let settings = settings_store.load();
        // Persist right away so generated defaults (like the API key) stay stable across launches.
        let _ = settings_store.save(&settings);
        let tools = ExternalTools::for_settings(&settings);
        Arc::new_cyclic(|weak| Core {
            state: Mutex::new(State {
                core: weak.clone(),
                handle: handle.clone(),
                jobs: Vec::new(),
                settings,
                speed: 0,
                // Two minutes of zeros from the start: an idle tick then changes nothing frontends show.
                speed_graph: vec![0; SPEED_GRAPH_SECONDS],
                transferred_this_month: 0,
                server_status: HashMap::new(),
                tools,
                last_error: None,
                is_running: false,
                pools: HashMap::new(),
                next_pool_generation: 0,
                bytes_this_tick: 0,
                job_bytes_this_tick: HashMap::new(),
                retired_directories: HashSet::new(),
                processing: None,
                store: None,
                dirty: false,
                last_save: Instant::now() - Duration::from_secs(3600),
                ticker: None,
                publisher: None,
                tick_count: 0,
                speed_history: Vec::new(),
                applied_speed_limit: None,
                settings_apply: None,
                api: None,
                api_config: None,
                sleep_guard: None,
                watched_files: HashSet::new(),
                watch_scan_running: false,
                watch_folder_failed: false,
                transfer_month: String::new(),
                stored_transfer: String::new(),
                pending_events: Vec::new(),
                settings_revision: 0,
                saved_fingerprints: HashMap::new(),
                vpn: VpnStatus::default(),
                vpn_binding: None,
                vpn_check_running: false,
                vpn_generation: 0,
            }),
            handle,
            writer: Arc::new(DiskWriter::default()),
            limiter: Arc::new(RateLimiter::default()),
            credentials: Mutex::new(Arc::new(credentials)),
            support_directory,
            settings_store,
            version: AtomicU64::new(1),
            published_version: AtomicU64::new(0),
            listeners: Mutex::new(Vec::new()),
            event_handlers: Mutex::new(Vec::new()),
            snapshot_cache: Mutex::new(None),
            orphaned_tickets: Mutex::new(Vec::new()),
            done_files: Mutex::new(None),
        })
    }

    /// Runs `f` on the locked state, then announces the change and delivers events outside the lock.
    pub(crate) fn mutate<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        self.mutate_if_changed(|st| (f(st), true))
    }

    /// Like [`Core::mutate`] for closures that report whether they changed anything: an idle worker
    /// looking for work several times a second must not count as a change.
    pub(crate) fn mutate_if_changed<R>(&self, f: impl FnOnce(&mut State) -> (R, bool)) -> R {
        let (result, changed, events) = {
            let mut state = self.state.lock();
            let (result, changed) = f(&mut state);
            (result, changed, std::mem::take(&mut state.pending_events))
        };
        if changed || !events.is_empty() {
            self.version.fetch_add(1, Ordering::Relaxed);
        }
        if !events.is_empty() {
            let handlers = self.event_handlers.lock().clone();
            for event in &events {
                for handler in &handlers {
                    handler(event);
                }
            }
        }
        result
    }

    /// Read-only access to the queue.
    #[cfg(test)]
    pub fn inspect<R>(&self, f: impl FnOnce(&[Job]) -> R) -> R {
        f(&self.state.lock().jobs)
    }

    pub(crate) fn credentials(&self) -> Arc<CredentialStore> {
        self.credentials.lock().clone()
    }

    // MARK: - Observation

    /// Called (from an engine thread, at most four times a second) whenever the snapshot changed.
    pub fn add_listener(&self, listener: impl Fn() + Send + Sync + 'static) {
        self.listeners.lock().push(Arc::new(listener));
    }

    pub fn add_event_handler(&self, handler: impl Fn(&EngineEvent) + Send + Sync + 'static) {
        self.event_handlers.lock().push(Arc::new(handler));
    }

    /// Bumped on every change; frontends compare it to skip work.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    /// The current state for display. Cached until something changes; when a change leaves everything
    /// frontends show as it was (the once-a-second tick while idle), the previous snapshot, with its
    /// `version`, is kept, so frontends comparing versions skip the work.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        let version = self.version();
        if let Some((checked, cached)) = self.snapshot_cache.lock().as_ref()
            && *checked == version
        {
            return cached.clone();
        }
        let fresh = self.state.lock().snapshot(version);
        let mut cache = self.snapshot_cache.lock();
        let snapshot = match cache.as_ref() {
            Some((_, old)) if old.same_content(&fresh) => old.clone(),
            _ => Arc::new(fresh),
        };
        // A slower caller that read an older version must not replace a newer entry.
        if cache.as_ref().is_none_or(|(checked, _)| *checked <= version) {
            *cache = Some((version, snapshot.clone()));
        }
        snapshot
    }

    /// Notifies listeners when what they show changed, not on every internal change.
    fn publish_if_changed(&self) {
        let version = self.snapshot().version;
        if self.published_version.swap(version, Ordering::Relaxed) != version {
            let listeners = self.listeners.lock().clone();
            for listener in listeners {
                listener();
            }
        }
    }

    // MARK: - Lifecycle

    /// Loads the saved queue and starts connections, the API server and the periodic tick.
    pub fn start(&self) {
        self.mutate(|st| st.start());
    }

    /// Stops downloading and processing and writes the queue. Blocks until it is stored.
    pub fn stop(&self) {
        let store = self.mutate(|st| st.stop());
        if let Some(store) = store {
            store.flush();
        }
    }

    pub fn is_running(&self) -> bool {
        self.state.lock().is_running
    }

    pub fn clear_error(&self) {
        self.mutate(|st| st.last_error = None);
    }

    pub fn refresh_tools(&self) {
        self.mutate(|st| st.tools = ExternalTools::for_settings(&st.settings));
    }

    /// Replaces the post-processing tools (tests, or a user-chosen location).
    pub fn set_tools(&self, tools: ExternalTools) {
        self.mutate(|st| st.tools = tools);
    }

    pub fn support_directory(&self) -> &Path {
        &self.support_directory
    }

    // MARK: - Settings

    pub fn settings(&self) -> EngineSettings {
        self.state.lock().settings.clone()
    }

    pub fn set_settings(&self, settings: EngineSettings) {
        self.mutate(|st| st.set_settings(settings));
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut EngineSettings)) {
        self.mutate(|st| {
            let mut settings = st.settings.clone();
            f(&mut settings);
            st.set_settings(settings);
        });
    }

    /// The stored password of a server ("" when none).
    pub fn password(&self, server: Uuid) -> String {
        self.credentials().password(server)
    }

    /// Stores a server password and reconnects that server with it.
    pub fn set_password(&self, server: Uuid, password: &str) -> Result<(), EngineError> {
        self.credentials().set_password(server, password).map_err(EngineError)?;
        self.reload_server(server);
        Ok(())
    }

    /// Where passwords are kept, for the settings UI ("credentials file").
    pub fn credential_store_name(&self) -> &'static str {
        self.credentials().describe()
    }

    /// [`Core::test_connection`] for callers outside any async runtime (UI threads). Blocks.
    pub fn test_connection_blocking(&self, server: crate::settings::ServerConfig, password: String) -> Result<(), String> {
        self.handle.block_on(self.test_connection(server, password))
    }

    /// Connects and logs in once with `server` and `password`, for "Test Connection". With "only
    /// through a VPN" it goes through the VPN too.
    pub async fn test_connection(&self, server: crate::settings::ServerConfig, password: String) -> Result<(), String> {
        let address = crate::nntp::NntpServerAddress {
            host: server.host.clone(),
            port: u16::try_from(server.port).unwrap_or(0),
            use_tls: server.use_tls,
            username: server.username.clone(),
            password,
        };
        let route = self.state.lock().connection_route()?;
        self.handle
            .spawn(async move {
                let mut connection = crate::nntp::NntpConnection::new(address, Duration::from_secs(15));
                connection.set_route(route);
                let result = connection.connect().await.map_err(|e| e.to_string());
                connection.quit().await;
                result
            })
            .await
            .map_err(|e| e.to_string())?
    }

    /// The network interfaces that are up, VPNs first, for choosing the one downloads go through. Blocks
    /// briefly.
    pub fn network_interfaces(&self) -> Vec<crate::network::NetworkInterface> {
        crate::network::interfaces()
    }
}

impl State {
    pub(crate) fn core(&self) -> Option<Arc<Core>> {
        self.core.upgrade()
    }

    pub(crate) fn report(&mut self, message: impl Into<String>) {
        self.last_error = Some(message.into());
    }

    pub(crate) fn emit(&mut self, event: EngineEvent) {
        self.pending_events.push(event);
    }

    pub(crate) fn job_index(&self, id: Uuid) -> Option<usize> {
        self.jobs.iter().position(|j| j.id == id)
    }

    pub(crate) fn job_mut(&mut self, id: Uuid) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    fn start(&mut self) {
        if self.is_running {
            return;
        }
        self.is_running = true;
        let Some(core) = self.core() else { return };
        match StateDatabase::open(&core.support_directory.join("NZBsweeper.sqlite")) {
            Ok(database) => {
                match database.load() {
                    Ok(records) => {
                        // Jobs already in memory (added before start, or kept from a previous stop) are
                        // newer than their stored copies; loading those again would list them twice.
                        let mut loaded: Vec<Job> = records
                            .into_iter()
                            .filter(|r| !self.jobs.iter().any(|j| j.id == r.unique_id))
                            .map(make_job)
                            .collect();
                        // What is stored needs no rewrite until it changes.
                        self.saved_fingerprints = loaded.iter().map(|j| (j.id, fingerprint(j))).collect();
                        loaded.append(&mut self.jobs);
                        self.jobs = loaded;
                    }
                    Err(e) => self.report(format!("Database error: {e}")),
                }
                if let Some(watched) = database.parameter("watchedFiles") {
                    self.watched_files = watched.split('\n').map(str::to_string).collect();
                }
                if let Some(stored) = database.parameter(TRANSFER_PARAMETER) {
                    self.stored_transfer = stored.clone();
                    let parts: Vec<&str> = stored.split(' ').collect();
                    if let [month, bytes] = parts[..]
                        && let Ok(bytes) = bytes.parse() {
                            self.transfer_month = month.to_string();
                            self.transferred_this_month = bytes;
                        }
                    self.record_transfer(0, Local::now()); // a new month starts from zero
                }
                let weak = self.core.clone();
                self.store = Some(QueueStore::spawn(database, move |message| {
                    if let Some(core) = weak.upgrade() {
                        core.mutate(|st| {
                            st.report(message);
                            // The write was rolled back: send every job again next time.
                            st.saved_fingerprints.clear();
                            st.dirty = true;
                        });
                    }
                }));
            }
            Err(e) => self.report(format!("Database error: {e}")),
        }
        let ids: Vec<Uuid> = self.jobs.iter().map(|j| j.id).collect();
        for job in &mut self.jobs {
            // Whatever was mid-processing when we quit starts that phase over.
            if job.state.is_processing() && job.state != JobState::WaitingForUser {
                job.state = JobState::WaitingForProcessing;
            }
            if job.state == JobState::Downloading {
                job.state = JobState::Queued;
            }
        }
        for id in ids {
            if self.job_mut(id).is_some_and(|j| j.state.is_download_phase()) {
                self.reconcile(id);
            }
        }
        // Before the workers: with "only through a VPN" they wait for the check to find it.
        self.start_vpn_check();
        self.restart_workers();
        self.apply_api_server();
        self.apply_speed_limit();
        let weak = self.core.clone();
        self.ticker = Some(self.handle.spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval.tick().await;
            loop {
                interval.tick().await;
                let Some(core) = weak.upgrade() else { break };
                core.mutate(|st| st.tick());
            }
        }));
        let weak = self.core.clone();
        self.publisher = Some(self.handle.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let Some(core) = weak.upgrade() else { break };
                core.publish_if_changed();
            }
        }));
        self.schedule_post_processing();
    }

    /// Returns the queue store so the caller can wait for it outside the lock.
    fn stop(&mut self) -> Option<QueueStore> {
        if !self.is_running {
            return None;
        }
        self.is_running = false;
        for task in [self.ticker.take(), self.settings_apply.take(), self.publisher.take()].into_iter().flatten() {
            task.abort();
        }
        if let Some(run) = self.processing.take() {
            run.task.abort();
        }
        self.stop_workers();
        if let Some(api) = self.api.take() {
            api.stop();
        }
        self.api_config = None;
        self.sleep_guard = None;
        self.save(true);
        self.store_transferred();
        self.store.clone()
    }

    // MARK: - Periodic work

    fn tick(&mut self) {
        self.tick_count += 1;
        self.speed_history.push(self.bytes_this_tick);
        if self.speed_history.len() > 5 {
            self.speed_history.remove(0);
        }
        self.speed = self.speed_history.iter().sum::<i64>() / self.speed_history.len() as i64;
        self.speed_graph.push(self.speed);
        if self.speed_graph.len() > SPEED_GRAPH_SECONDS {
            self.speed_graph.remove(0);
        }
        self.record_transfer(self.bytes_this_tick, Local::now());
        let per_job = std::mem::take(&mut self.job_bytes_this_tick);
        for job in &mut self.jobs {
            let bytes = per_job.get(&job.id).copied();
            if job.speed > 0 || bytes.is_some() {
                job.speed = if job.state == JobState::Downloading { (job.speed * 3 + bytes.unwrap_or(0)) / 4 } else { 0 };
            }
        }
        self.bytes_this_tick = 0;
        // Articles of cancelled workers otherwise only go back when another worker asks for work, which
        // never happens once their server is disabled or removed.
        if self.release_orphans() {
            self.mark_dirty();
        }

        if self.settings.speed_limit_until.is_some_and(|until| until < chrono::Utc::now()) {
            let mut settings = self.settings.clone();
            settings.speed_limit_enabled = false;
            settings.speed_limit_until = None;
            self.set_settings(settings);
        }
        self.apply_speed_limit(); // also follows the scheduler's time window
        self.update_sleep_prevention();
        if self.tick_count.is_multiple_of(5) {
            self.start_watch_scan();
        }
        // A VPN that drops or comes back is noticed within a few seconds.
        if self.tick_count.is_multiple_of(3) {
            self.start_vpn_check();
        }
        if self.tick_count.is_multiple_of(15) {
            self.store_transferred();
        }
        self.save(false);
    }

    /// Adds received bytes to this month's total, starting over when the calendar month changes.
    pub(crate) fn record_transfer(&mut self, bytes: i64, date: DateTime<Local>) {
        let month = format!("{:04}-{:02}", date.year(), date.month());
        if month != self.transfer_month {
            self.transfer_month = month;
            self.transferred_this_month = 0;
        }
        if bytes > 0 {
            self.transferred_this_month += bytes;
        }
    }

    /// Writes the monthly total when it changed.
    fn store_transferred(&mut self) {
        let value = format!("{} {}", self.transfer_month, self.transferred_this_month);
        let Some(store) = &self.store else { return };
        if self.transfer_month.is_empty() || value == self.stored_transfer {
            return;
        }
        store.set_parameter(TRANSFER_PARAMETER, &value);
        self.stored_transfer = value;
    }

    /// Whether data is flowing or about to: a scheduler pause window, or waiting for the VPN, holds every
    /// connection idle.
    pub(crate) fn is_downloading(&self) -> bool {
        !self.settings.scheduler_pauses_downloads() && !self.vpn_blocks_downloads() && self.jobs.iter().any(|j| j.state == JobState::Downloading && !j.is_paused)
    }

    pub(crate) fn remaining_bytes(&self) -> i64 {
        self.jobs.iter().filter(|j| j.state.is_download_phase() && !j.is_paused).map(Job::remaining_bytes).sum()
    }

    fn update_sleep_prevention(&mut self) {
        let busy = self.settings.prevent_sleep_while_downloading && (self.is_downloading() || self.processing.is_some());
        if busy && self.sleep_guard.is_none() {
            self.sleep_guard = keepawake::Builder::default()
                .idle(true)
                .reason("Downloading from Usenet")
                .app_name("NZBsweeper")
                .app_reverse_domain("com.ceofraud.nzbsweeper")
                .create()
                .ok();
        } else if !busy {
            self.sleep_guard = None;
        }
    }

    /// Every few seconds: reads new `.nzb` files from the watch folder off the engine thread, so
    /// connections never wait on a slow or large folder, then adds them.
    fn start_watch_scan(&mut self) {
        if self.watch_scan_running {
            return;
        }
        let Some(folder) = self.settings.watch_folder.clone().filter(|_| self.settings.watch_folder_enabled) else { return };
        let Some(core) = self.core() else { return };
        self.watch_scan_running = true;
        let known = self.watched_files.clone();
        self.handle.spawn(async move {
            let scan = tokio::task::spawn_blocking(move || read_watch_folder(&folder, &known))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            let trash = core.mutate(|st| {
                st.watch_scan_running = false;
                st.take_watch_scan(scan)
            });
            if !trash.is_empty() {
                let _ = tokio::task::spawn_blocking(move || trash.iter().for_each(|p| drop(trash::delete(p)))).await;
            }
        });
    }

    /// The whole scan at once, for tests.
    #[cfg(test)]
    pub(crate) fn scan_watch_folder(&mut self) {
        let Some(folder) = self.settings.watch_folder.clone().filter(|_| self.settings.watch_folder_enabled) else { return };
        let scan = read_watch_folder(&folder, &self.watched_files);
        for path in self.take_watch_scan(scan) {
            let _ = trash::delete(&path);
        }
    }

    /// Adds what a scan read, or says once that the folder can't be read (no permission, a drive that
    /// is not mounted): otherwise the watch folder just silently does nothing.
    fn take_watch_scan(&mut self, scan: Result<WatchScan, String>) -> Vec<PathBuf> {
        match scan {
            Ok(scan) => {
                self.watch_folder_failed = false;
                self.apply_watch_scan(scan)
            }
            Err(e) => {
                if !self.watch_folder_failed {
                    self.watch_folder_failed = true;
                    let folder = self.settings.watch_folder.as_deref().map(|f| f.display().to_string()).unwrap_or_default();
                    self.report(format!("Can't read the watch folder {folder}: {e}"));
                }
                Vec::new()
            }
        }
    }

    /// Adds what a scan read. Returns the files to move to the trash ("delete NZB after adding").
    fn apply_watch_scan(&mut self, scan: WatchScan) -> Vec<PathBuf> {
        let mut changed = false;
        let mut trash = Vec::new();
        for file in scan.new {
            // Seen meanwhile (two scans never overlap, but a restart reloads the list).
            if !self.watched_files.insert(file.key) {
                continue;
            }
            changed = true;
            match self.add_nzb_data(&file.data, &file.name, AddOptions::default()) {
                Ok(_) if self.settings.delete_nzb_after_add => trash.push(file.path),
                Ok(_) => {}
                Err(e) => self.report(format!("{}: {e}", file.name)),
            }
        }
        // Forget files that are gone (added and deleted, or moved away), so the list does not grow forever.
        let before = self.watched_files.len();
        self.watched_files.retain(|key| scan.present.contains(key));
        changed |= self.watched_files.len() != before;
        if changed && let Some(store) = &self.store {
            let value: Vec<&str> = self.watched_files.iter().map(String::as_str).collect();
            store.set_parameter("watchedFiles", &value.join("\n"));
        }
        trash
    }

    // MARK: - Settings

    pub(crate) fn set_settings(&mut self, settings: EngineSettings) {
        let old = std::mem::replace(&mut self.settings, settings);
        self.settings_revision += 1;
        if let Some(core) = self.core()
            && let Err(e) = core.settings_store.save(&self.settings) {
                self.report(format!("Could not save settings: {e}"));
            }
        if old.servers != self.settings.servers {
            self.fail_articles_no_server_can_deliver();
        }
        let s = &self.settings;
        if (old.use_bundled_tools, &old.par2_path, &old.seven_zip_path) != (s.use_bundled_tools, &s.par2_path, &s.seven_zip_path) {
            self.tools = ExternalTools::for_settings(s);
        }
        if !self.is_running {
            return;
        }
        // Right away, not after typing settles: no connection may keep going around a VPN just turned on.
        let s = &self.settings;
        if (old.vpn_check, old.vpn_only, &old.vpn_interface) != (s.vpn_check, s.vpn_only, &s.vpn_interface) {
            let reconnect = old.vpn_only != s.vpn_only || (s.vpn_only && old.vpn_interface != s.vpn_interface);
            self.vpn_settings_changed(reconnect);
        } else if old.servers != self.settings.servers && self.settings.vpn_check {
            // New hosts: look up where they lead.
            self.vpn_generation += 1;
            self.start_vpn_check();
        }
        // Text fields change settings on every keystroke; reconnect once typing settles.
        if let Some(task) = self.settings_apply.take() {
            task.abort();
        }
        let weak = self.core.clone();
        self.settings_apply = Some(self.handle.spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            if let Some(core) = weak.upgrade() {
                core.mutate(|st| {
                    st.settings_apply = None;
                    st.restart_workers();
                    st.apply_api_server();
                    st.apply_speed_limit();
                });
            }
        }));
    }

    pub(crate) fn apply_speed_limit(&mut self) {
        let limit = self.settings.effective_speed_limit();
        if self.applied_speed_limit == Some(limit) {
            return;
        }
        self.applied_speed_limit = Some(limit);
        if let Some(core) = self.core() {
            core.limiter.set_rate(limit);
        }
    }

    fn apply_api_server(&mut self) {
        let wanted = self.settings.remote_control_enabled.then(|| ApiConfig {
            port: self.settings.remote_port,
            key: self.settings.remote_api_key.clone(),
            whitelist: self.settings.remote_whitelist.clone(),
        });
        if wanted == self.api_config && (wanted.is_none() || self.api.is_some()) {
            return;
        }
        if let Some(api) = self.api.take() {
            api.stop();
        }
        self.api_config = wanted.clone();
        let Some(wanted) = wanted else { return };
        match ApiServer::start(self.core.clone(), &self.handle, wanted.port, &wanted.key, &wanted.whitelist) {
            Ok(server) => self.api = Some(server),
            Err(e) => self.report(format!("Remote API: {e}")),
        }
    }

    // MARK: - Persistence

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Writes the queue in the background. Article state changes constantly while downloading, so
    /// unforced saves happen at most every 15 seconds then.
    fn save(&mut self, force: bool) {
        if !self.dirty || self.store.is_none() {
            return;
        }
        if !force && self.is_downloading() && self.last_save.elapsed() < Duration::from_secs(15) {
            return;
        }
        self.dirty = false;
        self.last_save = Instant::now();
        // Only jobs that changed since the last save are written; with a long queue usually just the one
        // downloading. A stored job only sends what can change (article states, not message ids), which
        // keeps the copy made under this lock small.
        let order: Vec<Uuid> = self.jobs.iter().map(|j| j.id).collect();
        let mut fingerprints = HashMap::with_capacity(self.jobs.len());
        let mut changed = Vec::new();
        for job in &self.jobs {
            let fp = fingerprint(job);
            match self.saved_fingerprints.get(&job.id) {
                Some(saved) if *saved == fp => {}
                Some(_) => changed.push(JobChange::Update(update(job))),
                None => changed.push(JobChange::Full(record(job))),
            }
            fingerprints.insert(job.id, fp);
        }
        self.saved_fingerprints = fingerprints;
        if let Some(store) = &self.store {
            store.save(order, changed);
        }
    }
}

/// `.nzb` files in the watch folder: the keys of all of them, and the contents of those not seen yet.
struct WatchScan {
    present: HashSet<String>,
    new: Vec<WatchedFile>,
}

struct WatchedFile {
    key: String,
    name: String,
    path: PathBuf,
    data: Vec<u8>,
}

/// An error when the folder cannot be read (e.g. an unmounted drive): then nothing is forgotten either.
fn read_watch_folder(folder: &Path, known: &HashSet<String>) -> Result<WatchScan, String> {
    let entries = std::fs::read_dir(folder).map_err(|e| e.to_string())?;
    let mut scan = WatchScan { present: HashSet::new(), new: Vec::new() };
    for entry in entries.flatten() {
        let path = entry.path();
        if !crate::util::extension(&path).eq_ignore_ascii_case("nzb") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_secs_f64());
        let name = crate::util::file_name(&path);
        let key = format!("{name}|{modified}");
        scan.present.insert(key.clone());
        if known.contains(&key) {
            continue;
        }
        // Unreadable now (still being written?): tried again on the next scan.
        let Ok(data) = std::fs::read(&path) else { continue };
        scan.new.push(WatchedFile { key, name, path, data });
    }
    Ok(scan)
}

/// A hash of everything `record` stores that can change after a job is added. Titles, subjects,
/// groups, message ids and sizes are fixed at creation, and files and articles are never added or
/// removed, so they are left out (their counts are in, as a guard).
fn fingerprint(job: &Job) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&job.title, job.state.raw(), job.is_paused, job.priority.raw(), &job.password, &job.category).hash(&mut h);
    (&job.completed_path, &job.status_detail, job.failed_article_count, job.awaiting_repair_blocks, job.used_smart_par2_skip).hash(&mut h);
    job.files.len().hash(&mut h);
    for f in &job.files {
        (&f.name, f.is_skipped, f.is_complete, f.crc_failed, f.downloaded_bytes, f.articles.len()).hash(&mut h);
        // As stored: in-flight articles count as queued.
        for a in &f.articles {
            let stored = StoredArticle::of(a);
            h.write_u8((stored.state as u8) << 1 | u8::from(stored.crc_valid));
        }
    }
    h.finish()
}

/// What `StateDatabase::save_changes` needs to update a job that is stored already.
fn update(job: &Job) -> JobUpdate {
    JobUpdate {
        unique_id: job.id,
        title: job.title.clone(),
        state: job.state.raw() as i64,
        is_paused: job.is_paused,
        priority: job.priority.raw() as i64,
        password: job.password.clone(),
        category: job.category.clone(),
        completed_path: job.completed_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        status_detail: job.status_detail.clone(),
        total_bytes: job.total_bytes(),
        downloaded_bytes: job.downloaded_bytes(),
        failed_article_count: job.failed_article_count,
        awaiting_repair_blocks: job.awaiting_repair_blocks,
        used_smart_par2_skip: job.used_smart_par2_skip,
        files: job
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

fn record(job: &Job) -> JobRecord {
    JobRecord {
        unique_id: job.id,
        title: job.title.clone(),
        nzb_file_name: job.nzb_file_name.clone(),
        working_directory: job.working_directory.to_string_lossy().into_owned(),
        state: job.state.raw() as i64,
        is_paused: job.is_paused,
        priority: job.priority.raw() as i64,
        password: job.password.clone(),
        category: job.category.clone(),
        added_date: job.added_date,
        completed_path: job.completed_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        status_detail: job.status_detail.clone(),
        downloaded_bytes: job.downloaded_bytes(),
        failed_article_count: job.failed_article_count,
        awaiting_repair_blocks: job.awaiting_repair_blocks,
        used_smart_par2_skip: job.used_smart_par2_skip,
        files: job
            .files
            .iter()
            .map(|f| FileRecord {
                name: f.name.clone(),
                partial_name: f.partial_name.clone(),
                subject: f.subject.clone(),
                groups: f.groups.clone(),
                post_date: f.post_date,
                is_skipped: f.is_skipped,
                is_complete: f.is_complete,
                crc_failed: f.crc_failed,
                downloaded_bytes: f.downloaded_bytes,
                articles: f.articles.clone(),
            })
            .collect(),
    }
}

fn make_job(r: JobRecord) -> Job {
    let files = r
        .files
        .into_iter()
        .map(|f| {
            let mut file = JobFile::new(f.name, f.partial_name, f.subject, f.groups, f.post_date, f.articles, f.is_skipped);
            file.is_complete = f.is_complete;
            file.crc_failed = f.crc_failed;
            file.downloaded_bytes = f.downloaded_bytes;
            file.name_from_yenc = true;
            file
        })
        .collect();
    let mut job = Job::new(r.title, r.nzb_file_name, files, PathBuf::from(r.working_directory));
    job.id = r.unique_id;
    job.priority = JobPriority::from_raw(r.priority).unwrap_or_default();
    job.is_paused = r.is_paused;
    job.password = r.password;
    job.category = r.category;
    job.added_date = r.added_date;
    job.state = JobState::from_raw(r.state).unwrap_or(JobState::Queued);
    job.completed_path = r.completed_path.map(PathBuf::from);
    job.status_detail = r.status_detail;
    job.failed_article_count = r.failed_article_count;
    job.awaiting_repair_blocks = r.awaiting_repair_blocks;
    job.used_smart_par2_skip = r.used_smart_par2_skip;
    job
}

#[cfg(test)]
mod tests;
