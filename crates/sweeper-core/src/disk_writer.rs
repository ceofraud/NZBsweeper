//! Writes decoded parts at their yEnc offsets. Parts arrive out of order from many connections,
//! so each `.partial` file stays open until the engine finalizes it. The lock only guards the table of
//! open files: the positioned writes themselves run in parallel.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;

use crate::util::unique_path;

#[derive(Default)]
pub struct DiskWriter {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    handles: HashMap<PathBuf, Arc<File>>,
    /// Folders of removed jobs: articles still in flight for them are dropped instead of written.
    discarded: HashSet<PathBuf>,
}

impl DiskWriter {
    pub fn write(&self, data: &[u8], offset: i64, path: &Path) -> io::Result<()> {
        let file = {
            let mut inner = self.inner.lock();
            if inner.discarded.iter().any(|dir| path.starts_with(dir)) {
                return Ok(());
            }
            match inner.handles.get(path) {
                Some(file) => file.clone(),
                None => {
                    // The job's folder is created when it is added; never recreate it here, so a folder the
                    // user deleted (or a cancelled job's) fails the write instead of silently coming back.
                    let file = Arc::new(std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?);
                    inner.handles.insert(path.to_path_buf(), file.clone());
                    file
                }
            }
        };
        // Positioned writes to one file from several threads are fine; `close` and `discard` wait for
        // writes still running on a file they take out of the table.
        write_all_at(&file, data, offset.max(0) as u64)
    }

    /// Closes the partial file and renames it to its final name, avoiding clobbering an existing file.
    pub fn finalize(&self, partial: &Path, target: &Path) -> io::Result<PathBuf> {
        self.close(partial);
        if !partial.exists() {
            return Ok(target.to_path_buf());
        }
        let target = unique_path(target);
        std::fs::rename(partial, &target)?;
        Ok(target)
    }

    pub fn close(&self, path: &Path) {
        let closed = self.inner.lock().handles.remove(path);
        wait_until_closed(closed);
    }

    pub fn close_all_under(&self, directory: &Path) {
        let closed = self.inner.lock().take_under(directory);
        wait_until_closed(closed);
    }

    /// Closes everything under `directory` and ignores later writes there (the job was removed).
    pub fn discard(&self, directory: &Path) {
        let closed = {
            let mut inner = self.inner.lock();
            inner.discarded.insert(directory.to_path_buf());
            inner.take_under(directory)
        };
        wait_until_closed(closed);
    }
}

impl Inner {
    fn take_under(&mut self, directory: &Path) -> Vec<Arc<File>> {
        let paths: Vec<PathBuf> = self.handles.keys().filter(|p| p.starts_with(directory)).cloned().collect();
        paths.iter().filter_map(|p| self.handles.remove(p)).collect()
    }
}

/// Blocks until writes that were running on these files finished, so they are really closed when this
/// returns: Windows can neither rename nor delete a file that is still open.
fn wait_until_closed(files: impl IntoIterator<Item = Arc<File>>) {
    for file in files {
        while Arc::strong_count(&file) > 1 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(unix)]
fn write_all_at(file: &File, data: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(data, offset)
}

#[cfg(windows)]
fn write_all_at(file: &File, mut data: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !data.is_empty() {
        let n = file.seek_write(data, offset)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "failed to write whole buffer"));
        }
        data = &data[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_writes_never_recreate_a_deleted_folder() {
        let dir = sweeper_testkit::temp_dir("late_writes").join("job");
        std::fs::create_dir_all(&dir).unwrap();
        let writer = DiskWriter::default();
        let file = dir.join("a.partial");
        writer.write(&[1, 2, 3], 0, &file).unwrap();
        writer.discard(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        // An article that was still in flight arrives after the cancel.
        let _ = writer.write(&[4], 3, &file);
        assert!(!dir.exists());
    }

    #[test]
    fn parallel_writes_to_one_file_all_land() {
        let dir = sweeper_testkit::temp_dir("parallel_writes");
        let writer = Arc::new(DiskWriter::default());
        let partial = dir.join("f.partial");
        let threads: Vec<_> = (0..8u8)
            .map(|t| {
                let (writer, partial) = (writer.clone(), partial.clone());
                std::thread::spawn(move || {
                    for i in 0..64u8 {
                        let part = t as i64 * 64 + i as i64;
                        writer.write(&[(part % 251) as u8; 1024], part * 1024, &partial).unwrap();
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let target = writer.finalize(&partial, &dir.join("f.bin")).unwrap();
        let data = std::fs::read(target).unwrap();
        assert_eq!(data.len(), 512 * 1024);
        assert!(data.chunks(1024).enumerate().all(|(i, c)| c.iter().all(|&b| b == (i % 251) as u8)));
    }

    #[test]
    fn writes_land_at_their_offsets() {
        let dir = sweeper_testkit::temp_dir("offsets");
        let writer = DiskWriter::default();
        let partial = dir.join("f.partial");
        writer.write(b"world", 6, &partial).unwrap();
        writer.write(b"hello ", 0, &partial).unwrap();
        let target = writer.finalize(&partial, &dir.join("f.txt")).unwrap();
        assert_eq!(std::fs::read_to_string(target).unwrap(), "hello world");
    }
}
