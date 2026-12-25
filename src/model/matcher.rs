// SPDX-License-Identifier: GPL-3.0-or-later
// Logic for checking if tasks match search queries.
//
// This file implements a lexer and recursive-descent parser to support boolean
// search expressions with implicit AND, explicit OR (|), NOT (-), and grouping
// with parentheses.
//
// Syntax:
//   A B       -> A AND B
//   A | B     -> A OR B
//   -A        -> NOT A
//   (A | B) C -> (A OR B) AND C
//   "foo bar" -> Exact phrase match
//
// Each term is compiled once against the lexicon in `Query::new`; evaluation
// then handles specific filters (e.g. #tag, @date, is:done) and substring matching.

use crate::model::item::{Task, TaskStatus};
use chrono::NaiveDate;
use unicode_normalization::UnicodeNormalization;

/// A search term compiled once at query-parse time, so per-task matching never
/// re-lowercases it or re-scans it against the lexicon.
#[derive(Debug, Clone)]
struct CompiledTerm {
    /// Lowercased, unquoted term; used for the text fallback and for
    /// fall-through when a typed filter fails to parse.
    lower: String,
    /// Location filter (`@@loc` or `loc:loc`).
    loc_query: Option<String>,
    /// Duration filter (`~30m`, `~<1h`); a `None` target means the value
    /// failed to parse and the term falls through to text search.
    duration: Option<(Op, Option<u32>)>,
    /// Priority filter (`!1`, `!<3`).
    priority: Option<(Op, u8)>,
    /// Start date filter (`^monday`, `start:monday`); a `None` date means the
    /// value failed to parse and the term falls through.
    start: Option<(Op, Option<NaiveDate>, bool)>,
    /// Due date filter (`@tomorrow`, `due:tomorrow`).
    due: Option<(Op, Option<NaiveDate>, bool)>,
    /// Tag filter (`#tag`).
    tag_query: Option<String>,
    /// Collection filter (`col:name`); matched against the task's collection
    /// name or href.
    col_query: Option<String>,
    /// Status filter (`is:done`, ...).
    status: Option<StatusFilter>,
    /// Presence filter (`has:url`, `has:desc`, ...).
    presence: Option<PresenceFilter>,
    /// Nearby filter (`near:`, `near:500m`, `near:2km`); the inner `None`
    /// means the radius failed to parse and the term falls through to text
    /// search, like the other typed filters.
    near: Option<Option<u32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusFilter {
    Done,
    InProcess,
    Active,
    Ready,
    Note,
    Page,
    Flat,
    Permanent,
    Canceled,
    Pinned,
    Recurrent,
    Archived,
}

/// Presence filters (`has:url`, `has:desc`, ...): the task itself carries the
/// field. Unlike tag/location filters these are never evaluated against
/// ancestors — search results already include ancestor context, and walking up
/// the tree would make e.g. every descendant match `has:parent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PresenceFilter {
    Url,
    Desc,
    Reminder,
    Due,
    Start,
    Dep,
    Time,
    Subtasks,
    Parent,
}

/// Raw (uncompiled) syntax tree produced by the parser.
#[derive(Debug, Clone)]
enum RawExpr {
    Term(String),
    And(Box<RawExpr>, Box<RawExpr>),
    Or(Box<RawExpr>, Box<RawExpr>),
    Not(Box<RawExpr>),
}

/// Compiled syntax tree evaluated against tasks.
#[derive(Debug, Clone)]
enum SearchExpr {
    Term(CompiledTerm),
    And(Box<SearchExpr>, Box<SearchExpr>),
    Or(Box<SearchExpr>, Box<SearchExpr>),
    Not(Box<SearchExpr>),
}

pub struct Query {
    expr: SearchExpr,
    /// Accent-folded collection name per href, used by the `col:` filter.
    col_names: std::collections::HashMap<String, String>,
    /// Whether the query contains a `-` (NOT) operator anywhere. Callers use
    /// this to decide whether subtree expansion must respect per-task matches
    /// (so a negation can actually exclude descendants of a matching node).
    has_negation: bool,
    /// Device position and location coordinates for the `near:` filter.
    geo: GeoContext,
}

/// Geospatial context for the `near:` search filter: the device's current
/// position and the location-name -> coordinates map (from location aliases).
#[derive(Debug, Clone, Default)]
pub struct GeoContext {
    pub position: Option<(f64, f64)>,
    pub coords: std::collections::HashMap<String, (f64, f64)>,
}

/// Build a regex fragment for one search-term character that also matches
/// every character folding to the same accent-stripped letter, so highlighting
/// follows accent-insensitive matches (searching "melodie" highlights
/// "Mélodie", and vice versa).
fn highlight_char_pattern(c: char, cache: &mut std::collections::HashMap<char, String>) -> String {
    if let Some(p) = cache.get(&c) {
        return p.clone();
    }
    let folded = fold_accents(&c.to_string());
    let mut variants: Vec<char> = vec![c];
    if folded.chars().count() == 1 {
        // Scan ASCII + precomposed Latin ranges for characters folding to the
        // same letter (the pattern is compiled with (?i), so case is covered).
        for x in ('\u{0041}'..='\u{024F}').chain('\u{1E00}'..='\u{1EFF}') {
            if x != c && fold_accents(&x.to_string()) == folded {
                variants.push(x);
            }
        }
    }
    let pattern = if variants.len() <= 1 {
        regex::escape(&c.to_string())
    } else {
        let mut class = String::from("[");
        for v in variants {
            class.push_str(&regex::escape(&v.to_string()));
        }
        class.push(']');
        class
    };
    cache.insert(c, pattern.clone());
    pattern
}

pub fn extract_highlight_terms(query: &str) -> Vec<String> {
    let tokens = tokenize_query(query);
    let mut terms = Vec::new();
    let mut char_cache = std::collections::HashMap::new();
    let lex_guard = crate::model::parser::LEXICON.read().unwrap();
    for t in tokens {
        if let Token::Text(s) = t {
            let lower = s.to_lowercase();
            if lower.starts_with("is:")
                || lex_guard
                    .search_near_prefix
                    .iter()
                    .any(|p| !p.is_empty() && lower.starts_with(p.as_str()))
                || lex_guard.search_is_done.contains(&lower)
                || lex_guard.search_is_active.contains(&lower)
                || lex_guard.search_is_started.contains(&lower)
                || lex_guard.search_is_ongoing.contains(&lower)
                || lex_guard.search_is_ready.contains(&lower)
                || lex_guard.search_is_blocked.contains(&lower)
                || lex_guard.search_is_note.contains(&lower)
                || lex_guard.search_is_page.contains(&lower)
                || lex_guard.search_is_flat.contains(&lower)
                || lex_guard.search_is_permanent.contains(&lower)
                || lex_guard.search_is_canceled.contains(&lower)
                || lex_guard.search_is_recurrent.contains(&lower)
                || lex_guard.search_is_archived.contains(&lower)
                || lex_guard
                    .search_has_prefix
                    .iter()
                    .any(|p| !p.is_empty() && lower.starts_with(p.as_str()))
            {
                continue;
            }

            let mut clean_term = s.as_str();
            if let Some((_, _, rem_original)) = lex_guard.extract_prefix(&s, &lower) {
                clean_term = rem_original;
            } else if let Some(stripped) = s.strip_prefix('#') {
                clean_term = stripped;
            } else if let Some(stripped) = s.strip_prefix("@@") {
                clean_term = stripped;
            } else if let Some(stripped) = s.strip_prefix('-') {
                clean_term = stripped;
            } else if let Some(stripped) = s.strip_prefix('!') {
                clean_term = stripped;
            } else if let Some(stripped) = s.strip_prefix('~') {
                clean_term = stripped;
            }

            let clean_term = crate::model::parser::strip_quotes(clean_term);
            let clean_term = clean_term.trim();
            if !clean_term.is_empty() {
                let mut pattern = String::new();
                for c in clean_term.chars() {
                    pattern.push_str(&highlight_char_pattern(c, &mut char_cache));
                }
                terms.push(pattern);
            }
        }
    }
    terms
}

impl Query {
    pub fn new(
        query: &str,
        lex: &crate::model::parser::ParserLexicon,
        calendars: &[crate::model::CalendarListEntry],
    ) -> Self {
        let tokens = tokenize_query(query);
        let mut parser = Parser::new(tokens);
        let raw = parser.parse();
        let has_negation = raw_has_negation(&raw);
        let col_names = calendars
            .iter()
            .map(|c| (c.href.clone(), fold_accents(&c.name)))
            .collect();
        Self {
            expr: compile_expr(raw, lex),
            col_names,
            has_negation,
            geo: GeoContext::default(),
        }
    }

    /// Attaches the geospatial context used by the `near:` filter.
    pub fn with_geo(mut self, geo: GeoContext) -> Self {
        self.geo = geo;
        self
    }

    pub fn matches(&self, task: &Task, store: &crate::store::TaskStore) -> bool {
        self.expr.matches(task, store, &self.col_names, &self.geo)
    }

    /// Whether the query contains a `-` (NOT) operator anywhere in its tree.
    pub fn has_negation(&self) -> bool {
        self.has_negation
    }
}

fn raw_has_negation(e: &RawExpr) -> bool {
    match e {
        RawExpr::Term(_) => false,
        RawExpr::And(a, b) => raw_has_negation(a) || raw_has_negation(b),
        RawExpr::Or(a, b) => raw_has_negation(a) || raw_has_negation(b),
        RawExpr::Not(_) => true,
    }
}

impl SearchExpr {
    fn matches(
        &self,
        task: &Task,
        store: &crate::store::TaskStore,
        col_names: &std::collections::HashMap<String, String>,
        geo: &GeoContext,
    ) -> bool {
        match self {
            SearchExpr::Term(t) => t.match_task(task, store, col_names, geo),
            SearchExpr::And(a, b) => {
                a.matches(task, store, col_names, geo) && b.matches(task, store, col_names, geo)
            }
            SearchExpr::Or(a, b) => {
                a.matches(task, store, col_names, geo) || b.matches(task, store, col_names, geo)
            }
            SearchExpr::Not(a) => !a.matches(task, store, col_names, geo),
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
enum Token {
    Text(String),
    Or,
    LParen,
    RParen,
    NotPrefix, // The '-' character meaning NOT
}

/// Tokenizes the input string into a stream of tokens for the parser.
/// Handles quoted strings, parentheses, pipe operators, and the minus/NOT operator.
fn tokenize_query(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();

    while let Some(&c) = chars.peek() {
        match c {
            ' ' | '\t' => {
                chars.next();
            } // Skip whitespace
            '(' => {
                tokens.push(Token::LParen);
                chars.next();
            }
            ')' => {
                tokens.push(Token::RParen);
                chars.next();
            }
            '|' => {
                tokens.push(Token::Or);
                chars.next();
            }
            '-' => {
                // A `-` at the start of a token is the NOT operator when attached to
                // what follows ("-A", "-5", "-("); a bare "-" (before whitespace, a
                // closing paren, a pipe, or end of input) is literal text.
                chars.next(); // Consume '-'
                if let Some(&next_c) = chars.peek() {
                    if next_c.is_whitespace() || next_c == ')' || next_c == '|' {
                        tokens.push(Token::Text("-".to_string()));
                    } else {
                        tokens.push(Token::NotPrefix);
                    }
                } else {
                    tokens.push(Token::Text("-".to_string()));
                }
            }
            _ => {
                // Read text/term
                let mut term = String::new();
                let mut in_quote = false;
                let mut escaped = false; // Track escape state

                while let Some(&c) = chars.peek() {
                    if escaped {
                        // Previous char was backslash, take this one literally
                        term.push(c);
                        chars.next();
                        escaped = false;
                    } else if c == '\\' {
                        // Start escape
                        chars.next(); // Consume backslash
                        escaped = true;
                        // Handle trailing backslash case
                        if chars.peek().is_none() {
                            term.push('\\');
                        }
                    } else if c == '"' {
                        in_quote = !in_quote;
                        term.push(c);
                        chars.next();
                    } else if !in_quote && (c == ' ' || c == '(' || c == ')' || c == '|') {
                        break;
                    } else {
                        term.push(c);
                        chars.next();
                    }
                }

                if !term.is_empty() {
                    tokens.push(Token::Text(term));
                }
            }
        }
    }

    tokens
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn parse(&mut self) -> RawExpr {
        if self.tokens.is_empty() {
            return RawExpr::Term("".to_string());
        }
        self.parse_or()
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn advance(&mut self) {
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
    }

    // OR has lowest precedence
    fn parse_or(&mut self) -> RawExpr {
        let mut left = self.parse_and();

        while let Some(Token::Or) = self.peek() {
            self.advance();
            let right = self.parse_and();
            left = RawExpr::Or(Box::new(left), Box::new(right));
        }
        left
    }

    // Implicit AND handles sequences of terms
    fn parse_and(&mut self) -> RawExpr {
        let mut left = self.parse_unary();

        while let Some(token) = self.peek() {
            if matches!(token, Token::Or | Token::RParen) {
                break;
            }
            // Implicit AND between adjacent tokens
            let right = self.parse_unary();
            left = RawExpr::And(Box::new(left), Box::new(right));
        }
        left
    }

    // NOT operator
    fn parse_unary(&mut self) -> RawExpr {
        if let Some(Token::NotPrefix) = self.peek() {
            self.advance();
            let expr = self.parse_primary();
            return RawExpr::Not(Box::new(expr));
        }
        self.parse_primary()
    }

    // Terms or Grouping
    fn parse_primary(&mut self) -> RawExpr {
        match self.peek() {
            Some(Token::LParen) => {
                self.advance();
                let expr = self.parse_or();
                if let Some(Token::RParen) = self.peek() {
                    self.advance();
                }
                expr
            }
            Some(Token::Text(t)) => {
                let term = t.clone();
                self.advance();
                RawExpr::Term(term)
            }
            _ => RawExpr::Term("".to_string()), // Fallback
        }
    }
}

/// Fold a string for case- and accent-insensitive comparison: lowercase, NFD
/// decompose, drop combining marks, and map the few Latin letters that have
/// no decomposition (ø→o, ß→ss, æ→ae, ...). So "melodie" matches "Mélodie"
/// and "strasse" matches "Straße".
pub fn fold_accents(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.to_lowercase().nfd() {
        match c {
            // Combining diacritical marks (incl. the extended combining blocks)
            '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20F0}'
            | '\u{FE20}'..='\u{FE2F}' => {}
            // Latin letters without an NFD decomposition
            'ø' => out.push('o'),
            'đ' | 'ð' => out.push('d'),
            'ł' => out.push('l'),
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'þ' => out.push_str("th"),
            'ħ' => out.push('h'),
            'ŋ' => out.push('n'),
            'ı' => out.push('i'),
            'ŧ' => out.push('t'),
            _ => out.push(c),
        }
    }
    out
}

pub fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if haystack.is_ascii() && needle_lower.is_ascii() {
        if h.len() < n.len() {
            return false;
        }
        for i in 0..=(h.len() - n.len()) {
            if h[i..i + n.len()].eq_ignore_ascii_case(n) {
                return true;
            }
        }
        return false;
    }
    fold_accents(haystack).contains(&fold_accents(needle_lower))
}

pub fn starts_with_ignore_case(haystack: &str, prefix_lower: &str) -> bool {
    if prefix_lower.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    let p = prefix_lower.as_bytes();
    if haystack.is_ascii() && prefix_lower.is_ascii() {
        if h.len() < p.len() {
            return false;
        }
        return h[..p.len()].eq_ignore_ascii_case(p);
    }
    fold_accents(haystack).starts_with(&fold_accents(prefix_lower))
}

/// Split a leading comparison operator (`<=`, `>=`, `<`, `>`) off `s`,
/// defaulting to equality.
fn split_op(s: &str) -> (Op, &str) {
    if let Some(v) = s.strip_prefix("<=") {
        (Op::Le, v)
    } else if let Some(v) = s.strip_prefix(">=") {
        (Op::Ge, v)
    } else if let Some(v) = s.strip_prefix('<') {
        (Op::Lt, v)
    } else if let Some(v) = s.strip_prefix('>') {
        (Op::Gt, v)
    } else {
        (Op::Eq, s)
    }
}

/// Compile a raw search term once so per-task matching never re-lowercases it
/// or re-scans it against the lexicon.
fn compile_term(part: &str, lex: &crate::model::parser::ParserLexicon) -> CompiledTerm {
    // Trim whitespace and strip surrounding quotes for quoted phrases.
    // We do this to support searches like "exact phrase" or tag:"my tag".
    let part = part.trim();
    let part_unquoted = if part.starts_with('"') && part.ends_with('"') && part.len() >= 2 {
        &part[1..part.len() - 1]
    } else {
        part
    };
    let lower = part_unquoted.to_lowercase();

    let extracted = lex.extract_prefix(part_unquoted, &lower);
    let rem = extracted.map(|(_, r, _)| r).unwrap_or(lower.as_str());
    let pref = extracted.map(|(p, _, _)| p);

    // --- Location Filter (@@loc or loc:loc) ---
    let loc_query =
        if lower.starts_with("@@") || pref == Some(crate::model::parser::PrefixToken::Loc) {
            Some(if lower.starts_with("@@") {
                lower.trim_start_matches('@').to_string()
            } else {
                rem.to_string()
            })
        } else {
            None
        };

    // --- Duration Filter (~30m, ~<1h, ~>2h) ---
    let duration =
        if lower.starts_with('~') || pref == Some(crate::model::parser::PrefixToken::Duration) {
            let content = if lower.starts_with('~') {
                lower.strip_prefix('~').unwrap()
            } else {
                rem
            };
            let (op, val_str) = if let Some(stripped) = content.strip_prefix('=') {
                (Op::Eq, stripped)
            } else {
                split_op(content)
            };
            Some((
                op,
                crate::model::parser::parse_duration_with_lex(val_str, lex),
            ))
        } else {
            None
        };

    // --- Priority Filter (!1, !<3) ---
    let priority = if let Some(stripped) = lower.strip_prefix('!') {
        let (op, val_str) = split_op(stripped);
        val_str.parse::<u8>().ok().map(|v| (op, v))
    } else {
        None
    };

    // --- Date Filters (@due, ^start) ---
    let compile_date = |target_pref: crate::model::parser::PrefixToken,
                        prefix_char: char|
     -> Option<(Op, Option<NaiveDate>, bool)> {
        if pref != Some(target_pref) && !lower.starts_with(prefix_char) {
            return None;
        }
        let raw_val = if pref == Some(target_pref) {
            rem
        } else {
            lower.strip_prefix(prefix_char).unwrap_or("")
        };
        let (val_str_full, include_none) = if let Some(stripped) = raw_val.strip_suffix('!') {
            (stripped, true)
        } else {
            (raw_val, false)
        };
        let (op, date_str) = split_op(val_str_full);
        let target = crate::model::parser::parse_smart_date_with_lex(date_str, lex)
            .map(|d| d.to_date_naive());
        Some((op, target, include_none))
    };
    let start = compile_date(crate::model::parser::PrefixToken::Start, '^');
    let due = compile_date(crate::model::parser::PrefixToken::Due, '@');

    // --- Tag Filter ---
    let tag_query = lower.strip_prefix('#').map(str::to_string);

    // --- Collection Filter (col:name) ---
    let col_query = if pref == Some(crate::model::parser::PrefixToken::Collection) {
        Some(rem.to_string())
    } else {
        None
    };

    // --- Status Filters ---
    let status = if lower == "is:done" || lex.search_is_done.contains(&lower) {
        Some(StatusFilter::Done)
    } else if lower == "is:started"
        || lower == "is:ongoing"
        || lex.search_is_started.contains(&lower)
        || lex.search_is_ongoing.contains(&lower)
    {
        Some(StatusFilter::InProcess)
    } else if lower == "is:active" || lex.search_is_active.contains(&lower) {
        Some(StatusFilter::Active)
    } else if lower == "is:ready"
        || lower == "is:blocked"
        || lex.search_is_ready.contains(&lower)
        || lex.search_is_blocked.contains(&lower)
    {
        Some(StatusFilter::Ready)
    } else if lower == "is:note" || lex.search_is_note.contains(&lower) {
        Some(StatusFilter::Note)
    } else if lower == "is:page" || lower == "is:journal" || lex.search_is_page.contains(&lower) {
        Some(StatusFilter::Page)
    } else if lower == "is:flat" || lower == "is:doc" || lex.search_is_flat.contains(&lower) {
        Some(StatusFilter::Flat)
    } else if lower == "is:permanent" || lex.search_is_permanent.contains(&lower) {
        Some(StatusFilter::Permanent)
    } else if lower == "is:canceled"
        || lower == "is:cancelled"
        || lex.search_is_canceled.contains(&lower)
    {
        Some(StatusFilter::Canceled)
    } else if lower == "is:recurrent" || lex.search_is_recurrent.contains(&lower) {
        Some(StatusFilter::Recurrent)
    } else if lex.exact.get(&lower) == Some(&crate::model::parser::ExactToken::IsPinned) {
        Some(StatusFilter::Pinned)
    } else if lower == "is:archived" || lex.search_is_archived.contains(&lower) {
        Some(StatusFilter::Archived)
    } else {
        None
    };

    // --- Presence Filters (has:url, has:desc, ...) ---
    // Each list holds full terms (e.g. "has:url"); the hardcoded canonical
    // English term is also accepted so localized overrides never disable it.
    let has = |canonical: &str, list: &[String]| lower == canonical || list.contains(&lower);
    let presence = if has("has:url", &lex.search_has_url) || lower == "is:url" {
        Some(PresenceFilter::Url)
    } else if has("has:desc", &lex.search_has_desc) {
        Some(PresenceFilter::Desc)
    } else if has("has:rem", &lex.search_has_reminder) {
        Some(PresenceFilter::Reminder)
    } else if has("has:due", &lex.search_has_due) {
        Some(PresenceFilter::Due)
    } else if has("has:start", &lex.search_has_start) {
        Some(PresenceFilter::Start)
    } else if has("has:dep", &lex.search_has_dep) {
        Some(PresenceFilter::Dep)
    } else if has("has:spent", &lex.search_has_time) {
        Some(PresenceFilter::Time)
    } else if has("has:subtasks", &lex.search_has_subtasks) {
        Some(PresenceFilter::Subtasks)
    } else if has("has:parent", &lex.search_has_parent) {
        Some(PresenceFilter::Parent)
    } else {
        None
    };

    // --- Nearby Filter (near:, near:500m, near:2km) ---
    // Bare prefix uses the default radius; an unparseable radius falls
    // through to text search like the other typed filters. The prefix is
    // localized through the lexicon like the other search operators.
    let near = lex.search_near_prefix.iter().find_map(|p| {
        lower.strip_prefix(p.as_str()).map(|content| {
            if content.is_empty() {
                Some(DEFAULT_NEAR_RADIUS_M)
            } else {
                parse_distance_m(content)
            }
        })
    });

    CompiledTerm {
        lower,
        loc_query,
        duration,
        priority,
        start,
        due,
        tag_query,
        col_query,
        status,
        presence,
        near,
    }
}

/// Default radius for a bare `near:` filter (5 km): "isn't too far".
const DEFAULT_NEAR_RADIUS_M: u32 = 5000;

/// Parses a distance as meters: `500`, `500m`, `2km`, `1.5km`.
fn parse_distance_m(s: &str) -> Option<u32> {
    let s = s.trim();
    let (num, multiplier) = if let Some(stripped) = s.strip_suffix("km") {
        (stripped, 1000.0)
    } else if let Some(stripped) = s.strip_suffix('m') {
        (stripped, 1.0)
    } else {
        (s, 1.0)
    };
    let value: f64 = num.trim().parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some((value * multiplier).round() as u32)
}

fn compile_expr(raw: RawExpr, lex: &crate::model::parser::ParserLexicon) -> SearchExpr {
    match raw {
        RawExpr::Term(s) => SearchExpr::Term(compile_term(&s, lex)),
        RawExpr::And(a, b) => SearchExpr::And(
            Box::new(compile_expr(*a, lex)),
            Box::new(compile_expr(*b, lex)),
        ),
        RawExpr::Or(a, b) => SearchExpr::Or(
            Box::new(compile_expr(*a, lex)),
            Box::new(compile_expr(*b, lex)),
        ),
        RawExpr::Not(a) => SearchExpr::Not(Box::new(compile_expr(*a, lex))),
    }
}

impl CompiledTerm {
    /// Evaluate the compiled term against a single task.
    fn match_task(
        &self,
        task: &Task,
        store: &crate::store::TaskStore,
        col_names: &std::collections::HashMap<String, String>,
        geo: &GeoContext,
    ) -> bool {
        if self.lower.is_empty() {
            return true;
        }

        // --- Location Filter (@@loc or loc:loc) ---
        if let Some(loc_query) = &self.loc_query {
            let is_match = |t: &Task| {
                t.locations
                    .iter()
                    .chain(t.transient_desc_locs.iter())
                    .any(|l| contains_ignore_case(l, loc_query))
            };
            return task.any_ancestor_matches(store, is_match);
        }

        // --- Nearby Filter (near:) ---
        // "Close or undefined": a task matches when any of its locations is
        // within the radius of the device position, or when none of its
        // locations has resolvable coordinates (distance unknown). When the
        // device position itself is unknown the filter is a no-op — every
        // distance is undefined.
        if let Some(radius) = &self.near
            && let Some(radius_m) = radius
        {
            let Some((plat, plon)) = geo.position else {
                return true;
            };
            let mut any_resolvable = false;
            for loc in task.locations.iter().chain(task.transient_desc_locs.iter()) {
                let coords = crate::model::parser::parse_geo_coords(loc)
                    .or_else(|| geo.coords.get(loc.as_str()).copied());
                if let Some((lat, lon)) = coords {
                    any_resolvable = true;
                    if crate::alarm_index::haversine_m(plat, plon, lat, lon) <= *radius_m as f64 {
                        return true;
                    }
                }
            }
            return !any_resolvable;
        }
        // Unparseable radius: fall through to text match

        // --- Duration Filter (~30m, ~<1h, ~>2h) ---
        if let Some((op, target)) = &self.duration
            && let Some(target) = target
        {
            let t_min = task.estimated_duration.unwrap_or(0);
            let t_max = task.estimated_duration_max.unwrap_or(t_min);

            if task.estimated_duration.is_none() {
                return false;
            }

            return match op {
                Op::Lt => t_min < *target,
                Op::Gt => t_max > *target,
                Op::Le => t_min <= *target,
                Op::Ge => t_max >= *target,
                Op::Eq => *target >= t_min && *target <= t_max,
            };
        }
        // Fall through to text match if parsing failed

        // --- Priority Filter (!1, !<3) ---
        if let Some((op, target)) = self.priority {
            let p = task.priority;
            return match op {
                Op::Lt => p < target,
                Op::Gt => p > target,
                Op::Le => p <= target,
                Op::Ge => p >= target,
                Op::Eq => p == target,
            };
        }

        // Start Date
        if let Some((op, target, include_none)) = &self.start
            && let Some(target) = target
        {
            return match task.dtstart.as_ref().map(|d| d.to_date_naive()) {
                Some(t_date) => match op {
                    Op::Lt => t_date < *target,
                    Op::Gt => t_date > *target,
                    Op::Le => t_date <= *target,
                    Op::Ge => t_date >= *target,
                    Op::Eq => t_date == *target,
                },
                None => *include_none,
            };
        }
        // Unparseable date: fall through

        // Due Date
        if let Some((op, target, include_none)) = &self.due
            && let Some(target) = target
        {
            return match task.due.as_ref().map(|d| d.to_date_naive()) {
                Some(t_date) => match op {
                    Op::Lt => t_date < *target,
                    Op::Gt => t_date > *target,
                    Op::Le => t_date <= *target,
                    Op::Ge => t_date >= *target,
                    Op::Eq => t_date == *target,
                },
                None => *include_none,
            };
        }

        // --- Tag Filter ---
        if let Some(tag_query) = &self.tag_query {
            let is_match = |t: &Task| {
                t.categories
                    .iter()
                    .chain(t.transient_desc_tags.iter())
                    .any(|c| contains_ignore_case(c, tag_query))
            };
            return task.any_ancestor_matches(store, is_match);
        }

        // --- Collection Filter (col:name) ---
        if let Some(col_query) = &self.col_query {
            // The name matches as a case- and accent-insensitive substring; the
            // href only as an exact match. A substring href match would hit the
            // account path shared by every remote collection (e.g. "trougnouf"
            // inside /trougnouf/<uuid>/), so col:<account> would match everything.
            let href_match = fold_accents(&task.calendar_href).trim_end_matches('/')
                == fold_accents(col_query).trim_end_matches('/');
            let name_match = col_names
                .get(&task.calendar_href)
                .is_some_and(|name| contains_ignore_case(name, col_query));
            return href_match || name_match;
        }

        // --- Presence Filters (has:...) ---
        // Evaluated on the task itself only, never via `any_ancestor_matches`:
        // result lists already carry ancestor context, and ancestor matching
        // here would make every descendant satisfy `has:parent`.
        if let Some(presence) = &self.presence {
            return match presence {
                PresenceFilter::Url => task.first_url().is_some(),
                PresenceFilter::Desc => !task.description.trim().is_empty(),
                PresenceFilter::Reminder => !task.alarms.is_empty() || !task.raw_alarms.is_empty(),
                PresenceFilter::Due => task.due.is_some(),
                PresenceFilter::Start => task.dtstart.is_some(),
                PresenceFilter::Dep => !task.dependencies.is_empty(),
                PresenceFilter::Time => {
                    task.time_spent_seconds > 0 || task.last_started_at.is_some()
                }
                PresenceFilter::Subtasks => store.children_index.contains_key(&task.uid),
                PresenceFilter::Parent => task.parent_uid.is_some(),
            };
        }

        // --- Status Filters ---
        if let Some(status) = self.status {
            return match status {
                StatusFilter::Done => task.status.is_done(),
                StatusFilter::InProcess => task.status == TaskStatus::InProcess,
                StatusFilter::Active => !task.status.is_done(),
                // "ready/blocked" states are computed transiently in store.filter()
                // but for simple text matching here we mostly ignore them or treat as valid.
                StatusFilter::Ready => true,
                // Notes only; pages are found via `is:page`.
                StatusFilter::Note => task.is_note && !task.is_journal,
                StatusFilter::Page => task.is_journal,
                StatusFilter::Flat => task.flat,
                StatusFilter::Permanent => task.permanent,
                StatusFilter::Canceled => task.status == TaskStatus::Cancelled,
                StatusFilter::Pinned => task.pinned,
                StatusFilter::Recurrent => task.rrule.is_some(),
                StatusFilter::Archived => task.archived,
            };
        }

        // --- Fallback: Text Search ---
        // Matches summary, description, categories, or location.
        let is_match = |t: &Task| {
            let summary_match = contains_ignore_case(&t.summary, &self.lower);
            let desc_match = contains_ignore_case(&t.description, &self.lower);
            let cat_match = t
                .categories
                .iter()
                .chain(t.transient_desc_tags.iter())
                .any(|c| contains_ignore_case(c, &self.lower));
            let loc_match = t
                .locations
                .iter()
                .chain(t.transient_desc_locs.iter())
                .any(|l| contains_ignore_case(l, &self.lower));

            summary_match || desc_match || cat_match || loc_match
        };
        task.any_ancestor_matches(store, is_match)
    }
}

impl Task {
    /// Checks if the task matches the given search query using boolean logic.
    /// Supports implicit AND, OR (|), NOT (-), and parentheses.
    pub fn matches_search_term(&self, query: &str, store: &crate::store::TaskStore) -> bool {
        if query.trim().is_empty() {
            return true;
        }

        let lex_guard = crate::model::parser::LEXICON.read().unwrap();
        // No calendar list here, so `col:` matches hrefs only; the store's
        // filter pipeline passes the real list for name matching.
        let q = Query::new(query, &lex_guard, &[]);
        q.matches(self, store)
    }

    /// Returns true if `self` or any ancestor (walking `parent_uid` upward,
    /// cycle-guarded) satisfies `matches`.
    fn any_ancestor_matches(
        &self,
        store: &crate::store::TaskStore,
        matches: impl Fn(&Task) -> bool,
    ) -> bool {
        if matches(self) {
            return true;
        }
        let mut curr = self.parent_uid.as_deref();
        let mut visited = std::collections::HashSet::new();
        while let Some(p_uid) = curr {
            if !visited.insert(p_uid) {
                break;
            }
            if let Some(p) = store.get_task_ref(p_uid) {
                if matches(p) {
                    return true;
                }
                curr = p.parent_uid.as_deref();
            } else {
                break;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::Query;
    use crate::model::item::Task;
    use std::collections::HashMap;

    #[test]
    fn test_basic_and_or_not() {
        let store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();
        let mut t = Task::new("Test", &aliases, None);
        t.summary = "Work today".to_string();
        t.description = "Finish the report".to_string();
        t.categories.push("work".to_string());
        t.categories.push("today".to_string());
        t.locations.push("home office".to_string());

        // Implicit AND (space)
        assert!(t.matches_search_term("work today", &store));

        // OR using |
        assert!(t.matches_search_term("urgent | work", &store));
        // The task location is "home office", which contains "home".
        // The OR expression should evaluate to true.
        assert!(t.matches_search_term("urgent | home", &store));
        assert!(!t.matches_search_term("urgent | beach", &store));

        // NOT prefix '-'
        assert!(!t.matches_search_term("-work", &store));
        assert!(t.matches_search_term("-beach", &store));

        // Grouping and NOT combined: (work OR urgent) AND NOT today -> false
        assert!(!t.matches_search_term("(work | urgent) -today", &store));
    }

    #[test]
    fn test_quotes_and_term() {
        let store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();
        let mut t = Task::new("Test", &aliases, None);
        t.summary = "Big task".to_string();

        // Exact quoted match
        assert!(t.matches_search_term("\"Big task\"", &store));

        // Partial term match
        assert!(t.matches_search_term("big", &store));

        // Non-matching quoted phrase
        assert!(!t.matches_search_term("\"small task\"", &store));
    }

    #[test]
    fn test_tag_and_location_filters() {
        let store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();
        let mut t = Task::new("Test", &aliases, None);
        t.categories.push("home".to_string());
        t.locations.push("Kitchen".to_string());

        // Tag filter using '#'
        assert!(t.matches_search_term("#home", &store));

        // Location filters: 'loc:' and '@@' prefixes should both work
        assert!(t.matches_search_term("loc:Kitchen", &store));
        assert!(t.matches_search_term("@@Kitchen", &store));
    }

    #[test]
    fn test_has_url_filter() {
        let store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();

        // Bare URL in the description
        let mut t = Task::new("Test", &aliases, None);
        t.summary = "Read the docs".to_string();
        t.description = "See https://example.com/docs for details".to_string();
        assert!(t.matches_search_term("has:url", &store));
        assert!(t.matches_search_term("is:url", &store));
        assert!(!t.matches_search_term("-has:url", &store));
        // Combines with other terms
        assert!(t.matches_search_term("has:url docs", &store));
        assert!(!t.matches_search_term("has:url garden", &store));

        // Markdown link in the description
        let mut t_md = Task::new("Test", &aliases, None);
        t_md.description = "[website](https://example.org)".to_string();
        assert!(t_md.matches_search_term("has:url", &store));

        // mailto: link in the description
        let mut t_mail = Task::new("Test", &aliases, None);
        t_mail.description = "Contact mailto:someone@example.org".to_string();
        assert!(t_mail.matches_search_term("has:url", &store));

        // Explicit URL property, no description link
        let mut t_prop = Task::new("Test", &aliases, None);
        t_prop.url = Some("https://example.net".to_string());
        assert!(t_prop.matches_search_term("has:url", &store));

        // No URL anywhere
        let mut t_plain = Task::new("Test", &aliases, None);
        t_plain.summary = "Plain task".to_string();
        t_plain.description = "Nothing to see here".to_string();
        assert!(!t_plain.matches_search_term("has:url", &store));
        assert!(t_plain.matches_search_term("-has:url", &store));
    }

    #[test]
    fn test_has_presence_filters() {
        let mut store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();
        let day =
            crate::model::DateType::AllDay(chrono::NaiveDate::from_ymd_opt(2026, 11, 3).unwrap());

        let mut t = Task::new("Full task", &aliases, None);
        t.uid = "full".to_string();
        t.description = "with details".to_string();
        t.raw_alarms.push("BEGIN:VALARM".to_string());
        t.due = Some(day.clone());
        t.dtstart = Some(day.clone());
        t.dependencies.push("other_uid".to_string());
        t.time_spent_seconds = 600;

        let mut child = Task::new("Child task", &aliases, None);
        child.uid = "child".to_string();
        child.parent_uid = Some("full".to_string());

        let mut grandchild = Task::new("Grandchild task", &aliases, None);
        grandchild.uid = "grandchild".to_string();
        grandchild.parent_uid = Some("child".to_string());

        store.add_task(t);
        store.add_task(child);
        store.add_task(grandchild);
        let full = store.get_task_ref("full").unwrap().clone();
        let child = store.get_task_ref("child").unwrap().clone();
        let grandchild = store.get_task_ref("grandchild").unwrap().clone();

        // Each field-backed presence filter matches only the task carrying it
        for q in [
            "has:desc",
            "has:description",
            "has:rem",
            "has:reminder",
            "has:due",
            "has:start",
            "has:dep",
            "has:depends",
            "has:spent",
            "has:time",
            "has:time_spent",
        ] {
            assert!(full.matches_search_term(q, &store), "full should match {q}");
            assert!(
                !child.matches_search_term(q, &store),
                "child should not match {q}"
            );
            assert!(
                !grandchild.matches_search_term(q, &store),
                "grandchild should not match {q}"
            );
        }
        // has:subtasks: `full` and `child` have children; the grandchild must
        // NOT match even though an ancestor has children (no ancestor leak)
        for q in ["has:subtasks", "has:children"] {
            assert!(full.matches_search_term(q, &store), "full should match {q}");
            assert!(
                child.matches_search_term(q, &store),
                "child should match {q}"
            );
            assert!(
                !grandchild.matches_search_term(q, &store),
                "grandchild should not match {q}"
            );
        }
        // has:parent is true for child and grandchild — and must NOT leak to
        // the root via ancestor matching
        for q in ["has:parent", "has:parents"] {
            assert!(
                child.matches_search_term(q, &store),
                "child should match {q}"
            );
            assert!(
                grandchild.matches_search_term(q, &store),
                "grandchild should match {q}"
            );
            assert!(
                !full.matches_search_term(q, &store),
                "full should not match {q}"
            );
        }
        // Negation works
        assert!(!full.matches_search_term("-has:rem", &store));
        assert!(child.matches_search_term("-has:rem", &store));
        // Combines with other operators
        assert!(full.matches_search_term("has:dep has:due -has:url", &store));
        assert!(!child.matches_search_term("has:dep has:due", &store));
    }

    #[test]
    fn test_collection_filter() {
        let store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();
        let calendars = vec![
            crate::model::CalendarListEntry {
                name: "Herbary".to_string(),
                href: "local://herbary".to_string(),
                color: None,
                supports_vjournal: None,
                supports_vevent: None,
            },
            crate::model::CalendarListEntry {
                name: "Kitchen".to_string(),
                href: "local://kitchen".to_string(),
                color: None,
                supports_vjournal: None,
                supports_vevent: None,
            },
            // Remote collections share the account path in their hrefs.
            crate::model::CalendarListEntry {
                name: "trougnouf".to_string(),
                href: "/trougnouf/18ead562-aaaa-bbbb-cccc-000000000001/".to_string(),
                color: None,
                supports_vjournal: None,
                supports_vevent: None,
            },
            crate::model::CalendarListEntry {
                name: "Workout".to_string(),
                href: "/trougnouf/07f0b86f-aaaa-bbbb-cccc-000000000002/".to_string(),
                color: None,
                supports_vjournal: None,
                supports_vevent: None,
            },
        ];

        let mut t = Task::new("Test", &aliases, None);
        t.summary = "Water the tomatoes".to_string();
        t.calendar_href = "local://herbary".to_string();

        let mut a = Task::new("Test", &aliases, None);
        a.summary = "Water the arugula".to_string();
        a.calendar_href = "/trougnouf/18ead562-aaaa-bbbb-cccc-000000000001/".to_string();

        let mut w = Task::new("Test", &aliases, None);
        w.summary = "Chop the squash".to_string();
        w.calendar_href = "/trougnouf/07f0b86f-aaaa-bbbb-cccc-000000000002/".to_string();

        let lex_guard = crate::model::parser::LEXICON.read().unwrap();

        // Name match (case-insensitive substring)
        let q = Query::new("col:herb", &lex_guard, &calendars);
        assert!(q.matches(&t, &store));
        let q = Query::new("col:HERBARY", &lex_guard, &calendars);
        assert!(q.matches(&t, &store));

        // Href match
        let q = Query::new("col:local://herbary", &lex_guard, &calendars);
        assert!(q.matches(&t, &store));

        // Non-matching collection
        let q = Query::new("col:kitchen", &lex_guard, &calendars);
        assert!(!q.matches(&t, &store));

        // NOT
        let q = Query::new("-col:kitchen", &lex_guard, &calendars);
        assert!(q.matches(&t, &store));

        // Combined with text
        let q = Query::new("tomatoes col:herbary", &lex_guard, &calendars);
        assert!(q.matches(&t, &store));
        let q = Query::new("tomatoes col:kitchen", &lex_guard, &calendars);
        assert!(!q.matches(&t, &store));

        // OR across collections
        let q = Query::new("col:herbary|col:kitchen", &lex_guard, &calendars);
        assert!(q.matches(&t, &store));
        let q = Query::new("col:kitchen|col:balcony", &lex_guard, &calendars);
        assert!(!q.matches(&t, &store));

        // A collection whose name is a substring of the shared account path
        // must match only its own tasks, not every remote task.
        let q = Query::new("col:trougnouf", &lex_guard, &calendars);
        assert!(q.matches(&a, &store));
        assert!(!q.matches(&w, &store));
        assert!(!q.matches(&t, &store));

        // Name substring still works on remote collections
        let q = Query::new("col:work", &lex_guard, &calendars);
        assert!(q.matches(&w, &store));
        assert!(!q.matches(&a, &store));

        // Exact href match, with or without the trailing slash
        let q = Query::new(
            "col:/trougnouf/07f0b86f-aaaa-bbbb-cccc-000000000002",
            &lex_guard,
            &calendars,
        );
        assert!(q.matches(&w, &store));
        let q = Query::new(
            "col:/trougnouf/07f0b86f-aaaa-bbbb-cccc-000000000002/",
            &lex_guard,
            &calendars,
        );
        assert!(q.matches(&w, &store));

        // A partial href (uuid prefix) is not a match
        let q = Query::new("col:07f0b86f", &lex_guard, &calendars);
        assert!(!q.matches(&w, &store));
    }

    #[test]
    fn test_ancestor_search() {
        let mut store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();

        let mut parent = Task::new("PowerShed", &aliases, None);
        parent.uid = "parent_uid".to_string();

        let mut child = Task::new("BOM", &aliases, None);
        child.uid = "child_uid".to_string();
        child.parent_uid = Some("parent_uid".to_string());

        let mut grandchild = Task::new("Bac d'acier", &aliases, None);
        grandchild.uid = "grandchild_uid".to_string();
        grandchild.parent_uid = Some("child_uid".to_string());

        store.add_task(parent);
        store.add_task(child);

        assert!(grandchild.matches_search_term("PowerShed bom acier", &store));
    }

    #[test]
    fn test_is_note_matches_notes_only_and_is_page_matches_pages() {
        let store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();

        let mut note = Task::new("Shopping list", &aliases, None);
        note.is_note = true;

        let page = Task::new("Garden path ideas is:page", &aliases, None);
        assert!(page.is_journal && !page.is_note);

        // `is:note` finds notes but not pages; `is:page` finds pages only.
        assert!(note.matches_search_term("is:note", &store));
        assert!(!page.matches_search_term("is:note", &store));
        assert!(page.matches_search_term("is:page", &store));
        assert!(!note.matches_search_term("is:page", &store));

        // "notes that aren't pages" via negation.
        assert!(note.matches_search_term("is:note -is:page", &store));
        assert!(!page.matches_search_term("is:note -is:page", &store));
    }

    #[test]
    fn test_accent_insensitive_search() {
        use crate::model::matcher::{contains_ignore_case, fold_accents, starts_with_ignore_case};

        let store =
            crate::store::TaskStore::new(std::sync::Arc::new(crate::context::TestContext::new()));
        let aliases: HashMap<String, Vec<String>> = HashMap::new();
        let mut t = Task::new("Test", &aliases, None);
        t.summary = "Mélodie du bonheur".to_string();
        t.description = "Composer une œuvre, boire un café".to_string();
        t.categories.push("música".to_string());
        t.locations.push("Café Central".to_string());

        // Unaccented query finds accented text, and vice versa
        assert!(t.matches_search_term("melodie", &store));
        assert!(t.matches_search_term("MÉLODIE", &store));
        assert!(t.matches_search_term("melodie du bonheur", &store));
        assert!(t.matches_search_term("\"mélodie du bonheur\"", &store));
        assert!(t.matches_search_term("\"melodie du bonheur\"", &store));
        assert!(t.matches_search_term("bonheur -melange", &store));
        assert!(!t.matches_search_term("melange", &store));

        // Non-decomposable letters: œ→oe, ß→ss, ø→o
        assert!(t.matches_search_term("oeuvre", &store));
        assert!(t.matches_search_term("œuvre", &store));
        assert!(contains_ignore_case("Straße", "STRASSE"));
        assert!(contains_ignore_case("smørrebrød", "smorrebrod"));
        assert!(starts_with_ignore_case("Élégie", "ele"));
        assert!(starts_with_ignore_case("Œuvre", "oeu"));
        assert!(!contains_ignore_case("cafe", "cafeteria"));

        // Tag and location filters fold accents too
        assert!(t.matches_search_term("#musica", &store));
        assert!(t.matches_search_term("#música", &store));
        assert!(t.matches_search_term("@@cafe", &store));
        assert!(t.matches_search_term("loc:café", &store));

        // Fold helper itself
        assert_eq!(fold_accents("Mélodie ÉÀÇ"), "melodie eac");
        assert_eq!(fold_accents("æsop's fables"), "aesop's fables");
    }

    #[test]
    fn test_highlight_terms_match_accents() {
        let terms = super::extract_highlight_terms("melodie");
        assert_eq!(terms.len(), 1);
        let pattern = format!("(?i)({})", terms.join("|"));
        let re = regex::Regex::new(&pattern).unwrap();
        // Highlight follows the accent-insensitive match, in both directions
        assert!(re.is_match("Mélodie du bonheur"));
        assert!(re.is_match("une MELODIE ici"));
        assert!(!re.is_match("mélange"));

        // Accented query highlights unaccented text too
        let terms = super::extract_highlight_terms("mélodie");
        let re = regex::Regex::new(&format!("(?i)({})", terms.join("|"))).unwrap();
        assert!(re.is_match("Melodie"));
        assert!(re.is_match("MÉLODIE"));
    }
}

#[cfg(test)]
mod near_filter_tests {
    use super::{GeoContext, Query};
    use crate::model::item::Task;
    use std::collections::HashMap;
    use std::sync::Arc;

    const HOME: (f64, f64) = (50.1953, 4.5353);
    // ~111 km north of home.
    const FAR: (f64, f64) = (51.1953, 4.5353);

    fn store() -> crate::store::TaskStore {
        crate::store::TaskStore::new(Arc::new(crate::context::TestContext::new()))
    }

    fn query(q: &str, position: Option<(f64, f64)>) -> Query {
        let coords = HashMap::from([("home".to_string(), HOME), ("office".to_string(), FAR)]);
        let lex_guard = crate::model::parser::LEXICON.read().unwrap();
        Query::new(q, &lex_guard, &[]).with_geo(GeoContext { position, coords })
    }

    fn task_at(loc: Option<&str>) -> Task {
        let aliases = HashMap::new();
        let mut t = Task::new("Water the tomatoes", &aliases, None);
        if let Some(l) = loc {
            t.locations.push(l.to_string());
        }
        t
    }

    #[test]
    fn close_location_matches() {
        let store = store();
        let t = task_at(Some("home"));
        assert!(query("near:", Some(HOME)).matches(&t, &store));
        assert!(query("near:500m", Some(HOME)).matches(&t, &store));
        assert!(query("near:2km", Some(HOME)).matches(&t, &store));
    }

    #[test]
    fn far_location_respects_radius() {
        let store = store();
        let t = task_at(Some("office"));
        assert!(!query("near:", Some(HOME)).matches(&t, &store));
        assert!(!query("near:2km", Some(HOME)).matches(&t, &store));
        assert!(query("near:200km", Some(HOME)).matches(&t, &store));
        // Bare number is meters.
        assert!(!query("near:5000", Some(HOME)).matches(&t, &store));
        assert!(query("near:200000", Some(HOME)).matches(&t, &store));
    }

    #[test]
    fn undefined_location_matches() {
        let store = store();
        // A place without coordinates: distance unknown -> matches.
        let t = task_at(Some("uncle bob's barn"));
        assert!(query("near:500m", Some(HOME)).matches(&t, &store));
        // No location at all: also undefined -> matches.
        let t = task_at(None);
        assert!(query("near:500m", Some(HOME)).matches(&t, &store));
    }

    #[test]
    fn inline_geo_location_resolves_without_alias() {
        let store = store();
        let t = task_at(Some("geo:50.1953,4.5353"));
        assert!(query("near:500m", Some(HOME)).matches(&t, &store));
    }

    #[test]
    fn unknown_device_position_is_noop() {
        let store = store();
        // Everything is "undefined" when the device position is unknown.
        assert!(query("near:500m", None).matches(&task_at(Some("office")), &store));
        assert!(query("near:", None).matches(&task_at(None), &store));
    }

    #[test]
    fn unparseable_radius_falls_through_to_text() {
        let store = store();
        let t = task_at(Some("home"));
        // "near:abc" is not a distance: falls through to a text search for
        // the literal term, which matches nothing here.
        assert!(!query("near:abc", Some(HOME)).matches(&t, &store));
    }

    #[test]
    fn combines_with_other_terms() {
        let store = store();
        let close = task_at(Some("home"));
        let far = task_at(Some("office"));
        // Implicit AND with a text term.
        assert!(query("tomatoes near:500m", Some(HOME)).matches(&close, &store));
        assert!(!query("tomatoes near:500m", Some(HOME)).matches(&far, &store));
        assert!(!query("pruning near:500m", Some(HOME)).matches(&close, &store));
        // Negation.
        assert!(!query("-near:500m", Some(HOME)).matches(&close, &store));
        assert!(query("-near:500m", Some(HOME)).matches(&far, &store));
    }
}
