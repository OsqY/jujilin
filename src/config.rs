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

    /// Optional TUI appearance settings (color palette).
    #[serde(default)]
    pub tui: TuiConfig,

    /// Optional diff-risk & blast-radius budget enforced in CI and surfaced in status/TUI.
    #[serde(default)]
    pub budget: DiffBudgetConfig,

    /// Custom project-wide verification & review guidelines rendered in HTML reports, sign-off checklists, and briefs.
    #[serde(default)]
    pub guidelines: Vec<GuidelineEntry>,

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
    /// Granular permissions controlling how jujilin and MCP agents interact with this database.
    #[serde(default)]
    pub permissions: DatabasePermissions,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatabasePermissions {
    /// "deny" | "metadata_only" | "read_only" (default) | "dry_run_rollback" | "read_write"
    #[serde(default = "default_db_access_mode")]
    pub access_mode: String,
    #[serde(default = "default_true")]
    pub allow_select: bool,
    #[serde(default)]
    pub allow_dry_run: bool,
    #[serde(default)]
    pub allow_dml: bool,
    #[serde(default)]
    pub allow_ddl: bool,
    #[serde(default)]
    pub allow_stored_proc_exec: bool,
    #[serde(default)]
    pub allowed_tables: Vec<String>,
    #[serde(default)]
    pub denied_tables: Vec<String>,
    #[serde(default = "default_db_max_rows")]
    pub max_rows: usize,
    #[serde(default = "default_db_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default = "default_true")]
    pub require_approval_for_write: bool,
}

fn default_db_access_mode() -> String {
    "read_only".to_string()
}

fn default_db_max_rows() -> usize {
    100
}

fn default_db_timeout_secs() -> u64 {
    15
}

impl Default for DatabasePermissions {
    fn default() -> Self {
        Self {
            access_mode: default_db_access_mode(),
            allow_select: true,
            allow_dry_run: false,
            allow_dml: false,
            allow_ddl: false,
            allow_stored_proc_exec: false,
            allowed_tables: Vec::new(),
            denied_tables: Vec::new(),
            max_rows: default_db_max_rows(),
            timeout_secs: default_db_timeout_secs(),
            require_approval_for_write: true,
        }
    }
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TuiConfig {
    /// Terminal UI color palette preset:
    /// "default" | "catppuccin" | "catppuccin-latte" | "tokyo-night" | "nord" | "dracula" | "gruvbox" | "rose-pine" | "kanagawa" | "solarized" | "one-dark"
    #[serde(default)]
    pub palette: String,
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
    /// Module-specific guidelines included whenever a run activates this module.
    #[serde(default)]
    pub guidelines: Vec<GuidelineEntry>,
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
    /// Guidelines specific to this external project when it participates in a run.
    #[serde(default)]
    pub guidelines: Vec<GuidelineEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum GuidelineEntry {
    Text(String),
    Detailed(GuidelineItem),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuidelineItem {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub check_item: String,
    #[serde(default = "default_true")]
    pub require_signoff: bool,
    /// Optional module allowlist: when non-empty, applies only if one of these modules is active.
    #[serde(default)]
    pub modules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedGuideline {
    pub scope_label: String,
    pub title: String,
    pub category: String,
    pub severity: String,
    pub description: String,
    pub check_item: Option<String>,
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

    /// Resolve all project-wide, active-module, and active external-project guidelines for `scope`.
    pub fn resolve_guidelines(&self, scope: &crate::state::Scope) -> Vec<ResolvedGuideline> {
        let mut out = Vec::new();
        let project_scope = if self.project.name.trim().is_empty() {
            "project".to_string()
        } else {
            self.project.name.trim().to_string()
        };

        let push_entry = |out: &mut Vec<ResolvedGuideline>, scope_label: &str, entry: &GuidelineEntry| {
            match entry {
                GuidelineEntry::Text(t) => {
                    let text = t.trim();
                    if !text.is_empty() {
                        out.push(ResolvedGuideline {
                            scope_label: scope_label.to_string(),
                            title: text.to_string(),
                            category: String::new(),
                            severity: String::new(),
                            description: String::new(),
                            check_item: Some(text.to_string()),
                        });
                    }
                }
                GuidelineEntry::Detailed(d) => {
                    let title = if !d.title.trim().is_empty() {
                        d.title.trim().to_string()
                    } else {
                        d.description.trim().to_string()
                    };
                    if title.is_empty() && d.description.trim().is_empty() {
                        return;
                    }
                    let check_item = if d.require_signoff {
                        let c = if !d.check_item.trim().is_empty() {
                            d.check_item.trim().to_string()
                        } else if !title.is_empty() {
                            title.clone()
                        } else {
                            d.description.trim().to_string()
                        };
                        Some(c)
                    } else {
                        None
                    };
                    out.push(ResolvedGuideline {
                        scope_label: scope_label.to_string(),
                        title,
                        category: d.category.trim().to_string(),
                        severity: d.severity.trim().to_string(),
                        description: if d.title.trim().is_empty() {
                            String::new()
                        } else {
                            d.description.trim().to_string()
                        },
                        check_item,
                    });
                }
            }
        };

        // 1. Project-wide guidelines (filtered by optional `modules:` allowlist).
        for entry in &self.guidelines {
            if let GuidelineEntry::Detailed(d) = entry
                && !d.modules.is_empty()
                && !d.modules.iter().any(|m| scope.modules.contains(m))
            {
                continue;
            }
            push_entry(&mut out, &project_scope, entry);
        }

        // 2. Active module guidelines.
        for mod_name in &scope.modules {
            if let Some(mcfg) = self.modules.get(mod_name) {
                let lbl = format!("module:{mod_name}");
                for entry in &mcfg.guidelines {
                    push_entry(&mut out, &lbl, entry);
                }
            }
        }

        // 3. Active external project guidelines (from global or active modules).
        let active_ext_names: Vec<&str> = scope
            .external_projects
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        for ext in &self.external_projects {
            if active_ext_names.contains(&ext.name.as_str()) {
                let lbl = format!("external:{}", ext.name);
                for entry in &ext.guidelines {
                    push_entry(&mut out, &lbl, entry);
                }
            }
        }
        for mod_name in &scope.modules {
            if let Some(mcfg) = self.modules.get(mod_name) {
                for ext in &mcfg.external_projects {
                    if active_ext_names.contains(&ext.name.as_str()) {
                        let lbl = format!("external:{}", ext.name);
                        for entry in &ext.guidelines {
                            push_entry(&mut out, &lbl, entry);
                        }
                    }
                }
            }
        }

        out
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
