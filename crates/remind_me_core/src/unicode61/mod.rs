//! FTS5's `unicode61` tokenizer, with its defaults: token characters are the
//! Unicode categories `L*`, `N*` and `Co`, case folds, and diacritics are
//! removed (`remove_diacritics=1`).
//!
//! Ported from `rusty_multimodal_db_engine::fulltext::unicode61` when the engine was
//! retired (card #1756 phase H, D1193), so SQLite-side search no longer depends on that
//! crate. A port of `fts5_tokenize.c` and `fts5_unicode2.c`, so a text splits into
//! exactly the tokens FTS5 would make, with the same byte offsets. The tables
//! in `tables.rs` are generated from the SQLite amalgamation the
//! workspace builds (`libsqlite3-sys`'s bundled `sqlite3.c`) by
//! `scripts/gen_unicode61_tables.py`, passing the output path
//! and the locked `libsqlite3-sys` amalgamation path; regenerate them when that
//! SQLite moves, and the differential tests below say whether anything changed.

mod tables;

use self::tables::{
    CATEGORY_BLOCKS, CATEGORY_DATA, CATEGORY_MAP, DIACRITIC_BASE, DIACRITIC_KEYS, FOLD_OFFSETS,
    FOLD_RULES,
};

/// One token: its folded text and where it came from in the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    /// Byte offset of its first character.
    pub start: usize,
    /// Byte offset just past its last character.
    pub end: usize,
}

/// Category indices `unicode61` treats as token characters by default:
/// `L*` (5 to 9, and 30 for the paired upper/lower ranges), `N*` (13 to
/// 15), `Co` (31), and 0, which the category parser always sets (code
/// points the tables do not cover).
const TOKEN_CATEGORIES: u32 = (1 << 0)
    | (1 << 5)
    | (1 << 6)
    | (1 << 7)
    | (1 << 8)
    | (1 << 9)
    | (1 << 30)
    | (1 << 13)
    | (1 << 14)
    | (1 << 15)
    | (1 << 31);

/// The SQLite version whose tables this tokenizer carries.
pub fn tables_sqlite_version() -> &'static str {
    tables::SQLITE_VERSION
}

/// Split `text` into tokens.
pub fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    for_each_token(text, |folded, start, end| {
        tokens.push(Token {
            text: folded.to_owned(),
            start,
            end,
        });
    });
    tokens
}

/// Call `f` with each token of `text` in order: its folded text and its
/// byte range. One buffer serves every token, so this allocates nothing
/// per token, unlike [`tokenize`].
pub fn for_each_token(text: &str, mut f: impl FnMut(&str, usize, usize)) {
    let mut folded = String::new();
    let mut chars = text.char_indices().peekable();
    // Skip separators up to the first character that starts a token.
    while let Some((start, first)) = chars.find(|(_, c)| starts_token(*c)) {
        folded.clear();
        push_folded(&mut folded, first);
        let mut end = start + first.len_utf8();
        while let Some(&(at, c)) = chars.peek() {
            if !continues_token(c) {
                break;
            }
            push_folded(&mut folded, c);
            end = at + c.len_utf8();
            chars.next();
        }
        f(&folded, start, end);
    }
}

/// Whether `c` can begin a token.
fn starts_token(c: char) -> bool {
    let code = u32::from(c);
    if code < 128 {
        return ascii_token_char(code);
    }
    is_token_category(code)
}

/// Whether `c` can continue a token: any token character, or a combining
/// diacritic, which extends a token but never starts one.
fn continues_token(c: char) -> bool {
    let code = u32::from(c);
    if code < 128 {
        return ascii_token_char(code);
    }
    is_token_category(code) || is_diacritic(code)
}

fn ascii_token_char(code: u32) -> bool {
    // Code point 0 is never a token character (`sqlite3Fts5UnicodeAscii`).
    code != 0 && is_token_category(code)
}

fn is_token_category(code: u32) -> bool {
    TOKEN_CATEGORIES & (1 << category(code)) != 0
}

fn push_folded(out: &mut String, c: char) {
    let code = u32::from(c);
    if code < 128 {
        out.push(c.to_ascii_lowercase());
        return;
    }
    let folded = fold(code, true);
    // Folding a lone diacritic to nothing drops it.
    if folded != 0 {
        if let Some(c) = char::from_u32(folded) {
            out.push(c);
        }
    }
}

/// `sqlite3Fts5UnicodeCategory`: the category index of `code`.
fn category(code: u32) -> u32 {
    if code >= 1 << 20 {
        return 0;
    }
    let mut lo = usize::from(CATEGORY_BLOCKS[(code >> 16) as usize]);
    let mut hi = usize::from(CATEGORY_BLOCKS[1 + (code >> 16) as usize]);
    let key = (code & 0xFFFF) as u16;
    let mut found: Option<usize> = None;
    while hi > lo {
        let test = (hi + lo) / 2;
        if key >= CATEGORY_MAP[test] {
            found = Some(test);
            lo = test + 1;
        } else {
            hi = test;
        }
    }
    let Some(at) = found else { return 0 };
    let start = u32::from(CATEGORY_MAP[at]);
    let data = u32::from(CATEGORY_DATA[at]);
    if u32::from(key) >= start + (data >> 5) {
        return 0;
    }
    match data & 0x1F {
        // A range alternating upper and lower case.
        30 if (u32::from(key) - start) & 1 == 1 => 5,
        30 => 9,
        other => other,
    }
}

/// `sqlite3Fts5UnicodeIsdiacritic`.
fn is_diacritic(code: u32) -> bool {
    const MASK0: u32 = 0x0802_9FDF;
    const MASK1: u32 = 0x0003_61F8;
    if !(768..=817).contains(&code) {
        return false;
    }
    if code < 768 + 32 {
        MASK0 & (1 << (code - 768)) != 0
    } else {
        MASK1 & (1 << (code - 768 - 32)) != 0
    }
}

/// `sqlite3Fts5UnicodeFold` for code points of 128 and above.
fn fold(code: u32, remove_diacritics: bool) -> u32 {
    if code < 65536 {
        let mut found = 0;
        let (mut lo, mut hi) = (0i64, FOLD_RULES.len() as i64 - 1);
        while hi >= lo {
            let test = ((hi + lo) / 2) as usize;
            if code >= u32::from(FOLD_RULES[test].0) {
                found = test;
                lo = test as i64 + 1;
            } else {
                hi = test as i64 - 1;
            }
        }
        let (first, flags, range) = FOLD_RULES[found];
        let (first, flags) = (u32::from(first), u32::from(flags));
        let mut folded = code;
        if code < first + u32::from(range) && 0 == (1 & flags & (first ^ code)) {
            folded = (code + u32::from(FOLD_OFFSETS[(flags >> 1) as usize])) & 0xFFFF;
        }
        if remove_diacritics {
            folded = remove_diacritic(folded);
        }
        return folded;
    }
    if (66560..66600).contains(&code) {
        return code + 40;
    }
    code
}

/// `fts5_remove_diacritic` in its simple mode.
fn remove_diacritic(code: u32) -> u32 {
    let key = (code << 3) | 7;
    let mut found = 0;
    let (mut lo, mut hi) = (0i64, DIACRITIC_KEYS.len() as i64 - 1);
    while hi >= lo {
        let test = ((hi + lo) / 2) as usize;
        if key >= u32::from(DIACRITIC_KEYS[test]) {
            found = test;
            lo = test as i64 + 1;
        } else {
            hi = test as i64 - 1;
        }
    }
    let base = DIACRITIC_BASE[found];
    // The high bit marks a mapping only the complex mode applies.
    if base & 0x80 != 0 {
        return code;
    }
    let entry = u32::from(DIACRITIC_KEYS[found]);
    if code > (entry >> 3) + (entry & 7) {
        code
    } else {
        u32::from(base & 0x7F)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};

    fn texts(input: &str) -> Vec<String> {
        tokenize(input).into_iter().map(|t| t.text).collect()
    }

    #[test]
    fn ascii_splits_on_everything_but_letters_and_digits() {
        assert_eq!(
            texts("memory_tags are useful!"),
            ["memory", "tags", "are", "useful"]
        );
        assert_eq!(texts("v2.0-rc1"), ["v2", "0", "rc1"]);
        assert!(texts("  ?!.,  ").is_empty());
    }

    #[test]
    fn case_folds_and_diacritics_go() {
        assert_eq!(texts("Café NAÏVE Résumé"), ["cafe", "naive", "resume"]);
        assert_eq!(texts("ÆSIR Straße"), ["æsir", "straße"]);
        assert_eq!(texts("ΑΘΗΝΑ"), ["αθηνα"]);
    }

    #[test]
    fn a_combining_mark_extends_a_token_but_never_starts_one() {
        // "e" then U+0301 COMBINING ACUTE ACCENT, which folds away.
        assert_eq!(texts("cafe\u{301} \u{301}x"), ["cafe", "x"]);
    }

    #[test]
    fn offsets_are_byte_offsets_into_the_input() {
        let tokens = tokenize("héllo wörld");
        assert_eq!((tokens[0].start, tokens[0].end), (0, 6));
        assert_eq!((tokens[1].start, tokens[1].end), (7, 13));
        assert_eq!(&"héllo wörld"[7..13], "wörld");
    }

    #[test]
    fn cjk_runs_are_single_tokens() {
        assert_eq!(texts("日本語 テスト"), ["日本語", "テスト"]);
    }

    #[test]
    fn the_tables_record_their_sqlite() {
        assert!(tables_sqlite_version().starts_with("3."));
    }

    /// The tokens FTS5 itself makes of each text, in order: the oracle.
    fn fts5_terms(texts: &[String]) -> Vec<Vec<String>> {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE VIRTUAL TABLE t USING fts5(x, tokenize='unicode61');
             CREATE VIRTUAL TABLE v USING fts5vocab(t, 'instance');",
        )
        .unwrap();
        for (i, text) in texts.iter().enumerate() {
            db.execute(
                "INSERT INTO t(rowid, x) VALUES (?1, ?2)",
                params![i as i64 + 1, text],
            )
            .unwrap();
        }
        let mut out = vec![Vec::new(); texts.len()];
        let mut q = db
            .prepare("SELECT doc, term FROM v ORDER BY doc, \"offset\"")
            .unwrap();
        let rows = q
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .unwrap();
        for row in rows {
            let (doc, term) = row.unwrap();
            out[doc as usize - 1].push(term);
        }
        out
    }

    /// The texts, built once: every code point alone between two letters, and a corpus of
    /// words as a node's memories hold them.
    fn oracle_texts() -> Vec<String> {
        // U+FFFE and U+FFFF are the one known gap: SQLite's UTF-8 reader turns them into
        // U+FFFD, a separator, while this port (like the engine crate it came from)
        // keeps them as token characters. Kept as it was so search is unchanged.
        let mut texts: Vec<String> = (0u32..0x30000)
            .filter(|c| !matches!(c, 0xFFFE | 0xFFFF))
            .filter_map(char::from_u32)
            .map(|c| format!("a{c}b {c}"))
            .collect();
        texts.extend(
            [
                "memory_tags are useful! v2.0-rc1",
                "Café NAÏVE Résumé ÆSIR Straße ΑΘΗΝΑ",
                "cafe\u{301} \u{301}x user's don't memory_tags",
                "日本語 テスト 2026-12-19 déjà vu coöperate façade über",
                "[\"rusty_mux\", \"Hive\"] {\"k\": 1.5}",
            ]
            .map(String::from),
        );
        texts
    }

    /// Every code point, alone between two letters, and a corpus of words as a
    /// node's memories hold them: our tokens equal FTS5's.
    #[test]
    fn tokens_match_fts5_for_every_code_point_and_a_corpus() {
        let texts = oracle_texts();
        let expected = fts5_terms(&texts);
        let differ: Vec<&String> = texts
            .iter()
            .zip(expected)
            .filter(|(text, want)| {
                let got: Vec<String> = tokenize(text).into_iter().map(|t| t.text).collect();
                &got != want
            })
            .map(|(text, _)| text)
            .collect();
        assert!(differ.is_empty(), "differ from FTS5: {differ:?}");
    }

    /// Our byte offsets are FTS5's. `highlight()` marks each match at the byte range the
    /// tokenizer reported, so marking our ranges in the text must give the same string.
    #[test]
    fn byte_offsets_match_fts5_highlight_for_every_code_point_and_a_corpus() {
        let texts = oracle_texts();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE VIRTUAL TABLE t USING fts5(x, tokenize='unicode61');")
            .unwrap();
        let mut insert = db
            .prepare("INSERT INTO t(rowid, x) VALUES (?1, ?2)")
            .unwrap();
        for (i, text) in texts.iter().enumerate() {
            insert.execute(params![i as i64 + 1, text]).unwrap();
        }
        let mut mark = db
            .prepare(
                "SELECT highlight(t, 0, char(1), char(2)) FROM t WHERE t MATCH ?1 AND rowid = ?2",
            )
            .unwrap();
        let mut differ = Vec::new();
        for (i, text) in texts.iter().enumerate() {
            let tokens = tokenize(text);
            // An empty MATCH is a syntax error; and `highlight()` hands back a C string, so
            // a NUL cuts its output short (an oracle limit, not an offset difference).
            if tokens.is_empty() || text.contains('\0') {
                continue;
            }
            let mut ours = String::new();
            let mut at = 0;
            for t in &tokens {
                ours.push_str(&text[at..t.start]);
                ours.push('\u{1}');
                ours.push_str(&text[t.start..t.end]);
                ours.push('\u{2}');
                at = t.end;
            }
            ours.push_str(&text[at..]);
            let query = tokens
                .iter()
                .map(|t| format!("\"{}\"", t.text))
                .collect::<Vec<_>>()
                .join(" OR ");
            let theirs: String = mark
                .query_row(params![query, i as i64 + 1], |r| r.get(0))
                .unwrap();
            if ours != theirs {
                differ.push((text.clone(), ours, theirs));
            }
        }
        assert!(
            differ.is_empty(),
            "offsets differ from FTS5: {:?}",
            &differ[..differ.len().min(5)]
        );
    }
}
