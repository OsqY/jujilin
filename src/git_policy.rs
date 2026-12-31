use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::config::GitPolicyConfig;

const BLOCK_START: &str = "# >>> jujilin managed >>>";
const BLOCK_END: &str = "# <<< jujilin managed <<<";

pub fn default_local_only_paths() -> Vec<String> {
    vec![
        ".jujilin/".to_string(),
        "jujilin.yaml".to_string(),
        ".agents/".to_string(),
        ".claude/".to_string(),
        "AGENTS.md".to_string(),
        "CLAUDE.md".to_string(),
    ]
}

#[derive(Debug, Default)]
pub struct GitSyncReport {
    pub gitignore_updated: bool,
    pub gitignore_count: usize,
    pub exclude_updated: bool,
    pub exclude_count: usize,
    pub warnings: Vec<String>,
}

/// Resolve the real git dir (handles worktrees and submodules cleanly).
pub fn resolve_git_dir(root: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["-C", &root.to_string_lossy(), "rev-parse", "--git-dir"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        Some(p)
    } else {
        Some(root.join(p))
    }
}

fn upsert_managed_block(path: &Path, patterns: &[String]) -> Result<bool> {
    let existing = if path.exists() {
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?
    } else {
        String::new()
    };

    let has_block = existing.contains(BLOCK_START) && existing.contains(BLOCK_END);
    // Never create or touch a file when there are no patterns and no existing managed block.
    if patterns.is_empty() && !has_block {
        return Ok(false);
    }

    let cleaned = if let (Some(start), Some(end)) =
        (existing.find(BLOCK_START), existing.find(BLOCK_END))
        && end >= start
    {
        let after_end = end + BLOCK_END.len();
        let tail = existing[after_end..].trim_start_matches(['\r', '\n']);
        let head = existing[..start].trim_end_matches(['\r', '\n']);
        if head.is_empty() && tail.is_empty() {
            String::new()
        } else if head.is_empty() {
            tail.to_string()
        } else if tail.is_empty() {
            format!("{head}\n")
        } else {
            format!("{head}\n\n{tail}")
        }
    } else {
        existing.clone()
    };

    let next = if patterns.is_empty() {
        cleaned
    } else {
        let mut block = String::new();
        block.push_str(BLOCK_START);
        block.push('\n');
        for pat in patterns {
            let trimmed = pat.trim();
            if !trimmed.is_empty() {
                block.push_str(trimmed);
                block.push('\n');
            }
        }
        block.push_str(BLOCK_END);
        block.push('\n');

        if cleaned.trim().is_empty() {
            block
        } else if cleaned.ends_with('\n') {
            format!("{cleaned}\n{block}")
        } else {
            format!("{cleaned}\n\n{block}")
        }
    };

    if next == existing && path.exists() {
        return Ok(false);
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, next).with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(true)
}

/// Find files matching `patterns` that are already tracked in Git.
pub fn find_tracked_matches(root: &Path, patterns: &[String]) -> Vec<String> {
    let mut tracked = Vec::new();
    for pat in patterns {
        let trimmed = pat.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(out) = Command::new("git")
            .args([
                "-c",
                "core.quotepath=false",
                "-C",
                &root.to_string_lossy(),
                "ls-files",
                "--",
                trimmed,
            ])
            .output()
            && out.status.success()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let l = line.trim();
                if !l.is_empty() && !tracked.contains(&l.to_string()) {
                    tracked.push(l.to_string());
                }
            }
        }
    }
    tracked
}

/// Compute effective `(gitignore_patterns, local_only_patterns)` from `GitPolicyConfig`.
pub fn effective_patterns(policy: &GitPolicyConfig) -> (Vec<String>, Vec<String>) {
    let mut gi = policy.gitignore.clone();
    let mut lo = policy.local_only.clone();

    match policy.mode.trim().to_ascii_lowercase().as_str() {
        "local_only" | "local-only" | "local" if lo.is_empty() => {
            lo = default_local_only_paths();
        }
        "gitignore" if gi.is_empty() => {
            gi = default_local_only_paths();
        }
        _ => {}
    }

    gi.retain(|s| !s.trim().is_empty());
    lo.retain(|s| !s.trim().is_empty());
    (gi, lo)
}

/// Sync `.gitignore` and `.git/info/exclude` according to `jujilin.yaml`'s `git:` policy.
/// In `local_only` mode, `.gitignore` is NEVER created or modified.
pub fn sync_git_policy(root: &Path, policy: &GitPolicyConfig) -> Result<GitSyncReport> {
    let (gi_patterns, lo_patterns) = effective_patterns(policy);
    let mut report = GitSyncReport {
        gitignore_count: gi_patterns.len(),
        exclude_count: lo_patterns.len(),
        ..Default::default()
    };

    // Only touch .gitignore if explicit gitignore patterns exist (or an old managed block must be removed).
    let gi_path = root.join(".gitignore");
    report.gitignore_updated = upsert_managed_block(&gi_path, &gi_patterns)?;

    if !lo_patterns.is_empty() || resolve_git_dir(root).is_some() {
        if let Some(git_dir) = resolve_git_dir(root) {
            let exclude_path = git_dir.join("info").join("exclude");
            report.exclude_updated = upsert_managed_block(&exclude_path, &lo_patterns)?;

            for tracked in find_tracked_matches(root, &lo_patterns) {
                report.warnings.push(format!(
                    "Path '{tracked}' is in git.local_only but already tracked by git; run `git rm --cached {tracked}` or `git update-index --skip-worktree {tracked}` to stop tracking it."
                ));
            }
        } else if !lo_patterns.is_empty() {
            report.warnings.push(
                "Workspace is not a git repository; cannot write .git/info/exclude for git.local_only patterns."
                    .to_string(),
            );
        }
    }

    Ok(report)
}

pub fn has_exclude_block(root: &Path) -> bool {
    let Some(git_dir) = resolve_git_dir(root) else {
        return false;
    };
    let p = git_dir.join("info").join("exclude");
    fs::read_to_string(p)
        .map(|s| s.contains(BLOCK_START))
        .unwrap_or(false)
}
