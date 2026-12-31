//! Persistent client identities.
//!
//! Identities are stored as JSON in `<dir>/identities.json`:
//! `{"active": name, "identities": {name: {key, counter, max_counter}}}`.
//! The file is written atomically (temp file + rename) with mode 0600, the
//! directory is created with mode 0700 if needed. Key material is never
//! logged.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tsclientlib::Identity;

const FILE_NAME: &str = "identities.json";
const TMP_NAME: &str = "identities.json.tmp";

#[derive(Serialize, Deserialize)]
struct StoreFile {
    active: String,
    identities: BTreeMap<String, Identity>,
}

pub(crate) struct IdentityStore {
    dir: PathBuf,
    active: String,
    identities: BTreeMap<String, Identity>,
}

impl IdentityStore {
    /// Default storage directory: `$XDG_CONFIG_HOME/tomospeak`, falling back
    /// to `$HOME/.config/tomospeak`.
    pub(crate) fn default_dir() -> PathBuf {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("tomospeak");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(".config").join("tomospeak");
            }
        }
        PathBuf::from(".tomospeak")
    }

    /// Load the store from `dir`. Missing or corrupt files are replaced by a
    /// fresh store with one identity named `default`, which is persisted.
    pub(crate) fn load(dir: PathBuf) -> Self {
        let path = dir.join(FILE_NAME);
        match fs::read_to_string(&path) {
            Ok(content) => match serde_json::from_str::<StoreFile>(&content) {
                Ok(file) if !file.identities.is_empty() => {
                    let mut store = Self {
                        dir,
                        active: file.active,
                        identities: file.identities,
                    };
                    if !store.identities.contains_key(&store.active) {
                        store.active = store.identities.keys().next().cloned().unwrap_or_default();
                        store.save_best_effort();
                    }
                    store
                }
                Ok(_) => {
                    tracing::warn!(
                        "Identity file {} has no identities, recreating a fresh store",
                        path.display()
                    );
                    Self::fresh(dir)
                }
                Err(e) => {
                    // Only log the location, not the content: it contains key material.
                    tracing::warn!(
                        "Failed to parse identity file {} (line {}, column {}): recreating a fresh store",
                        path.display(),
                        e.line(),
                        e.column()
                    );
                    Self::fresh(dir)
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::fresh(dir),
            Err(e) => {
                tracing::warn!(
                    "Failed to read identity file {}: {e}; using a fresh store",
                    path.display()
                );
                Self::fresh(dir)
            }
        }
    }

    fn fresh(dir: PathBuf) -> Self {
        let mut identities = BTreeMap::new();
        identities.insert("default".to_owned(), Identity::create());
        let store = Self {
            dir,
            active: "default".to_owned(),
            identities,
        };
        store.save_best_effort();
        store
    }

    fn save_best_effort(&self) {
        if let Err(e) = self.save() {
            tracing::warn!("Failed to persist identities: {e}");
        }
    }

    /// Atomic write: temp file (mode 0600 on Unix) + rename.
    pub(crate) fn save(&self) -> Result<(), String> {
        #[cfg(unix)]
        let dir_res = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir);
        #[cfg(not(unix))]
        let dir_res = fs::DirBuilder::new().recursive(true).create(&self.dir);
        dir_res
            .map_err(|e| format!("failed to create identity dir {}: {e}", self.dir.display()))?;
        let file = StoreFile {
            active: self.active.clone(),
            identities: self.identities.clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|e| format!("failed to serialize identities: {e}"))?;
        let tmp = self.dir.join(TMP_NAME);
        #[cfg(unix)]
        let mut f = {
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| format!("failed to open {}: {e}", tmp.display()))?
        };
        #[cfg(not(unix))]
        let mut f = {
            // Windows has no mode bits: the store lives under the user's
            // profile directory whose ACLs are already user-private.
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)
                .map_err(|e| format!("failed to open {}: {e}", tmp.display()))?
        };
        // `mode` only applies when the file is newly created; enforce it for
        // a stale temp file too (Unix only).
        #[cfg(unix)]
        f.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("failed to set permissions on {}: {e}", tmp.display()))?;
        f.write_all(json.as_bytes())
            .and_then(|()| f.write_all(b"\n"))
            .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
        drop(f);
        let dest = self.dir.join(FILE_NAME);
        fs::rename(&tmp, &dest).map_err(|e| {
            format!(
                "failed to rename {} to {}: {e}",
                tmp.display(),
                dest.display()
            )
        })?;
        Ok(())
    }

    pub(crate) fn names(&self) -> String {
        self.identities
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(crate) fn active_name(&self) -> &str {
        &self.active
    }

    pub(crate) fn uid(&self, name: &str) -> Option<String> {
        self.identities
            .get(name)
            .map(|id| id.key().to_pub().get_uid())
    }

    pub(crate) fn active_identity(&self) -> Option<Identity> {
        self.identities.get(&self.active).cloned()
    }

    /// Persist a counter/level update for the active identity (called when a
    /// connection ends).
    pub(crate) fn update_active_identity(&mut self, identity: Identity) -> Result<(), String> {
        let active = self.active.clone();
        self.identities.insert(active, identity);
        self.save()
    }

    pub(crate) fn create(&mut self, name: &str) -> Result<(), String> {
        if name.is_empty() {
            return Err("identity name must not be empty".to_owned());
        }
        if name.contains('\n') || name.contains('\0') {
            return Err("identity name must not contain newlines or NUL bytes".to_owned());
        }
        if self.identities.contains_key(name) {
            return Err(format!("identity \"{name}\" already exists"));
        }
        self.identities.insert(name.to_owned(), Identity::create());
        self.active = name.to_owned();
        self.save()
    }

    pub(crate) fn delete(&mut self, name: &str) -> Result<(), String> {
        if !self.identities.contains_key(name) {
            return Err(format!("unknown identity \"{name}\""));
        }
        if self.identities.len() <= 1 {
            return Err("cannot delete the last remaining identity".to_owned());
        }
        self.identities.remove(name);
        if self.active == name {
            self.active = self.identities.keys().next().cloned().unwrap_or_default();
        }
        self.save()
    }

    pub(crate) fn select(&mut self, name: &str) -> Result<(), String> {
        if !self.identities.contains_key(name) {
            return Err(format!("unknown identity \"{name}\""));
        }
        self.active = name.to_owned();
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "tomospeak-identity-test-{}-{}-{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn fresh_store_has_default_and_secure_permissions() {
        let dir = temp_dir("fresh");
        let store = IdentityStore::load(dir.clone());
        assert_eq!(store.active_name(), "default");
        assert_eq!(store.names(), "default");
        assert!(!store.uid("default").unwrap().is_empty());
        let file = dir.join(FILE_NAME);
        let meta = fs::metadata(&file).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let dir_meta = fs::metadata(&dir).unwrap();
        assert_eq!(dir_meta.permissions().mode() & 0o777, 0o700);
        cleanup(&dir);
    }

    #[test]
    #[cfg(not(unix))]
    fn fresh_store_has_default_and_secure_permissions() {
        let dir = temp_dir("fresh");
        let store = IdentityStore::load(dir.clone());
        assert_eq!(store.active_name(), "default");
        assert_eq!(store.names(), "default");
        assert!(!store.uid("default").unwrap().is_empty());
        assert!(dir.join(FILE_NAME).is_file());
        cleanup(&dir);
    }

    #[test]
    fn create_select_delete_roundtrip_and_persist() {
        let dir = temp_dir("roundtrip");
        let mut store = IdentityStore::load(dir.clone());
        let default_uid = store.uid("default").unwrap();

        assert!(store.create("").is_err());
        assert!(store.create("alice").is_ok());
        assert_eq!(store.names(), "alice\ndefault");
        assert_eq!(store.active_name(), "alice");
        let alice_uid = store.uid("alice").unwrap();
        assert_ne!(alice_uid, default_uid);
        assert!(store.create("alice").is_err());

        assert!(store.select("nobody").is_err());
        assert!(store.select("default").is_ok());
        assert_eq!(store.active_name(), "default");

        // Reload: names, active identity and uids survive.
        let reloaded = IdentityStore::load(dir.clone());
        assert_eq!(reloaded.names(), "alice\ndefault");
        assert_eq!(reloaded.active_name(), "default");
        assert_eq!(
            reloaded.uid("default").as_deref(),
            Some(default_uid.as_str())
        );
        assert_eq!(reloaded.uid("alice").as_deref(), Some(alice_uid.as_str()));
        assert_eq!(reloaded.uid("nobody"), None);

        // Deleting the active identity picks another one.
        let mut store = reloaded;
        assert!(store.select("alice").is_ok());
        assert!(store.delete("default").is_ok());
        assert_eq!(store.names(), "alice");
        assert_eq!(store.active_name(), "alice");
        assert!(store.delete("alice").is_err());
        assert!(store.delete("nobody").is_err());
        cleanup(&dir);
    }

    #[test]
    fn counter_is_persisted() {
        let dir = temp_dir("counter");
        let mut store = IdentityStore::load(dir.clone());
        let mut identity = store.active_identity().unwrap();
        identity.set_counter(1234);
        store.update_active_identity(identity).unwrap();
        let reloaded = IdentityStore::load(dir.clone());
        assert_eq!(reloaded.active_identity().unwrap().counter(), 1234);
        // Uid is stable across persistence.
        assert_eq!(reloaded.uid("default"), store.uid("default"));
        cleanup(&dir);
    }

    #[test]
    fn corrupt_file_is_replaced() {
        let dir = temp_dir("corrupt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_NAME), b"{not json at all").unwrap();
        let store = IdentityStore::load(dir.clone());
        assert_eq!(store.active_name(), "default");
        assert_eq!(store.names(), "default");
        // A valid store was written back.
        let reloaded = IdentityStore::load(dir.clone());
        assert_eq!(reloaded.uid("default"), store.uid("default"));
        cleanup(&dir);
    }

    #[test]
    fn empty_or_bad_active_in_file_is_repaired() {
        let dir = temp_dir("empty");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_NAME), br#"{"active":"x","identities":{}}"#).unwrap();
        let store = IdentityStore::load(dir.clone());
        assert_eq!(store.active_name(), "default");
        assert_eq!(store.names(), "default");
        cleanup(&dir);
    }
}
