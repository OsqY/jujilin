use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::config::JujilinConfig;
use crate::scanner::BlastRadiusReport;
use crate::state::{self, Approval, Dossier, Scope};

pub const MEMORY_FILE: &str = "memory.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryEdgeCase {
    pub id: String,
    pub title: String,
    pub mitigation: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryEntry {
    pub run_id: String,
    pub title: String,
    pub approved_at: String,
    pub risk_level: String,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub symbols: Vec<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub sql_tables: Vec<String>,
    #[serde(default)]
    pub problem_summary: String,
    #[serde(default)]
    pub root_cause: String,
    #[serde(default)]
    pub edge_cases: Vec<MemoryEdgeCase>,
    #[serde(default)]
    pub guidelines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub entries: Vec<MemoryEntry>,
}

fn default_version() -> u32 {
    1
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self {
            version: 1,
            updated_at: String::new(),
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryMatch {
    pub entry: MemoryEntry,
    pub score: usize,
    pub matched_on: Vec<String>,
}

pub fn memory_path(root: &Path) -> PathBuf {
    state::state_root(root).join(MEMORY_FILE)
}

pub fn load_memory(root: &Path) -> Result<MemoryStore> {
    Ok(state::read_optional_json(&memory_path(root))?.unwrap_or_default())
}

pub fn save_memory(root: &Path, store: &MemoryStore) -> Result<()> {
    state::write_json(&memory_path(root), store)
}

/// Index a run's problem, root cause, edge cases, files, and SQL tables into `.jujilin/memory.json`.
pub fn index_run(root: &Path, run_id: &str) -> Result<MemoryEntry> {
    let rdir = state::run_dir(root, run_id);
    let scope: Scope = state::read_json(&rdir.join("scope.json"))?;
    let dossier: Dossier = state::read_json(&rdir.join("dossier.json"))?;
    let approval: Option<Approval> = state::read_optional_json(&rdir.join("approval.json"))?;
    let blast: Option<BlastRadiusReport> = state::read_optional_json(&rdir.join("blast-radius.json"))?;
    let cfg = JujilinConfig::load_optional(root).unwrap_or_default();

    let mut files = BTreeSet::new();
    for f in &dossier.proposed_fix.files_to_modify {
        let norm = f.trim().replace('\\', "/");
        if !norm.is_empty() {
            files.insert(norm);
        }
    }
    let mut sql_tables = BTreeSet::new();
    if let Some(b) = blast {
        for m in b.matches.iter().take(40) {
            files.insert(m.path.replace('\\', "/"));
        }
        for s in b.sql_findings.iter().take(40) {
            let ent = s.entity.trim().to_ascii_lowercase();
            if !ent.is_empty() {
                sql_tables.insert(ent);
            }
        }
    }

    let edge_cases = dossier
        .edge_cases
        .iter()
        .map(|ec| MemoryEdgeCase {
            id: ec.id.clone(),
            title: ec.title.clone(),
            mitigation: ec.mitigation.clone(),
            status: ec.status.clone(),
        })
        .collect();

    let guidelines = cfg
        .resolve_guidelines(&scope)
        .into_iter()
        .map(|g| g.title)
        .collect();

    let entry = MemoryEntry {
        run_id: scope.task_id.clone(),
        title: scope.title.clone(),
        approved_at: approval
            .map(|a| a.approved_at)
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339()),
        risk_level: dossier.risk_level.clone(),
        modules: scope.modules.clone(),
        symbols: scope.symbols.clone(),
        files: files.into_iter().collect(),
        sql_tables: sql_tables.into_iter().collect(),
        problem_summary: dossier.problem.summary.clone(),
        root_cause: dossier.diagnostic.root_cause.clone(),
        edge_cases,
        guidelines,
    };

    let mut store = load_memory(root)?;
    store.entries.retain(|e| e.run_id != entry.run_id);
    store.entries.push(entry.clone());
    store.entries.sort_by(|a, b| b.approved_at.cmp(&a.approved_at));
    store.updated_at = chrono::Utc::now().to_rfc3339();
    save_memory(root, &store)?;
    Ok(entry)
}

/// Index all runs in `.jujilin/runs/` that already have an `approval.json`.
pub fn sync_all_approved_runs(root: &Path) -> Result<usize> {
    let mut indexed = 0usize;
    for run_id in state::list_runs(root)? {
        if state::run_dir(root, &run_id).join("approval.json").exists() {
            index_run(root, &run_id)?;
            indexed += 1;
        }
    }
    Ok(indexed)
}

/// Query past tribal-knowledge entries matching any supplied symbols, files, or modules.
pub fn query_memory(
    root: &Path,
    symbols: &[String],
    files: &[String],
    modules: &[String],
    exclude_run_id: Option<&str>,
    limit: usize,
) -> Result<Vec<MemoryMatch>> {
    let store = load_memory(root)?;
    let syms_lc: Vec<String> = symbols
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let files_lc: Vec<String> = files
        .iter()
        .map(|f| f.trim().replace('\\', "/").to_ascii_lowercase())
        .filter(|f| !f.is_empty())
        .collect();
    let mods_lc: Vec<String> = modules
        .iter()
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty())
        .collect();

    let mut matches = Vec::new();
    for entry in store.entries {
        if exclude_run_id.is_some_and(|ex| ex == entry.run_id) {
            continue;
        }
        let mut score = 0usize;
        let mut matched_on = Vec::new();

        for sym in &syms_lc {
            let hit_sym = entry.symbols.iter().any(|s| s.to_ascii_lowercase() == *sym);
            let hit_tbl = entry.sql_tables.iter().any(|t| t.to_ascii_lowercase().contains(sym));
            if hit_sym || hit_tbl {
                score += 5;
                matched_on.push(format!("symbol:{sym}"));
            }
        }
        for file in &files_lc {
            if entry
                .files
                .iter()
                .any(|f| f.to_ascii_lowercase().ends_with(file) || file.ends_with(&f.to_ascii_lowercase()))
            {
                score += 4;
                matched_on.push(format!("file:{file}"));
            }
        }
        for m in &mods_lc {
            if entry.modules.iter().any(|em| em.to_ascii_lowercase() == *m) {
                score += 3;
                matched_on.push(format!("module:{m}"));
            }
        }

        if score > 0 {
            matches.push(MemoryMatch {
                entry,
                score,
                matched_on,
            });
        }
    }

    matches.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.entry.approved_at.cmp(&a.entry.approved_at))
    });
    if limit > 0 {
        matches.truncate(limit);
    }
    Ok(matches)
}

pub fn prune_memory(root: &Path, run_id: Option<&str>) -> Result<usize> {
    let mut store = load_memory(root)?;
    let before = store.entries.len();
    match run_id {
        Some(id) => store.entries.retain(|e| e.run_id != id),
        None => store.entries.clear(),
    }
    let removed = before.saturating_sub(store.entries.len());
    store.updated_at = chrono::Utc::now().to_rfc3339();
    save_memory(root, &store)?;
    Ok(removed)
}

pub fn render_memory_markdown(matches: &[MemoryMatch]) -> String {
    if matches.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let _ = writeln!(out, "## Previously on This Table / Module (Tribal Memory)");
    let _ = writeln!(out);
    for m in matches {
        let _ = writeln!(
            out,
            "- **`{}`** — {} (risk: `{}`, matched: {})",
            m.entry.run_id,
            m.entry.title,
            m.entry.risk_level,
            m.matched_on.join(", ")
        );
        if !m.entry.root_cause.trim().is_empty() {
            let _ = writeln!(out, "  - Root cause: {}", m.entry.root_cause);
        }
        for ec in m.entry.edge_cases.iter().take(3) {
            let _ = writeln!(out, "  - Past edge case `{}`: {} → {}", ec.id, ec.title, ec.mitigation);
        }
    }
    let _ = writeln!(out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{EdgeCase, compute_run_hash};

    #[test]
    fn indexes_queries_excludes_and_prunes_memory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let make_run = |id: &str, title: &str, sym: &str, file: &str| {
            let rdir = state::run_dir(root, id);
            let scope = Scope {
                task_id: id.to_string(),
                title: title.to_string(),
                project_name: "erp".to_string(),
                primary_repo: root.to_string_lossy().to_string(),
                modules: vec!["billing".to_string()],
                symbols: vec![sym.to_string()],
                external_projects: Vec::new(),
                created_at: "2027-01-01T00:00:00Z".to_string(),
            };
            let mut dossier = Dossier::starter(&scope);
            dossier.problem.summary = title.to_string();
            dossier.diagnostic.root_cause = format!("Root cause for {id}");
            dossier.proposed_fix.files_to_modify = vec![file.to_string()];
            dossier.edge_cases.push(EdgeCase {
                id: "EC-1".to_string(),
                title: "Stale row update".to_string(),
                scenario: "Concurrent update".to_string(),
                mitigation: "Lock row".to_string(),
                status: "verified".to_string(),
                ..Default::default()
            });
            let hash = compute_run_hash(&scope, &dossier).unwrap();
            state::write_json(&rdir.join("scope.json"), &scope).unwrap();
            state::write_json(&rdir.join("dossier.json"), &dossier).unwrap();
            state::write_json(
                &rdir.join("approval.json"),
                &Approval {
                    task_id: id.to_string(),
                    dossier_sha256: hash,
                    approved_by: "qa".to_string(),
                    approved_at: "2027-01-01T00:00:00Z".to_string(),
                    note: String::new(),
                },
            )
            .unwrap();
        };

        make_run("run-1", "Orders tax fix", "orders", "src/orders.rs");
        make_run("run-2", "Inventory fix", "inventory", "src/stock.rs");

        assert_eq!(sync_all_approved_runs(root).unwrap(), 2);

        let hits = query_memory(
            root,
            &["orders".to_string()],
            &["src/orders.rs".to_string()],
            &["billing".to_string()],
            Some("run-2"),
            5,
        )
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].entry.run_id, "run-1");
        assert!(hits[0].score >= 12);

        let md = render_memory_markdown(&hits);
        assert!(md.contains("run-1"));
        assert!(md.contains("Stale row update"));

        assert_eq!(prune_memory(root, Some("run-1")).unwrap(), 1);
        assert_eq!(load_memory(root).unwrap().entries.len(), 1);
    }
}
