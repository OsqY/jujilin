use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::audit::AuditReport;
use crate::cli::Stage;
use crate::config::JujilinConfig;
use crate::diff;
use crate::schema;
use crate::state::{self, Approval, Dossier, RenderMeta, Scope, compute_run_hash};
use crate::verify::VerificationRecord;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiReport {
    pub passed: bool,
    pub run_id: Option<String>,
    pub changed_files: Vec<String>,
    pub touched_modules: Vec<String>,
    #[serde(default)]
    pub hotspots: Vec<String>,
    pub errors: Vec<String>,
    pub dossier_sha_short: Option<String>,
    pub risk_level: Option<String>,
    pub ext_checked: usize,
    pub ext_total: usize,
    pub edge_cases: usize,
}

impl CiReport {
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let status = if self.passed { "PASSED" } else { "FAILED" };
        let _ = writeln!(out, "## jujilin Verification Check: **{status}**");
        let _ = writeln!(out);
        if let Some(id) = &self.run_id {
            let _ = writeln!(out, "- **Run:** `{id}`");
        }
        if let Some(sha) = &self.dossier_sha_short {
            let _ = writeln!(out, "- **Dossier SHA:** `{sha}`");
        }
        if let Some(risk) = &self.risk_level {
            let _ = writeln!(out, "- **Risk:** `{risk}`");
        }
        let _ = writeln!(
            out,
            "- **External Projects Checked:** {} / {}",
            self.ext_checked, self.ext_total
        );
        let _ = writeln!(out, "- **Edge Cases Recorded:** {}", self.edge_cases);
        let _ = writeln!(out, "- **Changed Files:** {}", self.changed_files.len());
        if !self.touched_modules.is_empty() {
            let _ = writeln!(
                out,
                "- **Touched Modules:** {}",
                self.touched_modules
                    .iter()
                    .map(|m| format!("`{m}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if !self.hotspots.is_empty() {
            let _ = writeln!(
                out,
                "- **Churn Hotspots:** {}",
                self.hotspots
                    .iter()
                    .map(|h| format!("`{h}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if !self.errors.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "### Blocking Issues");
            for e in &self.errors {
                let _ = writeln!(out, "- {e}");
            }
        }
        out
    }
}

/// Lightweight glob matcher supporting `**`, `*`, and `?` over forward-slash paths.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let p = pattern.replace('\\', "/");
    let t = path.replace('\\', "/");
    let p_bytes = p.as_bytes();
    let t_bytes = t.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t_bytes.len() {
        if pi + 1 < p_bytes.len() && p_bytes[pi] == b'*' && p_bytes[pi + 1] == b'*' {
            // `**` matches across path separators.
            while pi < p_bytes.len() && p_bytes[pi] == b'*' {
                pi += 1;
            }
            if pi < p_bytes.len() && p_bytes[pi] == b'/' {
                pi += 1;
            }
            if pi == p_bytes.len() {
                return true;
            }
            star_pi = Some(pi);
            star_ti = ti;
        } else if pi < p_bytes.len() && p_bytes[pi] == b'*' {
            // Single `*` matches anything except `/`.
            pi += 1;
            star_pi = Some(pi);
            star_ti = ti;
        } else if pi < p_bytes.len()
            && (p_bytes[pi] == b'?' || p_bytes[pi] == t_bytes[ti])
        {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            star_ti += 1;
            ti = star_ti;
            pi = sp;
        } else {
            return false;
        }
    }

    while pi < p_bytes.len() && (p_bytes[pi] == b'*' || (p_bytes[pi] == b'/' && pi + 1 == p_bytes.len())) {
        pi += 1;
    }
    pi == p_bytes.len()
}

fn collect_changed_files(root: &Path, base_ref: Option<&str>) -> Vec<String> {
    let args: Vec<String> = if let Some(b) = base_ref {
        vec![
            "-c".to_string(),
            "core.quotepath=false".to_string(),
            "-C".to_string(),
            root.to_string_lossy().to_string(),
            "diff".to_string(),
            "--name-only".to_string(),
            format!("{b}...HEAD"),
        ]
    } else {
        vec![
            "-c".to_string(),
            "core.quotepath=false".to_string(),
            "-C".to_string(),
            root.to_string_lossy().to_string(),
            "diff".to_string(),
            "--name-only".to_string(),
            "HEAD".to_string(),
        ]
    };

    let Ok(out) = Command::new("git").args(&args).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with(".jujilin/"))
        .map(str::to_string)
        .collect()
}

pub fn run_ci_check(
    root: &Path,
    config: &JujilinConfig,
    explicit_run: Option<&str>,
    base_ref: Option<&str>,
    require_approval: bool,
    require_audit: bool,
) -> CiReport {
    let changed_files = collect_changed_files(root, base_ref);
    let mut touched_modules = Vec::new();
    for (name, mcfg) in &config.modules {
        let hit = changed_files
            .iter()
            .any(|f| mcfg.paths.iter().any(|pat| glob_match(pat, f)));
        if hit {
            touched_modules.push(name.clone());
        }
    }

    let run_id = explicit_run
        .map(str::to_string)
        .or_else(|| state::read_active_run(root).ok().flatten());

    let mut report = CiReport {
        passed: false,
        run_id: run_id.clone(),
        changed_files,
        touched_modules,
        hotspots: Vec::new(),
        errors: Vec::new(),
        dossier_sha_short: None,
        risk_level: None,
        ext_checked: 0,
        ext_total: 0,
        edge_cases: 0,
    };

    let Some(rid) = run_id else {
        report
            .errors
            .push("No active jujilin run found (and no --run provided).".to_string());
        return report;
    };

    let rdir = state::run_dir(root, &rid);
    let scope: Scope = match state::read_json(&rdir.join("scope.json")) {
        Ok(s) => s,
        Err(e) => {
            report.errors.push(format!("Failed to read scope.json: {e}"));
            return report;
        }
    };
    let dossier: Dossier = match state::read_json(&rdir.join("dossier.json")) {
        Ok(d) => d,
        Err(e) => {
            report.errors.push(format!("Failed to read dossier.json: {e}"));
            return report;
        }
    };

    report.risk_level = Some(dossier.risk_level.clone());
    report.ext_total = scope.external_projects.len();
    report.ext_checked = dossier
        .external_impacts
        .iter()
        .filter(|e| e.checked)
        .count();
    report.edge_cases = dossier.edge_cases.len();

    let hash = compute_run_hash(&scope, &dossier).unwrap_or_default();
    if hash.len() >= 12 {
        report.dossier_sha_short = Some(hash[..12].to_string());
    }

    let val_errs = schema::validate_dossier(&scope, &dossier, Stage::Final);
    report.errors.extend(val_errs);

    let diff_bundle = diff::collect_diffs(&scope).unwrap_or_default();
    let blast_opt: Option<crate::scanner::BlastRadiusReport> =
        state::read_optional_json(&rdir.join("blast-radius.json"))
            .ok()
            .flatten();
    let risk_rep =
        crate::risk::assess_diff_risk(root, &diff_bundle, blast_opt.as_ref(), &config.budget);
    report.hotspots = risk_rep
        .hotspots
        .iter()
        .map(|h| format!("{} ({} commits)", h.path, h.commits))
        .collect();
    report.errors.extend(risk_rep.budget_violations);

    if let Some(ver) =
        state::read_optional_json::<VerificationRecord>(&rdir.join("verification.json"))
            .ok()
            .flatten()
        && !ver.all_passed
    {
        report
            .errors
            .push("verification.json indicates one or more failing commands.".to_string());
    }

    let meta = state::read_optional_json::<RenderMeta>(&rdir.join("render-meta.json"))
        .ok()
        .flatten();
    let final_ok = meta
        .as_ref()
        .and_then(|m| m.final_sha.as_deref())
        .is_some_and(|s| s == hash);
    if !final_ok {
        report
            .errors
            .push("Final HTML verification book (02-final-verification.html) is missing or stale for the current dossier hash.".to_string());
    }

    if require_approval {
        let approval = state::read_optional_json::<Approval>(&rdir.join("approval.json"))
            .ok()
            .flatten();
        let app_ok = approval
            .as_ref()
            .is_some_and(|a| a.dossier_sha256 == hash);
        if !app_ok {
            report
                .errors
                .push("Approval is missing or stale for the current dossier hash.".to_string());
        }
    }

    if require_audit {
        let diff_sha = diff::collect_diffs(&scope)
            .map(|d| d.diff_sha256)
            .unwrap_or_default();
        let audit = state::read_optional_json::<AuditReport>(&rdir.join("audit.json"))
            .ok()
            .flatten();
        match audit {
            None => report
                .errors
                .push("Independent audit (audit.json) is missing. Run `jujilin audit brief` and `jujilin audit record`.".to_string()),
            Some(a) => {
                if !a.verdict.eq_ignore_ascii_case("PASS") {
                    report.errors.push(format!(
                        "Independent audit verdict is '{}' (must be PASS).",
                        a.verdict
                    ));
                }
                if a.audited_diff_sha != diff_sha {
                    report.errors.push(
                        "Independent audit is stale (code diff changed after audit.json was recorded).".to_string(),
                    );
                }
            }
        }
    }

    report.passed = report.errors.is_empty();
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_nested_and_wildcard_paths() {
        assert!(glob_match("src/billing/**", "src/billing/invoice/calc.rs"));
        assert!(glob_match("src/**/*.sql", "src/db/triggers/orders.sql"));
        assert!(glob_match("api/*.proto", "api/orders.proto"));
        assert!(!glob_match("src/billing/**", "src/auth/login.rs"));
    }
}
