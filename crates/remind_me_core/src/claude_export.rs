//! Importing a claude.ai data export (`conversations.json`) as one dialog
//! capture per conversation, with no model tokens spent (card #1652).
//!
//! claude.ai chat and voice run no hooks, so their dialogs cannot be sent
//! at session end the way Claude Code's are. The account's data export
//! (Settings > Privacy > Export data) holds every conversation; this reads
//! its `conversations.json` and hands each conversation to the same capture
//! the folder watcher uses ([`transcript::capture_unless_held`] with
//! [`Replace::IfLonger`]). A conversation is keyed `claude-ai:<uuid>`, so a
//! later export of the same account captures each new conversation once and
//! adds only the new turns of one that grew: dialogs stay append-only (D13).
//!
//! The capture writes the same mechanical summary a hook capture does, and
//! it waits in the undecomposed backlog until the routine decomposes it.
//!
//! A long conversation is captured in steps, the way a hook captures a
//! growing session: a first capture small enough that its dialog is not cut
//! to [`transcript::MAX_DIALOG_CHARS`], then growing prefixes whose new turns
//! become continuation rows, each within [`transcript::MAX_TRANSCRIPT_BYTES`]
//! so its archived source span stays replayable. A conversation with one
//! message too large for its step is reported and nothing of it is stored.

use crate::db::{Result, Store, StoreError};
use crate::models::WriteContext;
use crate::transcript::{self, Conditional, Replace, TranscriptRequest};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Prefix of the session id a claude.ai conversation is captured under.
pub const SESSION_PREFIX: &str = "claude-ai:";
/// The `reason` recorded on captures this import writes.
pub const REASON: &str = "claude-export";
/// The file inside an unzipped export that holds the conversations.
pub const CONVERSATIONS_FILE: &str = "conversations.json";
/// Most transcript bytes in the first capture of a conversation. A message
/// line holds its text at least once plus its JSON envelope, and the dialog
/// renders each message as its text plus a short role label, so a prefix of
/// this many bytes renders within [`transcript::MAX_DIALOG_CHARS`].
pub const FIRST_STEP_BYTES: usize = transcript::MAX_DIALOG_CHARS;
/// Most transcript bytes each later step adds: a continuation row's source
/// span, which must stay under `archive::MAX_SPAN_BYTES`.
pub const STEP_BYTES: usize = transcript::MAX_TRANSCRIPT_BYTES;

/// One conversation of the export, ready to capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    /// The conversation's `uuid`, trimmed; empty when the export has none.
    pub uuid: String,
    /// One JSON line per message of `chat_messages`, in export order: the
    /// transcript text [`transcript::parse`] reads.
    pub transcript: String,
}

impl Conversation {
    /// The session id the capture is keyed by.
    pub fn session_id(&self) -> String {
        format!("{SESSION_PREFIX}{}", self.uuid)
    }
}

/// A conversation that could not be captured, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Failure {
    pub uuid: String,
    pub error: String,
}

/// What an import did, conversation by conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    /// Conversations captured for the first time.
    pub imported: usize,
    /// Conversations that grew since their last capture; their new turns
    /// were added.
    pub refreshed: usize,
    /// Conversations already captured at this length.
    pub unchanged: usize,
    /// Conversations without both a user turn and a reply: not stored.
    pub skipped_trivial: usize,
    /// Conversations that could not be stored; the rest were still tried.
    pub failed: Vec<Failure>,
}

/// The conversations of a `conversations.json` export, in file order.
///
/// Errors with `Invalid` when `raw` is not a JSON array of conversations.
/// A conversation without `chat_messages` yields an empty transcript, which
/// the import counts as trivial.
pub fn conversations(raw: &str) -> Result<Vec<Conversation>> {
    let data: Value = serde_json::from_str(raw)
        .map_err(|e| StoreError::Invalid(format!("not a claude.ai export: {e}")))?;
    let items = data
        .as_array()
        .ok_or_else(|| StoreError::Invalid("not a claude.ai export: expected a list".into()))?;
    Ok(items.iter().map(conversation).collect())
}

fn conversation(item: &Value) -> Conversation {
    let uuid = item
        .get("uuid")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let transcript = item
        .get("chat_messages")
        .and_then(Value::as_array)
        .map(|messages| messages.iter().map(|m| format!("{m}\n")).collect())
        .unwrap_or_default();
    Conversation { uuid, transcript }
}

/// Where to cut `transcript` into captures: the byte length of each prefix
/// to capture, in order, the last being the whole transcript, cut only at
/// line ends. Only lines that `holds` says carry a message count toward a
/// step: a dialog row and its source span hold those lines alone. The first
/// step's messages take at most `first` bytes, and each later step's at
/// most `step`. The first step's source is one contiguous span, from its
/// first message line to its last with any lines between, so that span is
/// also held to `step` bytes; a later step's source is its message lines
/// alone. Errors with `Invalid` when one message line is larger than the
/// step it would start, so nothing is stored cut.
pub fn steps(
    transcript: &str,
    first: usize,
    step: usize,
    holds: &dyn Fn(&str) -> bool,
) -> Result<Vec<usize>> {
    let mut ends: Vec<usize> = Vec::new();
    let (mut used, mut end) = (0, 0);
    // Where the first step's first message line starts.
    let mut span_start: Option<usize> = None;
    for (index, line) in transcript.split_inclusive('\n').enumerate() {
        if holds(line) {
            let budget = |ends: &[usize]| if ends.is_empty() { first } else { step };
            let span_over =
                ends.is_empty() && span_start.is_some_and(|start| end + line.len() - start > step);
            if used > 0 && (used + line.len() > budget(&ends) || span_over) {
                ends.push(end);
                used = 0;
            }
            if ends.is_empty() && span_start.is_none() {
                span_start = Some(end);
            }
            let budget = budget(&ends);
            if line.len() > budget {
                return Err(StoreError::Invalid(format!(
                    "message {} is {} bytes, over the {budget} a capture step holds",
                    index + 1,
                    line.len()
                )));
            }
            used += line.len();
        }
        end += line.len();
    }
    if ends.last() != Some(&end) && end > 0 {
        ends.push(end);
    }
    Ok(ends)
}

/// Whether a transcript line carries a message the capture keeps.
fn holds_message(line: &str) -> bool {
    transcript::parse(line).messages > 0
}

/// Whether a parsed conversation is worth keeping: at least one user turn
/// with text and one assistant turn.
fn is_trivial(parsed: &transcript::TranscriptSummary) -> bool {
    parsed.first_user.is_none() || parsed.last_assistant.is_none()
}

/// What capturing one conversation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Imported,
    Refreshed,
    Unchanged,
    Trivial,
}

/// The capture step, as a function so a test can make one fail.
type Capture<'f> = dyn Fn(&Store<'_>, &str, &TranscriptRequest<'_>) -> Result<Conditional> + 'f;

fn watcher_capture(
    store: &Store<'_>,
    raw: &str,
    request: &TranscriptRequest<'_>,
) -> Result<Conditional> {
    transcript::capture_unless_held(store, raw, request, Replace::IfLonger)
}

/// Import the claude.ai export at `path`: its `conversations.json`, or the
/// unzipped export folder holding it. `path` must be absolute, as the
/// daemon's working directory is not the caller's.
///
/// Errors only when the file cannot be read or is not an export. A
/// conversation that fails is logged to stderr and listed in
/// [`ImportReport::failed`], and the import goes on.
pub fn import(store: &Store<'_>, path: &Path) -> Result<ImportReport> {
    let raw = read_export(path)?;
    Ok(import_all(store, &conversations(&raw)?, &watcher_capture))
}

fn read_export(path: &Path) -> Result<String> {
    if !path.is_absolute() {
        return Err(StoreError::Invalid(
            "export path must be an absolute path".into(),
        ));
    }
    let file: PathBuf = if path.is_dir() {
        path.join(CONVERSATIONS_FILE)
    } else {
        path.to_path_buf()
    };
    std::fs::read_to_string(&file)
        .map_err(|e| StoreError::Invalid(format!("cannot read {}: {e}", file.display())))
}

fn import_all(store: &Store<'_>, all: &[Conversation], capture: &Capture<'_>) -> ImportReport {
    let mut report = ImportReport::default();
    for conversation in all {
        match import_one(store, conversation, capture) {
            Ok(Outcome::Imported) => report.imported += 1,
            Ok(Outcome::Refreshed) => report.refreshed += 1,
            Ok(Outcome::Unchanged) => report.unchanged += 1,
            Ok(Outcome::Trivial) => report.skipped_trivial += 1,
            Err(e) => {
                eprintln!(
                    "rusty-remind-me: claude.ai conversation {:?} not captured: {e}",
                    conversation.uuid
                );
                report.failed.push(Failure {
                    uuid: conversation.uuid.clone(),
                    error: e.to_string(),
                });
            }
        }
    }
    report
}

fn import_one(
    store: &Store<'_>,
    conversation: &Conversation,
    capture: &Capture<'_>,
) -> Result<Outcome> {
    if is_trivial(&transcript::parse(&conversation.transcript)) {
        return Ok(Outcome::Trivial);
    }
    if conversation.uuid.is_empty() {
        return Err(StoreError::Invalid("conversation has no uuid".into()));
    }
    let session_id = conversation.session_id();
    // No cwd or project: the conversation ran on claude.ai, and nothing
    // about the importing machine describes it.
    let context = WriteContext::default();
    let request = TranscriptRequest {
        session_id: &session_id,
        cwd: None,
        reason: Some(REASON),
        context: Some(&context),
    };
    let mut outcome = Outcome::Unchanged;
    for end in steps(
        &conversation.transcript,
        FIRST_STEP_BYTES,
        STEP_BYTES,
        &holds_message,
    )? {
        let prefix = &conversation.transcript[..end];
        if transcript::parse(prefix).messages == 0 {
            // Nothing said yet (only empty messages): the next step holds it.
            continue;
        }
        outcome = match (capture(store, prefix, &request)?, outcome) {
            (Conditional::First(_), _) | (_, Outcome::Imported) => Outcome::Imported,
            (Conditional::Refreshed(_), _) => Outcome::Refreshed,
            (Conditional::Held(_), held) => held,
        };
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::episodes;
    use serde_json::json;

    fn message(uuid: &str, sender: &str, text: &str) -> Value {
        json!({
            "uuid": uuid,
            "sender": sender,
            "text": text,
            "content": [{"type": "text", "text": text}],
            "created_at": "2026-12-01T10:00:00Z",
        })
    }

    fn export(conversations: &[Value]) -> String {
        Value::Array(conversations.to_vec()).to_string()
    }

    fn chat(uuid: &str, messages: Vec<Value>) -> Value {
        json!({"uuid": uuid, "name": "a chat", "chat_messages": messages})
    }

    fn two_turns(uuid: &str) -> Value {
        chat(
            uuid,
            vec![
                message(
                    &format!("{uuid}-1"),
                    "human",
                    "what is the capital of Peru?",
                ),
                message(&format!("{uuid}-2"), "assistant", "Lima."),
            ],
        )
    }

    fn import_raw(store: &Store<'_>, raw: &str) -> ImportReport {
        import_all(store, &conversations(raw).unwrap(), &watcher_capture)
    }

    #[test]
    fn captures_each_conversation_once_under_its_uuid() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let raw = export(&[two_turns("c1"), two_turns("c2")]);

        let first = import_raw(&store, &raw);
        assert_eq!((first.imported, first.failed.len()), (2, 0));

        let memories = episodes::session_memories(&store, "claude-ai:c1").unwrap();
        assert_eq!(memories.len(), 2, "one dialog and summary pair");
        let dialog = memories
            .iter()
            .find(|m| m.metadata["type"] == "dialog")
            .unwrap();
        assert!(dialog.content.contains("capital of Peru") && dialog.content.contains("Lima."));
        assert_eq!(dialog.metadata["reason"], REASON);
        assert!(memories
            .iter()
            .all(|m| m.cwd.is_none() && m.project.is_none()));

        // The same export again stores nothing new.
        let again = import_raw(&store, &raw);
        assert_eq!((again.imported, again.unchanged), (0, 2));
        assert_eq!(
            episodes::session_memories(&store, "claude-ai:c1")
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn a_grown_conversation_gains_only_its_new_turns() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        import_raw(&store, &export(&[two_turns("c1")]));

        let mut grown = two_turns("c1");
        let turns = grown["chat_messages"].as_array_mut().unwrap();
        turns.push(message("c1-3", "human", "and of Chile?"));
        turns.push(message("c1-4", "assistant", "Santiago."));
        let report = import_raw(&store, &export(&[grown]));
        assert_eq!(report.refreshed, 1);

        let dialogs: Vec<String> = episodes::session_memories(&store, "claude-ai:c1")
            .unwrap()
            .into_iter()
            .filter(|m| m.category == crate::models::DIALOG_CATEGORY)
            .map(|m| m.content)
            .collect();
        assert_eq!(dialogs.len(), 2, "the first row and one continuation");
        let all = dialogs.concat();
        assert!(all.contains("Santiago."));
        assert_eq!(
            all.matches("Lima.").count(),
            1,
            "old turns are not stored twice"
        );
    }

    #[test]
    fn steps_cut_at_line_ends_within_each_budget() {
        let every = |_: &str| true;
        let lines = "aaaa\nbb\ncccc\ndd\n"; // 5, 3, 5, 3 bytes
        assert_eq!(steps(lines, 8, 8, &every).unwrap(), vec![8, 16]);
        assert_eq!(steps(lines, 5, 100, &every).unwrap(), vec![5, 16]);
        assert_eq!(
            steps(lines, 100, 16, &every).unwrap(),
            vec![16],
            "one step fits all"
        );
        assert_eq!(steps("", 5, 5, &every).unwrap(), Vec::<usize>::new());
        // A line larger than the step it would start is refused.
        assert!(
            steps(lines, 4, 100, &every).is_err(),
            "first line over the first step"
        );
        assert!(
            steps(lines, 8, 4, &every).is_err(),
            "a later line over a later step"
        );
        // Lines without a message neither count nor are checked: a large
        // one does not use up the first step.
        let with_empty = "EEEEEEEEE\naaaa\nbb\n"; // 10, 5, 3 bytes
        let holds = |line: &str| !line.starts_with('E');
        assert_eq!(steps(with_empty, 8, 8, &holds).unwrap(), vec![18]);
        assert_eq!(steps(with_empty, 5, 100, &holds).unwrap(), vec![15, 18]);
        // But the first step's contiguous span, empty lines between its
        // messages included, stays within `step`.
        let gap = "aa\nEEEEEEEEE\nbb\ncc\n"; // 3, 10, 3, 3 bytes
        assert_eq!(steps(gap, 100, 12, &holds).unwrap(), vec![13, 19]);
        assert_eq!(steps(gap, 100, 16, &holds).unwrap(), vec![16, 19]);
    }

    #[test]
    fn a_large_textless_message_does_not_widen_the_first_capture() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let mut turns = vec![json!({
            "uuid": "blank",
            "sender": "human",
            "text": "",
            "content": [],
            "attachments": [{"extracted_content": "", "file_name": "x".repeat(190_000)}],
        })];
        turns.extend((0..8).map(|i| {
            let sender = if i % 2 == 0 { "human" } else { "assistant" };
            let text = format!("turn-{i:02} {}", "w".repeat(30_000));
            message(&format!("t{i}"), sender, &text)
        }));
        let raw = export(&[chat("textless", turns)]);

        assert_eq!(import_raw(&store, &raw).imported, 1);
        let dialog: String = episodes::session_memories(&store, "claude-ai:textless")
            .unwrap()
            .into_iter()
            .filter(|m| m.category == crate::models::DIALOG_CATEGORY)
            .map(|m| m.content)
            .collect();
        for i in 0..8 {
            assert_eq!(
                dialog.matches(&format!("turn-{i:02} ")).count(),
                1,
                "turn {i}"
            );
        }
    }

    #[test]
    fn a_long_conversation_keeps_every_turn_and_stays_replayable() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        // Each message about 30 KB of text: well over FIRST_STEP_BYTES in all.
        let turns: Vec<Value> = (0..20)
            .map(|i| {
                let sender = if i % 2 == 0 { "human" } else { "assistant" };
                let text = format!("turn-{i:02} {}", "z".repeat(30_000));
                message(&format!("m{i}"), sender, &text)
            })
            .collect();
        let raw = export(&[chat("long", turns)]);
        assert!(raw.len() > FIRST_STEP_BYTES * 2);

        let report = import_raw(&store, &raw);
        assert_eq!((report.imported, report.failed.len()), (1, 0));
        let dialog: String = episodes::session_memories(&store, "claude-ai:long")
            .unwrap()
            .into_iter()
            .filter(|m| m.category == crate::models::DIALOG_CATEGORY)
            .map(|m| m.content)
            .collect();
        for i in 0..20 {
            assert_eq!(
                dialog.matches(&format!("turn-{i:02} ")).count(),
                1,
                "turn {i}"
            );
        }
        // Again: every step is held, nothing is added.
        assert_eq!(import_raw(&store, &raw).unchanged, 1);
    }

    #[test]
    fn a_message_too_large_for_its_step_is_reported_and_nothing_stored() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let huge = "q".repeat(FIRST_STEP_BYTES);
        let raw = export(&[chat(
            "huge",
            vec![
                message("h1", "human", &huge),
                message("h2", "assistant", "ok"),
            ],
        )]);

        let report = import_raw(&store, &raw);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].uuid, "huge");
        assert!(episodes::session_memories(&store, "claude-ai:huge")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_trivial_conversation_is_skipped_and_stores_nothing() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let raw = export(&[
            chat("empty", vec![]),
            chat("no-reply", vec![message("n1", "human", "hello?")]),
            json!({"uuid": "no-messages"}),
        ]);

        let report = import_raw(&store, &raw);
        assert_eq!(report.skipped_trivial, 3);
        assert_eq!((report.imported, report.failed.len()), (0, 0));
        for id in [
            "claude-ai:empty",
            "claude-ai:no-reply",
            "claude-ai:no-messages",
        ] {
            assert!(episodes::session_memories(&store, id).unwrap().is_empty());
        }
    }

    #[test]
    fn a_failed_save_is_reported_and_the_rest_still_import() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let all = conversations(&export(&[
            two_turns("c1"),
            two_turns("broken"),
            json!({"chat_messages": two_turns("x")["chat_messages"].clone()}),
            two_turns("c3"),
        ]))
        .unwrap();
        let failing = |store: &Store<'_>, raw: &str, request: &TranscriptRequest<'_>| {
            if request.session_id == "claude-ai:broken" {
                return Err(StoreError::Invalid("disk full".into()));
            }
            watcher_capture(store, raw, request)
        };

        let report = import_all(&store, &all, &failing);
        assert_eq!(report.imported, 2);
        assert_eq!(
            report.failed,
            vec![
                Failure {
                    uuid: "broken".into(),
                    error: StoreError::Invalid("disk full".into()).to_string(),
                },
                Failure {
                    uuid: String::new(),
                    error: StoreError::Invalid("conversation has no uuid".into()).to_string(),
                },
            ]
        );
        assert!(!episodes::session_memories(&store, "claude-ai:c3")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn reads_the_unzipped_folder_or_the_file_and_refuses_anything_else() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let dir = std::env::temp_dir().join(format!(
            "rrm_claude_export_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CONVERSATIONS_FILE), export(&[two_turns("c1")])).unwrap();

        assert_eq!(import(&store, &dir).unwrap().imported, 1);
        assert_eq!(
            import(&store, &dir.join(CONVERSATIONS_FILE))
                .unwrap()
                .unchanged,
            1
        );
        assert!(
            import(&store, Path::new("conversations.json")).is_err(),
            "relative path"
        );
        std::fs::write(dir.join("other.json"), "{\"not\": \"a list\"}").unwrap();
        assert!(import(&store, &dir.join("other.json")).is_err());
        assert!(import(&store, &dir.join("missing.json")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
