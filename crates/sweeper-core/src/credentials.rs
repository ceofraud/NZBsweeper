//! Server passwords, keyed by server id, in `credentials.json` in the support directory (owner-only
//! permissions on Unix; on Windows those of the user's profile folder). On every platform: no
//! Keychain, Credential Manager or Secret Service.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use uuid::Uuid;

pub struct CredentialStore {
    kind: Kind,
}

enum Kind {
    File { path: PathBuf, cache: Mutex<Option<HashMap<String, String>>> },
    Memory(Mutex<HashMap<String, String>>),
}

impl CredentialStore {
    /// `credentials.json` in `support_dir`; `NZBSWEEPER_CREDENTIALS=memory` keeps passwords in
    /// memory only (tests).
    pub fn new(support_dir: &Path) -> CredentialStore {
        Self::chosen(&std::env::var("NZBSWEEPER_CREDENTIALS").unwrap_or_default(), support_dir)
    }

    fn chosen(forced: &str, support_dir: &Path) -> CredentialStore {
        let kind = match forced {
            "memory" => Kind::Memory(Mutex::new(HashMap::new())),
            _ => Self::file_kind(support_dir),
        };
        CredentialStore { kind }
    }

    #[cfg(test)]
    pub fn in_memory() -> CredentialStore {
        CredentialStore { kind: Kind::Memory(Mutex::new(HashMap::new())) }
    }

    fn file_kind(support_dir: &Path) -> Kind {
        Kind::File { path: support_dir.join("credentials.json"), cache: Mutex::new(None) }
    }

    pub fn describe(&self) -> &'static str {
        match self.kind {
            Kind::File { .. } => "credentials file",
            Kind::Memory(_) => "memory",
        }
    }

    fn account(server: Uuid) -> String {
        // Upper case, as Swift's `uuidString` wrote it.
        server.hyphenated().encode_upper(&mut Uuid::encode_buffer()).to_string()
    }

    pub fn password(&self, server: Uuid) -> String {
        let account = Self::account(server);
        match &self.kind {
            Kind::File { path, cache } => {
                let mut cache = cache.lock();
                Self::loaded(path, &mut cache).ok().and_then(|map| map.get(&account).cloned()).unwrap_or_default()
            }
            Kind::Memory(map) => map.lock().get(&account).cloned().unwrap_or_default(),
        }
    }

    /// Stores (or, for an empty password, removes) a server's password.
    pub fn set_password(&self, server: Uuid, password: &str) -> Result<(), String> {
        let account = Self::account(server);
        match &self.kind {
            Kind::File { path, cache } => {
                // The lock is held through the write, so two saves cannot write their maps out of
                // order (losing one password) or share the temporary file. The cached map changes only
                // once the file has: a failed write must not look saved until the next start.
                let mut cache = cache.lock();
                let mut map = Self::loaded(path, &mut cache).map_err(|e| format!("could not read {}: {e}", path.display()))?.clone();
                if password.is_empty() {
                    map.remove(&account);
                } else {
                    map.insert(account, password.to_string());
                }
                let data = serde_json::to_vec_pretty(&map).map_err(|e| e.to_string())?;
                write_private(path, &data).map_err(|e| format!("could not write {}: {e}", path.display()))?;
                *cache = Some(map);
                Ok(())
            }
            Kind::Memory(map) => {
                let mut map = map.lock();
                if password.is_empty() {
                    map.remove(&account);
                } else {
                    map.insert(account, password.to_string());
                }
                Ok(())
            }
        }
    }

    /// The passwords in the file, read once. A missing file holds none; a file that cannot be read
    /// right now (locked, no permission) is an error and is read again next time, since treating it
    /// as empty would make the next save drop every other password.
    fn loaded<'a>(path: &Path, cache: &'a mut Option<HashMap<String, String>>) -> std::io::Result<&'a HashMap<String, String>> {
        if cache.is_none() {
            let map = match std::fs::read(path) {
                Ok(data) => match serde_json::from_slice(&data) {
                    Ok(map) => map,
                    Err(_) => {
                        // Saving the next password would otherwise replace every other one with
                        // nothing: keep the unparsable file for recovery, and while it cannot be moved
                        // aside, save nothing over it.
                        let mut aside = path.as_os_str().to_owned();
                        aside.push(".corrupt");
                        std::fs::rename(path, crate::util::unique_path(Path::new(&aside)))?;
                        HashMap::new()
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
                Err(e) => return Err(e),
            };
            *cache = Some(map);
        }
        Ok(cache.as_ref().expect("filled above"))
    }
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Through a new file renamed into place: a crash mid-write cannot lose the passwords, and the
    // file always gets owner-only permissions, even where an older one was readable by others.
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&tmp).and_then(|mut file| {
        use std::io::Write;
        file.write_all(data)?;
        file.sync_all()
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_store_round_trips() {
        let dir = sweeper_testkit::temp_dir("credentials");
        let store = CredentialStore { kind: CredentialStore::file_kind(&dir) };
        let id = Uuid::new_v4();
        assert_eq!(store.password(id), "");
        store.set_password(id, "secret").unwrap();
        let reopened = CredentialStore { kind: CredentialStore::file_kind(&dir) };
        assert_eq!(reopened.password(id), "secret");
        reopened.set_password(id, "").unwrap();
        assert_eq!(reopened.password(id), "");
    }

    #[test]
    fn passwords_go_to_the_file_not_a_system_store() {
        let dir = sweeper_testkit::temp_dir("credentials_default");
        let store = CredentialStore::chosen("", &dir);
        assert_eq!(store.describe(), "credentials file");
        store.set_password(Uuid::new_v4(), "secret").unwrap();
        assert!(dir.join("credentials.json").exists());
    }

    #[test]
    fn a_failed_write_does_not_look_saved() {
        let dir = sweeper_testkit::temp_dir("credentials_failed_write");
        let store = CredentialStore { kind: CredentialStore::file_kind(&dir) };
        let id = Uuid::new_v4();
        store.set_password(id, "old").unwrap();
        // A directory where the temporary file goes makes the write fail.
        std::fs::create_dir(dir.join("credentials.json.tmp")).unwrap();
        std::fs::write(dir.join("credentials.json.tmp").join("x"), b"").unwrap();
        assert!(store.set_password(id, "new").is_err());
        assert_eq!(store.password(id), "old");
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_is_not_taken_for_an_empty_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = sweeper_testkit::temp_dir("credentials_unreadable");
        let path = dir.join("credentials.json");
        let (kept, id) = (Uuid::new_v4(), Uuid::new_v4());
        CredentialStore { kind: CredentialStore::file_kind(&dir) }.set_password(kept, "keep me").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_ok() {
            return; // Running as root: every file is readable.
        }
        let store = CredentialStore { kind: CredentialStore::file_kind(&dir) };
        assert_eq!(store.password(kept), "");
        assert!(store.set_password(id, "new").is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(store.password(kept), "keep me");
    }

    #[test]
    fn concurrent_saves_keep_every_password() {
        let dir = sweeper_testkit::temp_dir("credentials_concurrent");
        let store = std::sync::Arc::new(CredentialStore { kind: CredentialStore::file_kind(&dir) });
        let ids: Vec<Uuid> = (0..16).map(|_| Uuid::new_v4()).collect();
        let threads: Vec<_> = ids
            .iter()
            .map(|&id| {
                let store = store.clone();
                std::thread::spawn(move || store.set_password(id, "pw").unwrap())
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let reopened = CredentialStore { kind: CredentialStore::file_kind(&dir) };
        assert!(ids.iter().all(|&id| reopened.password(id) == "pw"));
    }

    #[test]
    fn an_unreadable_file_is_kept_aside_not_overwritten() {
        let dir = sweeper_testkit::temp_dir("credentials_corrupt");
        std::fs::write(dir.join("credentials.json"), b"{ not json").unwrap();
        let store = CredentialStore { kind: CredentialStore::file_kind(&dir) };
        store.set_password(Uuid::new_v4(), "new").unwrap();
        assert_eq!(std::fs::read(dir.join("credentials.json.corrupt")).unwrap(), b"{ not json");
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private_even_when_an_older_one_was_not() {
        use std::os::unix::fs::PermissionsExt;
        let dir = sweeper_testkit::temp_dir("credentials_private");
        let path = dir.join("credentials.json");
        std::fs::write(&path, b"{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let store = CredentialStore { kind: CredentialStore::file_kind(&dir) };
        store.set_password(Uuid::new_v4(), "secret").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    }
}
