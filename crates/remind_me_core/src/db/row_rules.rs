//! Rules both stores run over a [`MemoryRow`]: the review-queue and
//! contradiction rules, the window and cursor helpers, and the timestamp
//! shapes SQLite's own functions give. Moved out of `db::engine` (card #1756
//! phase H, D1185); the engine re-exports each name, so its code is unchanged.

use crate::db::derived::Origin;
use crate::db::memories::{tags_json, KeywordFilter, MemoryEdit};
use crate::db::memory_row::MemoryRow;
use crate::db::related::Relative;
use crate::db::{Result, StoreError};
use crate::models::Memory;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

/// `ids` without repeats, first occurrence first: an `IN (…)` list matches
/// each row once however often it is named.
pub(crate) fn distinct(ids: &[String]) -> impl Iterator<Item = &str> {
    let mut seen = HashSet::new();
    ids.iter()
        .map(String::as_str)
        .filter(move |id| seen.insert(*id))
}

/// Whether `row` comes after (`cutoff`, `after_id`) in (created_at, id)
/// order, comparing text as SQLite does. With no `after_id`, the whole of
/// `cutoff` is behind.
pub(crate) fn is_after(row: &MemoryRow, cutoff: &str, after_id: Option<&str>) -> bool {
    match row.created_at.as_str().cmp(cutoff) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => after_id.is_some_and(|id| row.id.as_str() > id),
    }
}

/// `admitted` (rows `filter` already admits) ordered newest first on the
/// window's timestamp, ties by id, then held to the narrowing and vitality
/// floor: the tail of `window_hits` both backends share. Each row's key is
/// read once, so its metadata is parsed at most once.
pub(crate) fn newest_in_window(admitted: Vec<MemoryRow>, filter: &KeywordFilter) -> Vec<Memory> {
    let now = chrono::Utc::now();
    let mut keyed: Vec<(Option<chrono::DateTime<chrono::Utc>>, MemoryRow)> = admitted
        .into_iter()
        .map(|row| {
            let key = filter
                .window
                .sort_key(&row.created_at, &row.updated_at, || row.occurred_at());
            (key, row)
        })
        .collect();
    keyed.sort_by(|(ka, a), (kb, b)| kb.cmp(ka).then_with(|| a.id.cmp(&b.id)));
    keyed
        .into_iter()
        .map(|(_, row)| row.to_memory())
        .filter(|memory| filter.narrowing.admits(memory))
        .filter(|memory| filter.vital_enough(memory, now))
        .collect()
}

/// The outbox operation a write from `origin` that turns `before` into
/// `after` queues, if any.
pub(crate) fn queued_operation(
    before: Option<&MemoryRow>,
    after: &MemoryRow,
    origin: Origin,
) -> Option<&'static str> {
    if origin == Origin::Sync {
        return None;
    }
    match before {
        None => Some("insert"),
        Some(old) if old.updated_at != after.updated_at => Some("update"),
        Some(_) => None,
    }
}

/// What a write does to one memory, given the row as it is stored now.
pub(crate) enum Edit {
    /// Nothing: the row stays as it is, or stays missing.
    Keep,
    /// Store this row, inserting it or replacing the one there.
    Put(Box<MemoryRow>),
    /// Remove the row.
    Delete,
}

/// Now, in the shape SQLite's `strftime('%Y-%m-%dT%H:%M:%f000', 'now') ||
/// '+00:00'` gives every outbox stamp.
pub(crate) fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3f000+00:00")
        .to_string()
}

/// Days from `timestamp` to `now`, as `julianday('now') - julianday(ts)`
/// computes them, or `None` where SQLite's `julianday` would be `NULL`.
pub(crate) fn days_since(timestamp: &str, now: chrono::DateTime<chrono::Utc>) -> Option<f64> {
    use chrono::{NaiveDate, NaiveDateTime};
    let at = chrono::DateTime::parse_from_rfc3339(timestamp)
        .map(|t| t.naive_utc())
        .ok()
        .or_else(|| {
            ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"]
                .iter()
                .find_map(|f| NaiveDateTime::parse_from_str(timestamp, f).ok())
        })
        .or_else(|| {
            NaiveDate::parse_from_str(timestamp, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
        })?;
    let micros = (now.naive_utc() - at).num_microseconds()?;
    Some(micros as f64 / 86_400_000_000.0)
}

/// `json_extract(metadata, '$.<key>')` as text for `LIKE`: a string as
/// itself, a number as its digits, a boolean as 1 or 0, a container as its
/// JSON; `None` for null or a missing key. Malformed JSON fails, as
/// `json_extract` does.
pub(crate) fn extracted_text(metadata: &str, key: &str) -> Result<Option<String>> {
    let parsed: Value = serde_json::from_str(metadata)
        .map_err(|e| StoreError::Engine(format!("malformed JSON: {e}")))?;
    Ok(match parsed.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Bool(b)) => Some(if *b { "1" } else { "0" }.to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(other) => Some(other.to_string()),
    })
}

/// `date(timestamp)` as SQLite computes it: the UTC calendar day of an RFC
/// 3339 timestamp, or of a plain `YYYY-MM-DD[ T]HH:MM:SS` or `YYYY-MM-DD`
/// one taken as UTC. Empty when it is none of those, as SQLite's is `NULL`,
/// which no day matches.
pub(crate) fn utc_day(timestamp: &str) -> String {
    use chrono::{NaiveDate, NaiveDateTime};
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(timestamp) {
        return t.naive_utc().date().to_string();
    }
    for format in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(timestamp, format) {
            return t.date().to_string();
        }
    }
    NaiveDate::parse_from_str(timestamp, "%Y-%m-%d")
        .map(|d| d.to_string())
        .unwrap_or_default()
}

pub(crate) fn relative(row: &MemoryRow) -> Relative {
    Relative {
        id: row.id.clone(),
        content: row.content.clone(),
        category: row.category.clone(),
        created_at: row.created_at.clone(),
    }
}

/// The newest `updated_at` among each capture's own rows.
pub(crate) fn capture_revisions(rows: impl Iterator<Item = MemoryRow>) -> HashMap<String, String> {
    let mut newest: HashMap<String, String> = HashMap::new();
    for row in rows {
        let (Some(capture), None) = (row.capture_id, row.source_capture_id) else {
            continue;
        };
        let slot = newest.entry(capture).or_default();
        if row.updated_at > *slot {
            *slot = row.updated_at;
        }
    }
    newest
}

/// How many distinct captures [`undecomposed_rows_in`] lists rows for: the
/// same eligibility (live, not derived, needing decomposition, last changed
/// at or before `settled_before`), counted by `capture_id` without sorting
/// or holding rows.
pub(crate) fn count_settled_captures(
    facts: impl Iterator<Item = FactStamp>,
    captures: impl Iterator<Item = CaptureStamp>,
    settled_before: Option<&str>,
) -> usize {
    let mut decomposed: HashMap<String, String> = HashMap::new();
    for (capture, at) in facts {
        let slot = decomposed.entry(capture).or_default();
        if at > *slot {
            *slot = at;
        }
    }
    captures
        .filter(|(_, updated)| settled_before.is_none_or(|cutoff| updated.as_str() <= cutoff))
        .filter(|(capture, updated)| decomposed.get(capture).is_none_or(|at| updated > at))
        .map(|(capture, _)| capture)
        .collect::<HashSet<_>>()
        .len()
}

/// [`drawn_from`] over the two columns it reads.
pub(crate) fn drawn_at(metadata: &str, created_at: &str) -> String {
    let parse = |raw: &str| chrono::DateTime::parse_from_rfc3339(raw.trim()).ok();
    serde_json::from_str::<serde_json::Value>(metadata)
        .ok()
        .and_then(|m| parse(m.get("capture_revision")?.as_str()?))
        .filter(|at| parse(created_at).is_some_and(|created| *at <= created))
        .map(|at| at.with_timezone(&chrono::Utc).to_rfc3339())
        .unwrap_or_else(|| created_at.to_string())
}

/// [`pairs`] over any backend's links `(memory id, entity id)` and rows.
pub(crate) fn pairs_in(
    links: Vec<(String, String)>,
    row: impl Fn(&str) -> Option<MemoryRow>,
    max_fanout: i64,
) -> BTreeSet<(String, String)> {
    let mut by_entity: HashMap<String, Vec<String>> = HashMap::new();
    for (memory_id, entity_id) in links {
        by_entity.entry(entity_id).or_default().push(memory_id);
    }
    let eligible = |id: &str| row(id).filter(|row| live(row) && row.category != "dialog");
    let mut found = BTreeSet::new();
    for ids in by_entity.values() {
        if i64::try_from(ids.len()).unwrap_or(i64::MAX) > max_fanout {
            continue;
        }
        for a in ids {
            for b in ids.iter().filter(|b| *b > a) {
                let (Some(ra), Some(rb)) = (eligible(a), eligible(b)) else {
                    continue;
                };
                if !same_claim(&ra, &rb) || conflicting_objects(&ra, &rb) {
                    found.insert((a.clone(), b.clone()));
                }
            }
        }
    }
    found
}

/// Whether both rows have a subject and predicate and they match folded.
pub(crate) fn same_claim(a: &MemoryRow, b: &MemoryRow) -> bool {
    match (&a.subject, &a.predicate, &b.subject, &b.predicate) {
        (Some(sa), Some(pa), Some(sb), Some(pb)) => {
            folded(sa) == folded(sb) && folded(pa) == folded(pb)
        }
        _ => false,
    }
}

/// Whether two rows were written in the same project, ignoring ASCII case.
/// Two rows with no project are in the same (unnamed) one; a row with a
/// project and one without are not, so a claim in one repository is never
/// matched against a same-named claim in another.
pub(crate) fn same_project(a: &MemoryRow, b: &MemoryRow) -> bool {
    match (&a.project, &b.project) {
        (Some(pa), Some(pb)) => pa.eq_ignore_ascii_case(pb),
        (None, None) => true,
        _ => false,
    }
}

/// Whether `row` is a decision still in force: live, not sensitive, and not
/// resolved as reverted, abandoned or superseded. Sensitive rows are left
/// out because the result rides an ordinary write's response, which must not
/// surface them unasked.
pub(crate) fn standing_decision(row: &MemoryRow) -> bool {
    live(row)
        && !row.sensitive
        && row.memory_type == "decision"
        && !matches!(
            row.outcome.as_deref(),
            Some("reverted" | "abandoned" | "superseded")
        )
}

pub(crate) fn tags(row: &MemoryRow) -> Vec<String> {
    serde_json::from_str(&row.tags).unwrap_or_default()
}

/// [`undecomposed_rows`] over any backend's rows.
pub(crate) fn undecomposed_rows_in<I: Iterator<Item = MemoryRow>>(
    rows: impl Fn() -> I,
    settled_before: Option<&str>,
) -> Vec<MemoryRow> {
    let mut rows: Vec<MemoryRow> = undecomposed_in(rows)
        .into_iter()
        .filter(|row| settled_before.is_none_or(|cutoff| row.updated_at.as_str() <= cutoff))
        .collect();
    newest_first(&mut rows);
    rows
}

/// [`unnormalized_rows`] over any backend's rows.
pub(crate) fn unnormalized_in<I: Iterator<Item = MemoryRow>>(
    rows: impl Fn() -> I,
    sources: &[&str],
) -> Vec<MemoryRow> {
    let normalized = normalized_ids(rows());
    let mut rows: Vec<MemoryRow> = rows()
        .filter(|row| live(row) && sources.contains(&row.source.as_str()))
        .filter(|row| !normalized.contains(&row.id))
        .collect();
    newest_first(&mut rows);
    rows
}

/// A fact's `source_capture_id` and [`drawn_at`] revision.
pub(crate) type FactStamp = (String, String);
/// A live, not-derived capture row's `capture_id` and `updated_at`.
pub(crate) type CaptureStamp = (String, String);

pub(crate) fn live(row: &MemoryRow) -> bool {
    row.deleted_at.is_none() && row.superseded_by.is_none()
}

pub(crate) fn newest_first(rows: &mut [MemoryRow]) {
    rows.sort_by(|a, b| (&b.created_at, &b.id).cmp(&(&a.created_at, &a.id)));
}

/// The revision of the capture a fact was drawn from: its
/// `metadata.capture_revision` when that is an RFC 3339 time no later than
/// the fact itself, else its own `created_at`. A marker that is not a time,
/// or lies in the fact's future, was never validated and is ignored.
fn drawn_from(row: &MemoryRow) -> String {
    drawn_at(&row.metadata, &row.created_at)
}

/// What the settled-capture count reads from a row: nothing but ids and
/// times, so no body, tags or revision is carried past this point.
#[cfg(feature = "engine")]
pub(crate) enum Stamp {
    Fact(FactStamp),
    Capture(CaptureStamp),
}

/// The [`Stamp`] row `row` contributes to the settled-capture count, if any.
#[cfg(feature = "engine")]
pub(crate) fn stamp(row: &MemoryRow) -> Option<Stamp> {
    if let Some(source) = &row.source_capture_id {
        return Some(Stamp::Fact((source.clone(), drawn_from(row))));
    }
    let capture = row
        .capture_id
        .as_ref()
        .filter(|_| row.deleted_at.is_none())?;
    Some(Stamp::Capture((capture.clone(), row.updated_at.clone())))
}

/// Up to which revision each capture has been decomposed: the newest
/// [`drawn_from`] among the memories naming it as their `source_capture_id`.
fn decomposed_at(rows: impl Iterator<Item = MemoryRow>) -> HashMap<String, String> {
    let mut newest: HashMap<String, String> = HashMap::new();
    for row in rows {
        let Some(capture) = row.source_capture_id.clone() else {
            continue;
        };
        let at = drawn_from(&row);
        let slot = newest.entry(capture).or_default();
        if at > *slot {
            *slot = at;
        }
    }
    newest
}

/// Whether capture row `row` still needs decomposing: no fact names its
/// capture, or the row changed after the revision its newest facts were
/// drawn from (a session recaptured after, or during, decomposition;
/// ADR-0029).
pub(crate) fn needs_decomposing(row: &MemoryRow, decomposed: &HashMap<String, String>) -> bool {
    row.capture_id
        .as_ref()
        .is_some_and(|c| decomposed.get(c).is_none_or(|at| row.updated_at > *at))
}

/// [`undecomposed_captures`] over any backend's rows, read twice.
pub(crate) fn undecomposed_in<I: Iterator<Item = MemoryRow>>(
    rows: impl Fn() -> I,
) -> Vec<MemoryRow> {
    let decomposed = decomposed_at(rows());
    rows()
        .filter(|row| row.deleted_at.is_none() && row.source_capture_id.is_none())
        .filter(|row| needs_decomposing(row, &decomposed))
        .collect()
}

/// The ids memories name as `metadata.normalized_from` (text only, as
/// `json_extract(…) = m.id` compares).
fn normalized_ids(rows: impl Iterator<Item = MemoryRow>) -> HashSet<String> {
    rows.filter_map(|row| {
        let metadata: Value = serde_json::from_str(&row.metadata).ok()?;
        metadata
            .get("normalized_from")
            .and_then(Value::as_str)
            .map(str::to_string)
    })
    .collect()
}

/// `lower(trim(text))` as SQLite computes it: spaces trimmed, ASCII folded.
fn folded(text: &str) -> String {
    text.trim_matches(' ').to_ascii_lowercase()
}

/// Whether both rows state an object and the two differ folded: the same
/// claim made twice with different answers, which supersession should have
/// settled and did not (a sync merge, an import). A restatement is not one.
fn conflicting_objects(a: &MemoryRow, b: &MemoryRow) -> bool {
    match (&a.object, &b.object) {
        (Some(oa), Some(ob)) => folded(oa) != folded(ob),
        _ => false,
    }
}

/// Set `metadata.ingest` on `row` and credit the webhook, as `json_set`
/// does: a metadata object gains or replaces the key, any other JSON value
/// is left as it is, and text that is not JSON is an error.
pub(crate) fn stamp_ingest(row: &mut MemoryRow, marker: &str) -> Result<()> {
    let mut metadata: Value = serde_json::from_str(&row.metadata)
        .map_err(|e| StoreError::Engine(format!("memory {:?} metadata: {e}", row.id)))?;
    // The marker is the webhook's own stamp, so it credits the writer
    // too: a pushed import is `importer:webhook`, not the connector.
    row.written_by = "importer:webhook".to_string();
    if let Value::Object(fields) = &mut metadata {
        fields.insert("ingest".to_string(), Value::String(marker.to_string()));
        row.metadata = metadata.to_string();
    }
    Ok(())
}

/// Write the columns `edit` sets into `row`, stamping its `updated_at`.
pub(crate) fn apply_edit_to(row: &mut MemoryRow, edit: &MemoryEdit) {
    let set = |field: &mut String, value: &Option<String>| {
        if let Some(v) = value {
            field.clone_from(v);
        }
    };
    set(&mut row.content, &edit.content);
    set(&mut row.category, &edit.category);
    set(&mut row.memory_type, &edit.memory_type);
    set(&mut row.written_by, &edit.written_by);
    set(&mut row.capture_method, &edit.capture_method);
    if let Some(tags) = &edit.tags {
        row.tags = tags_json(tags);
    }
    if let Some(metadata) = &edit.metadata {
        let stamp = row
            .metadata_value()
            .and_then(|m| m.get("superseded_at").cloned());
        row.metadata = metadata.to_string();
        // An edit rewrites metadata whole; it must not lose or move when the
        // row stopped being believed, whatever the replacement carries.
        if let Some(stamp) = stamp.filter(|_| row.superseded_by.is_some()) {
            row.metadata = crate::db::memories::without_superseded_at(&row.metadata);
            row.metadata = crate::db::memories::with_superseded_at(
                &row.metadata,
                stamp.as_str().unwrap_or_default(),
            );
        }
    }
    for (field, value) in [
        (&mut row.subject, &edit.subject),
        (&mut row.predicate, &edit.predicate),
        (&mut row.object, &edit.object),
        (&mut row.project, &edit.project),
        (&mut row.session_id, &edit.session_id),
        (&mut row.git_remote, &edit.git_remote),
        (&mut row.git_branch, &edit.git_branch),
        (&mut row.git_sha, &edit.git_sha),
        (&mut row.cwd, &edit.cwd),
        (&mut row.valid_from, &edit.valid_from),
        (&mut row.valid_until, &edit.valid_until),
        (&mut row.verified_at, &edit.verified_at),
        (&mut row.outcome, &edit.outcome),
    ] {
        if value.is_some() {
            field.clone_from(value);
        }
    }
    if let Some(sensitive) = edit.sensitive {
        row.sensitive = sensitive;
    }
    if let Some(rate) = edit.decay_rate {
        row.decay_rate = rate;
    }
    if let Some(confidence) = edit.confidence {
        row.confidence = confidence;
    }
    if edit.clear_superseded {
        row.superseded_by = None;
        row.metadata = crate::db::memories::without_superseded_at(&row.metadata);
    }
    row.updated_at.clone_from(&edit.updated_at);
}

/// The row's columns as JSON, with the flag as 0 or 1 as SQLite stores it.
pub(crate) fn columns(row: &MemoryRow) -> Result<serde_json::Map<String, Value>> {
    let Value::Object(mut map) =
        serde_json::to_value(row).map_err(|e| StoreError::Engine(e.to_string()))?
    else {
        return Err(StoreError::Engine(
            "a memory row is not an object".to_string(),
        ));
    };
    if let Some(Value::Bool(flag)) = map.get("sensitive").cloned() {
        map.insert("sensitive".to_string(), Value::from(i64::from(flag)));
    }
    Ok(map)
}

/// `row` with `column` set to `value`, a flag given as 0 or 1.
pub(crate) fn with_column(row: &MemoryRow, column: &str, value: Value) -> Result<MemoryRow> {
    let mut map = columns(row)?;
    map.insert(column.to_string(), value);
    if let Some(Value::Number(flag)) = map.get("sensitive").cloned() {
        map.insert(
            "sensitive".to_string(),
            Value::Bool(flag.as_i64().unwrap_or(0) != 0),
        );
    }
    serde_json::from_value(Value::Object(map))
        .map_err(|e| StoreError::Invalid(format!("memories.{column} cannot hold that: {e}")))
}
