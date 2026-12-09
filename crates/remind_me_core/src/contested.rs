//! Contested memories: a contradiction found on save that nobody resolved.
//!
//! [`crate::contradictions::check_on_save`] reports likely conflicts with a
//! write and then forgets them. When the writer does not supersede, this
//! module marks both rows `metadata.contested_with` (the other side's ids),
//! so readers see the label until someone supersedes, deletes or dismisses
//! it. No schema change (D3): the state is metadata JSON, as D102 and D201 do.
//!
//! * Search labels a contested hit and ranks it a little lower
//!   ([`RANK_FACTOR`]); nothing is hidden.
//! * The brief lists at most [`BRIEF_CAP`] contested rows.
//! * A dismiss is `metadata.contested_with = []` on `remind_me_update`; it
//!   clears both sides and records the pair in `contested_dismissed`, so the
//!   same pair is not flagged again.
//! * A sensitive or quarantined row is never marked, and is released from
//!   its partners when it becomes sensitive, is deleted or is superseded.
//!
//! Both keys are system-owned: [`keep_on_update`] stops an edit setting them.

use crate::db::memories::Memories;
use crate::db::{Result, Store};
use crate::models::Memory;
use serde_json::{json, Value};

/// Ids of the memories this one is contested with.
pub const KEY: &str = "contested_with";
/// Ids of partners whose flag was dismissed; never re-flagged.
pub const DISMISSED_KEY: &str = "contested_dismissed";
/// Contested lines the brief shows.
pub const BRIEF_CAP: usize = 3;
/// Score multiplier for a contested search hit: a small nudge, not a hide.
pub const RANK_FACTOR: f64 = 0.9;

fn ids(metadata: &Value, key: &str) -> Vec<String> {
    metadata
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// The ids `memory` is contested with, as stored.
pub fn partners(memory: &Memory) -> Vec<String> {
    ids(&memory.metadata, KEY)
}

/// Whether `memory` carries an unresolved contradiction.
pub fn is_contested(memory: &Memory) -> bool {
    !partners(memory).is_empty()
}

/// The score multiplier for `memory` in search.
pub fn rank_factor(memory: &Memory) -> f64 {
    if is_contested(memory) {
        RANK_FACTOR
    } else {
        1.0
    }
}

/// Whether `memory` may carry or be named by a label: not sensitive, not
/// quarantined.
pub fn eligible(m: &Memory) -> bool {
    !m.sensitive && !crate::quarantine::is_quarantined(&m.metadata)
}

fn write(store: &Store<'_>, m: &Memory, key: &str, list: Vec<String>) -> Result<()> {
    let mut metadata = if m.metadata.is_object() {
        m.metadata.clone()
    } else {
        json!({})
    };
    if list.is_empty() && key == KEY {
        metadata.as_object_mut().map(|o| o.remove(key));
    } else {
        metadata[key] = json!(list);
    }
    Memories::new(store).set_metadata_local(&m.id, &metadata, &chrono::Utc::now().to_rfc3339())
}

fn add(list: &mut Vec<String>, id: &str) -> bool {
    let new = !list.iter().any(|x| x == id);
    if new {
        list.push(id.to_string());
    }
    new
}

/// Mark `saved_id` and each live, eligible `candidates` row contested with
/// one another, except pairs already dismissed. Quietly marks nothing when
/// `saved_id` itself is sensitive, quarantined or gone.
pub fn mark<'a>(
    store: &Store<'_>,
    saved_id: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let candidates: Vec<&str> = candidates.into_iter().collect();
    // All sides or none: a partial write would leave a one-sided label.
    store.atomically(|store| mark_in(store, saved_id, &candidates))
}

fn mark_in(store: &Store<'_>, saved_id: &str, candidates: &[&str]) -> Result<()> {
    let repo = Memories::new(store);
    let Some(saved) = repo.get_live(saved_id)?.filter(eligible) else {
        return Ok(());
    };
    let mut mine = partners(&saved);
    let dismissed = ids(&saved.metadata, DISMISSED_KEY);
    let mut changed = false;
    for &id in candidates {
        let Some(other) = repo.get_live(id)?.filter(eligible) else {
            continue;
        };
        if dismissed.iter().any(|d| d == id)
            || ids(&other.metadata, DISMISSED_KEY).contains(&saved.id)
        {
            continue;
        }
        let mut theirs = partners(&other);
        if add(&mut theirs, &saved.id) {
            write(store, &other, KEY, theirs)?;
        }
        changed |= add(&mut mine, id);
    }
    if changed {
        write(store, &saved, KEY, mine)?;
    }
    Ok(())
}

/// Drop `id` from every partner's list and clear its own: it left the live,
/// visible set (superseded, deleted, made sensitive). Nothing is recorded as
/// dismissed.
pub fn release(store: &Store<'_>, id: &str) -> Result<()> {
    store.atomically(|store| release_in(store, id))
}

fn release_in(store: &Store<'_>, id: &str) -> Result<()> {
    let repo = Memories::new(store);
    let Some(m) = repo.get_live(id)? else {
        return Ok(());
    };
    let mine = partners(&m);
    if mine.is_empty() {
        return Ok(());
    }
    write(store, &m, KEY, Vec::new())?;
    detach(store, id, &mine, false)
}

/// Dismiss `id`'s flag: clear both sides and remember the pairs, so they are
/// not flagged again.
pub fn dismiss(store: &Store<'_>, id: &str) -> Result<()> {
    store.atomically(|store| dismiss_in(store, id))
}

fn dismiss_in(store: &Store<'_>, id: &str) -> Result<()> {
    let repo = Memories::new(store);
    let Some(m) = repo.get_live(id)? else {
        return Ok(());
    };
    let mine = partners(&m);
    if mine.is_empty() {
        return Ok(());
    }
    let mut dismissed = ids(&m.metadata, DISMISSED_KEY);
    mine.iter().for_each(|p| {
        add(&mut dismissed, p);
    });
    write(store, &m, KEY, Vec::new())?;
    // Re-read: `write` replaced the metadata.
    let m = repo.get_live(id)?.unwrap_or(m);
    write(store, &m, DISMISSED_KEY, dismissed)?;
    detach(store, id, &mine, true)
}

fn detach(store: &Store<'_>, id: &str, partners_of: &[String], dismiss: bool) -> Result<()> {
    let repo = Memories::new(store);
    for p in partners_of {
        let Some(other) = repo.get_live(p)? else {
            continue;
        };
        let mut theirs = partners(&other);
        let before = theirs.len();
        theirs.retain(|x| x != id);
        if theirs.len() != before {
            write(store, &other, KEY, theirs)?;
        }
        if dismiss {
            let other = repo.get_live(p)?.unwrap_or(other);
            let mut gone = ids(&other.metadata, DISMISSED_KEY);
            if add(&mut gone, id) {
                write(store, &other, DISMISSED_KEY, gone)?;
            }
        }
    }
    Ok(())
}

/// Shape an edit's `incoming` metadata: the system-owned keys are the stored
/// ones, whatever the editor supplied. Returns whether the editor asked to
/// dismiss (`contested_with: []` over a non-empty stored list).
pub fn keep_on_update(incoming: &mut Value, stored: &Value) -> bool {
    let wants_dismiss = incoming
        .get(KEY)
        .and_then(Value::as_array)
        .is_some_and(|a| a.is_empty())
        && !ids(stored, KEY).is_empty();
    let Some(object) = incoming.as_object_mut() else {
        return false;
    };
    for key in [KEY, DISMISSED_KEY] {
        match stored.get(key) {
            Some(v) => object.insert(key.to_string(), v.clone()),
            None => object.remove(key),
        };
    }
    wants_dismiss
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_on_update_restores_stored_and_detects_dismiss() {
        let stored = json!({"contested_with": ["a"], "x": 1});
        let mut incoming = json!({"contested_with": [], "y": 2});
        assert!(keep_on_update(&mut incoming, &stored));
        assert_eq!(incoming["contested_with"], json!(["a"]));
        assert_eq!(incoming["y"], 2);

        let mut forged = json!({"contested_with": ["z"]});
        assert!(!keep_on_update(&mut forged, &json!({})));
        assert!(forged.get(KEY).is_none());
    }
}
