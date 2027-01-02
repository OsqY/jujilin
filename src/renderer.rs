use std::fmt::Write as _;

use crate::audit::AuditReport;
use crate::branding::ResolvedBranding;
use crate::cli::Stage;
use crate::config::ResolvedGuideline;
use crate::db::LiveDbReport;
use crate::diff::{DiffBundle, FileDiff, LineKind};
use crate::i18n::{Lang, ThemeMode};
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
    pub guidelines: &'a [ResolvedGuideline],
    pub lang: Lang,
    pub theme: ThemeMode,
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

/// Format inline backtick code spans (HTML-escaped) inside plain text.
fn render_inline_prose(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('`') {
        out.push_str(&escape_html(&rest[..open]));
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('`') {
            let code = &after_open[..close];
            if !code.is_empty() {
                out.push_str(r#"<code class="inline-code">"#);
                out.push_str(&escape_html(code));
                out.push_str("</code>");
            } else {
                out.push_str("``");
            }
            rest = &after_open[close + 1..];
        } else {
            out.push('`');
            rest = after_open;
            break;
        }
    }
    out.push_str(&escape_html(rest));
    out
}

/// Match a leading numbered list prefix (`1. `, `2) `, etc.) and return the item text.
fn strip_numbered_prefix(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let digits_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 || digits_len > 3 {
        return None;
    }
    let after_digits = &trimmed[digits_len..];
    let after_delim = after_digits
        .strip_prefix(". ")
        .or_else(|| after_digits.strip_prefix(") "))?;
    Some(after_delim.trim())
}

/// Match a leading bullet prefix (`- `, `* `, `• `) and return the item text.
fn strip_bullet_prefix(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("• "))
        .map(str::trim)
}

/// Split a single dense line containing inline numbered steps (`1. Foo 2. Bar 3. Baz`)
/// into separate lines so they render as a readable `<ol>` list.
fn split_inline_numbered_steps(text: &str) -> Option<(String, Vec<String>)> {
    if text.contains('\n') {
        return None;
    }
    let start_pos = text.find("1. ").or_else(|| text.find("1) "))?;
    // Ensure we see `2. ` or `2) ` after `1. ` and preceded by whitespace.
    let second_marker = if text[start_pos..].starts_with("1. ") {
        " 2. "
    } else {
        " 2) "
    };
    if !text[start_pos + 3..].contains(second_marker) {
        return None;
    }
    let prefix = text[..start_pos].trim().to_string();
    let mut remainder = text[start_pos..].trim();
    let mut items = Vec::new();
    let mut next_num = 2usize;
    let delim = if remainder.starts_with("1. ") { ". " } else { ") " };

    // Strip the leading `1. ` / `1) `.
    remainder = &remainder[3..];
    while let Some(pos) = remainder.find(&format!(" {next_num}{delim}")) {
        let item = remainder[..pos].trim();
        if !item.is_empty() {
            items.push(item.to_string());
        }
        let marker_len = format!(" {next_num}{delim}").len();
        remainder = &remainder[pos + marker_len..];
        next_num += 1;
    }
    let last = remainder.trim();
    if !last.is_empty() {
        items.push(last.to_string());
    }
    if items.len() >= 2 {
        Some((prefix, items))
    } else {
        None
    }
}

/// Render user/agent prose into readable, HTML-escaped paragraphs, `<ol>`/`<ul>` lists,
/// and inline code spans — preventing dense walls of text in Strategy, Problem, Diagnostic,
/// and Edge Case cards.
pub fn render_rich_prose(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut out = String::new();

    if let Some((prefix, items)) = split_inline_numbered_steps(trimmed) {
        if !prefix.is_empty() {
            let _ = writeln!(out, "<p>{}</p>", render_inline_prose(&prefix));
        }
        out.push_str(r#"<ol class="prose-list">"#);
        for item in items {
            let _ = write!(out, "<li>{}</li>", render_inline_prose(&item));
        }
        out.push_str("</ol>");
        return out;
    }

    for block in trimmed.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }

        let mut i = 0;
        while i < lines.len() {
            if strip_bullet_prefix(lines[i]).is_some() {
                out.push_str(r#"<ul class="prose-list">"#);
                while i < lines.len() {
                    if let Some(item) = strip_bullet_prefix(lines[i]) {
                        let _ = write!(out, "<li>{}</li>", render_inline_prose(item));
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.push_str("</ul>");
            } else if strip_numbered_prefix(lines[i]).is_some() {
                out.push_str(r#"<ol class="prose-list">"#);
                while i < lines.len() {
                    if let Some(item) = strip_numbered_prefix(lines[i]) {
                        let _ = write!(out, "<li>{}</li>", render_inline_prose(item));
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.push_str("</ol>");
            } else {
                out.push_str("<p>");
                let mut first = true;
                while i < lines.len()
                    && strip_bullet_prefix(lines[i]).is_none()
                    && strip_numbered_prefix(lines[i]).is_none()
                {
                    if !first {
                        out.push_str("<br>");
                    }
                    out.push_str(&render_inline_prose(lines[i].trim()));
                    first = false;
                    i += 1;
                }
                out.push_str("</p>");
            }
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

fn edge_status_badge(status: &str, lang: Lang) -> (&'static str, String) {
    let cls = match status {
        "verified" => "badge-ok",
        "mitigated" => "badge-info",
        "out_of_scope" => "badge-soft",
        _ => "badge-warn",
    };
    (cls, lang.edge_status_label(status))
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
    render_html_with_extras(ctx, None, &[])
}

pub fn render_html_with_extras(
    ctx: &RenderContext<'_>,
    dry_run: Option<&crate::db::DbDryRunReport>,
    memories: &[crate::memory::MemoryMatch],
) -> String {
    let b = ctx.branding;
    let lang = ctx.lang;
    let s = lang.strings();
    let short_sha = &ctx.dossier_sha[..ctx.dossier_sha.len().min(12)];
    let stage_label = lang.stage_label(ctx.stage.as_str());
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
                r#"<span class="badge badge-ok">{} ({})</span>"#,
                escape_html(s.approved_by),
                escape_html(&a.approved_by)
            )
        }
        Some(_) => format!(r#"<span class="badge badge-warn">{}</span>"#, escape_html(s.stale_approval)),
        None => format!(r#"<span class="badge badge-soft">{}</span>"#, escape_html(s.pending_signoff)),
    };

    // Build nested sub-navigation lists for sidebar chapters.
    let workflow_subs: Vec<(String, String, String)> = ctx
        .dossier
        .workflow_map
        .steps
        .iter()
        .enumerate()
        .map(|(i, st)| {
            let ord = if st.order == 0 { i + 1 } else { st.order };
            (
                format!("step-{i}"),
                format!("{} {ord}: {}", s.step_word, st.component),
                lang.category_label(&st.layer),
            )
        })
        .collect();

    let diagnostic_subs: Vec<(String, String, String)> = ctx
        .dossier
        .diagnostic
        .evidence
        .iter()
        .enumerate()
        .map(|(i, e)| (format!("evidence-{i}"), e.title.clone(), lang.category_label(&e.kind)))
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
                    lang.risk_label(&imp.risk)
                } else {
                    lang.checked_label(false).to_string()
                },
            )
        })
        .collect();
    if let Some(blast) = ctx.blast {
        impact_subs.push((
            "blast-radius".to_string(),
            s.blast_radius_hits.to_string(),
            format!("{}", blast.total_matches),
        ));
        let struct_total = blast.sql_findings.len() + blast.contract_findings.len();
        if struct_total > 0 {
            impact_subs.push((
                "structural-findings".to_string(),
                s.structural_findings.to_string(),
                format!("{struct_total}"),
            ));
        }
        if !blast.call_graph.is_empty() {
            impact_subs.push((
                "call-graph".to_string(),
                s.call_graph_callers.to_string(),
                format!("{}", blast.call_graph.len()),
            ));
        }
    }
    if let Some(db) = ctx.live_db
        && !db.objects.is_empty()
    {
        impact_subs.push((
            "live-db-objects".to_string(),
            s.live_db_objects.to_string(),
            format!("{}", db.objects.len()),
        ));
    }

    let ver_subs: Vec<(String, String, String)> = if ctx.snapshots.is_empty() {
        Vec::new()
    } else {
        vec![(
            "snapshots".to_string(),
            s.snapshots_heading.to_string(),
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
                lang.risk_label(&ec.severity),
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
        r#"<html lang="{}" data-theme="{}" data-default-theme="{}" data-sidebar="open" data-view="book" data-diff-mode="unified" data-label-copy="{}" data-label-copied="{}">"#,
        lang.html_lang(),
        ctx.theme.initial_html_theme(),
        ctx.theme.as_attr(),
        escape_html(s.copy_btn),
        escape_html(s.copied_btn)
    );
    let _ = writeln!(out, "<head>");
    let _ = writeln!(out, r#"<meta charset="utf-8">"#);
    out.push_str(
        r#"<script>(function(){try{var r=document.documentElement,s=localStorage.getItem('jujilin-theme'),d=r.getAttribute('data-default-theme')||'auto';if(s==='dark'||s==='light'){r.setAttribute('data-theme',s);}else if(d==='dark'||d==='light'){r.setAttribute('data-theme',d);}else if(window.matchMedia&&window.matchMedia('(prefers-color-scheme: dark)').matches){r.setAttribute('data-theme','dark');}}catch(_){}})();</script>"#,
    );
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
        r#"<aside id="sidebar" class="sidebar" aria-label="{}">"#,
        escape_html(s.sidebar_label)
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
        r#"<div class="sidebar-search"><input id="toc-search" class="toc-search-input" type="search" placeholder="{}" aria-label="{}"></div>"#,
        escape_html(s.filter_chapters),
        escape_html(s.filter_chapters)
    );

    let _ = writeln!(out, r#"<nav class="sidebar-nav"><ol class="chapter-list">"#);
    render_toc_item(&mut out, 1, "overview", s.ch_overview, &[], false);
    render_toc_item(&mut out, 2, "workflow", s.ch_workflow, &workflow_subs, false);
    render_toc_item(&mut out, 3, "diagnostic", s.ch_diagnostic, &diagnostic_subs, false);
    render_toc_item(&mut out, 4, "impact", s.ch_impact, &impact_subs, false);
    render_toc_item(&mut out, 5, "edge-cases", s.ch_edge_cases, &edge_subs, false);
    render_toc_item(&mut out, 6, "diffs", s.ch_diffs, &diff_subs, false);
    render_toc_item(&mut out, 7, "verification", s.ch_verification, &ver_subs, false);
    render_toc_item(&mut out, 8, "audit", s.ch_audit, &[], false);
    render_toc_item(&mut out, 9, "signoff", s.ch_signoff, &[], false);
    let _ = writeln!(out, "</ol></nav>");

    let _ = writeln!(
        out,
        r#"<div class="sidebar-footer">
  <div class="swatch-row"><span class="swatch" style="background:{};" title="Primary {}"></span><span class="swatch" style="background:{};" title="Accent {}"></span><span class="muted">{}</span></div>
  <div class="muted" style="font-size:0.72rem;margin-top:4px;">{}</div>
</div>"#,
        escape_html(&b.primary),
        escape_html(&b.primary),
        escape_html(&b.accent),
        escape_html(&b.accent),
        escape_html(&b.source),
        escape_html(s.keys_hint)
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
        r#"<button id="sidebar-toggle" class="btn icon-btn" type="button" aria-controls="sidebar" aria-expanded="true" title="{}">☰</button>"#,
        escape_html(s.toggle_sidebar)
    );
    let _ = writeln!(
        out,
        r#"<h1 class="doc-title">{}: {}</h1>"#,
        escape_html(&ctx.scope.task_id),
        escape_html(&ctx.scope.title)
    );
    let _ = writeln!(out, "</div>");
    let _ = writeln!(out, r#"<div class="topbar-meta">"#);
    let _ = writeln!(out, r#"<span class="badge badge-primary">{}</span>"#, escape_html(&stage_label));
    let _ = writeln!(
        out,
        r#"<span class="badge {}">{}: {}</span>"#,
        risk_badge_class(&ctx.dossier.risk_level),
        escape_html(s.th_risk),
        escape_html(&lang.risk_label(&ctx.dossier.risk_level))
    );
    let _ = writeln!(out, "{approval_badge}");
    let _ = writeln!(
        out,
        r#"<button id="view-toggle" class="btn" type="button" data-label-all="{}" data-label-book="{}">{}</button>"#,
        escape_html(s.all_chapters),
        escape_html(s.book_view),
        escape_html(s.all_chapters)
    );
    let _ = writeln!(
        out,
        r#"<button id="print-btn" class="btn" type="button" title="{}">{}</button>"#,
        escape_html(s.pdf_print),
        escape_html(s.pdf_print)
    );
    let _ = writeln!(
        out,
        r#"<button id="theme-toggle" class="btn" type="button" data-label-dark="{}" data-label-light="{}">{}</button>"#,
        escape_html(s.dark_mode),
        escape_html(s.light_mode),
        escape_html(s.dark_mode)
    );
    let _ = writeln!(out, "</div></div></header>");

    let _ = writeln!(out, r#"<main class="book-content">"#);

    // Chapter 1: Overview & Problem (includes KPI strip)
    let _ = writeln!(
        out,
        r#"<section id="overview" class="chapter card active" data-chapter="overview" data-chapter-title="1. {}"><h2><span><span class="section-num">1</span>{}</span></h2>"#,
        escape_html(s.ch_overview),
        escape_html(s.ch_overview)
    );
    let _ = writeln!(out, r#"<div class="kpi-grid">"#);
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">{}</div><div class="kpi-value">{}</div><div class="kpi-sub">{} {}</div></div>"#,
        escape_html(s.kpi_risk),
        escape_html(&lang.risk_label(&ctx.dossier.risk_level)),
        escape_html(s.kpi_stage_prefix),
        escape_html(&stage_label)
    );
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">{}</div><div class="kpi-value">{ext_checked} / {ext_total}</div><div class="kpi-sub">{}</div></div>"#,
        escape_html(s.kpi_external),
        escape_html(s.kpi_external_sub)
    );
    let needs_check_ec = ctx
        .dossier
        .edge_cases
        .iter()
        .filter(|e| e.status == "needs_human_check")
        .count();
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">{}</div><div class="kpi-value">{}</div><div class="kpi-sub">{needs_check_ec} {}</div></div>"#,
        escape_html(s.kpi_edge_cases),
        ctx.dossier.edge_cases.len(),
        escape_html(s.kpi_need_check)
    );
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">{}</div><div class="kpi-value">{} {}</div><div class="kpi-sub">+{} / -{} {}</div></div>"#,
        escape_html(s.kpi_diff_footprint),
        ctx.diffs.files.len(),
        escape_html(s.kpi_files),
        ctx.diffs.total_additions,
        ctx.diffs.total_deletions,
        escape_html(s.kpi_lines)
    );
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">{}</div><div class="kpi-value">{ver_passed} / {ver_total}</div><div class="kpi-sub">{}</div></div>"#,
        escape_html(s.kpi_verification),
        escape_html(s.kpi_passing_checks)
    );
    let (audit_val, audit_sub) = match ctx.audit {
        Some(a) => (
            escape_html(&lang.verdict_label(&a.verdict)),
            format!("{} ({})", escape_html(&a.reviewer), escape_html(&lang.audit_mode_label(&a.mode))),
        ),
        None => (escape_html(s.pending_label), escape_html(s.kpi_not_audited)),
    };
    let _ = writeln!(
        out,
        r#"<div class="kpi-card"><div class="kpi-label">{}</div><div class="kpi-value">{audit_val}</div><div class="kpi-sub">{audit_sub}</div></div>"#,
        escape_html(s.kpi_audit_verdict)
    );
    let _ = writeln!(out, "</div>");

    // Blocker / readiness summary banner (human-readable labels only — no raw snake_case).
    let unchecked_ext = ctx
        .dossier
        .external_impacts
        .iter()
        .filter(|e| !e.checked)
        .count();
    if unchecked_ext > 0 || needs_check_ec > 0 {
        let _ = writeln!(
            out,
            r#"<div class="status-banner status-banner-warn"><strong>{}</strong> {unchecked_ext} {} · {needs_check_ec} {}.</div>"#,
            escape_html(s.banner_warn_prefix),
            escape_html(s.banner_unchecked_ext),
            escape_html(s.banner_edge_need_review)
        );
    } else {
        let _ = writeln!(
            out,
            r#"<div class="status-banner status-banner-ok"><strong>{}</strong> {ext_total} {}</div>"#,
            escape_html(s.banner_ok_prefix),
            escape_html(s.banner_ok_body)
        );
    }

    let _ = writeln!(out, r#"<div class="problem-body">"#);
    if !ctx.dossier.problem.summary.trim().is_empty() {
        let _ = writeln!(
            out,
            "<p class=\"problem-summary\"><strong>{}</strong></p>",
            escape_html(&ctx.dossier.problem.summary)
        );
    }
    if !ctx.dossier.problem.description.trim().is_empty() {
        let _ = writeln!(
            out,
            r#"<div class="prose-body">{}</div>"#,
            render_rich_prose(&ctx.dossier.problem.description)
        );
    }
    if !ctx.dossier.problem.acceptance_criteria.is_empty() {
        let _ = writeln!(out, "<h3>{}</h3><ul>", escape_html(s.acceptance_criteria));
        for ac in &ctx.dossier.problem.acceptance_criteria {
            let _ = writeln!(out, "<li>{}</li>", escape_html(ac));
        }
        let _ = writeln!(out, "</ul>");
    }
    if !ctx.guidelines.is_empty() {
        let _ = writeln!(
            out,
            r#"<div id="project-guidelines" style="margin-top:16px;"><h3>{}</h3>"#,
            escape_html(s.project_guidelines)
        );
        for g in ctx.guidelines {
            let sev_badge = if g.severity.trim().is_empty() {
                String::new()
            } else {
                format!(
                    r#" <span class="badge {}">{}</span>"#,
                    risk_badge_class(&g.severity),
                    escape_html(&lang.risk_label(&g.severity))
                )
            };
            let cat_badge = if g.category.trim().is_empty() {
                String::new()
            } else {
                format!(
                    r#" <span class="badge badge-soft">{}</span>"#,
                    escape_html(&lang.category_label(&g.category))
                )
            };
            let desc_html = if g.description.trim().is_empty() {
                String::new()
            } else {
                format!(
                    r#"<div style="font-size:0.88rem;margin-top:4px;">{}</div>"#,
                    escape_html(&g.description).replace('\n', "<br>")
                )
            };
            let _ = writeln!(
                out,
                r#"<div class="evidence-item"><div style="display:flex;justify-content:space-between;gap:8px;align-items:center;flex-wrap:wrap;"><strong>{}</strong><span style="display:flex;gap:4px;flex-wrap:wrap;"><span class="badge badge-accent">{}</span>{cat_badge}{sev_badge}</span></div>{desc_html}</div>"#,
                escape_html(&g.title),
                escape_html(&g.scope_label)
            );
        }
        let _ = writeln!(out, "</div>");
    }
    if !memories.is_empty() {
        let _ = writeln!(
            out,
            r#"<div id="tribal-memory" style="margin-top:16px;"><h3>Previously on This Table / Module (Tribal Memory)</h3>"#
        );
        for m in memories {
            let matched = escape_html(&m.matched_on.join(", "));
            let _ = writeln!(
                out,
                r#"<div class="evidence-item"><div style="display:flex;justify-content:space-between;gap:8px;align-items:center;flex-wrap:wrap;"><strong>{} — {}</strong><span style="display:flex;gap:4px;flex-wrap:wrap;"><span class="badge badge-info">{}</span><span class="badge {}">{}</span></span></div>"#,
                escape_html(&m.entry.run_id),
                escape_html(&m.entry.title),
                matched,
                risk_badge_class(&m.entry.risk_level),
                escape_html(&lang.risk_label(&m.entry.risk_level))
            );
            if !m.entry.root_cause.trim().is_empty() {
                let _ = writeln!(
                    out,
                    r#"<div style="font-size:0.86rem;margin-top:4px;"><strong>Root cause:</strong> {}</div>"#,
                    escape_html(&m.entry.root_cause)
                );
            }
            for ec in m.entry.edge_cases.iter().take(3) {
                let _ = writeln!(
                    out,
                    r#"<div class="muted" style="font-size:0.82rem;margin-top:2px;">• <code>{}</code> {}: {}</div>"#,
                    escape_html(&ec.id),
                    escape_html(&ec.title),
                    escape_html(&ec.mitigation)
                );
            }
            let _ = writeln!(out, "</div>");
        }
        let _ = writeln!(out, "</div>");
    }
    let _ = writeln!(out, "</div></section>");

    // Chapter 2: Workflow & Data Flow
    let _ = writeln!(
        out,
        r#"<section id="workflow" class="chapter card" data-chapter="workflow" data-chapter-title="2. {}"><h2><span><span class="section-num">2</span>{}</span><span class="badge badge-soft">{} {}</span></h2>"#,
        escape_html(s.ch_workflow),
        escape_html(s.ch_workflow),
        escape_html(s.entry_prefix),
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
            r#"<div class="flow-step-head"><div><span class="badge badge-accent">{} {ord} · {}</span> <strong>{}</strong></div><code class="ref-chip">{}</code></div>"#,
            escape_html(s.step_word),
            escape_html(&lang.category_label(&step.layer)),
            escape_html(&step.component),
            escape_html(&step.location)
        );
        let _ = writeln!(out, r#"<div class="flow-step-meta">"#);
        if !step.inputs.trim().is_empty() {
            let _ = writeln!(
                out,
                "<div><strong>{}</strong> {}</div>",
                escape_html(s.inputs),
                escape_html(&step.inputs)
            );
        }
        if !step.defaults_and_transforms.trim().is_empty() {
            let _ = writeln!(
                out,
                "<div><strong>{}</strong> {}</div>",
                escape_html(s.defaults_transforms),
                escape_html(&step.defaults_and_transforms)
            );
        }
        if !step.outputs_and_side_effects.trim().is_empty() {
            let _ = writeln!(
                out,
                "<div><strong>{}</strong> {}</div>",
                escape_html(s.outputs_side_effects),
                escape_html(&step.outputs_and_side_effects)
            );
        }
        let _ = writeln!(out, "</div></div>");
    }
    let _ = writeln!(out, "</div>");
    if !ctx.dossier.workflow_map.mermaid.trim().is_empty() {
        let _ = writeln!(
            out,
            r#"<details style="margin-top:12px;"><summary class="muted" style="cursor:pointer;font-size:0.84rem;font-weight:600;">{}</summary><pre class="code-block">{}</pre></details>"#,
            escape_html(s.mermaid_source),
            escape_html(&ctx.dossier.workflow_map.mermaid)
        );
    }
    let _ = writeln!(out, "</section>");

    // Chapter 3: Diagnostic & Proof
    let _ = writeln!(
        out,
        r#"<section id="diagnostic" class="chapter card" data-chapter="diagnostic" data-chapter-title="3. {}"><h2><span><span class="section-num">3</span>{}</span></h2>"#,
        escape_html(s.ch_diagnostic),
        escape_html(s.ch_diagnostic_full)
    );
    let _ = writeln!(out, r#"<div class="fix-plan-stack">"#);
    let _ = writeln!(
        out,
        r#"<div class="prose-block"><div class="prose-label">{}</div><div class="prose-body">{}</div></div>"#,
        escape_html(s.root_cause),
        render_rich_prose(&ctx.dossier.diagnostic.root_cause)
    );
    let _ = writeln!(
        out,
        r#"<div class="prose-block"><div class="prose-label">{}</div><div class="prose-body">{}</div></div>"#,
        escape_html(s.current_behavior_proof),
        render_rich_prose(&ctx.dossier.diagnostic.current_behavior_proof)
    );
    let _ = writeln!(out, "</div>");
    for (i, ev) in ctx.dossier.diagnostic.evidence.iter().enumerate() {
        let _ = writeln!(
            out,
            r#"<div id="evidence-{i}" class="evidence-item"><div style="display:flex;justify-content:space-between;gap:8px;flex-wrap:wrap;"><strong>{}</strong><span class="muted mono" style="font-size:0.8rem;">{} {}</span></div><pre class="code-block">{}</pre></div>"#,
            escape_html(&ev.title),
            escape_html(&lang.category_label(&ev.kind)),
            escape_html(&ev.location),
            escape_html(&ev.content)
        );
    }
    let _ = writeln!(out, "</section>");

    // Chapter 4: Cross-Project Impact Matrix + Blast Radius
    let _ = writeln!(
        out,
        r#"<section id="impact" class="chapter card" data-chapter="impact" data-chapter-title="4. {}"><h2><span><span class="section-num">4</span>{}</span><span class="badge badge-soft">{ext_checked} / {ext_total}</span></h2>"#,
        escape_html(s.ch_impact),
        escape_html(s.ch_impact_full)
    );
    let db_count = ctx.live_db.map_or(0, |d| d.objects.len());
    if !ctx.dossier.external_impacts.is_empty() || db_count > 0 {
        let svg = render_coupling_svg(
            &ctx.scope.project_name,
            &ctx.dossier.external_impacts,
            db_count,
            lang,
        );
        let _ = writeln!(out, r#"<div class="workflow-svg-wrap">{svg}</div>"#);
    }
    let _ = writeln!(
        out,
        r#"<div class="filter-bar"><input id="impact-filter" class="filter-input" type="search" placeholder="{}"></div>"#,
        escape_html(s.filter_impacts)
    );
    let _ = writeln!(
        out,
        r#"<div class="table-wrap"><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
        escape_html(s.th_project),
        escape_html(s.th_status),
        escape_html(s.th_coupling),
        escape_html(s.th_risk),
        escape_html(s.th_analysis_refs),
        escape_html(s.th_action)
    );
    if ctx.dossier.external_impacts.is_empty() && ctx.scope.external_projects.is_empty() {
        let _ = writeln!(
            out,
            r#"<tr data-impact-row><td colspan="6" class="muted">{}</td></tr>"#,
            escape_html(s.no_external_projects)
        );
    } else {
        for (i, imp) in ctx.dossier.external_impacts.iter().enumerate() {
            let status_badge = if imp.checked {
                format!(r#"<span class="badge badge-ok">{}</span>"#, escape_html(lang.checked_label(true)))
            } else {
                format!(r#"<span class="badge badge-bad">{}</span>"#, escape_html(lang.checked_label(false)))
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
                escape_html(&lang.risk_label(&imp.risk)),
                escape_html(&imp.analysis),
                escape_html(&imp.action_required)
            );
        }
    }
    let _ = writeln!(out, "</tbody></table></div>");

    if let Some(blast) = ctx.blast {
        let _ = writeln!(
            out,
            r#"<details id="blast-radius" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">{} ({})</summary>"#,
            escape_html(s.blast_radius_hits),
            blast.total_matches
        );
        let _ = writeln!(
            out,
            r#"<div class="table-wrap" style="margin-top:8px;"><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
            escape_html(s.th_repo),
            escape_html(s.th_file_line),
            escape_html(s.th_symbol),
            escape_html(s.th_snippet)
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
                r#"<details id="structural-findings" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">{} ({struct_total})</summary>"#,
                escape_html(s.structural_findings)
            );
            let _ = writeln!(
                out,
                r#"<div class="table-wrap" style="margin-top:8px;"><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
                escape_html(s.th_kind),
                escape_html(s.th_repo),
                escape_html(s.th_file_line),
                escape_html(s.th_entity_symbol),
                escape_html(s.th_snippet)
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
                    escape_html(&lang.finding_kind_label(&f.kind)),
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
                    escape_html(&lang.finding_kind_label(&f.kind)),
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
                r#"<details id="call-graph" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">{} ({})</summary>"#,
                escape_html(s.call_graph_callers),
                blast.call_graph.len()
            );
            let _ = writeln!(
                out,
                r#"<div class="table-wrap" style="margin-top:8px;"><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
                escape_html(s.th_hop),
                escape_html(s.th_caller),
                escape_html(s.th_callee),
                escape_html(s.th_repo),
                escape_html(s.th_file_line)
            );
            for e in blast.call_graph.iter().take(120) {
                let hop_cls = if e.hop == 1 { "badge-info" } else { "badge-soft" };
                let _ = writeln!(
                    out,
                    r#"<tr data-impact-row><td><span class="badge {hop_cls}">{} {}</span></td><td class="mono" style="font-size:0.8rem;">{}</td><td class="mono" style="font-size:0.8rem;">{}</td><td><span class="badge badge-soft">{}</span></td><td class="mono" style="font-size:0.8rem;">{}:{}</td></tr>"#,
                    escape_html(s.th_hop),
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
            r#"<details id="live-db-objects" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">{} ({})</summary>"#,
            escape_html(s.live_db_objects),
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
                format!(" → <code>{}</code>", escape_html(&obj.parent_table))
            };
            let _ = writeln!(
                out,
                r#"<div class="evidence-item"><div style="display:flex;justify-content:space-between;gap:8px;align-items:center;flex-wrap:wrap;"><span><span class="badge {kind_cls}">{}</span> <strong>{}.{}</strong>{parent}</span><span class="badge badge-soft">{} ({})</span></div>"#,
                escape_html(&lang.finding_kind_label(&obj.kind)),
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
    render_blast_graph(&mut out, ctx);
    if let Some(dr) = dry_run {
        render_db_dry_run(&mut out, dr);
    }
    let _ = writeln!(out, "</section>");

    // Chapter 5: Edge Cases
    let _ = writeln!(
        out,
        r#"<section id="edge-cases" class="chapter card" data-chapter="edge-cases" data-chapter-title="5. {}"><h2><span><span class="section-num">5</span>{}</span></h2>"#,
        escape_html(s.ch_edge_cases),
        escape_html(s.ch_edge_cases_full)
    );
    let _ = writeln!(
        out,
        r#"<div class="filter-bar">
  <button type="button" class="pill-btn active" data-edge-filter="all">{}</button>
  <button type="button" class="pill-btn" data-edge-filter="needs_human_check">{}</button>
  <button type="button" class="pill-btn" data-edge-filter="mitigated">{}</button>
  <button type="button" class="pill-btn" data-edge-filter="verified">{}</button>
  <button type="button" class="pill-btn" data-edge-filter="out_of_scope">{}</button>
</div><div class="edge-grid">"#,
        escape_html(s.filter_all),
        escape_html(s.filter_needs_check),
        escape_html(s.filter_mitigated),
        escape_html(s.filter_verified),
        escape_html(s.filter_out_of_scope)
    );
    for (i, ec) in ctx.dossier.edge_cases.iter().enumerate() {
        let (cls, lbl) = edge_status_badge(&ec.status, lang);
        let _ = writeln!(
            out,
            r#"<article id="edge-{i}" class="edge-card" data-edge-card data-edge-status="{}">
  <div class="edge-card-head">
    <div class="edge-card-title-group">
      <span class="badge badge-primary edge-id-badge">{}</span>
      <h3 class="edge-card-title">{}</h3>
    </div>
    <div class="edge-card-badges">
      <span class="badge badge-soft">{}</span>
      <span class="badge {}">{}</span>
      <span class="badge {cls}">{}</span>
    </div>
  </div>
  <div class="edge-details-grid">
    <div class="edge-field">
      <div class="field-label">{}</div>
      <div class="prose-body">{}</div>
    </div>
    <div class="edge-field">
      <div class="field-label">{}</div>
      <div class="prose-body">{}</div>
    </div>"#,
            escape_html(&ec.status),
            escape_html(&ec.id),
            escape_html(&ec.title),
            escape_html(&lang.category_label(&ec.category)),
            risk_badge_class(&ec.severity),
            escape_html(&lang.risk_label(&ec.severity)),
            escape_html(&lbl),
            escape_html(s.scenario),
            render_rich_prose(&ec.scenario),
            escape_html(s.mitigation),
            render_rich_prose(&ec.mitigation)
        );
        if !ec.context.trim().is_empty() {
            let _ = writeln!(
                out,
                r#"<div class="edge-field">
      <div class="field-label">{}</div>
      <div class="prose-body">{}</div>
    </div>"#,
                escape_html(s.edge_context),
                render_rich_prose(&ec.context)
            );
        }
        if !ec.expected_behavior.trim().is_empty() {
            let _ = writeln!(
                out,
                r#"<div class="edge-field">
      <div class="field-label">{}</div>
      <div class="prose-body">{}</div>
    </div>"#,
                escape_html(s.edge_expected),
                render_rich_prose(&ec.expected_behavior)
            );
        }
        if !ec.example.trim().is_empty() {
            if ec.example.contains('\n') {
                let _ = writeln!(
                    out,
                    r#"<div class="edge-field edge-field-full">
      <div class="field-label">{}</div>
      <pre class="code-block" style="margin:0;">{}</pre>
    </div>"#,
                    escape_html(s.edge_example),
                    escape_html(&ec.example)
                );
            } else {
                let _ = writeln!(
                    out,
                    r#"<div class="edge-field edge-field-full">
      <div class="field-label">{}</div>
      <div class="inline-code-box"><code>{}</code></div>
    </div>"#,
                    escape_html(s.edge_example),
                    escape_html(&ec.example)
                );
            }
        }
        if !ec.references.is_empty() {
            let _ = write!(
                out,
                r#"<div class="edge-field edge-field-full">
      <div class="field-label">{}</div>
      <div class="ref-chip-list">"#,
                escape_html(s.edge_refs)
            );
            for r in &ec.references {
                let _ = write!(out, r#"<code class="ref-chip">{}</code>"#, escape_html(r));
            }
            let _ = writeln!(out, "</div></div>");
        }
        let _ = writeln!(out, "</div>");
        if !ec.resolution_note.trim().is_empty() {
            let _ = writeln!(
                out,
                r#"<div class="edge-resolution"><strong>{}</strong> {}</div>"#,
                escape_html(s.resolution),
                render_inline_prose(&ec.resolution_note)
            );
        }
        let _ = writeln!(out, "</article>");
    }
    let empty_style = if ctx.dossier.edge_cases.is_empty() {
        ""
    } else {
        " style=\"display:none;\""
    };
    let _ = writeln!(
        out,
        r#"<div id="edge-empty-state" class="edge-empty-state"{empty_style}>{}</div>"#,
        escape_html("No edge cases match this filter.")
    );
    let _ = writeln!(out, "</div></section>");

    // Chapter 6: Code Diffs
    let _ = writeln!(
        out,
        r#"<section id="diffs" class="chapter card" data-chapter="diffs" data-chapter-title="6. {}"><h2><span><span class="section-num">6</span>{}</span><span class="badge badge-soft">+{} / -{}</span></h2>"#,
        escape_html(s.ch_diffs),
        escape_html(s.ch_diffs),
        ctx.diffs.total_additions,
        ctx.diffs.total_deletions
    );
    let _ = writeln!(out, r#"<div class="fix-plan-stack">"#);
    if !ctx.dossier.proposed_fix.strategy.trim().is_empty() {
        let _ = writeln!(
            out,
            r#"<div class="prose-block"><div class="prose-label">{}</div><div class="prose-body">{}</div></div>"#,
            escape_html(s.strategy),
            render_rich_prose(&ctx.dossier.proposed_fix.strategy)
        );
    }
    if !ctx.dossier.proposed_fix.rollback_plan.trim().is_empty() {
        let _ = writeln!(
            out,
            r#"<div class="prose-block"><div class="prose-label">{}</div><div class="prose-body">{}</div></div>"#,
            escape_html(s.rollback_plan),
            render_rich_prose(&ctx.dossier.proposed_fix.rollback_plan)
        );
    }
    if !ctx.dossier.proposed_fix.files_to_modify.is_empty() {
        let _ = write!(
            out,
            r#"<div class="prose-block"><div class="prose-label">{}</div><div class="ref-chip-list">"#,
            escape_html(s.planned_files)
        );
        for f in &ctx.dossier.proposed_fix.files_to_modify {
            let _ = write!(out, r#"<code class="ref-chip">{}</code>"#, escape_html(f));
        }
        let _ = writeln!(out, "</div></div>");
    }
    let _ = writeln!(out, "</div>");

    if !ctx.diffs.files.is_empty() {
        let _ = writeln!(
            out,
            r#"<div class="filter-bar"><input id="diff-filter" class="filter-input" type="search" placeholder="{}"><button id="diff-mode-toggle" class="btn" type="button" data-label-split="{}" data-label-unified="{}">{}</button><button id="diff-expand-all" class="btn" type="button">{}</button><button id="diff-collapse-all" class="btn" type="button">{}</button></div>"#,
            escape_html(s.filter_diff_files),
            escape_html(s.split_view),
            escape_html(s.unified_view),
            escape_html(s.split_view),
            escape_html(s.expand_all),
            escape_html(s.collapse_all)
        );
        for (i, fd) in ctx.diffs.files.iter().enumerate() {
            render_file_diff(&mut out, i, fd);
        }
    } else if !ctx.dossier.proposed_fix.proposed_patch.trim().is_empty() {
        let _ = writeln!(
            out,
            r#"<p class="muted" style="font-size:0.85rem;">{}</p><pre class="code-block">{}</pre>"#,
            escape_html(s.proposed_patch_preview),
            escape_html(&ctx.dossier.proposed_fix.proposed_patch)
        );
    } else {
        let _ = writeln!(
            out,
            r#"<p class="muted">{}</p>"#,
            escape_html(s.no_diffs_yet)
        );
    }
    let _ = writeln!(out, "</section>");

    // Chapter 7: Verification Evidence
    let _ = writeln!(
        out,
        r#"<section id="verification" class="chapter card" data-chapter="verification" data-chapter-title="7. {}"><h2><span><span class="section-num">7</span>{}</span></h2>"#,
        escape_html(s.ch_verification),
        escape_html(s.ch_verification)
    );
    if ctx.dossier.verification.commands_run.is_empty()
        && ctx.dossier.verification.behavioral_checks.is_empty()
    {
        let _ = writeln!(
            out,
            r#"<p class="muted">{}</p>"#,
            escape_html(s.no_verification_yet)
        );
    }
    for cmd in &ctx.dossier.verification.commands_run {
        let badge = if cmd.exit_code == 0 {
            format!(r#"<span class="badge badge-ok">{}</span>"#, escape_html(s.exit_ok))
        } else {
            format!(r#"<span class="badge badge-bad">{}</span>"#, escape_html(s.failed_label))
        };
        let dur_badge = if cmd.duration_ms > 0 {
            format!(r#"<span class="badge badge-soft">{}ms</span>"#, cmd.duration_ms)
        } else {
            String::new()
        };
        let sha_badge = if !cmd.verified_diff_sha.is_empty()
            && cmd.verified_diff_sha == ctx.diffs.diff_sha256
        {
            format!(r#"<span class="badge badge-info">{}</span>"#, escape_html(s.diff_verified))
        } else {
            String::new()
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
            r#"<div id="snapshots" style="margin-top:16px;"><h3 style="margin:0 0 8px;font-size:0.96rem;">{}</h3>"#,
            escape_html(s.snapshots_heading)
        );
        for snap in ctx.snapshots {
            let status_badge = if snap.changed {
                format!(r#"<span class="badge badge-warn">{}</span>"#, escape_html(s.changed_label))
            } else {
                format!(r#"<span class="badge badge-ok">{}</span>"#, escape_html(s.unchanged_label))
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
            r#"<div class="table-wrap" style="margin-top:12px;"><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
            escape_html(s.th_behavioral_check),
            escape_html(s.th_before),
            escape_html(s.th_after),
            escape_html(s.th_result)
        );
        for bc in &ctx.dossier.verification.behavioral_checks {
            let res = if bc.passed {
                format!(r#"<span class="badge badge-ok">{}</span>"#, escape_html(s.pass_label))
            } else {
                format!(r#"<span class="badge badge-bad">{}</span>"#, escape_html(s.fail_label))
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
        r#"<section id="audit" class="chapter card" data-chapter="audit" data-chapter-title="8. {}"><h2><span><span class="section-num">8</span>{}</span>"#,
        escape_html(s.ch_audit),
        escape_html(s.ch_audit_full)
    );
    match ctx.audit {
        Some(a) => {
            let v_cls = match a.verdict.to_ascii_uppercase().as_str() {
                "PASS" => "badge-ok",
                "CONCERNS" => "badge-warn",
                _ => "badge-bad",
            };
            let fresh_badge = if a.audited_diff_sha == ctx.diffs.diff_sha256 {
                format!(r#"<span class="badge badge-info">{}</span>"#, escape_html(s.diff_matched))
            } else {
                format!(r#"<span class="badge badge-bad">{}</span>"#, escape_html(s.stale_label))
            };
            let _ = writeln!(
                out,
                r#"<span style="display:flex;gap:6px;flex-wrap:wrap;"><span class="badge badge-soft">{}</span>{fresh_badge}<span class="badge {v_cls}">{}</span></span></h2>"#,
                escape_html(&lang.audit_mode_label(&a.mode)),
                escape_html(&lang.verdict_label(&a.verdict))
            );
            let _ = writeln!(
                out,
                "<p><strong>{}</strong> {} · <span class=\"muted mono\">{}</span></p><p>{}</p>",
                escape_html(s.reviewer),
                escape_html(&a.reviewer),
                escape_html(&a.audited_at),
                escape_html(&a.summary)
            );
            if !a.bias_guards.is_empty() {
                let _ = writeln!(out, "<h3>{}</h3><ul>", escape_html(s.anti_bias_guards));
                for g in &a.bias_guards {
                    let _ = writeln!(out, "<li>{}</li>", escape_html(g));
                }
                let _ = writeln!(out, "</ul>");
            }
            if !a.findings.is_empty() {
                let _ = writeln!(
                    out,
                    r#"<div class="table-wrap" style="margin-top:12px;"><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
                    escape_html(s.th_severity),
                    escape_html(s.th_category),
                    escape_html(s.th_location),
                    escape_html(s.th_finding),
                    escape_html(s.th_recommendation)
                );
                for f in &a.findings {
                    let _ = writeln!(
                        out,
                        r#"<tr><td><span class="badge {}">{}</span></td><td>{}</td><td class="mono" style="font-size:0.8rem;">{}</td><td>{}</td><td>{}</td></tr>"#,
                        risk_badge_class(&f.severity),
                        escape_html(&lang.risk_label(&f.severity)),
                        escape_html(&lang.category_label(&f.category)),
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
                    "<p style=\"margin-top:12px;\"><strong>{}</strong> {}</p>",
                    escape_html(s.missed_external_repos),
                    escape_html(&a.missed_external_repos.join(", "))
                );
            }
            if !a.missed_edge_cases.is_empty() {
                let _ = writeln!(
                    out,
                    "<p><strong>{}</strong> {}</p>",
                    escape_html(s.missed_edge_cases),
                    escape_html(&a.missed_edge_cases.join("; "))
                );
            }
        }
        None => {
            let _ = writeln!(out, r#"<span class="badge badge-soft">{}</span></h2>"#, escape_html(s.not_audited_badge));
            let _ = writeln!(
                out,
                r#"<p class="muted">{}</p>"#,
                escape_html(s.no_audit_yet_body)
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
        r#"<section id="signoff" class="chapter card" data-chapter="signoff" data-chapter-title="9. {}"><h2><span><span class="section-num">9</span>{}</span></h2>"#,
        escape_html(s.ch_signoff),
        escape_html(s.ch_signoff)
    );
    let _ = writeln!(
        out,
        r#"<div id="review-checklist" class="checklist" data-run-key="{}-{short_sha}">
  <label><input type="checkbox"> <span>{}</span></label>
  <label><input type="checkbox"> <span>{}</span></label>
  <label><input type="checkbox"> <span>{}</span></label>
  <label><input type="checkbox"> <span>{}</span></label>
  <label><input type="checkbox"> <span>{}</span></label>"#,
        escape_html(&ctx.scope.task_id),
        escape_html(s.check_1),
        escape_html(s.check_2),
        escape_html(s.check_3),
        escape_html(s.check_4),
        escape_html(s.check_5),
    );
    for g in ctx.guidelines {
        if let Some(ref item) = g.check_item {
            let _ = writeln!(
                out,
                r#"  <label><input type="checkbox"> <span><span class="badge badge-soft">{}</span> {}</span></label>"#,
                escape_html(s.guideline_signoff_tag),
                escape_html(item)
            );
        }
    }
    let _ = writeln!(
        out,
        r#"</div>
<div style="margin-bottom:10px;"><input id="approve-note" class="filter-input" type="text" placeholder="{}" style="width:100%;"></div>
<div class="approve-bar">
  <code id="approve-cmd-text" class="approve-cmd" data-base-cmd="{}">{}</code>
  <button id="copy-approve" class="btn btn-primary" type="button" data-label-copy-cmd="{}" data-label-copied="{}">{}</button>
</div>
</section>"#,
        escape_html(s.approve_note_placeholder),
        escape_html(&approve_cmd),
        escape_html(&approve_cmd),
        escape_html(s.copy_command),
        escape_html(s.copied_btn),
        escape_html(s.copy_command)
    );

    // mdBook-style chapter pager
    let _ = writeln!(
        out,
        r#"<nav id="chapter-pager" class="chapter-pager" aria-label="Chapter pagination">
  <button id="prev-chapter" class="pager-btn" type="button" disabled><span class="pager-dir">{}</span><span class="pager-title" id="prev-chapter-title"></span></button>
  <button id="next-chapter" class="pager-btn pager-next" type="button"><span class="pager-dir">{}</span><span class="pager-title" id="next-chapter-title">2. {}</span></button>
</nav>"#,
        escape_html(s.prev_btn),
        escape_html(s.next_btn),
        escape_html(s.ch_workflow)
    );

    let _ = writeln!(out, "</main>");
    let _ = writeln!(
        out,
        r#"<footer class="footer">{} <strong>jujilin</strong> · {} {} (primary <code>{}</code>, accent <code>{}</code>) · {}</footer>"#,
        escape_html(s.footer_generated_by),
        escape_html(s.footer_branding),
        escape_html(&b.source),
        escape_html(&b.primary),
        escape_html(&b.accent),
        escape_html(s.footer_offline)
    );
    let _ = writeln!(out, "</div></div>");
    let _ = writeln!(out, "<script>{REPORT_JS}</script>");
    let _ = writeln!(out, "</body></html>");
    out
}

fn render_blast_graph(out: &mut String, ctx: &RenderContext<'_>) {
    let mut code_nodes: Vec<(String, String)> = Vec::new();
    let mut db_nodes: Vec<(String, String)> = Vec::new();
    let mut ext_nodes: Vec<(String, String)> = Vec::new();

    if let Some(blast) = ctx.blast {
        for m in blast.matches.iter().take(8) {
            let lbl = format!("{} ({})", m.symbol, m.path.rsplit('/').next().unwrap_or(&m.path));
            let meta = format!("{}:{} — {}", m.repo, m.path, m.line);
            if !code_nodes.iter().any(|(l, _)| l == &lbl) {
                code_nodes.push((lbl, meta));
            }
        }
        for f in blast.sql_findings.iter().take(8) {
            let lbl = format!("{}: {}", f.kind, f.entity);
            let meta = format!("{}:{} — {}", f.repo, f.path, f.line);
            if !db_nodes.iter().any(|(l, _)| l == &lbl) {
                db_nodes.push((lbl, meta));
            }
        }
    }
    if let Some(db) = ctx.live_db {
        for obj in db.objects.iter().take(8) {
            let lbl = format!("{}: {}", obj.kind, obj.name);
            let meta = format!("{} ({})", obj.database, obj.engine);
            if !db_nodes.iter().any(|(l, _)| l == &lbl) && db_nodes.len() < 10 {
                db_nodes.push((lbl, meta));
            }
        }
    }
    for imp in ctx.dossier.external_impacts.iter().take(8) {
        ext_nodes.push((
            imp.project.clone(),
            format!("{} | risk: {}", imp.coupling, imp.risk),
        ));
    }
    for sym in ctx.scope.symbols.iter().take(4) {
        if code_nodes.is_empty() {
            code_nodes.push((sym.clone(), "Tracked scope symbol".to_string()));
        }
    }

    if code_nodes.is_empty() && db_nodes.is_empty() && ext_nodes.is_empty() {
        return;
    }

    let cx = 450i32;
    let cy = 175i32;
    let trunc = |s: &str, max: usize| -> String {
        if s.chars().count() <= max {
            s.to_string()
        } else {
            format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
        }
    };

    let _ = writeln!(
        out,
        r#"<details id="blast-graph" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">Interactive Blast-Radius Graph</summary>"#
    );
    let _ = writeln!(out, r#"<div class="blast-graph-wrap">"#);
    let _ = writeln!(
        out,
        r#"<div class="blast-graph-toolbar"><span class="muted" style="font-size:0.8rem;">Click a node to inspect &amp; highlight edges</span><div style="display:flex;gap:6px;"><button type="button" class="btn" id="graph-zoom-in">+</button><button type="button" class="btn" id="graph-zoom-out">−</button><button type="button" class="btn" id="graph-zoom-reset">Reset</button></div></div>"#
    );
    let _ = writeln!(
        out,
        r#"<svg class="blast-graph-svg" viewBox="0 0 900 420" role="img" aria-label="Blast-radius dependency graph"><g id="blast-graph-viewport">"#
    );

    let mut edges_svg = String::new();
    let mut nodes_svg = String::new();

    let place_column = |items: &[(String, String)], x: i32, kind: &str, prefix: &str, edges: &mut String, nodes: &mut String| {
        let count = items.len().max(1) as i32;
        let span = 270i32;
        let top = 40i32;
        for (i, (label, meta)) in items.iter().enumerate() {
            let y = if count == 1 {
                cy
            } else {
                top + (span * i as i32) / (count - 1)
            };
            let id = format!("{prefix}-{i}");
            let _ = writeln!(
                edges,
                r#"<line class="graph-edge" data-edge-from="center" data-edge-to="{id}" x1="{cx}" y1="{cy}" x2="{x}" y2="{y}" />"#
            );
            let _ = writeln!(
                nodes,
                r#"<g class="graph-node graph-node-{kind}" tabindex="0" role="button" data-node-id="{id}" data-node-label="{}" data-node-meta="{}"><rect x="{}" y="{}" width="190" height="32" rx="8" /><text x="{x}" y="{}" text-anchor="middle" dominant-baseline="central">{}</text></g>"#,
                escape_html(label),
                escape_html(meta),
                x - 95,
                y - 16,
                y,
                escape_html(&trunc(label, 24))
            );
        }
    };

    place_column(&code_nodes, 130, "code", "code", &mut edges_svg, &mut nodes_svg);
    place_column(&db_nodes, 770, "db", "db", &mut edges_svg, &mut nodes_svg);

    if !ext_nodes.is_empty() {
        let count = ext_nodes.len().max(1) as i32;
        for (i, (label, meta)) in ext_nodes.iter().enumerate() {
            let x = if count == 1 {
                cx
            } else {
                180 + (540 * i as i32) / (count - 1)
            };
            let y = 365i32;
            let id = format!("ext-{i}");
            let _ = writeln!(
                edges_svg,
                r#"<line class="graph-edge" data-edge-from="center" data-edge-to="{id}" x1="{cx}" y1="{cy}" x2="{x}" y2="{y}" />"#
            );
            let _ = writeln!(
                nodes_svg,
                r#"<g class="graph-node graph-node-external" tabindex="0" role="button" data-node-id="{id}" data-node-label="{}" data-node-meta="{}"><rect x="{}" y="{}" width="150" height="32" rx="8" /><text x="{x}" y="{}" text-anchor="middle" dominant-baseline="central">{}</text></g>"#,
                escape_html(label),
                escape_html(meta),
                x - 75,
                y - 16,
                y,
                escape_html(&trunc(label, 19))
            );
        }
    }

    let _ = writeln!(
        nodes_svg,
        r#"<g class="graph-node graph-node-center" tabindex="0" role="button" data-node-id="center" data-node-label="{}" data-node-meta="{}"><rect x="{}" y="{}" width="170" height="44" rx="12" /><text x="{cx}" y="{cy}" text-anchor="middle" dominant-baseline="central">{}</text></g>"#,
        escape_html(&ctx.scope.task_id),
        escape_html(&ctx.scope.title),
        cx - 85,
        cy - 22,
        escape_html(&trunc(&ctx.scope.task_id, 20))
    );

    out.push_str(&edges_svg);
    out.push_str(&nodes_svg);
    let _ = writeln!(out, "</g></svg>");
    let _ = writeln!(
        out,
        r#"<div id="blast-graph-inspector" class="graph-inspector muted">Select any node to view details.</div></div></details>"#
    );
}

fn render_db_dry_run(out: &mut String, dr: &crate::db::DbDryRunReport) {
    let rb_badge = if dr.rolled_back {
        r#"<span class="badge badge-ok">ROLLED BACK</span>"#
    } else {
        r#"<span class="badge badge-bad">NOT ROLLED BACK</span>"#
    };
    let _ = writeln!(
        out,
        r#"<details id="db-dry-run" open style="margin-top:14px;"><summary style="cursor:pointer;font-weight:700;font-size:0.9rem;">Database Shadow Dry-Run ({}) {rb_badge}</summary>"#,
        escape_html(&dr.database)
    );
    let _ = writeln!(
        out,
        r#"<div class="evidence-item" style="margin-top:8px;"><div class="muted" style="font-size:0.8rem;">Engine: <code>{}</code> | Watched tables: <code>{}</code></div><pre class="code-block">{}</pre>"#,
        escape_html(&dr.engine),
        escape_html(&dr.watched_tables.join(", ")),
        escape_html(&dr.sql)
    );
    for w in &dr.warnings {
        let _ = writeln!(
            out,
            r#"<div class="badge badge-warn" style="margin-top:4px;">{}</div>"#,
            escape_html(w)
        );
    }
    for td in &dr.table_diffs {
        let _ = writeln!(
            out,
            r#"<div style="margin-top:10px;"><strong>Table <code>{}</code></strong> — rows: {} → {} (<span class="badge badge-ok">+{}</span> <span class="badge badge-info">~{}</span> <span class="badge badge-bad">-{}</span>)</div>"#,
            escape_html(&td.table),
            td.before_count,
            td.after_count,
            td.inserted.len(),
            td.modified.len(),
            td.deleted.len()
        );
        for m in &td.modified {
            let _ = writeln!(
                out,
                r#"<div class="evidence-item" style="margin-top:4px;font-size:0.82rem;"><strong>Modified row #{}</strong> — changed: <code>{}</code><br><span class="muted">before:</span> <code>{}</code><br><span class="muted">after:</span> <code>{}</code></div>"#,
                m.row_index,
                escape_html(&m.changed_columns.join(", ")),
                escape_html(&m.before.to_string()),
                escape_html(&m.after.to_string())
            );
        }
        for row in &td.inserted {
            let _ = writeln!(
                out,
                r#"<div class="evidence-item" style="margin-top:4px;font-size:0.82rem;"><span class="badge badge-ok">inserted</span> <code>{}</code></div>"#,
                escape_html(&row.to_string())
            );
        }
        for row in &td.deleted {
            let _ = writeln!(
                out,
                r#"<div class="evidence-item" style="margin-top:4px;font-size:0.82rem;"><span class="badge badge-bad">deleted</span> <code>{}</code></div>"#,
                escape_html(&row.to_string())
            );
        }
    }
    let _ = writeln!(out, "</div></details>");
}

fn render_file_diff(out: &mut String, idx: usize, fd: &FileDiff) {
    let _ = writeln!(
        out,
        r#"<div id="diff-file-{idx}" class="diff-file" data-diff-file data-diff-path="{}">"#,
        escape_html(&fd.path.to_lowercase())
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
    lang: Lang,
) -> String {
    let s = lang.strings();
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
                    &format!("{} · {}", lang.checked_label(i.checked), lang.risk_label(&i.risk)),
                    24,
                ),
                color,
            )
        })
        .collect();
    if db_objects_count > 0 {
        right_nodes.push((
            s.live_database.to_string(),
            format!("{db_objects_count} {}", s.objects_matched),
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
        r#"<text x="{}" y="{}" font-size="10" font-weight="700" fill="var(--accent-text)">{}</text>"#,
        left_x + 12,
        left_y + 21,
        escape_html(lang.strings().primary_project_caps)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_prose_renders_paragraphs_bullets_inline_numbered_steps_and_code() {
        let inline = render_rich_prose("Plan: 1. Validate `order_id` first 2. Update row inside transaction 3. Emit <script>alert(1)</script>");
        assert!(inline.contains("<p>Plan:</p>"));
        assert!(inline.contains(r#"<ol class="prose-list">"#));
        assert!(inline.contains(r#"<code class="inline-code">order_id</code>"#));
        assert!(inline.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!inline.contains("<script>"));

        let multi = render_rich_prose("Intro paragraph.\n\n- First item\n- Second item\n\nClosing note.");
        assert!(multi.contains("<p>Intro paragraph.</p>"));
        assert!(multi.contains(r#"<ul class="prose-list"><li>First item</li><li>Second item</li></ul>"#));
        assert!(multi.contains("<p>Closing note.</p>"));
    }
}
