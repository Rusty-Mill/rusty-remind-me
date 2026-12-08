//! Which store a database opens (R4, card #1756; D1007).
//!
//! `REMIND_ME_STORE` picks `engine` (the default, today's behaviour) or
//! `sqlite`. The setting feeds which files a node opens, so it is an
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
    #[default]
    Engine,
    /// One SQLite file in a directory, `memory.sqlite`.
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

    /// The kind [`ENV`] names: [`StoreKind::Engine`] when unset.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] naming the value when it is blank, not
    /// Unicode or not a store.
    pub fn from_env() -> Result<Self> {
        match std::env::var_os(ENV) {
            None => Ok(Self::default()),
            Some(raw) => Self::parse(&raw),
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
    fn the_default_is_the_engine() {
        assert_eq!(StoreKind::default(), StoreKind::Engine);
    }

    #[test]
    fn each_kind_names_its_own_directory_beside_the_database_file() {
        let db = Path::new("/n/memory.db");
        assert_eq!(StoreKind::Engine.dir(db), Path::new("/n/memory.engine"));
        assert_eq!(StoreKind::Sqlite.dir(db), Path::new("/n/memory.sqlite"));
    }

    /// Opening the SQLite store makes `memory.sqlite/` and nothing else
    /// (no engine directory, no copy of one), and it reopens. Calls the
    /// private opener, not the setting, so no test writes the process
    /// environment.
    #[test]
    fn the_sqlite_store_opens_beside_the_file_and_reopens() {
        let dir = std::env::temp_dir().join(format!("remind_me_store_kind_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memory.db");

        let db = crate::db::Database::open_sqlite(&path).unwrap();
        assert_eq!(db.store().path(), Some(path.as_path()));
        drop(db);

        assert!(sqlite_dir(&path).is_dir());
        assert!(!engine_dir(&path).exists());
        crate::db::Database::open_sqlite(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
