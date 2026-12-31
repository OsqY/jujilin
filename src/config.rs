use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const CONFIG_FILENAME: &str = "jujilin.yaml";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JujilinConfig {
    #[serde(default)]
    pub project: ProjectMeta,

    /// When true, PreToolUse denies edits if no active run exists.
    #[serde(default)]
    pub strict_gate: bool,

    /// When true, approved PreToolUse edits are restricted strictly to `dossier.proposed_fix.files_to_modify`.
    #[serde(default)]
    pub enforce_planned_files: bool,

    /// Preferred report/brief language ("auto", "en", "es", "pt", "fr", "de").
    #[serde(default)]
    pub language: String,

    /// Model tier & reasoning effort delegation policy for subagents.
    #[serde(default)]
    pub routing: RoutingConfig,

    /// Automatic GitHub Releases update-check settings.
    #[serde(default)]
    pub updates: UpdatesConfig,

    /// Optional diff-risk & blast-radius budget enforced in CI and surfaced in status/TUI.
    #[serde(default)]
    pub budget: DiffBudgetConfig,

    /// Optional branding for generated HTML verification reports.
    #[serde(default)]
    pub branding: Option<BrandingConfig>,

    /// Named modules/areas within the primary project.
    #[serde(default)]
    pub modules: BTreeMap<String, ModuleConfig>,

    /// External repositories that always apply across the project.
    #[serde(default)]
    pub external_projects: Vec<ExternalProjectSpec>,

    /// Optional live database targets for read-only introspection (`jujilin db inspect`).
    #[serde(default)]
    pub databases: Vec<DatabaseConfig>,

    /// Optional default verification commands for documentation/tooling.
    #[serde(default)]
    pub verification: VerificationConfig,

    /// Optional git tracking policy (`.gitignore` vs local-only `.git/info/exclude`).
    #[serde(default)]
    pub git: GitPolicyConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GitPolicyConfig {
    /// "local_only" | "gitignore" | "tracked" (empty leaves git files untouched unless lists are set).
    #[serde(default)]
    pub mode: String,
    /// Patterns managed inside `<root>/.gitignore`.
    #[serde(default)]
    pub gitignore: Vec<String>,
    /// Patterns managed strictly inside `.git/info/exclude` (never touches `.gitignore`, never committed).
    #[serde(default)]
    pub local_only: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub name: String,
    /// "sqlite" | "postgres" | "mysql" | "mssql" | "oracle"
    pub engine: String,
    /// Direct DSN or SQLite file path (avoid committing credentials; prefer `dsn_env`).
    #[serde(default)]
    pub dsn: Option<String>,
    /// Environment variable holding the DSN/connection string.
    #[serde(default)]
    pub dsn_env: Option<String>,
    /// Optional schema allowlist (e.g. ["public", "billing"]).
    #[serde(default)]
    pub schemas: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectMeta {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BrandingConfig {
    #[serde(default)]
    pub company_name: Option<String>,
    #[serde(default)]
    pub logo: Option<PathBuf>,
    #[serde(default)]
    pub favicon: Option<PathBuf>,
    /// "auto" (default) extracts colors from the logo; "manual" uses only overrides/defaults.
    #[serde(default = "default_palette_mode")]
    pub palette_mode: String,
    /// Default HTML report color theme: "auto" (follows OS prefers-color-scheme), "dark", or "light".
    #[serde(default = "default_theme_mode")]
    pub theme: String,
    #[serde(default)]
    pub colors: Option<ColorOverrides>,
}

fn default_palette_mode() -> String {
    "auto".to_string()
}

fn default_theme_mode() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierEffort {
    pub model_tier: String,
    pub effort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingConfig {
    /// Open-ended bugfix / no-context discovery / blind audit (use big model + high effort).
    #[serde(default = "default_high_tier")]
    pub no_context_discovery: TierEffort,
    /// Tightly scoped subtask with clear context & concrete file:line pointers (use low model + low effort).
    #[serde(default = "default_low_tier")]
    pub scoped_subtask: TierEffort,
    /// Cross-file synthesis with moderate context.
    #[serde(default = "default_medium_tier")]
    pub complex_synthesis: TierEffort,
}

fn default_high_tier() -> TierEffort {
    TierEffort {
        model_tier: "high".to_string(),
        effort: "high".to_string(),
    }
}

fn default_medium_tier() -> TierEffort {
    TierEffort {
        model_tier: "medium".to_string(),
        effort: "medium".to_string(),
    }
}

fn default_low_tier() -> TierEffort {
    TierEffort {
        model_tier: "low".to_string(),
        effort: "low".to_string(),
    }
}

impl Default for RoutingConfig {
    fn default() -> Self {
        Self {
            no_context_discovery: default_high_tier(),
            scoped_subtask: default_low_tier(),
            complex_synthesis: default_medium_tier(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdatesConfig {
    /// Automatically check GitHub Releases in the background (cached, non-blocking).
    #[serde(default = "default_true")]
    pub auto_check: bool,
    /// Minimum hours between background update checks.
    #[serde(default = "default_check_interval_hours")]
    pub check_interval_hours: u64,
}

fn default_true() -> bool {
    true
}

fn default_check_interval_hours() -> u64 {
    24
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            check_interval_hours: 24,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffBudgetConfig {
    /// Maximum allowed modified files in a diff before CI fails.
    #[serde(default)]
    pub max_files: Option<usize>,
    /// Maximum allowed added + deleted lines in a diff before CI fails.
    #[serde(default)]
    pub max_lines: Option<usize>,
    /// Commit-count threshold in recent history to flag a file as a churn hotspot.
    #[serde(default = "default_churn_threshold")]
    pub warn_churn_commits: usize,
}

fn default_churn_threshold() -> usize {
    10
}

impl Default for DiffBudgetConfig {
    fn default() -> Self {
        Self {
            max_files: None,
            max_lines: None,
            warn_churn_commits: default_churn_threshold(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ColorOverrides {
    #[serde(default)]
    pub primary: Option<String>,
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModuleConfig {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub entities: Vec<String>,
    #[serde(default)]
    pub contracts: Vec<String>,
    /// Targeted verification commands run when `jujilin verify --smart` detects this module changed.
    #[serde(default)]
    pub verify_commands: Vec<String>,
    #[serde(default)]
    pub external_projects: Vec<ExternalProjectSpec>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalProjectSpec {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub coupling: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VerificationConfig {
    #[serde(default)]
    pub commands: Vec<String>,
}

impl JujilinConfig {
    /// Load `jujilin.yaml` from `root` if present; otherwise return defaults.
    pub fn load_optional(root: &Path) -> Result<Self> {
        let path = root.join(CONFIG_FILENAME);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read config file {}", path.display()))?;
        let cfg: Self = serde_yaml::from_str(&raw)
            .with_context(|| format!("Failed to parse YAML in {}", path.display()))?;
        Ok(cfg)
    }

    pub fn display_project_name(&self, root: &Path) -> String {
        if !self.project.name.trim().is_empty() {
            return self.project.name.trim().to_string();
        }
        root.file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("project")
            .to_string()
    }
}

/// Walk up from `start` to find the nearest ancestor containing `jujilin.yaml`, `.jujilin`, or `.git`.
pub fn find_project_root(start: &Path) -> PathBuf {
    let mut cur = if start.is_file() {
        start.parent().unwrap_or(start).to_path_buf()
    } else {
        start.to_path_buf()
    };

    let original = cur.clone();
    loop {
        if cur.join(CONFIG_FILENAME).exists() || cur.join(".jujilin").exists() {
            return cur;
        }
        if !cur.pop() {
            break;
        }
    }

    let mut cur = original.clone();
    loop {
        if cur.join(".git").exists() {
            return cur;
        }
        if !cur.pop() {
            break;
        }
    }

    original
}
