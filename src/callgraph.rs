use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::cache::FileDefCache;

const MAX_CALL_EDGES: usize = 250;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallEdge {
    pub caller_repo: String,
    pub caller_file: String,
    pub caller_line: usize,
    pub caller_symbol: String,
    pub callee_symbol: String,
    /// 1 = directly touches a tracked symbol, 2 = calls a 1-hop routine/function
    pub hop: u8,
}

/// Multi-language & SQL definition regexes returning the routine/function name in capture group 1.
fn def_regexes() -> Vec<Regex> {
    [
        // Rust: pub fn foo( / async fn foo(
        r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*[<(]",
        // TS/JS/PHP: function foo( / async function foo(
        r"(?m)^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(",
        // Python / Ruby: def foo(
        r"(?m)^\s*(?:async\s+)?def\s+([A-Za-z_][A-Za-z0-9_]*)\b",
        // Go: func (r *T) foo( / func foo(
        r"(?m)^\s*func\s+(?:\([^)]*\)\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*\(",
        // Java / C# / Kotlin-ish method definitions
        r"(?m)^\s*(?:public|private|protected|internal|static|async|override|virtual|\s)+[A-Za-z0-9_<>\[\],\s]+\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(",
        // SQL stored procedures / functions / packages
        r"(?im)^\s*CREATE\s+(?:OR\s+REPLACE\s+)?(?:PROCEDURE|PROC|FUNCTION)\s+(?:\[?\w+\]?\.)?\[?([A-Za-z_][A-Za-z0-9_]*)\]?",
    ]
    .iter()
    .filter_map(|p| Regex::new(p).ok())
    .collect()
}

fn is_keyword(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "if" | "for" | "while" | "match" | "switch" | "catch" | "return" | "new" | "sizeof" | "typeof" | "main"
    )
}

fn extract_defs(def_res: &[Regex], content: &str) -> Vec<(usize, String)> {
    let mut defs: Vec<(usize, String)> = Vec::new();
    for re in def_res {
        for cap in re.captures_iter(content) {
            if let Some(m) = cap.get(1) {
                let name = m.as_str().to_string();
                if name.len() >= 3 && !is_keyword(&name) {
                    let line_idx = content[..m.start()].bytes().filter(|&b| b == b'\n').count() + 1;
                    defs.push((line_idx, name));
                }
            }
        }
    }
    defs.sort_by_key(|(ln, _)| *ln);
    defs.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
    defs
}

/// Streaming two-pass call-graph builder (no file-count cap, minimal RAM).
pub struct CallGraphBuilder {
    def_res: Vec<Regex>,
    tracked_symbols: Vec<String>,
    sym_lowers: Vec<String>,
    edges: Vec<CallEdge>,
    seen_edges: BTreeSet<(String, String, String, String, u8)>,
    one_hop_names: BTreeSet<String>,
}

impl CallGraphBuilder {
    pub fn new(tracked_symbols: &[String]) -> Self {
        Self {
            def_res: def_regexes(),
            tracked_symbols: tracked_symbols.to_vec(),
            sym_lowers: tracked_symbols
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            edges: Vec::new(),
            seen_edges: BTreeSet::new(),
            one_hop_names: BTreeSet::new(),
        }
    }

    pub fn is_full(&self) -> bool {
        self.edges.len() >= MAX_CALL_EDGES
    }

    pub fn has_one_hop_symbols(&self) -> bool {
        !self.one_hop_names.is_empty()
    }

    /// Pass 1 (with optional incremental `FileDefCache`): discover 1-hop definitions touching tracked symbols.
    pub fn feed_pass1(&mut self, repo: &str, rel_path: &str, content: &str) {
        self.feed_pass1_cached(repo, rel_path, content, None, None);
    }

    pub fn feed_pass1_cached(
        &mut self,
        repo: &str,
        rel_path: &str,
        content: &str,
        cache: Option<&mut FileDefCache>,
        stamp: Option<(u64, u32, u64)>,
    ) {
        if self.tracked_symbols.is_empty() || self.is_full() {
            return;
        }
        let lower_content = content.to_ascii_lowercase();
        if !self.sym_lowers.iter().any(|s| lower_content.contains(s.as_str())) {
            return;
        }
        let defs = match (cache, stamp) {
            (Some(c), Some(st)) => {
                let key = format!("{repo}:{rel_path}");
                if let Some(hit) = c.get(&key, st) {
                    hit
                } else {
                    let parsed = extract_defs(&self.def_res, content);
                    c.put(key, st, parsed.clone());
                    parsed
                }
            }
            _ => extract_defs(&self.def_res, content),
        };
        if defs.is_empty() {
            return;
        }

        for (idx, line) in content.lines().enumerate() {
            let line_num = idx + 1;
            let lower = line.to_ascii_lowercase();
            let Some(sym_pos) = self.sym_lowers.iter().position(|s| lower.contains(s.as_str()))
            else {
                continue;
            };
            if let Some((def_line, def_name)) = defs.iter().rev().find(|(ln, _)| *ln <= line_num) {
                let callee = self.tracked_symbols[sym_pos].clone();
                if def_name.eq_ignore_ascii_case(&callee) {
                    continue;
                }
                let key = (
                    repo.to_string(),
                    rel_path.to_string(),
                    def_name.clone(),
                    callee.clone(),
                    1u8,
                );
                if self.seen_edges.insert(key) {
                    self.one_hop_names.insert(def_name.clone());
                    self.edges.push(CallEdge {
                        caller_repo: repo.to_string(),
                        caller_file: rel_path.to_string(),
                        caller_line: *def_line,
                        caller_symbol: def_name.clone(),
                        callee_symbol: callee,
                        hop: 1,
                    });
                    if self.is_full() {
                        return;
                    }
                }
            }
        }
    }

    /// Transition into Pass 2 to stream all files again for 2-hop callers.
    pub fn into_pass2(self) -> Pass2Scanner {
        let mut call_res: BTreeMap<String, Regex> = BTreeMap::new();
        for name in &self.one_hop_names {
            let escaped = regex::escape(name);
            if let Ok(re) = Regex::new(&format!(
                r"(?i)(?:\b{escaped}\s*\(|\b(?:EXEC|EXECUTE|CALL|PERFORM)\s+(?:\w+\.)?{escaped}\b)"
            )) {
                call_res.insert(name.clone(), re);
            }
        }
        Pass2Scanner {
            def_res: self.def_res,
            call_res,
            edges: self.edges,
            seen_edges: self.seen_edges,
        }
    }

    pub fn finish(self) -> Vec<CallEdge> {
        self.edges
    }
}

pub struct Pass2Scanner {
    def_res: Vec<Regex>,
    call_res: BTreeMap<String, Regex>,
    edges: Vec<CallEdge>,
    seen_edges: BTreeSet<(String, String, String, String, u8)>,
}

impl Pass2Scanner {
    pub fn is_full(&self) -> bool {
        self.edges.len() >= MAX_CALL_EDGES
    }

    /// Pass 2 (with optional incremental `FileDefCache`): stream a single file looking for 2-hop call sites.
    pub fn feed_file(&mut self, repo: &str, rel_path: &str, content: &str) {
        self.feed_file_cached(repo, rel_path, content, None, None);
    }

    pub fn feed_file_cached(
        &mut self,
        repo: &str,
        rel_path: &str,
        content: &str,
        cache: Option<&mut FileDefCache>,
        stamp: Option<(u64, u32, u64)>,
    ) {
        if self.call_res.is_empty() || self.is_full() {
            return;
        }
        // Quick lowercase substring pre-filter before running regexes.
        let lower_content = content.to_ascii_lowercase();
        let active_callees: Vec<(&String, &Regex)> = self
            .call_res
            .iter()
            .filter(|(name, _)| lower_content.contains(&name.to_ascii_lowercase()))
            .collect();
        if active_callees.is_empty() {
            return;
        }

        let defs = match (cache, stamp) {
            (Some(c), Some(st)) => {
                let key = format!("{repo}:{rel_path}");
                if let Some(hit) = c.get(&key, st) {
                    hit
                } else {
                    let parsed = extract_defs(&self.def_res, content);
                    c.put(key, st, parsed.clone());
                    parsed
                }
            }
            _ => extract_defs(&self.def_res, content),
        };
        for (idx, line) in content.lines().enumerate() {
            let line_num = idx + 1;
            for (callee_name, re) in &active_callees {
                if !re.is_match(line) {
                    continue;
                }
                let caller_sym = defs
                    .iter()
                    .rev()
                    .find(|(ln, _)| *ln <= line_num)
                    .map(|(_, n)| n.clone())
                    .unwrap_or_else(|| "<top-level>".to_string());
                if caller_sym == **callee_name {
                    continue;
                }
                let key = (
                    repo.to_string(),
                    rel_path.to_string(),
                    caller_sym.clone(),
                    (*callee_name).clone(),
                    2u8,
                );
                if self.seen_edges.insert(key) {
                    self.edges.push(CallEdge {
                        caller_repo: repo.to_string(),
                        caller_file: rel_path.to_string(),
                        caller_line: line_num,
                        caller_symbol: caller_sym,
                        callee_symbol: (*callee_name).clone(),
                        hop: 2,
                    });
                    if self.is_full() {
                        return;
                    }
                }
            }
        }
    }

    pub fn finish(self) -> Vec<CallEdge> {
        self.edges
    }
}
