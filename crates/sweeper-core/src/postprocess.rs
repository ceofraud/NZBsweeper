//! Post-processing of a finished download: check → repair → join → extract → de-obfuscate →
//! cleanup → move to the completed folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;
use regex::Regex;

use crate::model::JobState;
use crate::naming::{recovery_blocks_in_par2_name, valid_filename};
use crate::settings::{CleanupExpression, EngineSettings};
use crate::tools::{ExternalTools, ProcessResult, run_process};
use crate::util::{all_directories, all_files, entries_in, extension, file_name, file_size, files_in, move_path, unique_path};

#[derive(Debug, Clone)]
pub struct ProcessingInput {
    pub title: String,
    pub working_directory: PathBuf,
    pub password: Option<String>,
    /// Every article arrived with a valid CRC, so the PAR2 check may be skipped (SmartCheck).
    pub looks_intact: bool,
    /// A previous pass already fetched extra recovery volumes; verify and repair must run.
    pub awaiting_repair: bool,
    pub completed_folder: PathBuf,
    pub settings: EngineSettings,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProcessingResult {
    Done { path: PathBuf, used_smart_par2_skip: bool },
    NeedsRecoveryBlocks(i64),
    PasswordRequired,
    Failed(JobState, String),
}

/// Progress reports: the step, its fraction done, and an optional detail (the archive being extracted).
pub type Progress = Arc<dyn Fn(JobState, f64, Option<String>) + Send + Sync>;

#[derive(Clone)]
pub struct PostProcessor {
    pub tools: ExternalTools,
    progress: Progress,
}

enum Par2Outcome {
    Ok,
    NeedBlocks(i64),
    Failed(String),
}

enum ExtractOutcome {
    Ok,
    WrongPassword,
    Failed(String),
}

static NEEDED_BLOCKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"You need (\d+) more recovery blocks?").unwrap());
static PERCENTAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,3}(?:\.\d+)?)%").unwrap());

/// Runs blocking file work off the async threads.
async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    tokio::task::spawn_blocking(f).await.expect("blocking task panicked")
}

impl PostProcessor {
    pub fn new(tools: ExternalTools, progress: Progress) -> Self {
        PostProcessor { tools, progress }
    }

    fn report(&self, state: JobState, fraction: f64, detail: Option<String>) {
        (self.progress)(state, fraction, detail);
    }

    pub async fn process(&self, input: ProcessingInput) -> ProcessingResult {
        let dir = input.working_directory.clone();
        let low = input.settings.low_priority_post_processing;
        let mut smart_skipped = false;

        // 1. PAR2 verification and repair.
        if let Some(index) = par2_index(&dir) {
            if input.settings.smart_check && input.looks_intact && !input.awaiting_repair {
                smart_skipped = true;
            } else {
                match self.verify_and_repair(&index, &dir, low).await {
                    Par2Outcome::Ok => {}
                    Par2Outcome::NeedBlocks(n) => return ProcessingResult::NeedsRecoveryBlocks(n),
                    Par2Outcome::Failed(why) => return ProcessingResult::Failed(JobState::CheckFailed, why),
                }
            }
        }

        // 2. Join split files (`movie.mkv.001`, `.002`, …) that are not multi-volume archives.
        self.report(JobState::Joining, 0.0, None);
        let join_dir = dir.clone();
        if let Err(e) = blocking(move || join_split_files(&join_dir)).await {
            return ProcessingResult::Failed(JobState::DecompressFailed, format!("Joining failed: {e}"));
        }

        // 3. Extract archives, repeating on archives found inside archives.
        let passes = if input.settings.recursive_extraction { 3 } else { 1 };
        let mut attempted = std::collections::HashSet::new();
        for _ in 0..passes {
            let sets: Vec<ArchiveSet> = ArchiveSet::find(&dir).into_iter().filter(|s| !attempted.contains(&file_name(&s.first))).collect();
            if sets.is_empty() {
                break;
            }
            let count = sets.len();
            for (i, set) in sets.into_iter().enumerate() {
                attempted.insert(file_name(&set.first));
                self.report(JobState::Decompressing, i as f64 / count as f64, Some(file_name(&set.first)));
                match self.extract(&set, &dir, input.password.as_deref(), low).await {
                    ExtractOutcome::Ok => {
                        for volume in &set.volumes {
                            let _ = std::fs::remove_file(volume);
                        }
                    }
                    ExtractOutcome::WrongPassword => return ProcessingResult::PasswordRequired,
                    ExtractOutcome::Failed(why) => return ProcessingResult::Failed(JobState::DecompressFailed, why),
                }
            }
        }
        self.report(JobState::DecompressFinished, 1.0, None);

        // 4. Obfuscated release names.
        self.report(JobState::CheckingObfuscation, 0.0, None);
        let (d, title) = (dir.clone(), input.title.clone());
        blocking(move || deobfuscate(&d, &title)).await;

        // 5. Cleanup.
        if input.settings.cleanup_files {
            self.report(JobState::CleaningUp, 0.0, None);
            let (d, expressions, empty) =
                (dir.clone(), input.settings.cleanup_expressions.clone(), input.settings.cleanup_empty_folders);
            blocking(move || cleanup(&d, &expressions, empty)).await;
        }
        self.report(JobState::CleanedUp, 1.0, None);

        // 6. Move to the completed folder.
        if !input.settings.move_to_completed {
            return ProcessingResult::Done { path: dir, used_smart_par2_skip: smart_skipped };
        }
        self.report(JobState::MovingToCompleted, 0.0, None);
        let (folder, title, unwrap) = (input.completed_folder.clone(), input.title.clone(), input.settings.no_folder_for_one_file_result);
        match blocking(move || move_to_completed(&dir, &folder, &title, unwrap)).await {
            Ok(path) => ProcessingResult::Done { path, used_smart_par2_skip: smart_skipped },
            Err(e) => ProcessingResult::Failed(JobState::MoveFailed, e.to_string()),
        }
    }

    // MARK: - PAR2

    async fn verify_and_repair(&self, index: &Path, dir: &Path, low_priority: bool) -> Par2Outcome {
        let Some(par2) = &self.tools.par2 else {
            return Par2Outcome::Failed(format!("par2 is not installed ({})", ExternalTools::install_hint()));
        };
        self.report(JobState::Checking, 0.0, None);
        // Passing every file lets par2 find misnamed (obfuscated) files and rename them back.
        let mut args = vec!["r".to_string(), file_name(index)];
        args.extend(files_in(dir).into_iter().filter(|p| p != index && !file_name(p).ends_with(".partial")).map(|p| file_name(&p)));
        let repairing = Arc::new(Mutex::new(false));
        let progress = self.progress.clone();
        let on_output: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |chunk: &str| {
            if chunk.contains("Repairing") || chunk.contains("Repair is required") {
                *repairing.lock() = true;
            }
            if let Some(pct) = last_percentage(chunk) {
                let phase = if *repairing.lock() { JobState::Repairing } else { JobState::Checking };
                progress(phase, pct / 100.0, None);
            }
        });
        let result = match run_process(par2, &args, dir, low_priority, Some(on_output)).await {
            Ok(r) => r,
            Err(e) => return Par2Outcome::Failed(format!("Could not run par2: {e}")),
        };
        if result.status == 0 {
            return Par2Outcome::Ok;
        }
        if let Some(n) = needed_blocks(&result.output) {
            return Par2Outcome::NeedBlocks(n);
        }
        Par2Outcome::Failed(last_line(&result))
    }

    // MARK: - Extraction

    async fn extract(&self, set: &ArchiveSet, dir: &Path, password: Option<&str>, low_priority: bool) -> ExtractOutcome {
        let progress = self.progress.clone();
        let name = file_name(&set.first);
        let report: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |chunk: &str| {
            if let Some(pct) = last_percentage(chunk) {
                progress(JobState::Decompressing, pct / 100.0, Some(name.clone()));
            }
        });
        let first = set.first.to_string_lossy().into_owned();
        let result = if let Some(seven_zip) = &self.tools.seven_zip {
            // -aou: rename on conflicts instead of prompting; -p always given so 7-Zip never prompts.
            let args = vec![
                "x".into(),
                "-y".into(),
                "-aou".into(),
                "-bsp1".into(),
                format!("-p{}", password.unwrap_or("")),
                format!("-o{}", dir.to_string_lossy()),
                first,
            ];
            run_process(seven_zip, &args, dir, low_priority, Some(report)).await
        } else if let (Some(unrar), ArchiveKind::Rar) = (&self.tools.unrar, set.kind) {
            let mut target = dir.to_string_lossy().into_owned();
            target.push(std::path::MAIN_SEPARATOR);
            let args = vec!["x".into(), "-o+".into(), format!("-p{}", password.unwrap_or("-")), first, target];
            run_process(unrar, &args, dir, low_priority, Some(report)).await
        } else {
            return ExtractOutcome::Failed(format!(
                "No extractor installed for {} ({})",
                file_name(&set.first),
                ExternalTools::install_hint()
            ));
        };
        let result = match result {
            Ok(r) => r,
            Err(e) => return ExtractOutcome::Failed(format!("Could not run extractor: {e}")),
        };
        if result.status == 0 {
            return ExtractOutcome::Ok;
        }
        let out = result.output.to_lowercase();
        if out.contains("wrong password") || out.contains("encrypted") || out.contains("incorrect password") {
            return ExtractOutcome::WrongPassword;
        }
        let reason = result.output.lines().rfind(|l| l.to_lowercase().contains("error")).map(str::to_string);
        ExtractOutcome::Failed(reason.unwrap_or_else(|| format!("Extraction failed (exit {})", result.status)))
    }
}

fn last_line(result: &ProcessResult) -> String {
    result
        .output
        .lines()
        .rfind(|l| !l.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("exit {}", result.status))
}

pub fn needed_blocks(output: &str) -> Option<i64> {
    NEEDED_BLOCKS.captures(output).and_then(|c| c[1].parse().ok())
}

/// Tools redraw progress with `\r`, so the last percentage in a chunk is the current one.
pub fn last_percentage(text: &str) -> Option<f64> {
    PERCENTAGE.captures_iter(text).last().and_then(|c| c[1].parse().ok())
}

/// The main `.par2` file: the one without `.volNN+NN` in its name, else the smallest.
pub fn par2_index(dir: &Path) -> Option<PathBuf> {
    let par2s: Vec<PathBuf> = files_in(dir).into_iter().filter(|p| extension(p).eq_ignore_ascii_case("par2")).collect();
    par2s
        .iter()
        .find(|p| recovery_blocks_in_par2_name(&file_name(p)).is_none())
        .cloned()
        .or_else(|| par2s.iter().min_by_key(|p| file_size(p)).cloned())
}

// MARK: - Join

pub fn join_split_files(dir: &Path) -> std::io::Result<()> {
    let archive_like = ["7z", "zip", "rar"];
    let mut groups: std::collections::BTreeMap<String, Vec<PathBuf>> = Default::default();
    for path in files_in(dir) {
        let ext = extension(&path);
        if ext.len() != 3 || !ext.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let base = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if archive_like.contains(&extension(Path::new(&base)).to_lowercase().as_str()) {
            continue;
        }
        groups.entry(base).or_default().push(path);
    }
    for (base, mut parts) in groups {
        parts.sort_by_key(|p| file_name(p));
        // Only join complete sets: .001 (or .000) onwards without gaps. A gap means a missing part,
        // and joining around it would produce a corrupt file and throw the parts away.
        let numbers: Vec<u32> = parts.iter().filter_map(|p| extension(p).parse().ok()).collect();
        let Some(&first) = numbers.first() else { continue };
        if first > 1 || numbers != (first..first + numbers.len() as u32).collect::<Vec<_>>() {
            continue;
        }
        let target = unique_path(&dir.join(&base));
        let mut out = std::fs::File::create(&target)?;
        let mut buf = vec![0u8; 8 << 20];
        for part in &parts {
            let mut input = std::fs::File::open(part)?;
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
            }
        }
        out.flush()?;
        drop(out);
        for part in &parts {
            std::fs::remove_file(part)?;
        }
    }
    Ok(())
}

// MARK: - Obfuscation, cleanup, move

/// Renames the main file to the release title when its name is a random-looking hash.
pub fn deobfuscate(dir: &Path, title: &str) {
    let files: Vec<PathBuf> = all_files(dir).into_iter().filter(|p| !extension(p).eq_ignore_ascii_case("par2")).collect();
    let Some(biggest) = files.iter().max_by_key(|p| file_size(p)) else { return };
    let stem = biggest.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if !looks_obfuscated(&stem) {
        return;
    }
    let mut name = valid_filename(title);
    // An obfuscated name often has no extension at all; then the content tells what the file is.
    let ext = Some(extension(biggest)).filter(|e| !e.is_empty()).or_else(|| sniffed_extension(biggest).map(str::to_string));
    if let Some(ext) = ext {
        name = format!("{name}.{ext}");
    }
    let target = biggest.parent().unwrap_or(dir).join(name);
    let _ = std::fs::rename(biggest, unique_path(&target));
}

/// The usual extension for a file's content, from its leading bytes; None when unknown.
pub fn sniffed_extension(path: &Path) -> Option<&'static str> {
    use std::io::Read;
    let mut head = [0u8; 16];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).ok()?;
    let b = &head[..n];
    let at = |offset: usize, magic: &[u8]| b.len() >= offset + magic.len() && &b[offset..offset + magic.len()] == magic;
    Some(match () {
        _ if at(0, b"%PDF") => "pdf",
        _ if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) => "mkv",
        _ if at(4, b"ftyp") => "mp4",
        _ if at(0, b"RIFF") && at(8, b"AVI ") => "avi",
        _ if at(0, b"RIFF") && at(8, b"WEBP") => "webp",
        _ if at(0, b"RIFF") && at(8, b"WAVE") => "wav",
        _ if at(0, b"Rar!") => "rar",
        _ if at(0, &[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) => "7z",
        _ if at(0, &[0x50, 0x4B, 0x03, 0x04]) => "zip",
        _ if at(0, b"PAR2") => "par2",
        _ if at(0, &[0x89, 0x50, 0x4E, 0x47]) => "png",
        _ if at(0, &[0xFF, 0xD8, 0xFF]) => "jpg",
        _ if at(0, b"fLaC") => "flac",
        _ if at(0, b"ID3") => "mp3",
        _ => return None,
    })
}

static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[0-9a-f]+$").unwrap());
static ALNUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9]+$").unwrap());

/// Hash-like names: a hex string, or one unbroken run of letters and digits mixed together.
/// Real names use separators (`Some_Name_2026`, `Some.Name`), so those are left alone.
pub fn looks_obfuscated(stem: &str) -> bool {
    let len = stem.chars().count();
    if len >= 16 && HEX.is_match(stem) {
        return true;
    }
    len >= 20 && ALNUM.is_match(stem) && stem.bytes().any(|b| b.is_ascii_digit()) && stem.bytes().any(|b| b.is_ascii_alphabetic())
}

pub fn cleanup(dir: &Path, expressions: &[CleanupExpression], remove_empty_folders: bool) {
    // Archive volumes were already removed after extracting them; anything archive-like left over
    // (e.g. nested archives with recursive extraction off) is content and stays.
    let files = all_files(dir);
    // The biggest file is what was downloaded. Name rules can match it by accident (the default sample
    // rule matches "Free Samples 2026.mkv"), and deleting it would throw the download away.
    let main = files.iter().filter(|p| !extension(p).eq_ignore_ascii_case("par2")).max_by_key(|p| file_size(p)).cloned();
    for path in files {
        let name = file_name(&path);
        let is_par2 = extension(&path).eq_ignore_ascii_case("par2");
        if is_par2 || (Some(&path) != main.as_ref() && expressions.iter().any(|e| e.matches(&name))) {
            let _ = std::fs::remove_file(&path);
        }
    }
    // Sample folders count as junk.
    for path in all_directories(dir) {
        if ["sample", "samples"].contains(&file_name(&path).to_lowercase().as_str()) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
    if remove_empty_folders {
        let mut dirs = all_directories(dir);
        dirs.sort_by_key(|d| std::cmp::Reverse(d.as_os_str().len()));
        for d in dirs {
            if std::fs::read_dir(&d).is_ok_and(|mut e| e.next().is_none()) {
                let _ = std::fs::remove_dir(&d);
            }
        }
    }
}

pub fn move_to_completed(dir: &Path, folder: &Path, title: &str, unwrap_single_file: bool) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let items = entries_in(dir);
    if unwrap_single_file && items.len() == 1 && items[0].is_file() {
        let target = unique_path(&folder.join(file_name(&items[0])));
        move_path(&items[0], &target)?;
        let _ = std::fs::remove_dir_all(dir);
        return Ok(target);
    }
    // Download and completed folder are the same: the job's folder is already where it belongs, and
    // `unique_path` would only rename it to "title (2)".
    if dir.parent().is_some_and(|parent| same_path(parent, folder)) {
        return Ok(dir.to_path_buf());
    }
    let target = unique_path(&folder.join(valid_filename(title)));
    move_path(dir, &target)?;
    Ok(target)
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Rar,
    SevenZip,
    Zip,
}

/// One multi-volume archive: the volume to hand to the extractor plus every file belonging to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveSet {
    pub kind: ArchiveKind,
    pub first: PathBuf,
    pub volumes: Vec<PathBuf>,
}

static RAR_PART_ONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*)\.part0*1\.rar$").unwrap());
static RAR_PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.part\d+\.rar$").unwrap());
static SEVEN_ZIP_FIRST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*)\.7z(?:\.0*1)?$").unwrap());

impl ArchiveSet {
    /// Groups the archives in `dir` into sets, each with the volume to hand to the extractor:
    /// `x.part01.rar` (+ `.partNN.rar`), `x.rar` (+ `.rNN`/`.sNN`), `x.7z` / `x.7z.001` (+ `.7z.NNN`), `x.zip` (+ `.zNN`).
    pub fn find(dir: &Path) -> Vec<ArchiveSet> {
        let files = entries_in(dir);
        let volumes = |stem: &str, suffix: &str| -> Vec<PathBuf> {
            let pattern = format!("(?i)^{}{suffix}$", regex::escape(stem));
            let re = Regex::new(&pattern).unwrap();
            files.iter().filter(|p| re.is_match(&file_name(p))).cloned().collect()
        };
        files
            .iter()
            .filter_map(|path| {
                let name = file_name(path).to_lowercase();
                if let Some(c) = RAR_PART_ONE.captures(&name) {
                    return Some(ArchiveSet { kind: ArchiveKind::Rar, first: path.clone(), volumes: volumes(&c[1], r"\.part\d+\.rar") });
                }
                if name.ends_with(".rar") && !RAR_PART.is_match(&name) {
                    let stem = &name[..name.len() - 4];
                    return Some(ArchiveSet { kind: ArchiveKind::Rar, first: path.clone(), volumes: volumes(stem, r"\.(rar|[rs]\d{2,3})") });
                }
                if let Some(c) = SEVEN_ZIP_FIRST.captures(&name) {
                    return Some(ArchiveSet { kind: ArchiveKind::SevenZip, first: path.clone(), volumes: volumes(&c[1], r"\.7z(\.\d+)?") });
                }
                if name.ends_with(".zip") {
                    let stem = &name[..name.len() - 4];
                    return Some(ArchiveSet { kind: ArchiveKind::Zip, first: path.clone(), volumes: volumes(stem, r"\.(zip|z\d{2})") });
                }
                None
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sweeper_testkit::{random_data, temp_dir};

    #[test]
    fn par2_output() {
        assert_eq!(needed_blocks("Repair is not possible.\nYou need 12 more recovery blocks to be able to repair.\n"), Some(12));
        assert_eq!(needed_blocks("You need 1 more recovery block to be able to repair."), Some(1));
        assert_eq!(needed_blocks("All files are correct"), None);
        assert_eq!(last_percentage("Verifying: 10.5%\rVerifying: 47.2%"), Some(47.2));
    }

    #[test]
    fn archive_sets() {
        let dir = temp_dir("archive_sets");
        for name in ["a.part01.rar", "a.part02.rar", "b.rar", "b.r00", "b.r01", "c.7z.001", "c.7z.002", "d.zip", "movie.mkv"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let sets = ArchiveSet::find(&dir);
        let by_first: std::collections::HashMap<String, Vec<String>> = sets
            .iter()
            .map(|s| {
                let mut v: Vec<String> = s.volumes.iter().map(|p| file_name(p)).collect();
                v.sort();
                (file_name(&s.first), v)
            })
            .collect();
        assert_eq!(by_first["a.part01.rar"], ["a.part01.rar", "a.part02.rar"]);
        assert_eq!(by_first["b.rar"], ["b.r00", "b.r01", "b.rar"]);
        assert_eq!(by_first["c.7z.001"], ["c.7z.001", "c.7z.002"]);
        assert_eq!(by_first["d.zip"], ["d.zip"]);
        assert_eq!(sets.len(), 4);
    }

    #[test]
    fn deobfuscates_hash_names_but_keeps_real_names() {
        let dir = temp_dir("deobfuscate");
        std::fs::write(dir.join("a9f3c7e1b2d4e5f6a7b8c9d0.mkv"), random_data(1000, 42)).unwrap();
        deobfuscate(&dir, "Great Movie 2026");
        assert_eq!(entries_in(&dir).iter().map(|p| file_name(p)).collect::<Vec<_>>(), ["Great Movie 2026.mkv"]);

        let other = temp_dir("deobfuscate_keep");
        std::fs::write(other.join("Ubuntu_22_04_desktop_amd64.iso"), random_data(1000, 42)).unwrap();
        deobfuscate(&other, "Something Else");
        assert_eq!(entries_in(&other).iter().map(|p| file_name(p)).collect::<Vec<_>>(), ["Ubuntu_22_04_desktop_amd64.iso"]);
    }

    #[test]
    fn deobfuscating_a_name_without_extension_takes_it_from_the_content() {
        let dir = temp_dir("deobfuscate_sniff");
        let mut pdf = b"%PDF-1.7\n".to_vec();
        pdf.extend(random_data(1000, 7));
        std::fs::write(dir.join("32dd35faf13770b223934f2813b887bdc3"), pdf).unwrap();
        deobfuscate(&dir, "ct Magazin - 2026-10-30");
        assert_eq!(entries_in(&dir).iter().map(|p| file_name(p)).collect::<Vec<_>>(), ["ct Magazin - 2026-10-30.pdf"]);
    }

    #[test]
    fn cleanup_never_deletes_the_main_file() {
        let dir = temp_dir("cleanup_main");
        std::fs::write(dir.join("Free Samples 2026.mkv"), random_data(5000, 1)).unwrap();
        std::fs::write(dir.join("free.samples.sample.mkv"), random_data(500, 2)).unwrap();
        std::fs::write(dir.join("info.nfo"), b"x").unwrap();
        std::fs::write(dir.join("a.par2"), random_data(9000, 3)).unwrap();
        cleanup(&dir, &CleanupExpression::defaults(), true);
        assert_eq!(entries_in(&dir).iter().map(|p| file_name(p)).collect::<Vec<_>>(), ["Free Samples 2026.mkv"]);
    }

    #[test]
    fn a_folder_already_in_the_completed_folder_stays_put() {
        let root = temp_dir("move_in_place");
        let dir = root.join("Great Movie");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.mkv"), b"x").unwrap();
        std::fs::write(dir.join("b.nfo"), b"x").unwrap();
        assert_eq!(move_to_completed(&dir, &root, "Great Movie", false).unwrap(), dir);
        assert!(dir.join("a.mkv").exists());
        assert!(!root.join("Great Movie (2)").exists());
    }

    #[test]
    fn joins_split_files() {
        let dir = temp_dir("join");
        let data = random_data(10_000, 42);
        for i in 0..3 {
            std::fs::write(dir.join(format!("movie.mkv.{:03}", i + 1)), &data[i * 4000..((i + 1) * 4000).min(10_000)]).unwrap();
        }
        join_split_files(&dir).unwrap();
        assert_eq!(std::fs::read(dir.join("movie.mkv")).unwrap(), data);
        assert!(!dir.join("movie.mkv.001").exists());
    }

    #[test]
    fn refuses_to_join_split_files_with_gaps() {
        let dir = temp_dir("join_gaps");
        for n in [1, 2, 4] {
            std::fs::write(dir.join(format!("movie.mkv.{n:03}")), random_data(100, 42)).unwrap();
        }
        join_split_files(&dir).unwrap();
        let names: Vec<String> = entries_in(&dir).iter().map(|p| file_name(p)).collect();
        assert_eq!(names, ["movie.mkv.001", "movie.mkv.002", "movie.mkv.004"]);
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_last_line_of_output() {
        // par2 prints "You need N more recovery blocks" last and exits at once; that tail must never be lost.
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("chatty");
        let script = dir.join("chatty");
        std::fs::write(
            &script,
            "#!/bin/sh\ni=0\nwhile [ $i -lt 300 ]; do echo \"Verifying $i%\"; i=$((i+1)); done\necho 'You need 7 more recovery blocks'\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            for _ in 0..100 {
                let result = run_process(&script, &[], &dir, false, Some(Arc::new(|_: &str| {}))).await.unwrap();
                assert_eq!(result.status, 1);
                assert_eq!(needed_blocks(&result.output), Some(7));
            }
        });
    }
}
