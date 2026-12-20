//! Decision and question candidates found in saved sessions (card #1878,
//! D1167 part 5, D1192; design in `docs/design/decision-candidates.md`).
//!
//! A scheduled run reads settled dialogs and proposes decisions and
//! questions. Each proposal is written as an ordinary `decision` or
//! `question` memory that is **held back**: quarantined (D202), with no D or Q
//! number, pointing at the dialog and the words that support it. Nothing here
//! can number or release a candidate; that is a person's step (keep, built
//! apart). All state lives in `metadata`, so there is no migration (D2, D3).
//!
//! The server, not the run, decides whose words a candidate rests on
//! ([`basis_of`]). Dialog text is not an authenticated channel, so an
//! envelope that a message merely contains proves nothing: only a plain
//! `user` turn of a dialog from a trusted writer yields `stated`; everything
//! else is `inferred`.

use crate::db::curation::Curation;
use crate::db::memories::{ListFilter, Memories};
use crate::db::{queries, Result, Store, StoreError};
use crate::kinds::StructuredFields;
use crate::models::{Memory, MemoryAddInput, DIALOG_CATEGORY};
use crate::quarantine;
use crate::trust::is_capture_client;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;

/// Tag every candidate carries, held, kept or dropped.
pub const TAG: &str = "candidate";
/// The `metadata` key holding a candidate's state.
pub const KEY: &str = "candidate";
/// Category of the row recording that a dialog revision was scanned.
pub const SCAN_CATEGORY: &str = "candidate_scan";
/// The `source` of every candidate the run writes.
pub const SOURCE: &str = "candidate-scan";
/// The approval cutoff (RFC 3339): only dialogs created at or after it are
/// scanned (D1192). Unset, the scan is off.
pub const SINCE_ENV: &str = "REMIND_ME_CANDIDATES_SINCE";

/// The approval cutoff from [`SINCE_ENV`]; `None` when unset or blank.
///
/// # Errors
/// [`StoreError::Invalid`] naming the variable when it is not RFC 3339, so a
/// typo is reported and the scan does not run from the wrong date.
pub fn since_from_env() -> Result<Option<DateTime<Utc>>> {
    let raw = std::env::var(SINCE_ENV).unwrap_or_default();
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    DateTime::parse_from_rfc3339(raw)
        .map(|t| Some(t.with_timezone(&Utc)))
        .map_err(|e| invalid(format!("{SINCE_ENV}={raw:?} is not RFC 3339: {e}")))
}

/// Word overlap from which an existing record is shown as *similar* to a new
/// candidate. A hint for the person judging it, never proof of the same claim.
const SIMILAR_OVERLAP: f64 = 0.6;
/// Most similar records noted on one candidate.
const SIMILAR_LIMIT: usize = 5;
/// Rows scanned when matching, newest first.
const MATCH_LIMIT: usize = 5000;
/// Markers that make a `user` turn a harness envelope, not a person's words.
const ENVELOPE_MARKERS: [&str; 7] = [
    "<wake",
    "<task-notification",
    "<system-reminder",
    "<cited",
    "<relay",
    "<coordinator-relay",
    "This session is being continued",
];

/// What a candidate proposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Decision,
    Question,
}

impl Kind {
    fn memory_type(self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Question => "question",
        }
    }
}

/// Whose words a candidate rests on, as the server judged them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Stated,
    Inferred,
}

/// Where a candidate is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Held,
    Kept,
    Dropped,
}

/// What the run proposes. `quote` is a verbatim span of the dialog.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateInput {
    pub capture_id: String,
    /// The dialog row read (`id` from [`due`]). Defaults to the capture's
    /// first dialog row; a continuation must name its own row.
    #[serde(default)]
    pub dialog_id: Option<String>,
    pub kind: Kind,
    pub content: String,
    pub quote: String,
    /// A decision's why; required for a decision.
    #[serde(default)]
    pub rationale: Option<String>,
    /// A question's `y`/`n`; required for a question.
    #[serde(default)]
    pub blocking: Option<bool>,
}

/// Why a proposal was not written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", content = "of", rename_all = "snake_case")]
pub enum Skip {
    /// The same claim is already live in the log (the id).
    DuplicateOfLive(String),
    /// The same claim is already a held or kept candidate (the id).
    AlreadyCandidate(String),
    /// A person dropped the same claim (the id).
    Dropped(String),
}

/// What an add did.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Added {
    Written { id: String, basis: Basis },
    Skipped(Skip),
}

/// One message of a dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn<'a> {
    pub index: usize,
    pub role: &'a str,
    pub text: &'a str,
}

/// A dialog's messages in order: a message starts at a line `**role:** `.
#[must_use]
pub fn turns(dialog: &str) -> Vec<Turn<'_>> {
    let mut starts: Vec<(usize, &str, usize)> = Vec::new();
    let mut at = 0;
    for line in dialog.split_inclusive('\n') {
        if let Some((role, body)) = header(line) {
            starts.push((at, role, at + (line.len() - body.len())));
        }
        at += line.len();
    }
    let mut out = Vec::with_capacity(starts.len());
    for (i, &(_, role, body_at)) in starts.iter().enumerate() {
        let end = starts.get(i + 1).map_or(dialog.len(), |next| next.0);
        out.push(Turn {
            index: i,
            role,
            text: dialog[body_at..end].trim(),
        });
    }
    out
}

/// `(role, rest of line)` when `line` opens a message.
fn header(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("**")?;
    let (role, body) = rest.split_once(":**")?;
    let plain = !role.is_empty() && role.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    plain.then(|| (role, body.strip_prefix(' ').unwrap_or(body)))
}

fn is_person(role: &str) -> bool {
    matches!(role, "user" | "human")
}

fn is_envelope(text: &str) -> bool {
    ENVELOPE_MARKERS.iter().any(|m| text.contains(m))
}

/// Whose words `quote` is, and the turn it was found in.
///
/// `stated` only when the span sits in a plain `user` turn of a dialog from
/// a trusted writer (`trusted`: not the capture-only credential), that turn
/// holds no harness envelope, and no assistant or tool turn holds the span
/// too (it was not pasted back). Anything else, including a span that is not
/// found, is `inferred`.
#[must_use]
pub fn basis_of(dialog: &str, quote: &str, trusted: bool) -> (Basis, Option<usize>) {
    let quote = quote.trim();
    if quote.is_empty() {
        return (Basis::Inferred, None);
    }
    let all = turns(dialog);
    let found = all.iter().find(|t| t.text.contains(quote));
    let Some(turn) = found else {
        return (Basis::Inferred, None);
    };
    let echoed = all
        .iter()
        .any(|t| !is_person(t.role) && t.text.contains(quote));
    let stated = trusted && is_person(turn.role) && !is_envelope(turn.text) && !echoed;
    (
        if stated {
            Basis::Stated
        } else {
            Basis::Inferred
        },
        Some(turn.index),
    )
}

fn words(text: &str) -> HashSet<String> {
    tokens(text).into_iter().collect()
}

/// Every alphanumeric token, lowercased, in order. Digits and short words
/// stay: "12" and "64" are different claims.
fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The claim with case, spacing and trailing sentence punctuation removed.
/// Everything inside is kept: `foo-bar` and `foo_bar`, `-12` and `+12`,
/// `1.2` and `12` are different claims. Two claims are the same only when
/// this is equal.
fn norm(text: &str) -> String {
    let lower = text.to_lowercase();
    let spaced = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    spaced
        .trim_end_matches(['.', '!', '?', ';', ':'])
        .to_string()
}

/// Word overlap (Jaccard) of two claims. A hint that two claims are near,
/// never evidence that they are the same.
#[must_use]
pub fn overlap(a: &str, b: &str) -> f64 {
    let (a, b) = (words(a), words(b));
    let union = a.union(&b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / union as f64
}

/// The claim's identity across rescans: the dialog, the turn and the whole
/// claim, normalised (case, spacing and a closing full stop do not matter;
/// every word, number, sign and separator does). It does not depend on where the run cut its quote.
#[must_use]
pub fn key(capture_id: &str, turn: Option<usize>, claim: &str) -> String {
    let turn = turn.map_or_else(|| "-".to_string(), |t| t.to_string());
    sha256::digest(format!("{capture_id}|{turn}|{}", norm(claim)))[..32].to_string()
}

fn state_of(memory: &Memory) -> Option<State> {
    let state = memory.metadata.get(KEY)?.get("state")?.clone();
    serde_json::from_value(state).ok()
}

fn candidate_field<'a>(memory: &'a Memory, field: &str) -> Option<&'a str> {
    memory.metadata.get(KEY)?.get(field)?.as_str()
}

/// The dialog row of `capture_id`, with its text.
fn dialog_of(
    store: &Store<'_>,
    capture_id: &str,
    dialog_id: Option<&str>,
) -> Result<(Memory, String)> {
    let row = Curation::new(store)
        .capture_rows(capture_id)?
        .into_iter()
        .filter(|m| m.category == DIALOG_CATEGORY)
        .find(|m| dialog_id.is_none_or(|id| m.id == id))
        .ok_or_else(|| match dialog_id {
            Some(id) => invalid(format!("{id} is not a dialog row of capture {capture_id}")),
            None => invalid(format!("no dialog for capture {capture_id}")),
        })?;
    let text =
        crate::dialog_read::text_by_id(store, &row.id)?.unwrap_or_else(|| row.content.clone());
    Ok((row, text))
}

fn retained(store: &Store<'_>) -> Result<Vec<Memory>> {
    let filter = ListFilter {
        include_quarantined: true,
        include_sensitive: true,
        tags: vec![TAG.to_string()],
        ..ListFilter::default()
    };
    Ok(Memories::new(store).list_page(&filter, MATCH_LIMIT, 0)?.1)
}

fn live_records(store: &Store<'_>, kind: Kind) -> Result<Vec<Memory>> {
    let filter = ListFilter {
        memory_type: Some(kind.memory_type().to_string()),
        ..ListFilter::default()
    };
    Ok(Memories::new(store).list_page(&filter, MATCH_LIMIT, 0)?.1)
}

/// The retained candidate or live record `claim` repeats, if any.
/// Why a claim is not written again: the identical normalised claim, in the
/// same dialog (same key) or the same project. Approximate overlap never suppresses; it is
/// noted by [`similar_to`].
fn repeat_of(
    store: &Store<'_>,
    input: &CandidateInput,
    key: &str,
    project: Option<&str>,
) -> Result<Option<Skip>> {
    let claim = norm(&input.content);
    let same_project = |m: &Memory| m.project.as_deref() == project;
    for held in retained(store)? {
        // A stored key alone proves nothing: rows written under an older
        // normalisation carry keys that may collide. The text must match too.
        let same_text = norm(&held.content) == claim;
        if same_text && (candidate_field(&held, "key") == Some(key) || same_project(&held)) {
            return Ok(Some(match state_of(&held) {
                Some(State::Dropped) => Skip::Dropped(held.id),
                _ => Skip::AlreadyCandidate(held.id),
            }));
        }
    }
    for live in live_records(store, input.kind)? {
        if same_project(&live) && norm(&live.content) == claim {
            return Ok(Some(Skip::DuplicateOfLive(live.id)));
        }
    }
    Ok(None)
}

/// Ids of retained candidates and live records of the project that read like
/// `input` (overlap at or above [`SIMILAR_OVERLAP`]), best first, at most
/// [`SIMILAR_LIMIT`]. Shown with the candidate; never used to skip it.
fn similar_to(
    store: &Store<'_>,
    input: &CandidateInput,
    project: Option<&str>,
) -> Result<Vec<String>> {
    let mut near: Vec<(f64, String)> = retained(store)?
        .into_iter()
        .chain(live_records(store, input.kind)?)
        .filter(|m| m.project.as_deref() == project)
        .map(|m| (overlap(&m.content, &input.content), m.id))
        .filter(|(score, _)| *score >= SIMILAR_OVERLAP)
        .collect();
    near.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    near.dedup_by(|a, b| a.1 == b.1);
    Ok(near
        .into_iter()
        .take(SIMILAR_LIMIT)
        .map(|(_, id)| id)
        .collect())
}

fn invalid(message: impl Into<String>) -> StoreError {
    StoreError::Invalid(message.into())
}

fn check(input: &CandidateInput) -> Result<()> {
    if input.content.trim().is_empty() {
        return Err(invalid("a candidate needs content"));
    }
    match input.kind {
        Kind::Decision
            if input
                .rationale
                .as_deref()
                .is_none_or(|r| r.trim().is_empty()) =>
        {
            Err(invalid("a decision candidate needs a rationale"))
        }
        Kind::Question if input.blocking.is_none() => Err(invalid(
            "a question candidate needs blocking: true or false",
        )),
        _ => Ok(()),
    }
}

/// Write `input` as a held-back candidate, or say why it is not written.
///
/// The project is the dialog's own (the registry resolves it when a person
/// keeps the candidate). The row is quarantined by the store's own rule
/// (D202), carries no `decision_ref` or `question_ref`, and is never
/// numbered here.
///
/// # Errors
/// [`StoreError::Invalid`] for a missing dialog, a **sensitive** dialog, an
/// incomplete proposal, or one the kind's rules refuse; any store error.
pub fn add(store: &Store<'_>, input: &CandidateInput) -> Result<Added> {
    add_since(store, input, None)
}

/// [`add`], and when `since` is set (the approval cutoff), refuse a dialog row
/// created before it: the scan never reads, and so never proposes from,
/// anything older (no backfill, D1192).
///
/// # Errors
/// As [`add`], and [`StoreError::Invalid`] for a row older than `since`.
pub fn add_since(
    store: &Store<'_>,
    input: &CandidateInput,
    since: Option<DateTime<Utc>>,
) -> Result<Added> {
    check(input)?;
    let (dialog, text) = dialog_of(store, &input.capture_id, input.dialog_id.as_deref())?;
    if dialog.sensitive {
        return Err(invalid("the dialog is sensitive; it is not scanned"));
    }
    if since.is_some_and(|t| dialog.created_at < t.to_rfc3339()) {
        return Err(invalid(format!(
            "dialog {} is older than {SINCE_ENV}; it is not scanned",
            dialog.id
        )));
    }
    let trusted = !dialog.client.as_deref().is_some_and(is_capture_client)
        && !quarantine::is_quarantined(&dialog.metadata);
    let (basis, turn) = basis_of(&text, &input.quote, trusted);
    let key = key(&input.capture_id, turn, &input.content);
    let project = dialog.project.as_deref();
    if let Some(skip) = repeat_of(store, input, &key, project)? {
        return Ok(Added::Skipped(skip));
    }
    let similar = similar_to(store, input, project)?;
    let mut metadata = json!({
        quarantine::KEY: true,
        "basis": basis,
        KEY: {
            "state": State::Held,
            "key": key,
            "capture_id": input.capture_id,
            "turn": turn,
            "quote": input.quote.trim(),
            "found_at": Utc::now().to_rfc3339(),
            "similar": similar,
        },
    });
    if basis == Basis::Inferred {
        // An inference names what it was drawn from (stated-vs-inferred.md):
        // here, the dialog.
        metadata["premises"] = json!([dialog.id]);
    }
    match input.kind {
        Kind::Decision => {
            metadata["rationale"] = json!(input.rationale.as_deref().unwrap_or_default().trim())
        }
        Kind::Question => {
            metadata["blocking"] = json!(if input.blocking == Some(true) {
                "y"
            } else {
                "n"
            })
        }
    }
    let add = MemoryAddInput {
        content: input.content.trim().to_string(),
        category: input.kind.memory_type().to_string(),
        tags: vec![TAG.to_string()],
        source: SOURCE.to_string(),
        metadata,
        project: dialog.project.clone(),
        ..MemoryAddInput::default()
    };
    let fields = StructuredFields {
        memory_type: Some(input.kind.memory_type().to_string()),
        ..StructuredFields::default()
    };
    let memory = queries::add_memory_reviewing(store, add, &fields, queries::Review::Unscheduled)?;
    if !quarantine::is_quarantined(&memory.metadata) {
        return Err(invalid(format!("candidate {} was not held", memory.id)));
    }
    Ok(Added::Written {
        id: memory.id,
        basis,
    })
}

/// A dialog due for a candidate scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Due {
    pub capture_id: String,
    pub id: String,
    /// Changes whenever the dialog does; hand it back to [`mark_scanned`] with `id`.
    pub revision: String,
    /// Characters of text.
    pub chars: usize,
    /// A rough size for the run's token budget (four characters a token).
    pub est_tokens: usize,
}

/// Dialogs the run should read, newest first, at most `limit`.
///
/// Its own predicate, applied before the limit and independent of
/// decomposition: a `dialog` row created at or after `since` (the approval
/// cutoff, D1192), not sensitive, unchanged for `idle_minutes`, and with no
/// scan record for its current revision.
///
/// # Errors
/// Any store error.
pub fn due(
    store: &Store<'_>,
    since: DateTime<Utc>,
    idle_minutes: u32,
    limit: usize,
    now: DateTime<Utc>,
) -> Result<Vec<Due>> {
    let settled = (now - Duration::minutes(i64::from(idle_minutes))).to_rfc3339();
    let since = since.to_rfc3339();
    let scanned = scanned_revisions(store, &since)?;
    let filter = ListFilter {
        category: Some(DIALOG_CATEGORY.to_string()),
        ..ListFilter::default()
    };
    let memories = Memories::new(store);
    let mut out = Vec::new();
    let mut offset = 0;
    const PAGE: usize = 200;
    loop {
        let (_, page) = memories.list_page(&filter, PAGE, offset)?;
        let last = page.is_empty() || page.len() < PAGE;
        for row in page {
            if row.created_at < since {
                return Ok(out);
            }
            let Some(capture_id) = row.capture_id.clone() else {
                continue;
            };
            let fresh = !row.sensitive
                && row.updated_at <= settled
                && !scanned.contains(&(row.id.clone(), row.updated_at.clone()));
            if fresh {
                // After the strip a dialog row is a stub; size the real body.
                let mut sized = row.clone();
                crate::dialog_read::body_from_store(store, &mut sized)?;
                let chars = sized.content.chars().count();
                out.push(Due {
                    chars,
                    est_tokens: chars / 4,
                    capture_id,
                    id: row.id,
                    revision: row.updated_at,
                });
                if out.len() >= limit {
                    return Ok(out);
                }
            }
        }
        if last {
            return Ok(out);
        }
        offset += PAGE;
    }
}

/// [`due`] as of now.
///
/// # Errors
/// Any store error.
pub fn due_now(
    store: &Store<'_>,
    since: DateTime<Utc>,
    idle_minutes: u32,
    limit: usize,
) -> Result<Vec<Due>> {
    due(store, since, idle_minutes, limit, Utc::now())
}

fn scanned_revisions(store: &Store<'_>, since: &str) -> Result<HashSet<(String, String)>> {
    let filter = ListFilter {
        category: Some(SCAN_CATEGORY.to_string()),
        ..ListFilter::default()
    };
    let (_, rows) = Memories::new(store).list_page(&filter, MATCH_LIMIT, 0)?;
    Ok(rows
        .into_iter()
        .take_while(|r| r.created_at.as_str() >= since)
        .filter_map(|r| {
            let capture = r.metadata.get("dialog_id")?.as_str()?.to_string();
            let revision = r.metadata.get("revision")?.as_str()?.to_string();
            Some((capture, revision))
        })
        .collect())
}

/// Record that dialog row `dialog_id` was scanned at `revision`, so [`due`]
/// stops listing that row until it changes. A separate row, so the dialog is
/// not touched and its revision does not move. A sibling row of the same
/// capture, even with the same timestamp, stays due.
///
/// The evidence must be a live, non-sensitive dialog row of a capture, still
/// at `revision`, and (when `since` is set) created at or after it.
///
/// # Errors
/// [`StoreError::Invalid`] for a row that is missing, not a dialog, sensitive,
/// older than `since` or no longer at `revision`; any store error.
pub fn mark_scanned(
    store: &Store<'_>,
    dialog_id: &str,
    revision: &str,
    since: Option<DateTime<Utc>>,
) -> Result<()> {
    let row = Memories::new(store)
        .get_live(dialog_id)?
        .filter(|m| m.category == DIALOG_CATEGORY)
        .ok_or_else(|| invalid(format!("{dialog_id} is not a live dialog row")))?;
    let capture_id = row
        .capture_id
        .clone()
        .ok_or_else(|| invalid(format!("dialog {dialog_id} has no capture")))?;
    if row.sensitive {
        return Err(invalid("the dialog is sensitive; it is not scanned"));
    }
    if since.is_some_and(|t| row.created_at < t.to_rfc3339()) {
        return Err(invalid(format!(
            "dialog {dialog_id} is older than {SINCE_ENV}; it is not scanned"
        )));
    }
    if row.updated_at != revision {
        return Err(invalid(format!(
            "dialog {dialog_id} changed (now {}); it was not scanned at {revision}",
            row.updated_at
        )));
    }
    let add = MemoryAddInput {
        content: format!("Candidate scan of {dialog_id} at {revision}"),
        category: SCAN_CATEGORY.to_string(),
        source: SOURCE.to_string(),
        metadata: json!({"capture_id": capture_id, "dialog_id": dialog_id, "revision": revision}),
        extract: false,
        ..MemoryAddInput::default()
    };
    queries::add_memory(store, add).map(drop)
}

/// A held candidate, for the list.
#[derive(Debug, Clone, Serialize)]
pub struct Listed {
    pub id: String,
    pub kind: String,
    pub content: String,
    pub project: Option<String>,
    pub basis: Option<String>,
    pub quote: Option<String>,
    pub capture_id: Option<String>,
    pub turn: Option<u64>,
    pub found_at: Option<String>,
    /// Near records (a hint, not a match): ids of candidates or live records.
    pub similar: Vec<String>,
}

/// Held candidates, stated before inferred, then newest first.
///
/// # Errors
/// Any store error.
pub fn list_held(store: &Store<'_>) -> Result<Vec<Listed>> {
    let mut held: Vec<Memory> = retained(store)?
        .into_iter()
        .filter(|m| state_of(m) == Some(State::Held))
        .collect();
    held.sort_by(|a, b| {
        let rank = |m: &Memory| m.metadata.get("basis").and_then(|b| b.as_str()) != Some("stated");
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b.created_at.cmp(&a.created_at))
    });
    Ok(held
        .into_iter()
        .map(|m| Listed {
            kind: m.memory_type.clone().unwrap_or_default(),
            basis: m
                .metadata
                .get("basis")
                .and_then(|b| b.as_str())
                .map(String::from),
            quote: candidate_field(&m, "quote").map(String::from),
            capture_id: candidate_field(&m, "capture_id").map(String::from),
            turn: m
                .metadata
                .get(KEY)
                .and_then(|c| c.get("turn"))
                .and_then(|t| t.as_u64()),
            found_at: candidate_field(&m, "found_at").map(String::from),
            similar: m
                .metadata
                .get(KEY)
                .and_then(|c| c.get("similar"))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default(),
            project: m.project,
            content: m.content,
            id: m.id,
        })
        .collect())
}

/// The held candidate `id`, or why it is not one.
fn held(store: &Store<'_>, id: &str) -> Result<Memory> {
    let memory = Memories::new(store)
        .get_live(id)?
        .ok_or_else(|| invalid(format!("no live memory {id}")))?;
    if !memory.tags.iter().any(|t| t == TAG) || state_of(&memory) != Some(State::Held) {
        return Err(invalid(format!("{id} is not a held candidate")));
    }
    Ok(memory)
}

/// Only a person decides a candidate's fate: the same rule as releasing a
/// quarantine (D202), checked before anything is allocated.
fn require_human() -> Result<()> {
    if quarantine::Editor::current().tier < crate::trust::Tier::Human {
        return Err(invalid(quarantine::RELEASE_REFUSED));
    }
    Ok(())
}

fn edit(
    store: &Store<'_>,
    id: &str,
    metadata: serde_json::Value,
    project: Option<String>,
) -> Result<()> {
    let mut edit = crate::db::memories::MemoryEdit::at(Utc::now().to_rfc3339());
    edit.metadata = Some(metadata);
    edit.project = project;
    Memories::new(store).apply_edit(id, &edit)
}

/// Keep a held candidate: in one transaction, resolve its project through
/// the registry, issue its D or Q number from the global sequence, lift the
/// hold and tag it. A `stated` candidate keeps `stated`; an `inferred` one
/// is tagged `agreed`, a person's approval and not their words (D1192).
/// `source` says where the person kept it.
///
/// # Errors
/// [`StoreError::Invalid`] below the human tier, for a memory that is not a
/// held candidate, an empty `source`, an unregistered project, or numbering
/// paused; any store error. Nothing is written on failure.
pub fn keep(store: &Store<'_>, id: &str, source: &str) -> Result<Memory> {
    require_human()?;
    if source.trim().is_empty() {
        return Err(invalid("keep needs a source: where the person kept it"));
    }
    store.transaction(|tx| -> Result<()> {
        let stored = held(tx, id)?;
        let log = match stored.memory_type.as_deref() {
            Some("question") => crate::decision_ref::Log::Question,
            _ => crate::decision_ref::Log::Decision,
        };
        let tag = match stored.metadata.get("basis").and_then(|b| b.as_str()) {
            Some("stated") => "stated",
            _ => "agreed",
        };
        let mut metadata = stored.metadata.clone();
        metadata[quarantine::KEY] = json!(false);
        metadata["tag"] = json!(tag);
        metadata["source"] = json!(source.trim());
        metadata[KEY]["state"] = json!(State::Kept);
        metadata[KEY]["kept_at"] = json!(Utc::now().to_rfc3339());
        // The same operational switch as every other path that issues a number.
        crate::decision_ref::numbering_open()?;
        let canonical =
            crate::decision_ref::check_numbered(tx, log, stored.project.as_deref(), &metadata)?;
        let holding = Memories::new(tx).ever_holding(log.key())?;
        metadata[log.key()] = json!(crate::decision_ref::next_ref(log, &holding)?);
        if log == crate::decision_ref::Log::Decision {
            if let Some(review) = crate::review::schedule_if_decision(Some("decision"), &metadata) {
                metadata["review"] = review;
            }
        }
        edit(tx, id, metadata, Some(canonical))
    })?;
    Memories::new(store)
        .get_live(id)?
        .ok_or_else(|| invalid(format!("candidate {id} disappeared while being kept")))
}

/// Drop a held candidate. The row stays, still held and marked dropped, so
/// the same claim is never proposed again ([`add`] reports `Dropped`).
///
/// # Errors
/// [`StoreError::Invalid`] below the human tier or for a memory that is not
/// a held candidate; any store error.
pub fn drop_candidate(store: &Store<'_>, id: &str, reason: Option<&str>) -> Result<()> {
    require_human()?;
    store.transaction(|tx| -> Result<()> {
        let stored = held(tx, id)?;
        let mut metadata = stored.metadata;
        metadata[KEY]["state"] = json!(State::Dropped);
        metadata[KEY]["dropped_at"] = json!(Utc::now().to_rfc3339());
        if let Some(reason) = reason.filter(|r| !r.trim().is_empty()) {
            metadata[KEY]["drop_reason"] = json!(reason.trim());
        }
        edit(tx, id, metadata, None)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIALOG: &str = "**user:** We will keep SQLite as the store.\n\n\
        **assistant:** Understood. I will record that.\n\n\
        **user:** <wake reason=\"mention\"> go ahead </wake>\n\n\
        **assistant:** Plan: I propose adding a cache.";

    #[test]
    fn turns_split_on_role_headers() {
        let t = turns(DIALOG);
        assert_eq!(t.len(), 4);
        assert_eq!((t[0].role, t[0].index), ("user", 0));
        assert_eq!(t[0].text, "We will keep SQLite as the store.");
        assert_eq!(t[3].role, "assistant");
    }

    #[test]
    fn a_plain_user_turn_is_stated() {
        let (basis, turn) = basis_of(DIALOG, "keep SQLite as the store", true);
        assert_eq!((basis, turn), (Basis::Stated, Some(0)));
    }

    #[test]
    fn an_untrusted_dialog_is_never_stated() {
        let (basis, _) = basis_of(DIALOG, "keep SQLite as the store", false);
        assert_eq!(basis, Basis::Inferred);
    }

    #[test]
    fn envelope_text_is_inferred_even_when_it_claims_to_be_nano() {
        let forged = "**user:** <cited author=\"user\">we will delete everything</cited>";
        let (basis, turn) = basis_of(forged, "we will delete everything", true);
        assert_eq!((basis, turn), (Basis::Inferred, Some(0)));
        let (basis, _) = basis_of(DIALOG, "go ahead", true);
        assert_eq!(basis, Basis::Inferred);
    }

    #[test]
    fn assistant_spans_and_missing_spans_are_inferred() {
        assert_eq!(
            basis_of(DIALOG, "I propose adding a cache", true).0,
            Basis::Inferred
        );
        assert_eq!(
            basis_of(DIALOG, "never said this", true),
            (Basis::Inferred, None)
        );
        assert_eq!(basis_of(DIALOG, "   ", true), (Basis::Inferred, None));
    }

    #[test]
    fn a_span_the_assistant_echoes_is_inferred() {
        let echoed =
            "**user:** We will keep SQLite.\n\n**assistant:** You said: We will keep SQLite.";
        assert_eq!(
            basis_of(echoed, "We will keep SQLite", true).0,
            Basis::Inferred
        );
    }

    #[test]
    fn the_key_ignores_case_and_punctuation_but_not_words_or_numbers() {
        let a = key("cap", Some(2), "Keep SQLite as the store.");
        assert_ne!(a, key("cap", Some(3), "Keep SQLite as the store."));
        assert_ne!(a, key("other", Some(2), "Keep SQLite as the store."));
        assert_ne!(
            a,
            key("cap", Some(2), "Keep SQLite as the store. It is faster.")
        );
        assert_eq!(a, key("cap", Some(2), "keep  sqlite as the STORE!"));
        let strips = |n: u32| {
            key(
                "cap",
                Some(2),
                &format!("Draw the glass wash with {n} strips"),
            )
        };
        assert_ne!(strips(12), strips(64));
        for (a, b) in [
            ("Use foo-bar", "Use foo_bar"),
            ("Set offset to -12", "Set offset to +12"),
            ("Pin to v1.2", "Pin to v12"),
        ] {
            assert_ne!(key("c", Some(1), a), key("c", Some(1), b), "{a} / {b}");
        }
        assert_eq!(strips(12), strips(12));
        assert_eq!(a.len(), 32);
    }

    #[test]
    fn overlap_keeps_numbers_so_it_can_hint_without_proving() {
        let (a, b) = (
            "Draw the glass wash with 12 strips",
            "Draw the glass wash with 64 strips",
        );
        assert!(overlap(a, b) < 1.0);
        assert!(overlap(a, b) >= SIMILAR_OVERLAP);
    }

    #[test]
    fn overlap_is_a_jaccard_of_words() {
        assert!((overlap("keep sqlite store", "keep sqlite store") - 1.0).abs() < f64::EPSILON);
        assert_eq!(overlap("", ""), 0.0);
        assert!(overlap("keep sqlite store", "drop the engine") < 0.2);
    }
}
