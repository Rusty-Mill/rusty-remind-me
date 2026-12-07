//! The read-only report of how the store's project names stand against Mill
//! Board's list (card #1717, step 1 of its build; ADR-0043).
//!
//! Nano reads it before any alias is added or any spelling is folded (D30,
//! D83, D210). It writes nothing.

use crate::board_projects::{self, BoardList, Resolution};
use crate::db::stats::{GroupBy, StoreStats};
use crate::db::{Result, Store};
use chrono::Utc;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// One project name as stored on memories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoredName {
    pub name: String,
    pub memories: i64,
    pub resolution: Resolution,
}

/// The whole report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// The list it was checked against: when fetched, and whether stale.
    pub board_fetched_at: String,
    pub board_stale: bool,
    pub board_projects: usize,
    /// Every distinct `project` on live memories, most memories first.
    pub stored: Vec<StoredName>,
    /// ADR-0027 projects the board does not list.
    pub registered_off_board: Vec<String>,
    /// Board projects whose names differ only in case, `-` or `_`.
    pub board_spelling_pairs: Vec<Vec<String>>,
}

/// Build the report for `store` against `board`.
///
/// # Errors
///
/// A store read failed.
pub fn report(store: &Store<'_>, board: &BoardList) -> Result<Report> {
    let canonical = |n: &str| crate::project::canonical_subject(store, n);
    let mut stored = Vec::new();
    for (name, memories) in StoreStats::new(store).count_by(GroupBy::Project)? {
        let resolution = board_projects::resolve(board, &name, canonical)?;
        stored.push(StoredName {
            name,
            memories,
            resolution,
        });
    }
    stored.sort_by(|a, b| {
        b.memories
            .cmp(&a.memories)
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut registered_off_board = Vec::new();
    for project in crate::project::list(store)?.projects {
        let name = project.entity.name;
        if matches!(
            board_projects::resolve(board, &name, canonical)?,
            Resolution::Unknown { .. }
        ) {
            registered_off_board.push(name);
        }
    }

    Ok(Report {
        board_fetched_at: board.fetched_at.to_rfc3339(),
        board_stale: board.is_stale(Utc::now()),
        board_projects: board.projects.len(),
        stored,
        registered_off_board,
        board_spelling_pairs: spelling_pairs(board),
    })
}

/// Board names that collide once case, `-` and `_` are ignored.
fn spelling_pairs(board: &BoardList) -> Vec<Vec<String>> {
    let mut by_key: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in &board.projects {
        let key = crate::entity::normalize_entity_name(&p.name).replace('-', "_");
        by_key.entry(key).or_default().push(p.name.clone());
    }
    by_key
        .into_values()
        .filter(|names| names.len() > 1)
        .collect()
}

/// The report as markdown, for a person to read.
pub fn render(report: &Report) -> String {
    let stale = if report.board_stale { ", STALE" } else { "" };
    let mut out = format!(
        "# Project names against Mill Board\n\nBoard list: {} projects, fetched {}{stale}.\n\n\
         | Stored project | Memories | Against the board |\n|---|---|---|\n",
        report.board_projects, report.board_fetched_at
    );
    for row in &report.stored {
        let verdict = match &row.resolution {
            Resolution::Exact { project } if *project == row.name => "on the board".to_string(),
            Resolution::Exact { project } => format!("on the board as {project} (case)"),
            Resolution::Alias { project } => format!("alias of {project}"),
            Resolution::Ambiguous { projects } => format!("AMBIGUOUS: {}", projects.join(", ")),
            Resolution::Unknown {
                suggestion: Some(s),
            } => format!("UNKNOWN; spelling of {s}? needs an alias or a fold"),
            Resolution::Unknown { suggestion: None } => "UNKNOWN".to_string(),
        };
        let _ = writeln!(out, "| {} | {} | {verdict} |", row.name, row.memories);
    }
    out.push_str("\n## Registered in remind-me, not on the board\n\n");
    list_or_none(&mut out, report.registered_off_board.iter().cloned());
    out.push_str("\n## Board names differing only in case, `-` or `_`\n\n");
    list_or_none(
        &mut out,
        report.board_spelling_pairs.iter().map(|p| p.join(" / ")),
    );
    out
}

fn list_or_none(out: &mut String, items: impl Iterator<Item = String>) {
    let mut any = false;
    for item in items {
        any = true;
        let _ = writeln!(out, "- {item}");
    }
    if !any {
        out.push_str("None.\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board_projects::{BoardProject, BoardStatus};

    fn board(names: &[&str]) -> BoardList {
        BoardList {
            fetched_at: Utc::now(),
            url: "http://board".into(),
            projects: names
                .iter()
                .map(|n| BoardProject {
                    name: (*n).into(),
                    status: BoardStatus::Active,
                    repos: vec![],
                })
                .collect(),
        }
    }

    #[test]
    fn spelling_pairs_group_case_and_dash_variants_only() {
        let pairs = spelling_pairs(&board(&["a-b", "a_b", "C", "c", "d"]));
        assert_eq!(
            pairs,
            vec![
                vec!["a-b".to_string(), "a_b".into()],
                vec!["C".into(), "c".into()]
            ]
        );
    }

    #[test]
    fn the_rendering_flags_unknown_and_suggests_a_spelling() {
        let report = Report {
            board_fetched_at: "2026-12-07T00:00:00Z".into(),
            board_stale: true,
            board_projects: 2,
            stored: vec![
                StoredName {
                    name: "let-em-loose".into(),
                    memories: 9,
                    resolution: Resolution::Unknown {
                        suggestion: Some("let_em_loose".into()),
                    },
                },
                StoredName {
                    name: "memory".into(),
                    memories: 3,
                    resolution: Resolution::Unknown { suggestion: None },
                },
            ],
            registered_off_board: vec![],
            board_spelling_pairs: vec![],
        };
        let text = render(&report);
        assert!(text.contains("STALE"));
        assert!(text.contains("| let-em-loose | 9 | UNKNOWN; spelling of let_em_loose?"));
        assert!(text.contains("| memory | 3 | UNKNOWN |"));
        assert!(text.contains("None."));
    }
}
