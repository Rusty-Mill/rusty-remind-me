//! Decision numbers assigned on write (pack D192, D193).
//!
//! A decision saved with `metadata.decision_ref: "next"` gets its
//! project's next `D<n>` inside the add's transaction, so two writers can
//! never take the same number. An explicit `D<n>` that another decision in
//! the project already holds is refused. Every number a decision ever held
//! stays taken: superseded, resolved and tombstoned decisions count. A
//! store that doesn't sync removes a deleted row outright, so the number
//! of a decision deleted there can be given out again.
//! Refs of any other form (Millwright slugs, mux dated refs) are stored as
//! written. The decision's `tag` and `source` are put in one shape.
//!
//! Only `remind_me_add` and the adds that share its path do this; updates
//! and the decisions import are unchanged (D192, Q48).

use crate::db::memories::{Memories, NewMemory};
use crate::db::{Result, Store, StoreError};
use crate::decisions_log::ref_number;
use crate::models::Memory;
use serde_json::{Map, Value};

/// The `decision_ref` value that asks the server for the next number.
pub const NEXT: &str = "next";

const DECISION: &str = "decision";
const REF_KEY: &str = "decision_ref";

/// What a new memory's `decision_ref` asks of the write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RefRequest {
    /// Nothing: no ref, a non-decision, or a ref not of the `D<n>` form.
    None,
    /// Assign the project's next `D<n>`.
    Next,
    /// Keep this `D<n>`, refused if another decision holds it.
    Claim(String),
}

impl RefRequest {
    /// Whether the write must run in a transaction to read and write the
    /// project's numbers together.
    pub(crate) fn needs_store(&self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Read `metadata.decision_ref` for a memory of `memory_type` in `project`,
/// refusing `next` on a non-decision or without a project.
pub(crate) fn request(
    memory_type: &str,
    project: Option<&str>,
    metadata: &Value,
) -> Result<RefRequest> {
    let Some(raw) = metadata.get(REF_KEY).and_then(Value::as_str) else {
        return Ok(RefRequest::None);
    };
    let reference = raw.trim();
    if reference == NEXT {
        if memory_type != DECISION {
            return Err(StoreError::Invalid(
                "decision_ref \"next\" is only for memory_type decision".to_string(),
            ));
        }
        if project.is_none_or(|p| p.trim().is_empty()) {
            return Err(StoreError::Invalid(
                "decision_ref \"next\" needs a project".to_string(),
            ));
        }
        return Ok(RefRequest::Next);
    }
    if memory_type == DECISION && ref_number(reference).is_some() {
        return Ok(RefRequest::Claim(reference.to_string()));
    }
    Ok(RefRequest::None)
}

/// Settle `request` against `decisions` (every decision ever kept) for
/// `row`: write the assigned ref into its metadata, or refuse a taken one.
pub(crate) fn settle(
    request: &RefRequest,
    decisions: &[Memory],
    row: &mut NewMemory,
) -> Result<()> {
    let project = row.project.as_deref();
    let in_project = || {
        decisions
            .iter()
            .filter(move |m| m.project.as_deref() == project)
    };
    match request {
        RefRequest::None => Ok(()),
        RefRequest::Next => {
            let highest = in_project()
                .filter_map(|m| stored_ref(m).and_then(ref_number))
                .map(|(n, _)| n)
                .max()
                .unwrap_or(0);
            let next = highest.checked_add(1).ok_or_else(|| {
                StoreError::Invalid(format!(
                    "no D-number is left after D{highest} in {}; give an explicit ref",
                    project.unwrap_or("(no project)")
                ))
            })?;
            set_ref(row, format!("D{next}"));
            Ok(())
        }
        RefRequest::Claim(reference) => {
            // Compared as parsed (number, suffix), so `D012` and `D12` are
            // one number while `D12b` stays its own.
            let identity = ref_number(reference);
            let Some(holder) =
                in_project().find(|m| stored_ref(m).and_then(ref_number) == identity)
            else {
                set_ref(row, reference.clone());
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
    }
}

/// [`settle`] against the decisions in `tx`. Call inside the add's
/// transaction, so no other writer takes the number in between.
pub(crate) fn settle_in(tx: &Store<'_>, request: &RefRequest, row: &mut NewMemory) -> Result<()> {
    if !request.needs_store() {
        return Ok(());
    }
    let decisions = Memories::new(tx).ever_of_type(DECISION)?;
    settle(request, &decisions, row)
}

/// A memory's trimmed `decision_ref`, if it has one.
fn stored_ref(memory: &Memory) -> Option<&str> {
    memory
        .metadata
        .get(REF_KEY)
        .and_then(Value::as_str)
        .map(str::trim)
}

fn set_ref(row: &mut NewMemory, reference: String) {
    if let Some(map) = row.metadata.as_object_mut() {
        map.insert(REF_KEY.to_string(), Value::String(reference));
    }
}

/// Put a decision's `tag` and `source` in one shape (D193 (5)): `tag`
/// without brackets or surrounding space, lowercased; a string
/// `source_message` folded into `source`. Other keys are kept as they are.
pub(crate) fn normalise(memory_type: &str, metadata: &mut Value) {
    if memory_type != DECISION {
        return;
    }
    let Some(map) = metadata.as_object_mut() else {
        return;
    };
    normalise_tag(map);
    fold_source_message(map);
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

    const NOW: &str = "2026-12-01T00:00:00+00:00";

    fn decision(id: &str, project: Option<&str>, reference: &str) -> Memory {
        let mut row = NewMemory::new(id, "d", NOW);
        row.memory_type = DECISION.to_string();
        row.project = project.map(str::to_string);
        row.metadata = json!({ REF_KEY: reference });
        crate::db::engine::memories::MemoryRow::from_new(&row).to_memory()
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

    #[test]
    fn next_is_a_request_only_on_a_decision_with_a_project() {
        let next = json!({ REF_KEY: " next " });
        assert_eq!(
            request(DECISION, Some("p"), &next).unwrap(),
            RefRequest::Next
        );
        assert!(
            refused(request("fact", Some("p"), &next)).contains("only for memory_type decision")
        );
        assert!(refused(request(DECISION, None, &next)).contains("needs a project"));
        assert!(refused(request(DECISION, Some("  "), &next)).contains("needs a project"));
    }

    #[test]
    fn only_a_d_number_on_a_decision_is_claimed() {
        let claim = |kind: &str, r: &str| request(kind, Some("p"), &json!({ REF_KEY: r })).unwrap();
        assert_eq!(claim(DECISION, "D12"), RefRequest::Claim("D12".into()));
        assert_eq!(claim(DECISION, "D93b"), RefRequest::Claim("D93b".into()));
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
    fn next_takes_one_past_the_highest_in_the_project_only() {
        let held = [
            decision("a", Some("p"), "D3"),
            decision("b", Some("p"), "D41b"),
            decision("c", Some("other"), "D99"),
            decision("d", Some("p"), "entry-rule"),
        ];
        let mut row = new_row(Some("p"), NEXT);
        settle(&RefRequest::Next, &held, &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], "D42");
        assert_eq!(row.metadata["rationale"], "r");
    }

    #[test]
    fn next_at_the_last_number_is_refused_and_the_row_is_untouched() {
        let held = [decision("a", Some("p"), &format!("D{}", u32::MAX))];
        let mut row = new_row(Some("p"), NEXT);
        let message = refused(settle(&RefRequest::Next, &held, &mut row));
        assert_eq!(
            message,
            format!(
                "no D-number is left after D{} in p; give an explicit ref",
                u32::MAX
            )
        );
        assert_eq!(row.metadata[REF_KEY], NEXT);

        let below = [decision("a", Some("p"), &format!("D{}", u32::MAX - 1))];
        let mut row = new_row(Some("p"), NEXT);
        settle(&RefRequest::Next, &below, &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], format!("D{}", u32::MAX));
    }

    #[test]
    fn next_in_an_empty_project_is_d1() {
        let mut row = new_row(Some("fresh"), NEXT);
        settle(
            &RefRequest::Next,
            &[decision("c", Some("other"), "D9")],
            &mut row,
        )
        .unwrap();
        assert_eq!(row.metadata[REF_KEY], "D1");
    }

    #[test]
    fn a_taken_number_is_refused_naming_its_holder() {
        let held = [decision("mem_a", Some("p"), " D7 ")];
        let mut row = new_row(Some("p"), "D7");
        let message = refused(settle(&RefRequest::Claim("D7".into()), &held, &mut row));
        assert_eq!(message, "D7 is taken in p by mem_a; pass \"next\"");
    }

    #[test]
    fn a_padded_or_unpadded_spelling_of_a_held_number_is_taken() {
        for (held_ref, claimed) in [("D012", "D12"), ("D12", "D012")] {
            let held = [decision("mem_a", Some("p"), held_ref)];
            let mut row = new_row(Some("p"), claimed);
            let message = refused(settle(&RefRequest::Claim(claimed.into()), &held, &mut row));
            assert_eq!(
                message,
                format!("{claimed} is taken in p by mem_a; pass \"next\"")
            );
        }
        let held = [decision("a", Some("p"), "D012")];
        let mut row = new_row(Some("p"), "D12b");
        settle(&RefRequest::Claim("D12b".into()), &held, &mut row).unwrap();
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
            let message = refused(settle(&RefRequest::Claim(claimed.into()), &held, &mut row));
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
        settle(&RefRequest::Claim("D7".into()), &held, &mut row).unwrap();
        assert_eq!(row.metadata[REF_KEY], "D7");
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
