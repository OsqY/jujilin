use std::fmt::Write as _;

use crate::audit::AuditReport;
use crate::branding::ResolvedBranding;
use crate::cli::Stage;
use crate::db::LiveDbReport;
use crate::diff::{DiffBundle, FileDiff, LineKind};
use crate::scanner::BlastRadiusReport;
use crate::state::{Approval, Dossier, Scope, WorkflowStep};
use crate::verify::SnapshotDiff;

const REPORT_CSS: &str = include_str!("assets/report.css");
const REPORT_JS: &str = include_str!("assets/report.js");

pub struct RenderContext<'a> {
    pub scope: &'a Scope,
    pub dossier: &'a Dossier,
    pub blast: Option<&'a BlastRadiusReport>,
    pub live_db: Option<&'a LiveDbReport>,
    pub audit: Option<&'a AuditReport>,
    pub diffs: &'a DiffBundle,
    pub snapshots: &'a [SnapshotDiff],
    pub branding: &'a ResolvedBranding,
    pub stage: Stage,
    pub dossier_sha: &'a str,
    pub approval: Option<&'a Approval>,
    pub config_project_name: &'a str,
}

pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn risk_badge_class(risk: &str) -> &'static str {
    match risk.trim().to_ascii_uppercase().as_str() {
        "LOW" => "badge-ok",
        "MEDIUM" => "badge-info",
        "HIGH" => "badge-warn",
        "CRITICAL" => "badge-bad",
        _ => "badge-soft",
    }
}

fn edge_status_badge(status: &str) -> (&'static str, &'static str) {
    match status {
        "verified" => ("badge-ok", "VERIFIED"),
        "mitigated" => ("badge-info", "MITIGATED"),
        "out_of_scope" => ("badge-soft", "OUT OF SCOPE"),
        _ => ("badge-warn", "NEEDS CHECK"),
    }
}

fn render_toc_item(
    out: &mut String,
    num: usize,
    chapter_id: &str,
    label: &str,
    sub_items: &[(String, String, String)],
    collapsed_by_default: bool,
) {
    let has_subs = !sub_items.is_empty();
    let li_cls = if has_subs && collapsed_by_default {
        "toc-item collapsed"
    } else {
        "toc-item"
    };
    let _ = writeln!(out, r#"<li class="{li_cls}" data-toc-chapter="{chapter_id}">"#);
    let _ = writeln!(out, r#"<div class="toc-row">"#);
    if has_subs {
        let expanded = if collapsed_by_default { "false" } else { "true" };
        let _ = writeln!(
            out,
            r#"<button type="button" class="toc-toggle" data-toc-toggle aria-expanded="{expanded}" aria-label="Toggle {label} sub-items">▸</button>"#,
            label = escape_html(label)
        );
    } else {
        let _ = writeln!(out, r#"<span class="toc-toggle-spacer" aria-hidden="true"></span>"#);
    }
    let _ = writeln!(
        out,
        r##"<a class="toc-link" href="#{chapter_id}" data-nav-chapter="{chapter_id}"><span class="toc-num">{num}.</span><span class="toc-label">{}</span>"##,
        escape_html(label)
    );
    if has_subs {
        let _ = write!(out, r#"<span class="toc-count">{}</span>"#, sub_items.len());
    }
    let _ = writeln!(out, "</a></div>");
    if has_subs {
        let _ = writeln!(out, r#"<ol class="sub-list">"#);
        for (href, text, meta) in sub_items {
            let meta_html = if meta.is_empty() {
                String::new()
            } else {
                format!(r#" <span class="sub-meta">{}</span>"#, escape_html(meta))
            };
            let _ = writeln!(
                out,
                r##"<li class="sub-item"><a class="sub-link" href="#{href}" data-nav-chapter="{chapter_id}">{}{meta_html}</a></li>"##,
                escape_html(text)
            );
        }
        let _ = writeln!(out, "</ol>");
    }
    let _ = writeln!(out, "</li>");
}

pub fn render_html(ctx: &RenderContext<'_>) -> String {
    let b = ctx.branding;
    let short_sha = &ctx.dossier_sha[..ctx.dossier_sha.len().min(12)];
    let stage_label = match ctx.stage {
        Stage::PreEdit => "PRE-EDIT REVIEW",
        Stage::Final => "FINAL VERIFICATION",
    };
    let brand_display = b
        .company_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(ctx.config_project_name);

    let ext_total = ctx.scope.external_projects.len();
    let ext_checked = ctx
        .dossier
        .external_impacts
        .iter()
        .filter(|e| e.checked)
        .count();
    let ver_passed = ctx
        .dossier
        .verification
        .commands_run
        .iter()
        .filter(|c| c.exit_code == 0)
        .count()
        + ctx
            .dossier
            .verification
            .behavioral_checks
            .iter()
            .filter(|c| c.passed)
            .count();
    let ver_total =
        ctx.dossier.verification.commands_run.len() + ctx.dossier.verification.behavioral_checks.len();

    let approval_badge = match ctx.approval {
        Some(a) if a.dossier_sha256 == ctx.dossier_sha => {
            format!(
                r#"<span class="badge badge-ok">APPROVED ({})</span>"#,
                escape_html(&a.approved_by)
            )
        }
        Some(_) => r#"<span class="badge badge-warn">STALE APPROVAL</span>"#.to_string(),
        None => r#"<span class="badge badge-soft">PENDING SIGN-OFF</span>"#.to_string(),
    };

    // Build nested sub-navigation lists for sidebar chapters.
    let workflow_subs: Vec<(String, String, String)> = ctx
        .dossier
        .workflow_map
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let ord = if s.order == 0 { i + 1 } else { s.order };
            (
                format!("step-{i}"),
                format!("Step {ord}: {}", s.component),
                s.layer.clone(),
            )
        })
        .collect();

    let diagnostic_subs: Vec<(String, String, String)> = ctx
        .dossier
        .diagnostic
        .evidence
        .iter()
        .enumerate()
        .map(|(i, e)| (format!("evidence-{i}"), e.title.clone(), e.kind.clone()))
        .collect();

    let mut impact_subs: Vec<(String, String, String)> = ctx
        .dossier
        .external_impacts
        .iter()
        .enumerate()
        .map(|(i, imp)| {
            (
                format!("ext-{i}"),
                imp.project.clone(),
                if imp.checked {
                    imp.risk.clone()
                } else {
                    "UNCHECKED".to_string()
                },
            )
        })
        .collect();
    if let Some(blast) = ctx.blast {
        impact_subs.push((
            "blast-radius".to_string(),
            "Blast-Radius Hits".to_string(),
            format!("{}", blast.total_matches),
        ));
        let struct_total = blast.sql_findings.len() + blast.contract_findings.len();
        if struct_total > 0 {
            impact_subs.push((
                "structural-findings".to_string(),
                "SQL & Contract Findings".to_string(),
                format!("{struct_total}"),
            ));
        }
        if !blast.call_graph.is_empty() {
            impact_subs.push((
                "call-graph".to_string(),
                "Call-Graph Callers".to_string(),
                format!("{}", blast.call_graph.len()),
            ));
        }
    }
    if let Some(db) = ctx.live_db
        && !db.objects.is_empty()
    {
        impact_subs.push((
            "live-db-objects".to_string(),
            "Live DB Objects".to_string(),
            format!("{}", db.objects.len()),
        ));
    }

    let ver_subs: Vec<(String, String, String)> = if ctx.snapshots.is_empty() {
        Vec::new()
    } else {
        vec![(
            "snapshots".to_string(),
            "Characterization Snapshots".to_string(),
            format!("{}", ctx.snapshots.len()),
        )]
    };

    let edge_subs: Vec<(String, String, String)> = ctx
        .dossier
        .edge_cases
        .iter()
        .enumerate()
        .map(|(i, ec)| {
            (
                format!("edge-{i}"),
                format!("{}: {}", ec.id, ec.title),
                ec.severity.clone(),
            )
        })
        .collect();

    let diff_subs: Vec<(String, String, String)> = ctx
        .diffs
        .files
        .iter()
        .enumerate()
        .map(|(i, fd)| {
            (
                format!("diff-file-{i}"),
                fd.path.clone(),
                format!("+{}/-{}", fd.additions, fd.deletions),
            )
        })
        .collect();

    let mut out = String::with_capacity(48 * 1024);
    let _ = writeln!(out, "<!DOCTYPE html>");
    let _ = writeln!(
        out,
        r#"<html lang="en" data-theme="light" data-sidebar="open" data-view="book" data-diff-mode="unified">"#
    );
    let _ = writeln!(out, "<head>");
    let _ = writeln!(out, r#"<meta charset="utf-8">"#);
    let _ = writeln!(
        out,
        r#"<meta name="viewport" content="width=device-width, initial-scale=1">"#
    );
    let _ = writeln!(
        out,
        "<title>{} — {} | {}</title>",
        escape_html(&ctx.scope.task_id),
        escape_html(&ctx.scope.title),
        escape_html(brand_display)
    );
    if let Some(fav) = &b.favicon_data_uri {
        let _ = writeln!(out, r#"<link rel="icon" href="{fav}">"#);
    }

    // Dynamic theme variables (optional logo-derived or default).
    let _ = writeln!(out, "<style>");
    let _ = writeln!(
        out,
        ":root {{\n  --primary: {};\n  --accent: {};\n  --primary-text-light: {};\n  --primary-text-dark: {};\n  --on-primary: {};\n  --on-accent: {};\n  --primary-soft-light: {};\n  --primary-soft-dark: {};\n  --surface-light: {};\n  --surface-dark: {};\n  --bg-light: {};\n  --bg-dark: {};\n  --text-light: {};\n  --text-dark: {};\n}}",
        b.primary,
        b.accent,
        b.primary_text_light,
        b.primary_text_dark,
        b.on_primary,
        b.on_accent,
        b.primary_soft_light,
        b.primary_soft_dark,
        b.surface_light,
        b.surface_dark,
        b.bg_light,
        b.bg_dark,
        b.text_light,
        b.text_dark
    );
    let _ = writeln!(out, "{REPORT_CSS}");
    let _ = writeln!(out, "</style>");
    let _ = writeln!(out, "</head>");
    let _ = writeln!(out, "<body>");

    // mdBook-style layout shell
    let _ = writeln!(out, r#"<div class="book-shell">"#);

    // Left collapsible vertical navigation sidebar
    let _ = writeln!(
        out,
        r#"<aside id="sidebar" class="sidebar" aria-label="Book navigation">"#
    );
    let _ = writeln!(out, r#"<div class="sidebar-header">"#);
    if let Some(logo) = &b.logo_data_uri {
        let _ = writeln!(
            out,
            r#"<img class="brand-logo" src="{logo}" alt="{} logo">"#,
            escape_html(brand_display)
        );
    }
    let _ = writeln!(
        out,
        r#"<div class="sidebar-brand"><span class="brand-name">{}</span><div class="sidebar-meta"><span class="mono">{}</span> · <span class="mono">sha:{short_sha}</span></div></div>"#,
        escape_html(brand_display),
        escape_html(&ctx.scope.task_id)
    );
    let _ = writeln!(out, "</div>");

    let _ = writeln!(
        out,
        r#"<div class="sidebar-search"><input id="toc-search" class="toc-search-input" type="search" placeholder="Filter chapters &amp; files..." aria-label="Filter chapters and files"></div>"#
    );

    let _ = writeln!(out, r#"<nav class="sidebar-nav"><ol class="chapter-list">"#);
    render_toc_item(&mut out, 1, "overview", "Overview & Problem", &[], false);
    render_toc_item(&mut out, 2, "workflow", "Workflow & Data Flow", &workflow_subs, false);
    render_toc_item(&mut out, 3, "diagnostic", "Diagnostic & Proof", &diagnostic_subs, false);
    render_toc_item(&mut out, 4, "impact", "Cross-Project Impact", &impact_subs, false);
    render_toc_item(&mut out, 5, "edge-cases", "Edge Cases & Invariants", &edge_subs, false);
    render_toc_item(
        &mut out,
        6,
        "diffs",
        "Proposed Fix & Code Diffs",
        &diff_subs,
        false,
    );
    render_toc_item(&mut out, 7, "verification", "Verification Evidence", &ver_subs, false);
    render_toc_item(&mut out, 8, "audit", "Independent Audit", &[], false);
    render_toc_item(&mut out, 9, "signoff", "Human Sign-Off", &[], false);
    let _ = writeln!(out, "</ol></nav>");

    let _ = writeln!(
        out,
        r#"<div class="sidebar-footer">
  <div class="swatch-row"><span class="swatch" style="background:{};" title="Primary {}"></span><span class="swatch" style="background:{};" title="Accent {}"></span><span class="muted">{}</span></div>
  <div class="muted" style="font-size:0.72rem;margin-top:4px;">Keys: <code>[</code> sidebar · <code>←/→</code> chapter</div>
</div>"#,
        escape_html(&b.primary),
        escape_html(&b.primary),
        escape_html(&b.accent),
        escape_html(&b.accent),
        escape_html(&b.source)
    );
    let _ = writeln!(out, "</aside>");

    // Mobile drawer backdrop
    let _ = writeln!(out, r#"<div id="sidebar-backdrop" class="sidebar-backdrop"></div>"#);

    // Main book pane
    let _ = writeln!(out, r#"<div class="book-main">"#);

    // Compact sticky topbar
    let _ = writeln!(out, r#"<header class="topbar"><div class="topbar-inner">"#);
    let _ = writeln!(out, r#"<div class="topbar-left">"#);
    let _ = writeln!(
        out,
        r#"<button id="sidebar-toggle" class="btn icon-btn" type="button" aria-controls="sidebar" aria-expanded="true" title="Toggle sidebar ([)">☰</button>"#
    );
    let _ = writeln!(
        out,
        r#"<h1 class="doc-title">{}: {}</h1>"#,
        escape_html(&ctx.scope.task_id),
        escape_html(&ctx.scope.title)
    );
    let _ = writeln!(out, "</div>");
    let _ = writeln!(out, r#"<div class="topbar-meta">"#);
    let _ = writeln!(out, r#"<span class="badge badge-primary">{stage_label}</span>"#);
    let _ = writeln!(
        out,
        r#"<span class="badge {}">RISK: {}</span>"#,
        risk_badge_class(&ctx.dossier.risk_level),
        escape_html(&ctx.dossier.risk_level)
    );
    let _ = writeln!(out, "{approval_badge}");
    let _ = writeln!(
        out,
        r#"<button id="view-toggle" class="btn" type="button">All Chapters</button>"#
    );
    let _ = writeln!(
        out,
        r#"<button id="print-btn" class="btn" type="button" title="Print or save as PDF">PDF / Print</button>"#
    );
    let _ = writeln!(
        out,
        r#"<button id="theme-toggle" class="btn" type="button">Dark Mode</button>"#
    );
    let _ = writeln!(out, "</div></div></header>");

    let _ = writeln!(out, r#"<main class="book-content">"#);

    // Chapter 1: Overview & Problem (includes KPI strip)
    let _ = writeln!(
        out,
        r#"<section id="overview" class="chapter card active" data-chapter="overview" data-chapter-title="1. Overview &amp; Problem"><h2><span><span class="section-num">1</span>Overview &amp; Problem</span></h2>"#
    );
    let _ = writeln!(out, r#"<div class="kpi-grid">"#);
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">Risk Level</div><div class="kpi-value">{}</div><div class="kpi-sub">Stage: {}</div></div>"#,
        escape_html(&ctx.dossier.risk_level),
        escape_html(ctx.stage.as_str())
    );
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">External Projects</div><div class="kpi-value">{ext_checked} / {ext_total}</div><div class="kpi-sub">Checked in scope</div></div>"#
    );
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">Edge Cases</div><div class="kpi-value">{}</div><div class="kpi-sub">{} need check</div></div>"#,
        ctx.dossier.edge_cases.len(),
        ctx.dossier
            .edge_cases
            .iter()
            .filter(|e| e.status == "needs_human_check")
            .count()
    );
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">Diff Footprint</div><div class="kpi-value">{} files</div><div class="kpi-sub">+{} / -{} lines</div></div>"#,
        ctx.diffs.files.len(),
        ctx.diffs.total_additions,
        ctx.diffs.total_deletions
    );
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">Verification</div><div class="kpi-value">{ver_passed} / {ver_total}</div><div class="kpi-sub">Passing checks</div></div>"#
    );
    let (audit_val, audit_sub) = match ctx.audit {
        Some(a) => (
            escape_html(&a.verdict),
            format!("{} ({})", escape_html(&a.reviewer), escape_html(&a.mode)),
        ),
        None => ("PENDING".to_string(), "Not audited yet".to_string()),
    };
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">Audit Verdict</div><div class="kpi-value">{audit_val}</div><div class="kpi-sub">{audit_sub}</div></div>"#
    );
    let _ = writeln!(out, "</div>");

    // Blocker / readiness summary banner.
    let unchecked_ext = ctx
        .dossier
        .external_impacts
        .iter()
        .filter(|e| !e.checked)
        .count();
    let needs_check_ec = ctx
        .dossier
        .edge_cases
        .iter()
        .filter(|e| e.status == "needs_human_check")
        .count();
    if unchecked_ext > 0 || needs_check_ec > 0 {
        let _ = writeln!(
            out,
            r#"<div class="status-banner status-banner-warn"><strong>Attention before sign-off:</strong> {unchecked_ext} unchecked external repo(s) · {needs_check_ec} edge case(s) marked <code>needs_human_check</code>.</div>"#
        );
    } else {
        let _ = writeln!(
            out,
            r#"<div class="status-banner status-banner-ok"><strong>Ready for review:</strong> all {ext_total} external repo(s) checked and no unresolved <code>needs_human_check</code> blockers.</div>"#
        );
    }

    let _ = writeln!(out, r#"<div class="problem-body">"#);
    if !ctx.dossier.problem.summary.trim().is_empty() {
        let _ = writeln!(
            out,
            "<p><strong>{}</strong></p>",
            escape_html(&ctx.dossier.problem.summary)
        );
    }
    let _ = writeln!(
        out,
        "<p>{}</p>",
        escape_html(&ctx.dossier.problem.description).replace('\n', "<br>")
    );
    if !ctx.dossier.problem.acceptance_criteria.is_empty() {
        let _ = writeln!(out, "<h3>Acceptance Criteria</h3><ul>");
        for ac in &ctx.dossier.problem.acceptance_criteria {
            let _ = writeln!(out, "<li>{}</li>", escape_html(ac));
        }
        let _ = writeln!(out, "</ul>");
    }
    let _ = writeln!(out, "</div></section>");

    // Chapter 2: Workflow & Data Flow
    let _ = writeln!(
        out,
        r#"<section id="workflow" class="chapter card" data-chapter="workflow" data-chapter-title="2. Workflow &amp; Data Flow"><h2><span><span class="section-num">2</span>Workflow &amp; Data Flow</span><span class="badge badge-soft">Entry: {}</span></h2>"#,
        escape_html(&ctx.dossier.workflow_map.entry_point)
    );
    if !ctx.dossier.workflow_map.steps.is_empty() {
        let svg = render_workflow_svg(&ctx.dossier.workflow_map.steps);
        let _ = writeln!(out, r#"<div class="workflow-svg-wrap">{svg}</div>"#);
    }
    let _ = writeln!(out, r#"<div class="flow-list">"#);
    for (i, step) in ctx.dossier.workflow_map.steps.iter().enumerate() {
        let ord = if step.order == 0 { i + 1 } else { step.order };
        let _ = writeln!(out, r#"<div id="step-{i}" class="flow-step">"#);
        let _ = writeln!(
            out,
            r#"<div class="flow-step-head"><div><span class="badge badge-accent">Step {ord} · {}</span> <strong>{}</strong></div><code class="muted">{}</code></div>"#,
            escape_html(&step.layer),
            escape_html(&step.component),
            escape_html(&step.location)
        );
        let _ = writeln!(out, r#"<div class="flow-step-meta">"#);
        if !step.inputs.trim().is_empty() {
            let _ = writeln!(
                out,
                "<div><strong>Inputs:</strong> {}</div>",
                escape_html(&step.inputs)
            );
        }
        if !step.defaults_and_transforms.trim().is_empty() {
            let _ = writeln!(
                out,
                "<div><strong>Defaults / Transforms:</strong> {}</div>",
                escape_html(&step.defaults_and_transforms)
            );
        }
        if !step.outputs_and_side_effects.trim().is_empty() {
            let _ = writeln!(
                out,
                "<div><strong>Outputs / Side Effects:</strong> {}</div>",
                escape_html(&step.outputs_and_side_effects)
            );
        }
        let _ = writeln!(out, "</div></div>");
    }
    let _ = writeln!(out, "</div>");
    if !ctx.dossier.workflow_map.mermaid.trim().is_empty() {
        let _ = writeln!(
            out,
            r#"<details style="margin-top:12px;"><summary class="muted" style="cursor:pointer;font-size:0.84rem;font-weight:600;">Mermaid flow source</summary><pre class="code-block">{}</pre></details>"#,
            escape_html(&ctx.dossier.workflow_map.mermaid)
        );
    }
    let _ = writeln!(out, "</section>");

    // Chapter 3: Diagnostic & Proof
    let _ = writeln!(
        out,
        r#"<section id="diagnostic" class="chapter card" data-chapter="diagnostic" data-chapter-title="3. Diagnostic &amp; Proof"><h2><span><span class="section-num">3</span>Diagnostic &amp; Current-Behavior Proof</span></h2>"#
    );
    let _ = writeln!(
        out,
        "<p><strong>Root Cause:</strong> {}</p>",
        escape_html(&ctx.dossier.diagnostic.root_cause).replace('\n', "<br>")
    );
    let _ = writeln!(
        out,
        "<p><strong>Current Behavior Proof:</strong> {}</p>",
        escape_html(&ctx.dossier.diagnostic.current_behavior_proof).replace('\n', "<br>")
    );
    for (i, ev) in ctx.dossier.diagnostic.evidence.iter().enumerate() {
        let _ = writeln!(
            out,
            r#"<div id="evidence-{i}" class="evidence-item"><div style="display:flex;justify-content:space-between;gap:8px;flex-wrap:wrap;"><strong>{}</strong><span class="muted mono" style="font-size:0.8rem;">{} {}</span></div><pre class="code-block">{}</pre></div>"#,
            escape_html(&ev.title),
            escape_html(&ev.kind),
            escape_html(&ev.location),
            escape_html(&ev.content)
        );
    }
    let _ = writeln!(out, "</section>");

    // Chapter 4: Cross-Project Impact Matrix + Blast Radius
    let _ = writeln!(
        out,
        r#"<section id="impact" class="chapter card" data-chapter="impact" data-chapter-title="4. Cross-Project Impact"><h2><span><span class="section-num">4</span>Cross-Project Impact Matrix</span><span class="badge badge-soft">{ext_checked} / {ext_total} external checked</span></h2>"#
    );
    let db_count = ctx.live_db.map_or(0, |d| d.objects.len());
    if !ctx.dossier.external_impacts.is_empty() || db_count > 0 {
        let svg = render_coupling_svg(
            &ctx.scope.project_name,
            &ctx.dossier.external_impacts,
            db_count,
        );
        let _ = writeln!(out, r#"<div class="workflow-svg-wrap">{svg}</div>"#);
    }
    let _ = writeln!(
        out,
        r#"<div class="filter-bar"><input id="impact-filter" class="filter-input" type="search" placeholder="Filter projects, couplings, or file paths..."></div>"#
    );
    let _ = writeln!(
        out,
        r#"<div class="table-wrap"><table><thead><tr><th>Project</th><th>Status</th><th>Coupling</th><th>Risk</th><th>Analysis &amp; References</th><th>Action</th></tr></thead><tbody>"#
    );
    if ctx.dossier.external_impacts.is_empty() && ctx.scope.external_projects.is_empty() {
        let _ = writeln!(
            out,
            r#"<tr data-impact-row><td colspan="6" class="muted">No external projects registered in scope.json.</td></tr>"#
        );
    } else {
        for (i, imp) in ctx.dossier.external_impacts.iter().enumerate() {
            let status_badge = if imp.checked {
                r#"<span class="badge badge-ok">CHECKED</span>"#
            } else {
                r#"<span class="badge badge-bad">UNCHECKED</span>"#
            };
            let refs = if imp.references.is_empty() {
                String::new()
            } else {
                format!(
                    "<br><span class=\"muted mono\" style=\"font-size:0.78rem;\">{}</span>",
                    escape_html(&imp.references.join(", "))
                )
            };
            let _ = writeln!(
                out,
                r#"<tr id="ext-{i}" data-impact-row><td><strong>{}</strong></td><td>{status_badge}</td><td>{}</td><td><span class="badge {}">{}</span></td><td>{}{refs}</td><td>{}</td></tr>"#,
                escape_html(&imp.project),
                escape_html(&imp.coupling),
                risk_badge_class(&imp.risk),
                escape_html(&imp.risk),
                escape_html(&imp.analysis),
                escape_html(&imp.action_required)
            );
        }
    }
    let _ = writeln!(out, "</tbody></table></div>");

    if let Some(blast) = ctx.blast {
        let _ = writeln!(
            out,
            r#"<details id="blast-radius" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">Deterministic Blast-Radius Hits ({} match(es) across {} repo(s){})</summary>"#,
            blast.total_matches,
            blast.repos_scanned,
            if blast.truncated { ", truncated" } else { "" }
        );
        let _ = writeln!(
            out,
            r#"<div class="table-wrap" style="margin-top:8px;"><table><thead><tr><th>Repo</th><th>File:Line</th><th>Symbol</th><th>Snippet</th></tr></thead><tbody>"#
        );
        for m in blast.matches.iter().take(120) {
            let _ = writeln!(
                out,
                r#"<tr data-impact-row><td><span class="badge badge-soft">{}</span></td><td class="mono" style="font-size:0.8rem;">{}:{}</td><td class="mono" style="font-size:0.8rem;">{}</td><td class="mono" style="font-size:0.78rem;">{}</td></tr>"#,
                escape_html(&m.repo),
                escape_html(&m.path),
                m.line,
                escape_html(&m.symbol),
                escape_html(&m.snippet)
            );
        }
        let _ = writeln!(out, "</tbody></table></div></details>");

        let struct_total = blast.sql_findings.len() + blast.contract_findings.len();
        if struct_total > 0 {
            let _ = writeln!(
                out,
                r#"<details id="structural-findings" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">Structural Findings: SQL &amp; API/Event Contracts ({struct_total})</summary>"#
            );
            let _ = writeln!(
                out,
                r#"<div class="table-wrap" style="margin-top:8px;"><table><thead><tr><th>Kind</th><th>Repo</th><th>File:Line</th><th>Entity / Symbol</th><th>Snippet</th></tr></thead><tbody>"#
            );
            for f in blast.sql_findings.iter().take(100) {
                let badge_cls = match f.kind.as_str() {
                    "trigger" | "foreign_key" | "stored_proc" => "badge-warn",
                    "write_delete" => "badge-bad",
                    "write_update" | "write_insert" => "badge-info",
                    _ => "badge-soft",
                };
                let _ = writeln!(
                    out,
                    r#"<tr data-impact-row><td><span class="badge {badge_cls}">{}</span></td><td><span class="badge badge-soft">{}</span></td><td class="mono" style="font-size:0.8rem;">{}:{}</td><td class="mono" style="font-size:0.8rem;">{}</td><td class="mono" style="font-size:0.78rem;">{}</td></tr>"#,
                    escape_html(&f.kind.to_ascii_uppercase()),
                    escape_html(&f.repo),
                    escape_html(&f.path),
                    f.line,
                    escape_html(&f.entity),
                    escape_html(&f.snippet)
                );
            }
            for f in blast.contract_findings.iter().take(100) {
                let _ = writeln!(
                    out,
                    r#"<tr data-impact-row><td><span class="badge badge-accent">{}</span></td><td><span class="badge badge-soft">{}</span></td><td class="mono" style="font-size:0.8rem;">{}:{}</td><td class="mono" style="font-size:0.8rem;">{}</td><td class="mono" style="font-size:0.78rem;">{}</td></tr>"#,
                    escape_html(&f.kind.to_ascii_uppercase()),
                    escape_html(&f.repo),
                    escape_html(&f.path),
                    f.line,
                    escape_html(&f.symbol),
                    escape_html(&f.snippet)
                );
            }
            let _ = writeln!(out, "</tbody></table></div></details>");
        }

        if !blast.call_graph.is_empty() {
            let _ = writeln!(
                out,
                r#"<details id="call-graph" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">Call-Graph Callers (1-Hop &amp; 2-Hop) ({})</summary>"#,
                blast.call_graph.len()
            );
            let _ = writeln!(
                out,
                r#"<div class="table-wrap" style="margin-top:8px;"><table><thead><tr><th>Hop</th><th>Caller</th><th>Callee</th><th>Repo</th><th>File:Line</th></tr></thead><tbody>"#
            );
            for e in blast.call_graph.iter().take(120) {
                let hop_cls = if e.hop == 1 { "badge-info" } else { "badge-soft" };
                let _ = writeln!(
                    out,
                    r#"<tr data-impact-row><td><span class="badge {hop_cls}">HOP {}</span></td><td class="mono" style="font-size:0.8rem;">{}</td><td class="mono" style="font-size:0.8rem;">{}</td><td><span class="badge badge-soft">{}</span></td><td class="mono" style="font-size:0.8rem;">{}:{}</td></tr>"#,
                    e.hop,
                    escape_html(&e.caller_symbol),
                    escape_html(&e.callee_symbol),
                    escape_html(&e.caller_repo),
                    escape_html(&e.caller_file),
                    e.caller_line
                );
            }
            let _ = writeln!(out, "</tbody></table></div></details>");
        }
    }

    if let Some(db) = ctx.live_db
        && !db.objects.is_empty()
    {
        let _ = writeln!(
            out,
            r#"<details id="live-db-objects" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">Live Database Objects: Stored Procedures, Triggers, Views &amp; FKs ({})</summary>"#,
            db.objects.len()
        );
        for obj in db.objects.iter().take(100) {
            let kind_cls = match obj.kind.as_str() {
                "stored_procedure" | "function" | "package" | "trigger" => "badge-warn",
                "foreign_key" | "check_constraint" => "badge-info",
                _ => "badge-soft",
            };
            let parent = if obj.parent_table.is_empty() {
                String::new()
            } else {
                format!(" on <code>{}</code>", escape_html(&obj.parent_table))
            };
            let _ = writeln!(
                out,
                r#"<div class="evidence-item"><div style="display:flex;justify-content:space-between;gap:8px;align-items:center;flex-wrap:wrap;"><span><span class="badge {kind_cls}">{}</span> <strong>{}.{}</strong>{parent}</span><span class="badge badge-soft">{} ({})</span></div>"#,
                escape_html(&obj.kind.to_ascii_uppercase()),
                escape_html(&obj.schema),
                escape_html(&obj.name),
                escape_html(&obj.database),
                escape_html(&obj.engine)
            );
            if !obj.definition.trim().is_empty() {
                let _ = writeln!(
                    out,
                    r#"<pre class="code-block">{}</pre>"#,
                    escape_html(&obj.definition)
                );
            }
            let _ = writeln!(out, "</div>");
        }
        let _ = writeln!(out, "</details>");
    }
    let _ = writeln!(out, "</section>");

    // Chapter 5: Edge Cases
    let _ = writeln!(
        out,
        r#"<section id="edge-cases" class="chapter card" data-chapter="edge-cases" data-chapter-title="5. Edge Cases &amp; Invariants"><h2><span><span class="section-num">5</span>Detected Edge Cases &amp; Invariants</span></h2>"#
    );
    let _ = writeln!(
        out,
        r#"<div class="filter-bar">
  <button type="button" class="pill-btn active" data-edge-filter="all">All</button>
  <button type="button" class="pill-btn" data-edge-filter="needs_human_check">Needs Check</button>
  <button type="button" class="pill-btn" data-edge-filter="mitigated">Mitigated</button>
  <button type="button" class="pill-btn" data-edge-filter="verified">Verified</button>
  <button type="button" class="pill-btn" data-edge-filter="out_of_scope">Out of Scope</button>
</div><div class="edge-grid">"#
    );
    for (i, ec) in ctx.dossier.edge_cases.iter().enumerate() {
        let (cls, lbl) = edge_status_badge(&ec.status);
        let _ = writeln!(
            out,
            r#"<div id="edge-{i}" class="edge-card" data-edge-card data-edge-status="{}">
  <div class="edge-card-head">
    <strong>{} — {}</strong>
    <span class="badge {cls}">{lbl}</span>
  </div>
  <div style="display:flex;gap:6px;flex-wrap:wrap;">
    <span class="badge badge-soft">{}</span>
    <span class="badge {}">{}</span>
  </div>
  <div style="font-size:0.88rem;"><strong>Scenario:</strong> {}</div>
  <div style="font-size:0.88rem;"><strong>Mitigation:</strong> {}</div>"#,
            escape_html(&ec.status),
            escape_html(&ec.id),
            escape_html(&ec.title),
            escape_html(&ec.category),
            risk_badge_class(&ec.severity),
            escape_html(&ec.severity),
            escape_html(&ec.scenario),
            escape_html(&ec.mitigation)
        );
        if !ec.resolution_note.trim().is_empty() {
            let _ = writeln!(
                out,
                r#"<div style="font-size:0.84rem;" class="muted"><strong>Resolution:</strong> {}</div>"#,
                escape_html(&ec.resolution_note)
            );
        }
        let _ = writeln!(out, "</div>");
    }
    let _ = writeln!(out, "</div></section>");

    // Chapter 6: Code Diffs
    let _ = writeln!(
        out,
        r#"<section id="diffs" class="chapter card" data-chapter="diffs" data-chapter-title="6. Proposed Fix &amp; Code Diffs"><h2><span><span class="section-num">6</span>Proposed Fix &amp; Code Diffs</span><span class="badge badge-soft">+{} / -{}</span></h2>"#,
        ctx.diffs.total_additions, ctx.diffs.total_deletions
    );
    let _ = writeln!(
        out,
        "<p><strong>Strategy:</strong> {}</p>",
        escape_html(&ctx.dossier.proposed_fix.strategy).replace('\n', "<br>")
    );
    if !ctx.dossier.proposed_fix.rollback_plan.trim().is_empty() {
        let _ = writeln!(
            out,
            "<p><strong>Rollback Plan:</strong> {}</p>",
            escape_html(&ctx.dossier.proposed_fix.rollback_plan)
        );
    }
    if !ctx.dossier.proposed_fix.files_to_modify.is_empty() {
        let _ = writeln!(out, "<p><strong>Planned Files:</strong> ");
        for f in &ctx.dossier.proposed_fix.files_to_modify {
            let _ = write!(
                out,
                r#"<code class="badge badge-soft" style="text-transform:none;margin-right:4px;">{}</code>"#,
                escape_html(f)
            );
        }
        let _ = writeln!(out, "</p>");
    }

    if !ctx.diffs.files.is_empty() {
        let _ = writeln!(
            out,
            r#"<div class="filter-bar"><input id="diff-filter" class="filter-input" type="search" placeholder="Filter diff files..."><button id="diff-mode-toggle" class="btn" type="button">Split View</button><button id="diff-expand-all" class="btn" type="button">Expand All</button><button id="diff-collapse-all" class="btn" type="button">Collapse All</button></div>"#
        );
        for (i, fd) in ctx.diffs.files.iter().enumerate() {
            render_file_diff(&mut out, i, fd);
        }
    } else if !ctx.dossier.proposed_fix.proposed_patch.trim().is_empty() {
        let _ = writeln!(
            out,
            r#"<p class="muted" style="font-size:0.85rem;">No working-tree git diff yet. Showing proposed patch preview:</p><pre class="code-block">{}</pre>"#,
            escape_html(&ctx.dossier.proposed_fix.proposed_patch)
        );
    } else {
        let _ = writeln!(
            out,
            r#"<p class="muted">No code diffs captured yet for this run.</p>"#
        );
    }
    let _ = writeln!(out, "</section>");

    // Chapter 7: Verification Evidence
    let _ = writeln!(
        out,
        r#"<section id="verification" class="chapter card" data-chapter="verification" data-chapter-title="7. Verification Evidence"><h2><span><span class="section-num">7</span>Verification Evidence</span></h2>"#
    );
    if ctx.dossier.verification.commands_run.is_empty()
        && ctx.dossier.verification.behavioral_checks.is_empty()
    {
        let _ = writeln!(
            out,
            r#"<p class="muted">No post-edit verification results recorded yet.</p>"#
        );
    }
    for cmd in &ctx.dossier.verification.commands_run {
        let badge = if cmd.exit_code == 0 {
            r#"<span class="badge badge-ok">EXIT 0</span>"#
        } else {
            r#"<span class="badge badge-bad">FAILED</span>"#
        };
        let dur_badge = if cmd.duration_ms > 0 {
            format!(r#"<span class="badge badge-soft">{}ms</span>"#, cmd.duration_ms)
        } else {
            String::new()
        };
        let sha_badge = if !cmd.verified_diff_sha.is_empty()
            && cmd.verified_diff_sha == ctx.diffs.diff_sha256
        {
            r#"<span class="badge badge-info">DIFF-VERIFIED</span>"#
        } else {
            ""
        };
        let _ = writeln!(
            out,
            r#"<div class="evidence-item"><div style="display:flex;justify-content:space-between;gap:8px;align-items:center;flex-wrap:wrap;"><code style="font-weight:700;">{}</code><span style="display:flex;gap:6px;flex-wrap:wrap;">{dur_badge}{sha_badge}{badge}</span></div>"#,
            escape_html(&cmd.command)
        );
        if !cmd.stdout_excerpt.trim().is_empty() {
            let _ = writeln!(
                out,
                r#"<pre class="code-block">{}</pre>"#,
                escape_html(&cmd.stdout_excerpt)
            );
        }
        let _ = writeln!(out, "</div>");
    }
    if !ctx.snapshots.is_empty() {
        let _ = writeln!(
            out,
            r#"<div id="snapshots" style="margin-top:16px;"><h3 style="margin:0 0 8px;font-size:0.96rem;">Characterization Snapshots (Before / After)</h3>"#
        );
        for snap in ctx.snapshots {
            let status_badge = if snap.changed {
                r#"<span class="badge badge-warn">CHANGED</span>"#
            } else {
                r#"<span class="badge badge-ok">UNCHANGED</span>"#
            };
            let _ = writeln!(
                out,
                r#"<div class="diff-file"><button type="button" class="diff-file-head" data-diff-toggle><span><strong>{}</strong> <span class="muted mono" style="font-weight:400;">{}</span></span><span>{status_badge}</span></button><div class="diff-file-body"><table class="diff-table"><tbody>"#,
                escape_html(&snap.name),
                escape_html(&snap.command)
            );
            for line in &snap.diff_lines {
                let (cls, prefix) = match line.kind.as_str() {
                    "add" => ("diff-add", "+"),
                    "del" => ("diff-del", "-"),
                    _ => ("", " "),
                };
                let _ = writeln!(
                    out,
                    r#"<tr class="{cls}"><td>{prefix}{}</td></tr>"#,
                    escape_html(&line.text)
                );
            }
            let _ = writeln!(out, "</tbody></table></div></div>");
        }
        let _ = writeln!(out, "</div>");
    }
    if !ctx.dossier.verification.behavioral_checks.is_empty() {
        let _ = writeln!(
            out,
            r#"<div class="table-wrap" style="margin-top:12px;"><table><thead><tr><th>Behavioral Check</th><th>Before</th><th>After</th><th>Result</th></tr></thead><tbody>"#
        );
        for bc in &ctx.dossier.verification.behavioral_checks {
            let res = if bc.passed {
                r#"<span class="badge badge-ok">PASS</span>"#
            } else {
                r#"<span class="badge badge-bad">FAIL</span>"#
            };
            let _ = writeln!(
                out,
                "<tr><td><strong>{}</strong></td><td>{}</td><td>{}</td><td>{res}</td></tr>",
                escape_html(&bc.name),
                escape_html(&bc.before),
                escape_html(&bc.after)
            );
        }
        let _ = writeln!(out, "</tbody></table></div>");
    }
    let _ = writeln!(out, "</section>");

    // Chapter 8: Independent Audit (Unbiased / Blind Review)
    let _ = writeln!(
        out,
        r#"<section id="audit" class="chapter card" data-chapter="audit" data-chapter-title="8. Independent Audit"><h2><span><span class="section-num">8</span>Independent Unbiased Audit</span>"#
    );
    match ctx.audit {
        Some(a) => {
            let v_cls = match a.verdict.to_ascii_uppercase().as_str() {
                "PASS" => "badge-ok",
                "CONCERNS" => "badge-warn",
                _ => "badge-bad",
            };
            let fresh_badge = if a.audited_diff_sha == ctx.diffs.diff_sha256 {
                r#"<span class="badge badge-info">DIFF-MATCHED</span>"#
            } else {
                r#"<span class="badge badge-bad">STALE</span>"#
            };
            let _ = writeln!(
                out,
                r#"<span style="display:flex;gap:6px;flex-wrap:wrap;"><span class="badge badge-soft">{}</span>{fresh_badge}<span class="badge {v_cls}">{}</span></span></h2>"#,
                escape_html(&a.mode),
                escape_html(&a.verdict)
            );
            let _ = writeln!(
                out,
                "<p><strong>Reviewer:</strong> {} · <span class=\"muted mono\">{}</span></p><p>{}</p>",
                escape_html(&a.reviewer),
                escape_html(&a.audited_at),
                escape_html(&a.summary)
            );
            if !a.bias_guards.is_empty() {
                let _ = writeln!(out, "<h3>Anti-Bias Guards Applied</h3><ul>");
                for g in &a.bias_guards {
                    let _ = writeln!(out, "<li>{}</li>", escape_html(g));
                }
                let _ = writeln!(out, "</ul>");
            }
            if !a.findings.is_empty() {
                let _ = writeln!(
                    out,
                    r#"<div class="table-wrap" style="margin-top:12px;"><table><thead><tr><th>Severity</th><th>Category</th><th>Location</th><th>Finding</th><th>Recommendation</th></tr></thead><tbody>"#
                );
                for f in &a.findings {
                    let _ = writeln!(
                        out,
                        r#"<tr><td><span class="badge {}">{}</span></td><td>{}</td><td class="mono" style="font-size:0.8rem;">{}</td><td>{}</td><td>{}</td></tr>"#,
                        risk_badge_class(&f.severity),
                        escape_html(&f.severity),
                        escape_html(&f.category),
                        escape_html(&f.location),
                        escape_html(&f.description),
                        escape_html(&f.recommendation)
                    );
                }
                let _ = writeln!(out, "</tbody></table></div>");
            }
            if !a.missed_external_repos.is_empty() {
                let _ = writeln!(
                    out,
                    "<p style=\"margin-top:12px;\"><strong>Missed External Repos:</strong> {}</p>",
                    escape_html(&a.missed_external_repos.join(", "))
                );
            }
            if !a.missed_edge_cases.is_empty() {
                let _ = writeln!(
                    out,
                    "<p><strong>Missed Edge Cases:</strong> {}</p>",
                    escape_html(&a.missed_edge_cases.join("; "))
                );
            }
        }
        None => {
            let _ = writeln!(out, r#"<span class="badge badge-soft">NOT AUDITED</span></h2>"#);
            let _ = writeln!(
                out,
                r#"<p class="muted">No independent audit recorded yet. Run <code>jujilin audit brief --run {}</code> to generate an anti-bias blind brief for a fresh reviewing agent, then record its verdict with <code>jujilin audit record</code>.</p>"#,
                escape_html(&ctx.scope.task_id)
            );
        }
    }
    let _ = writeln!(out, "</section>");

    // Chapter 9: Human Sign-Off
    let approve_cmd = format!(
        "jujilin approve --run {} --sha {}",
        ctx.scope.task_id, short_sha
    );
    let _ = writeln!(
        out,
        r#"<section id="signoff" class="chapter card" data-chapter="signoff" data-chapter-title="9. Human Sign-Off"><h2><span><span class="section-num">9</span>Human Sign-Off</span></h2>"#,
    );
    let _ = writeln!(
        out,
        r#"<div id="review-checklist" class="checklist" data-run-key="{}-{short_sha}">
  <label><input type="checkbox"> <span>Workflow map accurately reflects entry point, inputs, defaults, transforms, and side effects.</span></label>
  <label><input type="checkbox"> <span>Root cause diagnostic is backed by concrete reproduction proof.</span></label>
  <label><input type="checkbox"> <span>Every registered external project and blast-radius hit has been accounted for.</span></label>
  <label><input type="checkbox"> <span>All detected edge cases have acceptable mitigations or explicit human notes.</span></label>
  <label><input type="checkbox"> <span>Diff footprint and verification outputs match the intended change.</span></label>
</div>
<div style="margin-bottom:10px;"><input id="approve-note" class="filter-input" type="text" placeholder="Optional sign-off note (appended as --note &quot;...&quot;)..." style="width:100%;"></div>
<div class="approve-bar">
  <code id="approve-cmd-text" class="approve-cmd" data-base-cmd="{}">{}</code>
  <button id="copy-approve" class="btn btn-primary" type="button">Copy Command</button>
</div>
</section>"#,
        escape_html(&ctx.scope.task_id),
        escape_html(&approve_cmd),
        escape_html(&approve_cmd)
    );

    // mdBook-style chapter pager
    let _ = writeln!(
        out,
        r#"<nav id="chapter-pager" class="chapter-pager" aria-label="Chapter pagination">
  <button id="prev-chapter" class="pager-btn" type="button" disabled><span class="pager-dir">← Previous</span><span class="pager-title" id="prev-chapter-title"></span></button>
  <button id="next-chapter" class="pager-btn pager-next" type="button"><span class="pager-dir">Next →</span><span class="pager-title" id="next-chapter-title">2. Workflow &amp; Data Flow</span></button>
</nav>"#
    );

    let _ = writeln!(out, "</main>");
    let _ = writeln!(
        out,
        r#"<footer class="footer">Generated by <strong>jujilin</strong> · Branding: {} (primary <code>{}</code>, accent <code>{}</code>) · Self-contained offline verification book</footer>"#,
        escape_html(&b.source),
        escape_html(&b.primary),
        escape_html(&b.accent)
    );
    let _ = writeln!(out, "</div></div>");
    let _ = writeln!(out, "<script>{REPORT_JS}</script>");
    let _ = writeln!(out, "</body></html>");
    out
}

fn render_file_diff(out: &mut String, idx: usize, fd: &FileDiff) {
    let _ = writeln!(
        out,
        r#"<div id="diff-file-{idx}" class="diff-file" data-diff-file data-diff-path="{}">"#,
        escape_html(&fd.path.to_ascii_lowercase())
    );
    let _ = writeln!(
        out,
        r#"<button type="button" class="diff-file-head" data-diff-toggle><span><span class="badge badge-soft">{}</span> <span class="mono">{}</span></span><span><span class="badge badge-ok">+{}</span> <span class="badge badge-bad">-{}</span></span></button>"#,
        escape_html(&fd.repo),
        escape_html(&fd.path),
        fd.additions,
        fd.deletions
    );
    // Unified view table
    let _ = writeln!(out, r#"<div class="diff-file-body"><table class="diff-table diff-table-unified"><tbody>"#);
    for hunk in &fd.hunks {
        let _ = writeln!(
            out,
            r#"<tr class="diff-hunk"><td class="diff-ln">...</td><td class="diff-ln">...</td><td>{}</td></tr>"#,
            escape_html(&hunk.header)
        );
        for line in &hunk.lines {
            let (cls, prefix) = match line.kind {
                LineKind::Add => ("diff-add", "+"),
                LineKind::Del => ("diff-del", "-"),
                LineKind::Context => ("", " "),
            };
            let ol = line.old_line.map_or(String::new(), |n| n.to_string());
            let nl = line.new_line.map_or(String::new(), |n| n.to_string());
            let _ = writeln!(
                out,
                r#"<tr class="{cls}"><td class="diff-ln">{ol}</td><td class="diff-ln">{nl}</td><td>{prefix}{}</td></tr>"#,
                escape_html(&line.text)
            );
        }
    }
    let _ = writeln!(out, "</tbody></table>");

    // Split side-by-side view table
    let _ = writeln!(out, r#"<table class="diff-table diff-table-split"><tbody>"#);
    for hunk in &fd.hunks {
        let _ = writeln!(
            out,
            r#"<tr class="diff-hunk"><td class="diff-ln">...</td><td>{}</td><td class="diff-ln">...</td><td></td></tr>"#,
            escape_html(&hunk.header)
        );
        let mut i = 0usize;
        while i < hunk.lines.len() {
            match hunk.lines[i].kind {
                LineKind::Context => {
                    let l = &hunk.lines[i];
                    let ol = l.old_line.map_or(String::new(), |n| n.to_string());
                    let nl = l.new_line.map_or(String::new(), |n| n.to_string());
                    let esc = escape_html(&l.text);
                    let _ = writeln!(
                        out,
                        r#"<tr><td class="diff-ln">{ol}</td><td class="split-cell">{esc}</td><td class="diff-ln">{nl}</td><td class="split-cell">{esc}</td></tr>"#
                    );
                    i += 1;
                }
                LineKind::Del => {
                    let del_start = i;
                    while i < hunk.lines.len() && hunk.lines[i].kind == LineKind::Del {
                        i += 1;
                    }
                    let add_start = i;
                    while i < hunk.lines.len() && hunk.lines[i].kind == LineKind::Add {
                        i += 1;
                    }
                    let dels = &hunk.lines[del_start..add_start];
                    let adds = &hunk.lines[add_start..i];
                    let pairs = dels.len().max(adds.len());
                    for k in 0..pairs {
                        let (l_cls, l_ln, l_txt) = match dels.get(k) {
                            Some(d) => (
                                "diff-del",
                                d.old_line.map_or(String::new(), |n| n.to_string()),
                                escape_html(&d.text),
                            ),
                            None => ("split-empty", String::new(), String::new()),
                        };
                        let (r_cls, r_ln, r_txt) = match adds.get(k) {
                            Some(a) => (
                                "diff-add",
                                a.new_line.map_or(String::new(), |n| n.to_string()),
                                escape_html(&a.text),
                            ),
                            None => ("split-empty", String::new(), String::new()),
                        };
                        let _ = writeln!(
                            out,
                            r#"<tr><td class="diff-ln {l_cls}">{l_ln}</td><td class="split-cell {l_cls}">{l_txt}</td><td class="diff-ln {r_cls}">{r_ln}</td><td class="split-cell {r_cls}">{r_txt}</td></tr>"#
                        );
                    }
                }
                LineKind::Add => {
                    let a = &hunk.lines[i];
                    let nl = a.new_line.map_or(String::new(), |n| n.to_string());
                    let esc = escape_html(&a.text);
                    let _ = writeln!(
                        out,
                        r#"<tr><td class="diff-ln split-empty"></td><td class="split-cell split-empty"></td><td class="diff-ln diff-add">{nl}</td><td class="split-cell diff-add">{esc}</td></tr>"#
                    );
                    i += 1;
                }
            }
        }
    }
    let _ = writeln!(out, "</tbody></table></div></div>");
}

fn render_coupling_svg(
    primary_name: &str,
    impacts: &[crate::state::ExternalImpact],
    db_objects_count: usize,
) -> String {
    let mut right_nodes: Vec<(String, String, &'static str)> = impacts
        .iter()
        .map(|i| {
            let color = match i.risk.to_ascii_uppercase().as_str() {
                "CRITICAL" | "HIGH" => "var(--bad)",
                "MEDIUM" => "var(--warn)",
                _ => "var(--ok)",
            };
            (
                trunc_chars(&i.project, 24),
                trunc_chars(
                    &format!("{} · {}", if i.checked { "CHECKED" } else { "UNCHECKED" }, i.risk),
                    24,
                ),
                color,
            )
        })
        .collect();
    if db_objects_count > 0 {
        right_nodes.push((
            "Live Database".to_string(),
            format!("{db_objects_count} object(s) matched"),
            "var(--accent)",
        ));
    }
    if right_nodes.is_empty() {
        return String::new();
    }

    let node_h: usize = 48;
    let gap_y: usize = 12;
    let pad: usize = 12;
    let total_h = pad * 2 + right_nodes.len() * node_h + right_nodes.len().saturating_sub(1) * gap_y;
    let total_w: usize = 640;
    let left_x: usize = 14;
    let left_w: usize = 190;
    let left_y = (total_h - 56) / 2;
    let right_x: usize = 390;
    let right_w: usize = 230;
    let cy_left = left_y + 28;

    let mut s = String::with_capacity(1024);
    let _ = write!(
        s,
        r#"<svg class="workflow-svg" viewBox="0 0 {total_w} {total_h}" width="{total_w}" height="{total_h}" role="img" aria-label="System coupling diagram">"#
    );
    let _ = write!(
        s,
        r#"<rect x="{left_x}" y="{left_y}" width="{left_w}" height="56" rx="10" fill="var(--primary-soft)" stroke="var(--primary)" stroke-width="1.5"/>"#,
    );
    let _ = write!(
        s,
        r#"<text x="{}" y="{}" font-size="10" font-weight="700" fill="var(--accent-text)">PRIMARY PROJECT</text>"#,
        left_x + 12,
        left_y + 21
    );
    let _ = write!(
        s,
        r#"<text x="{}" y="{}" font-size="12.5" font-weight="700" fill="var(--text)">{}</text>"#,
        left_x + 12,
        left_y + 40,
        escape_html(&trunc_chars(primary_name, 22))
    );

    for (idx, (label, sub, stroke)) in right_nodes.iter().enumerate() {
        let y = pad + idx * (node_h + gap_y);
        let cy_right = y + node_h / 2;
        let _ = write!(
            s,
            r#"<path d="M {},{} C {},{} {},{} {},{}" fill="none" stroke="{stroke}" stroke-width="1.75"/>"#,
            left_x + left_w,
            cy_left,
            left_x + left_w + 80,
            cy_left,
            right_x - 80,
            cy_right,
            right_x,
            cy_right
        );
        let _ = write!(
            s,
            r#"<rect x="{right_x}" y="{y}" width="{right_w}" height="{node_h}" rx="10" fill="var(--bg)" stroke="{stroke}" stroke-width="1.5"/>"#,
        );
        let _ = write!(
            s,
            r#"<text x="{}" y="{}" font-size="12" font-weight="700" fill="var(--text)">{}</text>"#,
            right_x + 12,
            y + 20,
            escape_html(label)
        );
        let _ = write!(
            s,
            r#"<text x="{}" y="{}" font-size="10" fill="var(--text-muted)">{}</text>"#,
            right_x + 12,
            y + 36,
            escape_html(sub)
        );
    }

    s.push_str("</svg>");
    s
}

fn trunc_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn render_workflow_svg(steps: &[WorkflowStep]) -> String {
    let box_w: usize = 204;
    let box_h: usize = 74;
    let gap: usize = 30;
    let pad_x: usize = 8;
    let pad_y: usize = 10;
    let n = steps.len();
    let total_w = pad_x * 2 + n * box_w + n.saturating_sub(1) * gap;
    let total_h = pad_y * 2 + box_h;

    let mut s = String::with_capacity(1024);
    let _ = write!(
        s,
        r#"<svg class="workflow-svg" viewBox="0 0 {total_w} {total_h}" width="{total_w}" height="{total_h}" role="img" aria-label="Workflow pipeline diagram">"#
    );

    for (i, step) in steps.iter().enumerate() {
        let x = pad_x + i * (box_w + gap);
        let y = pad_y;
        let ord = if step.order == 0 { i + 1 } else { step.order };
        let layer = escape_html(&trunc_chars(&format!("Step {ord} · {}", step.layer), 26));
        let comp = escape_html(&trunc_chars(&step.component, 25));
        let loc = escape_html(&trunc_chars(&step.location, 29));

        let _ = write!(
            s,
            r#"<rect x="{x}" y="{y}" width="{box_w}" height="{box_h}" rx="10" fill="var(--bg)" stroke="var(--border)" stroke-width="1.5"/>"#,
        );
        let _ = write!(
            s,
            r#"<text x="{}" y="{}" font-size="10" font-weight="700" fill="var(--accent-text)" text-anchor="start">{layer}</text>"#,
            x + 12,
            y + 21
        );
        let _ = write!(
            s,
            r#"<text x="{}" y="{}" font-size="12.5" font-weight="700" fill="var(--text)" text-anchor="start">{comp}</text>"#,
            x + 12,
            y + 42
        );
        let _ = write!(
            s,
            r#"<text x="{}" y="{}" font-size="10" font-family="ui-monospace,SFMono-Regular,Menlo,monospace" fill="var(--text-muted)" text-anchor="start">{loc}</text>"#,
            x + 12,
            y + 60
        );

        if i + 1 < n {
            let x1 = x + box_w;
            let x2 = x1 + gap - 6;
            let cy = y + box_h / 2;
            let _ = write!(
                s,
                r#"<line x1="{x1}" y1="{cy}" x2="{x2}" y2="{cy}" stroke="var(--primary)" stroke-width="2"/>"#,
            );
            let _ = write!(
                s,
                r#"<polygon points="{},{} {},{} {},{}" fill="var(--primary)"/>"#,
                x2 + 6,
                cy,
                x2 - 1,
                cy - 5,
                x2 - 1,
                cy + 5
            );
        }
    }

    s.push_str("</svg>");
    s
}
