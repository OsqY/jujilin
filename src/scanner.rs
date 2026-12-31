use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use ignore::WalkBuilder;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::analyzers::{AnalyzerSet, ContractFinding, SqlFinding};
use crate::callgraph::{self, CallEdge, ScannedFile};
use crate::state::Scope;

const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MB
const MAX_STRUCTURAL_TOTAL: usize = 300;
const MAX_CALLGRAPH_FILES: usize = 400;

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

/// Scan primary repository and every external project listed in `scope`.
/// Collects symbol matches, multi-line SQL/stored-proc & contract findings, and 1-hop/2-hop call graph edges.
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
    };
    let mut cg_files: Vec<ScannedFile> = Vec::new();

    for (repo_name, repo_path_str) in targets {
        let repo_root = Path::new(&repo_path_str);
        if !repo_root.exists() {
            report
                .warnings
                .push(format!("Repo '{repo_name}' path does not exist: {repo_path_str}"));
            continue;
        }
        report.repos_scanned += 1;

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
            if report.total_matches >= max_total {
                report.truncated = true;
                break;
            }
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            let path = entry.path();
            if let Ok(meta) = entry.metadata()
                && meta.len() > MAX_FILE_BYTES
            {
                continue;
            }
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

            if cg_files.len() < MAX_CALLGRAPH_FILES {
                cg_files.push(ScannedFile {
                    repo: repo_name.clone(),
                    path: rel_path.clone(),
                    content: content.to_string(),
                });
            }

            // Sliding-window SQL/stored-proc & contract analysis.
            if report.sql_findings.len() < MAX_STRUCTURAL_TOTAL
                || report.contract_findings.len() < MAX_STRUCTURAL_TOTAL
            {
                let mut sql_tmp = Vec::new();
                let mut contract_tmp = Vec::new();
                analyzers.analyze_file(
                    &repo_name,
                    &rel_path,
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

            let mut file_hits = 0usize;
            for (idx, line) in content.lines().enumerate() {
                if file_hits >= max_per_file || report.total_matches >= max_total {
                    if report.total_matches >= max_total {
                        report.truncated = true;
                        break;
                    }
                    continue;
                }
                let line_num = idx + 1;
                for (sym, re) in &compiled {
                    if re.is_match(line) {
                        let snippet: String = line.trim().chars().take(200).collect();
                        report.matches.push(ScanMatch {
                            repo: repo_name.clone(),
                            path: rel_path.clone(),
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
        }
    }

    report.call_graph = callgraph::build_call_graph(&cg_files, symbols);
    Ok(report)
}
