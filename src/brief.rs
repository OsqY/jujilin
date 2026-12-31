use std::fmt::Write as _;

use crate::db::LiveDbReport;
use crate::scanner::BlastRadiusReport;
use crate::state::Scope;

const MAX_MATCHES_IN_BRIEF: usize = 60;
const MAX_STRUCTURAL_IN_BRIEF: usize = 40;
const MAX_DB_IN_BRIEF: usize = 40;

/// Build a dedicated Markdown brief for live database objects (stored procedures, triggers, views, FKs).
pub fn build_database_brief(scope: &Scope, live_db: &LiveDbReport) -> String {
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "# Live Database Audit Brief");
    let _ = writeln!(out);
    let _ = writeln!(out, "- **Task:** `{}` — {}", scope.task_id, scope.title);
    let _ = writeln!(out, "- **Databases Inspected:** {}", live_db.databases_inspected);
    let _ = writeln!(out, "- **Objects Matched:** {}", live_db.objects.len());
    let _ = writeln!(out);

    for obj in live_db.objects.iter().take(MAX_DB_IN_BRIEF) {
        let parent = if obj.parent_table.is_empty() {
            String::new()
        } else {
            format!(" on `{}`", obj.parent_table)
        };
        let _ = writeln!(
            out,
            "## [{}] `{}.{}`{parent} ({})",
            obj.kind.to_ascii_uppercase(),
            obj.database,
            obj.name,
            obj.engine
        );
        if !obj.definition.trim().is_empty() {
            let _ = writeln!(out, "```sql\n{}\n```", obj.definition);
        }
        let _ = writeln!(out);
    }

    out
}

/// Build a bounded Markdown investigation brief for a single repo so an isolated
/// read-only subagent can audit it without loading the entire multi-repo workspace.
pub fn build_repo_brief(
    scope: &Scope,
    blast: Option<&BlastRadiusReport>,
    repo_name: &str,
) -> String {
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "# Investigation Brief: `{repo_name}`");
    let _ = writeln!(out);
    let _ = writeln!(out, "- **Task:** `{}` — {}", scope.task_id, scope.title);
    let _ = writeln!(out, "- **Primary Project:** {}", scope.project_name);

    if repo_name == "primary" {
        let _ = writeln!(out, "- **Repo Path:** `{}`", scope.primary_repo);
        let _ = writeln!(out, "- **Role:** Primary repository under change");
    } else if let Some(ext) = scope.external_projects.iter().find(|e| e.name == repo_name) {
        let _ = writeln!(out, "- **Repo Path:** `{}`", ext.path);
        if !ext.role.trim().is_empty() {
            let _ = writeln!(out, "- **Role:** {}", ext.role);
        }
        if !ext.coupling.is_empty() {
            let _ = writeln!(out, "- **Declared Coupling:** {}", ext.coupling.join(", "));
        }
    }

    if !scope.symbols.is_empty() {
        let _ = writeln!(out, "- **Tracked Symbols:** {}", scope.symbols.join(", "));
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "## Required Audit Questions");
    let _ = writeln!(out, "1. How does `{repo_name}` read, write, default, validate, or transform the tracked symbols?");
    let _ = writeln!(out, "2. Are there hidden side effects (DB triggers, FK cascades, views, stored procedures, jobs, events, webhooks)?");
    let _ = writeln!(out, "3. Which invariants or contracts could break if the primary change lands?");
    let _ = writeln!(out, "4. Cite exact `file:line` references for every claim.");
    let _ = writeln!(out);

    if let Some(report) = blast {
        let repo_matches: Vec<_> = report
            .matches
            .iter()
            .filter(|m| m.repo == repo_name)
            .collect();
        let _ = writeln!(
            out,
            "## Deterministic Matches ({} found{})",
            repo_matches.len(),
            if repo_matches.len() > MAX_MATCHES_IN_BRIEF {
                format!(", showing first {MAX_MATCHES_IN_BRIEF}")
            } else {
                String::new()
            }
        );
        if repo_matches.is_empty() {
            let _ = writeln!(out, "_No literal/regex symbol hits found in this repo. Verify manually if coupling is indirect (dynamic SQL, env config, queue names)._");
        } else {
            for m in repo_matches.iter().take(MAX_MATCHES_IN_BRIEF) {
                let _ = writeln!(out, "- `{}:{}` (`{}`) — `{}`", m.path, m.line, m.symbol, m.snippet);
            }
        }
        let _ = writeln!(out);

        let sql_hits: Vec<_> = report
            .sql_findings
            .iter()
            .filter(|f| f.repo == repo_name)
            .collect();
        if !sql_hits.is_empty() {
            let _ = writeln!(out, "## SQL & Data-Layer Findings ({})", sql_hits.len());
            for f in sql_hits.iter().take(MAX_STRUCTURAL_IN_BRIEF) {
                let _ = writeln!(
                    out,
                    "- **[{}]** `{}:{}` (`{}`) — `{}`",
                    f.kind.to_ascii_uppercase(),
                    f.path,
                    f.line,
                    f.entity,
                    f.snippet
                );
            }
            let _ = writeln!(out);
        }

        let contract_hits: Vec<_> = report
            .contract_findings
            .iter()
            .filter(|f| f.repo == repo_name)
            .collect();
        if !contract_hits.is_empty() {
            let _ = writeln!(out, "## API & Event Contract Findings ({})", contract_hits.len());
            for f in contract_hits.iter().take(MAX_STRUCTURAL_IN_BRIEF) {
                let _ = writeln!(
                    out,
                    "- **[{}]** `{}:{}` (`{}`) — `{}`",
                    f.kind.to_ascii_uppercase(),
                    f.path,
                    f.line,
                    f.symbol,
                    f.snippet
                );
            }
            let _ = writeln!(out);
        }

        let cg_hits: Vec<_> = report
            .call_graph
            .iter()
            .filter(|e| e.caller_repo == repo_name)
            .collect();
        if !cg_hits.is_empty() {
            let _ = writeln!(out, "## Call-Graph Callers ({})", cg_hits.len());
            for e in cg_hits.iter().take(MAX_STRUCTURAL_IN_BRIEF) {
                let _ = writeln!(
                    out,
                    "- **[HOP {}]** `{}` -> `{}` (`{}:{}`)",
                    e.hop, e.caller_symbol, e.callee_symbol, e.caller_file, e.caller_line
                );
            }
            let _ = writeln!(out);
        }
    } else {
        let _ = writeln!(out, "_No `blast-radius.json` found yet. Run `jujilin scan` first for targeted file:line hits._");
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## Return Format (for `dossier.json`)");
    let _ = writeln!(out, "```json");
    if repo_name == "primary" {
        let _ = writeln!(
            out,
            r#"{{
  "workflow_steps": [
    {{
      "order": 1,
      "layer": "entry|validation|domain|persistence",
      "component": "...",
      "location": "path/to/file:line",
      "inputs": "...",
      "defaults_and_transforms": "...",
      "outputs_and_side_effects": "..."
    }}
  ],
  "edge_cases": [
    {{
      "id": "EC-01",
      "category": "defaults|concurrency|triggers|contract",
      "title": "...",
      "severity": "LOW|MEDIUM|HIGH|CRITICAL",
      "scenario": "...",
      "mitigation": "...",
      "status": "needs_human_check"
    }}
  ]
}}"#
        );
    } else {
        let _ = writeln!(
            out,
            r#"{{
  "project": "{repo_name}",
  "checked": true,
  "coupling": "db:...|http:...|event:...",
  "risk": "LOW|MEDIUM|HIGH|CRITICAL",
  "analysis": "Explain how this project interacts with the change and what breaks or stays safe.",
  "references": ["path/to/file:line"],
  "action_required": "None | <required update>"
}}"#
        );
    }
    let _ = writeln!(out, "```");

    out
}
