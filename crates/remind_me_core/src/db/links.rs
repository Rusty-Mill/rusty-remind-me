//! Storage for record links: `links` (card #1910,
//! `docs/design/record-links.md`). One row per link; the reverse reading is
//! shown, never stored.
//!
//! [`LinkStore`] is the port (ADR-0035); the SQLite adapter is in
//! `db::sqlite::links`. [`Links`] is what callers take. The rules stay in
//! [`crate::links`]: the relation vocabulary and who may see a link. This
//! layer is raw: it filters nothing by visibility.

use super::backend::BackendLock;
use super::{Result, Store};

/// A stored link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub id: i64,
    pub from_id: String,
    pub rel: String,
    pub to_id: String,
    pub created_at: String,
    pub written_by: String,
    pub note: Option<String>,
}

/// A link to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLink<'a> {
    pub from_id: &'a str,
    pub rel: &'a str,
    pub to_id: &'a str,
    pub created_at: &'a str,
    pub written_by: &'a str,
    pub note: Option<&'a str>,
}

/// The links table, as a backend stores it (ADR-0035). [`conformance`]
/// holds the behaviour every implementation must show.
pub trait LinkStore {
    /// Store `link`. The id of the new row, or `None` when the same
    /// (from, rel, to) already exists, which is left as it is: a backfill
    /// ledger records only what it actually inserted.
    fn insert_link(&mut self, link: &NewLink<'_>) -> Result<Option<i64>>;

    /// Remove the link (from, rel, to). Whether one was removed.
    fn remove_link(&mut self, from_id: &str, rel: &str, to_id: &str) -> Result<bool>;

    /// Remove the links with these row ids. How many went.
    fn remove_links_by_id(&mut self, ids: &[i64]) -> Result<usize>;

    /// Links leaving `from_id`, optionally of one relation, oldest first
    /// (then id).
    fn links_from(&self, from_id: &str, rel: Option<&str>) -> Result<Vec<Link>>;

    /// Links arriving at `to_id`, optionally of one relation, oldest first
    /// (then id).
    fn links_to(&self, to_id: &str, rel: Option<&str>) -> Result<Vec<Link>>;

    /// Remove every link that starts or ends at `record_id`: part of
    /// deleting a memory. How many went.
    fn unlink_record(&mut self, record_id: &str) -> Result<usize>;

    /// Every link, oldest first (then id): for the parity check.
    fn all_links(&self) -> Result<Vec<Link>>;
}

/// The links table of a [`Store`], one locked call at a time.
pub struct Links<'c> {
    backend: &'c BackendLock,
}

impl<'c> Links<'c> {
    pub fn new(store: &'c Store<'_>) -> Self {
        Self {
            backend: store.backend(),
        }
    }

    /// See [`LinkStore::insert_link`].
    pub fn insert(&self, link: &NewLink<'_>) -> Result<Option<i64>> {
        LinkStore::insert_link(&mut *self.backend.lock()?, link)
    }

    /// See [`LinkStore::remove_link`].
    pub fn remove(&self, from_id: &str, rel: &str, to_id: &str) -> Result<bool> {
        LinkStore::remove_link(&mut *self.backend.lock()?, from_id, rel, to_id)
    }

    /// See [`LinkStore::remove_links_by_id`].
    pub fn remove_by_id(&self, ids: &[i64]) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        LinkStore::remove_links_by_id(&mut *self.backend.lock()?, ids)
    }

    /// See [`LinkStore::links_from`].
    pub fn from(&self, from_id: &str, rel: Option<&str>) -> Result<Vec<Link>> {
        LinkStore::links_from(&*self.backend.lock()?, from_id, rel)
    }

    /// See [`LinkStore::links_to`].
    pub fn to(&self, to_id: &str, rel: Option<&str>) -> Result<Vec<Link>> {
        LinkStore::links_to(&*self.backend.lock()?, to_id, rel)
    }

    /// See [`LinkStore::all_links`].
    pub fn all(&self) -> Result<Vec<Link>> {
        LinkStore::all_links(&*self.backend.lock()?)
    }

    /// See [`LinkStore::unlink_record`].
    pub fn unlink_record(&self, record_id: &str) -> Result<usize> {
        LinkStore::unlink_record(&mut *self.backend.lock()?, record_id)
    }
}

/// The behaviour every [`LinkStore`] must show, run against each backend
/// by [`links_conformance`] (ADR-0035).
#[doc(hidden)]
pub mod conformance {
    use super::{LinkStore, NewLink};

    const T1: &str = "2026-12-27T00:00:00+00:00";
    const T2: &str = "2026-12-27T01:00:00+00:00";

    fn new<'a>(from: &'a str, rel: &'a str, to: &'a str, at: &'a str) -> NewLink<'a> {
        NewLink {
            from_id: from,
            rel,
            to_id: to,
            created_at: at,
            written_by: "test",
            note: None,
        }
    }

    pub fn insert_is_once_per_from_rel_to<S: LinkStore>(store: &mut S) {
        let first = store.insert_link(&new("d1", "answers", "q1", T1)).unwrap();
        assert!(first.is_some());
        let again = NewLink {
            note: Some("later note"),
            ..new("d1", "answers", "q1", T2)
        };
        assert_eq!(store.insert_link(&again).unwrap(), None, "already there");
        let kept = store.links_from("d1", None).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].created_at, T1, "the first row is left as it was");
        assert_eq!(kept[0].note, None);
        assert!(
            store
                .insert_link(&new("d1", "relates_to", "q1", T1))
                .unwrap()
                .is_some(),
            "another rel between the same ends is another link"
        );
    }

    pub fn reads_find_either_end_and_filter_by_rel<S: LinkStore>(store: &mut S) {
        for (f, r, t, at) in [
            ("d1", "answers", "q1", T2),
            ("d2", "answers", "q1", T1),
            ("d1", "from_dialog", "dlg", T1),
            ("q1", "relates_to", "d1", T1),
        ] {
            store.insert_link(&new(f, r, t, at)).unwrap();
        }
        let from: Vec<_> = store
            .links_from("d1", None)
            .unwrap()
            .into_iter()
            .map(|l| (l.rel, l.to_id))
            .collect();
        assert_eq!(
            from,
            [
                ("from_dialog".to_string(), "dlg".to_string()),
                ("answers".to_string(), "q1".to_string())
            ],
            "oldest first"
        );
        let to: Vec<_> = store
            .links_to("q1", Some("answers"))
            .unwrap()
            .into_iter()
            .map(|l| l.from_id)
            .collect();
        assert_eq!(to, ["d2", "d1"], "two-way: every decision answering q1");
        assert!(store.links_to("q1", Some("supersedes")).unwrap().is_empty());
        assert!(store.links_from("nobody", None).unwrap().is_empty());
    }

    pub fn remove_takes_exactly_the_named_links<S: LinkStore>(store: &mut S) {
        let a = store
            .insert_link(&new("d1", "answers", "q1", T1))
            .unwrap()
            .unwrap();
        let b = store
            .insert_link(&new("d2", "answers", "q1", T1))
            .unwrap()
            .unwrap();
        store.insert_link(&new("d3", "answers", "q1", T1)).unwrap();
        assert!(store.remove_link("d1", "answers", "q1").unwrap());
        assert!(
            !store.remove_link("d1", "answers", "q1").unwrap(),
            "already gone"
        );
        assert_eq!(
            store.remove_links_by_id(&[a, b, 9999]).unwrap(),
            1,
            "only b is left of those"
        );
        let left: Vec<_> = store
            .links_to("q1", None)
            .unwrap()
            .into_iter()
            .map(|l| l.from_id)
            .collect();
        assert_eq!(left, ["d3"]);
    }

    pub fn all_links_lists_every_link_oldest_first<S: LinkStore>(store: &mut S) {
        store
            .insert_link(&new("d2", "relates_to", "d3", T2))
            .unwrap();
        store.insert_link(&new("d1", "answers", "q1", T1)).unwrap();
        let all = store.all_links().unwrap();
        let ends: Vec<_> = all
            .iter()
            .map(|l| (l.from_id.as_str(), l.to_id.as_str()))
            .collect();
        assert_eq!(ends, [("d1", "q1"), ("d2", "d3")]);
    }

    pub fn unlink_record_drops_both_directions<S: LinkStore>(store: &mut S) {
        for (f, r, t) in [
            ("d1", "answers", "q1"),
            ("q1", "relates_to", "d2"),
            ("d2", "answers", "q2"),
        ] {
            store.insert_link(&new(f, r, t, T1)).unwrap();
        }
        assert_eq!(store.unlink_record("q1").unwrap(), 2);
        assert_eq!(store.links_from("d2", None).unwrap().len(), 1);
        assert_eq!(store.unlink_record("q1").unwrap(), 0);
    }
}

/// Run [`conformance`] against `$make`. A backend's adapter invokes it in
/// its own test module.
#[doc(hidden)]
#[macro_export]
macro_rules! links_conformance {
    ($make:expr) => {
        use $crate::db::links::conformance;

        #[test]
        fn insert_is_once_per_from_rel_to() {
            conformance::insert_is_once_per_from_rel_to(&mut $make);
        }
        #[test]
        fn reads_find_either_end_and_filter_by_rel() {
            conformance::reads_find_either_end_and_filter_by_rel(&mut $make);
        }
        #[test]
        fn remove_takes_exactly_the_named_links() {
            conformance::remove_takes_exactly_the_named_links(&mut $make);
        }
        #[test]
        fn all_links_lists_every_link_oldest_first() {
            conformance::all_links_lists_every_link_oldest_first(&mut $make);
        }
        #[test]
        fn unlink_record_drops_both_directions() {
            conformance::unlink_record_drops_both_directions(&mut $make);
        }
    };
}
#[doc(hidden)]
pub use crate::links_conformance;
