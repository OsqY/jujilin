use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use ignore::WalkBuilder;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::analyzers::{AnalyzerSet, ContractFinding, SqlFinding};
use crate::cache::{self, FileDefCache};
use crate::callgraph::{CallEdge, CallGraphBuilder};
use crate::state::Scope;

const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MB
const MAX_STRUCTURAL_TOTAL: usize = 300;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BlastRadiusReport {
    pub generated_at: String,
    pub symbols: Vec<String>,
    pub repos_scanned: usize,
    pub total_matches: usize,
    pub truncated: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub matches: Vec<ScanMatch>,
    #[serde(default)]
    pub sql_findings: Vec<SqlFinding>,
    #[serde(default)]
    pub contract_findings: Vec<ContractFinding>,
    #[serde(default)]
    pub call_graph: Vec<CallEdge>,
    #[serde(default)]
    pub cache_hits: usize,
    #[serde(default)]
    pub cache_misses: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanMatch {
    pub repo: String,
    pub path: String,
    pub line: usize,
    pub symbol: String,
    pub snippet: String,
}

fn build_regex(pattern: &str, as_regex: bool) -> Result<Regex> {
    let pat = if as_regex {
        pattern.to_string()
    } else {
        regex::escape(pattern)
    };
    RegexBuilder::new(&pat)
        .case_insensitive(true)
        .build()
        .with_context(|| format!("Invalid search pattern '{pattern}'"))
}

fn should_skip_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some(".git" | ".jujilin" | "node_modules" | "target" | "dist" | "build" | "__pycache__" | ".venv")
    )
}

fn is_probably_binary(bytes: &[u8]) -> bool {
    let check_len = bytes.len().min(8192);
    bytes[..check_len].contains(&0)
}

fn walk_repo_files(repo_root: &Path, mut visit: impl FnMut(&str, &str, (u64, u32, u64))) {
    let walker = WalkBuilder::new(repo_root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .filter_entry(|entry| {
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                !should_skip_dir(entry.path())
            } else {
                true
            }
        })
        .build();

    for entry in walker {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let stamp = cache::file_mtime_key(&meta);
        let Ok(bytes) = fs::read(path) else { continue };
        if is_probably_binary(&bytes) {
            continue;
        }
        let Ok(content) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let rel_path = path
            .strip_prefix(repo_root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        visit(&rel_path, content, stamp);
    }
}

/// Scan primary repository and every external project listed in `scope`.
/// Streaming two-pass design with incremental `FileDefCache` and deterministic output ordering.
pub fn scan_scope(
    scope: &Scope,
    symbols: &[String],
    max_per_file: usize,
    max_total: usize,
    as_regex: bool,
) -> Result<BlastRadiusReport> {
    let compiled: Vec<(String, Regex)> = symbols
        .iter()
        .map(|s| Ok((s.clone(), build_regex(s, as_regex)?)))
        .collect::<Result<Vec<_>>>()?;
    let analyzers = AnalyzerSet::compile(symbols, as_regex);

    let mut targets: Vec<(String, String)> = Vec::new();
    targets.push(("primary".to_string(), scope.primary_repo.clone()));
    for ext in &scope.external_projects {
        targets.push((ext.name.clone(), ext.path.clone()));
    }

    let mut report = BlastRadiusReport {
        generated_at: chrono::Utc::now().to_rfc3339(),
        symbols: symbols.to_vec(),
        repos_scanned: 0,
        total_matches: 0,
        truncated: false,
        warnings: Vec::new(),
        matches: Vec::new(),
        sql_findings: Vec::new(),
        contract_findings: Vec::new(),
        call_graph: Vec::new(),
        cache_hits: 0,
        cache_misses: 0,
    };
    let primary_root = Path::new(&scope.primary_repo);
    let mut file_cache = FileDefCache::load(primary_root);
    let mut cg_builder = CallGraphBuilder::new(symbols);

    // Pass 1: symbol matches + sliding-window SQL/contract analysis + cached 1-hop call-graph defs.
    for (repo_name, repo_path_str) in &targets {
        let repo_root = Path::new(repo_path_str);
        if !repo_root.exists() {
            report
                .warnings
                .push(format!("Repo '{repo_name}' path does not exist: {repo_path_str}"));
            continue;
        }
        report.repos_scanned += 1;

        walk_repo_files(repo_root, |rel_path, content, stamp| {
            cg_builder.feed_pass1_cached(repo_name, rel_path, content, Some(&mut file_cache), Some(stamp));

            if report.sql_findings.len() < MAX_STRUCTURAL_TOTAL
                || report.contract_findings.len() < MAX_STRUCTURAL_TOTAL
            {
                let mut sql_tmp = Vec::new();
                let mut contract_tmp = Vec::new();
                analyzers.analyze_file(
                    repo_name,
                    rel_path,
                    content,
                    &mut sql_tmp,
                    &mut contract_tmp,
                );
                if report.sql_findings.len() < MAX_STRUCTURAL_TOTAL {
                    let room = MAX_STRUCTURAL_TOTAL - report.sql_findings.len();
                    report.sql_findings.extend(sql_tmp.into_iter().take(room));
                }
                if report.contract_findings.len() < MAX_STRUCTURAL_TOTAL {
                    let room = MAX_STRUCTURAL_TOTAL - report.contract_findings.len();
                    report
                        .contract_findings
                        .extend(contract_tmp.into_iter().take(room));
                }
            }

            if report.total_matches >= max_total {
                report.truncated = true;
                return;
            }
            let mut file_hits = 0usize;
            for (idx, line) in content.lines().enumerate() {
                if file_hits >= max_per_file || report.total_matches >= max_total {
                    if report.total_matches >= max_total {
                        report.truncated = true;
                    }
                    break;
                }
                let line_num = idx + 1;
                for (sym, re) in &compiled {
                    if re.is_match(line) {
                        let snippet: String = line.trim().chars().take(200).collect();
                        report.matches.push(ScanMatch {
                            repo: repo_name.clone(),
                            path: rel_path.to_string(),
                            line: line_num,
                            symbol: sym.clone(),
                            snippet,
                        });
                        file_hits += 1;
                        report.total_matches += 1;
                        break;
                    }
                }
            }
        });
    }

    // Pass 2: streaming walk across all repos for 2-hop callers (reusing FileDefCache).
    if cg_builder.has_one_hop_symbols() && !cg_builder.is_full() {
        let mut pass2 = cg_builder.into_pass2();
        for (repo_name, repo_path_str) in &targets {
            if pass2.is_full() {
                break;
            }
            let repo_root = Path::new(repo_path_str);
            if !repo_root.exists() {
                continue;
            }
            walk_repo_files(repo_root, |rel_path, content, stamp| {
                pass2.feed_file_cached(repo_name, rel_path, content, Some(&mut file_cache), Some(stamp));
            });
        }
        report.call_graph = pass2.finish();
    } else {
        report.call_graph = cg_builder.finish();
    }

    report.cache_hits = file_cache.hits;
    report.cache_misses = file_cache.misses;
    let _ = file_cache.save_if_dirty(primary_root);

    // Deterministic sorting for byte-stable briefs and optimal LLM prompt-cache hits.
    report
        .matches
        .sort_by(|a, b| (&a.repo, &a.path, a.line, &a.symbol).cmp(&(&b.repo, &b.path, b.line, &b.symbol)));
    report
        .sql_findings
        .sort_by(|a, b| (&a.repo, &a.path, a.line, &a.kind).cmp(&(&b.repo, &b.path, b.line, &b.kind)));
    report
        .contract_findings
        .sort_by(|a, b| (&a.repo, &a.path, a.line, &a.kind).cmp(&(&b.repo, &b.path, b.line, &b.kind)));
    report
        .call_graph
        .sort_by(|a, b| (a.hop, &a.caller_repo, &a.caller_file, a.caller_line, &a.caller_symbol).cmp(&(b.hop, &b.caller_repo, &b.caller_file, b.caller_line, &b.caller_symbol)));

    Ok(report)
}
