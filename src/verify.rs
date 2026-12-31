use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::diff;
use crate::state::{self, BehavioralCheck, CommandResult, Dossier, Scope};

const MAX_OUTPUT_CHARS: usize = 4096;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VerificationRecord {
    pub ran_at: String,
    pub diff_sha256: String,
    pub all_passed: bool,
    pub results: Vec<CommandResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotRecord {
    pub name: String,
    pub phase: String,
    pub repo: String,
    pub command: String,
    pub exit_code: i32,
    pub captured_at: String,
    pub is_json: bool,
    pub normalized_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotDiff {
    pub name: String,
    pub command: String,
    pub before_exit_code: i32,
    pub after_exit_code: i32,
    pub changed: bool,
    pub before_excerpt: String,
    pub after_excerpt: String,
    pub diff_lines: Vec<SnapshotDiffLine>,
    pub captured_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotDiffLine {
    /// "context" | "add" | "del"
    pub kind: String,
    pub text: String,
}

fn sanitize_snapshot_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "snapshot".to_string()
    } else {
        cleaned
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}\n... (truncated)")
    }
}

fn canonicalize_json(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, val) in map {
                sorted.insert(k, canonicalize_json(val));
            }
            serde_json::Value::Object(sorted.into_iter().collect())
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.into_iter().map(canonicalize_json).collect())
        }
        other => other,
    }
}

fn normalize_output(raw: &str) -> (bool, String) {
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        let canonical = canonicalize_json(parsed);
        if let Ok(pretty) = serde_json::to_string_pretty(&canonical) {
            return (true, pretty);
        }
    }
    (false, raw.replace("\r\n", "\n"))
}

fn resolve_repo_dir(scope: &Scope, repo_name: Option<&str>) -> Result<(String, PathBuf)> {
    match repo_name {
        None | Some("primary") => Ok(("primary".to_string(), PathBuf::from(&scope.primary_repo))),
        Some(name) => {
            let ext = scope
                .external_projects
                .iter()
                .find(|e| e.name == name)
                .with_context(|| format!("Repo '{name}' not found in scope.json"))?;
            Ok((ext.name.clone(), PathBuf::from(&ext.path)))
        }
    }
}

/// Execute a shell command inside `cwd` and return `(exit_code, combined_output, duration_ms)`.
pub fn exec_shell(cmd: &str, cwd: &Path) -> Result<(i32, String, u64)> {
    let start = Instant::now();
    let output = if cfg!(target_os = "windows") {
        Command::new("cmd")
            .args(["/C", cmd])
            .current_dir(cwd)
            .output()
    } else {
        Command::new("sh")
            .args(["-c", cmd])
            .current_dir(cwd)
            .output()
    }
    .with_context(|| format!("Failed to execute command '{cmd}' in {}", cwd.display()))?;

    let elapsed_ms = start.elapsed().as_millis() as u64;
    let code = output.status.code().unwrap_or(-1);
    let mut combined = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }
    Ok((code, combined, elapsed_ms))
}

/// Select targeted `verify_commands` from modules whose `paths` globs match `diffs`.
/// Falls back to `config.verification.commands` when no module-specific commands apply.
pub fn select_smart_commands(
    config: &crate::config::JujilinConfig,
    diffs: &diff::DiffBundle,
) -> (Vec<String>, Vec<String>) {
    let mut matched_modules = Vec::new();
    let mut cmds = Vec::new();

    for (name, mcfg) in &config.modules {
        let hit = diffs
            .files
            .iter()
            .any(|f| mcfg.paths.iter().any(|pat| crate::ci::glob_match(pat, &f.path)));
        if hit {
            matched_modules.push(name.clone());
            for c in &mcfg.verify_commands {
                if !cmds.contains(c) {
                    cmds.push(c.clone());
                }
            }
        }
    }

    if cmds.is_empty() {
        cmds = config.verification.commands.clone();
    }
    (matched_modules, cmds)
}

/// Execute verification commands, persist `verification.json`, and sync into `dossier.json`.
/// Supports optional `<repo-name>::<command>` syntax to run commands in external repos.
pub fn run_verify(
    root: &Path,
    run_id: &str,
    commands: &[String],
) -> Result<VerificationRecord> {
    if commands.is_empty() {
        bail!(
            "No verification commands configured. Pass --cmd \"<command>\" or add verification.commands in jujilin.yaml."
        );
    }

    let run_dir = state::run_dir(root, run_id);
    let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
    let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
    let diff_bundle = diff::collect_diffs(&scope)?;

    let mut results = Vec::new();
    let mut all_passed = true;

    for raw_cmd in commands {
        let (target_repo, actual_cmd) = if let Some((repo, c)) = raw_cmd.split_once("::") {
            let repo = repo.trim();
            let c = c.trim();
            if !repo.is_empty()
                && (repo == "primary" || scope.external_projects.iter().any(|e| e.name == repo))
            {
                (Some(repo), c)
            } else {
                (None, raw_cmd.as_str())
            }
        } else {
            (None, raw_cmd.as_str())
        };

        let (repo_label, cwd) = resolve_repo_dir(&scope, target_repo)?;
        let (exit_code, output, duration_ms) = exec_shell(actual_cmd, &cwd)?;
        if exit_code != 0 {
            all_passed = false;
        }
        let display_cmd = if repo_label == "primary" {
            actual_cmd.to_string()
        } else {
            format!("{repo_label}::{actual_cmd}")
        };
        results.push(CommandResult {
            command: display_cmd,
            exit_code,
            stdout_excerpt: truncate_chars(&output, MAX_OUTPUT_CHARS),
            duration_ms,
            verified_diff_sha: diff_bundle.diff_sha256.clone(),
        });
    }

    let record = VerificationRecord {
        ran_at: chrono::Utc::now().to_rfc3339(),
        diff_sha256: diff_bundle.diff_sha256,
        all_passed,
        results: results.clone(),
    };

    state::write_json(&run_dir.join("verification.json"), &record)?;

    // Sync ground-truth results into dossier.json.
    dossier.verification.commands_run = results;
    state::write_json(&run_dir.join("dossier.json"), &dossier)?;

    Ok(record)
}

fn snapshots_dir(root: &Path, run_id: &str) -> PathBuf {
    state::run_dir(root, run_id).join("snapshots")
}

/// Simple LCS-based line diff (bounded to keep worst-case memory tiny).
pub fn diff_lines_simple(before: &str, after: &str) -> Vec<SnapshotDiffLine> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();

    if a.len().saturating_mul(b.len()) > 250_000 {
        let mut out = Vec::new();
        for line in a {
            out.push(SnapshotDiffLine {
                kind: "del".to_string(),
                text: line.to_string(),
            });
        }
        for line in b {
            out.push(SnapshotDiffLine {
                kind: "add".to_string(),
                text: line.to_string(),
            });
        }
        return out;
    }

    let m = a.len();
    let n = b.len();
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if a[i] == b[j] {
            out.push(SnapshotDiffLine {
                kind: "context".to_string(),
                text: a[i].to_string(),
            });
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(SnapshotDiffLine {
                kind: "del".to_string(),
                text: a[i].to_string(),
            });
            i += 1;
        } else {
            out.push(SnapshotDiffLine {
                kind: "add".to_string(),
                text: b[j].to_string(),
            });
            j += 1;
        }
    }
    while i < m {
        out.push(SnapshotDiffLine {
            kind: "del".to_string(),
            text: a[i].to_string(),
        });
        i += 1;
    }
    while j < n {
        out.push(SnapshotDiffLine {
            kind: "add".to_string(),
            text: b[j].to_string(),
        });
        j += 1;
    }
    out
}

pub fn capture_snapshot(
    root: &Path,
    run_id: &str,
    phase: &str,
    name: &str,
    cmd: &str,
    repo: Option<&str>,
) -> Result<(SnapshotRecord, Option<SnapshotDiff>)> {
    let run_dir = state::run_dir(root, run_id);
    let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
    let (repo_label, cwd) = resolve_repo_dir(&scope, repo)?;
    let (exit_code, raw_output, _ms) = exec_shell(cmd, &cwd)?;
    let (is_json, normalized) = normalize_output(&raw_output);

    let safe = sanitize_snapshot_name(name);
    let sdir = snapshots_dir(root, run_id);
    fs::create_dir_all(&sdir)?;

    let record = SnapshotRecord {
        name: name.to_string(),
        phase: phase.to_string(),
        repo: repo_label,
        command: cmd.to_string(),
        exit_code,
        captured_at: chrono::Utc::now().to_rfc3339(),
        is_json,
        normalized_output: truncate_chars(&normalized, 32_768),
    };
    state::write_json(&sdir.join(format!("{safe}.{phase}.json")), &record)?;

    let diff_opt = if phase == "after" && sdir.join(format!("{safe}.before.json")).exists() {
        Some(compute_and_save_snapshot_diff(root, run_id, name)?)
    } else {
        None
    };

    Ok((record, diff_opt))
}

pub fn compute_and_save_snapshot_diff(
    root: &Path,
    run_id: &str,
    name: &str,
) -> Result<SnapshotDiff> {
    let safe = sanitize_snapshot_name(name);
    let sdir = snapshots_dir(root, run_id);
    let before: SnapshotRecord = state::read_json(&sdir.join(format!("{safe}.before.json")))
        .with_context(|| format!("Missing 'before' snapshot for '{name}'"))?;
    let after: SnapshotRecord = state::read_json(&sdir.join(format!("{safe}.after.json")))
        .with_context(|| format!("Missing 'after' snapshot for '{name}'"))?;

    let lines = diff_lines_simple(&before.normalized_output, &after.normalized_output);
    let changed = before.exit_code != after.exit_code
        || lines.iter().any(|l| l.kind != "context");

    let diff = SnapshotDiff {
        name: name.to_string(),
        command: after.command.clone(),
        before_exit_code: before.exit_code,
        after_exit_code: after.exit_code,
        changed,
        before_excerpt: truncate_chars(&before.normalized_output, 300),
        after_excerpt: truncate_chars(&after.normalized_output, 300),
        diff_lines: lines,
        captured_at: chrono::Utc::now().to_rfc3339(),
    };

    state::write_json(&sdir.join(format!("{safe}.diff.json")), &diff)?;

    // Upsert corresponding behavioral check in dossier.json.
    let run_dir = state::run_dir(root, run_id);
    if run_dir.join("dossier.json").exists() {
        let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
        let check_name = format!("snapshot:{name}");
        let entry = BehavioralCheck {
            name: check_name.clone(),
            before: format!(
                "exit={} {}",
                before.exit_code,
                before.normalized_output.lines().next().unwrap_or("")
            ),
            after: format!(
                "exit={} {}",
                after.exit_code,
                after.normalized_output.lines().next().unwrap_or("")
            ),
            passed: after.exit_code == 0,
        };
        if let Some(existing) = dossier
            .verification
            .behavioral_checks
            .iter_mut()
            .find(|c| c.name == check_name)
        {
            *existing = entry;
        } else {
            dossier.verification.behavioral_checks.push(entry);
        }
        state::write_json(&run_dir.join("dossier.json"), &dossier)?;
    }

    Ok(diff)
}

pub fn load_snapshot_diffs(root: &Path, run_id: &str) -> Vec<SnapshotDiff> {
    let sdir = snapshots_dir(root, run_id);
    if !sdir.exists() {
        return Vec::new();
    }
    let mut diffs = Vec::new();
    if let Ok(entries) = fs::read_dir(&sdir) {
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|s| s.ends_with(".diff.json"))
            })
            .collect();
        paths.sort();
        for p in paths {
            if let Ok(d) = state::read_json::<SnapshotDiff>(&p) {
                diffs.push(d);
            }
        }
    }
    diffs
}
