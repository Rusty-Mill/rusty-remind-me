//! The documents store (card #1884, ADR-0044): authored markdown with whole-document
//! revisions, held in `<db>.docs/docs.sqlite3` through the vmd [`DocStore`] port.
//!
//! The adapter is rusty_mill's `rusty_vmd_sqlite`; it keeps every revision and refuses a
//! file it did not create. It also appends a revision for identical text, so
//! [`DocLog`] is the one write path: an unchanged save returns the head and writes
//! nothing. The file appears at the first write, never at start ([`state`] only looks).
//! Unlike dialogs, a document may be deleted; its history stays (D1189).

pub use rusty_vmd::{DocPath, DocStore, Document, Error as DocError, Rev, RevId, Ts};
use rusty_vmd_sqlite::SqliteStore;
use std::path::{Path, PathBuf};

/// The documents file inside a store (or backup package) directory.
pub const FILE: &str = "docs.sqlite3";

/// The documents directory for the database file `db`: its own name with `.docs`
/// appended, as dialogs use `.dialogs` and artifacts `.artifacts`.
#[must_use]
pub fn dir_beside(db: &Path) -> Option<PathBuf> {
    let mut name = db.file_name()?.to_os_string();
    name.push(".docs");
    Some(db.with_file_name(name))
}

/// What a save did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    /// A new revision.
    Written(Rev),
    /// The body equals the head's; nothing was written.
    Unchanged(Rev),
}

impl Saved {
    /// The revision now at the head.
    #[must_use]
    pub fn rev(&self) -> &Rev {
        match self {
            Self::Written(r) | Self::Unchanged(r) => r,
        }
    }
}

/// The documents store in a directory, read-write.
pub struct DocLog {
    store: SqliteStore,
}

impl DocLog {
    /// Opens `<dir>/docs.sqlite3`, creating the directory and the file if absent.
    ///
    /// # Errors
    /// [`DocError::Io`] if the directory cannot be made, or the file is not this
    /// store's (it is left unchanged).
    pub fn open(dir: &Path) -> Result<Self, DocError> {
        std::fs::create_dir_all(dir)
            .map_err(|e| DocError::Io(format!("{}: {e}", dir.display())))?;
        Ok(Self {
            store: SqliteStore::open(dir.join(FILE))?,
        })
    }

    /// Saves `body` at `path`. Same text as the head adds no revision.
    ///
    /// # Errors
    /// [`DocError::Conflict`] if another writer moved the head in between (the
    /// adapter's compare-and-set), [`DocError::PathConflict`] under the file/directory
    /// rule, and the adapter's I/O errors.
    pub fn save(&mut self, path: &DocPath, body: &str, now: Ts) -> Result<Saved, DocError> {
        let base = match self.store.read(path, None) {
            Ok(head) if head.rev.hash == Rev::derived(body, now).hash => {
                return Ok(Saved::Unchanged(head.rev));
            }
            Ok(head) => Some(head.rev.id),
            Err(DocError::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        self.store.write(path, body, base, now).map(Saved::Written)
    }

    /// The document at `ts`, or its head.
    ///
    /// # Errors
    /// [`DocError::NotFound`] if there is none (or it is deleted).
    pub fn read(&self, path: &DocPath, ts: Option<Ts>) -> Result<Document, DocError> {
        self.store.read(path, ts)
    }

    /// Every revision of `path`, oldest first.
    ///
    /// # Errors
    /// The adapter's I/O errors.
    pub fn history(&self, path: &DocPath) -> Result<Vec<Rev>, DocError> {
        self.store.history(path)
    }

    /// Every live document path under `prefix` (`""` for all).
    ///
    /// # Errors
    /// The adapter's I/O errors.
    pub fn list(&self, prefix: &str) -> Result<Vec<DocPath>, DocError> {
        self.store.list(prefix)
    }

    /// Deletes the document, keeping its history. `base` must be its head.
    ///
    /// # Errors
    /// [`DocError::Conflict`], [`DocError::NotFound`].
    pub fn delete(&mut self, path: &DocPath, base: RevId, now: Ts) -> Result<(), DocError> {
        self.store.delete(path, base, now)
    }
}

/// How the documents store looks at start. Nothing is created or changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No file yet: it is made at the first write.
    Absent,
    /// A usable file holding `documents` live documents.
    Ready { documents: usize },
    /// A file is there that cannot be used; it is left as found.
    Unusable { reason: String },
}

/// Looks at the documents store beside the database file `db`, read-only.
#[must_use]
pub fn state(db: &Path) -> State {
    let Some(file) = dir_beside(db).map(|d| d.join(FILE)) else {
        return State::Absent;
    };
    if !file.exists() {
        return State::Absent;
    }
    let listed = SqliteStore::open_read_only(&file).and_then(|s| s.list(""));
    match listed {
        Ok(paths) => State::Ready {
            documents: paths.len(),
        },
        Err(e) => State::Unusable {
            reason: e.to_string(),
        },
    }
}
