//! Distil stored artifacts into `research` memories (Mill Board #1311 step
//! 2, D197, D198).
//!
//! Each clipped page in the artifact store (`crate::db::artifacts`) is sent
//! to a [`Distiller`] (the local model in production, `crate::wiki_llm`)
//! for a summary and a few atomic facts. They are written as ordinary
//! memories in category [`CATEGORY`], each carrying the provenance link
//! `metadata.source_artifact` back to the version it came from, and
//! `metadata.occurred_at` from the page's published date. Search, the
//! brief, the wiki and topic assignment then treat them like any memory.
//!
//! Resumable without new state (D198): the summary's id is derived from the
//! artifact version's id, so a version is done when that memory exists.
//! One artifact's memories are written in one transaction, so a crash never
//! leaves a page half distilled. Runs are manual and bounded to
//! [`MAX_LIMIT`] artifacts (D16), and hold the model slot the wiki compile
//! uses, so the two never share the single local model.

use crate::blobs::content_key;
use crate::db::artifacts::{ArtifactLog, ArtifactRecord, ArtifactStore};
use crate::db::memories::Memories;
use crate::db::queries::{PreparedAdd, Review};
use crate::db::{Database, Store};
use crate::kinds::StructuredFields;
use crate::models::MemoryAddInput;
use crate::source_artifact::METADATA_KEY;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The category every distilled memory is written in (D197).
pub const CATEGORY: &str = "research";
/// The `source` of every distilled memory.
pub const SOURCE: &str = "distill";
/// Most artifacts one run takes, as the dashboard's compile runs (#376).
pub const MAX_LIMIT: usize = 20;
/// Artifacts a run takes when it names no limit (the CLI and the dashboard).
pub const DEFAULT_LIMIT: usize = 5;
/// Characters of a page sent to the model. A longer page is cut here, and
/// its memories say so (`metadata.distill.truncated`), as #743 requires of
/// anything built from part of a source.
pub const BODY_BUDGET: usize = 40_000;
/// Characters of a title, url or refusal reason sent to the model; the
/// stored artifact keeps them whole.
pub const MAX_LINE: usize = 1_000;
/// Longest summary accepted, in characters.
pub const MAX_SUMMARY: usize = 2_000;
/// Most facts accepted for one page.
pub const MAX_FACTS: usize = 12;
/// Longest fact accepted, in characters.
pub const MAX_FACT: usize = 500;

/// What the distiller is asked to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistillRequest<'a> {
    /// Cut to [`MAX_LINE`] characters, as are `url` and `feedback`.
    pub title: Option<&'a str>,
    pub url: Option<&'a str>,
    /// The page, cut to [`BODY_BUDGET`] characters.
    pub body: &'a str,
    /// Whether `body` was cut.
    pub truncated: bool,
    /// Why the previous answer was refused, on the one retry.
    pub feedback: Option<&'a str>,
}

/// A distiller's answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Distilled {
    pub summary: String,
    pub facts: Vec<String>,
}

/// Reads one page and answers with a summary and facts. The port the model
/// sits behind.
pub trait Distiller {
    /// # Errors
    ///
    /// Why no answer came: a transport error, a timeout, a reply cut off at
    /// the token limit, or an answer that is not `{summary, facts}`.
    fn distill(&self, request: &DistillRequest<'_>) -> Result<Distilled, String>;
}

/// What a run did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistillReport {
    pub dry_run: bool,
    /// Artifact versions not yet distilled before the run.
    pub pending: usize,
    /// Versions distilled by this run (on a dry run: the ones it would take).
    pub distilled: Vec<DistilledArtifact>,
    /// Versions whose answer was refused twice; they stay pending.
    pub failed: Vec<FailedArtifact>,
}

/// One version a run distilled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistilledArtifact {
    pub artifact_id: String,
    pub title: Option<String>,
    /// Memory ids written, summary first; empty on a dry run.
    pub memories: Vec<String>,
    pub truncated: bool,
}

/// One version a run could not distil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedArtifact {
    pub artifact_id: String,
    pub reason: String,
}

/// The memory id of the summary of artifact version `artifact_id`, and of
/// its fact `n` (from 1). Derived, so a rerun finds what is done and a
/// retried write cannot duplicate.
pub fn memory_id(artifact_id: &str, n: usize) -> String {
    let key = content_key(format!("distill:{artifact_id}:{n}").as_bytes());
    format!("mem_{}", &key[..32])
}

/// Whether `artifact_id` has been distilled: its summary memory exists.
fn is_done(store: &Store<'_>, artifact_id: &str) -> crate::db::Result<bool> {
    Memories::new(store).exists(&memory_id(artifact_id, 0))
}

/// `text` cut to `max` characters, and whether it was cut.
fn cut(text: &str, max: usize) -> (&str, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (&text[..at], true),
        None => (text, false),
    }
}

/// `body` cut to [`BODY_BUDGET`] characters, and whether it was cut.
fn within_budget(body: &str) -> (&str, bool) {
    cut(body, BODY_BUDGET)
}

/// A title, url or refusal reason cut to [`MAX_LINE`] characters, so the
/// whole prompt stays within [`BODY_BUDGET`] plus a few short lines.
fn line(text: &str) -> &str {
    cut(text, MAX_LINE).0
}

/// The length guards an answer must pass (trimmed in place).
fn check(answer: &mut Distilled) -> Result<(), String> {
    answer.summary = answer.summary.trim().to_string();
    answer.facts = answer
        .facts
        .iter()
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    if answer.summary.is_empty() {
        return Err("the summary is empty".into());
    }
    if answer.summary.chars().count() > MAX_SUMMARY {
        return Err(format!("the summary is over {MAX_SUMMARY} characters"));
    }
    if answer.facts.is_empty() || answer.facts.len() > MAX_FACTS {
        return Err(format!("give between 1 and {MAX_FACTS} facts"));
    }
    if answer.facts.iter().any(|f| f.chars().count() > MAX_FACT) {
        return Err(format!("a fact is over {MAX_FACT} characters"));
    }
    Ok(())
}

/// Ask once, and once more with the refusal as feedback.
fn ask(distiller: &dyn Distiller, request: &DistillRequest<'_>) -> Result<Distilled, String> {
    let first = distiller
        .distill(request)
        .and_then(|mut a| check(&mut a).map(|()| a));
    let reason = match first {
        Ok(answer) => return Ok(answer),
        Err(reason) => reason,
    };
    let retry = DistillRequest {
        feedback: Some(line(&reason)),
        ..request.clone()
    };
    distiller
        .distill(&retry)
        .and_then(|mut a| check(&mut a).map(|()| a))
        .map_err(|again| format!("{again} (first answer: {reason})"))
}

/// Run over the artifact store beside `db`: distil up to `limit` (1 to
/// [`MAX_LIMIT`]) pending versions, oldest first. A dry run lists them and
/// calls no model. A version whose answer is refused twice is reported and
/// left pending; the run goes on to the next.
///
/// Takes the database, not a store handle, as the wiki compile does: no
/// handle (which holds the database lock) is held while the model runs.
///
/// # Errors
///
/// When `limit` is out of range, there is no artifact store beside `db`,
/// or a store read or write fails.
pub fn run<S: ArtifactStore>(
    db: &Database,
    log: &ArtifactLog<S>,
    distiller: &dyn Distiller,
    limit: usize,
    dry_run: bool,
) -> Result<DistillReport, String> {
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(format!("limit must be 1 to {MAX_LIMIT}"));
    }
    let candidates = pending(db, log)?;
    let mut report = DistillReport {
        dry_run,
        pending: candidates.len(),
        ..DistillReport::default()
    };
    for record in candidates.into_iter().take(limit) {
        if dry_run {
            report.distilled.push(DistilledArtifact {
                artifact_id: record.id.clone(),
                title: record.title.clone(),
                memories: Vec::new(),
                truncated: record.body_bytes as usize > BODY_BUDGET,
            });
            continue;
        }
        match distil_one(db, log, distiller, &record)? {
            Ok(done) => report.distilled.push(done),
            Err(reason) => report.failed.push(FailedArtifact {
                artifact_id: record.id,
                reason,
            }),
        }
    }
    Ok(report)
}

/// Every version not yet distilled, oldest first (ties by id).
fn pending<S: ArtifactStore>(
    db: &Database,
    log: &ArtifactLog<S>,
) -> Result<Vec<ArtifactRecord>, String> {
    let store = db.store();
    let mut out = Vec::new();
    log.store()
        .scan(&mut |record| {
            if !is_done(&store, &record.id)? {
                out.push(record);
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Distil one version: `Ok(Err(reason))` when the model's answer was
/// refused twice, which writes nothing.
fn distil_one<S: ArtifactStore>(
    db: &Database,
    log: &ArtifactLog<S>,
    distiller: &dyn Distiller,
    record: &ArtifactRecord,
) -> Result<Result<DistilledArtifact, String>, String> {
    let body = log.body(record).map_err(|e| e.to_string())?;
    let (body, truncated) = within_budget(&body);
    let request = DistillRequest {
        title: record.title.as_deref().map(line),
        url: record.url.as_deref().map(line),
        body,
        truncated,
        feedback: None,
    };
    let answer = match ask(distiller, &request) {
        Ok(answer) => answer,
        Err(reason) => return Ok(Err(reason)),
    };
    let adds = prepare(record, &answer, truncated).map_err(|e| e.to_string())?;
    let store = db.store();
    // Checked again under the write: another run may have finished it.
    let written = store
        .transaction(|tx| -> crate::db::Result<bool> {
            if is_done(tx, &record.id)? {
                return Ok(false);
            }
            for add in &adds {
                add.write(tx, &[])?;
            }
            Ok(true)
        })
        .map_err(|e| e.to_string())?;
    if written {
        for add in &adds {
            // Embedding and topic assignment, after the commit.
            add.finish(&store).map_err(|e| e.to_string())?;
        }
    }
    Ok(Ok(DistilledArtifact {
        artifact_id: record.id.clone(),
        title: record.title.clone(),
        memories: adds.iter().map(|a| a.id().to_string()).collect(),
        truncated,
    }))
}

/// The summary and fact memories for one answer, validated and scrubbed,
/// nothing written.
fn prepare(
    record: &ArtifactRecord,
    answer: &Distilled,
    truncated: bool,
) -> crate::db::Result<Vec<PreparedAdd>> {
    let label = record
        .title
        .as_deref()
        .or(record.url.as_deref())
        .unwrap_or(&record.source_id);
    let summary = format!("{label}: {}", answer.summary);
    std::iter::once((summary, "reference"))
        .chain(answer.facts.iter().map(|f| (f.clone(), "fact")))
        .enumerate()
        .map(|(n, (content, kind))| {
            let mut metadata = json!({
                METADATA_KEY: record.link().to_value(),
                "distill": {
                    "role": if n == 0 { "summary" } else { "fact" },
                    "truncated": truncated,
                },
            });
            if let Some(url) = &record.url {
                metadata["url"] = json!(url);
            }
            if let Some(at) = &record.published_at {
                metadata["occurred_at"] = json!(at);
            }
            let input = MemoryAddInput {
                content,
                category: CATEGORY.to_string(),
                tags: tags(record),
                source: SOURCE.to_string(),
                metadata,
                ..MemoryAddInput::default()
            };
            let fields = StructuredFields {
                memory_type: Some(kind.to_string()),
                ..StructuredFields::default()
            };
            Ok(PreparedAdd::new(input, &fields, Review::Unscheduled)?
                .with_id(memory_id(&record.id, n)))
        })
        .collect()
}

/// The page's tags, then its source, each once.
fn tags(record: &ArtifactRecord) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in record.tags.iter().chain(std::iter::once(&record.source)) {
        if !out.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
            out.push(tag.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blobs::BlobStore;
    use crate::db::artifacts::NewArtifact;
    use crate::db::sqlite::SqliteArtifacts;
    use crate::source_artifact::SourceArtifact;
    use std::cell::RefCell;
    use std::path::PathBuf;

    /// Answers from a script, one per call, and records the requests.
    struct Scripted {
        answers: RefCell<Vec<Result<Distilled, String>>>,
        seen: RefCell<Vec<(bool, Option<String>)>>,
    }

    impl Scripted {
        fn new(answers: Vec<Result<Distilled, String>>) -> Self {
            Self {
                answers: RefCell::new(answers),
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl Distiller for Scripted {
        fn distill(&self, request: &DistillRequest<'_>) -> Result<Distilled, String> {
            self.seen
                .borrow_mut()
                .push((request.truncated, request.feedback.map(str::to_string)));
            self.answers.borrow_mut().remove(0)
        }
    }

    fn good() -> Result<Distilled, String> {
        Ok(Distilled {
            summary: " Printable sites matter. ".into(),
            facts: vec!["CSS has print media queries.".into(), " ".into()],
        })
    }

    struct Fixture {
        dir: PathBuf,
        db: Database,
        log: ArtifactLog<SqliteArtifacts>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(name: &str, bodies: &[&str]) -> Fixture {
        let dir = std::env::temp_dir().join(format!("distill_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut log = ArtifactLog::new(
            SqliteArtifacts::open_in_memory().unwrap(),
            BlobStore::new(dir.join("blobs")),
        );
        let tags = vec!["web".to_string()];
        for (n, body) in bodies.iter().enumerate() {
            let id = n.to_string();
            let at = format!("2026-12-01T00:00:0{n}Z");
            log.ingest(&NewArtifact {
                source: "raindrop",
                source_id: &id,
                url: Some("https://example.com/print"),
                title: Some("Websites Should Be Printable"),
                published_at: Some("2026-10-15T00:00:00Z"),
                ingested_at: &at,
                tags: &tags,
                body,
                ..NewArtifact::default()
            })
            .unwrap();
        }
        Fixture {
            dir,
            db: Database::open_in_memory().unwrap(),
            log,
        }
    }

    #[test]
    fn a_good_answer_becomes_research_memories_linked_to_the_artifact() {
        let f = fixture("good", &["# Print\n\nUse print CSS."]);
        let model = Scripted::new(vec![good()]);
        let report = run(&f.db, &f.log, &model, 5, false).unwrap();
        assert_eq!((report.pending, report.distilled.len()), (1, 1));
        let ids = &report.distilled[0].memories;
        assert_eq!(ids.len(), 2, "summary and the one non-blank fact");

        let store = f.db.store();
        let memories = Memories::new(&store).get_many(ids).unwrap();
        let summary = memories.iter().find(|m| m.id == ids[0]).unwrap();
        assert_eq!(summary.category, CATEGORY);
        assert_eq!(summary.memory_type.as_deref(), Some("reference"));
        assert_eq!(
            summary.content,
            "Websites Should Be Printable: Printable sites matter."
        );
        assert!(summary.tags.contains(&"web".to_string()));
        assert!(summary.tags.contains(&"raindrop".to_string()));
        let meta = &summary.metadata;
        assert_eq!(meta["occurred_at"], "2026-10-15T00:00:00.000000000Z");
        assert_eq!(meta["distill"]["truncated"], false);

        // Provenance round trip: memory -> link -> the stored version.
        let link = SourceArtifact::from_metadata(meta).unwrap();
        let record = f.log.resolve(&link).unwrap().unwrap();
        assert_eq!(f.log.body(&record).unwrap(), "# Print\n\nUse print CSS.");
        let fact = memories.iter().find(|m| m.id == ids[1]).unwrap();
        assert_eq!(fact.memory_type.as_deref(), Some("fact"));
        assert_eq!(fact.content, "CSS has print media queries.");
    }

    /// Card step 3: a distilled memory is found by the same search
    /// `remind_me_search` runs, filtered to `research` like any category, and
    /// its link leads back to the stored page.
    #[test]
    fn search_finds_research_memories_and_their_link_reaches_the_page() {
        let f = fixture("search", &["# Print\n\nUse print CSS."]);
        run(&f.db, &f.log, &Scripted::new(vec![good()]), 5, false).unwrap();
        let store = f.db.store();
        let input = crate::models::MemorySearchInput {
            scope: Default::default(),
            strategy: Default::default(),
            include_sensitive: false,
            include_quarantined: false,
            query: "print media queries".into(),
            category: Some(CATEGORY.into()),
            tags: None,
            limit: 10,
            token_budget: 100_000,
            response_format: Default::default(),
            include_dormant: true,
            min_vitality: 0.0,
            detail: Default::default(),
            verbose: false,
            expand_entities: false,
            include_neighbors: false,
            expand_co_retrieval: false,
            bootstrap: false,
            include_expired: true,
            min_confidence: 0.0,
            include_raw: false,
            filters: Default::default(),
            window: Default::default(),
            as_of: None,
            valid_at: None,
        };
        let found = crate::db::queries::search_with_expansions(&store, &input).unwrap();
        let hit = found
            .memories
            .iter()
            .find(|r| r.memory.content == "CSS has print media queries.")
            .expect("search finds the distilled fact");
        assert_eq!(hit.memory.category, CATEGORY);
        let link = SourceArtifact::from_metadata(&hit.memory.metadata).unwrap();
        let record = f.log.resolve(&link).unwrap().unwrap();
        assert_eq!(
            record.title.as_deref(),
            Some("Websites Should Be Printable")
        );
        assert_eq!(f.log.body(&record).unwrap(), "# Print\n\nUse print CSS.");
    }

    #[test]
    fn the_title_url_and_feedback_sent_are_bounded() {
        let long = "t".repeat(MAX_LINE * 3);
        let request = DistillRequest {
            title: Some(line(&long)),
            url: Some(line(&long)),
            body: "b",
            truncated: false,
            feedback: Some(line(&long)),
        };
        for field in [request.title, request.url, request.feedback] {
            assert_eq!(field.unwrap().chars().count(), MAX_LINE);
        }
        assert_eq!(line("short"), "short");
        assert_eq!(cut("ééé", 2), ("éé", true));
    }

    #[test]
    fn a_rerun_resumes_and_never_distils_twice() {
        let f = fixture("resume", &["one", "two"]);
        let model = Scripted::new(vec![good(), good()]);
        let first = run(&f.db, &f.log, &model, 1, false).unwrap();
        assert_eq!((first.pending, first.distilled.len()), (2, 1));
        let second = run(&f.db, &f.log, &model, 5, false).unwrap();
        assert_eq!((second.pending, second.distilled.len()), (1, 1));
        assert_ne!(
            first.distilled[0].artifact_id,
            second.distilled[0].artifact_id
        );
        let third = run(&f.db, &f.log, &model, 5, false).unwrap();
        assert_eq!((third.pending, third.distilled.len()), (0, 0));
    }

    #[test]
    fn a_refused_answer_is_retried_once_with_feedback() {
        let f = fixture("retry", &["one"]);
        let empty = Ok(Distilled {
            summary: String::new(),
            facts: vec!["x".into()],
        });
        let model = Scripted::new(vec![empty, good()]);
        let report = run(&f.db, &f.log, &model, 1, false).unwrap();
        assert_eq!(report.distilled.len(), 1);
        let seen = model.seen.borrow();
        assert_eq!(seen[0].1, None);
        assert_eq!(seen[1].1.as_deref(), Some("the summary is empty"));
    }

    #[test]
    fn a_truncated_reply_or_timeout_twice_writes_nothing_and_stays_pending() {
        let f = fixture("fail", &["one", "two"]);
        let model = Scripted::new(vec![
            Err("the wiki model ran out of tokens; raise REMIND_ME_WIKI_LLM_MAX_TOKENS".into()),
            Err("wiki model: timed out after 600s".into()),
            good(),
        ]);
        let report = run(&f.db, &f.log, &model, 5, false).unwrap();
        assert_eq!((report.failed.len(), report.distilled.len()), (1, 1));
        assert!(report.failed[0].reason.contains("timed out"));
        assert!(report.failed[0].reason.contains("ran out of tokens"));
        let store = f.db.store();
        assert!(!is_done(&store, &report.failed[0].artifact_id).unwrap());
        drop(store);
        let again = run(&f.db, &f.log, &Scripted::new(vec![]), 5, true).unwrap();
        assert_eq!(again.pending, 1);
    }

    #[test]
    fn a_long_page_is_cut_and_its_memories_say_so() {
        let long = "word ".repeat(BODY_BUDGET);
        let f = fixture("long", &[&long]);
        let model = Scripted::new(vec![good()]);
        let report = run(&f.db, &f.log, &model, 1, false).unwrap();
        assert!(report.distilled[0].truncated);
        assert!(model.seen.borrow()[0].0);
        let store = f.db.store();
        let summary = Memories::new(&store)
            .get_live(&report.distilled[0].memories[0])
            .unwrap()
            .unwrap();
        assert_eq!(summary.metadata["distill"]["truncated"], true);
    }

    #[test]
    fn a_dry_run_calls_no_model_and_writes_nothing() {
        let f = fixture("dry", &["one", "two", "three"]);
        let report = run(&f.db, &f.log, &Scripted::new(vec![]), 2, true).unwrap();
        assert!(report.dry_run);
        assert_eq!((report.pending, report.distilled.len()), (3, 2));
        assert!(report.distilled.iter().all(|d| d.memories.is_empty()));
        let again = run(&f.db, &f.log, &Scripted::new(vec![]), 2, true).unwrap();
        assert_eq!(again.pending, 3);
    }

    #[test]
    fn the_limit_is_bounded() {
        let f = fixture("limit", &["one"]);
        for bad in [0, MAX_LIMIT + 1] {
            assert!(run(&f.db, &f.log, &Scripted::new(vec![]), bad, true).is_err());
        }
    }

    #[test]
    fn guards_refuse_overlong_or_empty_answers() {
        let mut long = Distilled {
            summary: "x".repeat(MAX_SUMMARY + 1),
            facts: vec!["f".into()],
        };
        assert!(check(&mut long).is_err());
        let mut none = Distilled {
            summary: "s".into(),
            facts: vec![" ".into()],
        };
        assert!(check(&mut none).is_err());
        let mut many = Distilled {
            summary: "s".into(),
            facts: vec!["f".into(); MAX_FACTS + 1],
        };
        assert!(check(&mut many).is_err());
        let mut big_fact = Distilled {
            summary: "s".into(),
            facts: vec!["f".repeat(MAX_FACT + 1)],
        };
        assert!(check(&mut big_fact).is_err());
    }
}
