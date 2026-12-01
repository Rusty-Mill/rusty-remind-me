//! Clipped pages into the artifact store (Mill Board #1311, parent #763).
//!
//! The knowledge pipeline's clip core (`dbs-clip` in rusty_dbs) writes one
//! markdown file per Raindrop bookmark: YAML frontmatter, then the page as
//! markdown. [`parse`] reads that file at the boundary, refusing anything
//! that is not the clip core's shape, and [`ingest_dir`] stores each file
//! as one artifact version through [`ArtifactLog`], so a rerun over the
//! same folder adds nothing (D198).
//!
//! Mapping (D198): source `raindrop`, source id the `raindrop_id`, url the
//! `source` key, `saved` and `published` as midnight UTC. The body is the
//! markdown after the frontmatter, so a re-clip of an unchanged page is a
//! duplicate even though its `clipped` date moved.

use crate::db::artifacts::{Appended, ArtifactLog, ArtifactStore, NewArtifact};
use serde::Serialize;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The artifact `source` every clipped Raindrop page is stored under.
pub const SOURCE: &str = "raindrop";

/// One clipped page, as read from its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClippedPage {
    /// The Raindrop bookmark id, as decimal text.
    pub raindrop_id: String,
    /// The page actually read (the bookmark link, or where it redirected).
    pub url: String,
    pub title: Option<String>,
    /// Midnight UTC of the `saved` date, if any.
    pub saved_at: Option<String>,
    /// Midnight UTC of the `published` date, if any.
    pub published_at: Option<String>,
    pub tags: Vec<String>,
    pub highlights: Vec<String>,
    pub fetch_path: Option<String>,
    /// The markdown after the frontmatter.
    pub body: String,
}

impl ClippedPage {
    /// The artifact this page becomes, ingested at `ingested_at`.
    pub fn artifact<'a>(&'a self, ingested_at: &'a str) -> NewArtifact<'a> {
        NewArtifact {
            source: SOURCE,
            source_id: &self.raindrop_id,
            url: Some(&self.url),
            title: self.title.as_deref(),
            saved_at: self.saved_at.as_deref(),
            published_at: self.published_at.as_deref(),
            ingested_at,
            tags: &self.tags,
            highlights: &self.highlights,
            fetch_path: self.fetch_path.as_deref(),
            body: &self.body,
        }
    }
}

/// Why a file is not a clipped page. Messages name the line and key, never
/// a value: the file is untrusted and not yet redacted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipError(pub String);

impl std::fmt::Display for ClipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ClipError {}

fn err(message: impl Into<String>) -> ClipError {
    ClipError(message.into())
}

/// A frontmatter value: one scalar (`None` for YAML null) or a list.
#[derive(Debug, PartialEq, Eq)]
enum Value {
    Scalar(Option<String>),
    List(Vec<String>),
}

/// Read one clip-core file.
///
/// # Errors
///
/// [`ClipError`] when the file has no frontmatter, a line the clip core
/// never writes, a repeated key, no `raindrop_id` or `source`, a
/// `raindrop_id` that is not a number, a `source` that is not http(s), or
/// a `saved` or `published` that is not a `YYYY-MM-DD` date.
pub fn parse(text: &str) -> Result<ClippedPage, ClipError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
        .ok_or_else(|| err("no frontmatter: the file must start with a `---` line"))?;
    let (front, body) = split_front(rest)?;
    let fields = fields(front)?;
    let scalar = |key: &str| -> Result<Option<String>, ClipError> {
        match fields.iter().find(|(k, _)| k == key) {
            None => Ok(None),
            Some((_, Value::Scalar(v))) => Ok(v.clone()),
            Some((_, Value::List(_))) => Err(err(format!("`{key}` must be a single value"))),
        }
    };
    let list = |key: &str| -> Result<Vec<String>, ClipError> {
        match fields.iter().find(|(k, _)| k == key) {
            None | Some((_, Value::Scalar(None))) => Ok(Vec::new()),
            Some((_, Value::List(items))) => Ok(items.clone()),
            Some((_, Value::Scalar(Some(_)))) => Err(err(format!("`{key}` must be a list"))),
        }
    };
    let raindrop_id = scalar("raindrop_id")?.ok_or_else(|| err("missing `raindrop_id`"))?;
    if raindrop_id.is_empty() || !raindrop_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(err("`raindrop_id` must be a number"));
    }
    let url = scalar("source")?.ok_or_else(|| err("missing `source`"))?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(err("`source` must be an http(s) URL"));
    }
    Ok(ClippedPage {
        raindrop_id,
        url,
        title: scalar("title")?.filter(|t| !t.trim().is_empty()),
        saved_at: scalar("saved")?
            .map(|d| midnight("saved", &d))
            .transpose()?,
        published_at: scalar("published")?
            .map(|d| midnight("published", &d))
            .transpose()?,
        tags: list("tags")?,
        highlights: list("highlights")?,
        fetch_path: scalar("fetch_path")?,
        body: body.to_string(),
    })
}

/// The frontmatter text and the body after the closing `---` line.
fn split_front(rest: &str) -> Result<(&str, &str), ClipError> {
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Ok((&rest[..offset], &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err(err("frontmatter has no closing `---` line"))
}

/// `key: value` lines, and `  - item` lines under a bare `key:`.
fn fields(front: &str) -> Result<Vec<(String, Value)>, ClipError> {
    let mut out: Vec<(String, Value)> = Vec::new();
    for (index, raw) in front.lines().enumerate() {
        let n = index + 1;
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if let Some(item) = line.strip_prefix("  - ") {
            let Some((key, value)) = out.last_mut() else {
                return Err(err(format!(
                    "frontmatter line {n}: a list item with no key"
                )));
            };
            let item = scalar_text(item).map_err(|e| err(format!("`{key}`, line {n}: {e}")))?;
            match value {
                Value::List(items) => items.push(item.unwrap_or_default()),
                Value::Scalar(None) => *value = Value::List(vec![item.unwrap_or_default()]),
                Value::Scalar(Some(_)) => {
                    return Err(err(format!("`{key}`, line {n}: a list item after a value")))
                }
            }
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .filter(|(k, _)| is_key(k))
            .ok_or_else(|| err(format!("frontmatter line {n} is not `key: value`")))?;
        if out.iter().any(|(k, _)| k == key) {
            return Err(err(format!("`{key}` appears twice")));
        }
        let value = value.trim();
        let value = if value == "[]" {
            Value::List(Vec::new())
        } else {
            Value::Scalar(scalar_text(value).map_err(|e| err(format!("`{key}`, line {n}: {e}")))?)
        };
        out.push((key.to_string(), value));
    }
    Ok(out)
}

fn is_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A plain or double-quoted YAML scalar; empty is null.
fn scalar_text(value: &str) -> Result<Option<String>, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let Some(inner) = value.strip_prefix('"') else {
        return Ok(Some(value.to_string()));
    };
    let inner = inner.strip_suffix('"').ok_or("unterminated quoted value")?;
    unescape(inner).map(Some)
}

/// The escapes the clip core writes: `\"`, `\\`, `\n`, `\r`, `\t`, `\uXXXX`.
fn unescape(inner: &str) -> Result<String, &'static str> {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Err("unescaped quote inside a quoted value"),
            '\\' => out.push(match chars.next().ok_or("dangling escape")? {
                '"' => '"',
                '\\' => '\\',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    u32::from_str_radix(&hex, 16)
                        .ok()
                        .filter(|_| hex.len() == 4)
                        .and_then(char::from_u32)
                        .ok_or("bad \\u escape")?
                }
                _ => return Err("unknown escape"),
            }),
            c => out.push(c),
        }
    }
    Ok(out)
}

/// `YYYY-MM-DD` as midnight UTC, RFC 3339.
fn midnight(key: &str, date: &str) -> Result<String, ClipError> {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map(|d| format!("{d}T00:00:00Z"))
        .map_err(|_| err(format!("`{key}` must be a YYYY-MM-DD date")))
}

/// What [`ingest_dir`] did with one folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct IngestReport {
    /// Markdown files read.
    pub files: usize,
    /// New versions stored (on a dry run: files that parsed).
    pub inserted: usize,
    /// Files whose body was already stored for the same bookmark.
    pub duplicate: usize,
    /// Files refused, with why.
    pub rejected: Vec<Rejected>,
    pub dry_run: bool,
}

/// One refused file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Rejected {
    pub file: PathBuf,
    pub reason: String,
}

/// The `*.md` entries directly in `dir`, sorted by name, each with its own
/// metadata (`symlink_metadata`: a link is seen as a link, never followed).
/// Directories and other names are left out; links are kept, so they can
/// be reported and refused.
///
/// # Errors
///
/// [`std::io::Error`] if `dir` cannot be listed.
pub fn markdown_files(dir: &Path) -> std::io::Result<Vec<(PathBuf, std::fs::Metadata)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.is_file() || meta.file_type().is_symlink() {
            files.push((path, meta));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// The text of the entry listed as `path` with metadata `listed`, read only
/// if the entry is a regular file in the folder, not a link, both when it
/// was listed and after it was opened, and the opened file is that same
/// file with no other name. std cannot open without following a link, so
/// the entry is checked again after the open: a link put in its place,
/// even one to the listed file moved out of the folder, is refused. The
/// bytes read are always those of the file that was listed in the folder.
#[cfg(unix)]
fn read_entry(path: &Path, listed: &std::fs::Metadata) -> Result<String, ClipError> {
    use std::io::Read;
    if !listed.is_file() {
        return Err(err("a link, not a regular file in the folder"));
    }
    let mut file = std::fs::File::open(path).map_err(|_| err("not readable"))?;
    let opened = file.metadata().map_err(|_| err("not readable"))?;
    let entry = std::fs::symlink_metadata(path).map_err(|_| err("not readable"))?;
    let unchanged = opened.is_file()
        && entry.is_file()
        && same_inode(listed, &opened)
        && same_inode(listed, &entry)
        && opened.nlink() == 1;
    if !unchanged {
        return Err(err(
            "changed while it was read; not a regular file in the folder",
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|_| err("not readable as UTF-8 text"))?;
    Ok(text)
}

#[cfg(not(unix))]
fn read_entry(_: &Path, _: &std::fs::Metadata) -> Result<String, ClipError> {
    Err(err(UNCONFINED))
}

/// Whether `a` and `b` describe the same file (device and inode).
#[cfg(unix)]
fn same_inode(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// Only Unix has the handle identity (device, inode, link count) that keeps
/// every read inside the folder; elsewhere ingest fails closed, before any
/// entry is read, rather than read a file it cannot confine.
#[cfg(unix)]
fn refuse_an_unconfined_platform() -> Result<(), ClipError> {
    Ok(())
}

#[cfg(not(unix))]
fn refuse_an_unconfined_platform() -> Result<(), ClipError> {
    Err(err(UNCONFINED))
}

#[cfg(not(unix))]
const UNCONFINED: &str =
    "artifact ingest runs only on Unix, where each file read can be confined to the folder";

/// Ingest every clipped page in `dir` through `log`, at `ingested_at`.
/// With `log` `None` it only parses (a dry run, which opens no store). A
/// file that is not a clipped page, and any entry that is a link, is
/// reported and skipped; the rest still go in. Only files directly in
/// `dir` are read, never through a link.
///
/// # Errors
///
/// On a platform other than Unix, always, before anything is read.
/// [`std::io::Error`] if `dir` cannot be listed; a store error stops the
/// run, since every later file would fail the same way.
pub fn ingest_dir<S: ArtifactStore>(
    dir: &Path,
    mut log: Option<&mut ArtifactLog<S>>,
    ingested_at: &str,
) -> Result<IngestReport, Box<dyn std::error::Error>> {
    refuse_an_unconfined_platform()?;
    let files = markdown_files(dir)?;
    let mut report = IngestReport {
        files: files.len(),
        dry_run: log.is_none(),
        ..IngestReport::default()
    };
    for (file, listed) in files {
        let page = read_entry(&file, &listed).and_then(|text| parse(&text));
        let page = match page {
            Ok(page) => page,
            Err(e) => {
                report.rejected.push(Rejected { file, reason: e.0 });
                continue;
            }
        };
        let Some(log) = log.as_deref_mut() else {
            report.inserted += 1;
            continue;
        };
        match log.ingest(&page.artifact(ingested_at)) {
            Ok(done) if done.appended == Appended::Inserted => report.inserted += 1,
            Ok(_) => report.duplicate += 1,
            Err(crate::db::StoreError::Invalid(reason)) => {
                report.rejected.push(Rejected { file, reason });
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(report)
}

/// Ingest `dir` into the artifact store beside the database `db`, now.
/// A dry run parses only and does not create the store. Off Unix it
/// refuses before anything is opened or created.
///
/// # Errors
///
/// As [`ingest_dir`], or if the store beside `db` cannot be opened.
pub fn run(
    db: &Path,
    dir: &Path,
    dry_run: bool,
) -> Result<IngestReport, Box<dyn std::error::Error>> {
    refuse_an_unconfined_platform()?;
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    if dry_run {
        return ingest_dir::<crate::db::sqlite::SqliteArtifacts>(dir, None, &now);
    }
    let store_dir =
        crate::db::artifacts::dir_beside(db).ok_or("the database path has no file name")?;
    let store = crate::db::sqlite::SqliteArtifacts::open(&store_dir)?;
    let mut log = ArtifactLog::new(store, crate::blobs::BlobStore::new(store_dir.join("blobs")));
    ingest_dir(dir, Some(&mut log), &now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::blobs::BlobStore;
    #[cfg(unix)]
    use crate::db::sqlite::SqliteArtifacts;

    /// A file as the clip core renders it (dbs-clip frontmatter.rs).
    const PAGE: &str = "---\n\
category: \"[[Clippings]]\"\n\
author: \"[[Ada]]\"\n\
title: \"Websites: \\\"Printable\\\"\"\n\
description:\n\
source: \"https://example.com/print?a=1\"\n\
clipped: 2026-12-01\n\
published: 2026-10-15\n\
tags:\n  - \"web\"\n  - \"css\"\n\
raindrop_id: 1903167596\n\
saved: 2026-11-20\n\
highlights: []\n\
fetch_path: live\n\
content_hash: abc\n\
---\n\
# Websites\n\nBody text.\n";

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clip_import_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_the_clip_core_shape() {
        let page = parse(PAGE).unwrap();
        assert_eq!(page.raindrop_id, "1903167596");
        assert_eq!(page.url, "https://example.com/print?a=1");
        assert_eq!(page.title.as_deref(), Some("Websites: \"Printable\""));
        assert_eq!(page.saved_at.as_deref(), Some("2026-11-20T00:00:00Z"));
        assert_eq!(page.published_at.as_deref(), Some("2026-10-15T00:00:00Z"));
        assert_eq!(page.tags, vec!["web", "css"]);
        assert!(page.highlights.is_empty());
        assert_eq!(page.fetch_path.as_deref(), Some("live"));
        assert_eq!(page.body, "# Websites\n\nBody text.\n");
    }

    #[test]
    fn nulls_and_crlf_read_as_absent() {
        let text = PAGE
            .replace("published: 2026-10-15", "published:")
            .replace('\n', "\r\n");
        let page = parse(&text).unwrap();
        assert_eq!(page.published_at, None);
        assert_eq!(page.tags, vec!["web", "css"]);
        assert_eq!(page.body, "# Websites\r\n\r\nBody text.\r\n");
    }

    #[test]
    fn bad_frontmatter_is_refused_with_a_clear_reason() {
        let cases = [
            ("no frontmatter", "# just markdown\n"),
            ("no closing", "---\nraindrop_id: 1\n"),
            (
                "missing `raindrop_id`",
                &PAGE.replace("raindrop_id: 1903167596\n", ""),
            ),
            (
                "must be a number",
                &PAGE.replace("raindrop_id: 1903167596", "raindrop_id: x1"),
            ),
            (
                "missing `source`",
                &PAGE.replace("source: \"https://example.com/print?a=1\"\n", ""),
            ),
            (
                "http(s) URL",
                &PAGE.replace("https://example.com", "javascript:alert"),
            ),
            (
                "YYYY-MM-DD",
                &PAGE.replace("saved: 2026-11-20", "saved: last week"),
            ),
            (
                "appears twice",
                &PAGE.replace("fetch_path: live", "fetch_path: live\ntags: []"),
            ),
            (
                "not `key: value`",
                &PAGE.replace("fetch_path: live", "just words"),
            ),
            ("unterminated", &PAGE.replace("\"[[Ada]]\"", "\"[[Ada]]")),
            (
                "must be a list",
                &PAGE.replace("highlights: []", "highlights: one"),
            ),
        ];
        for (want, text) in cases {
            let got = parse(text).unwrap_err().0;
            assert!(got.contains(want), "{want:?} not in {got:?}");
        }
    }

    #[test]
    fn a_refusal_never_echoes_the_value() {
        let secret = "sk-live-SENTINEL";
        let text = PAGE.replace("saved: 2026-11-20", &format!("saved: {secret}"));
        assert!(!parse(&text).unwrap_err().0.contains(secret));
    }

    #[cfg(unix)]
    #[test]
    fn ingest_is_idempotent_and_reclips_of_the_same_body_are_duplicates() {
        let dir = scratch("idem");
        let pages = dir.join("raw");
        std::fs::create_dir_all(&pages).unwrap();
        std::fs::write(pages.join("1903167596.md"), PAGE).unwrap();
        std::fs::write(pages.join("ledger.jsonl"), "{}\n").unwrap();
        std::fs::write(pages.join("batch-1-report.md"), "# report\n").unwrap();
        let store_dir = dir.join("store");
        let mut log = ArtifactLog::new(
            SqliteArtifacts::open(&store_dir).unwrap(),
            BlobStore::new(store_dir.join("blobs")),
        );

        let first = ingest_dir(&pages, Some(&mut log), "2026-12-01T10:00:00Z").unwrap();
        assert_eq!((first.files, first.inserted, first.duplicate), (2, 1, 0));
        assert_eq!(first.rejected.len(), 1);
        assert!(first.rejected[0].file.ends_with("batch-1-report.md"));

        // Re-clipped a day later: new `clipped` date, same body.
        let reclip = PAGE.replace("clipped: 2026-12-01", "clipped: 2026-12-02");
        std::fs::write(pages.join("1903167596.md"), reclip).unwrap();
        let again = ingest_dir(&pages, Some(&mut log), "2026-12-02T10:00:00Z").unwrap();
        assert_eq!((again.inserted, again.duplicate), (0, 1));

        // The page changed: a new version beside the old one.
        let changed = PAGE.replace("Body text.", "Body text, revised.");
        std::fs::write(pages.join("1903167596.md"), changed).unwrap();
        let third = ingest_dir(&pages, Some(&mut log), "2026-12-03T10:00:00Z").unwrap();
        assert_eq!(third.inserted, 1);
        let versions = log.store().versions(SOURCE, "1903167596").unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(
            versions[0].published_at.as_deref(),
            Some("2026-10-15T00:00:00.000000000Z")
        );
        assert_eq!(
            log.body(&versions[1]).unwrap(),
            "# Websites\n\nBody text, revised.\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_dry_run_parses_but_opens_no_store() {
        let dir = scratch("dry");
        std::fs::write(dir.join("1.md"), PAGE).unwrap();
        std::fs::write(dir.join("2.md"), "no frontmatter").unwrap();
        let db = dir.join("memory.engine");
        let report = run(&db, &dir, true).unwrap();
        assert!(report.dry_run);
        assert_eq!(
            (report.files, report.inserted, report.rejected.len()),
            (2, 1, 1)
        );
        assert!(!crate::db::artifacts::dir_beside(&db).unwrap().exists());

        let live = run(&db, &dir, false).unwrap();
        assert_eq!((live.inserted, live.duplicate), (1, 0));
        let store_dir = crate::db::artifacts::dir_beside(&db).unwrap();
        assert!(store_dir.join("artifacts.sqlite3").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The rejected files' names and reasons, for a report.
    #[cfg(unix)]
    fn refused(report: &IngestReport) -> Vec<(String, String)> {
        report
            .rejected
            .iter()
            .map(|r| {
                let name = r.file.file_name().unwrap().to_string_lossy().into_owned();
                (name, r.reason.clone())
            })
            .collect()
    }

    /// A page outside the folder that must never be read through it.
    #[cfg(unix)]
    const OUTSIDE: &str =
        "---\nraindrop_id: 999\nsource: \"https://outside.example/\"\n---\nsecret\n";

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_folder_are_refused_in_dry_run_and_write_mode() {
        use std::os::unix::fs::symlink;
        let root = scratch("links");
        let dir = root.join("in");
        let outside = root.join("outside.md");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&outside, OUTSIDE).unwrap();
        std::fs::write(dir.join("1.md"), PAGE).unwrap();
        symlink(&outside, dir.join("2.md")).unwrap();
        symlink(dir.join("1.md"), dir.join("3.md")).unwrap();
        std::fs::hard_link(&outside, dir.join("4.md")).unwrap();
        let db = root.join("memory.engine");
        for dry_run in [true, false] {
            let report = run(&db, &dir, dry_run).unwrap();
            assert_eq!((report.files, report.inserted), (4, 1), "dry_run={dry_run}");
            let reasons = refused(&report);
            assert_eq!(
                reasons.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
                ["2.md", "3.md", "4.md"],
                "dry_run={dry_run}"
            );
            assert!(reasons.iter().all(|r| !r.1.contains("outside")));
        }
        let store_dir = crate::db::artifacts::dir_beside(&db).unwrap();
        let mut ids = Vec::new();
        SqliteArtifacts::open(&store_dir)
            .unwrap()
            .scan(&mut |r| {
                ids.push(r.source_id);
                Ok(())
            })
            .unwrap();
        assert_eq!(ids, ["1903167596"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_swapped_after_the_listing_is_refused() {
        let root = scratch("swap");
        let dir = root.join("in");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("1.md"), PAGE).unwrap();
        let listed = markdown_files(&dir).unwrap();
        let (path, meta) = &listed[0];
        std::fs::remove_file(path).unwrap();
        std::os::unix::fs::symlink(root.join("outside.md"), path).unwrap();
        std::fs::write(root.join("outside.md"), OUTSIDE).unwrap();
        let e = read_entry(path, meta).unwrap_err();
        assert!(e.0.contains("changed while it was read"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn the_listed_file_moved_out_and_linked_back_is_refused() {
        let root = scratch("moved");
        let dir = root.join("in");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("1.md"), PAGE).unwrap();
        let listed = markdown_files(&dir).unwrap();
        let (path, meta) = &listed[0];
        let moved = root.join("moved.md");
        std::fs::rename(path, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, path).unwrap();
        let e = read_entry(path, meta).unwrap_err();
        assert!(e.0.contains("changed while it was read"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_store_from_before_published_at_is_refused_before_any_write() {
        let root = scratch("older");
        let dir = root.join("in");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("1.md"), PAGE).unwrap();
        let db = root.join("memory.engine");
        let store_dir = crate::db::artifacts::dir_beside(&db).unwrap();
        std::fs::create_dir_all(&store_dir).unwrap();
        rusqlite::Connection::open(store_dir.join(crate::db::sqlite::ARTIFACTS_FILE))
            .unwrap()
            .execute_batch(crate::db::sqlite::OLDER_ARTIFACTS_TABLE)
            .unwrap();
        let e = run(&db, &dir, false).unwrap_err();
        assert!(e.to_string().contains("published_at"), "{e}");
        assert!(!store_dir.join("blobs").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(unix))]
    #[test]
    fn off_unix_ingest_refuses_before_reading_or_creating_anything() {
        let root = scratch("unconfined");
        std::fs::write(root.join("1.md"), PAGE).unwrap();
        let db = root.join("memory.engine");
        for dry_run in [true, false] {
            let e = run(&db, &root, dry_run).unwrap_err();
            assert!(e.to_string().contains("only on Unix"), "{e}");
        }
        assert!(!crate::db::artifacts::dir_beside(&db).unwrap().exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
