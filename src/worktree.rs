use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

pub fn worktrees_root(root: &Path) -> PathBuf {
    root.join(".jujilin").join("worktrees")
}

fn sanitize_task_name(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

pub fn create_worktree(
    root: &Path,
    task: &str,
    branch: Option<&str>,
    base: Option<&str>,
) -> Result<PathBuf> {
    let safe_task = sanitize_task_name(task);
    if safe_task.is_empty() {
        bail!("Task name cannot be empty.");
    }
    let wt_base = worktrees_root(root);
    fs::create_dir_all(&wt_base)?;
    let wt_path = wt_base.join(&safe_task);
    if wt_path.exists() {
        bail!("Worktree already exists at {}", wt_path.display());
    }

    let branch_name = branch
        .map(str::to_string)
        .unwrap_or_else(|| format!("jujilin/{safe_task}"));

    let mut args = vec![
        "-C".to_string(),
        root.to_string_lossy().to_string(),
        "worktree".to_string(),
        "add".to_string(),
        "-b".to_string(),
        branch_name.clone(),
        wt_path.to_string_lossy().to_string(),
    ];
    if let Some(b) = base.filter(|s| !s.trim().is_empty()) {
        args.push(b.to_string());
    }

    let out = Command::new("git")
        .args(&args)
        .output()
        .context("Failed to execute `git worktree add`")?;
    if !out.status.success() {
        bail!(
            "`git worktree add` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    Ok(wt_path)
}

pub fn list_worktrees(root: &Path) -> Result<String> {
    let out = Command::new("git")
        .args(["-C", &root.to_string_lossy(), "worktree", "list"])
        .output()
        .context("Failed to execute `git worktree list`")?;
    if !out.status.success() {
        bail!(
            "`git worktree list` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn clean_worktree(root: &Path, task: &str, force: bool) -> Result<PathBuf> {
    let safe_task = sanitize_task_name(task);
    let wt_path = worktrees_root(root).join(&safe_task);
    let mut args = vec![
        "-C".to_string(),
        root.to_string_lossy().to_string(),
        "worktree".to_string(),
        "remove".to_string(),
    ];
    if force {
        args.push("--force".to_string());
    }
    args.push(wt_path.to_string_lossy().to_string());

    let out = Command::new("git")
        .args(&args)
        .output()
        .context("Failed to execute `git worktree remove`")?;
    if !out.status.success() {
        bail!(
            "`git worktree remove` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(wt_path)
}
