use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::config::DiffBudgetConfig;
use crate::diff::DiffBundle;
use crate::scanner::{self, BlastRadiusReport};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HotspotFile {
    pub path: String,
    pub commits: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiffRiskReport {
    pub files_changed: usize,
    pub lines_changed: usize,
    pub sql_findings: usize,
    pub call_graph_edges: usize,
    pub hotspots: Vec<HotspotFile>,
    pub budget_violations: Vec<String>,
    pub score: u32,
    pub recommended_risk: String,
}

/// Count commits touching each modified file over the last 200 commits and flag files >= `threshold`.
pub fn compute_git_churn(root: &Path, paths: &[String], threshold: usize) -> Vec<HotspotFile> {
    if paths.is_empty() || threshold == 0 {
        return Vec::new();
    }
    let Ok(out) = Command::new("git")
        .args([
            "-c",
            "core.quotepath=false",
            "-C",
            &root.to_string_lossy(),
            "log",
            "-n",
            "200",
            "--name-only",
            "--format=",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let text = scanner::decode_bytes_lossy(&out.stdout);
    let mut counts = BTreeMap::<String, usize>::new();
    for line in text.lines() {
        let trimmed = line.trim().replace('\\', "/");
        if !trimmed.is_empty() {
            *counts.entry(trimmed).or_insert(0) += 1;
        }
    }

    let mut hotspots = Vec::new();
    for p in paths {
        let norm = p.replace('\\', "/");
        if let Some(&commits) = counts.get(&norm)
            && commits >= threshold
        {
            hotspots.push(HotspotFile {
                path: norm,
                commits,
            });
        }
    }
    hotspots.sort_by(|a, b| b.commits.cmp(&a.commits).then_with(|| a.path.cmp(&b.path)));
    hotspots
}

/// Compute a deterministic diff-risk score, churn hotspots, and budget violations.
pub fn assess_diff_risk(
    root: &Path,
    diffs: &DiffBundle,
    blast: Option<&BlastRadiusReport>,
    budget: &DiffBudgetConfig,
) -> DiffRiskReport {
    let files_changed = diffs.files.len();
    let lines_changed = diffs.total_additions + diffs.total_deletions;
    let sql_findings = blast.map_or(0, |b| b.sql_findings.len());
    let call_graph_edges = blast.map_or(0, |b| b.call_graph.len());

    let primary_paths: Vec<String> = diffs
        .files
        .iter()
        .filter(|f| f.repo == "primary")
        .map(|f| f.path.clone())
        .collect();
    let hotspots = compute_git_churn(root, &primary_paths, budget.warn_churn_commits);

    let mut budget_violations = Vec::new();
    if let Some(max_f) = budget.max_files
        && files_changed > max_f
    {
        budget_violations.push(format!(
            "Diff touches {files_changed} file(s), exceeding budget.max_files ({max_f})."
        ));
    }
    if let Some(max_l) = budget.max_lines
        && lines_changed > max_l
    {
        budget_violations.push(format!(
            "Diff changes {lines_changed} line(s), exceeding budget.max_lines ({max_l})."
        ));
    }

    let score = (files_changed as u32)
        .saturating_mul(3)
        .saturating_add(((lines_changed / 50) as u32).saturating_mul(2))
        .saturating_add((hotspots.len() as u32).saturating_mul(15))
        .saturating_add((sql_findings as u32).saturating_mul(10))
        .saturating_add((call_graph_edges as u32).saturating_mul(3))
        .saturating_add((budget_violations.len() as u32).saturating_mul(30));

    let recommended_risk = if score >= 60 {
        "CRITICAL"
    } else if score >= 30 {
        "HIGH"
    } else if score >= 10 {
        "MEDIUM"
    } else {
        "LOW"
    }
    .to_string();

    DiffRiskReport {
        files_changed,
        lines_changed,
        sql_findings,
        call_graph_edges,
        hotspots,
        budget_violations,
        score,
        recommended_risk,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::FileDiff;

    #[test]
    fn assess_diff_risk_zero_changes_is_low() {
        let dir = tempfile::tempdir().unwrap();
        let diffs = DiffBundle::default();
        let budget = DiffBudgetConfig::default();

        let report = assess_diff_risk(dir.path(), &diffs, None, &budget);
        assert_eq!(report.score, 0);
        assert_eq!(report.recommended_risk, "LOW");
        assert!(report.budget_violations.is_empty());
    }

    #[test]
    fn assess_diff_risk_scores_bands_and_budget_violations() {
        let dir = tempfile::tempdir().unwrap();
        let make_file = |path: &str| FileDiff {
            repo: "primary".to_string(),
            path: path.to_string(),
            status: "M".to_string(),
            additions: 50,
            deletions: 0,
            hunks: Vec::new(),
        };
        let diffs = DiffBundle {
            files: vec![
                make_file("src/a.rs"),
                make_file("src/b.rs"),
                make_file("src/c.rs"),
            ],
            total_additions: 150,
            total_deletions: 50,
            diff_sha256: String::new(),
            has_non_state_changes: true,
        };
        let budget = DiffBudgetConfig {
            max_files: Some(2),
            max_lines: Some(100),
            warn_churn_commits: 5,
        };

        let report = assess_diff_risk(dir.path(), &diffs, None, &budget);
        assert_eq!(report.budget_violations.len(), 2);
        assert_eq!(report.score, 77);
        assert_eq!(report.recommended_risk, "CRITICAL");
    }
}
