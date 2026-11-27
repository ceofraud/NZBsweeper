//! The command-line helpers post-processing depends on (par2, 7-Zip, unrar) and running them.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::io::AsyncReadExt;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalTools {
    pub par2: Option<PathBuf>,
    pub seven_zip: Option<PathBuf>,
    pub unrar: Option<PathBuf>,
}

impl ExternalTools {
    pub fn discover() -> ExternalTools {
        ExternalTools { par2: find(&["par2"]), seven_zip: find(&["7zz", "7z", "7za"]), unrar: find(&["unrar"]) }
    }

    /// The tools the settings ask for: the discovered ones (bundled first), or with "Use Bundled
    /// Tools" off, the chosen files. A chosen file that is not an executable counts as missing.
    pub fn for_settings(settings: &crate::settings::EngineSettings) -> ExternalTools {
        let mut tools = ExternalTools::discover();
        if !settings.use_bundled_tools {
            let chosen = |path: &Option<PathBuf>| path.as_ref().map(|p| is_executable(p).then(|| p.clone()));
            if let Some(par2) = chosen(&settings.par2_path) {
                tools.par2 = par2;
            }
            if let Some(seven_zip) = chosen(&settings.seven_zip_path) {
                tools.seven_zip = seven_zip;
            }
        }
        tools
    }

    pub fn missing(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.par2.is_none() {
            names.push("par2");
        }
        if self.seven_zip.is_none() && self.unrar.is_none() {
            names.push("7-Zip or unrar");
        }
        names
    }

    /// How to get the missing tools on this platform.
    pub fn install_hint() -> &'static str {
        if cfg!(target_os = "macos") {
            "brew install par2 sevenzip"
        } else if cfg!(windows) {
            "reinstall NZBsweeper (it ships par2 and 7-Zip) or install 7-Zip"
        } else {
            "install the par2 and 7zip packages"
        }
    }
}

/// Folders searched before `PATH`: Homebrew on macOS; next to the executable on Windows, where the
/// installer puts the bundled tools, plus 7-Zip's default location.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent() {
            dirs.push(dir.join("tools"));
            dirs.push(dir.to_path_buf());
            // macOS app bundle: Contents/MacOS/<exe> → Contents/Resources/tools
            dirs.push(dir.join("../Resources/tools"));
        }
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    } else if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = std::env::var_os(var) {
                dirs.push(PathBuf::from(base).join("7-Zip"));
            }
        }
    } else {
        dirs.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs
}

fn find(names: &[&str]) -> Option<PathBuf> {
    let dirs = search_dirs();
    for name in names {
        let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
        for dir in &dirs {
            let candidate = dir.join(&file);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessResult {
    pub status: i32,
    pub output: String,
}

/// Receives a tool's output as it arrives.
pub type OutputHandler = Arc<dyn Fn(&str) + Send + Sync>;

/// Runs a tool to completion, streaming its combined output to `on_output` chunk by chunk.
/// Dropping the future kills the tool.
pub async fn run_process(
    executable: &Path,
    arguments: &[String],
    directory: &Path,
    low_priority: bool,
    on_output: Option<OutputHandler>,
) -> std::io::Result<ProcessResult> {
    let mut command = tokio::process::Command::new(executable);
    command
        .args(arguments)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    if low_priority {
        // SAFETY: nice() is async-signal-safe and touches nothing but the child's own priority.
        unsafe {
            command.pre_exec(|| {
                libc::nice(10);
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        command.creation_flags(CREATE_NO_WINDOW | if low_priority { BELOW_NORMAL_PRIORITY_CLASS } else { 0 });
    }
    #[cfg(not(any(unix, windows)))]
    let _ = low_priority;

    let mut child = command.spawn()?;
    let collected = Arc::new(Mutex::new(String::new()));
    let readers: Vec<_> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|mut pipe| {
        let collected = collected.clone();
        let on_output = on_output.clone();
        async move {
            let mut buf = vec![0u8; 16 * 1024];
            // Finished means both the process exited and its output reached EOF, so the last line
            // (where par2 reports how many recovery blocks it needs) is never lost.
            while let Ok(n) = pipe.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                append_bounded(&mut collected.lock(), &text);
                if let Some(f) = &on_output {
                    f(&text);
                }
            }
        }
    })
    .map(tokio::spawn)
    .collect();
    let status = child.wait().await?;
    for reader in readers {
        let _ = reader.await;
    }
    let output = collected.lock().clone();
    Ok(ProcessResult { status: status.code().unwrap_or(-1), output })
}

/// Keeps memory bounded on chatty tools; only the tail of the output is ever parsed.
fn append_bounded(output: &mut String, text: &str) {
    output.push_str(text);
    if output.len() > 200_000 {
        let mut cut = output.len() - 100_000;
        while !output.is_char_boundary(cut) {
            cut += 1;
        }
        output.drain(..cut);
    }
}
