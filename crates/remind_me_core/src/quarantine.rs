//! Quarantine: a memory held out of default reads until a person releases it
//! (card #1442, D202, D203).
//!
//! The state lives in `metadata`, not a column, so no migration (D2, D3):
//!
//! - `metadata.quarantined`: `true` while held. Any other value is refused
//!   at the write boundary, so the flag is never ambiguous.
//! - `metadata.quarantine`: the server's record, `{at, by, reason}`, plus
//!   `released_at` and `released_by` once released. A caller cannot forge
//!   it: the stored record always wins.
//!
//! Who may do what:
//!
//! - any writer may quarantine;
//! - only a [`Tier::Human`] writer may release (in practice the CLI's
//!   `quarantine release`, since every MCP write is stamped `model`), so an
//!   untrusted writer can never clear its own quarantine;
//! - a metadata replacement that leaves the keys out keeps them; it is not a
//!   release. Every edit passes these rules at the store's edit boundary
//!   (`Memories::apply_edit`), and a revert follows them too.
//!
//! Memories written with the capture-only credential (D67) are quarantined
//! at write, except raw rows (`dialog`, `skeleton`), which are never marked
//! (D13, D80), and so is anything that credential later rewrites, released
//! or not. A held fact is no evidence: it is never promoted and supersedes
//! nothing. Search leaves quarantined memories out unless
//! `include_quarantined` is set; listings and the other readers always do.
//! `get` by id still returns them, with the flag visible.

use crate::db::memories::{is_raw_category, NewMemory};
use crate::db::{Store, StoreError};
use crate::models::{Memory, MemoryUpdateInput, UpdateOutcome};
use crate::trust::{is_capture_client, Tier};
use serde_json::{Map, Value};
use std::borrow::Cow;

/// The flag's `metadata` key.
pub const KEY: &str = "quarantined";
/// The server's record's `metadata` key.
pub const RECORD_KEY: &str = "quarantine";
/// The reason stamped on a capture-token write.
pub const CAPTURE_REASON: &str = "capture-only credential";
/// The reason the decompose routine gives what it derives from a
/// capture-token dialog (`docs/routines/session-ladder.md`).
pub const DERIVED_REASON: &str = "derived from capture-token dialog";
/// What a release by anyone below the human tier is refused with.
pub const RELEASE_REFUSED: &str =
    "only a human writer can release quarantine; use `rusty-remind-me quarantine release`";
/// The `by` of a capture-token write.
const CAPTURE_BY: &str = "capture-token";

/// Whether `metadata` holds a memory in quarantine.
#[must_use]
pub fn is_quarantined(metadata: &Value) -> bool {
    metadata.get(KEY).and_then(Value::as_bool) == Some(true)
}

/// Who is writing, as quarantine judges it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    pub tier: Tier,
    /// Recorded as `by`: the writer's `written_by`, or `capture-token`.
    pub by: String,
    /// Writing with the capture-only credential (D67): what it writes or
    /// rewrites is held.
    pub capture: bool,
}

impl Editor {
    /// The editor stamped `written_by` through `client`.
    #[must_use]
    pub fn new(written_by: &str, client: &str) -> Self {
        let capture = is_capture_client(client);
        let by = if capture {
            CAPTURE_BY.to_string()
        } else {
            written_by.to_string()
        };
        Self {
            tier: Tier::of(Some(written_by), Some(client)),
            by,
            capture,
        }
    }

    /// The editor of the current call, from its provenance.
    #[must_use]
    pub fn current() -> Self {
        let stamp = crate::context::default_provenance();
        Self::new(&stamp.written_by, &stamp.client)
    }
}

/// `row` as it should be inserted: quarantined with a server record when it
/// is a non-raw capture-token write or asks to be, unchanged otherwise.
///
/// # Errors
/// A `quarantined` value that is not a boolean.
pub fn on_write(row: &NewMemory) -> Result<Cow<'_, NewMemory>, String> {
    let asked = flag(&row.metadata)?;
    let capture = is_capture_client(&row.client) && !is_raw_category(&row.category);
    if !capture && asked != Some(true) {
        // A record nobody earned is the caller's invention: drop it.
        if row.metadata.get(RECORD_KEY).is_none() {
            return Ok(Cow::Borrowed(row));
        }
        let mut row = row.clone();
        row.metadata = keep_record(std::mem::take(&mut row.metadata), &Value::Null);
        return Ok(Cow::Owned(row));
    }
    let editor = Editor::new(&row.written_by, &row.client);
    let reason = if capture {
        Some(CAPTURE_REASON.to_string())
    } else {
        caller_reason(&row.metadata)
    };
    let mut row = row.clone();
    row.metadata = hold(
        std::mem::take(&mut row.metadata),
        record(&row.created_at, &editor.by, reason),
    );
    Ok(Cow::Owned(row))
}

/// The metadata an edit stores, given what it `supplied` and what is
/// `stored`: the stored quarantine kept unless explicitly released by a
/// human, a new quarantine stamped with a server record.
///
/// # Errors
/// A `quarantined` value that is not a boolean, or a release by a writer
/// below [`Tier::Human`] ([`RELEASE_REFUSED`]).
pub fn on_edit(
    supplied: Value,
    stored: &Value,
    editor: &Editor,
    now: &str,
) -> Result<Value, String> {
    let held = is_quarantined(stored);
    match (flag(&supplied)?, held) {
        (None | Some(true), true) => Ok(hold(supplied, stored_record(stored))),
        (Some(false), true) if editor.tier < Tier::Human => Err(RELEASE_REFUSED.to_string()),
        (Some(false), true) => Ok(release(supplied, stored, editor, now)),
        (Some(true), false) => {
            let fresh = record(now, &editor.by, caller_reason(&supplied));
            Ok(hold(supplied, again(fresh, stored)))
        }
        // Content a capture-only credential rewrites is held, as its insert
        // would be: an earlier release does not cover the new text.
        (None | Some(false), false) if editor.capture => Ok(hold(
            supplied,
            again(
                record(now, CAPTURE_BY, Some(CAPTURE_REASON.to_string())),
                stored,
            ),
        )),
        (None | Some(false), false) => Ok(keep_record(supplied, stored)),
    }
}

/// Release memory `id` from quarantine, as the current writer. `None` when
/// there is no live memory `id`.
///
/// # Errors
/// [`StoreError::Invalid`] when the memory is not quarantined, or the writer
/// is below [`Tier::Human`] ([`RELEASE_REFUSED`]); a version conflict when
/// it changed while this ran.
pub fn release_memory(store: &Store<'_>, id: &str) -> crate::db::Result<Option<Memory>> {
    let Some(stored) = crate::db::queries::get_memory_by_id(store, id)? else {
        return Ok(None);
    };
    if !is_quarantined(&stored.metadata) {
        return Err(StoreError::Invalid(format!(
            "memory {id} is not quarantined"
        )));
    }
    let mut metadata = into_map(stored.metadata.clone());
    metadata.insert(KEY.to_string(), Value::Bool(false));
    let input: MemoryUpdateInput = serde_json::from_value(serde_json::json!({
        "memory_id": id,
        "metadata": Value::Object(metadata),
        "if_version": crate::db::queries::version_of(store, &stored)?,
    }))
    .map_err(|e| StoreError::Invalid(format!("quarantine release: {e}")))?;
    match crate::db::queries::update_memory(store, &input)? {
        UpdateOutcome::Updated(memory) => Ok(Some(*memory)),
        UpdateOutcome::NotFound | UpdateOutcome::NoFields => Ok(None),
    }
}

/// `metadata` held as derived from a capture-token dialog
/// ([`DERIVED_REASON`]), recorded at `at` by `by`.
#[must_use]
pub fn hold_derived(metadata: Value, at: &str, by: &str) -> Value {
    hold(metadata, record(at, by, Some(DERIVED_REASON.to_string())))
}

/// The `quarantined` value in `metadata`, if it has one.
fn flag(metadata: &Value) -> Result<Option<bool>, String> {
    match metadata.get(KEY) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(other) => Err(format!("metadata.{KEY} must be true or false, got {other}")),
    }
}

/// The reason a caller gave in `metadata.quarantine.reason`, if a string.
fn caller_reason(metadata: &Value) -> Option<String> {
    metadata
        .get(RECORD_KEY)
        .and_then(|r| r.get("reason"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn record(at: &str, by: &str, reason: Option<String>) -> Value {
    let mut map = Map::new();
    map.insert("at".to_string(), Value::String(at.to_string()));
    map.insert("by".to_string(), Value::String(by.to_string()));
    if let Some(reason) = reason {
        map.insert("reason".to_string(), Value::String(reason));
    }
    Value::Object(map)
}

/// `supplied` with the server's record exactly as `stored` has it: kept
/// when there is one, dropped when there is none, never the caller's.
fn keep_record(supplied: Value, stored: &Value) -> Value {
    let mut map = into_map(supplied);
    match stored.get(RECORD_KEY) {
        Some(record) => map.insert(RECORD_KEY.to_string(), record.clone()),
        None => map.remove(RECORD_KEY),
    };
    Value::Object(map)
}

/// `fresh` with the earlier record in `stored`, if any, kept as `previous`:
/// a memory held again after a release keeps its earlier hold on record.
fn again(mut fresh: Value, stored: &Value) -> Value {
    if let (Some(previous), Some(map)) = (stored.get(RECORD_KEY), fresh.as_object_mut()) {
        map.insert("previous".to_string(), previous.clone());
    }
    fresh
}

fn stored_record(stored: &Value) -> Value {
    stored
        .get(RECORD_KEY)
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()))
}

/// `metadata` (an object, or made one) holding `record`.
fn hold(metadata: Value, record: Value) -> Value {
    let mut map = into_map(metadata);
    map.insert(KEY.to_string(), Value::Bool(true));
    map.insert(RECORD_KEY.to_string(), record);
    Value::Object(map)
}

fn release(supplied: Value, stored: &Value, editor: &Editor, now: &str) -> Value {
    let mut record = into_map(stored_record(stored));
    record.insert("released_at".to_string(), Value::String(now.to_string()));
    record.insert("released_by".to_string(), Value::String(editor.by.clone()));
    let mut map = into_map(supplied);
    map.insert(KEY.to_string(), Value::Bool(false));
    map.insert(RECORD_KEY.to_string(), Value::Object(record));
    Value::Object(map)
}

fn into_map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: &str = "2026-12-02T00:00:00Z";

    fn editor(written_by: &str) -> Editor {
        Editor::new(written_by, "claude-code/2")
    }

    fn row(category: &str, client: &str, metadata: Value) -> NewMemory {
        NewMemory {
            category: category.to_string(),
            client: client.to_string(),
            written_by: "model".to_string(),
            metadata,
            created_at: NOW.to_string(),
            ..NewMemory::new("m1", "text", NOW)
        }
    }

    #[test]
    fn capture_token_writes_are_held_except_raw_rows() {
        let cap = row("decision", "remind-me-capture-token/0", json!({"a": 1}));
        let held = on_write(&cap).unwrap();
        assert!(is_quarantined(&held.metadata));
        assert_eq!(held.metadata["a"], 1);
        assert_eq!(held.metadata[RECORD_KEY]["reason"], CAPTURE_REASON);
        assert_eq!(held.metadata[RECORD_KEY]["by"], "capture-token");
        for raw in ["dialog", "skeleton"] {
            let raw_row = row(raw, "remind-me-capture-token/0", json!({}));
            let kept = on_write(&raw_row).unwrap();
            assert!(matches!(kept, Cow::Borrowed(_)), "{raw}");
        }
    }

    #[test]
    fn ordinary_writes_pass_through_unless_they_ask() {
        let plain_row = row("fact", "claude-code/2", json!({}));
        let plain = on_write(&plain_row).unwrap();
        assert!(matches!(plain, Cow::Borrowed(_)));
        let asked = json!({"quarantined": true, "quarantine": {"reason": "odd", "by": "forged"}});
        let asked_row = row("fact", "claude-code/2", asked);
        let held = on_write(&asked_row).unwrap();
        assert_eq!(held.metadata[RECORD_KEY]["reason"], "odd");
        assert_eq!(held.metadata[RECORD_KEY]["by"], "model");
        assert!(on_write(&row("fact", "x", json!({"quarantined": "yes"}))).is_err());
    }

    #[test]
    fn any_writer_may_quarantine() {
        let got = on_edit(
            json!({"quarantined": true}),
            &json!({}),
            &editor("hook"),
            NOW,
        )
        .unwrap();
        assert!(is_quarantined(&got));
        assert_eq!(got[RECORD_KEY], json!({"at": NOW, "by": "hook"}));
    }

    #[test]
    fn a_replacement_without_the_keys_keeps_the_quarantine() {
        let stored =
            json!({"quarantined": true, "quarantine": {"at": "t0", "by": "capture-token"}});
        let forged = json!({"x": 1, "quarantine": {"by": "human"}});
        let got = on_edit(forged, &stored, &editor("model"), NOW).unwrap();
        assert!(is_quarantined(&got));
        assert_eq!(got["x"], 1);
        assert_eq!(got[RECORD_KEY], stored[RECORD_KEY]);
    }

    #[test]
    fn only_a_human_releases() {
        let stored =
            json!({"quarantined": true, "quarantine": {"at": "t0", "by": "capture-token"}});
        let release = json!({"quarantined": false});
        for below in ["model", "model:opus", "hook", "importer:x", "bogus"] {
            let err = on_edit(release.clone(), &stored, &editor(below), NOW).unwrap_err();
            assert_eq!(err, RELEASE_REFUSED, "{below}");
        }
        let capture = Editor::new("human", "remind-me-capture-token/0");
        assert!(on_edit(release.clone(), &stored, &capture, NOW).is_err());

        let got = on_edit(release, &stored, &editor("human"), NOW).unwrap();
        assert!(!is_quarantined(&got));
        assert_eq!(got[RECORD_KEY]["by"], "capture-token");
        assert_eq!(got[RECORD_KEY]["released_by"], "human");
        assert_eq!(got[RECORD_KEY]["released_at"], NOW);
    }

    #[test]
    fn a_released_record_survives_later_edits_and_cannot_be_forged() {
        let released = json!({
            "quarantined": false,
            "quarantine": {"at": "t0", "by": "capture-token", "released_by": "human", "released_at": "t1"}
        });
        let dropped = on_edit(json!({"x": 1}), &released, &editor("model"), NOW).unwrap();
        assert_eq!(dropped[RECORD_KEY], released[RECORD_KEY]);
        let forged = json!({"quarantine": {"by": "human", "released_by": "nobody"}});
        let kept = on_edit(forged, &released, &editor("model"), NOW).unwrap();
        assert_eq!(kept[RECORD_KEY], released[RECORD_KEY]);
        let again = on_edit(
            json!({"quarantined": true}),
            &released,
            &editor("hook"),
            NOW,
        )
        .unwrap();
        assert_eq!(again[RECORD_KEY]["by"], "hook");
        assert_eq!(again[RECORD_KEY]["previous"], released[RECORD_KEY]);
    }

    #[test]
    fn a_capture_token_rewrite_is_held_even_after_a_release() {
        let capture = Editor::new("hook", "remind-me-capture-token/0");
        let fresh = on_edit(json!({"x": 1}), &json!({}), &capture, NOW).unwrap();
        assert!(is_quarantined(&fresh));
        assert_eq!(fresh[RECORD_KEY]["reason"], CAPTURE_REASON);
        assert!(fresh[RECORD_KEY].get("previous").is_none());

        let released = json!({
            "quarantined": false,
            "quarantine": {"at": "t0", "by": "capture-token", "released_by": "human", "released_at": "t1"}
        });
        let rewrite = on_edit(released.clone(), &released, &capture, NOW).unwrap();
        assert!(is_quarantined(&rewrite));
        assert_eq!(rewrite[RECORD_KEY]["at"], NOW);
        assert_eq!(rewrite[RECORD_KEY]["previous"], released[RECORD_KEY]);
    }

    #[test]
    fn a_record_on_an_unheld_memory_is_never_the_callers() {
        let forged = json!({"x": 1, "quarantine": {"by": "human"}});
        let edited = on_edit(forged.clone(), &json!({}), &editor("model"), NOW).unwrap();
        assert_eq!(edited, json!({"x": 1}));
        let added_row = row("fact", "claude-code/2", forged);
        let added = on_write(&added_row).unwrap();
        assert_eq!(added.metadata, json!({"x": 1}));
    }

    #[test]
    fn unheld_edits_and_bad_flags() {
        let plain = on_edit(json!({"x": 1}), &json!({}), &editor("model"), NOW).unwrap();
        assert_eq!(plain, json!({"x": 1}));
        assert!(on_edit(json!({"quarantined": 1}), &json!({}), &editor("human"), NOW).is_err());
        assert!(!is_quarantined(&json!({"quarantined": "true"})));
        assert!(!is_quarantined(&Value::Null));
    }
}
