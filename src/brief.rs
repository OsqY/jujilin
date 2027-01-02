use std::fmt::Write as _;

use crate::config::{ResolvedGuideline, RoutingConfig};
use crate::db::LiveDbReport;
use crate::i18n::{Lang, detect_lang_from_text};
use crate::routing;
use crate::scanner::BlastRadiusReport;
use crate::state::Scope;

const MAX_MATCHES_IN_BRIEF: usize = 60;
const MAX_STRUCTURAL_IN_BRIEF: usize = 40;
const MAX_DB_IN_BRIEF: usize = 40;

/// Build a dedicated Markdown brief for live database objects (auto-detects language).
pub fn build_database_brief(scope: &Scope, live_db: &LiveDbReport) -> String {
    let lang = detect_lang_from_text(&scope.title);
    build_database_brief_with_options(scope, live_db, lang, &RoutingConfig::default())
}

pub fn build_database_brief_with_options(
    scope: &Scope,
    live_db: &LiveDbReport,
    lang: Lang,
    routing_cfg: &RoutingConfig,
) -> String {
    let s = lang.strings();
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "# {}", s.brief_db_heading);
    let _ = writeln!(out);
    let _ = writeln!(out, "- **{}:** `{}` — {}", s.brief_task, scope.task_id, scope.title);
    let _ = writeln!(out, "- **{}:** {}", s.brief_dbs_inspected, live_db.databases_inspected);
    let _ = writeln!(out, "- **{}:** {}", s.brief_objects_matched, live_db.objects.len());
    let _ = writeln!(out);

    let advice = routing::recommend_for_database_brief(live_db, routing_cfg, lang);
    out.push_str(&routing::render_delegation_markdown(&advice, lang));

    for obj in live_db.objects.iter().take(MAX_DB_IN_BRIEF) {
        let parent = if obj.parent_table.is_empty() {
            String::new()
        } else {
            format!(" → `{}`", obj.parent_table)
        };
        let _ = writeln!(
            out,
            "## [{}] `{}.{}`{parent} ({})",
            lang.finding_kind_label(&obj.kind),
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

/// Build a bounded Markdown investigation brief for a single repo (auto-detects language).
pub fn build_repo_brief(
    scope: &Scope,
    blast: Option<&BlastRadiusReport>,
    repo_name: &str,
) -> String {
    let lang = detect_lang_from_text(&scope.title);
    build_repo_brief_with_options(scope, blast, repo_name, lang, &RoutingConfig::default())
}

pub fn build_repo_brief_with_options(
    scope: &Scope,
    blast: Option<&BlastRadiusReport>,
    repo_name: &str,
    lang: Lang,
    routing_cfg: &RoutingConfig,
) -> String {
    let s = lang.strings();
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "# {}: `{repo_name}`", s.brief_repo_heading);
    let _ = writeln!(out);
    let _ = writeln!(out, "- **{}:** `{}` — {}", s.brief_task, scope.task_id, scope.title);
    let _ = writeln!(out, "- **{}:** {}", s.brief_primary_project, scope.project_name);

    if repo_name == "primary" {
        let _ = writeln!(out, "- **{}:** `{}`", s.brief_repo_path, scope.primary_repo);
        let _ = writeln!(out, "- **{}:** {}", s.brief_role, s.brief_role_primary);
    } else if let Some(ext) = scope.external_projects.iter().find(|e| e.name == repo_name) {
        let _ = writeln!(out, "- **{}:** `{}`", s.brief_repo_path, ext.path);
        if !ext.role.trim().is_empty() {
            let _ = writeln!(out, "- **{}:** {}", s.brief_role, ext.role);
        }
        if !ext.coupling.is_empty() {
            let _ = writeln!(out, "- **{}:** {}", s.brief_coupling, ext.coupling.join(", "));
        }
    }

    if !scope.symbols.is_empty() {
        let _ = writeln!(out, "- **{}:** {}", s.brief_symbols, scope.symbols.join(", "));
    }
    let _ = writeln!(out);

    let advice = routing::recommend_for_repo_brief(scope, blast, repo_name, routing_cfg, lang);
    out.push_str(&routing::render_delegation_markdown(&advice, lang));

    let _ = writeln!(out, "## {}", s.brief_questions_heading);
    match lang {
        Lang::Es => {
            let _ = writeln!(out, "1. ¿Cómo lee, escribe, valida, transforma o asigna valores por defecto `{repo_name}` sobre los símbolos rastreados?");
            let _ = writeln!(out, "2. ¿Existen efectos secundarios ocultos (disparadores SQL, claves foráneas en cascada, vistas, procedimientos almacenados, trabajos, eventos, webhooks)?");
            let _ = writeln!(out, "3. ¿Qué invariantes o contratos podrían romperse si se aplica el cambio principal?");
            let _ = writeln!(out, "4. Cita referencias exactas `archivo:línea` para cada afirmación.");
        }
        _ => {
            let _ = writeln!(out, "1. How does `{repo_name}` read, write, default, validate, or transform the tracked symbols?");
            let _ = writeln!(out, "2. Are there hidden side effects (DB triggers, FK cascades, views, stored procedures, jobs, events, webhooks)?");
            let _ = writeln!(out, "3. Which invariants or contracts could break if the primary change lands?");
            let _ = writeln!(out, "4. Cite exact `file:line` references for every claim.");
        }
    }
    let _ = writeln!(out);

    if let Some(report) = blast {
        let repo_matches: Vec<_> = report
            .matches
            .iter()
            .filter(|m| m.repo == repo_name)
            .collect();
        let _ = writeln!(
            out,
            "## {} ({}{})",
            s.brief_matches_heading,
            repo_matches.len(),
            if repo_matches.len() > MAX_MATCHES_IN_BRIEF {
                format!(", max {MAX_MATCHES_IN_BRIEF}")
            } else {
                String::new()
            }
        );
        if repo_matches.is_empty() {
            match lang {
                Lang::Es => {
                    let _ = writeln!(out, "_No se encontraron coincidencias literales en este repositorio. Verificar manualmente acoplamiento indirecto (SQL dinámico, variables de entorno, colas)._");
                }
                _ => {
                    let _ = writeln!(out, "_No literal/regex symbol hits found in this repo. Verify manually if coupling is indirect (dynamic SQL, env config, queue names)._");
                }
            }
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
            let _ = writeln!(out, "## {} ({})", s.brief_sql_heading, sql_hits.len());
            for f in sql_hits.iter().take(MAX_STRUCTURAL_IN_BRIEF) {
                let _ = writeln!(
                    out,
                    "- **[{}]** `{}:{}` (`{}`) — `{}`",
                    lang.finding_kind_label(&f.kind),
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
            let _ = writeln!(out, "## {} ({})", s.brief_contract_heading, contract_hits.len());
            for f in contract_hits.iter().take(MAX_STRUCTURAL_IN_BRIEF) {
                let _ = writeln!(
                    out,
                    "- **[{}]** `{}:{}` (`{}`) — `{}`",
                    lang.finding_kind_label(&f.kind),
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
            let _ = writeln!(out, "## {} ({})", s.brief_callgraph_heading, cg_hits.len());
            for e in cg_hits.iter().take(MAX_STRUCTURAL_IN_BRIEF) {
                let _ = writeln!(
                    out,
                    "- **[{} {}]** `{}` -> `{}` (`{}:{}`)",
                    s.th_hop, e.hop, e.caller_symbol, e.callee_symbol, e.caller_file, e.caller_line
                );
            }
            let _ = writeln!(out);
        }
    } else {
        match lang {
            Lang::Es => {
                let _ = writeln!(out, "_Aún no existe `blast-radius.json`. Ejecuta `jujilin scan` primero para obtener referencias exactas archivo:línea._");
            }
            _ => {
                let _ = writeln!(out, "_No `blast-radius.json` found yet. Run `jujilin scan` first for targeted file:line hits._");
            }
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## {} (`dossier.json`)", s.brief_return_heading);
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
      "context": "How and where this condition is reached (caller, form, trigger, concurrency window)",
      "example": "Concrete input payload, SQL row, or repro sequence",
      "expected_behavior": "What should happen once handled",
      "references": ["path/to/file:line"],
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

/// Append resolved project/module/external-project guidelines to a Markdown brief.
pub fn append_guidelines_section(out: &mut String, guidelines: &[ResolvedGuideline], lang: Lang) {
    if guidelines.is_empty() {
        return;
    }
    let s = lang.strings();
    let _ = writeln!(out);
    let _ = writeln!(out, "## {}", s.project_guidelines);
    for g in guidelines {
        let sev = if g.severity.trim().is_empty() {
            String::new()
        } else {
            format!(" [{}]", lang.risk_label(&g.severity))
        };
        let desc = if g.description.trim().is_empty() {
            String::new()
        } else {
            format!(" — {}", g.description)
        };
        let _ = writeln!(out, "- **[{}]**{sev} {}{desc}", g.scope_label, g.title);
    }
}

/// Append matched institutional tribal-knowledge memory entries to a Markdown brief.
pub fn append_memory_section(out: &mut String, memories: &[crate::memory::MemoryMatch]) {
    if memories.is_empty() {
        return;
    }
    let _ = writeln!(out);
    out.push_str(&crate::memory::render_memory_markdown(memories));
}
