//! ADRs as views of remind-me decisions (cards #1880 and #1881; design in
//! `docs/design/adr-as-decisions.md`).
//!
//! A decision with `metadata.adr = true` is one ADR. The record holds the
//! whole file, so it renders back as it was written: `adr_ref`, `title`,
//! `adr_header` (the lines between the heading and the first `##`, verbatim),
//! `adr_sections` (every `##` section in file order) and `adr_path` (where the
//! file lives; only its name is used, under the export's `--out`). Output is
//! a bundle of sealed files plus a sealed `README.md` index, byte-stable for
//! the same rows. Nothing flows back from the files except through the
//! import's dry run ([`parse`], [`dry_run`]).

use crate::db::memories::{Memories, NewMemory};
use crate::db::{Store, StoreError};
use crate::decisions_log::{select, DecisionsLog, DecisionsQuery};
use crate::models::Memory;
use serde::{Deserialize, Serialize};

/// One `##` section, heading text without the `## `.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub heading: String,
    pub body: String,
}

/// Everything a file holds. `number` is the digits of `ADR-NNNN`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adr {
    pub number: u32,
    pub title: String,
    pub header: String,
    pub sections: Vec<Section>,
}

/// One generated file: a bare name (no directory) and its sealed text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdrFile {
    pub name: String,
    pub text: String,
}

/// The index's file name.
pub const INDEX: &str = "README.md";

impl Adr {
    /// `ADR-0041`.
    pub fn reference(&self) -> String {
        format!("ADR-{:04}", self.number)
    }

    /// The file as written, unsealed: heading, header, then each section.
    pub fn render(&self) -> String {
        let mut out = format!("# {}: {}\n\n", self.reference(), self.title);
        if !self.header.is_empty() {
            out.push_str(&self.header);
            out.push_str("\n\n");
        }
        for s in &self.sections {
            out.push_str(&format!("## {}\n\n", s.heading));
            if !s.body.is_empty() {
                out.push_str(&s.body);
                out.push_str("\n\n");
            }
        }
        out.truncate(out.trim_end().len());
        out.push('\n');
        out
    }

    /// The text of the `Status:` line (its first line only), if any.
    pub fn status(&self) -> Option<&str> {
        self.header
            .lines()
            .find_map(|l| l.strip_prefix("Status:"))
            .map(str::trim)
    }
}

fn invalid(why: String) -> StoreError {
    StoreError::Invalid(why)
}

/// A file name must be `NNNN-slug.md`: no directory, nothing but lowercase
/// letters, digits and hyphens, so a stored path cannot escape `--out`.
pub fn valid_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".md") else {
        return false;
    };
    let Some((digits, slug)) = stem.split_once('-') else {
        return false;
    };
    digits.len() == 4
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !slug.is_empty()
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A decision's ADR record and file name, or why it is malformed.
fn record(memory: &Memory) -> Result<(Adr, String), StoreError> {
    let bad = |what: &str| invalid(format!("adr {}: {what}", memory.id));
    let meta = &memory.metadata;
    let text = |key: &str| meta.get(key).and_then(|v| v.as_str());
    let number = text("adr_ref")
        .and_then(|r| r.strip_prefix("ADR-"))
        .and_then(|d| d.parse::<u32>().ok())
        .ok_or_else(|| bad("adr_ref must look like ADR-0041"))?;
    let sections: Vec<Section> =
        serde_json::from_value(meta.get("adr_sections").cloned().unwrap_or_default())
            .map_err(|_| bad("adr_sections must be a list of {heading, body}"))?;
    let name = text("adr_path")
        .and_then(|p| p.rsplit('/').next())
        .filter(|n| valid_name(n))
        .ok_or_else(|| bad("adr_path must end in NNNN-slug.md"))?;
    if name[..4].parse::<u32>().ok() != Some(number) {
        return Err(bad("adr_path's number must match adr_ref"));
    }
    let adr = Adr {
        number,
        title: text("title")
            .ok_or_else(|| bad("title is missing"))?
            .to_string(),
        header: text("adr_header").unwrap_or_default().to_string(),
        sections,
    };
    Ok((adr, name.to_string()))
}

/// Render one project's ADRs as a bundle: a JSON list of [`AdrFile`], each
/// sealed, ending with the index. `rows` counts the ADRs.
pub fn export(store: &Store<'_>, query: &DecisionsQuery) -> crate::db::Result<DecisionsLog> {
    let all = Memories::new(store).live_of_type("decision")?;
    let with_superseded = DecisionsQuery {
        include_superseded: true,
        ..query.clone()
    };
    let mut rows = Vec::new();
    for memory in select(&all, &with_superseded) {
        if memory.metadata.get("adr").and_then(|v| v.as_bool()) == Some(true) {
            let (adr, name) = record(memory)?;
            rows.push((memory, adr, name));
        }
    }
    rows.sort_by(|a, b| (a.1.number, &a.0.id).cmp(&(b.1.number, &b.0.id)));
    let (mut numbers, mut names) = (
        std::collections::HashSet::new(),
        std::collections::HashSet::new(),
    );
    for (_, adr, name) in &rows {
        if !numbers.insert(adr.number) {
            return Err(invalid(format!("two decisions hold {}", adr.reference())));
        }
        if !names.insert(name.as_str()) {
            return Err(invalid(format!("two decisions share the file {name}")));
        }
    }
    let mut files: Vec<AdrFile> = rows
        .iter()
        .map(|(_, adr, name)| AdrFile {
            name: name.clone(),
            text: crate::export_seal::seal(&adr.render()),
        })
        .collect();
    files.push(AdrFile {
        name: INDEX.to_string(),
        text: crate::export_seal::seal(&index(query, &rows)),
    });
    let markdown = serde_json::to_string(&files).map_err(|e| invalid(format!("adr: {e}")))?;
    Ok(DecisionsLog {
        markdown,
        rows: rows.len(),
    })
}

/// The index: one line per ADR, with its status and, when a later decision
/// replaced it, the successor's reference.
fn index(query: &DecisionsQuery, rows: &[(&Memory, Adr, String)]) -> String {
    let mut out = format!(
        "# ADRs: {}\n\nGenerated from remind-me by `rusty-remind-me export --template adr --project {}`; do not hand-edit.\n\n",
        query.project,
        crate::decisions_log::shell_quote(&query.project)
    );
    out.push_str("| ADR | Title | Status | Superseded by |\n|---|---|---|---|\n");
    for (memory, adr, name) in rows {
        let successor = memory
            .superseded_by
            .as_deref()
            .and_then(|id| rows.iter().find(|r| r.0.id == id))
            .map_or(String::new(), |r| r.1.reference());
        let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
        out.push_str(&format!(
            "| [{}]({name}) | {} | {} | {successor} |\n",
            adr.reference(),
            cell(&adr.title),
            cell(adr.status().unwrap_or("")),
        ));
    }
    out
}

/// Read one ADR file as written (a trailing seal line is ignored). Lines
/// inside a code fence never start a section. Errors name what is missing.
pub fn parse(text: &str) -> Result<Adr, String> {
    let body = unsealed(text);
    let mut lines = body.lines();
    let first = lines.next().ok_or("empty file")?;
    let (number, title) = first
        .strip_prefix("# ADR-")
        .and_then(|r| r.split_once(": "))
        .and_then(|(d, t)| Some((d.parse::<u32>().ok()?, t.to_string())))
        .ok_or("first line is not `# ADR-NNNN: title`")?;
    let mut header: Vec<&str> = Vec::new();
    let mut sections: Vec<(String, Vec<&str>)> = Vec::new();
    let mut fenced = false;
    for line in lines {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        match (line.strip_prefix("## "), fenced) {
            (Some(heading), false) => sections.push((heading.to_string(), Vec::new())),
            _ => match sections.last_mut() {
                Some((_, b)) => b.push(line),
                None => header.push(line),
            },
        }
    }
    let join = |l: &[&str]| l.join("\n").trim_matches('\n').to_string();
    Ok(Adr {
        number,
        title,
        header: join(&header),
        sections: sections
            .into_iter()
            .map(|(heading, b)| Section {
                heading,
                body: join(&b),
            })
            .collect(),
    })
}

/// What an import of `text` would do, store-free: the parsed record and the
/// difference between the file and its re-render (empty when they match).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DryRun {
    pub adr: Adr,
    pub diff: Vec<String>,
}

/// `text` without a seal on its last line, if it has one.
fn unsealed(text: &str) -> &str {
    let Some(body) = text.strip_suffix('\n') else {
        return text;
    };
    match body.rsplit_once('\n') {
        Some((rest, last)) if last.starts_with(crate::export_seal::PREFIX) => {
            &text[..rest.len() + 1]
        }
        _ => text,
    }
}

/// Parse `text`, render it back and list every line that differs.
pub fn dry_run(text: &str) -> Result<DryRun, String> {
    let adr = parse(text)?;
    let original = unsealed(text);
    let diff = line_diff(original, &adr.render());
    Ok(DryRun { adr, diff })
}

/// `-`/`+` lines at the first position where the two texts part, plus the
/// line counts; empty when equal. A summary for a human, not a patch.
fn line_diff(a: &str, b: &str) -> Vec<String> {
    if a == b {
        return Vec::new();
    }
    let (la, lb): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let at = la.iter().zip(&lb).take_while(|(x, y)| x == y).count();
    let mut out = vec![format!("first difference at line {}", at + 1)];
    if let Some(x) = la.get(at) {
        out.push(format!("- {x}"));
    }
    if let Some(y) = lb.get(at) {
        out.push(format!("+ {y}"));
    }
    out.push(format!("lines: file {}, render {}", la.len(), lb.len()));
    out
}

/// What an import found, by ADR reference. `problems` refuse the whole
/// import; `notes` do not (a file that renders back with a small difference
/// is stored as parsed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub new: Vec<String>,
    pub unchanged: Vec<String>,
    pub problems: Vec<String>,
    pub notes: Vec<String>,
    /// Whether the new rows were written (never when `problems` is not empty).
    pub applied: bool,
}

/// One parsed file with the name it came from.
struct Parsed {
    name: String,
    adr: Adr,
}

/// The decision row an ADR becomes. `content` is the Decision section (the
/// title when there is none); everything needed to render the file again is
/// in the metadata, and the `context` and `consequences` copies are for search.
fn new_row(parsed: &Parsed, project: &str, repo: &str, dir: &str, now: &str) -> NewMemory {
    let adr = &parsed.adr;
    let body = |h: &str| {
        adr.sections
            .iter()
            .find(|s| s.heading == h)
            .map(|s| s.body.clone())
    };
    let mut meta = serde_json::json!({
        "adr": true,
        "adr_ref": adr.reference(),
        "title": adr.title,
        "adr_header": adr.header,
        "adr_sections": adr.sections,
        "adr_path": format!("{dir}/{}", parsed.name),
        "adr_repo": repo,
        "rationale": format!("Imported from {repo} {dir}/{}; the file is the record, see adr_sections.", parsed.name),
        "tag": "agreed",
        "source": format!("{repo} {dir}/{}", parsed.name),
    });
    for (key, heading) in [("context", "Context"), ("consequences", "Consequences")] {
        if let Some(text) = body(heading) {
            meta[key] = text.into();
        }
    }
    if let Some(day) = adr
        .header
        .lines()
        .find_map(|l| l.strip_prefix("Date:"))
        .map(str::trim)
        .filter(|d| d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-')
    {
        meta["occurred_at"] = format!("{day}T00:00:00Z").into();
    }
    let mut row = NewMemory::new(
        format!("mem_{}", uuid::Uuid::new_v4().simple()),
        body("Decision").unwrap_or_else(|| adr.title.clone()),
        now,
    );
    row.memory_type = "decision".into();
    row.category = "decision".into();
    row.project = Some(project.to_string());
    row.source = "adr-import".into();
    row.client = "adr-import".into();
    row.tags = vec!["adr".into(), adr.reference().to_lowercase()];
    row.metadata = meta;
    row
}

/// Plan an import of `files` (name, text) as `project`'s ADRs, and with
/// `apply` write the new rows in one transaction. Never overwrites: a stored
/// ADR that differs from its file is a problem. A file whose `Status:` starts
/// "Superseded by ADR-NNNN" gets that successor when the successor is stored
/// or new. Nothing is written when there is any problem.
pub fn import(
    store: &Store<'_>,
    project: &str,
    repo: &str,
    dir: &str,
    files: &[AdrFile],
    apply: bool,
) -> crate::db::Result<ImportReport> {
    let mut report = ImportReport::default();
    let mut parsed: Vec<Parsed> = Vec::new();
    for file in files {
        if !valid_name(&file.name) {
            report
                .problems
                .push(format!("{}: not an NNNN-slug.md name", file.name));
            continue;
        }
        match dry_run(&file.text) {
            Err(why) => report.problems.push(format!("{}: {why}", file.name)),
            Ok(run) if file.name[..4].parse::<u32>().ok() != Some(run.adr.number) => report
                .problems
                .push(format!("{}: heading is {}", file.name, run.adr.reference())),
            Ok(run) if parsed.iter().any(|p| p.adr.number == run.adr.number) => {
                report.problems.push(format!(
                    "{}: {} appears twice",
                    file.name,
                    run.adr.reference()
                ))
            }
            Ok(run) => {
                if !run.diff.is_empty() {
                    report.notes.push(format!(
                        "{}: renders back differently ({})",
                        file.name,
                        run.diff.first().cloned().unwrap_or_default()
                    ));
                }
                parsed.push(Parsed {
                    name: file.name.clone(),
                    adr: run.adr,
                });
            }
        }
    }
    let in_project: Vec<Memory> = Memories::new(store)
        .live_of_type("decision")?
        .into_iter()
        .filter(|m| {
            m.project
                .as_deref()
                .is_some_and(|p| p.trim().eq_ignore_ascii_case(project.trim()))
        })
        .filter(|m| m.metadata.get("adr").and_then(|v| v.as_bool()) == Some(true))
        .collect();
    // A stored ADR-marked row that does not validate would make the project
    // unexportable and could hide a duplicate: refuse the whole import.
    let mut stored: Vec<(Memory, Adr, String)> = Vec::new();
    for memory in in_project {
        match record(&memory) {
            Ok((adr, name)) => stored.push((memory, adr, name)),
            Err(why) => report
                .problems
                .push(format!("stored decision is malformed: {why}")),
        }
    }
    // Same identity rule as the exporter: one row per number and per file.
    let (mut numbers, mut names) = (
        std::collections::HashSet::new(),
        std::collections::HashSet::new(),
    );
    for (_, adr, name) in &stored {
        if !numbers.insert(adr.number) {
            report
                .problems
                .push(format!("two stored decisions hold {}", adr.reference()));
        }
        if !names.insert(name.as_str()) {
            report
                .problems
                .push(format!("two stored decisions share the file {name}"));
        }
    }
    let mut rows: Vec<(String, NewMemory)> = Vec::new();
    let now = chrono::Utc::now().to_rfc3339();
    for p in &parsed {
        let reference = p.adr.reference();
        let place = |m: &Memory| {
            let text = |k: &str| {
                m.metadata
                    .get(k)
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            };
            (text("adr_repo"), text("adr_path"))
        };
        let wanted = (Some(repo.to_string()), Some(format!("{dir}/{}", p.name)));
        match stored.iter().find(|(_, a, _)| a.number == p.adr.number) {
            Some((m, a, _)) if *a == p.adr && place(m) == wanted => report.unchanged.push(reference),
            Some(_) => report.problems.push(format!(
                "{reference}: the stored ADR differs from {} (text, file name, repo or path); never overwritten",
                p.name
            )),
            None => {
                report.new.push(reference.clone());
                rows.push((reference, new_row(p, project, repo, dir, &now)));
            }
        }
    }
    for (reference, row) in &rows {
        let successor = superseded_by_ref(&row.metadata);
        let known = |s: &str| {
            rows.iter().any(|(r, _)| r == s) || stored.iter().any(|(_, a, _)| a.reference() == s)
        };
        if successor.as_deref().is_some_and(|s| !known(s)) {
            report.problems.push(format!(
                "{reference}: successor {} is neither stored nor in these files",
                successor.unwrap_or_default()
            ));
        }
    }
    if !apply || !report.problems.is_empty() || rows.is_empty() {
        return Ok(report);
    }
    store.transaction(|tx| -> crate::db::Result<()> {
        let memories = Memories::new(tx);
        for (_, row) in &rows {
            memories.insert(row)?;
        }
        for (reference, row) in &rows {
            let Some(successor) = superseded_by_ref(&row.metadata) else {
                continue;
            };
            let id = rows
                .iter()
                .find(|(r, _)| *r == successor)
                .map(|(_, r)| r.id.clone())
                .or_else(|| {
                    stored
                        .iter()
                        .find(|(_, a, _)| a.reference() == successor)
                        .map(|(m, _, _)| m.id.clone())
                });
            match id {
                Some(id) => memories.set_superseded_by(&row.id, &id, None)?,
                None => {
                    return Err(invalid(format!(
                        "{reference}: successor {successor} is not stored"
                    )))
                }
            }
        }
        Ok(())
    })?;
    report.applied = true;
    Ok(report)
}

/// `ADR-0021` when the row's `Status:` starts "Superseded by ADR-0021".
fn superseded_by_ref(metadata: &serde_json::Value) -> Option<String> {
    let header = metadata.get("adr_header")?.as_str()?;
    let status = header
        .lines()
        .find_map(|l| l.strip_prefix("Status:"))?
        .trim();
    let rest = status.strip_prefix("Superseded by ")?;
    let rest = rest.strip_prefix('[').unwrap_or(rest);
    let digits: String = rest
        .strip_prefix("ADR-")?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (digits.len() == 4).then(|| format!("ADR-{digits}"))
}
