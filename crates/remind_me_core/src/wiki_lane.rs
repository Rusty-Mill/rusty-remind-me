//! The compile order's two positions: the backlog's, and an optional
//! **recent lane** that compiles from a chosen date while the backlog waits
//! (D1289, D1290).
//!
//! The backlog keeps [`COMPILE_WATERMARK_KEY`] and [`COMPILE_ISSUED_KEY`].
//! The lane is one `wiki_meta` value, so there is no half-configured state,
//! and it has its own issued boundary: a recent brief never authorises a
//! backlog mark.
//!
//! A brief's `through` is its receipt. A backlog one is `[created_at, id]`;
//! a recent one adds the lane's id, so that it marks nothing once that lane
//! is dropped, even if another is started at the same date.

use chrono::{NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::db::memories::Memories;
use crate::db::{Store, StoreError};
use crate::wiki_fs::{get_meta, set_meta, Cursor, COMPILE_ISSUED_KEY, COMPILE_WATERMARK_KEY};

/// `wiki_meta` key of the recent lane; absent or empty when there is none.
pub const COMPILE_RECENT_KEY: &str = "last_compile_recent";

/// The word that drops the recent lane, where a date is otherwise given.
const NONE: &str = "none";

/// The recent lane: everything created on or after `floor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Lane {
    /// New for every lane, and carried by its receipts.
    id: String,
    /// `YYYY-MM-DD`.
    floor: String,
    /// Watermark of the last source marked.
    position: String,
    /// Furthest boundary a brief has issued, empty before the first.
    issued: String,
}

/// What waits to be compiled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompileQueue {
    /// The recent lane's first day, if there is a lane.
    pub since: Option<String>,
    /// Pending in the recent lane, which is compiled first; 0 without one.
    pub recent: usize,
    /// Pending in the backlog, which waits while there is a lane.
    pub backlog: usize,
}

impl CompileQueue {
    /// Everything not yet compiled.
    pub fn total(&self) -> usize {
        self.recent + self.backlog
    }
}

/// The position one brief or mark works against.
#[derive(Debug, Clone)]
pub(crate) enum Track {
    Backlog { watermark: String },
    Recent(Lane),
}

impl Track {
    /// The track the next brief is drawn from: the recent lane if any.
    pub(crate) fn serving(store: &Store<'_>) -> crate::db::Result<Self> {
        match load(store)? {
            Some(lane) => Ok(Self::Recent(lane)),
            None => Self::backlog(store),
        }
    }

    /// The track that issued the receipt `through`, and the boundary it
    /// covers. A receipt from a lane that is gone is refused.
    pub(crate) fn of_receipt(
        store: &Store<'_>,
        through: &str,
    ) -> crate::db::Result<(Self, Cursor)> {
        let refuse = |why: String| Err(StoreError::Invalid(why));
        let mut parts: Vec<String> = serde_json::from_str(through).unwrap_or_default();
        let lane_id = (parts.len() == 3).then(|| parts.pop()).flatten();
        let Ok([created_at, id]) = <[String; 2]>::try_from(parts) else {
            return refuse(format!(
                "`through` must be the `through` a brief returned; got {through:?}"
            ));
        };
        let boundary = Cursor {
            created_at,
            id: Some(id),
        };
        let Some(lane_id) = lane_id else {
            return Ok((Self::backlog(store)?, boundary));
        };
        match load(store)? {
            Some(lane) if lane.id == lane_id => Ok((Self::Recent(lane), boundary)),
            _ => refuse(
                "`through` is from a recent lane that has since been dropped; ask for a new brief"
                    .to_string(),
            ),
        }
    }

    /// The `through` a brief of this track ending at `last` returns.
    pub(crate) fn receipt(&self, last: &Cursor) -> String {
        match self {
            Self::Backlog { .. } => last.encode(),
            Self::Recent(lane) => {
                serde_json::json!([last.created_at, last.id, lane.id]).to_string()
            }
        }
    }

    fn backlog(store: &Store<'_>) -> crate::db::Result<Self> {
        let watermark = get_meta(store, COMPILE_WATERMARK_KEY)?.unwrap_or_default();
        Ok(Self::Backlog { watermark })
    }

    /// The encoded position: what has been compiled up to.
    pub(crate) fn watermark(&self) -> &str {
        match self {
            Self::Backlog { watermark } => watermark,
            Self::Recent(lane) => &lane.position,
        }
    }

    /// The furthest boundary a brief has issued on this track.
    pub(crate) fn issued(&self, store: &Store<'_>) -> crate::db::Result<Option<Cursor>> {
        let raw = match self {
            Self::Backlog { .. } => get_meta(store, COMPILE_ISSUED_KEY)?,
            Self::Recent(lane) => Some(lane.issued.clone()),
        };
        Ok(raw
            .filter(|raw| !raw.is_empty())
            .map(|raw| Cursor::watermark(&raw)))
    }

    /// Raise the issued mark to `last` if it is further on.
    pub(crate) fn issue(&mut self, store: &Store<'_>, last: &Cursor) -> crate::db::Result<()> {
        if self.issued(store)?.is_some_and(|i| !last.is_after(&i)) {
            return Ok(());
        }
        match self {
            Self::Backlog { .. } => set_meta(store, COMPILE_ISSUED_KEY, &last.encode()),
            Self::Recent(lane) => {
                lane.issued = last.encode();
                save(store, lane)
            }
        }
    }

    /// Store `marked` as the position.
    pub(crate) fn advance(&mut self, store: &Store<'_>, marked: &str) -> crate::db::Result<()> {
        match self {
            Self::Backlog { watermark } => {
                *watermark = marked.to_string();
                set_meta(store, COMPILE_WATERMARK_KEY, marked)
            }
            Self::Recent(lane) => {
                lane.position = marked.to_string();
                save(store, lane)
            }
        }
    }
}

fn load(store: &Store<'_>) -> crate::db::Result<Option<Lane>> {
    let Some(raw) = get_meta(store, COMPILE_RECENT_KEY)?.filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|e| StoreError::Invalid(format!("{COMPILE_RECENT_KEY} is unreadable: {e}")))
}

fn save(store: &Store<'_>, lane: &Lane) -> crate::db::Result<()> {
    let raw = serde_json::to_string(lane).map_err(|e| StoreError::Invalid(e.to_string()))?;
    set_meta(store, COMPILE_RECENT_KEY, &raw)
}

/// What waits to be compiled now.
pub fn queue(store: &Store<'_>) -> crate::db::Result<CompileQueue> {
    queue_with(store, load(store)?.as_ref())
}

fn queue_with(store: &Store<'_>, lane: Option<&Lane>) -> crate::db::Result<CompileQueue> {
    let memories = Memories::new(store);
    let after = |raw: &str| {
        let from = Cursor::watermark(raw);
        memories.count_live_created_after(&from.created_at, from.id.as_deref())
    };
    let watermark = get_meta(store, COMPILE_WATERMARK_KEY)?.unwrap_or_default();
    let pending = after(&watermark)?;
    let Some(lane) = lane else {
        return Ok(CompileQueue {
            since: None,
            recent: 0,
            backlog: pending,
        });
    };
    let from_floor = after(&start(&lane.floor))?;
    Ok(CompileQueue {
        since: Some(lane.floor.clone()),
        recent: after(&lane.position)?,
        backlog: pending.saturating_sub(from_floor),
    })
}

/// The position just before everything created on or after `floor`.
fn start(floor: &str) -> String {
    Cursor {
        created_at: floor.to_string(),
        id: Some(String::new()),
    }
    .encode()
}

/// The `dry_run` of a request to [`set_since`]: omitted is `false`, and
/// anything but a boolean, `null` included, is refused, so that a garbled
/// preview never writes.
pub fn dry_run_of(value: Option<&serde_json::Value>) -> crate::db::Result<bool> {
    match value {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| StoreError::Invalid("`dry_run` must be a boolean".to_string())),
    }
}

/// Start the recent lane at `since` (`YYYY-MM-DD`), or drop it with `none`,
/// and return the queue that results. With `dry_run` nothing is written.
///
/// Refused: a malformed or future date, one the backlog has already reached,
/// and a second lane while one with another date exists. A dropped lane's
/// pages stay, and its sources are compiled again by the backlog.
pub fn set_since(store: &Store<'_>, since: &str, dry_run: bool) -> crate::db::Result<CompileQueue> {
    let current = load(store)?;
    let next = lane_from(store, since.trim(), current.as_ref())?;
    if dry_run || next == current {
        return queue_with(store, next.as_ref());
    }
    match &next {
        Some(lane) => save(store, lane)?,
        None => set_meta(store, COMPILE_RECENT_KEY, "")?,
    }
    queue_with(store, next.as_ref())
}

fn lane_from(
    store: &Store<'_>,
    since: &str,
    current: Option<&Lane>,
) -> crate::db::Result<Option<Lane>> {
    let refuse = |why: String| Err(StoreError::Invalid(why));
    if since == NONE {
        return Ok(None);
    }
    let day = NaiveDate::parse_from_str(since, "%Y-%m-%d")
        .ok()
        .filter(|day| day.to_string() == since);
    let Some(day) = day else {
        return refuse(format!("`since` must be YYYY-MM-DD or none; got {since:?}"));
    };
    if day > Utc::now().date_naive() {
        return refuse(format!("`since` {since} is in the future"));
    }
    if let Some(lane) = current {
        if lane.floor == since {
            return Ok(Some(lane.clone()));
        }
        return refuse(format!(
            "a recent lane since {} exists; drop it with `none` first",
            lane.floor
        ));
    }
    // Past every issued brief too: a backlog brief reaching into the lane
    // would otherwise be marked as one of the lane's.
    for key in [COMPILE_WATERMARK_KEY, COMPILE_ISSUED_KEY] {
        let reached = get_meta(store, key)?.unwrap_or_default();
        if since <= Cursor::watermark(&reached).created_at.as_str() {
            return refuse(format!("compiling has already reached {since}"));
        }
    }
    Ok(Some(Lane {
        id: uuid::Uuid::new_v4().simple().to_string(),
        floor: since.to_string(),
        position: start(since),
        issued: String::new(),
    }))
}
