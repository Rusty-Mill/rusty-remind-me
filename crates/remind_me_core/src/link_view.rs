//! The read side of record links (card #1910, `docs/design/record-links.md`,
//! "Privacy and visibility" and "Read and export"): what a caller may see
//! of a record's links, and the ids behind a `linked_to` / `linked_from`
//! filter.
//!
//! A link shows only when **both** ends pass the caller's [`Gate`]. A link
//! to a hidden end is left out, not masked: no id, number, title, note or
//! count reveals it, and a filter on a hidden record answers like one on an
//! unknown id. Core only: nothing here is a tool argument yet.

use crate::context::ScopeFilter;
use crate::db::links::{Link, Links};
use crate::db::memories::Memories;
use crate::db::{Result, Store};
use crate::links::Rel;
use crate::models::Memory;
use serde::Serialize;

const TITLE_CHARS: usize = 80;

/// What a caller may read: the gates a search applies to a record.
#[derive(Debug, Clone, Default)]
pub struct Gate {
    /// Show records marked sensitive.
    pub include_sensitive: bool,
    /// The caller's project/branch/session/writer scope.
    pub scope: ScopeFilter,
}

impl Gate {
    /// Whether `memory` is visible: live, not quarantined, not sensitive
    /// unless asked for, and inside the scope.
    #[must_use]
    pub fn admits(&self, memory: &Memory) -> bool {
        memory.deleted_at.is_none()
            && (self.include_sensitive || !memory.sensitive)
            && !crate::quarantine::is_quarantined(&memory.metadata)
            && self.scope.matches_memory(memory)
    }
}

/// The other end of a link, as a caller may see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ref {
    /// How the link reads from this record: `answers`, or `answered_by`
    /// for a link arriving here.
    pub rel: String,
    pub id: String,
    pub kind: Option<String>,
    /// `D12` or `Q1048` when the record holds one.
    pub number: Option<String>,
    /// First line of the record, shortened. Empty for a dialog whose text is
    /// in the dialog store.
    pub title: String,
}

/// A record's links in both directions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct View {
    pub links: Vec<Ref>,
    pub linked_from: Vec<Ref>,
}

/// Which end of a link a record is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The link starts at the record (`links`, `linked_from`'s mirror).
    From,
    /// The link arrives at the record.
    To,
}

fn number(memory: &Memory) -> Option<String> {
    ["decision_ref", "question_ref"]
        .iter()
        .find_map(|k| memory.metadata.get(*k).and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
}

fn title(memory: &Memory) -> String {
    if crate::dialog::is_stub(memory) {
        return String::new();
    }
    let line = memory.content.lines().next().unwrap_or_default().trim();
    let mut title: String = line.chars().take(TITLE_CHARS).collect();
    if line.chars().count() > TITLE_CHARS {
        title.push('…');
    }
    title
}

fn reference(rel: String, other: &Memory) -> Ref {
    Ref {
        rel,
        id: other.id.clone(),
        kind: other.memory_type.clone(),
        number: number(other),
        title: title(other),
    }
}

/// The visible links of `id` with the visible record at the far end of each,
/// oldest first. `id` itself must pass the gate or nothing is found.
fn visible(store: &Store<'_>, id: &str, end: End, gate: &Gate) -> Result<Vec<(Link, Memory)>> {
    let memories = Memories::new(store);
    let Some(me) = memories.get_live(id)?.filter(|m| gate.admits(m)) else {
        return Ok(Vec::new());
    };
    let links = Links::new(store);
    let found = match end {
        End::From => links.from(&me.id, None)?,
        End::To => links.to(&me.id, None)?,
    };
    let mut out = Vec::new();
    for link in found {
        let far = if end == End::From {
            &link.to_id
        } else {
            &link.from_id
        };
        if let Some(other) = memories.get_live(far)?.filter(|m| gate.admits(m)) {
            out.push((link, other));
        }
    }
    Ok(out)
}

/// `id`'s links and the links arriving at it, hidden ends left out.
///
/// # Errors
///
/// The store's error if a read fails.
pub fn view(store: &Store<'_>, id: &str, gate: &Gate) -> Result<View> {
    let named = |link: &Link, end: End| match (end, Rel::parse(&link.rel)) {
        (End::To, Some(rel)) => rel.reverse().to_string(),
        _ => link.rel.clone(),
    };
    // One state of the store for both directions and every end checked.
    store.read_consistent(|store| {
        let side = |end| -> Result<Vec<Ref>> {
            Ok(visible(store, id, end, gate)?
                .into_iter()
                .map(|(link, other)| reference(named(&link, end), &other))
                .collect())
        };
        Ok(View {
            links: side(End::From)?,
            linked_from: side(End::To)?,
        })
    })
}

/// The ids of the visible records at the other end of `id`'s links of `rel`
/// (any when `None`): what a `linked_to` (`id` is the `From` end) or
/// `linked_from` (`To`) search filter matches on. A hidden or unknown `id`
/// gives nothing, the same either way.
///
/// # Errors
///
/// The store's error if a read fails.
pub fn linked_ids(
    store: &Store<'_>,
    id: &str,
    end: End,
    rel: Option<Rel>,
    gate: &Gate,
) -> Result<Vec<String>> {
    store.read_consistent(|store| {
        Ok(visible(store, id, end, gate)?
            .into_iter()
            .filter(|(link, _)| rel.is_none_or(|r| link.rel == r.as_str()))
            .map(|(_, other)| other.id)
            .collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memories::NewMemory;
    use crate::db::Database;
    use crate::link_write::{self, Request};
    use serde_json::json;

    const T: &str = "2026-12-28T00:00:00+00:00";

    fn put(
        store: &Store<'_>,
        id: &str,
        kind: &str,
        meta: serde_json::Value,
        edit: impl Fn(&mut NewMemory),
    ) {
        let mut row = NewMemory::new(id, format!("{id} first line\nsecond"), T);
        row.memory_type = kind.to_string();
        row.metadata = meta;
        edit(&mut row);
        Memories::new(store).insert(&row).unwrap();
    }

    fn link(store: &Store<'_>, from: &str, rel: &str, to: &str) {
        let req = Request {
            from,
            rel,
            to,
            written_by: "t",
            note: Some("a note"),
            at: T,
        };
        link_write::add(store, &req).unwrap().unwrap();
    }

    fn fixture() -> Database {
        let db = Database::open_in_memory().unwrap();
        {
            let s = db.store();
            put(
                &s,
                "d1",
                "decision",
                json!({ "decision_ref": "D12" }),
                |_| {},
            );
            put(
                &s,
                "q1",
                "question",
                json!({ "question_ref": "Q1048" }),
                |_| {},
            );
            put(&s, "f1", "fact", json!({}), |_| {});
            link(&s, "d1", "answers", "q1");
            link(&s, "d1", "relates_to", "f1");
        }
        db
    }

    #[test]
    fn both_directions_show_with_kind_number_title_and_reverse_names() {
        let db = fixture();
        let s = db.store();
        let d = view(&s, "d1", &Gate::default()).unwrap();
        assert_eq!(d.links.len(), 2);
        let answers = d.links.iter().find(|r| r.rel == "answers").unwrap();
        assert_eq!(
            (
                answers.id.as_str(),
                answers.kind.as_deref(),
                answers.number.as_deref(),
                answers.title.as_str()
            ),
            ("q1", Some("question"), Some("Q1048"), "q1 first line")
        );
        assert!(d.linked_from.is_empty());
        let q = view(&s, "q1", &Gate::default()).unwrap();
        assert_eq!(q.linked_from.len(), 1);
        assert_eq!(
            (
                q.linked_from[0].rel.as_str(),
                q.linked_from[0].number.as_deref()
            ),
            ("answered_by", Some("D12"))
        );
    }

    /// A store where `q1` is hidden by `hide`, and the gate that hides it.
    fn hidden(hide: &str) -> (Database, Gate) {
        let db = Database::open_in_memory().unwrap();
        {
            let s = db.store();
            put(
                &s,
                "d1",
                "decision",
                json!({ "decision_ref": "D12" }),
                |r| r.project = Some("mill".into()),
            );
            put(&s, "f1", "fact", json!({}), |r| {
                r.project = Some("mill".into())
            });
            put(
                &s,
                "q1",
                "question",
                json!({ "question_ref": "Q1048", "quarantined": hide == "quarantine" }),
                |r| {
                    r.sensitive = hide == "sensitive";
                    r.project = Some(if hide == "scope" { "other" } else { "mill" }.into());
                },
            );
            link(&s, "d1", "answers", "q1");
            link(&s, "d1", "relates_to", "f1");
        }
        let mut gate = Gate::default();
        gate.scope.project = Some("mill".into());
        (db, gate)
    }

    #[test]
    fn a_hidden_end_hides_the_link_in_every_direction_filter_and_count() {
        for hide in ["sensitive", "quarantine", "scope"] {
            let (db, gate) = hidden(hide);
            let s = db.store();
            // The decision sees only its visible link; nothing names q1.
            let d = view(&s, "d1", &gate).unwrap();
            assert_eq!(d.links.len(), 1, "{hide}: {d:?}");
            assert_eq!(d.links[0].id, "f1");
            let all = format!("{d:?}");
            assert!(
                !all.contains("q1") && !all.contains("Q1048"),
                "{hide} leaked: {all}"
            );
            // Seen from the hidden end, nothing is found: as for an unknown id.
            assert_eq!(view(&s, "q1", &gate).unwrap(), View::default(), "{hide}");
            assert_eq!(view(&s, "no-such", &gate).unwrap(), View::default());
            // Filters and counts agree.
            assert_eq!(
                linked_ids(&s, "d1", End::From, Some(Rel::Answers), &gate).unwrap(),
                Vec::<String>::new(),
                "{hide}"
            );
            assert_eq!(
                linked_ids(&s, "q1", End::To, None, &gate).unwrap(),
                Vec::<String>::new(),
                "{hide}"
            );
            assert_eq!(
                linked_ids(&s, "d1", End::From, None, &gate).unwrap(),
                ["f1"],
                "{hide}"
            );
        }
    }

    #[test]
    fn a_consistent_read_keeps_a_background_writer_out_until_it_ends() {
        let dir = std::env::temp_dir().join(format!("link_view_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::create_sqlite(&dir.join("memory.db")).unwrap();
        put(&db.store(), "m0", "fact", json!({}), |_| {});
        let source = db.store().secondary_source().unwrap();
        let count = |s: &Store<'_>| Memories::new(s).all_live().unwrap().len();
        let store = db.store();
        let (before, during) = store
            .read_consistent(|s| -> Result<(usize, usize)> {
                let writer = std::thread::spawn(move || {
                    let row = NewMemory::new("m1", "late", T);
                    Memories::new(&source.store()).insert(&row).unwrap();
                });
                let before = count(s);
                std::thread::sleep(std::time::Duration::from_millis(300));
                let during = count(s);
                // Leave the writer to finish after the hold.
                std::mem::forget(writer);
                Ok((before, during))
            })
            .unwrap();
        assert_eq!((before, during), (1, 1), "no write landed mid-read");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(count(&store), 2, "the writer landed once the read ended");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wider_gate_shows_what_a_narrower_one_hides() {
        let (db, mut gate) = hidden("sensitive");
        let s = db.store();
        assert_eq!(view(&s, "d1", &gate).unwrap().links.len(), 1);
        gate.include_sensitive = true;
        assert_eq!(view(&s, "d1", &gate).unwrap().links.len(), 2);
        assert_eq!(
            linked_ids(&s, "d1", End::From, Some(Rel::Answers), &gate).unwrap(),
            ["q1"]
        );
    }

    #[test]
    fn a_dialog_stub_shows_no_title_and_a_long_first_line_is_cut() {
        let db = Database::open_in_memory().unwrap();
        let s = db.store();
        put(&s, "f1", "fact", json!({}), |r| {
            r.content = format!("{}\nmore", "x".repeat(200))
        });
        put(&s, "dlg", "fact", json!({ "dialog_store": true }), |r| {
            r.content = String::new()
        });
        link(&s, "f1", "from_dialog", "dlg");
        let v = view(&s, "f1", &Gate::default()).unwrap();
        assert_eq!(v.links[0].title, "");
        let back = view(&s, "dlg", &Gate::default()).unwrap();
        assert_eq!(back.linked_from[0].rel, "dialog_of");
        assert_eq!(back.linked_from[0].title.chars().count(), TITLE_CHARS + 1);
        assert!(back.linked_from[0].title.ends_with('…'));
    }
}
