//! Decision and question numbers assigned on write (pack D192, D193;
//! the global log, D205 and D207 to D210, ADR-0041).
//!
//! A decision saved with `metadata.decision_ref: "next"`, or a question
//! with `metadata.question_ref: "next"`, gets the next number of its
//! global log inside the add's transaction: `D1001`, `D1002`, ... and
//! `Q1001`, ..., the same whichever project the row belongs to. The scan
//! counts every row that holds a ref of that log, of any type and in any
//! state, tombstones included, so neither a retype nor a resolve releases
//! a number. A store that doesn't sync removes a deleted row outright, so
//! the number of a row deleted there can be given out again (D196, Q49).
//!
//! `next` is the only path that issues a global number: [`guard`] refuses
//! every write that would give a row a ref of 1001 or above it did not
//! hold before, on every write path. A numbered write resolves its project
//! through the registry and, for a decision, requires a known tag and a
//! source ([`check_numbered`]). An update keeps an issued ref and its
//! row's kind ([`keep_on_update`]).
//!
//! A hand-picked `D<n>` below 1001 is a legacy number, checked per
//! project: refused when another decision in the project holds it. Refs of
//! any other form (Millwright slugs, mux dated refs) are stored as
//! written. The decision's `tag` and `source` are put in one shape.
//!
//! [`PAUSE_ENV`] set to `paused` refuses `next` (the rollback, D205); the
//! refusal of explicit global refs stays in force.

use crate::db::memories::{Memories, NewMemory};
use crate::db::{Result, Store, StoreError};
use crate::decisions_log::prefixed_number;
use crate::models::Memory;
use serde_json::{Map, Value};

/// The value of a log's ref key that asks the server for the next number.
pub const NEXT: &str = "next";

/// The first global decision number (D205 (1)). Every legacy number is
/// below it, so a reader tells the two apart by size alone. Each log has
/// its own, so one can be raised (to 10001) if a legacy log reaches it
/// before cutover.
pub const DECISION_START: u32 = 1001;

/// The first global question number; see [`DECISION_START`].
pub const QUESTION_START: u32 = 1001;

/// The setting that pauses global numbering: unset or `on` numbers,
/// `paused` refuses `next`; any other value refuses it too, naming the
/// value, since it feeds an identity.
pub const PAUSE_ENV: &str = "REMIND_ME_GLOBAL_REFS";

const DECISION: &str = "decision";

/// One of the two global logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Log {
    Decision,
    Question,
}

impl Log {
    /// Both logs, decisions first.
    pub const ALL: [Self; 2] = [Self::Decision, Self::Question];

    /// The metadata key holding a row's ref in this log.
    pub fn key(self) -> &'static str {
        match self {
            Self::Decision => "decision_ref",
            Self::Question => "question_ref",
        }
    }

    /// Its first global number.
    pub fn start(self) -> u32 {
        match self {
            Self::Decision => DECISION_START,
            Self::Question => QUESTION_START,
        }
    }

    /// The letter its refs start with.
    pub fn prefix(self) -> char {
        match self {
            Self::Decision => 'D',
            Self::Question => 'Q',
        }
    }

    /// The `memory_type` that may ask this log for `next`.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Decision => DECISION,
            Self::Question => "question",
        }
    }

    /// The number and suffix of `reference` in this log, trimmed;
    /// `None` for any other form.
    pub fn parse(self, reference: &str) -> Option<(u32, String)> {
        prefixed_number(self.prefix(), reference.trim())
    }

    /// Whether `reference` is a global number of this log.
    pub fn is_global(self, reference: &str) -> bool {
        self.parse(reference)
            .is_some_and(|(n, _)| n >= self.start())
    }

    /// The trimmed ref `metadata` holds in this log, if any.
    fn stored(self, metadata: &Value) -> Option<&str> {
        metadata
            .get(self.key())
            .and_then(Value::as_str)
            .map(str::trim)
    }

    /// The global ref `metadata` holds in this log, as stored, if any.
    pub fn global_in(self, metadata: &Value) -> Option<&str> {
        self.stored(metadata).filter(|r| self.is_global(r))
    }
}

/// Whether `memory` holds a global number in either log.
pub fn holds_global(memory: &Memory) -> bool {
    Log::ALL
        .iter()
        .any(|log| log.global_in(&memory.metadata).is_some())
}

/// What a new memory's ref asks of the write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RefRequest {
    /// Nothing: no ref, or a ref the write keeps as it is.
    None,
    /// Assign the next global number of this log.
    Next(Log),
    /// Keep this legacy `D<n>` (below 1001), refused if another decision
    /// in the project holds it.
    Claim(String),
}

impl RefRequest {
    /// Whether the write must run in a transaction to read and write the
    /// numbers together.
    pub(crate) fn needs_store(&self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Read the refs of a memory of `memory_type` in `project`, refusing
/// `next` on the wrong type, without a project, or while numbering is
/// paused.
pub(crate) fn request(
    memory_type: &str,
    project: Option<&str>,
    metadata: &Value,
) -> Result<RefRequest> {
    for log in Log::ALL {
        if log.stored(metadata) != Some(NEXT) {
            continue;
        }
        let key = log.key();
        if memory_type != log.kind() {
            return Err(StoreError::Invalid(format!(
                "{key} \"next\" is only for memory_type {}",
                log.kind()
            )));
        }
        if project.is_none_or(|p| p.trim().is_empty()) {
            return Err(StoreError::Invalid(format!(
                "{key} \"next\" needs a project"
            )));
        }
        numbering_open()?;
        return Ok(RefRequest::Next(log));
    }
    let legacy = Log::Decision.stored(metadata).filter(|r| {
        Log::Decision
            .parse(r)
            .is_some_and(|(n, _)| n < Log::Decision.start())
    });
    match legacy {
        Some(reference) if memory_type == DECISION => Ok(RefRequest::Claim(reference.to_string())),
        _ => Ok(RefRequest::None),
    }
}

/// Refuse `next` unless [`PAUSE_ENV`] leaves numbering on.
pub(crate) fn numbering_open() -> Result<()> {
    let value = match std::env::var(PAUSE_ENV) {
        Err(std::env::VarError::NotPresent) => return Ok(()),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(StoreError::Invalid(format!(
                "{PAUSE_ENV} is not valid unicode; global numbering is refused until it is \"on\" or unset"
            )))
        }
        Ok(value) => value,
    };
    match value.trim() {
        "on" => Ok(()),
        "paused" => Err(StoreError::Invalid(
            "global numbering is paused; save without a ref".to_string(),
        )),
        other => Err(StoreError::Invalid(format!(
            "{PAUSE_ENV}={other:?} is neither \"on\" nor \"paused\"; global numbering is refused until it is one of them"
        ))),
    }
}

/// Refuse a write that would give a row a global ref it did not hold
/// before (D208 (2)), in either log and on any type. `before` is the
/// stored metadata, `None` for a new row. Compared by parsed number and
/// suffix, so a respelling of the held ref passes. Store-free: every write
/// path calls it.
pub(crate) fn guard(before: Option<&Value>, after: &Value) -> Result<()> {
    for log in Log::ALL {
        let Some(reference) = log.global_in(after) else {
            continue;
        };
        let held = before
            .and_then(|b| log.stored(b))
            .and_then(|r| log.parse(r));
        if held.is_some() && held == log.parse(reference) {
            continue;
        }
        return Err(StoreError::Invalid(format!(
            "{reference} is a global number: only {} \"next\" issues one",
            log.key()
        )));
    }
    Ok(())
}

/// Keep `stored`'s issued global refs and its kind through an update
/// (D207): a replacement `metadata` without the ref gets the stored one
/// back, a respelling is stored as issued, and clearing or changing it,
/// or a new `memory_type`, is refused. A numbered row's new metadata is
/// normalised as an add's is (D209). Rows holding no global ref are left
/// alone.
pub(crate) fn keep_on_update(
    stored: &Memory,
    new_type: Option<&str>,
    metadata: Option<&mut Value>,
) -> Result<()> {
    let kind = stored.memory_type.as_deref().unwrap_or_default();
    let mut metadata = metadata;
    for log in Log::ALL {
        let Some(issued) = log.global_in(&stored.metadata) else {
            continue;
        };
        if new_type.is_some_and(|t| t != kind) {
            return Err(StoreError::Invalid(format!(
                "{issued} is a global number: a row holding one stays a {kind}"
            )));
        }
        let Some(map) = metadata.as_deref_mut() else {
            continue;
        };
        let Some(map) = map.as_object_mut() else {
            return Err(StoreError::Invalid(format!(
                "{issued} is a global number: its row's metadata must stay an object"
            )));
        };
        let same = map
            .get(log.key())
            .map(|v| v.as_str().and_then(|r| log.parse(r)) == log.parse(issued));
        if same == Some(false) {
            return Err(StoreError::Invalid(format!(
                "{issued} is a global number: an update cannot change or clear it"
            )));
        }
        map.insert(log.key().to_string(), Value::String(issued.to_string()));
    }
    if holds_global(stored) {
        if let Some(map) = metadata {
            normalise(kind, map);
        }
    }
    Ok(())
}

/// The checks a numbered row passes (D205 (5), D208 (6)), after
/// [`normalise`]: `project` resolved to its canonical name through Mill
/// Board's list when one is in force (ADR-0043), else through the ADR-0027
/// registry, or refused when neither knows it; for a decision, `tag` stated,
/// default or agreed and `source` a non-empty string. Returns the
/// canonical project. A decision's rationale is checked with its type.
pub(crate) fn check_numbered(
    store: &Store<'_>,
    log: Log,
    project: Option<&str>,
    metadata: &Value,
) -> Result<String> {
    let named = project.map(str::trim).unwrap_or_default();
    if named.is_empty() {
        return Err(StoreError::Invalid(format!(
            "a {} with a global number needs a project",
            log.kind()
        )));
    }
    let canonical = match crate::board_projects::in_force(store) {
        Some(board) => crate::board_projects::require(store, &board, named)?,
        None => registered(store, named)?,
    };
    if log == Log::Decision {
        check_tag_and_source(metadata)?;
    }
    Ok(canonical)
}

/// `named`'s canonical name in the ADR-0027 registry, used while no Mill
/// Board list is in force (Q71).
fn registered(store: &Store<'_>, named: &str) -> Result<String> {
    match crate::project::get(store, named)? {
        Some(project) => Ok(project.entity.name),
        None => Err(StoreError::Invalid(format!(
            "register {named} first: `remind_me_project` needs a claim with cited evidence, confirmed by a person"
        ))),
    }
}

fn check_tag_and_source(metadata: &Value) -> Result<()> {
    let tag = metadata.get("tag").and_then(Value::as_str);
    if !matches!(tag, Some("stated" | "default" | "agreed")) {
        return Err(StoreError::Invalid(format!(
            "a numbered decision's tag must be stated, default or agreed, got {}",
            tag.map_or("none".to_string(), |t| format!("{t:?}"))
        )));
    }
    let source = metadata.get("source").and_then(Value::as_str);
    if source.is_none_or(|s| s.trim().is_empty()) {
        return Err(StoreError::Invalid(
            "a numbered decision needs metadata.source: where it was decided".to_string(),
        ));
    }
    Ok(())
}

/// The project a numbered row will hold after an update (D209), or the
/// update's own `project` for any other row: the resulting row is checked
/// as a numbered add is, and its project respelled to the canonical name
/// when that differs from what it would hold.
pub(crate) fn recheck_on_update(
    store: &Store<'_>,
    stored: &Memory,
    metadata: &Value,
    project: Option<String>,
) -> Result<Option<String>> {
    let Some(log) = Log::ALL
        .into_iter()
        .find(|log| log.global_in(&stored.metadata).is_some())
    else {
        return Ok(project);
    };
    let resulting = project.as_deref().or(stored.project.as_deref());
    let canonical = check_numbered(store, log, resulting, metadata)?;
    let unchanged = project.is_none() && stored.project.as_deref() == Some(canonical.as_str());
    Ok((!unchanged).then_some(canonical))
}

/// Next number of `log` against `holding` (every row ever holding one of
/// its refs): one past the highest held, and never below
/// the log's [`Log::start`]. Written into `row`'s metadata.
pub(crate) fn assign_next(log: Log, holding: &[Memory], row: &mut NewMemory) -> Result<()> {
    set_ref(row, log, next_ref(log, holding)?);
    Ok(())
}

/// The reference [`assign_next`] would issue, as text (`D1201`).
pub(crate) fn next_ref(log: Log, holding: &[Memory]) -> Result<String> {
    let highest = holding
        .iter()
        .filter_map(|m| log.stored(&m.metadata).and_then(|r| log.parse(r)))
        .map(|(n, _)| n)
        .max()
        .unwrap_or(0)
        .max(log.start() - 1);
    let next = highest.checked_add(1).ok_or_else(|| {
        StoreError::Invalid(format!(
            "no {p}-number is left after {p}{highest}; save without a ref",
            p = log.prefix()
        ))
    })?;
    Ok(format!("{}{next}", log.prefix()))
}

/// Keep legacy `reference` for `row`, refused when another decision of the
/// project in `decisions` (every decision ever kept) holds it.
pub(crate) fn claim(reference: &str, decisions: &[Memory], row: &mut NewMemory) -> Result<()> {
    let project = row.project.as_deref();
    // Compared as parsed (number, suffix), so `D012` and `D12` are one
    // number while `D12b` stays its own.
    let identity = Log::Decision.parse(reference);
    let holder = decisions.iter().find(|m| {
        m.project.as_deref() == project
            && Log::Decision
                .stored(&m.metadata)
                .and_then(|r| Log::Decision.parse(r))
                == identity
    });
    let Some(holder) = holder else {
        set_ref(row, Log::Decision, reference.to_string());
        return Ok(());
    };
    // A sensitive or deleted holder stays reserved but unnamed: an
    // ordinary write response never points at a hidden memory.
    let by = if holder.sensitive || holder.deleted_at.is_some() {
        String::new()
    } else {
        format!(" by {}", holder.id)
    };
    Err(StoreError::Invalid(format!(
        "{reference} is taken in {}{by}; pass \"next\"",
        project.unwrap_or("(no project)"),
    )))
}

/// Settle `request` for `row` inside the add's transaction `tx`, so no
/// other writer takes the number in between. A numbered row is checked
/// first and stored under its canonical project.
pub(crate) fn settle_in(tx: &Store<'_>, request: &RefRequest, row: &mut NewMemory) -> Result<()> {
    match request {
        RefRequest::None => Ok(()),
        RefRequest::Next(log) => {
            let canonical = check_numbered(tx, *log, row.project.as_deref(), &row.metadata)?;
            row.project = Some(canonical);
            let holding = Memories::new(tx).ever_holding(log.key())?;
            assign_next(*log, &holding, row)
        }
        RefRequest::Claim(reference) => {
            let decisions = Memories::new(tx).ever_of_type(DECISION)?;
            claim(reference, &decisions, row)
        }
    }
}

fn set_ref(row: &mut NewMemory, log: Log, reference: String) {
    if let Some(map) = row.metadata.as_object_mut() {
        map.insert(log.key().to_string(), Value::String(reference));
    }
}

/// Put a decision's `tag` and `source` in one shape (D193 (5)): `tag`
/// without brackets or surrounding space, lowercased; a string
/// `source_message` folded into `source`. A question's boolean `blocking`
/// becomes `"y"` or `"n"` (D208 (4)). Other keys are kept as they are.
pub(crate) fn normalise(memory_type: &str, metadata: &mut Value) {
    let Some(map) = metadata.as_object_mut() else {
        return;
    };
    if memory_type == Log::Question.kind() {
        normalise_blocking(map);
        return;
    }
    if memory_type != DECISION {
        return;
    }
    normalise_tag(map);
    fold_source_message(map);
}

fn normalise_blocking(map: &mut Map<String, Value>) {
    if let Some(Value::Bool(blocking)) = map.get("blocking") {
        let flag = if *blocking { "y" } else { "n" };
        map.insert("blocking".to_string(), Value::String(flag.to_string()));
    }
}

/// Split an `answers` entry into its optional project qualifier and its
/// ref: `"rusty_term Q49"` is `(Some("rusty_term"), "Q49")`, `"Q49"` is
/// `(None, "Q49")`. The renderer and the write check read entries alike.
pub(crate) fn answer_ref(entry: &str) -> (Option<&str>, &str) {
    let entry = entry.trim();
    match entry.rsplit_once(char::is_whitespace) {
        Some((project, reference)) => (Some(project.trim()), reference),
        None => (None, entry),
    }
}

/// Refuse a decision whose `answers` names a global question (Q1001 and
/// up) that no live question holds (D208 (4)), qualified or not. Legacy
/// entries (`Q49`, `"rusty_term Q49"`) are stored as written.
pub(crate) fn check_answers(store: &Store<'_>, memory_type: &str, metadata: &Value) -> Result<()> {
    if memory_type != DECISION {
        return Ok(());
    }
    let wanted: Vec<&str> = metadata
        .get("answers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|entry| answer_ref(entry).1)
        .filter(|q| Log::Question.is_global(q))
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let held: Vec<(u32, String)> = Memories::new(store)
        .ever_holding(Log::Question.key())?
        .iter()
        .filter(|m| m.deleted_at.is_none())
        .filter(|m| m.memory_type.as_deref() == Some(Log::Question.kind()))
        .filter_map(|m| {
            Log::Question
                .global_in(&m.metadata)
                .and_then(|r| Log::Question.parse(r))
        })
        .collect();
    match wanted
        .into_iter()
        .find(|q| Log::Question.parse(q).is_none_or(|n| !held.contains(&n)))
    {
        Some(missing) => Err(StoreError::Invalid(format!(
            "answers names {missing}, which no question holds"
        ))),
        None => Ok(()),
    }
}

fn normalise_tag(map: &mut Map<String, Value>) {
    let Some(Value::String(tag)) = map.get_mut("tag") else {
        return;
    };
    let bare = tag.trim().trim_start_matches('[').trim_end_matches(']');
    *tag = bare.trim().to_lowercase();
}

fn fold_source_message(map: &mut Map<String, Value>) {
    let Some(Value::String(message)) = map.get("source_message") else {
        return;
    };
    let message = message.trim().to_string();
    let folded = match map.get("source") {
        None | Some(Value::Null) => message,
        Some(Value::String(source)) if source.contains(&message) => source.clone(),
        Some(Value::String(source)) => format!("{source} · {message}"),
        // A non-string `source` is the writer's own shape: leave both.
        Some(_) => return,
    };
    map.remove("source_message");
    map.insert("source".to_string(), Value::String(folded));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const REF_KEY: &str = "decision_ref";

    /// Held by every test here that reads or sets [`PAUSE_ENV`].
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    const NOW: &str = "2026-12-01T00:00:00+00:00";

    fn decision(id: &str, project: Option<&str>, reference: &str) -> Memory {
        let mut row = NewMemory::new(id, "d", NOW);
        row.memory_type = DECISION.to_string();
        row.project = project.map(str::to_string);
        row.metadata = json!({ REF_KEY: reference });
        crate::db::memory_row::MemoryRow::from_new(&row).to_memory()
    }

    fn new_row(project: Option<&str>, reference: &str) -> NewMemory {
        let mut row = NewMemory::new("new", "d", NOW);
        row.memory_type = DECISION.to_string();
        row.project = project.map(str::to_string);
        row.metadata = json!({ REF_KEY: reference, "rationale": "r" });
        row
    }

    fn refused(result: Result<impl std::fmt::Debug>) -> String {
        match result {
            Err(StoreError::Invalid(message)) => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn with_type(mut memory: Memory, kind: &str) -> Memory {
        memory.memory_type = Some(kind.to_string());
        memory
    }

    #[test]
    fn next_is_a_request_only_on_its_own_kind_with_a_project() {
        let _env = env_lock();
        let next = json!({ "decision_ref": " next " });
        assert_eq!(
            request(DECISION, Some("p"), &next).unwrap(),
            RefRequest::Next(Log::Decision)
        );
        assert!(
            refused(request("fact", Some("p"), &next)).contains("only for memory_type decision")
        );
        assert!(refused(request(DECISION, None, &next)).contains("needs a project"));
        assert!(refused(request(DECISION, Some("  "), &next)).contains("needs a project"));
        let question = json!({ "question_ref": "next" });
        assert_eq!(
            request("question", Some("p"), &question).unwrap(),
            RefRequest::Next(Log::Question)
        );
        assert_eq!(
            refused(request(DECISION, Some("p"), &question)),
            "question_ref \"next\" is only for memory_type question"
        );
    }

    #[test]
    fn only_a_legacy_d_number_on_a_decision_is_claimed() {
        let claim = |kind: &str, r: &str| request(kind, Some("p"), &json!({ REF_KEY: r })).unwrap();
        assert_eq!(claim(DECISION, "D12"), RefRequest::Claim("D12".into()));
        assert_eq!(claim(DECISION, "D93b"), RefRequest::Claim("D93b".into()));
        assert_eq!(claim(DECISION, "D1000"), RefRequest::Claim("D1000".into()));
        assert_eq!(claim(DECISION, "D1001"), RefRequest::None);
        assert_eq!(claim(DECISION, "entry-rule"), RefRequest::None);
        assert_eq!(claim(DECISION, "mux-2026-11-03-1"), RefRequest::None);
        assert_eq!(claim("fact", "D12"), RefRequest::None);
        assert_eq!(
            request(DECISION, Some("p"), &json!({})).unwrap(),
            RefRequest::None
        );
        assert_eq!(
            request(DECISION, Some("p"), &json!({ REF_KEY: 7 })).unwrap(),
            RefRequest::None
        );
    }

    #[test]
    fn legacy_d443_alone_gives_d1001_and_an_empty_store_too() {
        let mut row = new_row(Some("p"), NEXT);
        assign_next(Log::Decision, &[decision("a", Some("x"), "D443")], &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], "D1001");
        assert_eq!(row.metadata["rationale"], "r");

        let mut row = new_row(Some("p"), NEXT);
        assign_next(Log::Decision, &[], &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], "D1001");
    }

    #[test]
    fn next_takes_one_past_the_highest_held_in_any_project_or_type() {
        let held = [
            decision("a", Some("p"), "D999"),
            decision("b", Some("other"), "D1001"),
            with_type(decision("c", Some("third"), "D1004b"), "fact"),
            decision("d", Some("p"), "entry-rule"),
        ];
        let mut row = new_row(Some("p"), NEXT);
        assign_next(Log::Decision, &held, &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], "D1005");
    }

    #[test]
    fn question_numbers_are_their_own_sequence() {
        let mut held = decision("a", Some("p"), "D1200");
        held.metadata = json!({ "decision_ref": "D1200", "question_ref": "Q1003" });
        let mut row = new_row(Some("p"), NEXT);
        assign_next(Log::Question, &[held], &mut row).unwrap();
        assert_eq!(row.metadata["question_ref"], "Q1004");
    }

    #[test]
    fn next_at_the_last_number_is_refused_and_the_row_is_untouched() {
        let held = [decision("a", Some("p"), &format!("D{}", u32::MAX))];
        let mut row = new_row(Some("p"), NEXT);
        let message = refused(assign_next(Log::Decision, &held, &mut row));
        assert_eq!(
            message,
            format!(
                "no D-number is left after D{}; save without a ref",
                u32::MAX
            )
        );
        assert_eq!(row.metadata[REF_KEY], NEXT);

        let below = [decision("a", Some("p"), &format!("D{}", u32::MAX - 1))];
        let mut row = new_row(Some("p"), NEXT);
        assign_next(Log::Decision, &below, &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], format!("D{}", u32::MAX));
    }

    #[test]
    fn a_taken_legacy_number_is_refused_naming_its_holder() {
        let held = [decision("mem_a", Some("p"), " D7 ")];
        let mut row = new_row(Some("p"), "D7");
        let message = refused(claim("D7", &held, &mut row));
        assert_eq!(message, "D7 is taken in p by mem_a; pass \"next\"");
    }

    #[test]
    fn a_padded_or_unpadded_spelling_of_a_held_number_is_taken() {
        for (held_ref, claimed) in [("D012", "D12"), ("D12", "D012")] {
            let held = [decision("mem_a", Some("p"), held_ref)];
            let mut row = new_row(Some("p"), claimed);
            let message = refused(claim(claimed, &held, &mut row));
            assert_eq!(
                message,
                format!("{claimed} is taken in p by mem_a; pass \"next\"")
            );
        }
        let held = [decision("a", Some("p"), "D012")];
        let mut row = new_row(Some("p"), "D12b");
        claim("D12b", &held, &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], "D12b");
    }

    #[test]
    fn a_hidden_holder_keeps_its_number_but_is_not_named() {
        let mut sensitive = decision("mem_secret", Some("p"), "D7");
        sensitive.sensitive = true;
        let mut tombstone = decision("mem_gone", Some("p"), "D8");
        tombstone.deleted_at = Some(NOW.to_string());
        let held = [sensitive, tombstone];
        for claimed in ["D7", "D8"] {
            let mut row = new_row(Some("p"), claimed);
            let message = refused(claim(claimed, &held, &mut row));
            assert_eq!(message, format!("{claimed} is taken in p; pass \"next\""));
        }
    }

    #[test]
    fn a_free_number_or_one_held_elsewhere_is_kept_trimmed() {
        let held = [
            decision("a", Some("other"), "D7"),
            decision("b", Some("p"), "D7b"),
        ];
        let mut row = new_row(Some("p"), " D7 ");
        claim("D7", &held, &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], "D7");
    }

    #[test]
    fn the_guard_refuses_a_global_ref_the_row_did_not_hold() {
        for (key, reference) in [
            ("decision_ref", "D1001"),
            ("decision_ref", " D1001b "),
            ("question_ref", "Q1001"),
            ("decision_ref", "D10001"),
        ] {
            let after = json!({ key: reference });
            assert_eq!(
                refused(guard(None, &after)),
                format!(
                    "{} is a global number: only {key} \"next\" issues one",
                    reference.trim()
                )
            );
            assert!(guard(Some(&json!({ key: "D7" })), &after).is_err());
        }
        assert!(guard(None, &json!({ "decision_ref": "D1000" })).is_ok());
        assert!(guard(None, &json!({ "question_ref": "Q12" })).is_ok());
        assert!(guard(None, &json!({ "decision_ref": "next" })).is_ok());
        assert!(guard(None, &json!({ "decision_ref": "gui-design D1001" })).is_ok());
    }

    #[test]
    fn the_guard_lets_a_row_keep_or_respell_the_ref_it_holds() {
        let before = json!({ "decision_ref": "D1001" });
        assert!(guard(Some(&before), &json!({ "decision_ref": " D1001 " })).is_ok());
        assert!(guard(Some(&before), &json!({ "decision_ref": "D01001" })).is_ok());
        assert!(guard(Some(&before), &json!({ "decision_ref": "D1001b" })).is_err());
        assert!(guard(Some(&before), &json!({ "decision_ref": "D1002" })).is_err());
    }

    #[test]
    fn an_update_keeps_an_issued_ref_and_refuses_clearing_or_retyping() {
        let stored = decision("mem_a", Some("p"), "D1001");
        let mut replaced = json!({ "rationale": "new", "tag": "[Stated]" });
        keep_on_update(&stored, None, Some(&mut replaced)).unwrap();
        assert_eq!(
            replaced,
            json!({ "rationale": "new", "tag": "stated", REF_KEY: "D1001" })
        );
        let mut respelled = json!({ REF_KEY: " D01001 " });
        keep_on_update(&stored, None, Some(&mut respelled)).unwrap();
        assert_eq!(respelled[REF_KEY], "D1001");
        for cleared in [
            json!({ REF_KEY: "" }),
            json!({ REF_KEY: null }),
            json!({ REF_KEY: "D1002" }),
        ] {
            let mut cleared = cleared;
            assert_eq!(
                refused(keep_on_update(&stored, None, Some(&mut cleared))),
                "D1001 is a global number: an update cannot change or clear it"
            );
        }
        assert_eq!(
            refused(keep_on_update(&stored, Some("fact"), None)),
            "D1001 is a global number: a row holding one stays a decision"
        );
        keep_on_update(&stored, Some(DECISION), None).unwrap();
    }

    #[test]
    fn an_update_of_a_legacy_or_ref_less_row_is_left_alone() {
        let legacy = decision("mem_a", Some("p"), "D44");
        let mut cleared = json!({ "tag": "[Stated]" });
        keep_on_update(&legacy, Some("fact"), Some(&mut cleared)).unwrap();
        assert_eq!(cleared, json!({ "tag": "[Stated]" }));
    }

    #[test]
    fn a_numbered_decision_needs_a_known_tag_and_a_source() {
        let ok = json!({ "tag": "agreed", "source": "card #1" });
        assert!(check_tag_and_source(&ok).is_ok());
        for (metadata, says) in [
            (json!({ "source": "s" }), "got none"),
            (json!({ "tag": "maybe", "source": "s" }), "got \"maybe\""),
            (json!({ "tag": "stated" }), "needs metadata.source"),
            (
                json!({ "tag": "stated", "source": "  " }),
                "needs metadata.source",
            ),
            (
                json!({ "tag": "stated", "source": 7 }),
                "needs metadata.source",
            ),
        ] {
            assert!(
                refused(check_tag_and_source(&metadata)).contains(says),
                "{metadata}"
            );
        }
    }

    #[test]
    fn numbering_reads_the_pause_switch() {
        let _env = env_lock();
        let next = json!({ REF_KEY: NEXT });
        for (value, says) in [
            ("paused", "global numbering is paused; save without a ref"),
            ("", "is neither \"on\" nor \"paused\""),
            ("off", "is neither \"on\" nor \"paused\""),
        ] {
            crate::test_env::set_var(PAUSE_ENV, value);
            assert!(
                refused(request(DECISION, Some("p"), &next)).contains(says),
                "{value}"
            );
            // A legacy number and no number still save.
            assert!(request(DECISION, Some("p"), &json!({ REF_KEY: "D7" })).is_ok());
        }
        crate::test_env::set_var(PAUSE_ENV, " on ");
        assert!(request(DECISION, Some("p"), &next).is_ok());
        crate::test_env::remove_var(PAUSE_ENV);
        assert!(request(DECISION, Some("p"), &next).is_ok());
    }

    #[test]
    fn a_decision_tag_loses_brackets_and_case() {
        let mut metadata = json!({ "tag": " [Stated] ", "other": "[x]" });
        normalise(DECISION, &mut metadata);
        assert_eq!(metadata, json!({ "tag": "stated", "other": "[x]" }));
    }

    #[test]
    fn source_message_folds_into_source() {
        let fold = |metadata: Value| {
            let mut metadata = metadata;
            normalise(DECISION, &mut metadata);
            metadata
        };
        assert_eq!(
            fold(json!({ "source_message": " cmsg_1 " })),
            json!({ "source": "cmsg_1" })
        );
        assert_eq!(
            fold(json!({ "source": "Nano, card cmsg_1", "source_message": "cmsg_1" })),
            json!({ "source": "Nano, card cmsg_1" })
        );
        assert_eq!(
            fold(json!({ "source": "Nano said yes", "source_message": "cmsg_1" })),
            json!({ "source": "Nano said yes · cmsg_1" })
        );
        let odd = json!({ "source": { "url": "u" }, "source_message": "cmsg_1" });
        assert_eq!(fold(odd.clone()), odd);
    }

    #[test]
    fn other_kinds_are_not_normalised() {
        let mut metadata = json!({ "tag": "[Stated]", "source_message": "m" });
        normalise("fact", &mut metadata);
        assert_eq!(
            metadata,
            json!({ "tag": "[Stated]", "source_message": "m" })
        );
    }
}
