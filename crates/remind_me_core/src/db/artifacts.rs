//! The raw artifact store (#1190, audit seam 5): append and read only.
//!
//! An artifact is one version of a raw item from outside: a clipped page
//! from the #763 pipeline or an item from a DBS archive. It is the base
//! rung of the ladder. What the ladder distils from it becomes ordinary
//! memories that point back with `metadata.source_artifact`
//! ([`SourceArtifact::artifact`]), so search, the brief and the wiki work
//! unchanged and never read this store.
//!
//! A row keeps metadata and a short head (D51); the body lives in a
//! [`BlobStore`] under its sha256 (D50). The row id is derived from the
//! source, the item's id there and the body hash ([`artifact_id`]), so
//! ingest is idempotent by content: the same body again is a
//! [`Appended::Duplicate`], and a changed body is a new version beside the
//! old one. Nothing is updated or deleted.
//!
//! [`ArtifactLog`] is the one write path. It redacts every text field
//! before hashing (D15), since these bodies never pass the memories
//! boundary, then writes in the order [`super::dialogs`]
//! uses: the body published to the blob store first
//! ([`BlobStore::put_durable`]), then the row. A failed publication appends
//! nothing, and a crash between the two leaves an orphan blob, never a row
//! without its body (on Unix; ADR-0037 item 3 gives the boundary).

use crate::blobs::{content_key, BlobStore};
use crate::boundary;
use crate::db::dialogs::head_of;
pub use crate::db::dialogs::Appended;
use crate::db::{Result, StoreError};
use crate::source_artifact::SourceArtifact;
use std::path::{Path, PathBuf};

/// The `store` an artifact's [`SourceArtifact`] link names.
pub const STORE: &str = "artifacts";

/// One stored artifact version: metadata and head; the body is a blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactRecord {
    /// [`artifact_id`] of `source`, `source_id` and `body_hash`.
    pub id: String,
    /// Where the item came from, such as `raindrop` or `dbs:youtube`.
    pub source: String,
    /// The item's identity at its source; stable across versions.
    pub source_id: String,
    pub url: Option<String>,
    pub title: Option<String>,
    /// When the item was saved at its source (RFC 3339).
    pub saved_at: Option<String>,
    /// When this version was ingested (RFC 3339); orders versions.
    pub ingested_at: String,
    pub tags: Vec<String>,
    pub highlights: Vec<String>,
    /// How the body was fetched, such as `reader` or `yt-dlp`.
    pub fetch_path: Option<String>,
    pub head: String,
    /// Full sha256 hex of the body: its key in the blob store.
    pub body_hash: String,
    pub body_bytes: u64,
}

impl ArtifactRecord {
    /// The provenance link a memory distilled from this version carries.
    pub fn link(&self) -> SourceArtifact {
        SourceArtifact::artifact(&self.id, &self.body_hash)
    }
}

/// The id of one version: the sha256 of its source, source id and body
/// hash, each as a netstring (`<len>:<part>,`, D150), so no two triples
/// encode alike.
pub fn artifact_id(source: &str, source_id: &str, body_hash: &str) -> String {
    let encoded: String = [source, source_id, body_hash]
        .iter()
        .map(|part| format!("{}:{part},", part.len()))
        .collect();
    content_key(encoded.as_bytes())
}

/// The artifact store's directory for the database file `db`: its own
/// name with `.artifacts` appended, as dialogs use `.dialogs`.
pub fn dir_beside(db: &Path) -> Option<PathBuf> {
    let mut name = db.file_name()?.to_os_string();
    name.push(".artifacts");
    Some(db.with_file_name(name))
}

/// Append-only access to stored artifact versions.
pub trait ArtifactStore {
    /// Add `record`. An id already stored is [`Appended::Duplicate`] when
    /// the stored row is identical, and [`StoreError::Invalid`] otherwise;
    /// the stored row is never changed.
    ///
    /// # Errors
    ///
    /// [`StoreError`] on a refused or failed write.
    fn append(&mut self, record: &ArtifactRecord) -> Result<Appended>;
    /// The version with `id`.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store cannot be read.
    fn get(&self, id: &str) -> Result<Option<ArtifactRecord>>;
    /// Every version of one item, oldest first (ties by id).
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store cannot be read.
    fn versions(&self, source: &str, source_id: &str) -> Result<Vec<ArtifactRecord>>;
    /// How many versions are stored.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store cannot be read.
    fn count(&self) -> Result<u64>;
    /// Visit every version, oldest first (ties by id). An error from
    /// `visit` stops the scan and is returned.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store cannot be read, or `visit`'s error.
    fn scan(&self, visit: &mut dyn FnMut(ArtifactRecord) -> Result<()>) -> Result<()>;
}

/// An artifact as an ingest adapter hands it over; the log derives the id,
/// head, hash and size.
#[derive(Clone, Debug, Default)]
pub struct NewArtifact<'a> {
    pub source: &'a str,
    pub source_id: &'a str,
    pub url: Option<&'a str>,
    pub title: Option<&'a str>,
    pub saved_at: Option<&'a str>,
    pub ingested_at: &'a str,
    pub tags: &'a [String],
    pub highlights: &'a [String],
    pub fetch_path: Option<&'a str>,
    pub body: &'a str,
}

/// What [`ArtifactLog::ingest`] did, with the stored row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ingested {
    pub record: ArtifactRecord,
    pub appended: Appended,
}

/// Writes whole artifacts: body to blobs, then the row.
pub struct ArtifactLog<S: ArtifactStore> {
    store: S,
    blobs: BlobStore,
}

impl<S: ArtifactStore> ArtifactLog<S> {
    pub fn new(store: S, blobs: BlobStore) -> Self {
        Self { store, blobs }
    }

    /// Store one version of an artifact. Every text field is redacted first
    /// ([`boundary::scrub_field`], D15), and `body_hash` is the sha256 of
    /// the body as stored. A body already stored for the same item is a
    /// [`Appended::Duplicate`] and returns the first row unchanged,
    /// whatever metadata the rerun carries, so a rerun of an import adds no
    /// row (a metadata-only change is not recorded, Q46).
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a blank source or source id,
    /// [`StoreError::Engine`] if the blob cannot be written, otherwise the
    /// store's error.
    pub fn ingest(&mut self, artifact: &NewArtifact<'_>) -> Result<Ingested> {
        if artifact.source.trim().is_empty() || artifact.source_id.trim().is_empty() {
            return Err(StoreError::Invalid(
                "an artifact needs a source and a source id".into(),
            ));
        }
        let body = boundary::scrub_field(artifact.body);
        let body_hash = content_key(body.as_bytes());
        let source = boundary::scrub_field(artifact.source);
        let source_id = boundary::scrub_field(artifact.source_id);
        let id = artifact_id(&source, &source_id, &body_hash);
        // Published on every call, as dialogs do: a rerun also repairs a
        // blob that went missing or corrupt after its row was written.
        let published = self
            .blobs
            .put_durable(body.as_bytes())
            .map_err(|e| StoreError::Engine(format!("artifact blob: {e}")))?;
        debug_assert_eq!(published, body_hash);
        let record = ArtifactRecord {
            id,
            source,
            source_id,
            url: artifact.url.map(boundary::scrub_field),
            title: artifact.title.map(boundary::scrub_field),
            saved_at: artifact.saved_at.map(str::to_owned),
            ingested_at: artifact.ingested_at.to_owned(),
            tags: scrub_all(artifact.tags),
            highlights: scrub_all(artifact.highlights),
            fetch_path: artifact.fetch_path.map(boundary::scrub_field),
            head: head_of(&body).to_owned(),
            body_hash,
            body_bytes: body.len() as u64,
        };
        match self.store.append(&record) {
            Ok(appended) => Ok(Ingested { record, appended }),
            // This version is already stored with other metadata (a rerun
            // later, or another writer): the first row stands.
            Err(StoreError::Invalid(_)) => match self.store.get(&record.id)? {
                Some(existing) => Ok(Ingested {
                    record: existing,
                    appended: Appended::Duplicate,
                }),
                None => Err(StoreError::Engine(format!(
                    "artifact {} conflicted but is not readable",
                    record.id
                ))),
            },
            Err(e) => Err(e),
        }
    }

    /// The full body of `record`, checked against its hash.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the blob is missing, unreadable or does
    /// not match its hash.
    pub fn body(&self, record: &ArtifactRecord) -> Result<String> {
        let bytes = self
            .blobs
            .get(&record.body_hash)
            .map_err(|e| StoreError::Engine(format!("artifact blob: {e}")))?
            .ok_or_else(|| StoreError::Engine(format!("artifact {} has no blob", record.id)))?;
        if content_key(&bytes) != record.body_hash {
            return Err(StoreError::Engine(format!(
                "artifact {} blob does not match its hash",
                record.id
            )));
        }
        String::from_utf8(bytes)
            .map_err(|_| StoreError::Engine(format!("artifact {} body is not UTF-8", record.id)))
    }

    /// The version a provenance link names, if the link is to this store
    /// and the version is still there with the same body hash.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store cannot be read.
    pub fn resolve(&self, link: &SourceArtifact) -> Result<Option<ArtifactRecord>> {
        if link.store != STORE {
            return Ok(None);
        }
        Ok(self
            .store
            .get(&link.id)?
            .filter(|r| r.body_hash == link.hash))
    }

    pub fn store(&self) -> &S {
        &self.store
    }
}

fn scrub_all(texts: &[String]) -> Vec<String> {
    texts.iter().map(|t| boundary::scrub_field(t)).collect()
}

/// Behaviour every [`ArtifactStore`] must show; a backend's tests run it
/// through [`artifact_conformance!`](crate::artifact_conformance).
#[doc(hidden)]
#[cfg(test)]
pub mod conformance {
    use super::*;

    pub fn record(source_id: &str, at: &str, body: &str) -> ArtifactRecord {
        let body_hash = content_key(body.as_bytes());
        ArtifactRecord {
            id: artifact_id("raindrop", source_id, &body_hash),
            source: "raindrop".into(),
            source_id: source_id.into(),
            url: Some(format!("https://example.com/{source_id}")),
            title: Some("A page".into()),
            saved_at: Some("2026-11-01T00:00:00Z".into()),
            ingested_at: at.into(),
            tags: vec!["rust".into(), "db".into()],
            highlights: vec!["a highlight".into()],
            fetch_path: Some("reader".into()),
            head: head_of(body).into(),
            body_hash,
            body_bytes: body.len() as u64,
        }
    }

    pub fn round_trips_every_field(s: &mut dyn ArtifactStore) {
        let r = record("p1", "2026-11-30T00:00:00Z", "hello");
        let bare = ArtifactRecord {
            url: None,
            title: None,
            saved_at: None,
            tags: Vec::new(),
            highlights: Vec::new(),
            fetch_path: None,
            ..record("p2", "2026-11-30T00:00:00Z", "bare")
        };
        assert_eq!(s.append(&r).unwrap(), Appended::Inserted);
        assert_eq!(s.append(&bare).unwrap(), Appended::Inserted);
        assert_eq!(s.get(&r.id).unwrap(), Some(r));
        assert_eq!(s.get(&bare.id).unwrap(), Some(bare));
        assert_eq!(s.get("nope").unwrap(), None);
        assert_eq!(s.count().unwrap(), 2);
    }

    pub fn the_same_record_twice_is_a_duplicate(s: &mut dyn ArtifactStore) {
        let r = record("p1", "2026-11-30T00:00:00Z", "hello");
        s.append(&r).unwrap();
        assert_eq!(s.append(&r).unwrap(), Appended::Duplicate);
        assert_eq!(s.count().unwrap(), 1);
    }

    pub fn an_id_is_never_rewritten(s: &mut dyn ArtifactStore) {
        let r = record("p1", "2026-11-30T00:00:00Z", "hello");
        s.append(&r).unwrap();
        let retagged = ArtifactRecord {
            tags: vec!["other".into()],
            ..r.clone()
        };
        assert!(matches!(s.append(&retagged), Err(StoreError::Invalid(_))));
        assert_eq!(s.get(&r.id).unwrap(), Some(r));
    }

    pub fn versions_are_per_item_and_oldest_first(s: &mut dyn ArtifactStore) {
        let v2 = record("p1", "2026-11-30T00:00:02Z", "second");
        let v1 = record("p1", "2026-11-30T00:00:01Z", "first");
        let other = record("p2", "2026-11-30T00:00:00Z", "first");
        for r in [&v2, &v1, &other] {
            s.append(r).unwrap();
        }
        assert_eq!(s.versions("raindrop", "p1").unwrap(), [v1, v2]);
        assert!(s.versions("dbs:raindrop", "p1").unwrap().is_empty());
        assert!(s.versions("raindrop", "none").unwrap().is_empty());
    }

    pub fn scan_visits_every_row_oldest_first(s: &mut dyn ArtifactStore) {
        let b = record("b", "2026-11-30T00:00:02Z", "2");
        let a = record("a", "2026-11-30T00:00:01Z", "1");
        s.append(&b).unwrap();
        s.append(&a).unwrap();
        let mut ids = Vec::new();
        s.scan(&mut |r| {
            ids.push(r.id);
            Ok(())
        })
        .unwrap();
        assert_eq!(ids, [a.id, b.id]);
        let stopped = s.scan(&mut |_| Err(StoreError::Invalid("stop".into())));
        assert!(matches!(stopped, Err(StoreError::Invalid(_))));
    }
}

/// Runs the [`ArtifactStore`] conformance checks against `$make`, a
/// constructor expression for a fresh store.
#[doc(hidden)]
#[macro_export]
macro_rules! artifact_conformance {
    ($make:expr) => {
        use $crate::db::artifacts::conformance as artifact_checks;

        #[test]
        fn artifact_round_trips_every_field() {
            artifact_checks::round_trips_every_field(&mut $make);
        }
        #[test]
        fn artifact_the_same_record_twice_is_a_duplicate() {
            artifact_checks::the_same_record_twice_is_a_duplicate(&mut $make);
        }
        #[test]
        fn artifact_an_id_is_never_rewritten() {
            artifact_checks::an_id_is_never_rewritten(&mut $make);
        }
        #[test]
        fn artifact_versions_are_per_item_and_oldest_first() {
            artifact_checks::versions_are_per_item_and_oldest_first(&mut $make);
        }
        #[test]
        fn artifact_scan_visits_every_row_oldest_first() {
            artifact_checks::scan_visits_every_row_oldest_first(&mut $make);
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The smallest honest [`ArtifactStore`]: the port's contract with no
    /// storage behind it, so the conformance suite is checked against more
    /// than one implementation.
    #[derive(Default)]
    struct Fake(BTreeMap<String, ArtifactRecord>);

    impl Fake {
        fn sorted(&self) -> Vec<ArtifactRecord> {
            let mut rows: Vec<_> = self.0.values().cloned().collect();
            rows.sort_by(|a, b| (&a.ingested_at, &a.id).cmp(&(&b.ingested_at, &b.id)));
            rows
        }
    }

    impl ArtifactStore for Fake {
        fn append(&mut self, r: &ArtifactRecord) -> Result<Appended> {
            match self.0.get(&r.id) {
                None => {
                    self.0.insert(r.id.clone(), r.clone());
                    Ok(Appended::Inserted)
                }
                Some(existing) if existing == r => Ok(Appended::Duplicate),
                Some(_) => Err(StoreError::Invalid("rewrite".into())),
            }
        }
        fn get(&self, id: &str) -> Result<Option<ArtifactRecord>> {
            Ok(self.0.get(id).cloned())
        }
        fn versions(&self, source: &str, source_id: &str) -> Result<Vec<ArtifactRecord>> {
            Ok(self
                .sorted()
                .into_iter()
                .filter(|r| r.source == source && r.source_id == source_id)
                .collect())
        }
        fn count(&self) -> Result<u64> {
            Ok(self.0.len() as u64)
        }
        fn scan(&self, visit: &mut dyn FnMut(ArtifactRecord) -> Result<()>) -> Result<()> {
            self.sorted().into_iter().try_for_each(visit)
        }
    }

    crate::artifact_conformance!(Fake::default());

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("artifacts_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn page<'a>(body: &'a str, at: &'a str, tags: &'a [String]) -> NewArtifact<'a> {
        NewArtifact {
            source: "raindrop",
            source_id: "42",
            url: Some("https://example.com/a"),
            title: Some("A"),
            saved_at: Some("2026-11-01T00:00:00Z"),
            ingested_at: at,
            tags,
            highlights: &[],
            fetch_path: Some("reader"),
            body,
        }
    }

    #[test]
    fn ingest_is_idempotent_by_content_hash() {
        let dir = scratch("idem");
        let mut log = ArtifactLog::new(Fake::default(), BlobStore::new(dir.join("blobs")));
        let tags = vec!["rust".to_owned()];
        let first = log
            .ingest(&page("body", "2026-11-30T00:00:00Z", &tags))
            .unwrap();
        assert_eq!(first.appended, Appended::Inserted);
        // A rerun later, even with other metadata, keeps the first row.
        let again = log
            .ingest(&page("body", "2026-12-01T00:00:00Z", &[]))
            .unwrap();
        assert_eq!(again.appended, Appended::Duplicate);
        assert_eq!(again.record, first.record);
        // A changed body is a second version of the same item.
        let v2 = log
            .ingest(&page("body v2", "2026-12-01T00:00:00Z", &tags))
            .unwrap();
        assert_eq!(v2.appended, Appended::Inserted);
        assert_ne!(v2.record.id, first.record.id);
        assert_eq!(log.store().versions("raindrop", "42").unwrap().len(), 2);
        assert_eq!(log.body(&first.record).unwrap(), "body");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_blank_source_or_id_is_refused_and_writes_nothing() {
        let dir = scratch("blank");
        let root = dir.join("blobs");
        let mut log = ArtifactLog::new(Fake::default(), BlobStore::new(&root));
        let blank_id = NewArtifact {
            source_id: " ",
            ..page("x", "t", &[])
        };
        let blank_source = NewArtifact {
            source: "",
            ..page("x", "t", &[])
        };
        assert!(matches!(log.ingest(&blank_id), Err(StoreError::Invalid(_))));
        assert!(matches!(
            log.ingest(&blank_source),
            Err(StoreError::Invalid(_))
        ));
        assert_eq!(log.store().count().unwrap(), 0);
        assert!(!root.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_publication_appends_no_row() {
        let dir = scratch("nopublish");
        let root = dir.join("blobs");
        std::fs::write(&root, b"not a directory").unwrap();
        let mut log = ArtifactLog::new(Fake::default(), BlobStore::new(&root));
        assert!(log.ingest(&page("x", "t", &[])).is_err());
        assert_eq!(log.store().count().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_or_altered_blob_is_an_error_not_silence() {
        let dir = scratch("tamper");
        let blobs = BlobStore::new(dir.join("blobs"));
        let mut log = ArtifactLog::new(Fake::default(), blobs.clone());
        let rec = log.ingest(&page("hello", "t", &[])).unwrap().record;
        std::fs::write(blobs.path(&rec.body_hash), b"tampered").unwrap();
        assert!(log.body(&rec).is_err());
        std::fs::remove_file(blobs.path(&rec.body_hash)).unwrap();
        assert!(log.body(&rec).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_provenance_link_round_trips_through_memory_metadata() {
        let dir = scratch("link");
        let mut log = ArtifactLog::new(Fake::default(), BlobStore::new(dir.join("blobs")));
        let rec = log.ingest(&page("hello", "t", &[])).unwrap().record;
        // A distilled memory carries the link in its metadata ...
        let metadata = serde_json::json!({
            "other": 1,
            crate::source_artifact::METADATA_KEY: rec.link().to_value(),
        });
        // ... and a reader follows it back to the version and its body.
        let link = SourceArtifact::from_metadata(&metadata).unwrap();
        assert_eq!(link.store, STORE);
        let found = log.resolve(&link).unwrap().unwrap();
        assert_eq!(found, rec);
        assert_eq!(log.body(&found).unwrap(), "hello");
        // A link to another store, or to another body, resolves to nothing.
        let dbs = SourceArtifact::dbs("raindrop", "42", &rec.body_hash);
        assert_eq!(log.resolve(&dbs).unwrap(), None);
        let stale = SourceArtifact::artifact(&rec.id, "0".repeat(64).as_str());
        assert_eq!(log.resolve(&stale).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secrets_are_redacted_before_hashing_and_storing() {
        if !crate::redact::enabled_by_env() {
            return;
        }
        let dir = scratch("redact");
        let blobs = BlobStore::new(dir.join("blobs"));
        let mut log = ArtifactLog::new(Fake::default(), blobs.clone());
        let secret = "AKIAIOSFODNN7EXAMPLE";
        let tags = vec![format!("t {secret}")];
        let body = format!("key {secret} end");
        let a = NewArtifact {
            title: Some(secret),
            url: Some("https://example.com/?k=AKIAIOSFODNN7EXAMPLE"),
            tags: &tags,
            highlights: &tags,
            source_id: "id-AKIAIOSFODNN7EXAMPLE",
            fetch_path: Some("reader AKIAIOSFODNN7EXAMPLE"),
            ..page(&body, "t", &[])
        };
        let rec = log.ingest(&a).unwrap().record;
        let stored = log.body(&rec).unwrap();
        assert!(!stored.contains(secret));
        assert_eq!(rec.body_hash, content_key(stored.as_bytes()));
        let fields = [
            rec.title.clone().unwrap(),
            rec.url.clone().unwrap(),
            rec.head.clone(),
            rec.tags.join(" "),
            rec.highlights.join(" "),
            rec.source_id.clone(),
            rec.fetch_path.clone().unwrap(),
        ];
        assert!(fields.iter().all(|f| !f.contains(secret)), "{fields:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ids_tell_the_parts_apart() {
        let h = content_key(b"x");
        let ids = [
            artifact_id("raindrop", "42", &h),
            artifact_id("raindrop4", "2", &h),
            artifact_id("raindrop", "42", &content_key(b"y")),
            artifact_id("dbs:raindrop", "42", &h),
        ];
        for (i, a) in ids.iter().enumerate() {
            assert!(ids[i + 1..].iter().all(|b| a != b), "collision at {i}");
        }
        assert_eq!(ids[0], artifact_id("raindrop", "42", &h));
    }

    #[test]
    fn the_store_dir_is_named_after_its_database_file() {
        assert_eq!(
            dir_beside(Path::new("/data/remind_me.db")),
            Some(PathBuf::from("/data/remind_me.db.artifacts"))
        );
        assert_eq!(dir_beside(Path::new("/")), None);
    }
}
