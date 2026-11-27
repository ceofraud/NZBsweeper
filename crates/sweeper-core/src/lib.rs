//! NZBsweeper's download engine, shared by every frontend (the egui desktop app on Linux, Windows and
//! macOS, and the native SwiftUI app on macOS through `sweeper-ffi`).
//!
//! Start with [`Engine`]: create it, call [`Core::start`], read [`Snapshot`]s and call the queue methods.

pub mod api;
pub mod credentials;
pub mod database;
pub mod disk_writer;
pub mod engine;
pub mod model;
pub mod naming;
pub mod network;
pub mod nntp;
pub mod nzb;
pub mod paths;
pub mod postprocess;
pub mod rate_limiter;
pub mod settings;
pub mod tools;
pub mod util;
pub mod yenc;

pub use engine::{AddOptions, Core, Engine, EngineError, EngineEvent, FileSummary, JobSummary, ServerStatus, Snapshot, SortKey, VpnState, VpnStatus};
pub use network::NetworkInterface;
pub use model::{JobPriority, JobState};
pub use settings::{CleanupExpression, DownloadGroup, EngineSettings, SchedulerAction, SchedulerSettings, ServerConfig};
pub use tools::ExternalTools;
