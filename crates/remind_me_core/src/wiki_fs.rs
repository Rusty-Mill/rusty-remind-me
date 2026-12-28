//! The wiki's on-disk layer: **files are the source of truth**.
//!
//! `wiki_pages`, `wiki_fts` and `wiki_links` are a cache rebuilt from the
//! directory, not a store in their own right. That inversion is the whole point
//! of the design: a wiki you can edit in any text editor, keep in git, and read
//! without the server running.
//!
//! # One writer
//!
//! [`Wiki::reconcile`] is the only path from a file into `wiki_pages`.
//! [`Wiki::write_page`] writes the file and then indexes it through the same
//! function, so there is no second route by which the index and the disk can
//! disagree. Every read path reconciles first, which is cheap — a `stat` per
//! file, re-indexing only what changed.
//!
//! # Generated pages
//!
//! `index.md`, `log.md` and `schema.md` are system pages: regenerated or
//! appended by this module, excluded from the page listing, and refused by
//! delete. They are on disk so the directory is self-describing to a human
//! reading it without any tooling.

use crate::db::memories::{CreatedMemory, Memories};
use crate::db::wiki::{PageSummary, WikiIndex};
use crate::db::Result;
use crate::db::Store;
use crate::version::{self, Expect};
use crate::wiki::{WikiDeleteOutcome, WikiPage, WikiSearchHit, RESERVED_SLUGS};
use crate::wiki_import::slugify;
use crate::wiki_lane::Track;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Environment variable naming the wiki directory.
pub const WIKI_DIR_ENV: &str = "REMIND_ME_WIKI_DIR";

pub const INDEX_FILE: &str = "index.md";
pub const LOG_FILE: &str = "log.md";
pub const SCHEMA_FILE: &str = "schema.md";

/// `wiki_meta` key holding the compile watermark: the `created_at` and id of
/// the last raw memory folded into the wiki, as the JSON array
/// `["<created_at>","<id>"]`. A value holding the timestamp alone, as written
/// before ids were added, covers every memory created at that instant.
pub const COMPILE_WATERMARK_KEY: &str = "last_compile_at";

/// `wiki_meta` key holding the furthest boundary any brief has issued, in
/// the watermark's format. Marking may not acknowledge a boundary past it.
pub const COMPILE_ISSUED_KEY: &str = "last_compile_issued";

/// Earliest timestamp, used when no compile has run.
const EPOCH: &str = "1970-01-01T00:00:00+00:00";

/// How much of the change log's end [`Wiki::compile_log`] reads.
const LOG_TAIL_BYTES: u64 = 64 * 1024;

/// The whole lines in the last `limit` bytes of `path`: a line cut by the
/// start of the window, or still being written at its end, is left out.
fn read_tail(path: &std::path::Path, limit: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(limit);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let whole = match text.split_once('\n') {
        Some((_, rest)) if start > 0 => rest,
        _ => &text,
    };
    let complete = whole.rfind('\n').map_or(0, |end| end + 1);
    Ok(whole[..complete].to_string())
}

/// What starts the text of a log entry written by an automatic compile.
pub(crate) const COMPILE_LOG_TAG: &str = "compile: ";

/// Characters of raw source text one compile brief carries. A source is
/// never cut to fit: the batch ends before the first one that would pass
/// this, and that source heads the next brief. A source longer than the
/// whole budget still comes through, alone and whole, so it cannot stall.
pub const COMPILE_BRIEF_CHARS: usize = 40_000;

/// What a reconcile pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileStats {
    /// Files newly indexed or re-indexed because they changed.
    pub indexed: usize,
    /// Index rows dropped because their file is gone.
    pub removed: usize,
    /// Content pages on disk after the pass.
    pub pages: usize,
}

/// Result of writing a page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WikiWriteOutcome {
    pub slug: String,
    pub title: String,
    pub created: bool,
    pub path: String,
    /// Titles this page links to via `[[wikilink]]`.
    pub links: Vec<String>,
    /// The written page's version, to pass as `if_version` next (#1487).
    pub version: String,
}

/// The whole wiki, concatenated.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WikiLoad {
    pub content: String,
    pub pages_included: usize,
    pub pages_omitted: usize,
    pub estimated_tokens: usize,
}

/// A compile brief, or the result of advancing the watermark.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WikiCompile {
    /// Phase one: what to synthesise. Does **not** advance the watermark.
    Brief {
        pending: usize,
        watermark: String,
        /// The last surfaced source, as `["<created_at>","<id>"]`. Marking with it
        /// integrates exactly this brief's sources, whatever changes between.
        through: String,
        brief: String,
    },
    /// Phase two: the watermark moved past the surfaced batch.
    Integrated {
        sources_marked: usize,
        watermark: String,
    },
    /// Nothing pending — reported rather than silently bumping anything.
    Noop { reason: String, watermark: String },
}

/// One brief's sources as data, for a caller that writes the pages itself
/// ([`Wiki::pending_batch`]).
#[derive(Debug, Clone)]
pub struct SourceBatch {
    /// Whole, oldest first.
    pub sources: Vec<CreatedMemory>,
    /// Pending sources the budget held back for the next batch.
    pub deferred: usize,
    /// Marks exactly these sources (`compile` with `mark_integrated`).
    pub through: String,
}

/// Rough token count. Four characters per token is the reference's estimate.
pub fn estimate_tokens(text: &str) -> usize {
    text.len() / 4
}

/// The wiki rooted at a directory.
#[derive(Debug, Clone)]
pub struct Wiki {
    root: PathBuf,
}

impl Wiki {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The configured wiki directory.
    ///
    /// `REMIND_ME_WIKI_DIR`, or `~/.remind-me/wiki` (falling back to
    /// `~/.remind_me/wiki` — underscore — if that's the only one that
    /// exists; see `db::resolve_memory_dir_child`, #228). Read at call time
    /// rather than cached so a caller can relocate it without restarting.
    pub fn from_env() -> Self {
        let root = std::env::var(WIKI_DIR_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::db::resolve_memory_dir_child("wiki"));
        Self::new(root)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn ensure_root(&self) -> Result<()> {
        std::fs::create_dir_all(&self.root).map_err(io_error)
    }

    /// On-disk path for a page, addressed by title or slug.
    pub fn page_path(&self, title_or_slug: &str) -> PathBuf {
        self.root.join(format!("{}.md", slugify(title_or_slug)))
    }

    /// Every content page on disk, keyed by slug. System pages excluded.
    fn page_files(&self) -> Vec<(String, PathBuf)> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut files: Vec<(String, PathBuf)> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
            .filter(|p| {
                !matches!(
                    p.file_name().and_then(|n| n.to_str()),
                    Some(INDEX_FILE) | Some(LOG_FILE) | Some(SCHEMA_FILE)
                )
            })
            .filter_map(|p| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| (s.to_lowercase(), p.clone()))
            })
            .collect();
        files.sort();
        files
    }

    /// Index one file into `wiki_pages` and `wiki_links`.
    ///
    /// The sole writer of those tables from disk — [`Wiki::write_page`] routes
    /// through here too, so the index cannot diverge from the file by taking a
    /// different path in.
    fn index_page(&self, store: &Store<'_>, slug: &str, path: &Path) -> Result<()> {
        let content = std::fs::read_to_string(path).map_err(io_error)?;
        let title = extract_title(&content, slug);
        let summary = extract_summary(&content);
        let mtime = mtime_of(path);

        let links = parse_wikilinks(&content);
        let wiki = WikiIndex::new(store);
        wiki.upsert(&WikiPage {
            slug: slug.to_string(),
            title,
            content,
            summary,
            mtime,
            updated_at: Utc::now().to_rfc3339(),
        })?;
        // Links are replaced wholesale: an edit that removes a `[[link]]` must
        // remove the edge, which an insert-only pass would leave behind.
        wiki.replace_links(slug, &links)
    }

    /// Bring the index in line with the directory.
    ///
    /// Re-indexes files whose modification time differs from the cached value,
    /// and drops rows whose file is gone. Cheap enough to run at the head of
    /// every read path, which is what keeps an out-of-band edit — someone
    /// changing a page in their editor — visible without any explicit sync.
    pub fn reconcile(&self, store: &Store<'_>) -> Result<ReconcileStats> {
        self.ensure_root()?;
        let files = self.page_files();

        let cached = WikiIndex::new(store).mtimes()?;

        let mut stats = ReconcileStats {
            pages: files.len(),
            ..Default::default()
        };

        for (slug, path) in &files {
            let mtime = mtime_of(path);
            // Compared exactly: a file rewritten with identical content still
            // has a new mtime and is re-indexed, which is cheaper than hashing
            // every file on every read.
            if cached.get(slug).map(|m| *m != mtime).unwrap_or(true) {
                self.index_page(store, slug, path)?;
                stats.indexed += 1;
            }
        }

        let on_disk: std::collections::HashSet<&String> =
            files.iter().map(|(slug, _)| slug).collect();
        for slug in cached.keys().filter(|s| !on_disk.contains(s)) {
            WikiIndex::new(store).remove(slug)?;
            stats.removed += 1;
        }

        Ok(stats)
    }

    /// Create or replace a page.
    ///
    /// The H1 title is normalised onto the content so the file is
    /// self-describing — someone opening it in an editor sees what it is
    /// without consulting the index.
    ///
    /// Refuses [`RESERVED_SLUGS`]: those are generated, and letting a caller
    /// overwrite `index.md` by hand would put the index permanently at odds
    /// with the pages it claims to list.
    pub fn write_page(
        &self,
        store: &Store<'_>,
        title: &str,
        content: &str,
        log_note: Option<&str>,
    ) -> Result<std::result::Result<WikiWriteOutcome, WikiDeleteOutcome>> {
        self.write_page_if(store, title, content, log_note, None)
    }

    /// [`Wiki::write_page`] with a version precondition (#1487): written
    /// only if the page's current file body still has the version `expect`
    /// names, or, for [`Expect::Absent`], only if there is no page yet.
    ///
    /// Server writers are serialised by the store handle the caller holds,
    /// so the check and the write cannot interleave with another server
    /// write. A file has no transaction, though: an edit made in an editor
    /// between the check and the rename is the one race left (pack D122).
    /// The new body is written to a temporary file and renamed over the
    /// page, so a reader never sees half a page.
    ///
    /// # Errors
    ///
    /// [`StoreError::Conflict`] when the precondition fails; nothing is
    /// written then.
    pub fn write_page_if(
        &self,
        store: &Store<'_>,
        title: &str,
        content: &str,
        log_note: Option<&str>,
        expect: Option<&Expect>,
    ) -> Result<std::result::Result<WikiWriteOutcome, WikiDeleteOutcome>> {
        // The page files are outside the store's fence: refuse before the
        // first file is touched, not after the index write fails.
        if store.is_read_only() {
            return Err(crate::db::node_mode::refusal());
        }
        let slug = slugify(title);
        if RESERVED_SLUGS.contains(&slug.as_str()) {
            return Ok(Err(WikiDeleteOutcome::Reserved));
        }
        self.ensure_root()?;

        let body = normalise_heading(title, content);
        let path = self.page_path(&slug);
        let current = self.current_version(&path)?;
        version::check(expect, current.as_deref())?;
        let created = current.is_none();
        let temp = path.with_extension("md.tmp");
        std::fs::write(&temp, &body).map_err(io_error)?;
        std::fs::rename(&temp, &path).map_err(io_error)?;

        self.index_page(store, &slug, &path)?;
        self.rebuild_index(store)?;
        self.append_log(&format!(
            "{} [[{}]]",
            if created { "created" } else { "updated" },
            title
        ))?;
        if let Some(note) = log_note.filter(|n| !n.trim().is_empty()) {
            self.append_log(&format!("  note: {}", note))?;
        }

        Ok(Ok(WikiWriteOutcome {
            version: version::of_text(&body),
            slug,
            title: title.to_string(),
            created,
            path: path.display().to_string(),
            links: parse_wikilinks(&body).into_iter().map(|(_, t)| t).collect(),
        }))
    }

    /// The version of the page file at `path`, or `None` when there is none.
    fn current_version(&self, path: &Path) -> Result<Option<String>> {
        match std::fs::read_to_string(path) {
            Ok(body) => Ok(Some(version::of_text(&body))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(e)),
        }
    }

    /// Read a page by title or slug, reconciling first.
    pub fn read_page(&self, store: &Store<'_>, title_or_slug: &str) -> Result<Option<WikiPage>> {
        self.reconcile(store)?;
        crate::wiki::get_wiki_page(store, &slugify(title_or_slug))
    }

    /// Every content page, most recently revised first.
    pub fn list_pages(&self, store: &Store<'_>) -> Result<Vec<WikiPage>> {
        self.reconcile(store)?;
        crate::wiki::list_wiki_pages(store)
    }

    /// Full-text search over the reconciled index.
    pub fn search_pages(
        &self,
        store: &Store<'_>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<WikiSearchHit>> {
        self.reconcile(store)?;
        crate::wiki::search_wiki_pages(store, query, limit)
    }

    /// Delete a page's file and its index rows.
    pub fn delete_page(&self, store: &Store<'_>, title_or_slug: &str) -> Result<WikiDeleteOutcome> {
        if store.is_read_only() {
            return Err(crate::db::node_mode::refusal());
        }
        let slug = slugify(title_or_slug);
        if RESERVED_SLUGS.contains(&slug.as_str()) {
            return Ok(WikiDeleteOutcome::Reserved);
        }
        self.reconcile(store)?;

        let path = self.page_path(&slug);
        if !path.exists() {
            return Ok(WikiDeleteOutcome::NotFound);
        }
        std::fs::remove_file(&path).map_err(io_error)?;
        WikiIndex::new(store).remove(&slug)?;

        self.rebuild_index(store)?;
        self.append_log(&format!("deleted [[{}]]", title_or_slug))?;
        Ok(WikiDeleteOutcome::Deleted)
    }

    /// Regenerate `index.md` from the current pages.
    pub fn rebuild_index(&self, store: &Store<'_>) -> Result<String> {
        if store.is_read_only() {
            return Err(crate::db::node_mode::refusal());
        }
        let rows = WikiIndex::new(store).summaries_by_title()?;

        let mut lines = vec![
            "# Wiki Index".to_string(),
            String::new(),
            format!(
                "_Auto-generated by rusty_remind_me — {} page(s). Do not edit by hand._",
                rows.len()
            ),
            String::new(),
        ];
        if rows.is_empty() {
            lines.push("_(empty)_".to_string());
        } else {
            for PageSummary { title, summary } in rows {
                let tail = if summary.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", summary)
                };
                lines.push(format!("- [[{}]]{}", title, tail));
            }
        }
        let content = format!("{}\n", lines.join("\n"));
        self.ensure_root()?;
        std::fs::write(self.root.join(INDEX_FILE), &content).map_err(io_error)?;
        Ok(content)
    }

    /// Append a timestamped entry to the append-only change log. An entry is
    /// one line, so no title or note can pose as a further entry.
    pub fn append_log(&self, note: &str) -> Result<()> {
        use std::io::Write;
        self.ensure_root()?;
        let path = self.root.join(LOG_FILE);
        if !path.exists() {
            std::fs::write(&path, "# Wiki Change Log\n\n").map_err(io_error)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .map_err(io_error)?;
        let note = note.replace(['\r', '\n'], " ");
        // One write, so two writers cannot interleave within an entry.
        let entry = format!("- {} {}\n", Utc::now().to_rfc3339(), note);
        file.write_all(entry.as_bytes()).map_err(io_error)
    }

    /// The last `limit` entries automatic compiles logged, oldest first. Only
    /// the log's end is read, so polling costs the same however long it grows.
    pub fn compile_log(&self, limit: usize) -> Result<Vec<String>> {
        let log = match read_tail(&self.root.join(LOG_FILE), LOG_TAIL_BYTES) {
            Ok(log) => log,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_error(e)),
        };
        // An entry is `- <time> <note>`.
        let mut entries: Vec<String> = log
            .lines()
            .rev()
            .filter_map(|line| {
                let (at, note) = line.strip_prefix("- ")?.split_once(' ')?;
                // A line of an old multi-line note is not an entry.
                DateTime::parse_from_rfc3339(at).ok()?;
                let text = note.strip_prefix(COMPILE_LOG_TAG)?;
                Some(format!("{at} {text}"))
            })
            .take(limit)
            .collect();
        entries.reverse();
        Ok(entries)
    }

    /// The maintainer schema, written on first use so it can be edited.
    pub fn read_schema(&self) -> Result<String> {
        self.ensure_root()?;
        let path = self.root.join(SCHEMA_FILE);
        if !path.exists() {
            std::fs::write(&path, DEFAULT_SCHEMA).map_err(io_error)?;
        }
        std::fs::read_to_string(&path).map_err(io_error)
    }

    /// Concatenate the whole wiki for direct loading into context.
    ///
    /// This is the point of having a wiki at all: instead of retrieving
    /// fragments, load the synthesised, cross-linked whole. Pages come
    /// newest-revised first until the budget is spent.
    ///
    /// **Overflow is listed by title, not silently dropped** — a caller has to
    /// be able to tell that it received part of the wiki, and what to fetch
    /// individually.
    pub fn load(
        &self,
        store: &Store<'_>,
        token_budget: usize,
        include_index: bool,
    ) -> Result<WikiLoad> {
        self.reconcile(store)?;

        let rows: Vec<(String, String, String)> = WikiIndex::new(store)
            .recent_first_then_title()?
            .into_iter()
            .map(|p| (p.title, p.content, p.summary))
            .collect();

        let mut parts: Vec<String> = Vec::new();
        if include_index {
            let mut catalogue = vec!["# Wiki Index".to_string(), String::new()];
            let mut sorted = rows.clone();
            sorted.sort_by_key(|(title, _, _)| title.to_lowercase());
            for (title, _, summary) in &sorted {
                let tail = if summary.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", summary)
                };
                catalogue.push(format!("- [[{}]]{}", title, tail));
            }
            parts.push(catalogue.join("\n"));
        }

        let mut used = parts.first().map(|p| estimate_tokens(p)).unwrap_or(0);
        let mut included = 0;
        let mut omitted_titles: Vec<String> = Vec::new();

        for (title, content, _) in &rows {
            let block = content.trim_end().to_string();
            let cost = estimate_tokens(&block);
            // At least one page always comes back, even if it alone exceeds the
            // budget — returning nothing but an index would be useless.
            if token_budget > 0 && used + cost > token_budget && included > 0 {
                omitted_titles.push(title.clone());
                continue;
            }
            parts.push(block);
            used += cost;
            included += 1;
        }

        if !omitted_titles.is_empty() {
            parts.push(format!(
                "---\n_Omitted (token budget) — load individually with \
                 `remind_me_wiki_read`: {}_",
                omitted_titles.join(", ")
            ));
        }

        Ok(WikiLoad {
            content: parts.join("\n\n---\n\n"),
            pages_included: included,
            pages_omitted: omitted_titles.len(),
            estimated_tokens: used,
        })
    }

    /// Drive the synthesis loop over raw memories.
    ///
    /// Two phases, and the default is the safe one:
    ///
    /// 1. **Brief** (`mark_integrated: false`) returns the maintainer schema,
    ///    the current page index, and up to `limit` memories written since the
    ///    watermark. **Idempotent** — calling it repeatedly never advances
    ///    anything, which is what makes it safe to re-read.
    /// 2. **Mark integrated** advances the watermark past the surfaced batch,
    ///    after the caller has written the pages. Given the brief's `through`,
    ///    it advances to exactly that source. Without one it recomputes the
    ///    batch, which an edit or delete in between can change.
    ///
    /// The new watermark is the **last surfaced row's `created_at` and id**, not the
    /// wall clock. Using "now" would skip anything written while the caller was
    /// synthesising.
    pub fn compile(
        &self,
        store: &Store<'_>,
        limit: usize,
        mark_integrated: bool,
        through: Option<&str>,
    ) -> Result<WikiCompile> {
        self.reconcile(store)?;
        if mark_integrated {
            if let Some(through) = through {
                return self.mark_through(store, through);
            }
        }
        let mut track = Track::serving(store)?;
        if mark_integrated && matches!(track, Track::Recent(_)) {
            // A recomputed batch could be another lane's than the brief's.
            return Err(invalid(
                "`mark_integrated` needs the brief's `through` while a recent lane exists"
                    .to_string(),
            ));
        }
        let watermark = track.watermark().to_string();
        let (pending, deferred) = pending_sources(store, &watermark, limit)?;

        if mark_integrated {
            let Some(last) = pending.last() else {
                return Ok(WikiCompile::Noop {
                    reason: "no pending memories to mark".to_string(),
                    watermark,
                });
            };
            return self.advance(store, track, pending.len(), &Cursor::of(last));
        }

        let Some(last) = pending.last().map(Cursor::of) else {
            let reason = match track {
                Track::Backlog { .. } => "nothing pending; every raw memory is already integrated",
                Track::Recent(_) => "nothing new in the recent lane; the older backlog is paused",
            };
            return Ok(WikiCompile::Noop {
                reason: reason.to_string(),
                watermark,
            });
        };
        track.issue(store, &last)?;
        let through = track.receipt(&last);

        let pages = crate::wiki::list_wiki_pages(store)?;
        let index = if pages.is_empty() {
            "_(the wiki is currently empty — you are bootstrapping it)_".to_string()
        } else {
            pages
                .iter()
                .map(|p| {
                    let tail = if p.summary.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", p.summary)
                    };
                    format!("- [[{}]]{}", p.title, tail)
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let sources = pending
            .iter()
            .map(
                |CreatedMemory {
                     id,
                     category,
                     content,
                     created_at,
                 }| {
                    format!("### `{}` [{}] ({})\n{}", id, category, created_at, content)
                },
            )
            .collect::<Vec<_>>()
            .join("\n\n");

        let brief = format!(
            "# Wiki Compile Brief\n\n\
             {} pending raw memory(ies) to synthesise into the wiki (watermark: `{}`).{}\n\n\
             ## Maintainer schema\n\n{}\n\n\
             ## Current wiki pages\n\n{}\n\n\
             ## Pending raw sources\n\n{}\n\n\
             ## Your task\n\n\
             1. For each source above, decide which page(s) it belongs to.\n\
             2. Create or update those pages with `remind_me_wiki_write` — distil, \
             do not paste raw text; revise existing summaries; add [[cross-links]].\n\
             3. When done, call `remind_me_wiki_compile` again with \
             `mark_integrated=true` and `through` set to `{}` to advance the watermark \
             past exactly these sources.",
            pending.len(),
            if watermark.is_empty() {
                "never"
            } else {
                &watermark
            },
            deferred_note(deferred),
            self.read_schema()?.trim(),
            index,
            sources,
            through
        );

        Ok(WikiCompile::Brief {
            pending: pending.len(),
            watermark,
            through,
            brief,
        })
    }

    /// The sources the next brief would carry, whole, with the `through`
    /// that marks exactly them: what an automatic compile writes from
    /// instead of the brief's text. `None` when nothing is pending. Like a
    /// brief it records the boundary as issued and never moves the
    /// watermark.
    pub fn pending_batch(&self, store: &Store<'_>, limit: usize) -> Result<Option<SourceBatch>> {
        self.reconcile(store)?;
        let mut track = Track::serving(store)?;
        let (sources, deferred) = pending_sources(store, track.watermark(), limit)?;
        let Some(last) = sources.last().map(Cursor::of) else {
            return Ok(None);
        };
        track.issue(store, &last)?;
        let through = track.receipt(&last);
        Ok(Some(SourceBatch {
            sources,
            deferred,
            through,
        }))
    }

    /// Advance the watermark to `through`, a boundary a brief issued,
    /// counting the sources between. A boundary already passed is a no-op;
    /// one that is malformed or past every issued brief is refused.
    fn mark_through(&self, store: &Store<'_>, through: &str) -> Result<WikiCompile> {
        let (track, boundary) = Track::of_receipt(store, through)?;
        let watermark = track.watermark().to_string();
        let from = Cursor::watermark(&watermark);
        if !boundary.is_after(&from) {
            return Ok(WikiCompile::Noop {
                reason: "that brief is already integrated".to_string(),
                watermark,
            });
        }
        if track
            .issued(store)?
            .is_none_or(|issued| boundary.is_after(&issued))
        {
            return Err(invalid(format!(
                "`through` {through:?} is past every brief issued so far"
            )));
        }
        let memories = Memories::new(store);
        let pending = memories.count_live_created_after(&from.created_at, from.id.as_deref())?;
        let beyond =
            memories.count_live_created_after(&boundary.created_at, boundary.id.as_deref())?;
        self.advance(store, track, pending.saturating_sub(beyond), &boundary)
    }

    /// Store `marked` as `track`'s position and log it.
    fn advance(
        &self,
        store: &Store<'_>,
        mut track: Track,
        sources: usize,
        marked: &Cursor,
    ) -> Result<WikiCompile> {
        let marked = marked.encode();
        track.advance(store, &marked)?;
        let lane = match track {
            Track::Backlog { .. } => "",
            Track::Recent(_) => "recent lane ",
        };
        self.append_log(&format!(
            "compiled {sources} source(s) — {lane}watermark -> {marked}"
        ))?;
        Ok(WikiCompile::Integrated {
            sources_marked: sources,
            watermark: marked,
        })
    }
}

fn invalid(why: String) -> crate::db::StoreError {
    crate::db::StoreError::Invalid(why)
}

/// A place in compile order: a source's `created_at` and id. With no id it
/// is a watermark from before ids were recorded, covering all of its instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) created_at: String,
    pub(crate) id: Option<String>,
}

impl Cursor {
    /// Just past `memory`.
    fn of(memory: &CreatedMemory) -> Self {
        Self {
            created_at: memory.created_at.clone(),
            id: Some(memory.id.clone()),
        }
    }

    /// A stored watermark: a `[created_at, id]` array, a bare timestamp
    /// (which may contain spaces), or nothing, which starts at the epoch.
    pub(crate) fn watermark(raw: &str) -> Self {
        if raw.is_empty() {
            return Self {
                created_at: EPOCH.to_string(),
                id: None,
            };
        }
        Self::boundary(raw).unwrap_or_else(|| Self {
            created_at: raw.to_string(),
            id: None,
        })
    }

    /// A boundary a brief issued, or `None` if `raw` is not one.
    fn boundary(raw: &str) -> Option<Self> {
        let (created_at, id): (String, String) = serde_json::from_str(raw).ok()?;
        Some(Self {
            created_at,
            id: Some(id),
        })
    }

    pub(crate) fn encode(&self) -> String {
        match &self.id {
            Some(id) => serde_json::json!([self.created_at, id]).to_string(),
            None => self.created_at.clone(),
        }
    }

    /// Whether this comes after `other` in (created_at, id) order.
    pub(crate) fn is_after(&self, other: &Cursor) -> bool {
        match self.created_at.cmp(&other.created_at) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => match (&self.id, &other.id) {
                (_, None) => false,
                (None, Some(_)) => true,
                (Some(ours), Some(theirs)) => ours > theirs,
            },
        }
    }
}

/// The live memories after `watermark` that fit one brief, oldest first,
/// and how many more the budget held back.
fn pending_sources(
    store: &Store<'_>,
    watermark: &str,
    limit: usize,
) -> Result<(Vec<CreatedMemory>, usize)> {
    let from = Cursor::watermark(watermark);
    let mut pending =
        Memories::new(store).live_created_after(&from.created_at, from.id.as_deref(), limit)?;
    for source in pending
        .iter_mut()
        .filter(|m| m.category == crate::models::DIALOG_CATEGORY)
    {
        if let Some(text) = crate::dialog_read::text_by_id(store, &source.id)? {
            source.content = text;
        }
    }
    let fits = fitting(&pending, COMPILE_BRIEF_CHARS);
    let deferred = pending.len() - fits;
    pending.truncate(fits);
    Ok((pending, deferred))
}

/// How many of `pending`, from the front, one brief carries whole: sources
/// are taken while their text stays within `budget` characters, and the
/// first is always taken. Brief and mark both cut here, so the watermark
/// never passes a source the brief left out.
fn fitting(pending: &[CreatedMemory], budget: usize) -> usize {
    let mut used = 0;
    for (taken, memory) in pending.iter().enumerate() {
        used += memory.content.chars().count();
        if taken > 0 && used > budget {
            return taken;
        }
    }
    pending.len()
}

/// The brief's note on sources a full budget held back, if any.
fn deferred_note(deferred: usize) -> String {
    if deferred == 0 {
        return String::new();
    }
    format!(
        " {deferred} more did not fit this brief whole; they head the next one, \
         after you mark this batch integrated."
    )
}

/// Count raw memories awaiting wiki synthesis, in both lanes.
///
/// Exactly the set [`Wiki::compile`] would surface, except uncapped, which
/// is what a status badge wants. Zero means the wiki is current with the
/// memory store. [`crate::wiki_lane::queue`] splits it by lane.
pub fn pending_compile_count(store: &Store<'_>) -> Result<usize> {
    Ok(crate::wiki_lane::queue(store)?.total())
}

/// Read a `wiki_meta` value.
pub fn get_meta(store: &Store<'_>, key: &str) -> Result<Option<String>> {
    WikiIndex::new(store).meta(key)
}

/// Write a `wiki_meta` value.
pub fn set_meta(store: &Store<'_>, key: &str, value: &str) -> Result<()> {
    WikiIndex::new(store).set_meta(key, value)
}

fn io_error(e: std::io::Error) -> crate::db::StoreError {
    crate::db::StoreError::Invalid(e.to_string())
}

fn mtime_of(path: &Path) -> f64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// A page's title: its first H1, else the humanised slug.
pub fn extract_title(content: &str, fallback: &str) -> String {
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let title = rest.trim().trim_end_matches('#').trim();
            if !title.is_empty() {
                return title.to_string();
            }
        }
    }
    fallback
        .replace('-', " ")
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A page's one-liner: its first non-heading, non-blank line.
pub fn extract_summary(content: &str) -> String {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches(['-', '*', '>', ' '])
            .trim()
            .to_string();
        if !cleaned.is_empty() {
            return cleaned.chars().take(280).collect();
        }
    }
    String::new()
}

/// Pull `[[Link]]` and `[[Link|Alias]]` targets out of content.
///
/// Returns `(slug, title)` pairs — the slug is what resolves, the title is what
/// a reader sees, so a link survives a page being renamed in casing or
/// punctuation.
pub fn parse_wikilinks(content: &str) -> Vec<(String, String)> {
    let mut links = Vec::new();
    let mut rest = content;
    while let Some(open) = rest.find("[[") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("]]") else {
            break;
        };
        let inner = &after[..close];
        if !inner.contains('[') && !inner.contains(']') {
            // `[[Target|Alias]]` links by target and displays the alias.
            let target = inner.split('|').next().unwrap_or(inner).trim();
            if !target.is_empty() {
                links.push((slugify(target), target.to_string()));
            }
        }
        rest = &after[close + 2..];
    }
    links
}

/// Put the canonical H1 at the top of the body.
fn normalise_heading(title: &str, content: &str) -> String {
    let body = content.trim_matches('\n');
    let existing = body
        .lines()
        .find(|l| l.trim_start().starts_with("# "))
        .map(|l| l.trim().trim_start_matches("# ").trim().to_string());

    match existing {
        Some(found) if found == title => format!("{}\n", body),
        Some(_) => {
            // A different H1 is replaced, not duplicated: the file's title has
            // to match the slug it is stored under or the index lies.
            let without: String = body
                .lines()
                .skip_while(|l| !l.trim_start().starts_with("# "))
                .skip(1)
                .collect::<Vec<_>>()
                .join("\n");
            format!("# {}\n\n{}\n", title, without.trim_matches('\n'))
        }
        None => format!("# {}\n\n{}\n", title, body),
    }
}

const DEFAULT_SCHEMA: &str = r#"# Wiki Maintainer Schema

How to write and revise pages in this wiki.

## Page shape

- One `# H1` matching the page title, first line.
- A one-sentence summary as the first body line — it becomes the index entry.
- Sections under `##` headings.

## Rules

- **Distil, do not paste.** A page is synthesised knowledge, not a transcript.
- **Revise in place.** Update the existing sentence rather than appending a
  contradicting one.
- **Cross-link** related pages with `[[Page Title]]`.
- **Flag contradictions** explicitly rather than silently choosing: note both
  claims and their sources.

## Generated pages

`index.md`, `log.md` and `schema.md` are maintained automatically. Do not edit
them by hand — `index.md` is regenerated on every write.
"#;
