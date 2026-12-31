use std::path::Path;
use std::process::Command;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::state::Scope;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiffBundle {
    pub files: Vec<FileDiff>,
    pub total_additions: usize,
    pub total_deletions: usize,
    pub diff_sha256: String,
    pub has_non_state_changes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDiff {
    pub repo: String,
    pub path: String,
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
    pub hunks: Vec<DiffHunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineKind {
    Context,
    Add,
    Del,
}

fn is_git_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
        || Command::new("git")
            .args(["-C", &dir.to_string_lossy(), "rev-parse", "--is-inside-work-tree"])
            .output()
            .is_ok_and(|o| o.status.success())
}

fn run_git_diff(dir: &Path) -> String {
    if !dir.exists() || !is_git_repo(dir) {
        return String::new();
    }

    let dir_str = dir.to_string_lossy();
    let head_check = Command::new("git")
        .args(["-C", &dir_str, "rev-parse", "--verify", "HEAD"])
        .output();

    if head_check.is_ok_and(|o| o.status.success())
        && let Ok(out) = Command::new("git")
            .args([
                "-c",
                "core.quotepath=false",
                "-C",
                &dir_str,
                "diff",
                "--no-color",
                "--unified=3",
                "HEAD",
            ])
            .output()
        && out.status.success()
    {
        return crate::scanner::decode_bytes_lossy(&out.stdout).into_owned();
    }

    // Fallback for repos with no commits yet.
    let mut combined = String::new();
    for args in [
        [
            "-c",
            "core.quotepath=false",
            "-C",
            dir_str.as_ref(),
            "diff",
            "--no-color",
            "--cached",
        ],
        [
            "-c",
            "core.quotepath=false",
            "-C",
            dir_str.as_ref(),
            "diff",
            "--no-color",
            "--unified=3",
        ],
    ] {
        if let Ok(out) = Command::new("git").args(args).output()
            && out.status.success()
        {
            combined.push_str(crate::scanner::decode_bytes_lossy(&out.stdout).as_ref());
        }
    }
    combined
}

fn parse_hunk_header(header: &str) -> (usize, usize) {
    // Format: @@ -old_start,old_len +new_start,new_len @@ ...
    let mut old_start = 1usize;
    let mut new_start = 1usize;
    for token in header.split_whitespace() {
        if let Some(rest) = token.strip_prefix('-')
            && let Some(num) = rest.split(',').next()
        {
            old_start = num.parse().unwrap_or(1);
        } else if let Some(rest) = token.strip_prefix('+')
            && let Some(num) = rest.split(',').next()
        {
            new_start = num.parse().unwrap_or(1);
        }
    }
    (old_start, new_start)
}

/// Parse unified git diff text into structured per-file diffs.
pub fn parse_unified_diff(repo_name: &str, raw: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut current_file: Option<FileDiff> = None;
    let mut current_hunk: Option<DiffHunk> = None;
    let mut old_ln = 1usize;
    let mut new_ln = 1usize;

    let flush_hunk = |file: &mut Option<FileDiff>, hunk: &mut Option<DiffHunk>| {
        if let (Some(f), Some(h)) = (file.as_mut(), hunk.take()) {
            f.hunks.push(h);
        }
    };
    let flush_file = |files: &mut Vec<FileDiff>,
                      file: &mut Option<FileDiff>,
                      hunk: &mut Option<DiffHunk>| {
        flush_hunk(file, hunk);
        if let Some(f) = file.take() {
            files.push(f);
        }
    };

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            flush_file(&mut files, &mut current_file, &mut current_hunk);
            let path = rest
                .rsplit_once(" \"b/")
                .map(|(_, p)| p.trim_end_matches('"').to_string())
                .or_else(|| rest.rsplit_once(" b/").map(|(_, p)| p.to_string()))
                .or_else(|| {
                    rest.split_whitespace()
                        .nth(1)
                        .map(|s| s.trim_matches('"').trim_start_matches("b/").to_string())
                })
                .unwrap_or_else(|| rest.to_string());
            current_file = Some(FileDiff {
                repo: repo_name.to_string(),
                path,
                status: "modified".to_string(),
                additions: 0,
                deletions: 0,
                hunks: Vec::new(),
            });
            continue;
        }

        if let Some(file) = current_file.as_mut() {
            if line.starts_with("new file mode") {
                file.status = "added".to_string();
                continue;
            }
            if line.starts_with("deleted file mode") {
                file.status = "deleted".to_string();
                continue;
            }
            if line.starts_with("rename from") || line.starts_with("rename to") {
                file.status = "renamed".to_string();
                continue;
            }
            if let Some(rhs) = line.strip_prefix("+++ ") {
                let cleaned = rhs.trim().trim_matches('"');
                if cleaned != "/dev/null"
                    && let Some(stripped) = cleaned.strip_prefix("b/")
                {
                    file.path = stripped.to_string();
                }
                continue;
            }
            if line.starts_with("index ")
                || line.starts_with("--- ")
                || line.starts_with("\\ No newline")
            {
                continue;
            }
        }

        if line.starts_with("@@ ") {
            flush_hunk(&mut current_file, &mut current_hunk);
            let (o, n) = parse_hunk_header(line);
            old_ln = o;
            new_ln = n;
            current_hunk = Some(DiffHunk {
                header: line.to_string(),
                lines: Vec::new(),
            });
            continue;
        }

        if let (Some(file), Some(hunk)) = (current_file.as_mut(), current_hunk.as_mut()) {
            if let Some(text) = line.strip_prefix('+') {
                file.additions += 1;
                hunk.lines.push(DiffLine {
                    kind: LineKind::Add,
                    old_line: None,
                    new_line: Some(new_ln),
                    text: text.to_string(),
                });
                new_ln += 1;
            } else if let Some(text) = line.strip_prefix('-') {
                file.deletions += 1;
                hunk.lines.push(DiffLine {
                    kind: LineKind::Del,
                    old_line: Some(old_ln),
                    new_line: None,
                    text: text.to_string(),
                });
                old_ln += 1;
            } else if let Some(text) = line.strip_prefix(' ') {
                hunk.lines.push(DiffLine {
                    kind: LineKind::Context,
                    old_line: Some(old_ln),
                    new_line: Some(new_ln),
                    text: text.to_string(),
                });
                old_ln += 1;
                new_ln += 1;
            }
        }
    }

    flush_file(&mut files, &mut current_file, &mut current_hunk);
    files
}

fn is_state_path(path: &str) -> bool {
    path == ".jujilin" || path.starts_with(".jujilin/")
}

/// Collect git diffs across primary repo and all external repos in scope.
pub fn collect_diffs(scope: &Scope) -> Result<DiffBundle> {
    let mut bundle = DiffBundle::default();
    let mut hasher = Sha256::new();

    let mut targets: Vec<(String, String)> = vec![("primary".to_string(), scope.primary_repo.clone())];
    for ext in &scope.external_projects {
        targets.push((ext.name.clone(), ext.path.clone()));
    }

    for (name, path_str) in targets {
        let raw = run_git_diff(Path::new(&path_str));
        if raw.trim().is_empty() {
            continue;
        }
        let parsed = parse_unified_diff(&name, &raw);
        for file in parsed {
            if is_state_path(&file.path) {
                continue;
            }
            bundle.has_non_state_changes = true;
            bundle.total_additions += file.additions;
            bundle.total_deletions += file.deletions;
            bundle.files.push(file);
        }
        hasher.update(name.as_bytes());
        hasher.update(b"\n");
        hasher.update(raw.as_bytes());
    }

    bundle.diff_sha256 = hex::encode(hasher.finalize());
    Ok(bundle)
}
