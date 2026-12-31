use std::fmt::Write as _;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::RoutingConfig;
use crate::db::LiveDbReport;
use crate::diff::{DiffBundle, LineKind};
use crate::i18n::{Lang, detect_lang_from_text};
use crate::routing;
use crate::scanner::BlastRadiusReport;
use crate::state::{Dossier, Scope};
use crate::verify::{SnapshotDiff, VerificationRecord};

const MAX_DIFF_LINES_IN_BRIEF: usize = 250;
const MAX_MATCHES_IN_BRIEF: usize = 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditReport {
    pub audited_at: String,
    pub reviewer: String,
    /// "blind" | "handoff"
    pub mode: String,
    /// "PASS" | "CONCERNS" | "REJECT"
    pub verdict: String,
    pub summary: String,
    pub audited_diff_sha: String,
    #[serde(default)]
    pub bias_guards: Vec<String>,
    #[serde(default)]
    pub findings: Vec<AuditFinding>,
    #[serde(default)]
    pub missed_external_repos: Vec<String>,
    #[serde(default)]
    pub missed_edge_cases: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditFinding {
    pub severity: String,
    pub category: String,
    pub location: String,
    pub description: String,
    pub recommendation: String,
}

/// Parse CLI `--finding` spec: `SEVERITY|CATEGORY|LOCATION|DESCRIPTION|RECOMMENDATION`.
pub fn parse_finding_spec(raw: &str) -> Result<AuditFinding> {
    let parts: Vec<&str> = raw.split('|').map(str::trim).collect();
    if parts.len() < 4 {
        bail!(
            "Invalid --finding '{raw}'. Expected 'SEVERITY|CATEGORY|LOCATION|DESCRIPTION[|RECOMMENDATION]'."
        );
    }
    Ok(AuditFinding {
        severity: parts[0].to_ascii_uppercase(),
        category: parts[1].to_string(),
        location: parts[2].to_string(),
        description: parts[3].to_string(),
        recommendation: parts.get(4).copied().unwrap_or("").to_string(),
    })
}

pub fn default_bias_guards() -> Vec<String> {
    vec![
        "Withheld prior agent diagnostic & root-cause claims".to_string(),
        "Withheld prior agent proposed_fix rationale".to_string(),
        "Withheld prior agent external_impacts conclusions".to_string(),
        "Withheld prior agent edge_cases self-assessment".to_string(),
        "Provided only ground-truth requirement, real git diff, deterministic scan, DB DDL, and test logs".to_string(),
    ]
}

/// Build an anti-bias blind audit brief containing ONLY ground truth.
/// Deliberately excludes `dossier.diagnostic`, `dossier.proposed_fix`, `dossier.external_impacts`,
/// and `dossier.edge_cases` so the auditing agent cannot anchor on a previous agent's claims.
#[allow(clippy::too_many_arguments)]
pub fn build_blind_audit_brief(
    scope: &Scope,
    dossier: &Dossier,
    diffs: &DiffBundle,
    blast: Option<&BlastRadiusReport>,
    live_db: Option<&LiveDbReport>,
    verification: Option<&VerificationRecord>,
    snapshots: &[SnapshotDiff],
) -> String {
    let sample = format!("{} {}", scope.title, dossier.problem.description);
    let lang = Lang::parse(&dossier.language).unwrap_or_else(|| detect_lang_from_text(&sample));
    build_blind_audit_brief_with_options(
        scope,
        dossier,
        diffs,
        blast,
        live_db,
        verification,
        snapshots,
        lang,
        &RoutingConfig::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_blind_audit_brief_with_options(
    scope: &Scope,
    dossier: &Dossier,
    diffs: &DiffBundle,
    blast: Option<&BlastRadiusReport>,
    live_db: Option<&LiveDbReport>,
    verification: Option<&VerificationRecord>,
    snapshots: &[SnapshotDiff],
    lang: Lang,
    routing_cfg: &RoutingConfig,
) -> String {
    let s = lang.strings();
    let mut out = String::with_capacity(8192);
    let _ = writeln!(out, "# {}: `{}`", s.blind_title, scope.task_id);
    let _ = writeln!(out);
    let advice = routing::recommend_for_blind_audit(routing_cfg, lang);
    out.push_str(&routing::render_delegation_markdown(&advice, lang));
    let _ = writeln!(out, "## {}", s.blind_protocol);
    let _ = writeln!(
        out,
        "1. **Do NOT read** `.jujilin/runs/{}/dossier.json` or any prior agent chat summary before forming your verdict.",
        scope.task_id
    );
    let _ = writeln!(
        out,
        "2. Judge the change **strictly** against the requirement below, the actual `git diff`, deterministic scan hits, database objects, and real test/snapshot outputs."
    );
    let _ = writeln!(
        out,
        "3. Actively try to break the implementation: look for missed defaults, hidden DB triggers/stored procedures, unverified external repo contracts, race conditions, and silent side effects."
    );
    let _ = writeln!(out);

    // 1. Requirement (neutral, ground-truth only)
    let _ = writeln!(out, "## 1. Requirement / Task");
    let _ = writeln!(out, "- **Task:** `{}` — {}", scope.task_id, scope.title);
    let _ = writeln!(out, "- **Primary Repo:** `{}`", scope.primary_repo);
    if !dossier.problem.description.trim().is_empty()
        && !dossier.problem.description.trim().starts_with("TODO:")
    {
        let _ = writeln!(out, "\n{}", dossier.problem.description.trim());
    }
    if !dossier.problem.acceptance_criteria.is_empty() {
        let _ = writeln!(out, "\n### Acceptance Criteria");
        for ac in &dossier.problem.acceptance_criteria {
            if !ac.trim().starts_with("TODO:") {
                let _ = writeln!(out, "- {ac}");
            }
        }
    }
    if !scope.external_projects.is_empty() {
        let _ = writeln!(out, "\n### Registered External Projects in Scope");
        for ext in &scope.external_projects {
            let coupling = if ext.coupling.is_empty() {
                String::new()
            } else {
                format!(" ({})", ext.coupling.join(", "))
            };
            let _ = writeln!(out, "- **`{}`** at `{}`{coupling}", ext.name, ext.path);
        }
    }
    let _ = writeln!(out);

    // 2. Ground-truth git diff
    let _ = writeln!(
        out,
        "## 2. Actual Code Diff ({} file(s), +{} / -{})",
        diffs.files.len(),
        diffs.total_additions,
        diffs.total_deletions
    );
    if diffs.files.is_empty() {
        let _ = writeln!(out, "_No working-tree git diff detected._");
    } else {
        let _ = writeln!(out, "```diff");
        let mut emitted = 0usize;
        for fd in &diffs.files {
            if emitted >= MAX_DIFF_LINES_IN_BRIEF {
                let _ = writeln!(out, "... (diff truncated at {MAX_DIFF_LINES_IN_BRIEF} lines)");
                break;
            }
            let _ = writeln!(out, "diff --git a/{} b/{} [{}]", fd.path, fd.path, fd.repo);
            for hunk in &fd.hunks {
                let _ = writeln!(out, "{}", hunk.header);
                for line in &hunk.lines {
                    if emitted >= MAX_DIFF_LINES_IN_BRIEF {
                        break;
                    }
                    let prefix = match line.kind {
                        LineKind::Add => "+",
                        LineKind::Del => "-",
                        LineKind::Context => " ",
                    };
                    let _ = writeln!(out, "{prefix}{}", line.text);
                    emitted += 1;
                }
            }
        }
        let _ = writeln!(out, "```");
    }
    let _ = writeln!(out);

    // 3. Deterministic scan findings
    if let Some(b) = blast {
        let _ = writeln!(
            out,
            "## 3. Deterministic Multi-Repo Findings ({} matches, {} SQL, {} contracts, {} call-graph edges)",
            b.total_matches,
            b.sql_findings.len(),
            b.contract_findings.len(),
            b.call_graph.len()
        );
        for m in b.matches.iter().take(MAX_MATCHES_IN_BRIEF) {
            let _ = writeln!(out, "- [{}] `{}:{}` (`{}`) — `{}`", m.repo, m.path, m.line, m.symbol, m.snippet);
        }
        for f in b.sql_findings.iter().take(30) {
            let _ = writeln!(out, "- **[{}]** [{}] `{}:{}` — `{}`", lang.finding_kind_label(&f.kind), f.repo, f.path, f.line, f.snippet);
        }
        for f in b.contract_findings.iter().take(30) {
            let _ = writeln!(out, "- **[{}]** [{}] `{}:{}` — `{}`", lang.finding_kind_label(&f.kind), f.repo, f.path, f.line, f.snippet);
        }
        for e in b.call_graph.iter().take(30) {
            let _ = writeln!(out, "- **[HOP {}]** `{}` -> `{}` (`{}` `{}:{}`)", e.hop, e.caller_symbol, e.callee_symbol, e.caller_repo, e.caller_file, e.caller_line);
        }
        let _ = writeln!(out);
    }

    // 4. Live DB objects
    if let Some(db) = live_db
        && !db.objects.is_empty()
    {
        let _ = writeln!(out, "## 4. Live Database Objects ({})", db.objects.len());
        for obj in db.objects.iter().take(30) {
            let _ = writeln!(out, "- **[{}]** `{}.{}` ({}): `{}`", lang.finding_kind_label(&obj.kind), obj.database, obj.name, obj.engine, obj.definition.replace('\n', " "));
        }
        let _ = writeln!(out);
    }

    // 5. Ground-truth verification & snapshots
    let _ = writeln!(out, "## 5. Observed Verification Results");
    if let Some(v) = verification {
        let _ = writeln!(
            out,
            "- Latest `jujilin verify`: **{}** (diff sha match: `{}`)",
            if v.all_passed { "PASSED" } else { "FAILED" },
            v.diff_sha256 == diffs.diff_sha256
        );
        for r in &v.results {
            let _ = writeln!(out, "  - `[exit={} | {}ms]` `{}`", r.exit_code, r.duration_ms, r.command);
        }
    } else {
        let _ = writeln!(out, "- _No `verification.json` recorded yet._");
    }
    if !snapshots.is_empty() {
        let _ = writeln!(out, "- Characterization snapshots:");
        for s in snapshots {
            let _ = writeln!(out, "  - `{}`: **{}**", s.name, if s.changed { "CHANGED" } else { "UNCHANGED" });
        }
    }
    let _ = writeln!(out);

    // 6. How to record verdict
    let _ = writeln!(out, "## 6. Record Independent Verdict");
    let _ = writeln!(out, "```bash");
    let _ = writeln!(
        out,
        "jujilin audit record --run {} --mode blind --reviewer <your-name> \\\n  --verdict PASS|CONCERNS|REJECT \\\n  --summary \"Concise independent judgment\" \\\n  --finding \"HIGH|edge-case|path/to/file:line|What is wrong|How to fix\""
        ,
        scope.task_id
    );
    let _ = writeln!(out, "```");

    out
}

/// Build a concise continuation handoff document for passing work between agents.
pub fn build_handoff_doc(
    scope: &Scope,
    dossier: &Dossier,
    diffs: &DiffBundle,
    verification: Option<&VerificationRecord>,
    audit: Option<&AuditReport>,
) -> String {
    let sample = format!("{} {}", scope.title, dossier.problem.description);
    let lang = Lang::parse(&dossier.language).unwrap_or_else(|| detect_lang_from_text(&sample));
    build_handoff_doc_with_options(
        scope,
        dossier,
        diffs,
        verification,
        audit,
        lang,
        &RoutingConfig::default(),
    )
}

pub fn build_handoff_doc_with_options(
    scope: &Scope,
    dossier: &Dossier,
    diffs: &DiffBundle,
    verification: Option<&VerificationRecord>,
    audit: Option<&AuditReport>,
    lang: Lang,
    routing_cfg: &RoutingConfig,
) -> String {
    let s = lang.strings();
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "# {}: `{}` — {}", s.handoff_title, scope.task_id, scope.title);
    let _ = writeln!(out);
    let advice = routing::recommend_for_handoff(scope, dossier, diffs, routing_cfg, lang);
    out.push_str(&routing::render_delegation_markdown(&advice, lang));
    let _ = writeln!(out, "- **{}** `{}`", s.kpi_stage_prefix, lang.stage_label(&dossier.stage));
    let _ = writeln!(out, "- **{}:** `{}`", s.th_risk, lang.risk_label(&dossier.risk_level));
    let _ = writeln!(
        out,
        "- **{}:** {} (+{} / -{})",
        s.kpi_diff_footprint,
        diffs.files.len(),
        diffs.total_additions,
        diffs.total_deletions
    );
    let ext_checked = dossier.external_impacts.iter().filter(|e| e.checked).count();
    let _ = writeln!(
        out,
        "- **{}:** {} / {}",
        s.kpi_external,
        ext_checked,
        scope.external_projects.len()
    );
    let open_ec = dossier
        .edge_cases
        .iter()
        .filter(|e| e.status == "needs_human_check")
        .count();
    let _ = writeln!(out, "- **{}:** {open_ec} {}", s.kpi_edge_cases, s.kpi_need_check);
    if let Some(v) = verification {
        let _ = writeln!(
            out,
            "- **{}:** {} ({}: {})",
            s.kpi_verification,
            if v.all_passed { s.exit_ok } else { s.failed_label },
            s.stale_label,
            v.diff_sha256 != diffs.diff_sha256
        );
    }
    if let Some(a) = audit {
        let _ = writeln!(
            out,
            "- **{}:** {} — {} ({})",
            s.ch_audit,
            lang.verdict_label(&a.verdict),
            a.reviewer,
            lang.audit_mode_label(&a.mode)
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "## {}", s.handoff_next_cmd);
    let _ = writeln!(out, "```bash");
    if audit.is_none() && !diffs.files.is_empty() {
        let _ = writeln!(out, "jujilin audit brief --run {}", scope.task_id);
    } else {
        let _ = writeln!(out, "jujilin status --run {}", scope.task_id);
    }
    let _ = writeln!(out, "```");
    out
}
