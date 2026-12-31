use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const STATE_DIR: &str = ".jujilin";
pub const ACTIVE_RUN_FILE: &str = "active_run";

pub fn state_root(project_root: &Path) -> PathBuf {
    project_root.join(STATE_DIR)
}

pub fn run_dir(project_root: &Path, task_id: &str) -> PathBuf {
    state_root(project_root).join("runs").join(task_id)
}

pub fn write_active_run(project_root: &Path, task_id: &str) -> Result<()> {
    let dir = state_root(project_root);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join(ACTIVE_RUN_FILE), format!("{task_id}\n"))?;
    Ok(())
}

pub fn read_active_run(project_root: &Path) -> Result<Option<String>> {
    let p = state_root(project_root).join(ACTIVE_RUN_FILE);
    if !p.exists() {
        return Ok(None);
    }
    let s = fs::read_to_string(&p)?.trim().to_string();
    if s.is_empty() {
        Ok(None)
    } else {
        Ok(Some(s))
    }
}

pub fn list_runs(project_root: &Path) -> Result<Vec<String>> {
    let runs_dir = state_root(project_root).join("runs");
    if !runs_dir.exists() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for entry in fs::read_dir(&runs_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && entry.path().join("scope.json").exists()
            && let Some(name) = entry.file_name().to_str()
        {
            ids.push(name.to_string());
        }
    }
    ids.sort();
    Ok(ids)
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(value)?;
    fs::write(path, json).with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(())
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("Failed to read {}", path.display()))?;
    let val = serde_json::from_str(&raw)
        .with_context(|| format!("Failed to parse JSON in {}", path.display()))?;
    Ok(val)
}

pub fn read_optional_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(read_json(path)?))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalProjectEntry {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub coupling: Vec<String>,
    #[serde(default)]
    pub source: String,
}

/// Parse `--external-repo` spec: either `name=/path/to/repo` or `/path/to/repo`.
pub fn resolve_external_spec(raw: &str, base_dir: &Path) -> Result<ExternalProjectEntry> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("--external-repo cannot be empty");
    }

    let (name, raw_path) = if let Some((n, p)) = trimmed.split_once('=') {
        let n = n.trim();
        let p = p.trim();
        if n.is_empty() || p.is_empty() {
            bail!("Invalid --external-repo '{raw}'. Use 'name=/path/to/repo' or '/path/to/repo'.");
        }
        (n.to_string(), p)
    } else {
        let p = Path::new(trimmed);
        let derived = p
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("external")
            .to_string();
        (derived, trimmed)
    };

    let path_obj = Path::new(raw_path);
    let abs = if path_obj.is_absolute() {
        path_obj.to_path_buf()
    } else {
        base_dir.join(path_obj)
    };

    Ok(ExternalProjectEntry {
        name,
        path: abs.to_string_lossy().to_string(),
        role: String::new(),
        coupling: Vec::new(),
        source: "cli:ad-hoc".to_string(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scope {
    pub task_id: String,
    pub title: String,
    #[serde(default)]
    pub project_name: String,
    pub primary_repo: String,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub symbols: Vec<String>,
    #[serde(default)]
    pub external_projects: Vec<ExternalProjectEntry>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Dossier {
    #[serde(default = "default_stage")]
    pub stage: String,
    #[serde(default = "default_risk")]
    pub risk_level: String,
    /// Optional conversation/report language ("en", "es", "pt", "fr", "de", or empty for auto-detect).
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub problem: ProblemSection,
    #[serde(default)]
    pub workflow_map: WorkflowMap,
    #[serde(default)]
    pub diagnostic: DiagnosticSection,
    #[serde(default)]
    pub proposed_fix: ProposedFix,
    #[serde(default)]
    pub external_impacts: Vec<ExternalImpact>,
    #[serde(default)]
    pub edge_cases: Vec<EdgeCase>,
    #[serde(default)]
    pub verification: VerificationSection,
}

fn default_stage() -> String {
    "pre-edit".to_string()
}

fn default_risk() -> String {
    "MEDIUM".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProblemSection {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkflowMap {
    #[serde(default)]
    pub entry_point: String,
    #[serde(default)]
    pub mermaid: String,
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkflowStep {
    #[serde(default)]
    pub order: usize,
    #[serde(default)]
    pub layer: String,
    #[serde(default)]
    pub component: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub inputs: String,
    #[serde(default)]
    pub defaults_and_transforms: String,
    #[serde(default)]
    pub outputs_and_side_effects: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiagnosticSection {
    #[serde(default)]
    pub root_cause: String,
    #[serde(default)]
    pub current_behavior_proof: String,
    #[serde(default)]
    pub evidence: Vec<EvidenceItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvidenceItem {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProposedFix {
    #[serde(default)]
    pub strategy: String,
    #[serde(default)]
    pub files_to_modify: Vec<String>,
    #[serde(default)]
    pub proposed_patch: String,
    #[serde(default)]
    pub rollback_plan: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExternalImpact {
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub coupling: String,
    #[serde(default)]
    pub risk: String,
    #[serde(default)]
    pub analysis: String,
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub action_required: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EdgeCase {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub scenario: String,
    /// Deeper context explaining how, where, and under what conditions this edge case occurs.
    #[serde(default)]
    pub context: String,
    /// Concrete input, payload, SQL row, or reproduction example illustrating the edge case.
    #[serde(default)]
    pub example: String,
    /// Expected correct behavior once handled/fixed.
    #[serde(default)]
    pub expected_behavior: String,
    /// Source/SQL/contract references (`file:line`) involved in this edge case.
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub mitigation: String,
    /// "needs_human_check" | "mitigated" | "verified" | "out_of_scope"
    #[serde(default = "default_edge_status")]
    pub status: String,
    #[serde(default)]
    pub resolution_note: String,
}

fn default_edge_status() -> String {
    "needs_human_check".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VerificationSection {
    #[serde(default)]
    pub commands_run: Vec<CommandResult>,
    #[serde(default)]
    pub behavioral_checks: Vec<BehavioralCheck>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommandResult {
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub exit_code: i32,
    #[serde(default)]
    pub stdout_excerpt: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub verified_diff_sha: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BehavioralCheck {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub after: String,
    #[serde(default)]
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Approval {
    pub task_id: String,
    pub dossier_sha256: String,
    pub approved_by: String,
    pub approved_at: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RenderMeta {
    #[serde(default)]
    pub pre_edit_html: Option<String>,
    #[serde(default)]
    pub pre_edit_sha: Option<String>,
    #[serde(default)]
    pub pre_edit_rendered_at: Option<String>,
    #[serde(default)]
    pub final_html: Option<String>,
    #[serde(default)]
    pub final_sha: Option<String>,
    #[serde(default)]
    pub final_diff_sha: Option<String>,
    #[serde(default)]
    pub final_rendered_at: Option<String>,
}

impl Dossier {
    pub fn starter(scope: &Scope) -> Self {
        let external_impacts = scope
            .external_projects
            .iter()
            .map(|e| ExternalImpact {
                project: e.name.clone(),
                checked: false,
                coupling: if e.coupling.is_empty() {
                    "TBD".to_string()
                } else {
                    e.coupling.join(", ")
                },
                risk: "UNKNOWN".to_string(),
                analysis: String::new(),
                references: Vec::new(),
                action_required: String::new(),
            })
            .collect();

        Self {
            stage: "pre-edit".to_string(),
            risk_level: "MEDIUM".to_string(),
            language: String::new(),
            problem: ProblemSection {
                summary: scope.title.clone(),
                description: "TODO: Describe the exact bug or requirement, affected behavior, and constraints.".to_string(),
                acceptance_criteria: vec!["TODO: Add verifiable acceptance criterion".to_string()],
            },
            workflow_map: WorkflowMap {
                entry_point: "TODO: Route, form, handler, CLI command, or event consumer".to_string(),
                mermaid: String::new(),
                steps: vec![WorkflowStep {
                    order: 1,
                    layer: "input".to_string(),
                    component: "TODO: Entry component".to_string(),
                    location: "path/to/file:line".to_string(),
                    inputs: String::new(),
                    defaults_and_transforms: String::new(),
                    outputs_and_side_effects: String::new(),
                }],
            },
            diagnostic: DiagnosticSection {
                root_cause: "TODO: Explain the root cause and why the system behaves this way.".to_string(),
                current_behavior_proof: "TODO: Record reproduction steps, trace, query output, or failing test.".to_string(),
                evidence: Vec::new(),
            },
            proposed_fix: ProposedFix {
                strategy: "TODO: Describe the minimal fix before editing source files.".to_string(),
                files_to_modify: Vec::new(),
                proposed_patch: String::new(),
                rollback_plan: String::new(),
            },
            external_impacts,
            edge_cases: vec![EdgeCase {
                id: "EC-01".to_string(),
                category: "defaults".to_string(),
                title: "TODO: Edge case title".to_string(),
                severity: "MEDIUM".to_string(),
                scenario: "TODO: When could this break or behave unexpectedly?".to_string(),
                context: String::new(),
                example: String::new(),
                expected_behavior: String::new(),
                references: Vec::new(),
                mitigation: "TODO: How the fix prevents or handles it.".to_string(),
                status: "needs_human_check".to_string(),
                resolution_note: String::new(),
            }],
            verification: VerificationSection::default(),
        }
    }
}

/// Recursively sort JSON object keys for deterministic hashing.
fn canonicalize_value(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, val) in map {
                sorted.insert(k, canonicalize_value(val));
            }
            let out: serde_json::Map<String, serde_json::Value> = sorted.into_iter().collect();
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.into_iter().map(canonicalize_value).collect())
        }
        other => other,
    }
}

/// Compute a canonical SHA-256 hex digest over `scope.json` + `dossier.json`.
pub fn compute_run_hash(scope: &Scope, dossier: &Dossier) -> Result<String> {
    let combined = serde_json::json!({
        "scope": scope,
        "dossier": dossier,
    });
    let canonical = canonicalize_value(combined);
    let bytes = serde_json::to_vec(&canonical)?;
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    Ok(hex::encode(hasher.finalize()))
}
