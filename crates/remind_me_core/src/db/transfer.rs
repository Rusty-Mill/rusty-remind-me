//! Raw row transfer between backends (R4, card #1756).
//!
//! The use-case ports have no "every row" or "insert this row as it is", and
//! a store copy needs both. [`TransferStore`] is that, one [`Group`] at a time:
//! rows leave as JSON objects of their stored columns and arrive exactly as
//! they left. An import is not a write the application made: it queues no
//! outbox entry, records no revision and applies no rule. The first groups
//! are the small ones with no hidden state; the rest follow in their own
//! changes (clusters (b) to (d) of `docs/design/sqlite-r4-migration.md`).

use super::backend::BackendLock;
use super::{Result, Store, StoreError};
use serde_json::{Map, Value};

/// One stored row: column name to value.
pub type Row = Map<String, Value>;

/// The table groups a backend can export and import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Feedback,
    Promotions,
    Associations,
}

impl Group {
    /// Every group, in the order a copy moves them.
    pub const ALL: [Group; 3] = [Group::Feedback, Group::Promotions, Group::Associations];

    /// The stored columns of a row, in table order.
    #[must_use]
    pub const fn columns(self) -> &'static [&'static str] {
        match self {
            Group::Feedback => &[
                "id",
                "memory_id",
                "query",
                "query_tokens",
                "signal",
                "magnitude",
                "created_at",
            ],
            Group::Promotions => &["promoted_id", "source_id", "rung", "promoted_at"],
            Group::Associations => &["memory_id_a", "memory_id_b", "weight", "updated_at"],
        }
    }

    /// The columns that make a row's key, which no two rows share.
    #[must_use]
    pub const fn key(self) -> &'static [&'static str] {
        match self {
            Group::Feedback => &["id"],
            Group::Promotions => &["promoted_id", "source_id"],
            Group::Associations => &["memory_id_a", "memory_id_b"],
        }
    }
}

/// What a backend must offer for [`Group`]s (ADR-0035). [`conformance`]
/// holds the behaviour every implementation must show.
pub trait TransferStore {
    /// Call `visit` with every stored row of `group`, ordered by key, one at
    /// a time. Stops at the first error `visit` returns.
    ///
    /// # Errors
    ///
    /// The backend's error, or `visit`'s.
    fn export_rows(&self, group: Group, visit: &mut dyn FnMut(Row) -> Result<()>) -> Result<()>;

    /// Store `row` exactly as exported. A key already held, a missing or
    /// extra column, or a value of the wrong type is refused.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a row that is not a row of `group`, or the
    /// backend's error.
    fn import_row(&mut self, group: Group, row: &Row) -> Result<()>;
}

/// Reject a row that is not a well-formed row of `group`: exactly its
/// columns, each of the stored type, with the table's own rules (a feedback
/// signal is `helpful` or `unhelpful`). Both backends call this first, so
/// they refuse the same rows.
pub(crate) fn validate(group: Group, row: &Row) -> Result<()> {
    let columns = group.columns();
    if row.len() != columns.len() || !columns.iter().all(|c| row.contains_key(*c)) {
        return Err(StoreError::Invalid(format!(
            "a {group:?} row carries exactly {columns:?}; got {:?}",
            row.keys().collect::<Vec<_>>()
        )));
    }
    for column in columns {
        let ok = match (group, *column) {
            // A real, as stored: an integer would come back as a float.
            (Group::Feedback, "magnitude") => row[*column].is_f64(),
            (Group::Associations, "weight") => row[*column].is_i64(),
            _ => row[*column].is_string(),
        };
        if !ok {
            return Err(StoreError::Invalid(format!(
                "{group:?} column {column} has the wrong type: {}",
                row[*column]
            )));
        }
    }
    if group == Group::Feedback && !matches!(text(row, "signal")?, "helpful" | "unhelpful") {
        return Err(StoreError::Invalid(format!(
            "feedback signal {} is neither helpful nor unhelpful",
            row["signal"]
        )));
    }
    Ok(())
}

pub(crate) fn text<'r>(row: &'r Row, column: &str) -> Result<&'r str> {
    row.get(column)
        .and_then(Value::as_str)
        .ok_or_else(|| StoreError::Invalid(format!("column {column} must be text")))
}

pub(crate) fn int(row: &Row, column: &str) -> Result<i64> {
    row.get(column)
        .and_then(Value::as_i64)
        .ok_or_else(|| StoreError::Invalid(format!("column {column} must be an integer")))
}

pub(crate) fn real(row: &Row, column: &str) -> Result<f64> {
    row.get(column)
        .and_then(Value::as_f64)
        .ok_or_else(|| StoreError::Invalid(format!("column {column} must be a number")))
}

/// The row groups of a [`Store`], one locked call at a time.
pub struct Transfer<'c> {
    backend: &'c BackendLock,
}

impl<'c> Transfer<'c> {
    pub fn new(store: &'c Store<'_>) -> Self {
        Self {
            backend: store.backend(),
        }
    }

    /// See [`TransferStore::export_rows`].
    pub fn export_rows(
        &self,
        group: Group,
        visit: &mut dyn FnMut(Row) -> Result<()>,
    ) -> Result<()> {
        TransferStore::export_rows(&*self.backend.lock()?, group, visit)
    }

    /// See [`TransferStore::import_row`].
    pub fn import_row(&self, group: Group, row: &Row) -> Result<()> {
        TransferStore::import_row(&mut *self.backend.lock()?, group, row)
    }
}

/// The behaviour every [`TransferStore`] must show, run against each
/// backend by [`transfer_conformance`].
#[doc(hidden)]
pub mod conformance {
    use super::{Group, Row, TransferStore};
    use serde_json::{json, Value};

    fn rows(group: Group) -> Vec<Row> {
        let object = |v: Value| match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        };
        match group {
            Group::Feedback => vec![
                object(
                    json!({"id": "f2", "memory_id": "m1", "query": "Q two", "query_tokens": "q two",
                    "signal": "unhelpful", "magnitude": 0.25, "created_at": "2026-12-01T00:00:00+00:00"}),
                ),
                object(
                    json!({"id": "f1", "memory_id": "m1", "query": "Q one", "query_tokens": "q one",
                    "signal": "helpful", "magnitude": 1.0, "created_at": "2026-12-02T00:00:00+00:00"}),
                ),
            ],
            Group::Promotions => vec![
                object(
                    json!({"promoted_id": "p2", "source_id": "s1", "rung": "fact",
                    "promoted_at": "2026-12-01T00:00:00+00:00"}),
                ),
                object(
                    json!({"promoted_id": "p1", "source_id": "s2", "rung": "scenario",
                    "promoted_at": "2026-12-02T00:00:00+00:00"}),
                ),
            ],
            Group::Associations => vec![
                object(
                    json!({"memory_id_a": "m2", "memory_id_b": "m3", "weight": 4,
                    "updated_at": "2026-12-01T00:00:00+00:00"}),
                ),
                object(
                    json!({"memory_id_a": "m1", "memory_id_b": "m2", "weight": 1,
                    "updated_at": "2026-12-02T00:00:00+00:00"}),
                ),
            ],
        }
    }

    fn exported(store: &dyn TransferStore, group: Group) -> Vec<Row> {
        let mut out = Vec::new();
        store
            .export_rows(group, &mut |r| {
                out.push(r);
                Ok(())
            })
            .unwrap();
        out
    }

    /// What goes in comes out, every column, ordered by key.
    pub fn export_returns_what_import_stored(store: &mut dyn TransferStore) {
        for group in Group::ALL {
            assert!(exported(store, group).is_empty(), "{group:?} starts empty");
            let mut want = rows(group);
            for row in &want {
                store.import_row(group, row).unwrap();
            }
            let key = |r: &Row| -> Vec<String> {
                group.key().iter().map(|c| r[*c].to_string()).collect()
            };
            want.sort_by_key(|r| key(r));
            assert_eq!(exported(store, group), want, "{group:?}");
        }
    }

    /// A key already held, a row of the wrong shape and a value of the wrong
    /// type are refused, and leave what was stored as it was.
    pub fn a_bad_row_is_refused_and_changes_nothing(store: &mut dyn TransferStore) {
        for group in Group::ALL {
            let good = rows(group).remove(0);
            store.import_row(group, &good).unwrap();
            assert!(
                store.import_row(group, &good).is_err(),
                "{group:?} duplicate"
            );

            let mut short = rows(group).remove(1);
            short.remove(group.columns()[group.columns().len() - 1]);
            assert!(store.import_row(group, &short).is_err(), "{group:?} short");

            let mut extra = rows(group).remove(1);
            extra.insert("surprise".into(), json!(1));
            assert!(store.import_row(group, &extra).is_err(), "{group:?} extra");

            let mut typed = rows(group).remove(1);
            let last = group.columns()[group.columns().len() - 1];
            typed.insert(last.into(), json!(7));
            assert!(store.import_row(group, &typed).is_err(), "{group:?} typed");

            assert_eq!(exported(store, group), vec![good], "{group:?} unchanged");
        }
    }

    /// A magnitude is a stored real: an integer would export as a float, so
    /// it is refused rather than changed.
    pub fn feedback_refuses_an_integer_magnitude(store: &mut dyn TransferStore) {
        for magnitude in [json!(1), json!(9_007_199_254_740_993_i64)] {
            let mut row = rows(Group::Feedback).remove(0);
            row.insert("magnitude".into(), magnitude);
            assert!(store.import_row(Group::Feedback, &row).is_err());
        }
        assert!(exported(store, Group::Feedback).is_empty());
    }

    /// Feedback has a two-valued signal: anything else is refused.
    pub fn feedback_refuses_an_unknown_signal(store: &mut dyn TransferStore) {
        let mut row = rows(Group::Feedback).remove(0);
        row.insert("signal".into(), json!("meh"));
        assert!(store.import_row(Group::Feedback, &row).is_err());
        assert!(exported(store, Group::Feedback).is_empty());
    }
}

/// Run the conformance suite against the store `$make` builds.
#[doc(hidden)]
#[macro_export]
macro_rules! transfer_conformance {
    ($make:expr) => {
        use $crate::db::transfer::conformance;

        #[test]
        fn export_returns_what_import_stored() {
            conformance::export_returns_what_import_stored(&mut $make);
        }
        #[test]
        fn a_bad_row_is_refused_and_changes_nothing() {
            conformance::a_bad_row_is_refused_and_changes_nothing(&mut $make);
        }
        #[test]
        fn feedback_refuses_an_integer_magnitude() {
            conformance::feedback_refuses_an_integer_magnitude(&mut $make);
        }
        #[test]
        fn feedback_refuses_an_unknown_signal() {
            conformance::feedback_refuses_an_unknown_signal(&mut $make);
        }
    };
}
#[doc(hidden)]
pub use crate::transfer_conformance;
