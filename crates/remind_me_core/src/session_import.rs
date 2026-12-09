//! Other coding agents' session logs as Claude Code transcript JSONL.
//!
//! An adapter is a pure parser: it turns one tool's log into the envelope
//! lines [`crate::transcript`] already reads (`{"type", "sessionId", "cwd",
//! "gitBranch", "message": {"role", "content": [blocks]}}`), so a session is
//! captured, scrubbed, placed and refreshed by the one capture seam whatever
//! wrote it (card #1726, D1033). Nothing here touches the store or the
//! source file beyond the text it is given.
//!
//! Formats move between tool versions; the versions the fixtures come from
//! are named on each adapter.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// A session log format `import-sessions` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionFormat {
    /// Claude Code `projects/<project>/<session>.jsonl`.
    Claude,
    /// Codex CLI `sessions/YYYY/MM/DD/rollout-*.jsonl`.
    Codex,
}

impl SessionFormat {
    /// The `--format` value.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "claude" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            other => Err(format!(
                "unknown session format {other:?} (claude or codex)"
            )),
        }
    }

    /// The `client` a session of this format is stamped with, in every
    /// registry state: the claim is about whose files these are, not about
    /// who is importing them (D67, D106). Claude Code sessions keep the
    /// importer's own client, as before.
    pub fn client(self) -> Option<&'static str> {
        match self {
            Self::Claude => None,
            Self::Codex => Some("codex"),
        }
    }

    /// The format a log's first record says it is, when it says.
    pub fn sniff(raw: &str) -> Option<Self> {
        let first: Value =
            serde_json::from_str(raw.lines().find(|l| !l.trim().is_empty())?).ok()?;
        let kind = first.get("type").and_then(Value::as_str);
        let codex = first.get("payload").is_some_and(Value::is_object)
            && matches!(
                kind,
                Some("session_meta" | "response_item" | "event_msg" | "turn_context")
            );
        if codex || (kind.is_none() && first.get("instructions").is_some()) {
            return Some(Self::Codex);
        }
        first.get("message").is_some().then_some(Self::Claude)
    }
}

/// Codex session files under `dir`: `rollout-*.jsonl` at any depth, sorted.
/// An unreadable folder is returned in the second list, not fatal.
pub fn codex_files(dir: &Path) -> (Vec<PathBuf>, Vec<(PathBuf, String)>) {
    let (mut files, mut failed) = (Vec::new(), Vec::new());
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(e) => {
                failed.push((folder, format!("cannot read directory: {e}")));
                continue;
            }
        };
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_dir() {
                pending.push(path);
            } else if is_rollout(&path) {
                files.push(path);
            }
        }
    }
    files.sort();
    failed.sort();
    (files, failed)
}

fn is_rollout(path: &Path) -> bool {
    path.extension().is_some_and(|x| x == "jsonl")
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("rollout-"))
}

/// Injected context Codex records as user turns: not something the user said.
const INJECTED: [&str; 4] = [
    "<environment_context>",
    "<user_instructions>",
    "<user_action>",
    "# AGENTS.md instructions",
];

/// A Codex rollout (codex-cli 0.4x to 0.5x, `response_item` envelopes; the
/// older bare-item form is read too) as Claude Code transcript JSONL.
///
/// Kept: user and assistant messages, and each tool call as a `tool_use`
/// block of its own turn (a turn of nothing but calls stays, as in the
/// Claude path). Dropped: developer and system messages, injected context,
/// reasoning, tool output, `event_msg` and `turn_context` records. A line
/// that is not JSON is skipped, so a half-written last line loses nothing.
/// The session id is `session_meta.payload.id`, else the first line's `id`.
pub fn codex_to_transcript(raw: &str) -> String {
    let records: Vec<Value> = raw
        .lines()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
        .collect();
    let meta = match records.iter().find(|r| r["type"] == "session_meta") {
        Some(r) => r["payload"].clone(),
        None => records.first().cloned().unwrap_or(Value::Null),
    };
    let stamp = json!({
        "sessionId": meta.get("id"),
        "cwd": meta.get("cwd"),
        "gitBranch": meta.pointer("/git/branch"),
    });
    let mut out = String::new();
    for (n, record) in records.iter().enumerate() {
        let item = if record["type"] == "response_item" {
            &record["payload"]
        } else {
            record
        };
        let Some((role, blocks)) = codex_turn(item) else {
            continue;
        };
        let mut line = json!({
            "type": role,
            "uuid": format!("{}-{n}", meta.get("id").and_then(Value::as_str).unwrap_or("codex")),
            "timestamp": record.get("timestamp"),
            "message": {"role": role, "content": blocks},
        });
        if let (Some(line), Some(stamp)) = (line.as_object_mut(), stamp.as_object()) {
            line.extend(
                stamp
                    .iter()
                    .filter(|(_, v)| !v.is_null())
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
        }
        out.push_str(&line.to_string());
        out.push('\n');
    }
    out
}

/// The role and Claude-style content blocks of one Codex item, if it is part
/// of the conversation.
fn codex_turn(item: &Value) -> Option<(&'static str, Vec<Value>)> {
    match item["type"].as_str()? {
        "message" => {
            let role = match item["role"].as_str()? {
                "user" => "user",
                "assistant" => "assistant",
                _ => return None,
            };
            // Injected context is judged block by block, so where it sits
            // among the user's own blocks decides nothing.
            let text = item["content"]
                .as_array()?
                .iter()
                .filter_map(|b| b["text"].as_str().map(str::trim))
                .filter(|t| !(role == "user" && INJECTED.iter().any(|p| t.starts_with(p))))
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            (!text.is_empty()).then(|| (role, vec![json!({"type": "text", "text": text})]))
        }
        "function_call" | "custom_tool_call" | "local_shell_call" => {
            Some(("assistant", vec![codex_call(item)]))
        }
        _ => None,
    }
}

/// A Codex tool call as a `tool_use` block. Arguments arrive as a JSON string
/// (`function_call`), a raw string (`custom_tool_call`) or an `action`
/// (`local_shell_call`); a command given as an argv list reads as one line.
fn codex_call(item: &Value) -> Value {
    let name = item["name"].as_str().unwrap_or("shell");
    let args = item
        .get("arguments")
        .or_else(|| item.get("input"))
        .and_then(Value::as_str)
        .map(|s| serde_json::from_str(s).unwrap_or_else(|_| json!({"input": s})))
        .or_else(|| item.get("action").cloned())
        .unwrap_or(Value::Null);
    let input = match args.get("command").and_then(Value::as_array) {
        Some(argv) => {
            let line: Vec<&str> = argv.iter().filter_map(Value::as_str).collect();
            json!({"command": line.join(" ")})
        }
        None => args,
    };
    json!({"type": "tool_use", "id": item["call_id"], "name": name, "input": input})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rollout() -> String {
        [
            json!({"timestamp": "2025-10-01T10:00:00Z", "type": "session_meta", "payload": {
                "id": "0199-abc", "cwd": "/home/n/code/quokka", "cli_version": "0.46.0",
                "git": {"branch": "feat/x", "commit_hash": "deadbeef"}}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "<environment_context>cwd</environment_context>"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "developer",
                "content": [{"type": "input_text", "text": "sandbox rules"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "fix the build"}]}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": []}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell",
                "arguments": "{\"command\":[\"bash\",\"-lc\",\"cargo build\"]}", "call_id": "c1"}}),
            json!({"type": "response_item", "payload": {"type": "function_call_output",
                "call_id": "c1", "output": "ok"}}),
            json!({"type": "event_msg", "payload": {"type": "agent_message", "message": "dup"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": "Fixed."}]}}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect()
    }

    #[test]
    fn codex_keeps_turns_and_calls_and_drops_chatter() {
        let jsonl = codex_to_transcript(&rollout());
        let lines: Vec<Value> = jsonl
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3, "user, call-only turn, assistant");
        assert_eq!(lines[0]["message"]["content"][0]["text"], "fix the build");
        assert_eq!(lines[0]["sessionId"], "0199-abc");
        assert_eq!(lines[0]["cwd"], "/home/n/code/quokka");
        assert_eq!(lines[0]["gitBranch"], "feat/x");
        let call = &lines[1]["message"]["content"][0];
        assert_eq!(call["type"], "tool_use");
        assert_eq!(call["input"]["command"], "bash -lc cargo build");
        assert_eq!(lines[2]["message"]["content"][0]["text"], "Fixed.");
    }

    #[test]
    fn injected_context_is_dropped_whichever_block_it_is() {
        for blocks in [
            [
                "<environment_context>cwd</environment_context>",
                "fix the build",
            ],
            [
                "fix the build",
                "<environment_context>cwd</environment_context>",
            ],
        ] {
            let item = json!({"type": "response_item", "payload": {"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": blocks[0]}, {"type": "input_text", "text": blocks[1]}]}});
            let jsonl = codex_to_transcript(&item.to_string());
            assert!(
                jsonl.contains("fix the build") && !jsonl.contains("environment_context"),
                "{jsonl}"
            );
        }
    }

    #[test]
    fn codex_reads_the_legacy_bare_items_and_skips_bad_lines() {
        let raw = format!(
            "{}\n{}\nnot json\n{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"hi\"}}]}}\n",
            json!({"id": "old-1", "timestamp": "t", "instructions": "x"}),
            json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "yo"}]}),
        );
        let jsonl = codex_to_transcript(&raw);
        assert_eq!(jsonl.lines().count(), 2);
        assert!(jsonl.contains("\"sessionId\":\"old-1\""));
    }

    #[test]
    fn sniff_tells_the_formats_apart() {
        assert_eq!(SessionFormat::sniff(&rollout()), Some(SessionFormat::Codex));
        let claude = json!({"type": "user", "message": {"role": "user", "content": "hi"}});
        assert_eq!(
            SessionFormat::sniff(&claude.to_string()),
            Some(SessionFormat::Claude)
        );
        assert_eq!(SessionFormat::sniff("{\"type\":\"summary\"}"), None);
        assert_eq!(SessionFormat::sniff(""), None);
        assert!(SessionFormat::parse("gemini").is_err());
    }
}
