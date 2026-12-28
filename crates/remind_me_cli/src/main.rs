#[cfg(test)]
#[path = "../../remind_me_core/src/test_env.rs"]
mod test_env;

mod adr_cmd;
mod daemon;
mod session;
mod store_cmd;

use daemon::Store;
use remind_me_api::ApiServer;
use remind_me_core::daemon::ops::{Op, TopicAction};
use remind_me_core::dialog_apply::Applied as BackfillApplied;
use remind_me_core::dialog_backfill::Report as BackfillReport;
use remind_me_core::dialog_parity::Report as ParityReport;
use remind_me_core::dialog_rebuild::Report as RebuildReport;
use remind_me_core::dialog_reconcile::Report as DialogReport;
use remind_me_core::dialog_status::Status as DialogStatus;
use remind_me_core::dialog_strip::{
    Applied as StripApplied, Report as StripReport, Restored as BodiesRestored,
};
use remind_me_core::entity::Entity;
use remind_me_core::entity_duplicates::{self, DuplicateCandidate};
use remind_me_core::models::{Memory, MemoryListResult, MemorySearchResult};
use remind_me_core::stats::Stats;
use remind_me_core::wiki::WikiPage;
use remind_me_core::wiki_compile::AutoReport;
use remind_me_core::wiki_import::WikiImportReport;
use remind_me_core::{
    reminders, updater, AttachmentInput, EntityInput, MemoryAddInput, MemoryListInput,
    MemorySearchInput, ResponseFormat, LIST_LIMIT_MAX, LIST_LIMIT_MIN,
};
use remind_me_mcp::McpServer;
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn get_target_config_paths() -> Vec<(PathBuf, &'static str, &'static str)> {
    let mut targets = Vec::new();
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

    #[cfg(target_os = "windows")]
    {
        let appdata = env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join("AppData").join("Roaming"));
        targets.push((
            appdata.join("Claude").join("claude_desktop_config.json"),
            "Claude Desktop",
            "claude-desktop",
        ));
    }
    #[cfg(not(target_os = "windows"))]
    {
        targets.push((
            home.join(".config")
                .join("Claude")
                .join("claude_desktop_config.json"),
            "Claude Desktop",
            "claude-desktop",
        ));
    }

    targets.push((
        home.join(".gemini")
            .join("antigravity")
            .join("mcp_config.json"),
        "Antigravity",
        "antigravity",
    ));
    targets.push((home.join(".cursor").join("mcp.json"), "Cursor", "cursor"));
    targets.push((
        home.join(".mcp").join("config.json"),
        "Codex / Generic MCP Client",
        "mcp",
    ));

    targets
}

const CONFIGURE_USAGE: &str = "\
Usage: rusty-remind-me configure [--node-id ID] [--db-path PATH]
                                 [--default-format json|markdown]

Writes the MCP server entry for every client this tool knows about. --node-id
sets the identity stamped on every memory those clients write.";

/// Parsed `configure` flags.
#[derive(Debug, Default, PartialEq, Eq)]
struct ConfigureArgs {
    node_id: Option<String>,
    db_path: Option<String>,
    default_format: Option<String>,
}

fn parse_configure_args(args: &[String]) -> Result<ConfigureArgs, String> {
    let mut parsed = ConfigureArgs::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            flag @ ("--node-id" | "--db-path" | "--default-format") => {
                let value = args.get(i + 1).ok_or_else(|| {
                    format!("Error: {} expects a value.\n{}", flag, CONFIGURE_USAGE)
                })?;
                match flag {
                    "--node-id" => parsed.node_id = Some(value.clone()),
                    "--db-path" => parsed.db_path = Some(value.clone()),
                    // Validated here rather than at read time: a typo written
                    // into every MCP client config would otherwise be silently
                    // ignored by the server and look like the flag did nothing.
                    _ => match value.as_str() {
                        "json" | "markdown" => parsed.default_format = Some(value.clone()),
                        other => {
                            return Err(format!(
                            "Error: --default-format expects `json` or `markdown`, got {:?}.\n{}",
                            other, CONFIGURE_USAGE
                        ))
                        }
                    },
                }
                i += 2;
            }
            // Named, so someone following an old guide learns why the flag
            // went rather than that it is misspelled.
            flag @ ("--hub-url" | "--peer-port" | "--sync-interval" | "--secret"
            | "--sync-secret") => {
                return Err(format!(
                    "Error: {} is gone: remind-me no longer syncs between nodes.\n{}",
                    flag, CONFIGURE_USAGE
                ));
            }
            other => {
                return Err(format!(
                    "Error: unknown flag {:?}.\n{}",
                    other, CONFIGURE_USAGE
                ));
            }
        }
    }
    Ok(parsed)
}

fn configure_mcp_clients(parsed: &ConfigureArgs) -> Result<(), Box<dyn std::error::Error>> {
    let current_exe = env::current_exe()?;
    let exe_str = current_exe.to_string_lossy().to_string();
    let db_path = match &parsed.db_path {
        Some(p) => PathBuf::from(p),
        // Was `~/.remind_me/remind_me.db` -- underscore, and a filename neither
        // the runtime path nor the reference used. Now the one resolver, so a
        // client configured here and a bare `rusty-remind-me` open one file.
        None => remind_me_core::db::resolve_db_path(),
    };

    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut env_map = json!({
        "REMIND_ME_DB_PATH": db_path.to_string_lossy()
    });

    // Only written when asked for. An entry that always pinned the default
    // would freeze it into every client config, so a later change to the
    // shipped default could never reach anyone who had run `configure`.
    if let Some(format) = &parsed.default_format {
        env_map[remind_me_mcp::DEFAULT_FORMAT_ENV] = json!(format);
    }

    if let Some(node_id) = &parsed.node_id {
        env_map[remind_me_core::sync::NODE_ID_ENV] = json!(node_id);
    }

    for (config_path, name, client_slug) in get_target_config_paths() {
        // Built per target rather than once: REMIND_ME_CLIENT is the writer
        // recorded against every memory, so "which app was this typed
        // into" is answerable in /stats. Left unset it is `unknown` for
        // everything, which is the same as not having the field.
        let mut env_for_target = env_map.clone();
        env_for_target[remind_me_core::sync::CLIENT_ENV] = json!(client_slug);
        let server_entry = json!({
            "command": exe_str,
            "args": ["server"],
            "env": env_for_target,
        });

        if let Some(parent) = config_path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        let mut data: Value = json!({ "mcpServers": {} });

        if config_path.exists() {
            if let Ok(content) = fs::read_to_string(&config_path) {
                if let Ok(parsed) = serde_json::from_str::<Value>(&content) {
                    if parsed.is_object() {
                        data = parsed;
                    }
                }
            }
        }

        if !data.get("mcpServers").is_some_and(|v| v.is_object()) {
            data["mcpServers"] = json!({});
        }

        data["mcpServers"]["rusty-remind-me"] = server_entry;

        if let Ok(json_str) = serde_json::to_string_pretty(&data) {
            if fs::write(&config_path, json_str).is_ok() {
                println!("✔ Configured {}: {}", name, config_path.display());
            }
        }
    }

    println!("\nSetup complete! Restart your client application to activate rusty-remind-me.");
    Ok(())
}

/// Parsed form of `rusty-remind-me list [--limit N] [--category C] [--json]`.
///
/// The flag set is deliberately the reference's, not this crate's tool input's.
/// [`MemoryListInput`] also carries `tags`, `source`, `offset` and
/// `include_sensitive`, but `remind_me_mcp/cli.py`'s `list_p` exposes only
/// `--limit`, `--category` and `--json` — and a CLI that accepts flags the
/// reference rejects is the same drop-in divergence in the other direction.
#[derive(Debug)]
struct ListArgs {
    limit: usize,
    category: Option<String>,
    scope: remind_me_core::context::ScopeFilter,
    as_json: bool,
}

/// Parse `list`'s flags, or return the message to print to stderr.
///
/// Returns `Err` rather than exiting so this is testable without a process
/// boundary; `main` is what turns the message into an exit code.
fn parse_list_args(args: &[String]) -> Result<ListArgs, String> {
    let mut parsed = ListArgs {
        // Matches `list_p.add_argument("--limit", type=int, default=20)`.
        limit: 20,
        category: None,
        scope: Default::default(),
        as_json: false,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                parsed.as_json = true;
                i += 1;
            }
            "--limit" | "--category" => {
                let flag = &args[i];
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| format!("Error: {} expects a value.\n{}", flag, LIST_USAGE))?;
                if flag == "--limit" {
                    let n: usize = value.parse().map_err(|_| {
                        format!("Error: --limit expects a number, got {:?}.", value)
                    })?;
                    // The reference's MemoryListInput bounds `limit`, so an
                    // out-of-range value is a validation error there. Rejecting
                    // here rather than deferring to `list_memories`, which
                    // clamps silently — a caller who asked for 500 should be
                    // told they got 100, not quietly handed a short page.
                    if !(LIST_LIMIT_MIN..=LIST_LIMIT_MAX).contains(&n) {
                        return Err(format!(
                            "Error: --limit must be between {} and {}, got {}.",
                            LIST_LIMIT_MIN, LIST_LIMIT_MAX, n
                        ));
                    }
                    parsed.limit = n;
                } else {
                    parsed.category = Some(value.clone());
                }
                i += 2;
            }
            flag @ ("--project" | "--branch" | "--session" | "--written-by") => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| format!("Error: {} expects a value.\n{}", flag, LIST_USAGE))?;
                parsed.scope.set_from_flag(flag, value);
                i += 2;
            }
            other => {
                return Err(format!("Error: unknown flag {:?}.\n{}", other, LIST_USAGE));
            }
        }
    }
    Ok(parsed)
}

const LIST_USAGE: &str = "Usage: rusty-remind-me list [--limit N] [--category CATEGORY] [--project P] [--branch B] [--session ID] [--json]";

const ADD_USAGE: &str =
    "Usage: rusty-remind-me add <content> [--category CATEGORY] [--tags a,b,c] [--attach PATH]...";

const RESOLVE_USAGE: &str = "Usage: rusty-remind-me resolve <id> \
(<done|abandoned|reverted|superseded> | --review <held|revised|reverted>) [--note TEXT]";

const MUTE_USAGE: &str =
    "Usage: rusty-remind-me <mute|unmute> <entity|topic|tag> <VALUE> [--project NAME]";

/// Parsed form of `rusty-remind-me mute|unmute <target> <value> [--project NAME]`.
#[derive(Debug, PartialEq)]
struct MuteArgs {
    target: String,
    value: String,
    project: Option<String>,
}

fn parse_mute_args(args: &[String]) -> Result<MuteArgs, String> {
    let mut words: Vec<&String> = Vec::new();
    let mut project = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--project" {
            project = Some(flag_value(args, i, "--project", MUTE_USAGE)?);
            i += 2;
        } else if args[i].starts_with("--") {
            return Err(format!(
                "Error: unknown flag {:?}.\n{}",
                args[i], MUTE_USAGE
            ));
        } else {
            words.push(&args[i]);
            i += 1;
        }
    }
    match &words[..] {
        [target, value] => {
            check_one_of("target", target, &["entity", "topic", "tag"])?;
            Ok(MuteArgs {
                target: target.to_string(),
                value: value.to_string(),
                project,
            })
        }
        _ => Err(MUTE_USAGE.to_string()),
    }
}

const WIKI_COMPILE_USAGE: &str =
    "Usage: rusty-remind-me wiki-compile --auto [--max-batches N] [--allow-shrink]\n       \
rusty-remind-me wiki-compile --since YYYY-MM-DD|none [--count]";

/// Parsed form of `rusty-remind-me wiki-compile ...`: an automatic compile,
/// or `--since`, which only moves the recent lane. A compile needs `--auto`: the brief-and-mark mode is for a model driving the
/// MCP tool, not a person at a shell.
fn parse_wiki_compile_args(args: &[String]) -> Result<Op, String> {
    if args.iter().any(|a| a == "--since") {
        return parse_wiki_since_args(args);
    }
    let mut auto = false;
    let mut max_batches = remind_me_core::wiki_compile::AutoOptions::default().max_batches;
    let mut allow_shrink = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--auto" => auto = true,
            "--allow-shrink" => allow_shrink = true,
            "--max-batches" => {
                let value = flag_value(args, i, "--max-batches", WIKI_COMPILE_USAGE)?;
                max_batches = match value.parse::<usize>() {
                    Ok(n) if n > 0 => n,
                    _ => {
                        return Err(format!(
                            "Error: --max-batches must be a positive number, got {value:?}.\n{WIKI_COMPILE_USAGE}"
                        ))
                    }
                };
                i += 1;
            }
            other => {
                return Err(format!(
                    "Error: unknown argument {other:?}.\n{WIKI_COMPILE_USAGE}"
                ))
            }
        }
        i += 1;
    }
    if !auto {
        return Err(format!(
            "Error: wiki-compile needs --auto; a model drives the brief-and-mark mode through remind_me_wiki_compile.\n{WIKI_COMPILE_USAGE}"
        ));
    }
    Ok(Op::WikiAutoCompile {
        max_batches,
        allow_shrink,
    })
}

/// Parsed form of `wiki-compile --since DATE|none [--count]`.
fn parse_wiki_since_args(args: &[String]) -> Result<Op, String> {
    let (since, rest) = match args {
        [flag, since, rest @ ..] if flag == "--since" => (since.clone(), rest),
        _ => {
            return Err(format!(
                "Error: --since needs a date or none, first.\n{WIKI_COMPILE_USAGE}"
            ))
        }
    };
    let dry_run = match rest {
        [] => false,
        [flag] if flag == "--count" => true,
        _ => {
            return Err(format!(
                "Error: --since takes only --count.\n{WIKI_COMPILE_USAGE}"
            ))
        }
    };
    Ok(Op::WikiCompileSince { since, dry_run })
}

const TOPICS_USAGE: &str = "Usage: rusty-remind-me topics seed\n       \
rusty-remind-me topics name <run> [--max N]\n       \
rusty-remind-me topics apply <run> [--dry-run]\n       \
rusty-remind-me topics assign\n       \
rusty-remind-me topics report\n       \
rusty-remind-me topics rebalance [--apply]\n       \
rusty-remind-me topics merge <from> <into> --because TEXT\n       \
rusty-remind-me topics rename <from> <to> --because TEXT\n       \
rusty-remind-me topics move <topic> <parent|root> --because TEXT\n       \
rusty-remind-me topics retire <topic> --because TEXT";

/// Nodes one `topics name` call names unless `--max` says otherwise.
const DEFAULT_NAME_MAX: usize = 50;

/// Parsed form of `rusty-remind-me topics <seed|name|apply> ...`.
fn parse_topics_args(args: &[String]) -> Result<Op, String> {
    let usage = |why: &str| format!("Error: {why}.\n{TOPICS_USAGE}");
    match args.first().map(String::as_str) {
        Some("seed") if args.len() == 1 => Ok(Op::TopicsSeed),
        Some("assign") if args.len() == 1 => Ok(Op::TopicsAssign),
        Some("report") if args.len() == 1 => Ok(Op::TopicsReport),
        Some("rebalance") => match &args[1..] {
            [] => Ok(Op::TopicsRebalance { apply: false }),
            [flag] if flag == "--apply" => Ok(Op::TopicsRebalance { apply: true }),
            _ => Err(usage("topics rebalance takes only --apply")),
        },
        Some(verb @ ("merge" | "rename" | "move" | "retire")) => {
            parse_topic_change(verb, &args[1..])
        }
        Some("name") => {
            let run = args
                .get(1)
                .ok_or_else(|| usage("topics name needs a run id"))?;
            let max_nodes = match &args[2..] {
                [] => DEFAULT_NAME_MAX,
                [flag, value] if flag == "--max" => match value.parse::<usize>() {
                    Ok(n) if n > 0 => n,
                    _ => {
                        return Err(usage(&format!(
                            "--max must be a positive number, got {value:?}"
                        )))
                    }
                },
                _ => return Err(usage("topics name takes only --max N")),
            };
            Ok(Op::TopicsName {
                run: run.clone(),
                max_nodes,
            })
        }
        Some("apply") => {
            let run = args
                .get(1)
                .ok_or_else(|| usage("topics apply needs a run id"))?;
            let dry_run = match &args[2..] {
                [] => false,
                [flag] if flag == "--dry-run" => true,
                _ => return Err(usage("topics apply takes only --dry-run")),
            };
            Ok(Op::TopicsApply {
                run: run.clone(),
                dry_run,
            })
        }
        _ => Err(usage(
            "expected seed, name, apply, assign, report, rebalance, merge, rename, move or retire",
        )),
    }
}

const ROUTING_USAGE: &str = "Usage: rusty-remind-me routing eval <queries.jsonl> [--run RUN] \
[--beam 1,2,4,8] [--log FILE]

Measures hierarchical routing against flat semantic search (card #1563). Each
line of the queries file is {\"query\", \"relevant\": [memory ids], \"kind\"}.
--run routes by a saved seed run; without it the store is clustered in memory
and nothing is saved. --log writes one JSON line per routed query per beam.
Reads the store only.";

/// Parsed `routing eval` arguments: the eval set's path, the request without
/// its queries, and where to write the descent log.
#[derive(Debug, PartialEq)]
struct RoutingArgs {
    queries: PathBuf,
    run: Option<String>,
    beams: Vec<usize>,
    log: Option<PathBuf>,
}

/// Parse the arguments after `routing`.
fn parse_routing_args(args: &[String]) -> Result<RoutingArgs, String> {
    let usage = |why: &str| format!("Error: {why}.\n{ROUTING_USAGE}");
    let (Some("eval"), Some(queries)) = (args.first().map(String::as_str), args.get(1)) else {
        return Err(usage("expected routing eval <queries.jsonl>"));
    };
    let mut parsed = RoutingArgs {
        queries: PathBuf::from(queries),
        run: None,
        beams: Vec::new(),
        log: None,
    };
    let mut rest = args[2..].iter();
    while let Some(flag) = rest.next() {
        let value = rest
            .next()
            .ok_or_else(|| usage(&format!("{flag} expects a value")))?;
        match flag.as_str() {
            "--run" => parsed.run = Some(value.clone()),
            "--log" => parsed.log = Some(PathBuf::from(value)),
            "--beam" => {
                parsed.beams = value
                    .split(',')
                    .map(|b| b.trim().parse::<usize>().ok().filter(|&n| n > 0))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| {
                        usage(&format!("--beam takes positive numbers, got {value:?}"))
                    })?;
            }
            other => return Err(usage(&format!("unknown argument {other:?}"))),
        }
    }
    Ok(parsed)
}

/// Read an eval set: one JSON query per non-blank line.
fn read_eval_queries(
    path: &std::path::Path,
) -> Result<Vec<remind_me_core::routing::EvalQuery>, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(i, line)| {
            serde_json::from_str(line)
                .map_err(|e| format!("{} line {}: {e}", path.display(), i + 1))
        })
        .collect()
}

/// Write each descent record as one JSON line.
fn write_descents(path: &std::path::Path, descents: &[Value]) -> Result<(), String> {
    let mut text = String::new();
    for record in descents {
        text.push_str(&record.to_string());
        text.push('\n');
    }
    fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// `merge|rename|move <a> <b> --because TEXT` or `retire <a> --because TEXT`.
fn parse_topic_change(verb: &str, rest: &[String]) -> Result<Op, String> {
    let usage = |why: &str| format!("Error: {why}.\n{TOPICS_USAGE}");
    let names = if verb == "retire" { 1 } else { 2 };
    let (positional, flags) = rest.split_at(rest.len().min(names));
    let because = match flags {
        [flag, text] if flag == "--because" && !text.trim().is_empty() => text.clone(),
        _ => return Err(usage(&format!("topics {verb} needs --because TEXT"))),
    };
    let arg = |i: usize| -> Result<String, String> {
        positional
            .get(i)
            .filter(|s| !s.starts_with("--"))
            .cloned()
            .ok_or_else(|| usage(&format!("topics {verb} needs {names} topic name(s)")))
    };
    let action = match verb {
        "merge" => TopicAction::Merge {
            from: arg(0)?,
            into: arg(1)?,
        },
        "rename" => TopicAction::Rename {
            from: arg(0)?,
            to: arg(1)?,
        },
        "move" => TopicAction::Move {
            topic: arg(0)?,
            parent: arg(1)?,
        },
        _ => TopicAction::Retire { topic: arg(0)? },
    };
    Ok(Op::TopicsCurate { action, because })
}

/// What a `resolve` records: whether it was carried out, or whether a
/// decision held up at its follow-up review.
#[derive(Debug, PartialEq, Eq)]
enum Resolution {
    Outcome(String),
    Review(String),
}

/// Parsed form of `rusty-remind-me resolve <id> (<outcome> | --review R) [--note TEXT]`.
#[derive(Debug, PartialEq, Eq)]
struct ResolveArgs {
    memory_id: String,
    resolution: Resolution,
    note: Option<String>,
}

fn parse_resolve_args(args: &[String]) -> Result<ResolveArgs, String> {
    let mut words: Vec<&String> = Vec::new();
    let mut note = None;
    let mut review = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--note" {
            note = Some(flag_value(args, i, "--note", RESOLVE_USAGE)?);
            i += 2;
        } else if args[i] == "--review" {
            review = Some(flag_value(args, i, "--review", RESOLVE_USAGE)?);
            i += 2;
        } else if args[i].starts_with("--") {
            return Err(format!(
                "Error: unknown flag {:?}.\n{}",
                args[i], RESOLVE_USAGE
            ));
        } else {
            words.push(&args[i]);
            i += 1;
        }
    }
    let resolution = match (&words[..], review) {
        ([_, outcome], None) => {
            check_one_of("outcome", outcome, &remind_me_core::kinds::OUTCOMES)?;
            Resolution::Outcome(outcome.to_string())
        }
        ([_], Some(review)) => {
            check_one_of("--review", &review, &remind_me_core::kinds::REVIEW_OUTCOMES)?;
            Resolution::Review(review)
        }
        _ => return Err(RESOLVE_USAGE.to_string()),
    };
    Ok(ResolveArgs {
        memory_id: words[0].clone(),
        resolution,
        note,
    })
}

fn check_one_of(name: &str, value: &str, allowed: &[&str]) -> Result<(), String> {
    if allowed.contains(&value) {
        return Ok(());
    }
    Err(format!(
        "Error: {name} must be one of {}.\n{}",
        allowed.join(", "),
        RESOLVE_USAGE
    ))
}

const SEARCH_USAGE: &str = "Usage: rusty-remind-me search <query> [--limit N] [--project P] [--branch B] [--session ID] [--json]";

/// Parsed form of `rusty-remind-me add <content> [--category C] [--tags a,b]`.
///
/// Same principle as [`ListArgs`]: the flag set is the reference's `add_p`, not
/// [`MemoryAddInput`]'s full field list. The tool input also carries `subject`,
/// `predicate`, `object`, `entities`, `metadata` and `sensitive`; the reference
/// exposes none of them from the command line, and accepting flags it rejects
/// would be the drop-in divergence running the other way.
#[derive(Debug, PartialEq, Eq)]
struct AddArgs {
    content: String,
    category: String,
    tags: Vec<String>,
    /// `--attach <path>`, repeatable: files recorded by fingerprint.
    attach: Vec<String>,
}

/// Parsed form of `rusty-remind-me search <query> [--limit N] [--json]`.
#[derive(Debug, PartialEq, Eq)]
struct SearchArgs {
    query: String,
    limit: usize,
    scope: remind_me_core::context::ScopeFilter,
    as_json: bool,
}

/// Split a `--tags` value the way the reference's `_split_tags` does.
///
/// Comma-separated, trimmed, blanks dropped — so `--tags ""` is an empty list
/// rather than one empty tag, matching `MemoryAddInput.tags`'s own default.
fn split_tags(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// Collect the positional words of a subcommand, rejecting unknown flags.
///
/// # Why this exists at all
///
/// `add` and `search` previously did `args[2..].join(" ")` — every argument,
/// flags included, became the content or the query. `argparse` rejects an
/// unknown flag; a `join` cannot, because every argument is valid text. So
/// `add "note" --category engineering` stored the *string*
/// `"note --category engineering"` in category `general`, exited 0, and printed
/// a success line. The only way to see the bug was to read the row back (#216).
///
/// # Multiple positionals
///
/// The reference declares a single positional, so `add one two` is an error
/// there. Here the words are joined, which is what this CLI already did and
/// what unquoted shell input produces. That is a deliberate superset: it keeps
/// working input working, while the flag handling below closes the actual gap.
///
/// `--` ends flag parsing, so content that genuinely starts with `--` is still
/// expressible.
fn collect_positional<F>(
    args: &[String],
    usage: &'static str,
    mut on_flag: F,
) -> Result<String, String>
where
    F: FnMut(&str, &[String], &mut usize) -> Result<bool, String>,
{
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    let mut flags_done = false;
    while i < args.len() {
        let arg = &args[i];
        if flags_done || !arg.starts_with("--") {
            words.push(arg.clone());
            i += 1;
            continue;
        }
        if arg == "--" {
            flags_done = true;
            i += 1;
            continue;
        }
        if !on_flag(arg, args, &mut i)? {
            return Err(format!("Error: unknown flag {:?}.\n{}", arg, usage));
        }
    }
    if words.is_empty() {
        return Err(usage.to_string());
    }
    Ok(words.join(" "))
}

/// Read the value following a flag, or explain what was missing.
fn flag_value(
    args: &[String],
    i: usize,
    flag: &str,
    usage: &'static str,
) -> Result<String, String> {
    args.get(i + 1)
        .cloned()
        .ok_or_else(|| format!("Error: {} expects a value.\n{}", flag, usage))
}

fn parse_add_args(args: &[String]) -> Result<AddArgs, String> {
    // Matches `add_p.add_argument("--category", default="general")` and
    // `--tags` defaulting to "" -> [].
    let mut category = "general".to_string();
    let mut tags: Vec<String> = Vec::new();
    let mut attach: Vec<String> = Vec::new();

    let content = collect_positional(args, ADD_USAGE, |flag, args, i| match flag {
        "--category" => {
            category = flag_value(args, *i, flag, ADD_USAGE)?;
            *i += 2;
            Ok(true)
        }
        "--tags" => {
            tags = split_tags(&flag_value(args, *i, flag, ADD_USAGE)?);
            *i += 2;
            Ok(true)
        }
        "--attach" => {
            attach.push(flag_value(args, *i, flag, ADD_USAGE)?);
            *i += 2;
            Ok(true)
        }
        _ => Ok(false),
    })?;

    Ok(AddArgs {
        content,
        category,
        tags,
        attach,
    })
}

fn parse_search_args(args: &[String]) -> Result<SearchArgs, String> {
    // `search_p.add_argument("--limit", type=int, default=20)`.
    let mut limit = 20usize;
    let mut as_json = false;
    let mut scope = remind_me_core::context::ScopeFilter::default();

    let query = collect_positional(args, SEARCH_USAGE, |flag, args, i| match flag {
        "--project" | "--branch" | "--session" | "--written-by" => {
            scope.set_from_flag(flag, &flag_value(args, *i, flag, SEARCH_USAGE)?);
            *i += 2;
            Ok(true)
        }
        "--json" => {
            as_json = true;
            *i += 1;
            Ok(true)
        }
        "--limit" => {
            let raw = flag_value(args, *i, flag, SEARCH_USAGE)?;
            let n: usize = raw
                .parse()
                .map_err(|_| format!("Error: --limit expects a number, got {:?}.", raw))?;
            // Bounded like `list`'s, and for the same reason: `search_memories`
            // would otherwise clamp silently, and a caller who asked for 500
            // should be told they got 100 rather than handed a short page and
            // left to assume the vault is small.
            if !(LIST_LIMIT_MIN..=LIST_LIMIT_MAX).contains(&n) {
                return Err(format!(
                    "Error: --limit must be between {} and {}, got {}.",
                    LIST_LIMIT_MIN, LIST_LIMIT_MAX, n
                ));
            }
            limit = n;
            *i += 2;
            Ok(true)
        }
        _ => Ok(false),
    })?;

    Ok(SearchArgs {
        query,
        limit,
        scope,
        as_json,
    })
}

const DECISIONS_USAGE: &str = "\
Usage: rusty-remind-me decisions normalize [--project <PROJECT>] [--fold <FROM=TO>]...
           [--apply] [--json]
       rusty-remind-me decisions import <DECISIONS.md> --project <PROJECT>
           [--ref-prefix <P>] [--generate-refs <P>] [--rename-duplicates]
           [--apply] [--json]
  By default a dry run: print what normalising decision memories, or
  importing a repo decisions log, would change, writing nothing.
  normalize --apply carries out the plan, re-planned at that moment, in
  this order: renames the project of the \"respell\" rows, types the
  \"retype\" rows as decisions, writes metadata.decision_ref on the
  \"add ref\" rows, and prints what it wrote; nothing else is changed.
  --fold FROM=TO (repeatable) proposes renaming the project of every
  memory whose project is exactly FROM to TO; FROM and TO must be two
  spellings of one name (let_em_loose=let-em-loose).
  import --apply adds the plan's new entries as decisions of the project,
  re-planned at that moment, retires the decisions they supersede, and
  prints what it wrote; a stored decision is never overwritten.
  --ref-prefix P reads every ref as \"P <ref>\" (two logs of one project
  that both number from D1). --generate-refs P gives a table with a Date
  column and no ref column the refs P-<date>-<n>. --rename-duplicates
  imports a repeated ref as <ref>b, <ref>c, ... instead of as a conflict.
  A global ref (D1001 and up) is never proposed, prefixed or renamed: the
  import only fills a stored decision already holding it, and reports any
  other as \"global number not issued by the server\".
  Both run in the remind-me daemon, which must already be running; with
  no daemon they fail without reading or writing the store.";

/// A parsed `decisions` command.
#[derive(Debug, PartialEq, Eq)]
enum DecisionsArgs {
    Normalize {
        project: Option<String>,
        folds: Vec<remind_me_core::decisions_backfill::Fold>,
        apply: bool,
        json: bool,
    },
    Import {
        path: std::path::PathBuf,
        project: String,
        refs: remind_me_core::decisions_backfill::RefOptions,
        apply: bool,
        json: bool,
    },
}

fn parse_decisions_args(args: &[String]) -> Result<DecisionsArgs, String> {
    let usage = |why: &str| format!("Error: {why}\n{DECISIONS_USAGE}");
    let (verb, rest) = args
        .split_first()
        .ok_or_else(|| usage("decisions needs a verb."))?;
    let mut project: Option<String> = None;
    let mut json = false;
    let mut apply = false;
    let mut refs = remind_me_core::decisions_backfill::RefOptions::default();
    let mut folds: Vec<remind_me_core::decisions_backfill::Fold> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--json" => json = true,
            "--apply" => apply = true,
            "--rename-duplicates" => refs.rename_duplicates = true,
            "--project" => {
                project = Some(flag_value(rest, i, "--project", DECISIONS_USAGE)?);
                i += 1;
            }
            "--fold" => {
                let value = flag_value(rest, i, "--fold", DECISIONS_USAGE)?;
                folds.push(
                    remind_me_core::decisions_backfill::Fold::parse(&value)
                        .map_err(|e| usage(&format!("{e}.")))?,
                );
                i += 1;
            }
            "--ref-prefix" => {
                let value = flag_value(rest, i, "--ref-prefix", DECISIONS_USAGE)?;
                refs.prefix = Some(non_blank(value, "--ref-prefix").map_err(|e| usage(&e))?);
                i += 1;
            }
            "--generate-refs" => {
                let value = flag_value(rest, i, "--generate-refs", DECISIONS_USAGE)?;
                refs.generate = Some(non_blank(value, "--generate-refs").map_err(|e| usage(&e))?);
                i += 1;
            }
            flag if flag.starts_with("--") => {
                return Err(usage(&format!("unknown flag {flag:?}.")))
            }
            word => words.push(word.to_string()),
        }
        i += 1;
    }
    // An explicitly blank `--project` is refused, never read as "all
    // projects": with `--apply` that would widen a scoped write to the store.
    let project = match project.map(|p| p.trim().to_string()) {
        Some(p) if p.is_empty() => return Err(usage("--project must not be blank.")),
        other => other,
    };
    // The daemon validates the set again; refusing here names the flag.
    remind_me_core::decisions_backfill::Folds::new(folds.clone())
        .map_err(|e| usage(&format!("--fold: {e}.")))?;
    let reads_refs = refs != remind_me_core::decisions_backfill::RefOptions::default();
    match (verb.as_str(), words.as_slice()) {
        ("normalize", _) if reads_refs => Err(usage(
            "--ref-prefix, --generate-refs and --rename-duplicates are import flags.",
        )),
        ("import", _) if !folds.is_empty() => Err(usage("--fold is a normalize flag.")),
        ("normalize", []) => Ok(DecisionsArgs::Normalize {
            project,
            folds,
            apply,
            json,
        }),
        ("import", [path]) => Ok(DecisionsArgs::Import {
            path: path.into(),
            project: project.ok_or_else(|| usage("import needs --project."))?,
            refs,
            apply,
            json,
        }),
        ("import", _) => Err(usage("import takes exactly one file.")),
        ("normalize", _) => Err(usage("normalize takes no file.")),
        (other, _) => Err(usage(&format!("unknown verb {other:?}."))),
    }
}

/// `value` trimmed, refused when blank: a blank prefix would silently read
/// every ref as written.
fn non_blank(value: String, flag: &str) -> Result<String, String> {
    let value = value.trim().to_string();
    if value.is_empty() {
        return Err(format!("{flag} must not be blank."));
    }
    Ok(value)
}

/// Run a `decisions` command and print its report.
fn run_decisions(
    db_path: &std::path::Path,
    args: DecisionsArgs,
) -> Result<(), Box<dyn std::error::Error>> {
    use remind_me_core::decisions_backfill::{
        render_import, render_import_applied, render_normalize, render_normalize_applied,
        ImportApplied, ImportPlan, NormalizeApplied, NormalizePlan,
    };
    // Read the log before any store contact. The plan runs only in an
    // already-running daemon: starting one, or opening the store here, runs
    // open-time housekeeping that writes, and a dry run writes nothing.
    let log = match &args {
        DecisionsArgs::Import { path, .. } => Some(
            std::fs::read_to_string(path)
                .map_err(|e| format!("Error: cannot read {}: {e}", path.display()))?,
        ),
        DecisionsArgs::Normalize { .. } => None,
    };
    let mut store = daemon::existing_daemon(db_path)?;
    let (report, json) = match args {
        DecisionsArgs::Normalize {
            project,
            folds,
            apply: true,
            json,
        } => {
            let applied: NormalizeApplied =
                daemon_plan(&mut store, Op::DecisionsNormalizeApply { project, folds })?;
            (
                if json {
                    serde_json::to_string_pretty(&applied)?
                } else {
                    render_normalize_applied(&applied)
                },
                json,
            )
        }
        DecisionsArgs::Normalize {
            project,
            folds,
            apply: false,
            json,
        } => {
            let plan: NormalizePlan =
                daemon_plan(&mut store, Op::DecisionsNormalizePlan { project, folds })?;
            (
                if json {
                    serde_json::to_string_pretty(&plan)?
                } else {
                    render_normalize(&plan)
                },
                json,
            )
        }
        DecisionsArgs::Import {
            path,
            project,
            refs,
            apply: true,
            json,
        } => {
            let applied: ImportApplied = daemon_plan(
                &mut store,
                Op::DecisionsImportApply {
                    project,
                    source: path.display().to_string(),
                    text: log.unwrap_or_default(),
                    refs,
                },
            )?;
            (
                if json {
                    serde_json::to_string_pretty(&applied)?
                } else {
                    render_import_applied(&applied)
                },
                json,
            )
        }
        DecisionsArgs::Import {
            path,
            project,
            refs,
            apply: false,
            json,
        } => {
            let plan: ImportPlan = daemon_plan(
                &mut store,
                Op::DecisionsImportPlan {
                    project,
                    source: path.display().to_string(),
                    text: log.unwrap_or_default(),
                    refs,
                },
            )?;
            (
                if json {
                    serde_json::to_string_pretty(&plan)?
                } else {
                    render_import(&plan)
                },
                json,
            )
        }
    };
    if json {
        println!("{report}");
    } else {
        print!("{report}");
    }
    Ok(())
}

/// Run a decisions op in the daemon and read its reply.
const PROJECTS_USAGE: &str = "\
Usage: rusty-remind-me projects refresh
       rusty-remind-me projects reconcile [--json]
  refresh fetches Mill Board's project list (REMIND_ME_MILL_BOARD_URL,
  REMIND_ME_MILL_BOARD_TOKEN_FILE) into board_projects.json beside the store.
  reconcile fetches the list (or uses the one in force) and prints how every
  stored project name stands against it. It writes nothing, not even the
  list, so run it before turning the list on. It reads through the daemon.";

/// `projects refresh | reconcile` (card #1717, ADR-0043).
fn run_projects(args: &[String], db_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["refresh"] => {
            let board = remind_me_core::board_projects::HttpBoard::from_env()?
                .ok_or("REMIND_ME_MILL_BOARD_URL is not set")?;
            let dir = db_path.parent().ok_or("the store path has no folder")?;
            let path = dir.join(remind_me_core::board_projects::CACHE_FILE_NAME);
            let list = remind_me_core::board_projects::refresh_now(&board, &path)?;
            println!(
                "{} projects written to {}",
                list.projects.len(),
                path.display()
            );
            Ok(())
        }
        ["reconcile", rest @ ..] if rest.is_empty() || rest == ["--json"] => {
            // Fetched here and passed in, so the dry run turns nothing on.
            let board = match remind_me_core::board_projects::HttpBoard::from_env()? {
                Some(source) => Some(remind_me_core::board_projects::fetch_now(&source)?),
                None => None,
            };
            let op = Op::ProjectsReconcile { board };
            let reply: serde_json::Value = daemon_plan(&mut daemon::existing_daemon(db_path)?, op)?;
            if rest.is_empty() {
                print!("{}", reply["markdown"].as_str().unwrap_or_default());
            } else {
                println!("{}", serde_json::to_string_pretty(&reply["report"])?);
            }
            Ok(())
        }
        _ => {
            eprintln!("{PROJECTS_USAGE}");
            std::process::exit(1);
        }
    }
}

fn daemon_plan<T: serde::de::DeserializeOwned>(
    daemon: &mut remind_me_core::daemon::client::DaemonConnection,
    op: Op,
) -> Result<T, Box<dyn std::error::Error>> {
    Ok(daemon.call(&op)?.into_result()?)
}

const EXPORT_USAGE: &str = "\
Usage: rusty-remind-me export --template <TEMPLATE> --project <PROJECT>
                              [--only <F> | --except <F>]
                              [--include-superseded] [--out <PATH> [--check]]
       rusty-remind-me export --verify <PATH>
       rusty-remind-me export --template adr --project <PROJECT> --out <DIR> [--check]
       rusty-remind-me adr dry-run <DIR>
       rusty-remind-me adr import <DIR> --project <P> --repo <REPO> [--path docs/adr] [--apply]
  Renders one project's view; prints to stdout unless --out names a file.
  TEMPLATE is decisions (the markdown DECISIONS.md log), questions (the
  OPEN_QUESTIONS.md list: open, then answered, then abandoned) or
  decisions_jsonl (one JSON object per decision, non-live ones included
  with \"live\": false) or adr (one sealed file per ADR decision plus an
  index in the directory --out; --check also reports an extra NNNN-*.md;
  `adr dry-run DIR` parses the files in DIR and reports each one that does
  not render back as written, reading no store and writing nothing). --include-superseded applies to decisions only.
  --only F keeps, --except F drops, the rows F matches: F is tag:<T>
  (metadata.tag, brackets and case ignored; decisions only) or ref:<P>
  (a ref that starts with P and a space). --check writes nothing: it exits 0 when
  PATH already holds the rendered log, else prints \"stale: PATH\" and
  exits 1 (a missing file is stale). It reads through a daemon that is
  already running and fails closed without one. A markdown export ends with
  a seal line, the SHA-256 of every byte before it. --verify needs no store:
  it exits 0 when PATH's seal holds, else prints why and exits 1. CI can run
  the same check as `sed '$d' PATH | sha256sum`.";

/// `export --verify PATH`, when those are the arguments: the store-free seal
/// check (card #1712). `None` for every other `export` invocation.
fn parse_export_verify(args: &[String]) -> Option<Result<std::path::PathBuf, String>> {
    if args.first().map(String::as_str) != Some("--verify") {
        return None;
    }
    Some(match args {
        [_, path] => Ok(path.into()),
        _ => Err(format!(
            "Error: --verify takes exactly one PATH.\n{EXPORT_USAGE}"
        )),
    })
}

/// Check PATH's seal; prints why it fails. Ok(false) means it doesn't hold.
fn export_seal_holds(path: &std::path::Path) -> Result<bool, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Error: cannot read {}: {e}", path.display()))?;
    match remind_me_core::export_seal::verify(&text) {
        Ok(()) => Ok(true),
        Err(why) => {
            println!("{}: {why}", path.display());
            Ok(false)
        }
    }
}

/// Parsed `export` arguments.
#[derive(Debug, PartialEq, Eq)]
struct ExportArgs {
    template: remind_me_core::decisions_log::Template,
    project: String,
    include_superseded: bool,
    out: Option<std::path::PathBuf>,
    /// Compare `out` with the rendered log instead of writing it (D178).
    check: bool,
    /// `--only` or `--except` (D1155).
    filter: Option<remind_me_core::export_filter::ExportFilter>,
}

/// `export`'s flags. `--template` is required: one of
/// [`remind_me_core::decisions_log::Template`].
fn parse_export_args(args: &[String]) -> Result<ExportArgs, String> {
    let mut template: Option<String> = None;
    let mut project: Option<String> = None;
    let mut include_superseded = false;
    let mut out: Option<std::path::PathBuf> = None;
    let mut check = false;
    let mut filter: Option<remind_me_core::export_filter::ExportFilter> = None;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--include-superseded" => {
                include_superseded = true;
                i += 1;
                continue;
            }
            "--check" => {
                check = true;
                i += 1;
                continue;
            }
            "--template" => template = Some(flag_value(args, i, flag, EXPORT_USAGE)?),
            "--project" => project = Some(flag_value(args, i, flag, EXPORT_USAGE)?),
            "--out" => out = Some(flag_value(args, i, flag, EXPORT_USAGE)?.into()),
            "--only" | "--except" => {
                if filter.is_some() {
                    return Err(format!(
                        "Error: one --only or --except per export.\n{EXPORT_USAGE}"
                    ));
                }
                let value = flag_value(args, i, flag, EXPORT_USAGE)?;
                filter = Some(
                    remind_me_core::export_filter::ExportFilter::parse(flag, &value)
                        .map_err(|why| format!("Error: {why}.\n{EXPORT_USAGE}"))?,
                );
            }
            other => {
                return Err(format!(
                    "Error: unexpected argument {other:?}.\n{EXPORT_USAGE}"
                ))
            }
        }
        i += 2;
    }
    let template = match template.as_deref() {
        Some(name) => remind_me_core::decisions_log::Template::parse(name)
            .map_err(|why| format!("Error: {why}.\n{EXPORT_USAGE}"))?,
        None => return Err(format!("Error: --template is required.\n{EXPORT_USAGE}")),
    };
    if include_superseded && template != remind_me_core::decisions_log::Template::Decisions {
        return Err(format!(
            "Error: --include-superseded applies only to --template decisions.\n{EXPORT_USAGE}"
        ));
    }
    let project = project
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .ok_or_else(|| format!("Error: --project is required.\n{EXPORT_USAGE}"))?;
    if template == remind_me_core::decisions_log::Template::Adr
        && (out.is_none() || filter.is_some())
    {
        return Err(format!(
            "Error: --template adr needs --out DIR and takes no filter.\n{EXPORT_USAGE}"
        ));
    }
    if check && out.is_none() {
        return Err(format!("Error: --check needs --out.\n{EXPORT_USAGE}"));
    }
    if template == remind_me_core::decisions_log::Template::Questions
        && filter.as_ref().is_some_and(|f| f.is_tag())
    {
        return Err(format!(
            "Error: a tag: filter applies to decisions only; questions carry no tag.\n{EXPORT_USAGE}"
        ));
    }
    Ok(ExportArgs {
        template,
        project,
        include_superseded,
        out,
        check,
        filter,
    })
}

/// Whether `path` already holds `rendered` byte for byte. A missing file is
/// not current; any other read failure is an error, not "stale".
fn export_is_current(path: &std::path::Path, rendered: &str) -> Result<bool, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(bytes == rendered.as_bytes()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Error: cannot read {}: {e}", path.display())),
    }
}

const ADMIN_USAGE: &str = "\
Usage: rusty-remind-me admin <verb> [JSON-ARGS]
  verbs: backup, reindex, archive-prune, export-memories, revoke-clients, api-key
         (JSON-ARGS is the tool's argument object, e.g. '{\"client_id\":\"...\"}')
         an admin key (dashboard Admin buttons) is issued only here:
         api-key '{\"action\":\"issue\",\"name\":\"ops\",\"scope\":\"admin\"}'
       rusty-remind-me admin self-update [--force]";

/// The `admin` tool group, which MCP clients no longer see by default
/// (ADR-0030 step 2): run one verb with every tool visible, and print its
/// answer. `self-update` is not a tool at all and exists only here.
fn run_admin(db_path: &std::path::Path, rest: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use remind_me_core::tool_profiles::{ADMIN, TOOL_PROFILE_ENV};
    use remind_me_mcp::Handler;

    let usage =
        |why: &str| -> Box<dyn std::error::Error> { format!("{why}\n{ADMIN_USAGE}").into() };
    let verb = rest
        .first()
        .ok_or_else(|| usage("Error: admin needs a verb."))?;
    if verb == "self-update" {
        let result = updater::perform_update(rest.get(1).is_some_and(|f| f == "--force"));
        println!("{}", serde_json::to_string_pretty(&result)?);
        if !result.success {
            std::process::exit(1);
        }
        return Ok(());
    }
    let tool = format!("remind_me_{}", verb.replace('-', "_"));
    if !ADMIN.contains(&tool.as_str()) {
        return Err(usage(&format!("Error: unknown admin verb {verb:?}.")));
    }
    let arguments: Value = match rest.get(1) {
        Some(raw) => {
            serde_json::from_str(raw).map_err(|e| usage(&format!("Error: bad JSON-ARGS: {e}")))?
        }
        None => json!({}),
    };
    if let Some(name) = admin_key_request(verb, &arguments) {
        return issue_admin_key(name);
    }
    // Before the daemon is reached: a daemon connection carries this process's
    // value of the variable, and the admin group is hidden by default.
    // `admin` is the person, not a client: an inherited `REMIND_ME_CLIENT`
    // would put a registered client's narrower profile ahead of `full`.
    // Safe here, unlike in a test: this is the only thread, before the store
    // is opened, so no C code (SQLite's init) can be reading the environment.
    #[allow(clippy::disallowed_methods)]
    {
        env::set_var(TOOL_PROFILE_ENV, "full");
        env::remove_var("REMIND_ME_CLIENT");
    }
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    })
    .to_string();
    let reply = match daemon::mcp_proxy(db_path) {
        Ok(proxy) => proxy.handle_line(&request),
        Err(fallback) => McpServer::new(fallback.open(db_path)?).handle_line(&request),
    };
    let result = reply.ok_or("no reply from the server")?["result"].clone();
    for part in result["content"].as_array().into_iter().flatten() {
        if let Some(text) = part["text"].as_str() {
            println!("{text}");
        }
    }
    if result["isError"].as_bool().unwrap_or(false) {
        std::process::exit(1);
    }
    Ok(())
}

/// The name in an `api-key` issue for `scope: "admin"`, which the CLI
/// handles itself: an admin key is minted on the host only, never through
/// MCP or the HTTP admin route (card #1696).
fn admin_key_request<'a>(verb: &str, args: &'a Value) -> Option<&'a str> {
    let issue = verb == "api-key"
        && args["action"].as_str() == Some("issue")
        && args["scope"].as_str() == Some(remind_me_core::api_keys::SCOPE_ADMIN);
    issue.then(|| args["name"].as_str().unwrap_or_default())
}

fn issue_admin_key(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    use remind_me_core::api_keys;
    let key = api_keys::create_key(name, api_keys::SCOPE_ADMIN)?;
    println!(
        "Issued API key '{}' (scope=admin).\n\n{}\n\nThis is the only time this key is shown: only its hash is stored. Copy it now; if lost, revoke it and issue another.",
        name.trim(),
        key
    );
    Ok(())
}

/// The `--version` output: binary name, crate version and the commit built.
fn version_line() -> String {
    format!(
        "{} {} ({})",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION"),
        remind_me_core::updater::BUILD_COMMIT
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // First, before argv or the database. The slow-call watchdog dumps thread
    // stacks by re-executing this binary as a tracer child, and everything
    // done ahead of this line would be done again in every such child --
    // including opening the database. A no-op unless the `stack-dumps`
    // feature is on, and it never returns when this process *is* the child.
    remind_me_core::watchdog::install_stack_dump_hook();

    let args: Vec<String> = env::args().collect();
    // Ahead of the database: asking for the version must not create or open
    // a store. Deploys had to read it from `server_status` before this.
    if matches!(args.get(1).map(String::as_str), Some("--version" | "-V")) {
        println!("{}", version_line());
        return Ok(());
    }
    // Also ahead of the database: `export --verify` is the store-free seal
    // check CI runs (card #1712), so it must not need, create or open a store.
    if args.get(1).map(String::as_str) == Some("export") {
        if let Some(path) = parse_export_verify(&args[2..]) {
            let holds = path
                .and_then(|p| export_seal_holds(&p))
                .unwrap_or_else(|message| {
                    eprintln!("{message}");
                    std::process::exit(1);
                });
            if !holds {
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    // Store-free too: `adr dry-run DIR` (card #1881) reads files only.
    if let [_, adr, verb, dir] = args.as_slice() {
        if adr == "adr" && verb == "dry-run" {
            let problems = adr_cmd::dry_run(dir.as_ref()).unwrap_or_else(|message| {
                eprintln!("{message}");
                std::process::exit(1);
            });
            std::process::exit(i32::from(problems));
        }
    }
    // Resolution lives in the core crate so `configure` below writes the same
    // path this opens. They disagreed before: this defaulted to `remind_me.db`
    // in the *current directory*, so the same command from two directories was
    // two databases, while `configure` wrote `~/.remind_me/remind_me.db` -- and
    // the reference used `~/.remind-me/memory.db`, a third answer (#218).
    let db_path = remind_me_core::db::resolve_db_path();
    if let Some(parent) = db_path.parent() {
        // The default now lives under a home-directory folder that need not
        // exist yet. Without this, a first run fails to open rather than
        // creating the store, which the old cwd-relative default never hit.
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    if args.len() < 2 || args[1] == "server" || args[1] == "mcp" {
        // With the daemon on, this process only relays: the daemon owns the
        // store and runs the background loops below for every client.
        let fallback = match daemon::mcp_proxy(&db_path) {
            Ok(proxy) => {
                updater::start_background_check();
                remind_me_mcp::run_stdio(&proxy)?;
                return Ok(());
            }
            Err(fallback) => fallback,
        };
        let db = fallback.open(&db_path)?;
        // Non-blocking, and deliberately not inside McpServer::new: that
        // constructor is also what the test suite uses to build a server
        // per-test, and a background `git fetch` on every one of those
        // would be slow, network-dependent, and racy across parallel tests.
        updater::start_background_check();
        // Unconditional, unlike the folder watcher: reminders have no enable
        // switch, only a poll interval. Without this the scheduler would be
        // code nothing ever runs, and a reminder would only ever fire if
        // someone happened to call a tool.
        let scheduler = remind_me_core::scheduler::start_scheduler_for(&db.store());
        // Conditional, unlike the scheduler: the watcher has an explicit
        // enable switch, so this is `None` unless REMIND_ME_WATCH_DIRS names a
        // usable directory. Until #203 this call did not exist at all, and
        // `scan_once` ran only when a test invoked it — the status surface
        // reported a configured watcher that was never going to scan anything.
        let watcher = remind_me_core::watcher::start_watcher_for(&db.store());
        // Conditional like the watcher: `None` unless
        // REMIND_ME_PROMOTION_INTERVAL is set. The refinement ladder's
        // candidate queries are pull-only without this, so a backlog can grow
        // indefinitely with nothing ever mentioning it (#208).
        let nudge = remind_me_core::promotion::start_nudge_for(&db.store());
        // `None` unless the store synced once: its outbox still fills and
        // nothing else drains it (ADR-0032).
        let pruner = remind_me_core::sync::retention::start_pruner_for(&db.store());
        // `None` unless REMIND_ME_MILL_BOARD_URL is set (ADR-0043).
        let board = remind_me_core::board_projects::start_refresher_for(&db.store());
        // One read-only pass over the dialog store, if there is one (D132);
        // detached, since it never writes and must not hold up the server.
        let _dialog_check = remind_me_core::dialog_reconcile::start_for(&db.store());
        let _dialog_index = remind_me_core::dialog_index::start_for(&db.store());
        let server = McpServer::new(db);
        let result = server.run_stdio_loop();
        // All joined before the database goes out of scope, so an in-flight
        // poll, scan or backlog count cannot still be running while the handle
        // is torn down underneath it.
        if let Some(scheduler) = scheduler {
            scheduler.stop();
        }
        if let Some(watcher) = watcher {
            watcher.stop();
        }
        if let Some(nudge) = nudge {
            nudge.stop();
        }
        if let Some(pruner) = pruner {
            pruner.stop();
        }
        if let Some(board) = board {
            board.stop();
        }
        result?;
    } else {
        match args[1].as_str() {
            "impact-export" => {
                if args.len() > 3 {
                    return Err("usage: rusty-remind-me impact-export [QUERY]".into());
                }
                let snapshot: serde_json::Value =
                    Store::open(&db_path)?.call(Op::ImpactExport {
                        query: args.get(2).cloned(),
                    })?;
                println!("{}", serde_json::to_string_pretty(&snapshot)?);
            }
            "decisions" => {
                let parsed = match parse_decisions_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                run_decisions(&db_path, parsed)?;
            }
            "adr" if args.get(2).map(String::as_str) == Some("import") => {
                let parsed = adr_cmd::parse_import(&args[3..]).unwrap_or_else(|message| {
                    eprintln!("{message}");
                    std::process::exit(1);
                });
                if adr_cmd::import(&db_path, parsed)? {
                    std::process::exit(1);
                }
            }
            "export" => {
                let parsed = match parse_export_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                let adr_dir = (parsed.template == remind_me_core::decisions_log::Template::Adr)
                    .then(|| parsed.out.clone())
                    .flatten();
                let op = Op::DecisionsLog {
                    project: parsed.project,
                    include_superseded: parsed.include_superseded,
                    template: parsed.template,
                    filter: parsed.filter,
                };
                // `--check` promises to write nothing, and opening the store
                // runs housekeeping that writes: it reads through a daemon
                // that is already running, or fails closed (as `decisions`).
                let log: String = if parsed.check {
                    daemon_plan(&mut daemon::existing_daemon(&db_path)?, op)?
                } else {
                    Store::open(&db_path)?.call(op)?
                };
                match parsed.out {
                    Some(dir) if adr_dir.is_some() => {
                        if adr_cmd::run(&dir, &log, parsed.check)? {
                            std::process::exit(1);
                        }
                    }
                    Some(path) if parsed.check => {
                        if !export_is_current(&path, &log)? {
                            println!("stale: {}", path.display());
                            std::process::exit(1);
                        }
                    }
                    Some(path) => std::fs::write(&path, log)
                        .map_err(|e| format!("Error: cannot write {}: {e}", path.display()))?,
                    None => print!("{log}"),
                }
            }
            "copy-store" => {
                eprintln!(
                    "copy-store is retired with the engine store (card #1756 phase H, D1226)"
                );
                std::process::exit(1);
            }
            "store" => match store_cmd::parse(&args[2..]) {
                Ok(verb) => {
                    if store_cmd::run(&verb, &db_path)? {
                        std::process::exit(1);
                    }
                }
                Err(message) => {
                    eprintln!("{message}");
                    std::process::exit(1);
                }
            },
            "links" => match store_cmd::parse_links(&args[2..]) {
                Ok(()) => {
                    if store_cmd::links_dry_run(&db_path)? {
                        std::process::exit(1);
                    }
                }
                Err(message) => {
                    eprintln!("{message}");
                    std::process::exit(1);
                }
            },
            "daemon" => daemon::command(&args[2..], &db_path)?,
            "projects" => run_projects(&args[2..], &db_path)?,
            // The hook-facing session commands (`session.rs`).
            "session"
            | "capture-transcript"
            | "import-sessions"
            | "import-claude-export"
            | "context"
            | "brief" => session::command(&args[1], &args[2..], &db_path)?,
            "configure" | "setup" => {
                let configure_args = match parse_configure_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                configure_mcp_clients(&configure_args)?;
            }
            "api" => {
                let port_arg = args.get(2).cloned().unwrap_or_else(|| "8080".to_string());
                let port: u16 = port_arg.parse().map_err(|_| {
                    format!("invalid port {:?}; expected a number 0-65535", port_arg)
                })?;
                // Optional third argv, matching the reference's `--ui-host`
                // (default 127.0.0.1) -- the reference's `--serve-ui` binds
                // loopback unless told otherwise, and a deployment reaching
                // this server from another host (a Tailscale IP, a LAN
                // interface) needs the same escape hatch. `port` stayed
                // argv-only for the same reason `main`'s own comment above
                // draws the line between "api" (argv) and "server"/"remote"
                // (env) -- adding host as a second positional keeps that
                // convention rather than introducing a new env var for one
                // flag.
                let host = args
                    .get(3)
                    .cloned()
                    .unwrap_or_else(|| "127.0.0.1".to_string());
                let addr = format!("{}:{}", host, port);

                // #90: refuse a double start for the same DB, matching the
                // reference's `--serve-ui` guard in `__main__.py`. An
                // in-memory database has nowhere to put a PID file -- that
                // is not an error, it just means this protection is
                // unavailable, same as an in-memory DB having no backup
                // directory (`status::server_status`).
                let pid_path = Some(remind_me_core::pid::pid_file_path_for(&db_path));
                if let Some(path) = &pid_path {
                    let status = remind_me_core::pid::dashboard_status(path);
                    if status.running {
                        eprintln!(
                            "Dashboard is already running at {} (PID {}). Stop it first or use \
                             a different port with `rusty-remind-me api <port>`.",
                            status.url.as_deref().unwrap_or("unknown"),
                            status
                                .pid
                                .map(|p| p.to_string())
                                .unwrap_or_else(|| "unknown".to_string()),
                        );
                        std::process::exit(1);
                    }
                    remind_me_core::pid::write_pid_file(path, &host, port)?;
                }

                // With the daemon on, each connection is relayed to it, and
                // the daemon runs the scheduler below.
                let relayed = daemon::serve_api_via_daemon(&db_path, &addr);
                let fallback = match relayed {
                    Ok(Some(fallback)) => fallback,
                    done => {
                        if let Some(path) = &pid_path {
                            remind_me_core::pid::remove_pid_file(path);
                        }
                        done?;
                        return Ok(());
                    }
                };

                let db = fallback.open(&db_path)?;
                let scheduler = remind_me_core::scheduler::start_scheduler_for(&db.store());
                let pruner = remind_me_core::sync::retention::start_pruner_for(&db.store());
                let api_server = ApiServer::new(db);
                let result = api_server.run(&addr);
                if let Some(scheduler) = scheduler {
                    scheduler.stop();
                }
                if let Some(pruner) = pruner {
                    pruner.stop();
                }
                if let Some(path) = &pid_path {
                    remind_me_core::pid::remove_pid_file(path);
                }
                result?;
            }
            "remote" => {
                // The only place this crate ever touches the async side of
                // the workspace: remind_me_remote::run_blocking owns
                // spinning up its own tokio runtime and blocks this thread
                // on it, so this crate stays synchronous like every other
                // subcommand here -- no `async fn`, no tokio dependency of
                // its own. Bind host/port and the connector token are
                // resolved from the environment inside run_blocking
                // (REMIND_ME_REMOTE_HOST/_PORT/_TOKEN), matching how "api"
                // above takes its port from argv while "server" takes its
                // config from the environment.
                let fallback = match daemon::mcp_proxy(&db_path) {
                    Ok(proxy) => {
                        remind_me_remote::run_blocking(std::sync::Arc::new(proxy))?;
                        return Ok(());
                    }
                    Err(fallback) => fallback,
                };
                let db = fallback.open(&db_path)?;
                // Stopped when dropped, at the end of this arm.
                let _pruner = remind_me_core::sync::retention::start_pruner_for(&db.store());
                let server = McpServer::new(db);
                remind_me_remote::run_blocking(std::sync::Arc::new(server))?;
            }
            "search" => {
                let search_args = match parse_search_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                let search_input = MemorySearchInput {
                    strategy: Default::default(),
                    include_sensitive: false,
                    include_quarantined: false,
                    query: search_args.query,
                    category: None,
                    tags: None,
                    limit: search_args.limit,
                    token_budget: 800,
                    response_format: if search_args.as_json {
                        ResponseFormat::Json
                    } else {
                        ResponseFormat::Markdown
                    },
                    include_dormant: false,
                    min_vitality: 0.0,
                    detail: Default::default(),
                    verbose: false,
                    expand_entities: false,
                    include_neighbors: false,
                    expand_co_retrieval: false,
                    // Only `search_with_expansions` assembles a bootstrap, and
                    // this path calls `search_memories`. Set true here it
                    // would be silently ignored, so it stays false until the
                    // CLI grows a flag and the call to match.
                    bootstrap: false,
                    scope: search_args.scope,
                    include_expired: true,
                    min_confidence: 0.0,
                    include_raw: false,
                    filters: Default::default(),
                    window: Default::default(),
                    as_of: None,
                    valid_at: None,
                };
                let response_format = search_input.response_format;
                let results: Vec<MemorySearchResult> = Store::open(&db_path)?.call(Op::Search {
                    input: search_input,
                })?;
                match response_format {
                    // JSON keeps the whole result -- scores, per-signal
                    // components, the lot -- because that is what a script
                    // piping this wants.
                    ResponseFormat::Json => {
                        println!("{}", serde_json::to_string_pretty(&results)?)
                    }
                    // The reference renders search hits through the same
                    // `_fmt_memories` it uses for `list`, which drops the
                    // scores. Matching that rather than inventing a richer
                    // layout: this text is what a person reads, and `list` and
                    // `search` looking different in the same binary would be a
                    // divergence invented here.
                    ResponseFormat::Markdown => {
                        let memories: Vec<_> = results.into_iter().map(|r| r.memory).collect();
                        println!("{}", reminders::render_memories_markdown(&memories))
                    }
                }
            }
            "add" => {
                // A person typing `add`, not a model: see `context`'s rule.
                remind_me_core::context::set_default_writer(remind_me_core::context::Writer::Human);
                let add_args = match parse_add_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                let add_input = MemoryAddInput {
                    attachments: add_args
                        .attach
                        .into_iter()
                        .map(|path| AttachmentInput {
                            path: Some(path),
                            ..Default::default()
                        })
                        .collect(),
                    sensitive: false,
                    content: add_args.content,
                    category: add_args.category,
                    tags: add_args.tags,
                    source: "cli".to_string(),
                    metadata: serde_json::json!({}),
                    subject: None,
                    predicate: None,
                    object: None,
                    entities: vec![],
                    ..Default::default()
                };
                let mem: Memory = Store::open(&db_path)?.call(Op::Add { input: add_input })?;
                println!("Added memory: {}", mem.id);
            }
            "list" => {
                // Browse by filter, no ranking -- the counterpart to `search`,
                // and the reason both exist: `search` answers "what do I know
                // about X", `list` answers "show me the X slice".
                let list_args = match parse_list_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                let list_input = MemoryListInput {
                    category: list_args.category,
                    scope: list_args.scope,
                    limit: list_args.limit,
                    response_format: if list_args.as_json {
                        ResponseFormat::Json
                    } else {
                        ResponseFormat::Markdown
                    },
                    ..Default::default()
                };
                let response_format = list_input.response_format;
                let page: MemoryListResult =
                    Store::open(&db_path)?.call(Op::List { input: list_input })?;
                match response_format {
                    // The reference's `_fmt_memories` JSON branch carries
                    // `count`/`memories`/`total`; `MemoryListResult` also
                    // carries the pagination cursor, so it is serialized whole
                    // rather than reshaped into a strictly smaller payload.
                    ResponseFormat::Json => {
                        println!("{}", serde_json::to_string_pretty(&page)?)
                    }
                    ResponseFormat::Markdown => {
                        println!(
                            "{}",
                            reminders::render_memory_page_markdown(&page.memories, page.total)
                        )
                    }
                }
            }
            "get" => {
                if args.len() < 3 {
                    eprintln!("Usage: rusty-remind-me get <id>");
                    std::process::exit(1);
                }
                let id = &args[2];
                let found: Option<Memory> =
                    Store::open(&db_path)?.call(Op::Get { id: id.clone() })?;
                if let Some(mem) = found {
                    println!("{}", serde_json::to_string_pretty(&mem)?);
                } else {
                    eprintln!("Memory not found: {}", id);
                }
            }
            "entity" => {
                if args.len() < 3 {
                    eprintln!("Usage: rusty-remind-me entity <name> [kind]");
                    std::process::exit(1);
                }
                let name = args[2].clone();
                let kind = args.get(3).cloned();
                let ent: Entity = Store::open(&db_path)?.call(Op::UpsertEntity {
                    input: EntityInput {
                        name,
                        kind,
                        aliases: vec![],
                    },
                })?;
                println!("{}", serde_json::to_string_pretty(&ent)?);
            }
            "entity-duplicates" => {
                let json = match args.get(2..).unwrap_or_default() {
                    [] => false,
                    [flag] if flag == "--json" => true,
                    _ => {
                        eprintln!("Usage: rusty-remind-me entity-duplicates [--json]");
                        std::process::exit(1);
                    }
                };
                let found: Vec<DuplicateCandidate> =
                    Store::open(&db_path)?.call(Op::EntityDuplicates)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&found)?);
                } else {
                    print!("{}", entity_duplicates::render_text(&found));
                }
            }
            "wiki-write" => {
                if args.len() < 5 {
                    eprintln!("Usage: rusty-remind-me wiki-write <slug> <title> <content>");
                    std::process::exit(1);
                }
                let slug = &args[2];
                let title = &args[3];
                let content = &args[4];
                let page: WikiPage = Store::open(&db_path)?.call(Op::WikiWrite {
                    slug: slug.clone(),
                    title: title.clone(),
                    content: content.clone(),
                })?;
                println!("Saved wiki page: {}", page.slug);
            }
            "wiki-read" => {
                if args.len() < 3 {
                    eprintln!("Usage: rusty-remind-me wiki-read <slug>");
                    std::process::exit(1);
                }
                let slug = &args[2];
                let found: Option<WikiPage> =
                    Store::open(&db_path)?.call(Op::WikiRead { slug: slug.clone() })?;
                if let Some(page) = found {
                    println!("{}", serde_json::to_string_pretty(&page)?);
                } else {
                    eprintln!("Wiki page not found: {}", slug);
                }
            }
            "wiki-import" => {
                if args.len() < 3 {
                    eprintln!("Usage: rusty-remind-me wiki-import <dir>");
                    eprintln!("Imports every .md file in <dir> into the wiki. Pairs with");
                    eprintln!("`dbs export-wiki --out-dir <dir>` from daily-backup-system.");
                    std::process::exit(1);
                }
                // Absolute, because the daemon does not share this
                // process's working directory.
                let dir = std::path::absolute(PathBuf::from(&args[2]))?;
                let report: WikiImportReport =
                    Store::open(&db_path)?.call(Op::WikiImport { dir })?;
                for page in &report.imported {
                    println!("{}  <- {}", page.slug, page.path);
                }
                for (path, reason) in &report.skipped {
                    eprintln!("skipped {}: {}", path, reason);
                }
                println!(
                    "Imported {} page(s), skipped {}.",
                    report.imported.len(),
                    report.skipped.len()
                );
            }
            "routing" => {
                let parsed = parse_routing_args(&args[2..]).and_then(|parsed| {
                    read_eval_queries(&parsed.queries).map(|queries| (parsed, queries))
                });
                let (parsed, queries) = match parsed {
                    Ok(ok) => ok,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                let request = remind_me_core::routing::EvalRequest {
                    queries,
                    run: parsed.run.clone(),
                    beams: parsed.beams.clone(),
                    log: parsed.log.is_some(),
                };
                let mut value: Value = Store::open(&db_path)?.call(Op::RoutingEval { request })?;
                let descents = value
                    .as_object_mut()
                    .and_then(|o| o.remove("descents"))
                    .and_then(|d| d.as_array().cloned())
                    .unwrap_or_default();
                if let Some(path) = &parsed.log {
                    if let Err(message) = write_descents(path, &descents) {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                    eprintln!("Wrote {} descent(s) to {}.", descents.len(), path.display());
                }
                println!("{}", serde_json::to_string_pretty(&value)?);
            }
            "research" => {
                let op = match parse_research_args(&args[2..]) {
                    Ok(op) => op,
                    Err(message) => {
                        eprintln!("{message}");
                        std::process::exit(1);
                    }
                };
                let value: serde_json::Value = Store::open(&db_path)?.call(op)?;
                println!("{}", serde_json::to_string_pretty(&value)?);
                if value["failed"].as_array().is_some_and(|f| !f.is_empty()) {
                    std::process::exit(1);
                }
            }
            "artifacts" => {
                let (dir, dry_run) = match parse_artifacts_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{message}");
                        std::process::exit(1);
                    }
                };
                let report = remind_me_core::clip_import::run(&db_path, &dir, dry_run)?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                if !report.rejected.is_empty() {
                    std::process::exit(1);
                }
            }
            "topics" => {
                let op = match parse_topics_args(&args[2..]) {
                    Ok(op) => op,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                let value: serde_json::Value = Store::open(&db_path)?.call(op)?;
                println!("{}", serde_json::to_string_pretty(&value)?);
                if value.get("stopped").is_some_and(|s| !s.is_null()) {
                    std::process::exit(1);
                }
            }
            "wiki-compile" => {
                let op = match parse_wiki_compile_args(&args[2..]) {
                    Ok(op) => op,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                if matches!(op, Op::WikiCompileSince { .. }) {
                    let queue: serde_json::Value = Store::open(&db_path)?.call(op)?;
                    println!("{}", serde_json::to_string_pretty(&queue)?);
                    return Ok(());
                }
                let report: AutoReport = Store::open(&db_path)?.call(op)?;
                for title in &report.pages_written {
                    println!("wrote [[{title}]]");
                }
                println!(
                    "Compiled {} batch(es), {} source(s); {} pending.",
                    report.batches, report.sources_integrated, report.pending
                );
                if let Some(why) = report.stopped {
                    eprintln!("Stopped: {why}. Its sources stay pending.");
                    std::process::exit(1);
                }
            }
            "mute" | "unmute" => {
                let parsed = match parse_mute_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                let op = if args[1] == "mute" {
                    Op::Mute {
                        target: parsed.target,
                        value: parsed.value.clone(),
                        project: parsed.project,
                    }
                } else {
                    Op::Unmute {
                        target: parsed.target,
                        value: parsed.value.clone(),
                        project: parsed.project,
                    }
                };
                let changed: serde_json::Value = Store::open(&db_path)?.call(op)?;
                if changed.is_null() {
                    eprintln!("Nothing mutes {}", parsed.value);
                    std::process::exit(1);
                }
                println!("{}", serde_json::to_string_pretty(&changed)?);
            }
            "quarantine" => {
                let (Some("release"), Some(id), None) =
                    (args.get(2).map(String::as_str), args.get(3), args.get(4))
                else {
                    eprintln!("Usage: rusty-remind-me quarantine release <id>");
                    std::process::exit(1);
                };
                let released: Option<Memory> =
                    Store::open(&db_path)?.call(Op::QuarantineRelease { id: id.clone() })?;
                match released {
                    Some(memory) => println!("{}", serde_json::to_string_pretty(&memory)?),
                    None => {
                        eprintln!("Memory not found: {id}");
                        std::process::exit(1);
                    }
                }
            }
            "candidates" => {
                let rest: Vec<&str> = args[2..].iter().map(String::as_str).collect();
                let op = match rest.as_slice() {
                    ["list"] => Op::CandidatesList,
                    ["keep", id, source @ ..] if !source.is_empty() => Op::CandidateKeep {
                        id: (*id).to_string(),
                        source: source.join(" "),
                    },
                    ["drop", id, reason @ ..] => Op::CandidateDrop {
                        id: (*id).to_string(),
                        reason: (!reason.is_empty()).then(|| reason.join(" ")),
                    },
                    _ => {
                        eprintln!(
                            "Usage: rusty-remind-me candidates list\n       rusty-remind-me candidates keep <id> <where you decided it>\n       rusty-remind-me candidates drop <id> [reason]"
                        );
                        std::process::exit(1);
                    }
                };
                let out: serde_json::Value = Store::open(&db_path)?.call(op)?;
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
            "mutes" => {
                let mutes: serde_json::Value = Store::open(&db_path)?.call(Op::Mutes)?;
                println!("{}", serde_json::to_string_pretty(&mutes)?);
            }
            "resolve" => {
                let resolve = match parse_resolve_args(&args[2..]) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        eprintln!("{}", message);
                        std::process::exit(1);
                    }
                };
                let memory_id = resolve.memory_id.clone();
                let note = resolve.note;
                let op = match resolve.resolution {
                    Resolution::Outcome(outcome) => Op::Resolve {
                        memory_id,
                        outcome,
                        note,
                    },
                    Resolution::Review(outcome) => Op::Review {
                        memory_id,
                        outcome,
                        note,
                    },
                };
                let found: Option<Memory> = Store::open(&db_path)?.call(op)?;
                match found {
                    Some(mem) => println!("{}", serde_json::to_string_pretty(&mem)?),
                    None => {
                        eprintln!("Memory not found: {}", resolve.memory_id);
                        std::process::exit(1);
                    }
                }
            }
            "admin" => {
                if let Err(e) = run_admin(&db_path, args.get(2..).unwrap_or_default()) {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
            "stats" => {
                let stats: Stats = Store::open(&db_path)?.call(Op::Stats)?;
                println!("{}", serde_json::to_string_pretty(&stats)?);
            }
            "dialogs" => {
                let verb = match parse_dialogs_args(&args[2..]) {
                    Ok(verb) => verb,
                    Err(message) => {
                        eprintln!("{message}");
                        std::process::exit(1);
                    }
                };
                if let Some(failed) = run_dialog_package(&db_path, &verb)? {
                    if failed {
                        std::process::exit(1);
                    }
                    return Ok(());
                }
                // Read only: only an already-running daemon. Starting one, or
                // opening the store here, runs open-time housekeeping that
                // writes.
                let mut store = daemon::existing_daemon(&db_path)?;
                let findings = match verb {
                    DialogsVerb::PackageVerify { .. } | DialogsVerb::PackageRestore { .. } => {
                        unreachable!("handled by run_dialog_package")
                    }
                    DialogsVerb::Check { full } => {
                        let report: Option<DialogReport> =
                            daemon_plan(&mut store, Op::DialogsCheck { full })?;
                        let Some(report) = report else {
                            println!("no dialog store beside {}", db_path.display());
                            return Ok(());
                        };
                        println!("{}", serde_json::to_string_pretty(&report)?);
                        report.findings()
                    }
                    DialogsVerb::Reindex { full } => {
                        let report: Option<remind_me_core::dialog_index::Reindexed> =
                            daemon_plan(&mut store, Op::DialogsReindex { full })?;
                        let Some(report) = report else {
                            println!("no dialog store beside {}", db_path.display());
                            return Ok(());
                        };
                        println!("{}", serde_json::to_string_pretty(&report)?);
                        report.unreadable.len()
                    }
                    DialogsVerb::Status => {
                        let status: Option<DialogStatus> =
                            daemon_plan(&mut store, Op::DialogsStatus)?;
                        match status {
                            Some(status) => {
                                println!("{}", serde_json::to_string_pretty(&status)?);
                            }
                            None => println!("no dialog store beside {}", db_path.display()),
                        }
                        0
                    }
                    DialogsVerb::Backfill { export_dir } => {
                        // The daemon may run elsewhere: give it an absolute path.
                        let export_dir = export_dir.map(std::path::absolute).transpose()?;
                        let report: BackfillReport =
                            daemon_plan(&mut store, Op::DialogsBackfill { export_dir })?;
                        println!("{}", serde_json::to_string_pretty(&report)?);
                        report.findings()
                    }
                    DialogsVerb::BackfillApply {
                        append_digest,
                        export_dir,
                    } => {
                        let export_dir = export_dir.map(std::path::absolute).transpose()?;
                        let op = Op::DialogsBackfillApply {
                            append_digest,
                            export_dir,
                        };
                        let applied: BackfillApplied = daemon_plan(&mut store, op)?;
                        println!("{}", serde_json::to_string_pretty(&applied)?);
                        0
                    }
                    DialogsVerb::Strip => {
                        let report: StripReport = daemon_plan(&mut store, Op::DialogsStrip)?;
                        println!("{}", serde_json::to_string_pretty(&report)?);
                        report.findings()
                    }
                    DialogsVerb::StripApply { strip_digest } => {
                        let op = Op::DialogsStripApply { strip_digest };
                        let applied: StripApplied = daemon_plan(&mut store, op)?;
                        println!("{}", serde_json::to_string_pretty(&applied)?);
                        0
                    }
                    DialogsVerb::RestoreBodies { apply } => {
                        let op = Op::DialogsRestoreBodies { apply };
                        let done: BodiesRestored = daemon_plan(&mut store, op)?;
                        println!("{}", serde_json::to_string_pretty(&done)?);
                        done.findings()
                    }
                    DialogsVerb::Parity { queries, limit } => {
                        let queries = read_queries(&queries)?;
                        let report: ParityReport =
                            daemon_plan(&mut store, Op::DialogsParity { queries, limit })?;
                        println!("{}", serde_json::to_string_pretty(&report)?);
                        report.findings()
                    }
                    DialogsVerb::RebuildCheck { scratch, keep } => {
                        // The daemon may run elsewhere: give it an absolute path.
                        let scratch = scratch.map(std::path::absolute).transpose()?;
                        let report: RebuildReport =
                            daemon_plan(&mut store, Op::DialogsRebuildCheck { scratch, keep })?;
                        println!("{}", serde_json::to_string_pretty(&report)?);
                        report.findings()
                    }
                };
                if findings > 0 {
                    std::process::exit(1);
                }
            }
            cmd => {
                eprintln!("Unknown subcommand: {}. Available: configure, daemon, api, remote, admin, server, search, add, list, get, entity, entity-duplicates, wiki-write, wiki-read, wiki-import, wiki-compile, topics, artifacts, research, routing, stats, dialogs, resolve, session, capture-transcript, import-sessions, import-claude-export, context, brief, impact-export, export, decisions, store", cmd);
                std::process::exit(1);
            }
        }
    }

    Ok(())
}

const RESEARCH_USAGE: &str = "usage: rusty-remind-me research distill [--limit 1-20] [--dry-run]";

/// `research distill [--limit N] [--dry-run]`; the limit defaults to
/// [`remind_me_core::research_distill::DEFAULT_LIMIT`].
fn parse_research_args(args: &[String]) -> Result<Op, String> {
    let Some(("distill", rest)) = args.split_first().map(|(v, r)| (v.as_str(), r)) else {
        return Err(RESEARCH_USAGE.into());
    };
    let mut limit = remind_me_core::research_distill::DEFAULT_LIMIT;
    let mut dry_run = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--dry-run" => dry_run = true,
            "--limit" => {
                limit = match rest.get(i + 1).map(|v| v.parse::<usize>()) {
                    Some(Ok(n))
                        if (1..=remind_me_core::research_distill::MAX_LIMIT).contains(&n) =>
                    {
                        n
                    }
                    _ => return Err(format!("--limit must be 1 to 20.\n{RESEARCH_USAGE}")),
                };
                i += 1;
            }
            _ => return Err(RESEARCH_USAGE.into()),
        }
        i += 1;
    }
    Ok(Op::ResearchDistill { limit, dry_run })
}

const ARTIFACTS_USAGE: &str = "usage: rusty-remind-me artifacts ingest DIR [--dry-run]";

/// `artifacts ingest DIR [--dry-run]`: the folder of clipped pages and
/// whether to parse only.
fn parse_artifacts_args(args: &[String]) -> Result<(PathBuf, bool), String> {
    let Some(("ingest", rest)) = args.split_first().map(|(v, r)| (v.as_str(), r)) else {
        return Err(ARTIFACTS_USAGE.into());
    };
    let mut dir = None;
    let mut dry_run = false;
    for arg in rest {
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            flag if flag.starts_with("--") => return Err(ARTIFACTS_USAGE.into()),
            path if dir.is_none() => dir = Some(PathBuf::from(path)),
            _ => return Err(ARTIFACTS_USAGE.into()),
        }
    }
    Ok((dir.ok_or(ARTIFACTS_USAGE)?, dry_run))
}

const DIALOGS_USAGE: &str = "usage: rusty-remind-me dialogs check [--full] | \
                             dialogs status | \
                             dialogs reindex [--full] | \
                             dialogs rebuild-check [--scratch DIR] [--keep] | \
                             dialogs strip [--apply --strip-digest HEX] | \
                             dialogs restore-bodies [--apply] | \
                             dialogs parity --queries FILE [--limit N] | \
                             dialogs backfill [--export-dir DIR] \
                             [--apply --append-digest HEX] | \
                             dialogs package-verify PACKAGE | \
                             dialogs package-restore PACKAGE --into DIR [--compare-live]";

/// Run a package verb, which needs no daemon: `Some(failed)`, or `None`
/// for any other verb.
fn run_dialog_package(
    db_path: &Path,
    verb: &DialogsVerb,
) -> Result<Option<bool>, Box<dyn std::error::Error>> {
    match verb {
        DialogsVerb::PackageVerify { package } => {
            let dialogs = remind_me_core::dialog_backup::verify(package)?;
            let report = serde_json::json!({ "package": package, "dialogs": dialogs });
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(Some(false))
        }
        DialogsVerb::PackageRestore {
            package,
            into,
            compare_live,
        } => {
            let live = remind_me_core::db::dialogs::dir_beside(db_path)
                .ok_or("dialogs package-restore: the database path has no file name")?;
            let restored =
                remind_me_core::dialog_drill::restore(package, into, &live, *compare_live)?;
            println!("{}", serde_json::to_string_pretty(&restored)?);
            Ok(Some(restored.live.is_some_and(|l| l.failed())))
        }
        _ => Ok(None),
    }
}

/// A `dialogs` subcommand.
#[derive(Debug, PartialEq, Eq)]
enum DialogsVerb {
    /// `check [--full]`: `full` re-hashes every blob.
    Check { full: bool },
    /// `reindex [--full]`: catch up the dialog keyword index; `full` rebuilds it.
    Reindex { full: bool },
    /// `backfill [--export-dir DIR]`: the dry run. `export_dir` holds
    /// original chat exports for files with no archive.
    Backfill { export_dir: Option<PathBuf> },
    /// `backfill --apply --append-digest HEX [--export-dir DIR]`: append the
    /// plan whose dry run reported `append_digest` (D168).
    BackfillApply {
        append_digest: String,
        export_dir: Option<PathBuf>,
    },
    /// `strip`: the S2 strip's dry run (D225).
    Strip,
    /// `strip --apply --strip-digest HEX`: strip the dry run's rows.
    StripApply { strip_digest: String },
    /// `restore-bodies [--apply]`: write stubs' text back from the store.
    RestoreBodies { apply: bool },
    /// `parity --queries FILE [--limit N]`: compare dialog keyword hits on
    /// both read paths (D228).
    Parity { queries: PathBuf, limit: usize },
    /// `rebuild-check [--scratch DIR] [--keep]`.
    RebuildCheck {
        scratch: Option<PathBuf>,
        keep: bool,
    },
    /// `status`: the newest and oldest dialog and the row count (#1650).
    Status,
    /// `package-verify PACKAGE`: check a `.dialogs` package (D78).
    PackageVerify { package: PathBuf },
    /// `package-restore PACKAGE --into DIR [--compare-live]`: restore it as
    /// a new store, optionally checked against the live store (D169).
    PackageRestore {
        package: PathBuf,
        into: PathBuf,
        compare_live: bool,
    },
}

fn parse_dialogs_args(args: &[String]) -> Result<DialogsVerb, String> {
    let usage = || DIALOGS_USAGE.to_string();
    let (verb, rest) = args.split_first().ok_or_else(usage)?;
    match (verb.as_str(), rest) {
        ("check", []) => Ok(DialogsVerb::Check { full: false }),
        ("check", [full]) if full == "--full" => Ok(DialogsVerb::Check { full: true }),
        ("status", []) => Ok(DialogsVerb::Status),
        ("reindex", []) => Ok(DialogsVerb::Reindex { full: false }),
        ("reindex", [full]) if full == "--full" => Ok(DialogsVerb::Reindex { full: true }),
        ("rebuild-check", _) => parse_rebuild_flags(rest).ok_or_else(usage),
        ("strip", []) => Ok(DialogsVerb::Strip),
        ("strip", [a, d, digest] | [d, digest, a])
            if a == "--apply" && d == "--strip-digest" && is_digest(digest) =>
        {
            Ok(DialogsVerb::StripApply {
                strip_digest: digest.clone(),
            })
        }
        ("restore-bodies", []) => Ok(DialogsVerb::RestoreBodies { apply: false }),
        ("restore-bodies", [a]) if a == "--apply" => Ok(DialogsVerb::RestoreBodies { apply: true }),
        ("parity", _) => parse_parity_flags(rest).ok_or_else(usage),
        ("backfill", _) => parse_backfill_flags(rest).ok_or_else(usage),
        ("package-verify", [package]) if !package.starts_with("--") => {
            Ok(DialogsVerb::PackageVerify {
                package: PathBuf::from(package),
            })
        }
        ("package-restore", [package, flags @ ..]) if !package.starts_with("--") => {
            parse_restore_flags(package, flags).ok_or_else(usage)
        }
        _ => Err(usage()),
    }
}

/// `--into DIR [--compare-live]`, each at most once, in any order.
fn parse_restore_flags(package: &str, mut rest: &[String]) -> Option<DialogsVerb> {
    let (mut into, mut compare_live) = (None, false);
    while let Some((flag, tail)) = rest.split_first() {
        rest = tail;
        match flag.as_str() {
            "--compare-live" if !compare_live => compare_live = true,
            "--into" if into.is_none() => {
                let (dir, tail) = rest.split_first().filter(|(d, _)| !d.starts_with("--"))?;
                into = Some(PathBuf::from(dir));
                rest = tail;
            }
            _ => return None,
        }
    }
    Some(DialogsVerb::PackageRestore {
        package: PathBuf::from(package),
        into: into?,
        compare_live,
    })
}

/// `[--export-dir DIR] [--apply --append-digest HEX]`, each at most once,
/// in any order. `--apply` needs a 64-hex `--append-digest`, and the digest
/// means nothing without it.
fn parse_backfill_flags(mut rest: &[String]) -> Option<DialogsVerb> {
    let (mut export_dir, mut apply, mut digest) = (None, false, None);
    while let Some((flag, tail)) = rest.split_first() {
        rest = tail;
        match flag.as_str() {
            "--apply" if !apply => apply = true,
            "--export-dir" | "--append-digest" => {
                // Another option is a missing value, never a directory or digest.
                let (value, tail) = rest.split_first().filter(|(v, _)| !v.starts_with("--"))?;
                rest = tail;
                let slot = if flag == "--export-dir" {
                    &mut export_dir
                } else {
                    &mut digest
                };
                if slot.replace(value.clone()).is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let export_dir = export_dir.map(PathBuf::from);
    match (apply, digest) {
        (false, None) => Some(DialogsVerb::Backfill { export_dir }),
        (true, Some(append_digest)) if is_digest(&append_digest) => {
            Some(DialogsVerb::BackfillApply {
                append_digest,
                export_dir,
            })
        }
        _ => None,
    }
}

/// A sha256 in lowercase hex, as the dry run prints it.
fn is_digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `[--scratch DIR] [--keep]`, each at most once, in any order.
fn parse_rebuild_flags(mut rest: &[String]) -> Option<DialogsVerb> {
    let (mut scratch, mut keep) = (None, false);
    while let Some((flag, tail)) = rest.split_first() {
        rest = tail;
        match flag.as_str() {
            "--keep" if !keep => keep = true,
            "--scratch" if scratch.is_none() => {
                // Another option is a missing value, never a directory.
                let (dir, tail) = rest.split_first().filter(|(d, _)| !d.starts_with("--"))?;
                scratch = Some(PathBuf::from(dir));
                rest = tail;
            }
            _ => return None,
        }
    }
    Some(DialogsVerb::RebuildCheck { scratch, keep })
}

/// `--queries FILE [--limit N]`, each at most once, in any order.
fn parse_parity_flags(mut rest: &[String]) -> Option<DialogsVerb> {
    let (mut queries, mut limit) = (None, None);
    while let Some((flag, tail)) = rest.split_first() {
        let (value, tail) = tail.split_first().filter(|(v, _)| !v.starts_with("--"))?;
        rest = tail;
        match flag.as_str() {
            "--queries" if queries.is_none() => queries = Some(PathBuf::from(value)),
            "--limit" if limit.is_none() => limit = Some(value.parse().ok()?),
            _ => return None,
        }
    }
    Some(DialogsVerb::Parity {
        queries: queries?,
        limit: limit.unwrap_or(remind_me_core::dialog_parity::DEFAULT_LIMIT),
    })
}

/// The queries in `file`: one per line; blank lines and `#` comments are
/// skipped.
fn read_queries(file: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let text =
        std::fs::read_to_string(file).map_err(|e| format!("queries {}: {e}", file.display()))?;
    Ok(parse_queries(&text))
}

fn parse_queries(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_admin_scoped_issue_is_handled_on_the_host() {
        let admin = json!({ "action": "issue", "name": "ops", "scope": "admin" });
        assert_eq!(admin_key_request("api-key", &admin), Some("ops"));
        let rw = json!({ "action": "issue", "name": "ops", "scope": "read-write" });
        assert_eq!(admin_key_request("api-key", &rw), None);
        assert_eq!(admin_key_request("backup", &admin), None);
        let list = json!({ "action": "list", "scope": "admin" });
        assert_eq!(admin_key_request("api-key", &list), None);
    }

    #[test]
    fn dialogs_strip_applies_only_with_a_digest_and_restore_takes_apply() {
        let hex = "ab".repeat(32);
        assert_eq!(
            parse_dialogs_args(&args(&["strip"])),
            Ok(DialogsVerb::Strip)
        );
        let apply = Ok(DialogsVerb::StripApply {
            strip_digest: hex.clone(),
        });
        assert_eq!(
            parse_dialogs_args(&args(&["strip", "--apply", "--strip-digest", &hex])),
            apply
        );
        assert_eq!(
            parse_dialogs_args(&args(&["strip", "--strip-digest", &hex, "--apply"])),
            apply
        );
        for bad in [
            &["strip", "--apply"][..],
            &["strip", "--strip-digest", &hex],
            &["strip", "--apply", "--strip-digest", "nothex"],
            &["restore-bodies", "--ids", "f"],
        ] {
            assert!(parse_dialogs_args(&args(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(
            parse_dialogs_args(&args(&["restore-bodies"])),
            Ok(DialogsVerb::RestoreBodies { apply: false })
        );
        assert_eq!(
            parse_dialogs_args(&args(&["restore-bodies", "--apply"])),
            Ok(DialogsVerb::RestoreBodies { apply: true })
        );
    }

    #[test]
    fn dialogs_parity_needs_queries_and_takes_a_limit_once() {
        let parity = |queries: &str, limit| {
            Ok(DialogsVerb::Parity {
                queries: PathBuf::from(queries),
                limit,
            })
        };
        assert_eq!(
            parse_dialogs_args(&args(&["parity", "--queries", "q.txt"])),
            parity("q.txt", 20)
        );
        assert_eq!(
            parse_dialogs_args(&args(&["parity", "--limit", "5", "--queries", "q"])),
            parity("q", 5)
        );
        for bad in [
            &["parity"][..],
            &["parity", "--limit", "5"],
            &["parity", "--queries"],
            &["parity", "--queries", "--limit", "5"],
            &["parity", "--queries", "a", "--queries", "b"],
            &["parity", "--queries", "a", "--limit", "x"],
            &["parity", "--queries", "a", "--full"],
        ] {
            assert!(parse_dialogs_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_query_file_skips_blank_lines_and_comments() {
        let text = "# golden queries\n\ndialog store\n  cutover  \n";
        assert_eq!(parse_queries(text), vec!["dialog store", "cutover"]);
    }

    fn args(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn research_args_take_distill_a_bounded_limit_and_a_dry_run() {
        assert!(matches!(
            parse_research_args(&args(&["distill"])),
            Ok(Op::ResearchDistill {
                limit: 5,
                dry_run: false
            })
        ));
        assert!(matches!(
            parse_research_args(&args(&["distill", "--limit", "20", "--dry-run"])),
            Ok(Op::ResearchDistill {
                limit: 20,
                dry_run: true
            })
        ));
        for bad in [
            &[][..],
            &["ingest"],
            &["distill", "--limit"],
            &["distill", "--limit", "0"],
            &["distill", "--limit", "21"],
            &["distill", "extra"],
        ] {
            assert!(parse_research_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn artifacts_args_take_ingest_a_folder_and_an_optional_dry_run() {
        assert_eq!(
            parse_artifacts_args(&args(&["ingest", "raw"])),
            Ok((PathBuf::from("raw"), false))
        );
        assert_eq!(
            parse_artifacts_args(&args(&["ingest", "--dry-run", "raw"])),
            Ok((PathBuf::from("raw"), true))
        );
        for bad in [
            &[][..],
            &["ingest"],
            &["list", "raw"],
            &["ingest", "a", "b"],
            &["ingest", "raw", "--apply"],
        ] {
            assert_eq!(
                parse_artifacts_args(&args(bad)),
                Err(ARTIFACTS_USAGE.into()),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn mute_args_take_a_target_a_value_and_an_optional_project() {
        assert_eq!(
            parse_mute_args(&args(&["entity", "Gary", "--project", "alpha"])),
            Ok(MuteArgs {
                target: "entity".into(),
                value: "Gary".into(),
                project: Some("alpha".into()),
            })
        );
        assert!(parse_mute_args(&args(&["person", "Gary"])).is_err());
        assert!(parse_mute_args(&args(&["tag"])).is_err());
        assert!(parse_mute_args(&args(&["tag", "x", "--loud"])).is_err());
    }

    #[test]
    fn dialogs_check_takes_an_optional_full_flag() {
        let check = |full| Ok(DialogsVerb::Check { full });
        assert_eq!(parse_dialogs_args(&args(&["check"])), check(false));
        assert_eq!(parse_dialogs_args(&args(&["check", "--full"])), check(true));
        assert!(parse_dialogs_args(&args(&[])).is_err());
        assert!(parse_dialogs_args(&args(&["check", "--fast"])).is_err());
        assert!(parse_dialogs_args(&args(&["repair"])).is_err());
    }

    #[test]
    fn dialogs_reindex_takes_an_optional_full_flag() {
        let reindex = |full| Ok(DialogsVerb::Reindex { full });
        assert_eq!(parse_dialogs_args(&args(&["reindex"])), reindex(false));
        assert_eq!(
            parse_dialogs_args(&args(&["reindex", "--full"])),
            reindex(true)
        );
        assert!(parse_dialogs_args(&args(&["reindex", "--all"])).is_err());
    }

    #[test]
    fn dialogs_status_takes_no_arguments() {
        assert_eq!(
            parse_dialogs_args(&args(&["status"])),
            Ok(DialogsVerb::Status)
        );
        assert!(parse_dialogs_args(&args(&["status", "--full"])).is_err());
    }

    #[test]
    fn dialogs_backfill_parses_the_dry_run_and_the_gated_apply() {
        assert_eq!(
            parse_dialogs_args(&args(&["backfill"])),
            Ok(DialogsVerb::Backfill { export_dir: None })
        );
        assert_eq!(
            parse_dialogs_args(&args(&["backfill", "--export-dir", "exports"])),
            Ok(DialogsVerb::Backfill {
                export_dir: Some(PathBuf::from("exports"))
            })
        );
        assert!(parse_dialogs_args(&args(&["backfill", "--export-dir"])).is_err());
        assert!(parse_dialogs_args(&args(&["backfill", "--export-dir", "--apply"])).is_err());
        let digest = "ab".repeat(32);
        assert_eq!(
            parse_dialogs_args(&args(&["backfill", "--apply", "--append-digest", &digest])),
            Ok(DialogsVerb::BackfillApply {
                append_digest: digest.clone(),
                export_dir: None
            })
        );
        assert_eq!(
            parse_dialogs_args(&args(&[
                "backfill",
                "--export-dir",
                "exports",
                "--append-digest",
                &digest,
                "--apply"
            ])),
            Ok(DialogsVerb::BackfillApply {
                append_digest: digest.clone(),
                export_dir: Some(PathBuf::from("exports"))
            })
        );
        for refused in [
            vec!["backfill", "--apply"],
            vec!["backfill", "--append-digest", &digest],
            vec!["backfill", "--apply", "--append-digest", "short"],
            vec![
                "backfill",
                "--apply",
                "--append-digest",
                &digest.to_uppercase(),
            ],
            vec!["backfill", "--apply", "--apply", "--append-digest", &digest],
            vec!["backfill", "--export-dir", "a", "--export-dir", "b"],
        ] {
            assert!(parse_dialogs_args(&args(&refused)).is_err(), "{refused:?}");
        }
        assert!(parse_dialogs_args(&args(&["backfill", "--dry-run"])).is_err());
    }

    #[test]
    fn dialogs_package_verbs_take_a_package_and_restore_flags_once_each() {
        assert_eq!(
            parse_dialogs_args(&args(&["package-verify", "p.dialogs"])),
            Ok(DialogsVerb::PackageVerify {
                package: PathBuf::from("p.dialogs")
            })
        );
        let restore = |compare_live| {
            Ok(DialogsVerb::PackageRestore {
                package: PathBuf::from("p.dialogs"),
                into: PathBuf::from("scratch"),
                compare_live,
            })
        };
        assert_eq!(
            parse_dialogs_args(&args(&[
                "package-restore",
                "p.dialogs",
                "--into",
                "scratch"
            ])),
            restore(false)
        );
        assert_eq!(
            parse_dialogs_args(&args(&[
                "package-restore",
                "p.dialogs",
                "--compare-live",
                "--into",
                "scratch"
            ])),
            restore(true)
        );
        for refused in [
            vec!["package-verify"],
            vec!["package-verify", "a", "b"],
            vec!["package-verify", "--into"],
            vec!["package-restore", "p.dialogs"],
            vec!["package-restore", "p.dialogs", "--into"],
            vec!["package-restore", "p.dialogs", "--into", "--compare-live"],
            vec!["package-restore", "--into", "scratch"],
            vec!["package-restore", "p", "--into", "a", "--into", "b"],
            vec![
                "package-restore",
                "p",
                "--into",
                "a",
                "--compare-live",
                "--compare-live",
            ],
        ] {
            assert!(parse_dialogs_args(&args(&refused)).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn dialogs_rebuild_check_takes_scratch_and_keep_once_each() {
        let rebuild = |scratch: Option<&str>, keep| {
            Ok(DialogsVerb::RebuildCheck {
                scratch: scratch.map(PathBuf::from),
                keep,
            })
        };
        assert_eq!(
            parse_dialogs_args(&args(&["rebuild-check"])),
            rebuild(None, false)
        );
        assert_eq!(
            parse_dialogs_args(&args(&["rebuild-check", "--keep", "--scratch", "s"])),
            rebuild(Some("s"), true)
        );
        for bad in [
            &["rebuild-check", "--scratch"][..],
            &["rebuild-check", "--scratch", "--keep"],
            &["rebuild-check", "--keep", "--scratch", "--full"],
            &["rebuild-check", "--keep", "--keep"],
            &["rebuild-check", "--scratch", "a", "--scratch", "b"],
            &["rebuild-check", "--full"],
        ] {
            assert!(parse_dialogs_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn decisions_takes_normalize_and_import() {
        use remind_me_core::decisions_backfill::{Fold, RefOptions};
        assert_eq!(
            parse_decisions_args(&args(&["normalize", "--json"])),
            Ok(DecisionsArgs::Normalize {
                project: None,
                folds: Vec::new(),
                apply: false,
                json: true
            })
        );
        assert_eq!(
            parse_decisions_args(&args(&["normalize", "--apply", "--project", "mill"])),
            Ok(DecisionsArgs::Normalize {
                project: Some("mill".into()),
                folds: Vec::new(),
                apply: true,
                json: false
            })
        );
        assert_eq!(
            parse_decisions_args(&args(&[
                "normalize",
                "--fold",
                " let_em_loose = let-em-loose ",
                "--fold",
                "Rusty_Term=rusty_term",
            ])),
            Ok(DecisionsArgs::Normalize {
                project: None,
                folds: vec![
                    Fold::parse("let_em_loose=let-em-loose").expect("fold"),
                    Fold::parse("Rusty_Term=rusty_term").expect("fold"),
                ],
                apply: false,
                json: false
            }),
            "--fold repeats and trims each side"
        );
        assert_eq!(
            parse_decisions_args(&args(&["import", "D.md", "--project", "mill"])),
            Ok(DecisionsArgs::Import {
                path: "D.md".into(),
                project: "mill".into(),
                refs: RefOptions::default(),
                apply: false,
                json: false
            })
        );
        assert_eq!(
            parse_decisions_args(&args(&[
                "import",
                "gui.md",
                "--project",
                "rusty_term",
                "--ref-prefix",
                " gui-design ",
                "--rename-duplicates",
                "--apply",
            ])),
            Ok(DecisionsArgs::Import {
                path: "gui.md".into(),
                project: "rusty_term".into(),
                refs: RefOptions {
                    prefix: Some("gui-design".into()),
                    generate: None,
                    rename_duplicates: true,
                },
                apply: true,
                json: false
            })
        );
        assert_eq!(
            parse_decisions_args(&args(&[
                "import",
                "mux.md",
                "--project",
                "rusty_mux",
                "--generate-refs",
                "mux",
            ])),
            Ok(DecisionsArgs::Import {
                path: "mux.md".into(),
                project: "rusty_mux".into(),
                refs: RefOptions {
                    generate: Some("mux".into()),
                    ..RefOptions::default()
                },
                apply: false,
                json: false
            })
        );
        assert_eq!(
            parse_decisions_args(&args(&["normalize", "--apply"])),
            Ok(DecisionsArgs::Normalize {
                project: None,
                folds: Vec::new(),
                apply: true,
                json: false
            }),
            "an omitted --project means every project"
        );
        assert_eq!(
            parse_decisions_args(&args(&["normalize", "--apply", "--project", " mill "])),
            Ok(DecisionsArgs::Normalize {
                project: Some("mill".into()),
                folds: Vec::new(),
                apply: true,
                json: false
            })
        );
        for bad in [
            &[][..],
            &["normalize", "--apply", "--project", ""],
            &["normalize", "--apply", "--project", "   "],
            &["normalize", "--project", "\t"],
            &["import", "D.md", "--project", " "],
            &["import", "D.md"],
            &["import", "--project", "mill"],
            &["normalize", "D.md"],
            &["apply"],
            &["import", "D.md", "--project", "mill", "--ref-prefix", " "],
            &["import", "D.md", "--project", "mill", "--generate-refs"],
            &["normalize", "--rename-duplicates"],
            &["normalize", "--ref-prefix", "gui-design"],
            &["normalize", "--fold", "mill=millwright"],
            &["normalize", "--fold", "mill"],
            &["normalize", "--fold", "mill=mill"],
            &["normalize", "--fold", "=mill"],
            &["normalize", "--fold", "a_b=a-b", "--fold", "a-b=a_b"],
            &["normalize", "--fold", "a_b=a-b", "--fold", "a_b=A-B"],
            &["import", "D.md", "--project", "mill", "--fold", "a_b=a-b"],
        ] {
            assert!(parse_decisions_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn export_check_compares_bytes_and_treats_a_missing_file_as_stale() {
        let dir = std::env::temp_dir().join(format!("rrm-export-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join("DECISIONS.md");
        assert_eq!(export_is_current(&path, "log\n"), Ok(false), "missing");
        std::fs::write(&path, "log\n").expect("write");
        assert_eq!(export_is_current(&path, "log\n"), Ok(true));
        assert_eq!(export_is_current(&path, "log \n"), Ok(false), "edited");
        assert!(
            export_is_current(&dir, "log\n").is_err(),
            "a directory is an error"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_verify_takes_one_path_and_checks_the_seal() {
        assert_eq!(
            parse_export_verify(&args(&["--template", "decisions"])),
            None
        );
        assert_eq!(
            parse_export_verify(&args(&["--verify", "D.md"])),
            Some(Ok("D.md".into()))
        );
        for bad in [&["--verify"][..], &["--verify", "a", "b"]] {
            assert!(
                matches!(parse_export_verify(&args(bad)), Some(Err(_))),
                "{bad:?}"
            );
        }
        let dir = std::env::temp_dir().join(format!("rrm-export-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join("DECISIONS.md");
        let sealed = remind_me_core::export_seal::seal("| D1 | keep |\n");
        std::fs::write(&path, &sealed).expect("write");
        assert_eq!(export_seal_holds(&path), Ok(true));
        std::fs::write(&path, sealed.replace("keep", "kept")).expect("write");
        assert_eq!(export_seal_holds(&path), Ok(false), "hand edit");
        assert!(export_seal_holds(&dir.join("missing.md")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_needs_the_decisions_template_and_a_project() {
        assert_eq!(
            parse_export_args(&args(&[
                "--template",
                "decisions",
                "--project",
                " mill ",
                "--include-superseded",
                "--out",
                "D.md",
            ])),
            Ok(ExportArgs {
                template: remind_me_core::decisions_log::Template::Decisions,
                project: "mill".into(),
                include_superseded: true,
                out: Some("D.md".into()),
                check: false,
                filter: None,
            })
        );
        for (name, template) in [
            (
                "questions",
                remind_me_core::decisions_log::Template::Questions,
            ),
            (
                "decisions_jsonl",
                remind_me_core::decisions_log::Template::DecisionsJsonl,
            ),
        ] {
            assert_eq!(
                parse_export_args(&args(&["--template", name, "--project", "mill"]))
                    .map(|a| a.template),
                Ok(template)
            );
        }
        assert_eq!(
            parse_export_args(&args(&[
                "--template",
                "decisions",
                "--project",
                "mill",
                "--check",
                "--out",
                "D.md",
            ]))
            .map(|a| a.check),
            Ok(true)
        );
        for bad in [
            &["--project", "mill"][..],
            &["--template", "roadmap", "--project", "mill"],
            &["--template", "decisions"],
            &["--template", "decisions", "--project", "mill", "stray"],
            &["--template", "decisions", "--project", "mill", "--check"],
            &[
                "--template",
                "questions",
                "--project",
                "mill",
                "--include-superseded",
            ],
            &["--template"],
        ] {
            assert!(parse_export_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn export_takes_one_only_or_except_filter() {
        use remind_me_core::export_filter::{ExportFilter, FilterKey};
        let parse = |extra: &[&str]| {
            let mut all = vec!["--template", "decisions", "--project", "mill"];
            all.extend_from_slice(extra);
            parse_export_args(&args(&all)).map(|a| a.filter)
        };
        assert_eq!(
            parse(&["--only", "tag:default"]),
            Ok(Some(ExportFilter::Only(FilterKey::Tag("default".into()))))
        );
        assert_eq!(
            parse(&["--except", "ref:gui-design"]),
            Ok(Some(ExportFilter::Except(FilterKey::Ref(
                "gui-design".into()
            ))))
        );
        for bad in [
            &["--only", "tag:default", "--except", "tag:stated"][..],
            &["--only", "default"],
            &["--only", "tag:"],
            &["--only"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse_export_args(&args(&[
            "--template",
            "questions",
            "--project",
            "mill",
            "--only",
            "tag:default"
        ]))
        .is_err());
        assert!(parse_export_args(&args(&[
            "--template",
            "questions",
            "--project",
            "mill",
            "--only",
            "ref:gui-design"
        ]))
        .is_ok());
    }

    #[test]
    fn routing_eval_takes_a_file_run_beams_and_log() {
        assert_eq!(
            parse_routing_args(&args(&["eval", "q.jsonl"])),
            Ok(RoutingArgs {
                queries: PathBuf::from("q.jsonl"),
                run: None,
                beams: Vec::new(),
                log: None,
            })
        );
        assert_eq!(
            parse_routing_args(&args(&[
                "eval",
                "q.jsonl",
                "--run",
                "20261118T000000Z",
                "--beam",
                "1, 4",
                "--log",
                "d.jsonl"
            ])),
            Ok(RoutingArgs {
                queries: PathBuf::from("q.jsonl"),
                run: Some("20261118T000000Z".into()),
                beams: vec![1, 4],
                log: Some(PathBuf::from("d.jsonl")),
            })
        );
    }

    #[test]
    fn routing_eval_refuses_bad_arguments() {
        for bad in [
            &[][..],
            &["eval"],
            &["seed", "q.jsonl"],
            &["eval", "q.jsonl", "--beam", "0"],
            &["eval", "q.jsonl", "--beam", "two"],
            &["eval", "q.jsonl", "--run"],
            &["eval", "q.jsonl", "--top", "3"],
        ] {
            assert!(parse_routing_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn topics_takes_seed_name_and_apply() {
        assert!(matches!(
            parse_topics_args(&args(&["rebalance"])),
            Ok(Op::TopicsRebalance { apply: false })
        ));
        assert!(matches!(
            parse_topics_args(&args(&["rebalance", "--apply"])),
            Ok(Op::TopicsRebalance { apply: true })
        ));
        assert!(matches!(
            parse_topics_args(&args(&["seed"])),
            Ok(Op::TopicsSeed)
        ));
        assert!(matches!(
            parse_topics_args(&args(&["assign"])),
            Ok(Op::TopicsAssign)
        ));
        assert!(matches!(
            parse_topics_args(&args(&["merge", "A", "B", "--because", "dup"])),
            Ok(Op::TopicsCurate {
                action: TopicAction::Merge { .. },
                ..
            })
        ));
        assert!(matches!(
            parse_topics_args(&args(&["retire", "A", "--because", "unused"])),
            Ok(Op::TopicsCurate {
                action: TopicAction::Retire { .. },
                ..
            })
        ));
        for bad in [
            &["merge", "A", "B"][..],
            &["merge", "A", "--because", "x"],
            &["retire", "A", "--because", " "],
            &["move", "A"],
        ] {
            assert!(parse_topics_args(&args(bad)).is_err(), "{bad:?}");
        }
        assert!(matches!(
            parse_topics_args(&args(&["name", "r1", "--max", "3"])),
            Ok(Op::TopicsName { max_nodes: 3, .. })
        ));
        assert!(matches!(
            parse_topics_args(&args(&["name", "r1"])),
            Ok(Op::TopicsName {
                max_nodes: DEFAULT_NAME_MAX,
                ..
            })
        ));
        assert!(matches!(
            parse_topics_args(&args(&["apply", "r1", "--dry-run"])),
            Ok(Op::TopicsApply { dry_run: true, .. })
        ));
        for bad in [
            &[][..],
            &["seed", "x"],
            &["name"],
            &["name", "r1", "--max", "0"],
            &["apply", "r1", "--force"],
            &["rebalance", "--now"],
        ] {
            assert!(parse_topics_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn wiki_compile_since_moves_the_recent_lane_without_compiling() {
        let parse = |args: &[&str]| {
            parse_wiki_compile_args(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
        };
        assert!(matches!(
            parse(&["--since", "2026-11-01", "--count"]),
            Ok(Op::WikiCompileSince { since, dry_run: true }) if since == "2026-11-01"
        ));
        assert!(parse(&["--since"]).is_err());
        assert!(parse(&["--since", "none", "--auto"]).is_err());
    }

    #[test]
    fn wiki_compile_needs_auto_and_takes_its_options() {
        assert!(matches!(
            parse_wiki_compile_args(&args(&["--auto", "--max-batches", "2", "--allow-shrink"])),
            Ok(Op::WikiAutoCompile {
                max_batches: 2,
                allow_shrink: true
            })
        ));
        assert!(matches!(
            parse_wiki_compile_args(&args(&["--auto"])),
            Ok(Op::WikiAutoCompile {
                max_batches: 5,
                allow_shrink: false
            })
        ));
        assert!(parse_wiki_compile_args(&args(&[]))
            .unwrap_err()
            .contains("--auto"));
        for bad in [
            &["--auto", "--max-batches", "0"][..],
            &["--auto", "--max-batches"],
            &["--auto", "--bogus"],
        ] {
            assert!(parse_wiki_compile_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn resolve_takes_an_id_an_outcome_and_an_optional_note() {
        let parsed =
            parse_resolve_args(&args(&["mem_1", "reverted", "--note", "broke CI"])).unwrap();
        assert_eq!(parsed.memory_id, "mem_1");
        assert_eq!(parsed.resolution, Resolution::Outcome("reverted".into()));
        assert_eq!(parsed.note.as_deref(), Some("broke CI"));
        assert_eq!(
            parse_resolve_args(&args(&["mem_1", "done"])).unwrap().note,
            None
        );
    }

    #[test]
    fn resolve_takes_a_review_instead_of_an_outcome() {
        let parsed =
            parse_resolve_args(&args(&["mem_1", "--review", "held", "--note", "ok"])).unwrap();
        assert_eq!(parsed.memory_id, "mem_1");
        assert_eq!(parsed.resolution, Resolution::Review("held".into()));
        assert_eq!(parsed.note.as_deref(), Some("ok"));
    }

    #[test]
    fn resolve_rejects_a_bad_outcome_missing_words_and_unknown_flags() {
        for bad in [
            args(&["mem_1", "--review", "fine"]),
            args(&["mem_1", "done", "--review", "held"]),
            args(&["mem_1", "--review"]),
            args(&["mem_1", "maybe"]),
            args(&["mem_1"]),
            args(&["a", "b", "done"]),
            args(&["mem_1", "done", "--note"]),
            args(&["mem_1", "done", "--force"]),
        ] {
            let err = parse_resolve_args(&bad).unwrap_err();
            assert!(err.contains("Usage"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn no_flags_matches_the_reference_defaults() {
        let parsed = parse_list_args(&args(&[])).expect("bare `list` is valid");
        assert_eq!(parsed.limit, 20);
        assert_eq!(parsed.category, None);
        assert!(!parsed.as_json);
    }

    #[test]
    fn every_flag_parses_together() {
        let parsed =
            parse_list_args(&args(&["--limit", "5", "--category", "work", "--json"])).unwrap();
        assert_eq!(parsed.limit, 5);
        assert_eq!(parsed.category.as_deref(), Some("work"));
        assert!(parsed.as_json);
    }

    #[test]
    fn flag_order_does_not_matter() {
        let parsed =
            parse_list_args(&args(&["--json", "--category", "work", "--limit", "5"])).unwrap();
        assert_eq!(parsed.limit, 5);
        assert_eq!(parsed.category.as_deref(), Some("work"));
        assert!(parsed.as_json);
    }

    #[test]
    fn a_non_numeric_limit_is_rejected() {
        let err = parse_list_args(&args(&["--limit", "lots"])).unwrap_err();
        assert!(err.contains("--limit expects a number"), "got: {}", err);
    }

    /// The boundary that matters: `list_memories` clamps, so without this the
    /// out-of-range value would be silently honoured as something else.
    #[test]
    fn an_out_of_range_limit_is_rejected_rather_than_clamped() {
        for bad in [0, LIST_LIMIT_MAX + 1] {
            let err = parse_list_args(&args(&["--limit", &bad.to_string()])).unwrap_err();
            assert!(
                err.contains("must be between"),
                "limit {} should be refused, got: {}",
                bad,
                err
            );
        }
    }

    #[test]
    fn the_range_bounds_themselves_are_accepted() {
        for good in [LIST_LIMIT_MIN, LIST_LIMIT_MAX] {
            let parsed = parse_list_args(&args(&["--limit", &good.to_string()]))
                .unwrap_or_else(|e| panic!("limit {} should be accepted, got: {}", good, e));
            assert_eq!(parsed.limit, good);
        }
    }

    #[test]
    fn a_flag_missing_its_value_is_rejected() {
        for flag in ["--limit", "--category"] {
            let err = parse_list_args(&args(&[flag])).unwrap_err();
            assert!(err.contains("expects a value"), "got: {}", err);
        }
    }

    #[test]
    fn an_unknown_flag_is_rejected() {
        let err = parse_list_args(&args(&["--tags", "work"])).unwrap_err();
        assert!(err.contains("unknown flag"), "got: {}", err);
    }

    // ---------------------------------------------------------------------
    // add (#216)
    //
    // The bug these exist for was silent: `args[2..].join(" ")` made every
    // argument content, so a flag became text and the memory was stored in the
    // wrong category with exit code 0 and a success line printed. So these
    // assert the *parsed values*, never merely that parsing succeeded.
    // ---------------------------------------------------------------------

    #[test]
    fn add_without_flags_matches_the_reference_defaults() {
        let parsed = parse_add_args(&args(&["a note"])).unwrap();
        assert_eq!(parsed.content, "a note");
        // `add_p.add_argument("--category", default="general")`.
        assert_eq!(parsed.category, "general");
        assert!(parsed.tags.is_empty());
        assert!(parsed.attach.is_empty());
    }

    #[test]
    fn add_attach_is_repeatable() {
        let parsed =
            parse_add_args(&args(&["note", "--attach", "a.txt", "--attach", "b.pdf"])).unwrap();
        assert_eq!(parsed.attach, vec!["a.txt", "b.pdf"]);
        assert!(parse_add_args(&args(&["note", "--attach"])).is_err());
    }

    #[test]
    fn the_exact_invocation_from_the_issue_no_longer_swallows_its_flag() {
        // Verbatim from #216. Before: content became
        // "written by the rust port --category engineering", category "general".
        let parsed = parse_add_args(&args(&[
            "written by the rust port",
            "--category",
            "engineering",
        ]))
        .unwrap();
        assert_eq!(parsed.content, "written by the rust port");
        assert_eq!(parsed.category, "engineering");
        assert!(
            !parsed.content.contains("--category"),
            "the flag leaked into the content: {:?}",
            parsed.content
        );
    }

    #[test]
    fn add_parses_tags_the_way_the_reference_splits_them() {
        let parsed = parse_add_args(&args(&["note", "--tags", " work , important ,"])).unwrap();
        // `_split_tags`: comma-separated, trimmed, blanks dropped -- so the
        // trailing comma is not an empty tag.
        assert_eq!(parsed.tags, vec!["work", "important"]);
    }

    #[test]
    fn an_empty_tags_value_is_no_tags_rather_than_one_blank_tag() {
        let parsed = parse_add_args(&args(&["note", "--tags", ""])).unwrap();
        assert!(parsed.tags.is_empty());
    }

    #[test]
    fn add_accepts_flags_before_the_content() {
        let parsed = parse_add_args(&args(&["--category", "work", "the note"])).unwrap();
        assert_eq!(parsed.content, "the note");
        assert_eq!(parsed.category, "work");
    }

    #[test]
    fn unquoted_words_still_join_into_one_content() {
        // A deliberate superset of the reference, which declares a single
        // positional and would reject this. Preserved because it is what this
        // CLI already did and what unquoted shell input produces.
        let parsed = parse_add_args(&args(&["several", "unquoted", "words"])).unwrap();
        assert_eq!(parsed.content, "several unquoted words");
    }

    #[test]
    fn a_double_dash_lets_content_start_with_dashes() {
        let parsed = parse_add_args(&args(&["--", "--not-a-flag"])).unwrap();
        assert_eq!(parsed.content, "--not-a-flag");
        assert_eq!(parsed.category, "general");
    }

    #[test]
    fn an_unknown_add_flag_is_rejected_rather_than_stored() {
        // The whole point. `--limit` belongs to search/list, not add; before
        // this it would have been silently appended to the memory's text.
        let err = parse_add_args(&args(&["note", "--limit", "5"])).unwrap_err();
        assert!(err.contains("unknown flag"), "got: {}", err);
    }

    #[test]
    fn add_with_no_content_is_rejected() {
        let err = parse_add_args(&args(&[])).unwrap_err();
        assert!(err.contains("Usage"), "got: {}", err);
        // A lone flag is not content either.
        let err = parse_add_args(&args(&["--category", "work"])).unwrap_err();
        assert!(err.contains("Usage"), "got: {}", err);
    }

    #[test]
    fn an_add_flag_missing_its_value_is_rejected() {
        let err = parse_add_args(&args(&["note", "--category"])).unwrap_err();
        assert!(err.contains("expects a value"), "got: {}", err);
    }

    // ---------------------------------------------------------------------
    // search (#216)
    // ---------------------------------------------------------------------

    #[test]
    fn search_without_flags_matches_the_reference_defaults() {
        let parsed = parse_search_args(&args(&["a query"])).unwrap();
        assert_eq!(parsed.query, "a query");
        // `search_p.add_argument("--limit", type=int, default=20)`.
        assert_eq!(parsed.limit, 20);
        // The reference builds MARKDOWN unless --json, and this CLI's own
        // `list` already defaults the same way.
        assert!(!parsed.as_json);
    }

    #[test]
    fn search_limit_is_honoured_rather_than_absorbed_into_the_query() {
        // Before: `--limit 1` returned the same results as no flag, because
        // "fact --limit 1" was the query and the limit stayed hardcoded at 20.
        let parsed = parse_search_args(&args(&["fact", "--limit", "1"])).unwrap();
        assert_eq!(parsed.query, "fact");
        assert_eq!(parsed.limit, 1);
        assert!(
            !parsed.query.contains("--limit"),
            "the flag leaked into the query: {:?}",
            parsed.query
        );
    }

    #[test]
    fn search_json_opts_in() {
        let parsed = parse_search_args(&args(&["q", "--json"])).unwrap();
        assert!(parsed.as_json);
    }

    #[test]
    fn a_non_numeric_search_limit_is_rejected() {
        let err = parse_search_args(&args(&["q", "--limit", "lots"])).unwrap_err();
        assert!(err.contains("expects a number"), "got: {}", err);
    }

    #[test]
    fn an_out_of_range_search_limit_is_rejected_rather_than_clamped() {
        // Same reasoning as `list`: `search_memories` clamps silently, and a
        // caller who asked for 500 should be told, not handed a short page.
        let err = parse_search_args(&args(&["q", "--limit", "100000"])).unwrap_err();
        assert!(err.contains("must be between"), "got: {}", err);
    }

    #[test]
    fn an_unknown_search_flag_is_rejected() {
        let err = parse_search_args(&args(&["q", "--category", "work"])).unwrap_err();
        assert!(err.contains("unknown flag"), "got: {}", err);
    }

    #[test]
    fn search_with_no_query_is_rejected() {
        let err = parse_search_args(&args(&["--json"])).unwrap_err();
        assert!(err.contains("Usage"), "got: {}", err);
    }

    // ---------------------------------------------------------------------
    // configure
    // ---------------------------------------------------------------------

    #[test]
    fn bare_configure_writes_no_node_id() {
        let parsed = parse_configure_args(&args(&[])).expect("bare `configure` is valid");
        assert_eq!(parsed, ConfigureArgs::default());
    }

    #[test]
    fn a_node_id_parses_on_its_own() {
        let parsed = parse_configure_args(&args(&["--node-id", "laptop"])).unwrap();
        assert_eq!(parsed.node_id.as_deref(), Some("laptop"));
    }

    /// Multi-node sync is gone (card #746): its flags say so rather than
    /// reading as typos.
    #[test]
    fn a_removed_sync_flag_says_sync_is_gone() {
        for flag in [
            "--hub-url",
            "--peer-port",
            "--sync-interval",
            "--secret",
            "--sync-secret",
        ] {
            let err = parse_configure_args(&args(&[flag, "x"])).unwrap_err();
            assert!(err.contains("no longer syncs"), "{flag}: {err}");
        }
    }

    #[test]
    fn a_configure_flag_missing_its_value_is_rejected() {
        for flag in ["--node-id", "--db-path", "--default-format"] {
            let err = parse_configure_args(&args(&[flag])).unwrap_err();
            assert!(err.contains("expects a value"), "{}: {}", flag, err);
        }
    }

    #[test]
    fn an_unknown_configure_flag_is_rejected() {
        let err = parse_configure_args(&args(&["--hub", "http://h"])).unwrap_err();
        assert!(err.contains("unknown flag"), "got: {}", err);
    }
}
