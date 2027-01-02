use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::state;

pub const CHECKPOINTS_FILE: &str = "checkpoints.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckpointRecord {
    pub step: usize,
    pub ref_name: String,
    pub commit_oid: String,
    pub label: String,
    pub created_at: String,
    pub files_changed: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CheckpointLog {
    pub run_id: String,
    #[serde(default)]
    pub checkpoints: Vec<CheckpointRecord>,
}

fn checkpoints_path(root: &Path, run_id: &str) -> PathBuf {
    state::run_dir(root, run_id).join(CHECKPOINTS_FILE)
}

fn safe_ref_component(raw: &str) -> String {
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

fn git_cmd(root: &Path, args: &[&str], index_file: Option<&Path>) -> Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.args(["-C", &root.to_string_lossy()]).args(args);
    cmd.env("GIT_AUTHOR_NAME", "jujilin-checkpoint")
        .env("GIT_AUTHOR_EMAIL", "jujilin@local")
        .env("GIT_COMMITTER_NAME", "jujilin-checkpoint")
        .env("GIT_COMMITTER_EMAIL", "jujilin@local");
    if let Some(idx) = index_file {
        cmd.env("GIT_INDEX_FILE", idx);
    }
    cmd.output()
        .with_context(|| format!("Failed to run git {}", args.join(" ")))
}

pub fn list_checkpoints(root: &Path, run_id: &str) -> Result<Vec<CheckpointRecord>> {
    let log: CheckpointLog =
        state::read_optional_json(&checkpoints_path(root, run_id))?.unwrap_or_default();
    Ok(log.checkpoints)
}

/// Snapshot working tree state into an isolated shadow git ref (`refs/jujilin/checkpoints/<run>/<step>`)
/// without touching HEAD, user branches, or `.jujilin/` state files.
pub fn save_checkpoint(root: &Path, run_id: &str, label: &str) -> Result<CheckpointRecord> {
    let rev = git_cmd(root, &["rev-parse", "--git-dir"], None)?;
    if !rev.status.success() {
        bail!("Checkpoint requires a Git repository at {}", root.display());
    }

    let mut log: CheckpointLog = state::read_optional_json(&checkpoints_path(root, run_id))?
        .unwrap_or_else(|| CheckpointLog {
            run_id: run_id.to_string(),
            checkpoints: Vec::new(),
        });
    let step = log.checkpoints.last().map_or(1, |c| c.step + 1);
    let prev_oid = log.checkpoints.last().map(|c| c.commit_oid.clone());

    let idx_path = std::env::temp_dir().join(format!(
        "jujilin-idx-{}-{}-{step}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));

    let res = (|| -> Result<CheckpointRecord> {
        // Seed temp index from HEAD if present so deletes are tracked cleanly.
        let head_check = git_cmd(root, &["rev-parse", "--verify", "HEAD"], None)?;
        if head_check.status.success() {
            let _ = git_cmd(root, &["read-tree", "HEAD"], Some(&idx_path))?;
        }

        let add_out = git_cmd(root, &["add", "-A"], Some(&idx_path))?;
        if !add_out.status.success() {
            bail!(
                "git add -A failed for checkpoint: {}",
                String::from_utf8_lossy(&add_out.stderr).trim()
            );
        }

        // Never snapshot `.jujilin/` state so rewinding cannot wipe dossier/audit history.
        let _ = git_cmd(
            root,
            &["rm", "-r", "--cached", "--ignore-unmatch", "--", ".jujilin"],
            Some(&idx_path),
        )?;

        let tree_out = git_cmd(root, &["write-tree"], Some(&idx_path))?;
        if !tree_out.status.success() {
            bail!(
                "git write-tree failed: {}",
                String::from_utf8_lossy(&tree_out.stderr).trim()
            );
        }
        let tree_oid = String::from_utf8_lossy(&tree_out.stdout).trim().to_string();

        let msg = format!("jujilin checkpoint {run_id} #{step}: {label}");
        let mut commit_args = vec!["commit-tree", &tree_oid];
        if let Some(ref p) = prev_oid {
            commit_args.push("-p");
            commit_args.push(p.as_str());
        } else if head_check.status.success() {
            // Leave parentless if we couldn't keep HEAD str literal around; use commit-tree cleanly.
        }
        commit_args.push("-m");
        commit_args.push(&msg);

        let commit_out = git_cmd(root, &commit_args, None)?;
        if !commit_out.status.success() {
            bail!(
                "git commit-tree failed: {}",
                String::from_utf8_lossy(&commit_out.stderr).trim()
            );
        }
        let commit_oid = String::from_utf8_lossy(&commit_out.stdout).trim().to_string();

        let safe_run = safe_ref_component(run_id);
        let ref_name = format!("refs/jujilin/checkpoints/{safe_run}/{step:04}");
        let ref_out = git_cmd(root, &["update-ref", &ref_name, &commit_oid], None)?;
        if !ref_out.status.success() {
            bail!(
                "git update-ref failed: {}",
                String::from_utf8_lossy(&ref_out.stderr).trim()
            );
        }

        let files_changed = git_cmd(
            root,
            &["diff-tree", "--no-commit-id", "--name-only", "-r", &commit_oid],
            None,
        )
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()
        })
        .unwrap_or(0);

        Ok(CheckpointRecord {
            step,
            ref_name,
            commit_oid,
            label: label.to_string(),
            created_at: chrono::Utc::now().to_rfc3339(),
            files_changed,
        })
    })();

    let _ = fs::remove_file(&idx_path);
    let record = res?;
    log.checkpoints.push(record.clone());
    state::write_json(&checkpoints_path(root, run_id), &log)?;
    Ok(record)
}

/// Restore working-tree files from a prior shadow checkpoint while preserving HEAD and `.jujilin/`.
/// Automatically captures a safety checkpoint of the current state before rewinding.
pub fn rewind_checkpoint(root: &Path, run_id: &str, target_step: usize) -> Result<CheckpointRecord> {
    let entries = list_checkpoints(root, run_id)?;
    let target = entries
        .into_iter()
        .find(|c| c.step == target_step)
        .with_context(|| format!("Checkpoint #{target_step} not found for run '{run_id}'."))?;

    // Save a safety snapshot so even a mistaken rewind can be undone.
    let _ = save_checkpoint(root, run_id, &format!("pre-rewind-to-{target_step}"));

    let out = git_cmd(root, &["checkout", &target.commit_oid, "--", "."], None)?;
    if !out.status.success() {
        bail!(
            "Failed to rewind to checkpoint #{target_step}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_rewinds_shadow_checkpoints_without_moving_head() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        assert!(Command::new("git").args(["init"]).current_dir(root).output().unwrap().status.success());
        Command::new("git").args(["config", "user.email", "test@local"]).current_dir(root).output().unwrap();
        Command::new("git").args(["config", "user.name", "Test"]).current_dir(root).output().unwrap();
        fs::write(root.join("order.rs"), "pub fn rate() -> u32 { 1 }\n").unwrap();
        Command::new("git").args(["add", "."]).current_dir(root).output().unwrap();
        Command::new("git").args(["commit", "-m", "initial"]).current_dir(root).output().unwrap();
        let head_before = String::from_utf8_lossy(
            &Command::new("git").args(["rev-parse", "HEAD"]).current_dir(root).output().unwrap().stdout,
        )
        .trim()
        .to_string();

        let cp1 = save_checkpoint(root, "r1", "v1").unwrap();
        fs::write(root.join("order.rs"), "pub fn rate() -> u32 { 2 }\n").unwrap();
        let _cp2 = save_checkpoint(root, "r1", "v2").unwrap();
        fs::write(root.join("order.rs"), "BROKEN SYNTAX\n").unwrap();

        let restored = rewind_checkpoint(root, "r1", cp1.step).unwrap();
        assert_eq!(restored.step, 1);
        assert_eq!(
            fs::read_to_string(root.join("order.rs"))
                .unwrap()
                .replace("\r\n", "\n"),
            "pub fn rate() -> u32 { 1 }\n"
        );

        let head_after = String::from_utf8_lossy(
            &Command::new("git").args(["rev-parse", "HEAD"]).current_dir(root).output().unwrap().stdout,
        )
        .trim()
        .to_string();
        assert_eq!(head_before, head_after);
        // Safety checkpoint was automatically recorded before rewind.
        assert_eq!(list_checkpoints(root, "r1").unwrap().len(), 3);
    }
}
