use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::{Deserialize, Serialize};

const MAX_CALL_EDGES: usize = 200;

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

#[derive(Debug, Clone)]
pub struct ScannedFile {
    pub repo: String,
    pub path: String,
    pub content: String,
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

/// Build a compact 1-hop & 2-hop call graph across scanned primary + external files.
pub fn build_call_graph(files: &[ScannedFile], tracked_symbols: &[String]) -> Vec<CallEdge> {
    if tracked_symbols.is_empty() || files.is_empty() {
        return Vec::new();
    }

    let def_res = def_regexes();
    let sym_lowers: Vec<String> = tracked_symbols
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let mut edges = Vec::new();
    let mut seen_edges = BTreeSet::<(String, String, String, String, u8)>::new();
    let mut one_hop_names = BTreeSet::<String>::new();

    // Pass 1: find enclosing functions/procedures that directly touch a tracked symbol.
    for file in files {
        let mut defs: Vec<(usize, String)> = Vec::new();
        for re in &def_res {
            for cap in re.captures_iter(&file.content) {
                if let Some(m) = cap.get(1) {
                    let name = m.as_str().to_string();
                    if name.len() >= 3 && !is_keyword(&name) {
                        let line_idx = file.content[..m.start()].bytes().filter(|&b| b == b'\n').count() + 1;
                        defs.push((line_idx, name));
                    }
                }
            }
        }
        defs.sort_by_key(|(ln, _)| *ln);
        defs.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
        if defs.is_empty() {
            continue;
        }

        for (idx, line) in file.content.lines().enumerate() {
            let line_num = idx + 1;
            let lower = line.to_ascii_lowercase();
            let Some(sym_pos) = sym_lowers.iter().position(|s| lower.contains(s.as_str())) else {
                continue;
            };
            // Find nearest enclosing definition at or before `line_num`.
            if let Some((def_line, def_name)) = defs.iter().rev().find(|(ln, _)| *ln <= line_num) {
                let callee = tracked_symbols[sym_pos].clone();
                if def_name.eq_ignore_ascii_case(&callee) {
                    continue;
                }
                let key = (
                    file.repo.clone(),
                    file.path.clone(),
                    def_name.clone(),
                    callee.clone(),
                    1u8,
                );
                if seen_edges.insert(key) {
                    one_hop_names.insert(def_name.clone());
                    edges.push(CallEdge {
                        caller_repo: file.repo.clone(),
                        caller_file: file.path.clone(),
                        caller_line: *def_line,
                        caller_symbol: def_name.clone(),
                        callee_symbol: callee,
                        hop: 1,
                    });
                    if edges.len() >= MAX_CALL_EDGES {
                        return edges;
                    }
                }
            }
        }
    }

    // Pass 2: find 2-hop call sites invoking 1-hop functions/procedures (including EXEC/CALL in SQL).
    let mut call_res: BTreeMap<String, Regex> = BTreeMap::new();
    for name in &one_hop_names {
        let escaped = regex::escape(name);
        if let Ok(re) = Regex::new(&format!(
            r"(?i)(?:\b{escaped}\s*\(|\b(?:EXEC|EXECUTE|CALL|PERFORM)\s+(?:\w+\.)?{escaped}\b)"
        )) {
            call_res.insert(name.clone(), re);
        }
    }

    for file in files {
        let mut defs: Vec<(usize, String)> = Vec::new();
        for re in &def_res {
            for cap in re.captures_iter(&file.content) {
                if let Some(m) = cap.get(1) {
                    let name = m.as_str().to_string();
                    if name.len() >= 3 && !is_keyword(&name) {
                        let line_idx = file.content[..m.start()].bytes().filter(|&b| b == b'\n').count() + 1;
                        defs.push((line_idx, name));
                    }
                }
            }
        }
        defs.sort_by_key(|(ln, _)| *ln);

        for (idx, line) in file.content.lines().enumerate() {
            let line_num = idx + 1;
            for (callee_name, re) in &call_res {
                if !re.is_match(line) {
                    continue;
                }
                let caller_sym = defs
                    .iter()
                    .rev()
                    .find(|(ln, _)| *ln <= line_num)
                    .map(|(_, n)| n.clone())
                    .unwrap_or_else(|| "<top-level>".to_string());
                if caller_sym == *callee_name {
                    continue;
                }
                let key = (
                    file.repo.clone(),
                    file.path.clone(),
                    caller_sym.clone(),
                    callee_name.clone(),
                    2u8,
                );
                if seen_edges.insert(key) {
                    edges.push(CallEdge {
                        caller_repo: file.repo.clone(),
                        caller_file: file.path.clone(),
                        caller_line: line_num,
                        caller_symbol: caller_sym,
                        callee_symbol: callee_name.clone(),
                        hop: 2,
                    });
                    if edges.len() >= MAX_CALL_EDGES {
                        return edges;
                    }
                }
            }
        }
    }

    edges
}
