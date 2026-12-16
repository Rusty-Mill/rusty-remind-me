//! Row filter for a template export (D1154, D1155; card #1712).
//!
//! Two generated files can draw on one project: Millwright keeps Nano's
//! stated log and its expert's `[default]` log apart, and rusty_term keeps
//! gui-design's legacy rows (`gui-design D<n>`) beside its own. A filter
//! keeps (`--only`) or drops (`--except`) the rows that match one key:
//!
//! - `tag:<T>` matches `metadata.tag`, brackets stripped and case ignored,
//!   so `[default]` and `default` match `tag:default`. A row with no tag
//!   never matches. Decisions only: questions carry no tag.
//! - `ref:<P>` matches a row whose ref (`decision_ref`, or `question_ref`
//!   for a question) starts with `P` and one space, the form `decisions
//!   import --ref-prefix P` writes.

use crate::models::Memory;

/// What a filter matches on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum FilterKey {
    /// `metadata.tag`, without brackets, compared ignoring ASCII case.
    Tag(String),
    /// The text before `" "` at the start of the row's ref.
    Ref(String),
}

/// Keep only matching rows, or every row but those.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFilter {
    Only(FilterKey),
    Except(FilterKey),
}

impl ExportFilter {
    /// The filter `--only` or `--except` (`flag`) names with `value`
    /// (`tag:<T>` or `ref:<P>`), or why it is refused.
    pub fn parse(flag: &str, value: &str) -> Result<Self, String> {
        let key = match value.split_once(':') {
            Some(("tag", tag)) => FilterKey::Tag(nonblank(tag, value)?),
            Some(("ref", prefix)) => FilterKey::Ref(nonblank(prefix, value)?),
            _ => return Err(format!("{flag} takes tag:<T> or ref:<P>, not {value:?}")),
        };
        match flag {
            "--only" => Ok(Self::Only(key)),
            "--except" => Ok(Self::Except(key)),
            other => Err(format!("unknown filter flag {other:?}")),
        }
    }

    /// Whether `memory` stays, its ref read from `ref_key` in metadata.
    pub fn keeps(&self, memory: &Memory, ref_key: &str) -> bool {
        match self {
            Self::Only(key) => key.matches(memory, ref_key),
            Self::Except(key) => !key.matches(memory, ref_key),
        }
    }

    /// The tag key, if this filter has one: refused for questions.
    pub fn is_tag(&self) -> bool {
        matches!(
            self,
            Self::Only(FilterKey::Tag(_)) | Self::Except(FilterKey::Tag(_))
        )
    }

    /// The flag as the CLI takes it, for a file's header command:
    /// `--only tag:default`, the value one shell word.
    pub fn arg(&self) -> String {
        let (flag, key) = match self {
            Self::Only(key) => ("--only", key),
            Self::Except(key) => ("--except", key),
        };
        let value = match key {
            FilterKey::Tag(tag) => format!("tag:{tag}"),
            FilterKey::Ref(prefix) => format!("ref:{prefix}"),
        };
        format!("{flag} {}", crate::decisions_log::shell_quote(&value))
    }
}

impl FilterKey {
    fn matches(&self, memory: &Memory, ref_key: &str) -> bool {
        let text = |key: &str| memory.metadata.get(key).and_then(serde_json::Value::as_str);
        match self {
            Self::Tag(want) => text("tag").is_some_and(|tag| {
                let bare = tag.trim().trim_start_matches('[').trim_end_matches(']');
                bare.trim().eq_ignore_ascii_case(want)
            }),
            Self::Ref(prefix) => text(ref_key)
                .and_then(|r| r.trim().strip_prefix(prefix.as_str()))
                .is_some_and(|rest| rest.starts_with(' ')),
        }
    }
}

fn nonblank(part: &str, value: &str) -> Result<String, String> {
    let part = part.trim();
    if part.is_empty() {
        return Err(format!("filter {value:?} has a blank value"));
    }
    Ok(part.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(metadata: serde_json::Value) -> Memory {
        let new = crate::db::memories::NewMemory::new("m", "m", "2026-12-16T00:00:00Z");
        let mut memory = crate::db::engine::memories::MemoryRow::from_new(&new).to_memory();
        memory.metadata = metadata;
        memory
    }

    #[test]
    fn parse_takes_tag_or_ref_and_refuses_the_rest() {
        assert_eq!(
            ExportFilter::parse("--only", "tag:default"),
            Ok(ExportFilter::Only(FilterKey::Tag("default".into())))
        );
        assert_eq!(
            ExportFilter::parse("--except", "ref:gui-design"),
            Ok(ExportFilter::Except(FilterKey::Ref("gui-design".into())))
        );
        for bad in ["default", "tag:", "ref: ", "label:x", ""] {
            assert!(ExportFilter::parse("--only", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn tag_ignores_brackets_and_case_and_never_matches_an_untagged_row() {
        let only = ExportFilter::parse("--only", "tag:default").unwrap();
        let except = ExportFilter::parse("--except", "tag:default").unwrap();
        let tagged = memory(serde_json::json!({"tag": "[Default]"}));
        let stated = memory(serde_json::json!({"tag": "stated"}));
        let untagged = memory(serde_json::json!({}));
        assert!(only.keeps(&tagged, "decision_ref"));
        assert!(!only.keeps(&stated, "decision_ref"));
        assert!(!only.keeps(&untagged, "decision_ref"));
        assert!(!except.keeps(&tagged, "decision_ref"));
        assert!(except.keeps(&untagged, "decision_ref"));
    }

    #[test]
    fn ref_needs_the_prefix_and_a_space() {
        let only = ExportFilter::parse("--only", "ref:gui-design").unwrap();
        let keeps = |r: &str| {
            only.keeps(
                &memory(serde_json::json!({"decision_ref": r})),
                "decision_ref",
            )
        };
        assert!(keeps("gui-design D12"));
        assert!(!keeps("gui-designer D1"));
        assert!(!keeps("D12"));
        assert!(!only.keeps(&memory(serde_json::json!({})), "decision_ref"));
        let question = memory(serde_json::json!({"question_ref": "gui-design Q3"}));
        assert!(only.keeps(&question, "question_ref"));
    }

    #[test]
    fn arg_is_the_cli_flag() {
        assert_eq!(
            ExportFilter::parse("--only", "tag:default").unwrap().arg(),
            "--only tag:default"
        );
        assert_eq!(
            ExportFilter::parse("--except", "ref:gui design")
                .unwrap()
                .arg(),
            "--except 'ref:gui design'"
        );
    }
}
