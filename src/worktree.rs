use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::state;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    pub head: String,
    pub branch: String,
    pub is_main: bool,
    pub is_dirty: bool,
    pub runs_count: usize,
    pub active_run: Option<String>,
}

pub fn canonical_or_self(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

pub fn paths_equal(a: &Path, b: &Path) -> bool {
    canonical_or_self(a) == canonical_or_self(b)
}

/// Parse `git worktree list --porcelain` output into structured entries.
pub fn parse_worktrees_porcelain(raw: &str) -> Vec<WorktreeEntry> {
    let mut entries = Vec::new();
    let mut cur_path: Option<PathBuf> = None;
    let mut cur_head = String::new();
    let mut cur_branch = String::new();

    let flush = |entries: &mut Vec<WorktreeEntry>,
                 cur_path: &mut Option<PathBuf>,
                 cur_head: &mut String,
                 cur_branch: &mut String| {
        if let Some(path) = cur_path.take() {
            let is_main = entries.is_empty();
            let branch = if cur_branch.is_empty() {
                "detached".to_string()
            } else {
                cur_branch.clone()
            };
            let head_short = cur_head.chars().take(8).collect();
            entries.push(WorktreeEntry {
                path,
                head: head_short,
                branch,
                is_main,
                is_dirty: false,
                runs_count: 0,
                active_run: None,
            });
            cur_head.clear();
            cur_branch.clear();
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut entries, &mut cur_path, &mut cur_head, &mut cur_branch);
            continue;
        }
        if let Some(p) = trimmed.strip_prefix("worktree ") {
            flush(&mut entries, &mut cur_path, &mut cur_head, &mut cur_branch);
            cur_path = Some(PathBuf::from(p.trim()));
        } else if let Some(h) = trimmed.strip_prefix("HEAD ") {
            cur_head = h.trim().to_string();
        } else if let Some(b) = trimmed.strip_prefix("branch ") {
            let b = b.trim();
            cur_branch = b.strip_prefix("refs/heads/").unwrap_or(b).to_string();
        } else if trimmed == "detached" {
            cur_branch = "detached".to_string();
        } else if trimmed == "bare" {
            cur_branch = "bare".to_string();
        }
    }
    flush(&mut entries, &mut cur_path, &mut cur_head, &mut cur_branch);
    entries
}

/// Inspect all Git worktrees attached to `root`, enriched with dirty status and jujilin run metadata.
pub fn inspect_worktrees(root: &Path) -> Vec<WorktreeEntry> {
    let Ok(out) = Command::new("git")
        .args([
            "-c",
            "core.quotepath=false",
            "-C",
            &root.to_string_lossy(),
            "worktree",
            "list",
            "--porcelain",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let mut entries = parse_worktrees_porcelain(&raw);
    for wt in &mut entries {
        wt.is_dirty = Command::new("git")
            .args(["-C", &wt.path.to_string_lossy(), "status", "--porcelain"])
            .output()
            .is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty());
        wt.runs_count = state::list_runs(&wt.path).map(|v| v.len()).unwrap_or(0);
        wt.active_run = state::read_active_run(&wt.path).ok().flatten();
    }
    entries
}

pub fn remove_worktree_by_path(repo_root: &Path, wt_path: &Path, force: bool) -> Result<()> {
    if paths_equal(repo_root, wt_path) {
        bail!("Refusing to remove the main worktree {}", repo_root.display());
    }
    let mut args = vec![
        "-C".to_string(),
        repo_root.to_string_lossy().to_string(),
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
    Ok(())
}

/// Open a worktree directory in a new tab or split pane of the current Windows Terminal (`wt -w 0`)
/// or Unix multiplexer (`tmux` / `kitty`), falling back cleanly with instructions.
pub fn open_worktree_in_terminal(wt_path: &Path, split_pane: bool) -> Result<String> {
    let dir_str = wt_path.to_string_lossy().to_string();

    if cfg!(target_os = "windows") {
        let sub = if split_pane { "split-pane" } else { "new-tab" };
        match Command::new("wt")
            .args(["-w", "0", sub, "-d", &dir_str])
            .spawn()
        {
            Ok(_) => {
                return Ok(format!(
                    "Opened Windows Terminal {sub} at {}",
                    wt_path.display()
                ));
            }
            Err(_) => {
                let _ = Command::new("cmd")
                    .args(["/C", "start", "cmd", "/K", &format!("cd /d \"{dir_str}\"")])
                    .spawn();
                return Ok(format!("Opened shell window at {}", wt_path.display()));
            }
        }
    }

    if std::env::var_os("TMUX").is_some() {
        let sub = if split_pane { "split-window" } else { "new-window" };
        let status = Command::new("tmux")
            .args([sub, "-c", &dir_str])
            .status()
            .context("Failed to run tmux")?;
        if status.success() {
            return Ok(format!("Opened tmux {sub} at {}", wt_path.display()));
        }
    }

    if std::env::var_os("KITTY_WINDOW_ID").is_some() {
        let mut args = vec!["@", "launch", "--cwd", &dir_str];
        if !split_pane {
            args.push("--type=tab");
        }
        let status = Command::new("kitty").args(&args).status();
        if status.is_ok_and(|s| s.success()) {
            return Ok(format!("Opened kitty at {}", wt_path.display()));
        }
    }

    Ok(format!("Worktree path: cd \"{dir_str}\""))
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_worktrees_porcelain_handles_main_linked_detached_and_bare() {
        let raw = "\
worktree /repo/main
HEAD 1111111122222222333333334444444455555555
branch refs/heads/main

worktree /repo/.jujilin/worktrees/fix-tax
HEAD aaaaaaaabbbbbbbbccccccccddddddddeeeeeeee
branch refs/heads/jujilin/fix-tax

worktree /repo/.jujilin/worktrees/spike
HEAD 9999999988888888777777776666666655555555
detached

worktree /repo/bare.git
bare
";
        let entries = parse_worktrees_porcelain(raw);
        assert_eq!(entries.len(), 4);

        assert!(entries[0].is_main);
        assert_eq!(entries[0].head, "11111111");
        assert_eq!(entries[0].branch, "main");

        assert!(!entries[1].is_main);
        assert_eq!(entries[1].head, "aaaaaaaa");
        assert_eq!(entries[1].branch, "jujilin/fix-tax");

        assert!(!entries[2].is_main);
        assert_eq!(entries[2].head, "99999999");
        assert_eq!(entries[2].branch, "detached");

        assert!(!entries[3].is_main);
        assert_eq!(entries[3].head, "");
        assert_eq!(entries[3].branch, "bare");
    }

    #[test]
    fn sanitize_task_name_replaces_unsafe_chars() {
        assert_eq!(
            sanitize_task_name("  fix/tax & order #12 "),
            "fix-tax---order--12"
        );
    }
}
