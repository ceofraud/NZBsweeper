//! File system helpers shared by the engine and post-processing.

use std::io;
use std::path::{Path, PathBuf};

/// `name.ext`, `name (2).ext`, `name (3).ext`, … — the first one that does not exist yet.
pub fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|s| s.to_string_lossy().into_owned());
    for n in 2.. {
        let name = match &ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

/// Writes through a temporary file and renames it into place.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// Renames, or copies and deletes when source and target are on different volumes.
pub fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices || cfg!(windows) && e.raw_os_error() == Some(17) => {
            copy_recursively(from, to)?;
            if from.is_dir() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) }
        }
        Err(e) => Err(e),
    }
}

fn copy_recursively(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_recursively(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The extension without the dot, or "".
pub fn extension(path: &Path) -> String {
    path.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn is_hidden(path: &Path) -> bool {
    file_name(path).starts_with('.')
}

/// Regular files directly in `dir`, hidden ones excluded, sorted by name.
pub fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| !is_hidden(p) && p.is_file())
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// Everything directly in `dir` (files and folders), hidden ones excluded, sorted by name.
pub fn entries_in(dir: &Path) -> Vec<PathBuf> {
    let mut items: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| !is_hidden(p)).collect())
        .unwrap_or_default();
    items.sort();
    items
}

/// Every regular file below `dir`, hidden ones included.
pub fn all_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(dir, &mut out, true);
    out
}

/// Every folder below `dir` (not `dir` itself).
pub fn all_directories(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(dir, &mut out, false);
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, files: bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if !files {
                out.push(path.clone());
            }
            walk(&path, out, files);
        } else if kind.is_file() && files {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_paths_count_up() {
        let dir = sweeper_testkit::temp_dir("unique_paths");
        let a = dir.join("a.txt");
        assert_eq!(unique_path(&a), a);
        std::fs::write(&a, "x").unwrap();
        assert_eq!(unique_path(&a), dir.join("a (2).txt"));
        std::fs::write(dir.join("a (2).txt"), "x").unwrap();
        assert_eq!(unique_path(&a), dir.join("a (3).txt"));
        std::fs::create_dir(dir.join("folder")).unwrap();
        assert_eq!(unique_path(&dir.join("folder")), dir.join("folder (2)"));
    }
}
