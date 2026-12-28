//! Automatic wiki compile: pending memories become pages without a person
//! carrying the brief to a model (card #747).
//!
//! A run takes the same batch a brief would ([`Wiki::pending_batch`]),
//! groups its sources by the page they belong to, has a [`WikiWriter`] write
//! each page, and marks the batch integrated through its `through` only after
//! every page is saved. A failed batch leaves the watermark where it was, so
//! the next run hands the model the same sources again.
//!
//! Everything here is policy: grouping, the guards on a rewrite and the run
//! loop. The model is behind [`WikiWriter`] (`wiki_llm` has the
//! OpenAI-compatible adapter) and the vectors behind [`Embedder`], so tests
//! drive the loop with fakes.
//!
//! Each step of a run is written to the wiki's log and to stderr as it
//! happens, so a run can be followed, and why it stopped outlives the process.
//! Those lines hold fixed text, ids, counts and (in the wiki's log only) page
//! titles: never a model server's reply or a page's text.

use crate::db::memories::CreatedMemory;
use crate::db::memories::Memories;
use crate::db::{Database, Store};
use crate::embedder::{EmbedRole, Embedder};
use crate::wiki::WikiPage;
use crate::wiki_fs::{SourceBatch, Wiki, WikiCompile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Source characters one writer call carries at most; a larger group is
/// written in consecutive calls on the same page.
pub const GROUP_CHARS: usize = 12_000;
/// Cosine a source needs to join an existing page by default.
pub const DEFAULT_MATCH: f32 = 0.55;
/// A second page also takes a source when it is this close to the best.
const SECOND_PAGE_MARGIN: f32 = 0.05;
/// A rewrite may not cut an existing page below this share of its length.
/// An update folds sources in, so a page that gets shorter has usually lost
/// something; the slack is for rewording, not for condensing.
const MIN_KEPT: f64 = 0.95;
/// Wiki roots with a compile running. Only one process opens a store (the
/// engine holds a lock for it), so an in-process set excludes every other
/// run on the same wiki, atomically and for as long as the run takes.
static RUNNING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
/// Memories a batch reads before the character budget trims it.
const BATCH_LIMIT: usize = 100;

/// One source as the writer sees it.
pub type Source = CreatedMemory;

/// What one writer call is asked to produce.
#[derive(Debug, Clone)]
pub struct PageRequest<'a> {
    /// The maintainer schema (`schema.md`).
    pub schema: &'a str,
    /// The page to update; `None` asks for a new page the writer names.
    pub page: Option<&'a WikiPage>,
    pub sources: &'a [Source],
    /// Why the writer's previous draft of this page was refused, when this
    /// is its one retry.
    pub feedback: Option<&'a str>,
}

/// A page as the writer returns it: the whole new text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageDraft {
    pub title: String,
    pub content: String,
}

/// Why a batch failed. `why` goes back to the caller and may quote a model
/// server or a page; `code` is what gets logged and may not.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refusal {
    why: String,
    code: String,
}

impl Refusal {
    fn new(code: impl Into<String>, why: String) -> Self {
        Self {
            why,
            code: code.into(),
        }
    }

    /// A reason that quotes nothing but ids and fixed text.
    fn plain(why: String) -> Self {
        Self::new(why.clone(), why)
    }
}

/// What kind of failure a writer's error is, without repeating any of it.
fn writer_code(error: &str) -> String {
    let status = error
        .split_once(" returned ")
        .and_then(|(_, rest)| rest.get(..3))
        .filter(|code| code.bytes().all(|b| b.is_ascii_digit()));
    if let Some(status) = status {
        return format!("the model server returned HTTP {status}");
    }
    const KINDS: [(&str, &str); 9] = [
        ("timed out", "the model call timed out"),
        ("cannot reach", "the model server could not be reached"),
        ("cannot resolve", "the model server's name did not resolve"),
        ("reading from", "reading the model's reply failed"),
        ("writing to", "sending to the model server failed"),
        ("ran out of tokens", "the model ran out of tokens"),
        (
            "without a JSON page",
            "the model answered without a JSON page",
        ),
        ("JSON", "the model's reply was not the expected JSON"),
        ("no message content", "the model's reply had no content"),
    ];
    KINDS
        .iter()
        .find(|(sign, _)| error.contains(sign))
        .map_or("the writer failed", |(_, kind)| kind)
        .to_string()
}

/// Writes one page from its sources. The port the model sits behind.
pub trait WikiWriter {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String>;
}

/// How a run behaves.
#[derive(Debug, Clone)]
pub struct AutoOptions {
    /// Batches to compile before stopping.
    pub max_batches: usize,
    /// Accept a rewrite that shrinks a page or drops one of its links.
    pub allow_shrink: bool,
    /// Cosine a source needs to join an existing page.
    pub match_threshold: f32,
}

impl Default for AutoOptions {
    fn default() -> Self {
        Self {
            max_batches: 5,
            allow_shrink: false,
            match_threshold: DEFAULT_MATCH,
        }
    }
}

/// What a run did.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoReport {
    /// Batches marked integrated.
    pub batches: usize,
    pub sources_integrated: usize,
    /// Titles written, in order; a page written twice appears twice.
    pub pages_written: Vec<String>,
    /// Pending sources left after the run.
    pub pending: usize,
    /// Why the run stopped early: a batch failed and was left pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
}

/// Sources bound for one page: an existing one, or a new one (`page: None`).
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub page: Option<usize>,
    pub sources: Vec<usize>,
}

/// Compile pending memories into pages until none are left, a batch fails,
/// or `max_batches` is reached. Errors are store errors; a writer or guard
/// failure stops the run and is reported in [`AutoReport::stopped`].
///
/// Takes the database, not a store handle: a handle holds the database lock
/// while it lives, and a model call can take minutes. Each store step takes
/// its own short handle, and no handle is held while the writer runs, so
/// other callers keep reading and writing in between.
pub fn run(
    wiki: &Wiki,
    db: &Database,
    writer: &dyn WikiWriter,
    embedder: Option<&dyn Embedder>,
    options: &AutoOptions,
) -> crate::db::Result<AutoReport> {
    let mut report = AutoReport::default();
    let _running = match RunGuard::take(wiki.root()) {
        Ok(guard) => guard,
        Err(refused) => {
            // `refused` can name the wiki's path and an I/O error.
            note(wiki, "not started: the wiki is claimed or unreadable");
            report.stopped = Some(refused);
            report.pending = crate::wiki_fs::pending_compile_count(&db.store())?;
            return Ok(report);
        }
    };
    note(
        wiki,
        &format!("run started, up to {} batch(es)", options.max_batches),
    );
    let ran = run_batches(wiki, db, writer, embedder, options, &mut report).and_then(|refusal| {
        let pending = crate::wiki_fs::pending_compile_count(&db.store())?;
        Ok((refusal, pending))
    });
    let (refusal, pending) = match ran {
        Ok(ran) => ran,
        Err(e) => {
            // The error itself goes to the caller, not the log.
            note(wiki, "run stopped by a store error");
            return Err(e);
        }
    };
    report.pending = pending;
    note(wiki, &outcome(&report, refusal.as_ref()));
    report.stopped = refusal.map(|r| r.why);
    Ok(report)
}

/// The log line a finished run ends on.
fn outcome(report: &AutoReport, refusal: Option<&Refusal>) -> String {
    let done = format!(
        "{} batch(es), {} source(s) marked, {} page write(s), {} pending",
        report.batches,
        report.sources_integrated,
        report.pages_written.len(),
        report.pending
    );
    match refusal {
        Some(refusal) => format!("run stopped: {} ({done})", refusal.code),
        None => format!("run finished: {done}"),
    }
}

/// Record one step of a run in the wiki's log and on stderr.
fn note(wiki: &Wiki, text: &str) {
    eprintln!("wiki compile: {text}");
    record(wiki, text);
}

/// Record one step in the wiki's log only. A log that cannot be written
/// never stops a run.
fn record(wiki: &Wiki, text: &str) {
    if let Err(e) = wiki.append_log(&format!("{}{text}", crate::wiki_fs::COMPILE_LOG_TAG)) {
        eprintln!("wiki compile: could not write the wiki log: {e}");
    }
}

fn run_batches(
    wiki: &Wiki,
    db: &Database,
    writer: &dyn WikiWriter,
    embedder: Option<&dyn Embedder>,
    options: &AutoOptions,
    report: &mut AutoReport,
) -> crate::db::Result<Option<Refusal>> {
    for number in 1..=options.max_batches {
        let Some(batch) = wiki.pending_batch(&db.store(), BATCH_LIMIT)? else {
            return Ok(None);
        };
        note(
            wiki,
            &format!(
                "batch {number} of {}: {} source(s)",
                options.max_batches,
                batch.sources.len()
            ),
        );
        let titles = match write_batch(wiki, db, writer, embedder, options, &batch.sources)? {
            Err(why) => {
                return Ok(Some(why));
            }
            Ok(titles) => titles,
        };
        report.pages_written.extend(titles.iter().cloned());
        let store = db.store();
        match mark_batch(wiki, &store, &batch, &titles)? {
            Err(why) => {
                return Ok(Some(why));
            }
            Ok(marked) => report.sources_integrated += marked,
        }
        report.batches += 1;
    }
    Ok(None)
}

/// Write every page one batch needs. `Ok(Err(_))` is a failed batch.
fn write_batch(
    wiki: &Wiki,
    db: &Database,
    writer: &dyn WikiWriter,
    embedder: Option<&dyn Embedder>,
    options: &AutoOptions,
    sources: &[Source],
) -> crate::db::Result<Result<Vec<String>, Refusal>> {
    let schema = wiki.read_schema()?;
    let pages = wiki.list_pages(&db.store())?;
    let groups = group(&pages, sources, embedder, options.match_threshold);
    let mut titles = Vec::new();
    for group in groups {
        let mut page = group.page.map(|i| pages[i].clone());
        for chunk in chunks(&group.sources, sources) {
            // No store handle is held here: this is the slow step.
            let draft = match draft_page(writer, &schema, page.as_ref(), &chunk, options) {
                Ok(draft) => draft,
                Err(why) => return Ok(Err(why)),
            };
            let store = db.store();
            if let Some(id) = hidden_source(&store, &chunk)? {
                return Ok(Err(Refusal::plain(format!(
                    "source `{id}` was flagged while its page was written"
                ))));
            }
            if let Err(why) = save_draft(wiki, &store, page.as_ref(), &draft, chunk.len(), options)?
            {
                return Ok(Err(why));
            }
            // A title is drawn from memories, so it stays out of stderr.
            eprintln!("wiki compile: wrote a page");
            record(wiki, &format!("wrote [[{}]]", draft.title));
            titles.push(draft.title.clone());
            page = wiki.read_page(&store, &draft.title)?;
        }
    }
    Ok(Ok(titles))
}

/// One page's draft, guarded. A draft the guards refuse goes back to the
/// writer once with the reason, since a model that dropped a fact usually
/// restores it when told which; a second refusal stops the batch.
fn draft_page(
    writer: &dyn WikiWriter,
    schema: &str,
    page: Option<&WikiPage>,
    sources: &[Source],
    options: &AutoOptions,
) -> Result<PageDraft, Refusal> {
    let mut feedback: Option<String> = None;
    loop {
        let request = PageRequest {
            schema,
            page,
            sources,
            feedback: feedback.as_deref(),
        };
        let draft = writer
            .write_page(&request)
            .map_err(|e| Refusal::new(writer_code(&e), format!("the writer failed: {e}")))?;
        match guard_draft(page, &draft, options.allow_shrink) {
            Ok(()) => return Ok(draft),
            Err(refused) if feedback.is_none() => feedback = Some(refused.why),
            Err(refused) => return Err(refused),
        }
    }
}

/// The first of `sources` flagged since the batch was read, so that nothing
/// drawn from it is saved.
fn hidden_source(store: &Store<'_>, sources: &[Source]) -> crate::db::Result<Option<String>> {
    let ids: Vec<String> = sources.iter().map(|s| s.id.clone()).collect();
    Ok(Memories::new(store)
        .compile_hidden(&ids)?
        .into_iter()
        .next())
}

/// Mark `batch` integrated, unless a source changed while its pages were
/// written or no saved page among `titles` cites one of them. Checked and
/// marked under the one handle `store`, so nothing changes in between.
/// Citations are checked against the pages as saved, not the drafts: a later
/// rewrite may have dropped what an earlier chunk wrote, and a foreground
/// edit may have removed it since. `Ok(Err(_))` leaves the batch pending.
fn mark_batch(
    wiki: &Wiki,
    store: &Store<'_>,
    batch: &SourceBatch,
    titles: &[String],
) -> crate::db::Result<Result<usize, Refusal>> {
    if let Some(id) = changed_source(store, &batch.sources)? {
        return Ok(Err(Refusal::plain(format!(
            "source `{id}` was edited while its pages were written"
        ))));
    }
    let mut written = String::new();
    for title in titles.iter().collect::<BTreeSet<_>>() {
        if let Some(page) = wiki.read_page(store, title)? {
            written.push_str(&page.content);
        }
    }
    if let Some(id) = uncited(&batch.sources, &written) {
        return Ok(Err(Refusal::plain(format!(
            "no page written cites source `{id}`"
        ))));
    }
    Ok(Ok(
        match wiki.compile(store, BATCH_LIMIT, true, Some(&batch.through))? {
            WikiCompile::Integrated { sources_marked, .. } => sources_marked,
            WikiCompile::Brief { .. } | WikiCompile::Noop { .. } => 0,
        },
    ))
}

/// The first source whose text changed since the batch was read. A source
/// deleted since is not a change: marking accepts it, as for a brief.
fn changed_source<'a>(
    store: &Store<'_>,
    sources: &'a [Source],
) -> crate::db::Result<Option<&'a str>> {
    for source in sources {
        let now = crate::db::queries::read_memory_by_id(store, &source.id)?;
        if now.is_some_and(|memory| memory.content != source.content) {
            return Ok(Some(&source.id));
        }
    }
    Ok(None)
}

/// Check `draft` against the page as it stands now and save it, all under
/// one store handle. `seen` is the page the writer was shown: if it changed
/// while the writer ran, saving would discard that change, so the batch
/// stops instead. A new-page draft that names an existing page is a rewrite
/// of it, and gets the same guards.
fn save_draft(
    wiki: &Wiki,
    store: &Store<'_>,
    seen: Option<&WikiPage>,
    draft: &PageDraft,
    source_count: usize,
    options: &AutoOptions,
) -> crate::db::Result<Result<(), Refusal>> {
    let current = match seen {
        Some(seen) => wiki.read_page(store, &seen.title)?,
        None => wiki.read_page(store, &draft.title)?,
    };
    if let Some(seen) = seen {
        if current.as_ref().map(|page| &page.content) != Some(&seen.content) {
            return Ok(Err(Refusal::new(
                "a page changed while it was being written",
                format!("[[{}]] changed while it was being written", seen.title),
            )));
        }
    }
    if let Err(why) = guard_draft(current.as_ref(), draft, options.allow_shrink) {
        return Ok(Err(why));
    }
    let note = format!("auto-compiled from {source_count} source(s)");
    if wiki
        .write_page(store, &draft.title, &draft.content, Some(&note))?
        .is_err()
    {
        return Ok(Err(Refusal::new(
            "the writer chose a reserved page name",
            format!("{:?} is a reserved page name", draft.title),
        )));
    }
    Ok(Ok(()))
}

/// Group sources by page. Each source joins its closest page at
/// `threshold` or above, and a second page within a small margin of it;
/// the rest gather, in order, around the first left unplaced. Without an
/// embedder, or if embedding fails, the batch is one new-page group and the
/// writer decides.
pub fn group(
    pages: &[WikiPage],
    sources: &[Source],
    embedder: Option<&dyn Embedder>,
    threshold: f32,
) -> Vec<Group> {
    let everything = || {
        vec![Group {
            page: None,
            sources: (0..sources.len()).collect(),
        }]
    };
    let Some(embedder) = embedder else {
        return everything();
    };
    let Some((page_vecs, source_vecs)) = embed_all(embedder, pages, sources) else {
        return everything();
    };

    let mut by_page: Vec<Vec<usize>> = vec![Vec::new(); pages.len()];
    let mut unplaced = Vec::new();
    for (s, vector) in source_vecs.iter().enumerate() {
        let mut scored: Vec<(usize, f32)> = page_vecs
            .iter()
            .enumerate()
            .map(|(p, page)| (p, dot(vector, page)))
            .filter(|(_, score)| *score >= threshold)
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        let Some(&(best, top)) = scored.first() else {
            unplaced.push(s);
            continue;
        };
        by_page[best].push(s);
        if let Some(&(second, score)) = scored.get(1) {
            if top - score <= SECOND_PAGE_MARGIN {
                by_page[second].push(s);
            }
        }
    }

    let mut groups: Vec<Group> = by_page
        .into_iter()
        .enumerate()
        .filter(|(_, members)| !members.is_empty())
        .map(|(p, members)| Group {
            page: Some(p),
            sources: members,
        })
        .collect();
    groups.extend(cluster(&unplaced, &source_vecs, threshold));
    groups
}

/// Gather `unplaced` sources, in order, around the first one left over.
fn cluster(unplaced: &[usize], vectors: &[Vec<f32>], threshold: f32) -> Vec<Group> {
    let mut left: Vec<usize> = unplaced.to_vec();
    let mut groups = Vec::new();
    while let Some(&seed) = left.first() {
        let (members, rest): (Vec<usize>, Vec<usize>) = left
            .iter()
            .partition(|&&s| s == seed || dot(&vectors[s], &vectors[seed]) >= threshold);
        groups.push(Group {
            page: None,
            sources: members,
        });
        left = rest;
    }
    groups
}

type Vectors = Vec<Vec<f32>>;

/// Page keys (`title` and summary) and sources, embedded in one call.
fn embed_all(
    embedder: &dyn Embedder,
    pages: &[WikiPage],
    sources: &[Source],
) -> Option<(Vectors, Vectors)> {
    let texts: Vec<String> = pages
        .iter()
        .map(|p| format!("{}\n{}", p.title, p.summary))
        .chain(sources.iter().map(|s| s.content.clone()))
        .collect();
    let mut vectors = embedder.embed(&texts, EmbedRole::Passage).ok()?;
    if vectors.len() != texts.len() {
        return None;
    }
    let source_vecs = vectors.split_off(pages.len());
    Some((vectors, source_vecs))
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A group's sources in writer calls of at most [`GROUP_CHARS`]; a source
/// longer than that goes alone, whole.
fn chunks(members: &[usize], sources: &[Source]) -> Vec<Vec<Source>> {
    let mut out: Vec<Vec<Source>> = Vec::new();
    let mut used = 0;
    for &i in members {
        let source = &sources[i];
        let size = source.content.chars().count();
        let fits = out.last().is_some_and(|c| !c.is_empty()) && used + size <= GROUP_CHARS;
        if !fits {
            out.push(Vec::new());
            used = 0;
        }
        used += size;
        if let Some(last) = out.last_mut() {
            last.push(source.clone());
        }
    }
    out
}

/// Refuse a draft that would lose what a page held: an empty page, a renamed
/// page, or, unless allowed, a page cut below [`MIN_KEPT`] of its length or
/// missing one of its `[[links]]`, headings or backticked spans. The spans
/// are the page's citations, paths, commands and names: the facts a
/// rewrite most often drops while the prose still reads well.
pub fn check_draft(
    page: Option<&WikiPage>,
    draft: &PageDraft,
    allow_shrink: bool,
) -> Result<(), String> {
    guard_draft(page, draft, allow_shrink).map_err(|refused| refused.why)
}

/// [`check_draft`], keeping the reason the log may hold.
fn guard_draft(
    page: Option<&WikiPage>,
    draft: &PageDraft,
    allow_shrink: bool,
) -> Result<(), Refusal> {
    if draft.title.trim().is_empty() || draft.content.trim().is_empty() {
        return Err(Refusal::plain("the writer returned an empty page".into()));
    }
    let Some(page) = page else {
        return Ok(());
    };
    if !draft.title.trim().eq_ignore_ascii_case(page.title.trim()) {
        return Err(Refusal::new(
            "the writer renamed a page",
            format!(
                "the writer renamed [[{}]] to [[{}]]",
                page.title, draft.title
            ),
        ));
    }
    if allow_shrink {
        return Ok(());
    }
    let before = page.content.chars().count() as f64;
    let after = draft.content.chars().count() as f64;
    if after < before * MIN_KEPT {
        let kept = 100.0 * after / before;
        return Err(Refusal::new(
            format!("a rewrite kept {kept:.0}% of a page's text"),
            format!(
                "the rewrite of [[{}]] keeps {kept:.0}% of its text",
                page.title
            ),
        ));
    }
    if let Some(link) = links(&page.content)
        .into_iter()
        .find(|link| !draft.content.contains(link.as_str()))
    {
        return Err(Refusal::new(
            "a rewrite dropped a link",
            format!("the rewrite of [[{}]] drops the link {link}", page.title),
        ));
    }
    let kept_headings: BTreeSet<&str> = headings(&draft.content).collect();
    if let Some(heading) = headings(&page.content).find(|h| !kept_headings.contains(h)) {
        return Err(Refusal::new(
            "a rewrite dropped a heading",
            format!(
                "the rewrite of [[{}]] drops the heading {heading:?}",
                page.title
            ),
        ));
    }
    if let Some(span) =
        code_spans(&page.content).find(|span| !draft.content.contains(span.as_str()))
    {
        return Err(Refusal::new(
            "a rewrite dropped a backticked detail",
            format!("the rewrite of [[{}]] drops {span}", page.title),
        ));
    }
    Ok(())
}

/// The text of every Markdown heading line in `text`.
fn headings(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|line| line.starts_with('#'))
        .map(|line| line.trim_start_matches('#').trim())
        .filter(|heading| !heading.is_empty())
}

/// Every single-line `` `...` `` span in `text`, backticks included.
fn code_spans(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().flat_map(|line| {
        let parts: Vec<&str> = line.split('`').collect();
        // Odd parts sit between two ticks, unless the last tick is unpaired.
        let closed = parts.len().saturating_sub(1) / 2 * 2;
        (1..closed)
            .step_by(2)
            .map(|i| parts[i])
            .filter(|inner| !inner.is_empty())
            .map(|inner| format!("`{inner}`"))
            .collect::<Vec<_>>()
    })
}

/// Every `[[...]]` in `text`, as written.
fn links(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        let Some(len) = rest[start..].find("]]") else {
            break;
        };
        found.push(rest[start..start + len + 2].to_string());
        rest = &rest[start + len + 2..];
    }
    found
}

/// The first source whose id appears in no written page.
fn uncited<'a>(sources: &'a [Source], written: &str) -> Option<&'a str> {
    sources
        .iter()
        .map(|s| s.id.as_str())
        .find(|id| !written.contains(id))
}

/// A running compile's claim on its wiki root, released when dropped.
pub(crate) struct RunGuard(PathBuf);

impl RunGuard {
    /// The claim on `root`, or why it was refused: another run holds the
    /// same directory, or the directory cannot be identified. A root that
    /// cannot be identified is refused, never treated as free.
    pub(crate) fn take(root: &Path) -> Result<Self, String> {
        let identity = root_identity(root)
            .map_err(|e| format!("cannot identify the wiki root {}: {e}", root.display()))?;
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if !running.insert(identity.clone()) {
            return Err("another compile is running on this wiki".to_string());
        }
        Ok(Self(identity))
    }
}

/// One name for the directory `root` is or will be, however it is spelled:
/// the nearest existing ancestor is resolved (symlinks, `.`, `..`) and the
/// components not yet created are appended. A `..` among those is refused,
/// since what it names depends on links not yet made.
fn root_identity(root: &Path) -> std::io::Result<PathBuf> {
    let absolute = std::path::absolute(root)?;
    let mut tail = Vec::new();
    let mut existing = absolute.as_path();
    while !existing.try_exists()? {
        // `file_name` is `None` for a path ending in `..`, so a `..` in the
        // missing part is refused here.
        let (Some(name), Some(parent)) = (existing.file_name(), existing.parent()) else {
            return Err(std::io::Error::other(
                "cannot resolve the part not yet created",
            ));
        };
        tail.push(name.to_os_string());
        existing = parent;
    }
    let mut identity = existing.canonicalize()?;
    identity.extend(tail.iter().rev());
    Ok(identity)
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(title: &str, content: &str) -> WikiPage {
        WikiPage {
            slug: title.to_lowercase(),
            title: title.into(),
            content: content.into(),
            summary: String::new(),
            mtime: 0.0,
            updated_at: String::new(),
        }
    }

    fn draft(title: &str, content: &str) -> PageDraft {
        PageDraft {
            title: title.into(),
            content: content.into(),
        }
    }

    #[test]
    fn a_new_page_needs_only_text() {
        assert!(check_draft(None, &draft("Rust", "text"), false).is_ok());
        assert!(check_draft(None, &draft("Rust", "  "), false).is_err());
    }

    #[test]
    fn a_rewrite_may_not_rename_shrink_or_drop_links() {
        let old = page("Rust", "Rust is a language. See [[Cargo]] and [[Clippy]].");
        assert!(check_draft(Some(&old), &draft("Go", &old.content), false)
            .unwrap_err()
            .contains("renamed"));
        assert!(check_draft(Some(&old), &draft("Rust", "Rust."), false)
            .unwrap_err()
            .contains("keeps"));
        let dropped = "Rust is a language. See [[Cargo]] and the linter, at length.";
        assert!(check_draft(Some(&old), &draft("rust", dropped), false)
            .unwrap_err()
            .contains("[[Clippy]]"));
        assert!(check_draft(Some(&old), &draft("Rust", "Rust."), true).is_ok());
    }

    #[test]
    fn a_rewrite_may_not_drop_a_heading_or_a_backticked_fact() {
        let old = page(
            "Skill",
            "# Skill\n\n## Built\nRuns `scripts/setup.sh` on port `9001` (`mem_a`).",
        );
        let reworded = "# Skill\n\n## Built\nIt runs `scripts/setup.sh`, on port `9001` (`mem_a`).";
        assert!(check_draft(Some(&old), &draft("Skill", reworded), false).is_ok());

        let no_heading = "# Skill\n\n## Done\nRuns `scripts/setup.sh` on port `9001` (`mem_a`).";
        assert!(check_draft(Some(&old), &draft("Skill", no_heading), false)
            .unwrap_err()
            .contains("\"Built\""));

        let no_port = "# Skill\n\n## Built\nRuns `scripts/setup.sh` on its own port (`mem_a`).";
        assert!(check_draft(Some(&old), &draft("Skill", no_port), false)
            .unwrap_err()
            .contains("`9001`"));
        assert!(check_draft(Some(&old), &draft("Skill", no_port), true).is_ok());
    }

    #[test]
    fn a_rewrite_may_not_get_a_tenth_shorter() {
        // The 2026-11-06 rewrite that lost three facts kept 90% of the page.
        let old = page("Rust", &"word ".repeat(100));
        let ninety = "word ".repeat(90);
        assert!(check_draft(Some(&old), &draft("Rust", &ninety), false)
            .unwrap_err()
            .contains("keeps 90%"));
        let ninety_six = "word ".repeat(96);
        assert!(check_draft(Some(&old), &draft("Rust", &ninety_six), false).is_ok());
    }

    #[test]
    fn code_spans_and_headings_are_read_per_line() {
        let text = "## A\n`x` and `y`\nan odd ` tick\n#\n`` empty";
        assert_eq!(code_spans(text).collect::<Vec<_>>(), ["`x`", "`y`"]);
        assert_eq!(headings(text).collect::<Vec<_>>(), ["A"]);
    }

    #[test]
    fn links_are_found_in_order() {
        assert_eq!(links("a [[B]] c [[D e]] [[open"), ["[[B]]", "[[D e]]"]);
    }

    fn source(id: &str, len: usize) -> Source {
        Source {
            id: id.into(),
            category: "fact".into(),
            content: "x".repeat(len),
            created_at: String::new(),
        }
    }

    #[test]
    fn chunks_respect_the_budget_and_keep_a_long_source_whole() {
        let sources = [
            source("a", 7_000),
            source("b", 7_000),
            source("c", 20_000),
            source("d", 10),
        ];
        let ids: Vec<Vec<String>> = chunks(&[0, 1, 2, 3], &sources)
            .into_iter()
            .map(|c| c.into_iter().map(|s| s.id).collect())
            .collect();
        assert_eq!(ids, [vec!["a"], vec!["b"], vec!["c"], vec!["d"]]);
        assert_eq!(chunks(&[0, 3], &sources).len(), 1);
    }

    #[test]
    fn a_wiki_root_is_claimed_by_one_run_at_a_time() {
        let root = Path::new("/tmp/rrm-claim-test");
        let first = RunGuard::take(root).unwrap();
        assert!(RunGuard::take(root).is_err());
        assert!(RunGuard::take(Path::new("/tmp/rrm-other")).is_ok());
        drop(first);
        assert!(RunGuard::take(root).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn two_spellings_of_one_root_exclude_each_other() {
        let base = std::env::temp_dir().join(format!("rrm-alias-{}", std::process::id()));
        let real = base.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let spellings = [
            (real.join("wiki"), link.join("wiki")),
            (real.join("wiki"), real.join("./sub/../wiki")),
            (real.join("new/wiki"), link.join("new/wiki")),
        ];
        std::fs::create_dir_all(real.join("wiki")).unwrap();
        std::fs::create_dir_all(real.join("sub")).unwrap();
        for (one, other) in &spellings {
            let held = RunGuard::take(one).unwrap();
            assert!(RunGuard::take(other).is_err(), "{other:?} aliases {one:?}");
            drop(held);
        }
        // What `..` names past a missing directory is unknown: refused.
        assert!(RunGuard::take(&link.join("missing/../wiki")).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn marking_rechecks_citations_against_the_pages_as_they_stand() {
        use crate::db::memories::{Memories, NewMemory};
        let root = std::env::temp_dir().join(format!("rrm-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let wiki = Wiki::new(&root);
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        Memories::new(&store)
            .insert(&NewMemory::new(
                "mem_a",
                "Rust has ownership".to_string(),
                "2026-11-05T12:00:00+00:00",
            ))
            .unwrap();
        let batch = wiki.pending_batch(&store, BATCH_LIMIT).unwrap().unwrap();
        let titles = ["Rust".to_string()];
        wiki.write_page(&store, "Rust", "Rust (`mem_a`)", None)
            .unwrap()
            .unwrap();
        // A foreground edit after the pages were written drops the citation.
        wiki.write_page(&store, "Rust", "Rust, edited", None)
            .unwrap()
            .unwrap();

        let refused = mark_batch(&wiki, &store, &batch, &titles).unwrap();

        assert_eq!(
            refused.unwrap_err().why,
            "no page written cites source `mem_a`"
        );
        assert_eq!(crate::wiki_fs::pending_compile_count(&store).unwrap(), 1);
        wiki.write_page(&store, "Rust", "Rust (`mem_a`), edited", None)
            .unwrap()
            .unwrap();
        assert_eq!(mark_batch(&wiki, &store, &batch, &titles).unwrap(), Ok(1));
        assert_eq!(crate::wiki_fs::pending_compile_count(&store).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn uncited_names_the_first_source_missing() {
        let sources = [source("mem_a", 1), source("mem_b", 1)];
        assert_eq!(uncited(&sources, "cites `mem_a`"), Some("mem_b"));
        assert_eq!(uncited(&sources, "mem_a mem_b"), None);
    }
}
