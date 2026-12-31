use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::branding::ResolvedBranding;
use crate::i18n::{Lang, ThemeMode};
use crate::renderer::escape_html;
use crate::state::{self, Approval, Dossier, RenderMeta, Scope, compute_run_hash};

/// Compile a self-contained offline multi-run archive portal (`.jujilin/index.html`) using default English + auto theme.
pub fn render_portal_html(
    root: &Path,
    branding: &ResolvedBranding,
    project_name: &str,
) -> Result<String> {
    render_portal_html_with_options(root, branding, project_name, Lang::En, ThemeMode::Auto)
}

/// Compile a localized, theme-aware offline multi-run archive portal (`.jujilin/index.html`).
pub fn render_portal_html_with_options(
    root: &Path,
    branding: &ResolvedBranding,
    project_name: &str,
    lang: Lang,
    theme: ThemeMode,
) -> Result<String> {
    let s = lang.strings();
    let ids = state::list_runs(root)?;
    let brand_display = branding
        .company_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(project_name);

    struct Row {
        task_id: String,
        title: String,
        stage: String,
        risk: String,
        approval: String,
        ext_count: usize,
        pre_href: Option<String>,
        final_href: Option<String>,
        created_at: String,
    }

    let mut rows = Vec::new();
    let mut approved_n = 0usize;
    let mut high_crit_n = 0usize;
    let mut pending_n = 0usize;

    for id in ids {
        let rdir = state::run_dir(root, &id);
        let Some(scope) = state::read_optional_json::<Scope>(&rdir.join("scope.json"))? else {
            continue;
        };
        let dossier = state::read_optional_json::<Dossier>(&rdir.join("dossier.json"))?.unwrap_or_default();
        let approval = state::read_optional_json::<Approval>(&rdir.join("approval.json"))?;
        let meta = state::read_optional_json::<RenderMeta>(&rdir.join("render-meta.json"))?;
        let hash = compute_run_hash(&scope, &dossier).unwrap_or_default();

        let app_label = match approval {
            Some(a) if a.dossier_sha256 == hash => {
                approved_n += 1;
                "APPROVED"
            }
            Some(_) => {
                pending_n += 1;
                "STALE"
            }
            None => {
                pending_n += 1;
                "PENDING"
            }
        };

        if matches!(
            dossier.risk_level.to_ascii_uppercase().as_str(),
            "HIGH" | "CRITICAL"
        ) {
            high_crit_n += 1;
        }

        let pre_href = meta
            .as_ref()
            .and_then(|m| m.pre_edit_html.as_ref())
            .filter(|p| Path::new(p).exists())
            .map(|_| format!("runs/{id}/01-pre-edit-review.html"));
        let final_href = meta
            .as_ref()
            .and_then(|m| m.final_html.as_ref())
            .filter(|p| Path::new(p).exists())
            .map(|_| format!("runs/{id}/02-final-verification.html"));

        rows.push(Row {
            task_id: scope.task_id,
            title: scope.title,
            stage: dossier.stage,
            risk: dossier.risk_level,
            approval: app_label.to_string(),
            ext_count: scope.external_projects.len(),
            pre_href,
            final_href,
            created_at: scope.created_at,
        });
    }

    rows.reverse();

    let mut out = String::with_capacity(16 * 1024);
    let _ = writeln!(out, "<!DOCTYPE html>");
    let _ = writeln!(
        out,
        r#"<html lang="{}" data-theme="{}" data-default-theme="{}"><head>"#,
        lang.html_lang(),
        theme.initial_html_theme(),
        theme.as_attr()
    );
    let _ = writeln!(out, r#"<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">"#);
    let _ = writeln!(out, "<title>{} — {}</title>", escape_html(s.portal_title), escape_html(brand_display));
    out.push_str(
        r#"<script>(function(){try{var r=document.documentElement,s=localStorage.getItem('jujilin-theme'),d=r.getAttribute('data-default-theme')||'auto';if(s==='dark'||s==='light'){r.setAttribute('data-theme',s);}else if(d==='dark'||d==='light'){r.setAttribute('data-theme',d);}else if(window.matchMedia&&window.matchMedia('(prefers-color-scheme: dark)').matches){r.setAttribute('data-theme','dark');}}catch(_){}})();</script>"#,
    );
    if let Some(fav) = &branding.favicon_data_uri {
        let _ = writeln!(out, r#"<link rel="icon" href="{fav}">"#);
    }
    let _ = writeln!(
        out,
        "<style>
:root {{
  color-scheme: light;
  --primary: {}; --accent: {}; --accent-text: {}; --on-primary: {};
  --bg: {}; --surface: {}; --text: {}; --muted: #475569; --border: #e2e8f0;
  --soft: {};
}}
:root[data-theme=\"dark\"] {{
  color-scheme: dark;
  --bg: {}; --surface: {}; --text: {}; --muted: #94a3b8; --border: #263348;
  --accent-text: {}; --soft: {};
}}",
        branding.primary,
        branding.accent,
        branding.primary_text_light,
        branding.on_primary,
        branding.bg_light,
        branding.surface_light,
        branding.text_light,
        branding.primary_soft_light,
        branding.bg_dark,
        branding.surface_dark,
        branding.text_dark,
        branding.primary_text_dark,
        branding.primary_soft_dark
    );
    out.push_str(
        r#"
* { box-sizing: border-box; }
body { margin: 0; font-family: system-ui, -apple-system, sans-serif; background: var(--bg); color: var(--text); }
.topbar { border-top: 4px solid var(--primary); border-bottom: 1px solid var(--border); background: var(--surface); padding: 14px 24px; display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; }
.brand { display: flex; align-items: center; gap: 12px; }
.logo { max-height: 34px; border-radius: 6px; }
.wrap { max-width: 1120px; margin: 0 auto; padding: 24px 20px 64px; }
.kpis { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px; margin-bottom: 20px; }
.kpi { background: var(--surface); border: 1px solid var(--border); border-radius: 12px; padding: 14px 16px; }
.kpi-lbl { font-size: 0.72rem; text-transform: uppercase; letter-spacing: 0.05em; color: var(--muted); font-weight: 700; }
.kpi-val { font-size: 1.5rem; font-weight: 800; margin-top: 4px; }
.controls { display: flex; gap: 8px; flex-wrap: wrap; margin-bottom: 14px; }
input { flex: 1 1 240px; border: 1px solid var(--border); background: var(--surface); color: var(--text); border-radius: 8px; padding: 8px 12px; }
.btn { border: 1px solid var(--border); background: var(--surface); color: var(--text); border-radius: 8px; padding: 6px 12px; font-weight: 600; cursor: pointer; text-decoration: none; font-size: 0.82rem; }
.btn:hover { border-color: var(--primary); }
.btn-primary { background: var(--primary); color: var(--on-primary); border-color: var(--primary); }
.card { background: var(--surface); border: 1px solid var(--border); border-radius: 14px; overflow-x: auto; }
table { width: 100%; border-collapse: collapse; font-size: 0.88rem; }
th, td { text-align: left; padding: 11px 14px; border-bottom: 1px solid var(--border); }
th { font-size: 0.74rem; text-transform: uppercase; letter-spacing: 0.05em; color: var(--muted); }
.badge { display: inline-block; padding: 2px 9px; border-radius: 999px; font-size: 0.72rem; font-weight: 700; background: var(--soft); color: var(--accent-text); }
.links { display: flex; gap: 6px; flex-wrap: wrap; }
</style></head><body>"#,
    );

    let _ = writeln!(out, r#"<header class="topbar"><div class="brand">"#);
    if let Some(logo) = &branding.logo_data_uri {
        let _ = writeln!(out, r#"<img class="logo" src="{logo}" alt="logo">"#);
    }
    let _ = writeln!(
        out,
        r#"<div><div style="font-size:0.74rem;font-weight:700;color:var(--accent-text);text-transform:uppercase;">{}</div><h1 style="margin:0;font-size:1.15rem;">{}</h1></div></div><button id="t" class="btn" type="button" data-label-dark="{}" data-label-light="{}">{}</button></header>"#,
        escape_html(brand_display),
        escape_html(s.portal_title),
        escape_html(s.dark_mode),
        escape_html(s.light_mode),
        escape_html(s.dark_mode)
    );

    let _ = writeln!(out, r#"<main class="wrap"><div class="kpis">"#);
    let _ = writeln!(out, r#"<div class="kpi"><div class="kpi-lbl">{}</div><div class="kpi-val">{}</div></div>"#, escape_html(s.portal_total_runs), rows.len());
    let _ = writeln!(out, r#"<div class="kpi"><div class="kpi-lbl">{}</div><div class="kpi-val">{approved_n}</div></div>"#, escape_html(s.portal_approved));
    let _ = writeln!(out, r#"<div class="kpi"><div class="kpi-lbl">{}</div><div class="kpi-val">{pending_n}</div></div>"#, escape_html(s.portal_pending_stale));
    let _ = writeln!(out, r#"<div class="kpi"><div class="kpi-lbl">{}</div><div class="kpi-val">{high_crit_n}</div></div>"#, escape_html(s.portal_high_critical));
    let _ = writeln!(out, "</div>");

    let _ = writeln!(
        out,
        r#"<div class="controls"><input id="q" type="search" placeholder="{}"></div>"#,
        escape_html(s.portal_search_placeholder)
    );
    let _ = writeln!(
        out,
        r#"<div class="card"><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>"#,
        escape_html(s.portal_th_task),
        escape_html(s.portal_th_stage),
        escape_html(s.portal_th_risk),
        escape_html(s.portal_th_approval),
        escape_html(s.portal_th_ext_repos),
        escape_html(s.portal_th_reports)
    );
    if rows.is_empty() {
        let _ = writeln!(
            out,
            r#"<tr><td colspan="6" style="color:var(--muted);">{} <code>jujilin init</code>.</td></tr>"#,
            escape_html(s.portal_empty)
        );
    } else {
        for r in &rows {
            let pre_btn = r
                .pre_href
                .as_ref()
                .map(|h| format!(r#"<a class="btn" href="{h}">{}</a>"#, escape_html(s.portal_pre_edit_btn)))
                .unwrap_or_default();
            let fin_btn = r
                .final_href
                .as_ref()
                .map(|h| format!(r#"<a class="btn btn-primary" href="{h}">{}</a>"#, escape_html(s.portal_final_btn)))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                r#"<tr data-row><td><strong>{}</strong> — {}<br><span style="font-size:0.75rem;color:var(--muted);">{}</span></td><td><span class="badge">{}</span></td><td><span class="badge">{}</span></td><td><span class="badge">{}</span></td><td>{}</td><td><div class="links">{pre_btn}{fin_btn}</div></td></tr>"#,
                escape_html(&r.task_id),
                escape_html(&r.title),
                escape_html(&r.created_at),
                escape_html(&lang.stage_label(&r.stage)),
                escape_html(&lang.risk_label(&r.risk)),
                escape_html(lang.approval_status_label(&r.approval)),
                r.ext_count
            );
        }
    }
    let _ = writeln!(out, "</tbody></table></div></main>");
    out.push_str(
        r#"<script>
const t=document.getElementById('t'),r=document.documentElement;
const dl=t.dataset.labelDark||'Dark Mode',ll=t.dataset.labelLight||'Light Mode';
const sync=()=>{t.textContent=r.dataset.theme==='dark'?ll:dl;};
sync();
t.onclick=()=>{const n=r.dataset.theme==='dark'?'light':'dark';r.dataset.theme=n;try{localStorage.setItem('jujilin-theme',n);}catch(_){}sync();};
document.getElementById('q').oninput=(e)=>{const q=e.target.value.toLowerCase();document.querySelectorAll('[data-row]').forEach(tr=>{tr.style.display=!q||tr.textContent.toLowerCase().includes(q)?'':'none';});};
</script></body></html>
"#,
    );

    Ok(out)
}

/// Launch a local HTML file in the user's default browser without blocking.
pub fn open_in_browser(path: &Path) -> Result<PathBuf> {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let arg = abs.to_string_lossy().to_string();

    if cfg!(target_os = "macos") {
        Command::new("open").arg(&arg).spawn().context("Failed to launch browser via `open`")?;
    } else if cfg!(target_os = "windows") {
        Command::new("cmd")
            .args(["/C", "start", "", &arg])
            .spawn()
            .context("Failed to launch browser via `start`")?;
    } else {
        Command::new("xdg-open")
            .arg(&arg)
            .spawn()
            .context("Failed to launch browser via `xdg-open`")?;
    }

    Ok(abs)
}
