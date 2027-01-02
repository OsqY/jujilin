use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::cli::AdapterKind;
use crate::config::GitPolicyConfig;
use crate::git_policy;

#[derive(Debug, Default)]
pub struct SetupReport {
    pub created: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
}

const STARTER_CONFIG: &str = r##"# jujilin configuration — general-purpose verification & change-control harness
project:
  name: "my-project"
  description: "Large codebase, monolith, or multi-service system"

# When true, edits are blocked by hooks if no active jujilin run exists.
strict_gate: false

# When true, approved edits are locked strictly to `dossier.proposed_fix.files_to_modify`.
enforce_planned_files: false

# Conversation/report language: "auto" (detects from dossier/scope), "en", "es", "pt", "fr", "de".
language: "auto"

# Model tier & reasoning effort delegation policy for subagents:
# - scoped_subtask: use low model / low effort when clear context & file:line brief are provided.
# - no_context_discovery: use high model / high effort for open-ended bugfixes or blind audits.
routing:
  scoped_subtask:
    model_tier: "low"
    effort: "low"
  complex_synthesis:
    model_tier: "medium"
    effort: "medium"
  no_context_discovery:
    model_tier: "high"
    effort: "high"

# Automatic CLI version checks (cached, non-blocking; opt out with JUJILIN_NO_UPDATE_CHECK=1).
updates:
  auto_check: true
  check_interval_hours: 24

# Optional TUI color palette (HTML reports stay untouched; switch live in TUI with P or :palette).
# tui:
#   palette: "catppuccin"  # default | catppuccin | catppuccin-latte | tokyo-night | nord | dracula | gruvbox | rose-pine | kanagawa | solarized | one-dark

# Optional project-specific guidelines shown in HTML reports (Chapter 1 + sign-off checklist) and briefs.
guidelines: []
# - "Never change rounding precision without updating invoice snapshot tests"
# - title: "Preserve audit trail columns"
#   severity: "HIGH"
#   category: "compliance"
#   description: "All UPDATE paths must populate updated_at and updated_by."
#   check_item: "Verified updated_at and updated_by remain populated"
#   require_signoff: true
#   modules: ["billing"]

# Optional diff-risk & blast-radius budget (enforced by `jujilin ci check`).
# budget:
#   max_files: 10
#   max_lines: 400
#   warn_churn_commits: 10

# Optional HTML report branding. Omit or leave commented out for the default neutral theme.
# branding:
#   company_name: "Acme Corp"
#   logo: "assets/logo.png"        # PNG/JPEG/WebP/GIF/SVG (auto-extracts WCAG-safe colors!)
#   favicon: "assets/favicon.ico"  # Optional; defaults to logo if omitted
#   palette_mode: "auto"           # "auto" or "manual"
#   theme: "auto"                  # "auto" (OS prefers-color-scheme), "dark", or "light"
#   colors:
#     primary: "#2563eb"
#     accent: "#0ea5e9"

# Always-checked external repositories (optional).
external_projects: []
# - name: "shared-auth-service"
#   path: "../shared-auth-service"
#   role: "Token validation & session contract consumer"
#   coupling: ["http:/api/session", "event:user.updated"]

# Optional live database introspection, permissioned queries, and shadow dry-runs.
# Prefer `dsn_env` so credentials are never written to config or reports.
databases: []
# - name: "erp_staging"
#   engine: "postgres"           # sqlite | postgres | mysql | mssql | oracle
#   dsn_env: "JUJILIN_DB_DSN"
#   schemas: ["public"]
#   permissions:
#     access_mode: "read_only"   # deny | metadata_only | read_only | dry_run_rollback | read_write
#     allow_select: true
#     allow_dry_run: false       # set true ONLY on staging/dev DBs for `jujilin db dry-run`
#     allow_dml: false           # INSERT/UPDATE/DELETE (inside ROLLBACK for dry_run_rollback)
#     allow_ddl: false           # DROP/ALTER/CREATE/TRUNCATE
#     allow_stored_proc_exec: false
#     allowed_tables: []         # empty = all tables not in denied_tables
#     denied_tables: ["users", "secrets", "payroll"]
#     max_rows: 100
#     timeout_secs: 15
#     require_approval_for_write: true

# Module topology (optional). Entities become default blast-radius scan symbols.
modules: {}
# billing:
#   paths: ["src/billing/**"]
#   entities: ["invoices", "BillingService"]
#   contracts: ["POST /api/invoices"]
#   external_projects:
#     - name: "tax-adapter"
#       path: "../tax-adapter"
#       role: "Syncs invoice totals and tax metadata"
#       coupling: ["db:invoices", "event:invoice.updated"]

verification:
  commands: []
  # Supports optional "<repo-name>::<command>" syntax for external repos:
  # - "cargo test"
  # - "tax-adapter::npm test"

# Optional git tracking policy (run `jujilin git sync` to apply):
# mode: "local_only" keeps files hidden in .git/info/exclude (never touches .gitignore, never committed)
# mode: "gitignore" manages a block inside .gitignore
git:
  mode: ""
  gitignore: []
  local_only: []
"##;

const LOCAL_ONLY_GIT_BLOCK: &str = r#"git:
  mode: "local_only"
  gitignore: []
  local_only:
    - ".jujilin/"
    - "jujilin.yaml"
    - ".agents/"
    - ".claude/"
    - "AGENTS.md"
    - "CLAUDE.md"
"#;

pub(crate) const STARTER_HOOKS_JSON: &str = r#"{
  "jujilin-gate": {
    "PreToolUse": [
      {
        "matcher": "edit_file|write_file|run_command",
        "hooks": [
          {
            "type": "command",
            "command": "jujilin gate pre-edit",
            "timeout": 15
          }
        ]
      }
    ],
    "Stop": [
      {
        "type": "command",
        "command": "jujilin gate post-edit",
        "timeout": 15
      }
    ]
  }
}
"#;

pub(crate) const CLAUDE_SETTINGS_JSON: &str = r#"{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write|Bash",
        "hooks": [
          {
            "type": "command",
            "command": "jujilin gate pre-edit --protocol claude"
          }
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "jujilin gate post-edit --protocol claude"
          }
        ]
      }
    ]
  }
}
"#;

pub(crate) const STARTER_SKILL_MD: &str = r#"---
name: jujilin-verify
description: >-
  Mandatory pre-edit investigation, cross-project impact check, live DB introspection,
  subagent briefs, characterization snapshots, and HTML verification book workflow enforced by jujilin.
---

# jujilin Verification Workflow

Follow these steps strictly for every non-trivial bug fix or feature request:

1. **Initialize scope (include all intervening external repos):**
   ```bash
   jujilin init --task <id> --title "<summary>" [--module <name>] [--symbol <pattern>] [--external-repo name=/path/to/repo]
   jujilin scan
   jujilin db inspect   # if databases are configured or --engine/--dsn-env is available
   ```
   If you discover another intervening repo mid-investigation, register it immediately:
   ```bash
   jujilin scope add-repo name=/path/to/repo --coupling "db:table"
   jujilin scan
   ```

2. **Investigate before editing (read-only + isolated subagents):**
   - Generate bounded per-repo briefs (includes SQL/stored-proc findings, live DB objects, and call-graph callers):
     ```bash
     jujilin brief --all
     ```
   - Fan out one isolated read-only investigator per brief (`.jujilin/runs/<id>/briefs/*.md`).
   - Trace entry point, inputs, defaults, validation, transforms, DB triggers/stored procedures/FKs, and API/event contracts.
   - Optionally capture baseline characterization output before changing code:
     ```bash
     jujilin snapshot before --name <case> --cmd "<repro command>"
     ```

3. **Populate `dossier.json` atomically with `jujilin record`, validate, and render:**
   - Use `jujilin record problem|step|diagnostic|impact|edge-case|fix` so subagents never clobber `dossier.json`.
   - For every edge case, always include **how/where it happens** (`--context`), a **concrete input/payload/SQL row example** (`--example`), **expected behavior** (`--expected`), and **exact `file:line` references** (`--ref`).
   - Run:
     ```bash
     jujilin validate --stage pre-edit
     jujilin render --stage pre-edit
     ```
   - Stop and share `01-pre-edit-review.html` (or `jujilin open --stage pre-edit`) with the user so they can approve via `jujilin approve --run <id> --sha <sha>`.

4. **Implement, verify, snapshot diff, and render the final HTML book:**
   - Apply the approved minimal change.
   - Run deterministic verification (binds results to the current git diff SHA):
     ```bash
     jujilin verify [--cmd "<test command>"]
     jujilin snapshot after --name <case> --cmd "<repro command>"
     ```
   - Update `dossier.json` with `stage: "final"` and edge-case resolutions, then run:
     ```bash
     jujilin validate --stage final
     jujilin render --stage final
     jujilin portal
     ```
   - Present `02-final-verification.html` with the summary of verified results.

5. **Unbiased handoff & blind audit (optional / recommended for high-risk work):**
   ```bash
   jujilin audit brief --run <id>    # strips prior agent claims (or: jujilin handoff --blind)
   jujilin audit record --verdict PASS|CONCERNS|REJECT --reviewer fresh-agent --summary "..."
   jujilin cache status              # inspect local incremental scan & DB TTL caches
   ```

6. **Conversation Language & Model/Effort Delegation Policy:**
   - **Language:** Write all dossier text, edge cases, diagnostics, and audit summaries in the **user's conversation language**, and pass `--lang <es|en|pt|fr|de|auto>` (or set `language` in `jujilin.yaml`) so HTML books and Markdown briefs use matching localized, human-readable labels.
   - **Model/Effort Routing:** Follow the `Recommended Model & Effort Delegation` section emitted in every `jujilin brief`, `audit brief`, and `handoff`:
     - **Low model / Low effort:** Use when delegating tightly scoped subtasks with strong context, clear instructions, and exact `file:line` pointers from a brief.
     - **High model / High effort:** Use for open-ended / no-context bugfixes, root-cause discovery, large multi-repo synthesis, and blind adversarial audits.
"#;

pub(crate) const STARTER_AGENTS_MD: &str = r#"# Project Verification Rules (jujilin)

Before editing source code (via file tools or mutating shell commands) for any bug fix or feature:
1. Initialize a run with `jujilin init` (passing `--external-repo` for any intervening external project and `--lang` to match the conversation language).
2. Run `jujilin scan`, optional `jujilin db inspect`, and `jujilin brief --all` to isolate per-repo blast-radius, stored procedures, triggers, call-graph, and contract findings.
3. Delegate tightly scoped briefs with exact context to **low-tier / low-effort** subagents; keep open-ended / no-context bugfixes, root-cause discovery, and blind audits on **high-tier / high-effort** models.
4. Fill `.jujilin/runs/<id>/dossier.json` in the user's conversation language, run `jujilin validate --stage pre-edit`, and `jujilin render --stage pre-edit`.
5. Do not modify source files until the user approves the rendered HTML book via `jujilin approve`.
6. After editing, run `jujilin verify`, update `dossier.json` to `stage: "final"`, and run `jujilin render --stage final`.
"#;

fn write_file_if_allowed(path: &Path, content: &str, force: bool, report: &mut SetupReport) -> Result<()> {
    if path.exists() && !force {
        report.skipped.push(path.to_path_buf());
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content).with_context(|| format!("Failed to write {}", path.display()))?;
    report.created.push(path.to_path_buf());
    Ok(())
}

pub fn run_setup(
    root: &Path,
    adapter: AdapterKind,
    local_only: bool,
    force: bool,
) -> Result<SetupReport> {
    let mut report = SetupReport::default();
    fs::create_dir_all(root)?;
    let cfg_text = if local_only {
        STARTER_CONFIG.replace(
            "git:\n  mode: \"\"\n  gitignore: []\n  local_only: []\n",
            LOCAL_ONLY_GIT_BLOCK,
        )
    } else {
        STARTER_CONFIG.to_string()
    };
    write_file_if_allowed(&root.join("jujilin.yaml"), &cfg_text, force, &mut report)?;

    if matches!(adapter, AdapterKind::Antigravity | AdapterKind::All) {
        write_file_if_allowed(
            &root.join(".agents/hooks.json"),
            STARTER_HOOKS_JSON,
            force,
            &mut report,
        )?;
        write_file_if_allowed(
            &root.join(".agents/skills/jujilin-verify/SKILL.md"),
            STARTER_SKILL_MD,
            force,
            &mut report,
        )?;
        write_file_if_allowed(&root.join("AGENTS.md"), STARTER_AGENTS_MD, force, &mut report)?;
    }

    if matches!(adapter, AdapterKind::Claude | AdapterKind::All) {
        write_file_if_allowed(
            &root.join(".claude/settings.json"),
            CLAUDE_SETTINGS_JSON,
            force,
            &mut report,
        )?;
        write_file_if_allowed(&root.join("CLAUDE.md"), STARTER_AGENTS_MD, force, &mut report)?;
    }

    if local_only {
        let policy = GitPolicyConfig {
            mode: "local_only".to_string(),
            gitignore: Vec::new(),
            local_only: git_policy::default_local_only_paths(),
        };
        let _ = git_policy::sync_git_policy(root, &policy)?;
    }

    let adapters = match adapter {
        AdapterKind::Antigravity => vec!["antigravity".to_string()],
        AdapterKind::Claude => vec!["claude".to_string()],
        AdapterKind::All => vec!["antigravity".to_string(), "claude".to_string()],
    };
    let _ = crate::updater::write_setup_meta(root, adapters);

    Ok(report)
}
