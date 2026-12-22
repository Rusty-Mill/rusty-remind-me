//! Which store a database opens (R4, card #1756; D1007).
//!
//! `REMIND_ME_STORE` picks `sqlite` (the default) or `engine` (the store
//! being retired; slice 1 of card #1756 phase H flipped the default). The setting feeds which files a node opens, so it is an
//! identity: set but blank, or any other value, is refused with the value
//! named, never read as the default (that would open an empty store beside
//! the real one).

use super::{engine_dir, Result, StoreError};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The setting that picks the store.
pub const ENV: &str = "REMIND_ME_STORE";

/// A node's store backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoreKind {
    /// The multimodal engine directory, `memory.engine`.
    Engine,
    /// One SQLite file in a directory, `memory.sqlite`.
    #[default]
    Sqlite,
}

impl StoreKind {
    /// The setting's spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Sqlite => "sqlite",
        }
    }

    /// The kind [`ENV`] names, `None` when it is unset: an unset node picks
    /// by what is on disk ([`Database::open`](crate::db::Database::open)),
    /// a set one is taken at its word.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] naming the value when it is blank, not
    /// Unicode or not a store.
    pub fn from_env() -> Result<Option<Self>> {
        match std::env::var_os(ENV) {
            None => Ok(None),
            Some(raw) => Self::parse(&raw).map(Some),
        }
    }

    fn parse(raw: &OsString) -> Result<Self> {
        match raw.to_str() {
            Some("engine") => Ok(Self::Engine),
            Some("sqlite") => Ok(Self::Sqlite),
            _ => Err(StoreError::Invalid(format!(
                "{ENV} must be `engine` or `sqlite`, not {raw:?}; unset it for `engine`"
            ))),
        }
    }

    /// Where this kind keeps the store of the database at `path`:
    /// `memory.db` has `memory.engine` or `memory.sqlite`.
    pub fn dir(self, path: &Path) -> PathBuf {
        match self {
            Self::Engine => engine_dir(path),
            Self::Sqlite => sqlite_dir(path),
        }
    }
}

/// The directory of the SQLite store of the database at `path`.
pub fn sqlite_dir(path: &Path) -> PathBuf {
    path.with_extension("sqlite")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(raw: &str) -> Result<StoreKind> {
        StoreKind::parse(&OsString::from(raw))
    }

    #[test]
    fn the_two_stores_parse_and_round_trip() {
        for kind in [StoreKind::Engine, StoreKind::Sqlite] {
            assert_eq!(parsed(kind.as_str()).unwrap(), kind);
        }
    }

    #[test]
    fn blank_wrong_case_and_unknown_values_are_refused_naming_the_value() {
        for raw in ["", " ", "SQLite", "engine ", "hive"] {
            let err = parsed(raw).unwrap_err().to_string();
            assert!(
                err.contains(ENV) && err.contains(&format!("{raw:?}")),
                "{err}"
            );
        }
    }

    #[test]
    fn the_default_is_sqlite() {
        assert_eq!(StoreKind::default(), StoreKind::Sqlite);
    }

    #[test]
    fn each_kind_names_its_own_directory_beside_the_database_file() {
        let db = Path::new("/n/memory.db");
        assert_eq!(StoreKind::Engine.dir(db), Path::new("/n/memory.engine"));
        assert_eq!(StoreKind::Sqlite.dir(db), Path::new("/n/memory.sqlite"));
    }

    fn node_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "remind_me_default_{tag}_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// With no setting, a node that has nothing yet starts on a fresh SQLite
    /// store, and the next start reopens it.
    #[test]
    fn an_unset_fresh_node_creates_sqlite_and_reopens_it() {
        let dir = node_dir("fresh");
        let path = dir.join("memory.db");
        let db = crate::db::Database::open_default(&path).unwrap();
        assert_eq!(db.store().path(), Some(path.as_path()));
        drop(db);
        assert!(sqlite_dir(&path).join(crate::db::sqlite::FILE).is_file());
        assert!(!engine_dir(&path).exists());
        crate::db::Database::open_default(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// With no setting, a node that still has an engine store or an old
    /// SQLite file is refused with the remedy, and nothing is created beside
    /// it: an empty SQLite store must never pass for the node's data.
    #[test]
    fn an_unset_node_with_an_engine_or_old_file_is_refused_and_left_alone() {
        let dir = node_dir("legacy");
        let path = dir.join("memory.db");
        std::fs::create_dir_all(engine_dir(&path)).unwrap();
        let err = crate::db::Database::open_default(&path).err().unwrap();
        let text = err.to_string();
        assert!(
            text.contains("retired") && text.contains("store copy"),
            "{text}"
        );
        assert!(!sqlite_dir(&path).exists(), "nothing created");
        std::fs::remove_dir_all(engine_dir(&path)).unwrap();

        std::fs::write(&path, b"an old sqlite file").unwrap();
        assert!(crate::db::Database::open_default(&path).is_err());
        assert!(!sqlite_dir(&path).exists(), "nothing created");
        assert_eq!(std::fs::read(&path).unwrap(), b"an old sqlite file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A half-present store or an unreadable probe is not a new node: nothing
    /// is created beside it.
    #[test]
    fn an_unset_node_with_an_ambiguous_path_is_refused_and_left_alone() {
        let dir = node_dir("ambiguous");
        let path = dir.join("memory.db");
        std::fs::create_dir_all(sqlite_dir(&path)).unwrap();
        assert!(crate::db::Database::open_default(&path).is_err());
        assert_eq!(std::fs::read_dir(sqlite_dir(&path)).unwrap().count(), 0);
        std::fs::remove_dir_all(sqlite_dir(&path)).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("gone"), engine_dir(&path)).unwrap();
            assert!(crate::db::Database::open_default(&path).is_err());
            assert!(!sqlite_dir(&path).exists(), "nothing created");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// With no setting, a node that has both a SQLite store and an old engine
    /// directory opens the SQLite store, as the migrated hive node does.
    #[test]
    fn an_unset_node_with_a_sqlite_store_opens_it_beside_a_leftover_engine() {
        let dir = node_dir("both");
        let path = dir.join("memory.db");
        crate::db::Database::create_sqlite(&path).unwrap();
        std::fs::create_dir_all(engine_dir(&path)).unwrap();
        crate::db::Database::open_default(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A missing expected store fails and creates nothing, not even its
    /// directory; an explicit create makes it; creating over it is refused;
    /// and opening then works and reopens. Calls the private opener, not
    /// the setting, so no test writes the process environment.
    #[test]
    fn opening_never_creates_but_an_explicit_create_does() {
        let dir = std::env::temp_dir().join(format!("remind_me_store_kind_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memory.db");

        let missing = crate::db::Database::open_sqlite(&path).err().unwrap();
        assert!(missing.to_string().contains("never creates"), "{missing}");
        assert!(!sqlite_dir(&path).exists());
        assert!(!engine_dir(&path).exists());

        let created = crate::db::Database::create_sqlite(&path).unwrap();
        assert_eq!(created.store().path(), Some(path.as_path()));
        // Status names the directory that was opened, not the one the
        // environment would have picked.
        let status = crate::status::server_status(&created.store()).unwrap();
        let reported = status.database_path.unwrap();
        assert_eq!(reported, sqlite_dir(&path).display().to_string());
        assert!(status.database_exists);
        drop(created);
        assert!(crate::db::Database::create_sqlite(&path).is_err());

        // A destination that already holds something is refused and left
        // byte for byte as it was.
        let held = sqlite_dir(&path).join("remind_me.sqlite3");
        std::fs::write(&held, b"not an empty store").unwrap();
        let refused = crate::db::Database::create_sqlite(&path).err().unwrap();
        assert!(refused.to_string().contains("already exists"), "{refused}");
        assert_eq!(std::fs::read(&held).unwrap(), b"not an empty store");
        std::fs::remove_dir_all(sqlite_dir(&path)).unwrap();
        crate::db::Database::create_sqlite(&path).unwrap();

        crate::db::Database::open_sqlite(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
