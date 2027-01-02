use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{CONFIG_FILENAME, JujilinConfig, UpdatesConfig};
use crate::git_policy;
use crate::setup;
use crate::state;

pub const SETUP_META_FILE: &str = "setup-meta.json";
const REPO_SLUG: &str = "OsqY/jujilin";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupMeta {
    pub cli_version: String,
    pub updated_at: String,
    #[serde(default)]
    pub adapters: Vec<String>,
}

pub fn write_setup_meta(root: &Path, adapters: Vec<String>) -> Result<()> {
    let meta = SetupMeta {
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
        updated_at: chrono::Utc::now().to_rfc3339(),
        adapters,
    };
    state::write_json(&state::state_root(root).join(SETUP_META_FILE), &meta)
}

pub fn read_setup_meta(root: &Path) -> Option<SetupMeta> {
    state::read_optional_json(&state::state_root(root).join(SETUP_META_FILE))
        .ok()
        .flatten()
}

#[derive(Debug, Clone)]
pub struct WorkspaceSyncStatus {
    pub configured: bool,
    pub needs_update: bool,
    pub installed_version: Option<String>,
    pub current_version: String,
    pub reasons: Vec<String>,
}

impl Default for WorkspaceSyncStatus {
    fn default() -> Self {
        Self {
            configured: false,
            needs_update: false,
            installed_version: None,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            reasons: Vec::new(),
        }
    }
}

pub fn check_workspace_status(root: &Path) -> WorkspaceSyncStatus {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let cfg_path = root.join(CONFIG_FILENAME);
    let ag_hooks = root.join(".agents/hooks.json");
    let cl_settings = root.join(".claude/settings.json");
    let skill_path = root.join(".agents/skills/jujilin-verify/SKILL.md");

    let configured = cfg_path.exists() || ag_hooks.exists() || cl_settings.exists();
    if !configured {
        return WorkspaceSyncStatus {
            configured: false,
            needs_update: false,
            installed_version: None,
            current_version: current,
            reasons: Vec::new(),
        };
    }

    let mut reasons = Vec::new();
    let meta = read_setup_meta(root);
    let installed_version = meta.as_ref().map(|m| m.cli_version.clone());

    match installed_version.as_deref() {
        Some(v) if v == current => {}
        Some(v) => reasons.push(format!("setup-meta.json is v{v}, CLI is v{current}")),
        None => reasons.push(format!("missing .jujilin/{SETUP_META_FILE} version marker")),
    }

    if ag_hooks.exists() {
        match fs::read_to_string(&ag_hooks) {
            Ok(raw) => {
                if !raw.contains("jujilin-gate")
                    || !raw.contains("run_command")
                    || !raw.contains("jujilin gate post-edit")
                {
                    reasons.push(".agents/hooks.json is missing latest jujilin-gate hooks".to_string());
                }
            }
            Err(_) => reasons.push(".agents/hooks.json is unreadable".to_string()),
        }
        if let Ok(skill_raw) = fs::read_to_string(&skill_path) {
            if skill_raw.trim() != setup::STARTER_SKILL_MD.trim() {
                reasons.push(".agents/skills/jujilin-verify/SKILL.md differs from latest template".to_string());
            }
        } else {
            reasons.push(".agents/skills/jujilin-verify/SKILL.md is missing".to_string());
        }
    }

    if cl_settings.exists() {
        match fs::read_to_string(&cl_settings) {
            Ok(raw) => {
                if !raw.contains("jujilin gate pre-edit --protocol claude")
                    || !raw.contains("jujilin gate post-edit --protocol claude")
                {
                    reasons.push(
                        ".claude/settings.json is missing latest jujilin gate hooks (--protocol claude)"
                            .to_string(),
                    );
                }
            }
            Err(_) => reasons.push(".claude/settings.json is unreadable".to_string()),
        }
    }

    if let Ok(yaml_raw) = fs::read_to_string(&cfg_path) {
        if !has_top_level_yaml_key(&yaml_raw, "language") {
            reasons.push("jujilin.yaml missing `language:` setting".to_string());
        }
        if !has_top_level_yaml_key(&yaml_raw, "routing") {
            reasons.push("jujilin.yaml missing `routing:` delegation policy".to_string());
        }
    }

    let needs_update = !reasons.is_empty();
    WorkspaceSyncStatus {
        configured: true,
        needs_update,
        installed_version,
        current_version: current,
        reasons,
    }
}

fn has_top_level_yaml_key(content: &str, key: &str) -> bool {
    let prefix = format!("{key}:");
    content
        .lines()
        .any(|line| line.starts_with(&prefix))
}

#[derive(Debug, Default)]
pub struct WorkspaceUpgradeReport {
    pub updated_files: Vec<PathBuf>,
    pub preserved_files: Vec<PathBuf>,
    pub notes: Vec<String>,
}

/// Non-destructively upgrade workspace hooks, skills, and missing `jujilin.yaml` sections
/// while preserving user customizations, comments, and unrelated hooks.
pub fn upgrade_workspace(root: &Path, force_docs: bool) -> Result<WorkspaceUpgradeReport> {
    let mut report = WorkspaceUpgradeReport::default();
    let mut adapters = Vec::new();

    // 1. Merge Antigravity `.agents/hooks.json` (only replace `jujilin-gate` key).
    let ag_hooks = root.join(".agents/hooks.json");
    if ag_hooks.exists() || root.join(".agents").exists() {
        adapters.push("antigravity".to_string());
        let starter_val: serde_json::Value = serde_json::from_str(setup::STARTER_HOOKS_JSON)?;
        let mut target = if ag_hooks.exists() {
            let raw = fs::read_to_string(&ag_hooks)
                .with_context(|| format!("Failed to read {}", ag_hooks.display()))?;
            serde_json::from_str::<serde_json::Value>(&raw)
                .with_context(|| format!("Invalid JSON in {}", ag_hooks.display()))?
        } else {
            serde_json::json!({})
        };

        let Some(obj) = target.as_object_mut() else {
            bail!("{} must be a JSON object", ag_hooks.display());
        };
        let gate_def = starter_val
            .get("jujilin-gate")
            .cloned()
            .context("Missing jujilin-gate template")?;
        let changed = obj.get("jujilin-gate") != Some(&gate_def) || !ag_hooks.exists();
        obj.insert("jujilin-gate".to_string(), gate_def);
        if changed {
            if let Some(parent) = ag_hooks.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&ag_hooks, serde_json::to_string_pretty(&target)? + "\n")?;
            report.updated_files.push(ag_hooks);
        } else {
            report.preserved_files.push(ag_hooks);
        }

        // Refresh skill file to latest template.
        let skill_path = root.join(".agents/skills/jujilin-verify/SKILL.md");
        let existing_skill = fs::read_to_string(&skill_path).unwrap_or_default();
        if existing_skill.trim() != setup::STARTER_SKILL_MD.trim() {
            if let Some(parent) = skill_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&skill_path, setup::STARTER_SKILL_MD)?;
            report.updated_files.push(skill_path);
        } else {
            report.preserved_files.push(skill_path);
        }

        // Preserve user-edited AGENTS.md unless --force-docs or missing.
        let agents_md = root.join("AGENTS.md");
        if !agents_md.exists() || force_docs {
            fs::write(&agents_md, setup::STARTER_AGENTS_MD)?;
            report.updated_files.push(agents_md);
        } else {
            report.preserved_files.push(agents_md);
        }
    }

    // 2. Merge Claude Code `.claude/settings.json` (only replace hooks containing `jujilin gate`).
    let cl_settings = root.join(".claude/settings.json");
    if cl_settings.exists() || root.join(".claude").exists() {
        adapters.push("claude".to_string());
        let mut target = if cl_settings.exists() {
            let raw = fs::read_to_string(&cl_settings)
                .with_context(|| format!("Failed to read {}", cl_settings.display()))?;
            serde_json::from_str::<serde_json::Value>(&raw)
                .with_context(|| format!("Invalid JSON in {}", cl_settings.display()))?
        } else {
            serde_json::json!({})
        };
        let starter_val: serde_json::Value = serde_json::from_str(setup::CLAUDE_SETTINGS_JSON)?;
        let before = target.clone();
        merge_claude_hooks(&mut target, &starter_val);
        if target != before || !cl_settings.exists() {
            if let Some(parent) = cl_settings.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&cl_settings, serde_json::to_string_pretty(&target)? + "\n")?;
            report.updated_files.push(cl_settings);
        } else {
            report.preserved_files.push(cl_settings);
        }

        let claude_md = root.join("CLAUDE.md");
        if !claude_md.exists() || force_docs {
            fs::write(&claude_md, setup::STARTER_AGENTS_MD)?;
            report.updated_files.push(claude_md);
        } else {
            report.preserved_files.push(claude_md);
        }
    }

    // 3. Non-destructive `jujilin.yaml` migration (append only missing top-level keys).
    let cfg_path = root.join(CONFIG_FILENAME);
    if cfg_path.exists() {
        let mut content = fs::read_to_string(&cfg_path)
            .with_context(|| format!("Failed to read {}", cfg_path.display()))?;
        let mut appended = Vec::new();
        if !has_top_level_yaml_key(&content, "language") {
            if !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str("\n# Added by jujilin update — conversation/report language\nlanguage: \"auto\"\n");
            appended.push("language");
        }
        if !has_top_level_yaml_key(&content, "routing") {
            if !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(
                "\n# Added by jujilin update — model tier & effort delegation policy\nrouting:\n  scoped_subtask:\n    model_tier: \"low\"\n    effort: \"low\"\n  complex_synthesis:\n    model_tier: \"medium\"\n    effort: \"medium\"\n  no_context_discovery:\n    model_tier: \"high\"\n    effort: \"high\"\n",
            );
            appended.push("routing");
        }
        if !appended.is_empty() {
            fs::write(&cfg_path, content)?;
            report.updated_files.push(cfg_path);
            report
                .notes
                .push(format!("Migrated jujilin.yaml: added {}", appended.join(", ")));
        } else {
            report.preserved_files.push(cfg_path);
        }
    }

    // 4. Re-sync git policy if configured.
    if let Ok(cfg) = JujilinConfig::load_optional(root) {
        let (gi, lo) = git_policy::effective_patterns(&cfg.git);
        if !gi.is_empty() || !lo.is_empty() {
            let _ = git_policy::sync_git_policy(root, &cfg.git)?;
            report.notes.push("Re-synced git policy rules".to_string());
        }
    }

    // 5. Record installed CLI version marker.
    write_setup_meta(root, adapters)?;
    report
        .updated_files
        .push(state::state_root(root).join(SETUP_META_FILE));
    Ok(report)
}

fn entry_uses_jujilin_gate(entry: &serde_json::Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|item| {
                item.get("command")
                    .and_then(|c| c.as_str())
                    .is_some_and(|s| s.contains("jujilin gate"))
            })
        })
}

fn merge_claude_hooks(target: &mut serde_json::Value, starter: &serde_json::Value) {
    let Some(t_obj) = target.as_object_mut() else {
        return;
    };
    let hooks_entry = t_obj
        .entry("hooks".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let Some(t_hooks) = hooks_entry.as_object_mut() else {
        return;
    };
    let Some(s_hooks) = starter.get("hooks").and_then(|h| h.as_object()) else {
        return;
    };

    for (event, s_val) in s_hooks {
        let Some(s_arr) = s_val.as_array() else {
            continue;
        };
        let list = t_hooks
            .entry(event.clone())
            .or_insert_with(|| serde_json::json!([]));
        if let Some(arr) = list.as_array_mut() {
            arr.retain(|e| !entry_uses_jujilin_gate(e));
            arr.extend(s_arr.iter().cloned());
        } else {
            *list = serde_json::Value::Array(s_arr.clone());
        }
    }
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let core = clean.split('-').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

#[derive(Debug, Clone)]
pub struct ReleaseCheck {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
}

fn ps_escape_single_quoted(s: &str) -> String {
    s.replace('\'', "''")
}

fn fetch_url_text(url: &str) -> Result<String> {
    let out = if cfg!(target_os = "windows") {
        let url_esc = ps_escape_single_quoted(url);
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!(
                    "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; (Invoke-WebRequest -UseBasicParsing -TimeoutSec 15 -Uri '{url_esc}' -Headers @{{'User-Agent'='jujilin-updater'}}).Content"
                ),
            ])
            .output()
            .context("Failed to run powershell to check latest release")?
    } else {
        Command::new("curl")
            .args([
                "-fsSL",
                "--connect-timeout",
                "5",
                "--max-time",
                "15",
                "-H",
                "User-Agent: jujilin-updater",
                url,
            ])
            .output()
            .context("Failed to run curl to check latest release")?
    };

    if !out.status.success() {
        bail!(
            "Failed to fetch {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn download_url_to_file(url: &str, dst: &Path) -> Result<()> {
    let dst_str = dst.to_string_lossy().to_string();
    let out = if cfg!(target_os = "windows") {
        let url_esc = ps_escape_single_quoted(url);
        let dst_esc = ps_escape_single_quoted(&dst_str);
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!(
                    "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -UseBasicParsing -TimeoutSec 120 -Uri '{url_esc}' -OutFile '{dst_esc}'"
                ),
            ])
            .output()
            .context("Failed to download release via powershell")?
    } else {
        Command::new("curl")
            .args([
                "-fsSL",
                "--connect-timeout",
                "10",
                "--max-time",
                "120",
                "-o",
                &dst_str,
                url,
            ])
            .output()
            .context("Failed to download release via curl")?
    };
    if !out.status.success() {
        bail!(
            "Failed to download {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedReleaseCheck {
    pub checked_at_unix: u64,
    pub latest_version: String,
    pub release_url: String,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn env_is_truthy(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

pub fn update_check_disabled(cfg: &UpdatesConfig) -> bool {
    !cfg.auto_check || env_is_truthy("JUJILIN_NO_UPDATE_CHECK") || env_is_truthy("CI")
}

pub fn update_cache_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("JUJILIN_UPDATE_CACHE")
        && !explicit.trim().is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA")
            .map(|d| PathBuf::from(d).join("jujilin").join("update-check.json"))
    } else {
        std::env::var_os("HOME")
            .map(|d| PathBuf::from(d).join(".jujilin").join("update-check.json"))
    }
}

pub fn is_cache_fresh(entry: &CachedReleaseCheck, interval_hours: u64, now_unix: u64) -> bool {
    let max_age = interval_hours.saturating_mul(3600);
    now_unix.saturating_sub(entry.checked_at_unix) < max_age
}

pub fn read_cached_release(path: &Path) -> Option<CachedReleaseCheck> {
    state::read_optional_json(path).ok().flatten()
}

pub fn write_cached_release(path: &Path, entry: &CachedReleaseCheck) -> Result<()> {
    state::write_json(path, entry)
}

pub fn release_from_cache_path(path: &Path) -> Option<ReleaseCheck> {
    let cached = read_cached_release(path)?;
    let current = env!("CARGO_PKG_VERSION").to_string();
    let update_available = is_newer_version(&cached.latest_version, &current);
    Some(ReleaseCheck {
        current_version: current,
        latest_version: cached.latest_version,
        update_available,
        release_url: cached.release_url,
    })
}

pub fn check_latest_release_cached(cfg: &UpdatesConfig, force_refresh: bool) -> Option<ReleaseCheck> {
    if !force_refresh && update_check_disabled(cfg) {
        return None;
    }

    let cache_path = update_cache_path();
    let now = now_unix_secs();
    if !force_refresh
        && let Some(ref p) = cache_path
        && let Some(cached) = read_cached_release(p)
        && is_cache_fresh(&cached, cfg.check_interval_hours, now)
    {
        let current = env!("CARGO_PKG_VERSION").to_string();
        let update_available = is_newer_version(&cached.latest_version, &current);
        return Some(ReleaseCheck {
            current_version: current,
            latest_version: cached.latest_version,
            update_available,
            release_url: cached.release_url,
        });
    }

    let fresh = check_latest_release().ok()?;
    if let Some(ref p) = cache_path {
        let _ = write_cached_release(
            p,
            &CachedReleaseCheck {
                checked_at_unix: now,
                latest_version: fresh.latest_version.clone(),
                release_url: fresh.release_url.clone(),
            },
        );
    }
    Some(fresh)
}

/// Spawn a non-blocking background update check for interactive TUI sessions.
pub fn spawn_background_update_check(cfg: &UpdatesConfig) -> Option<Receiver<ReleaseCheck>> {
    if update_check_disabled(cfg) {
        return None;
    }
    let cfg_clone = cfg.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("jujilin-update-check".to_string())
        .spawn(move || {
            if let Some(rc) = check_latest_release_cached(&cfg_clone, false) {
                let _ = tx.send(rc);
            }
        })
        .ok()?;
    Some(rx)
}

/// Return a zero-network notice if the local cache already knows a newer version is available.
pub fn cached_update_notice(cfg: &UpdatesConfig) -> Option<String> {
    if update_check_disabled(cfg) {
        return None;
    }
    let path = update_cache_path()?;
    let rc = release_from_cache_path(&path)?;
    if rc.update_available {
        Some(format!(
            "notice: jujilin {} is available (current v{}). Run `jujilin update` to upgrade.",
            rc.latest_version, rc.current_version
        ))
    } else {
        None
    }
}

pub fn check_latest_release() -> Result<ReleaseCheck> {
    let url = format!("https://api.github.com/repos/{REPO_SLUG}/releases/latest");
    let raw = fetch_url_text(&url)?;
    let json: serde_json::Value =
        serde_json::from_str(&raw).context("Invalid JSON from GitHub Releases API")?;
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .context("Missing tag_name in GitHub release response")?
        .to_string();
    let release_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/OsqY/jujilin/releases")
        .to_string();
    let current = env!("CARGO_PKG_VERSION").to_string();
    let update_available = is_newer_version(&tag, &current);
    if let Some(p) = update_cache_path() {
        let _ = write_cached_release(
            &p,
            &CachedReleaseCheck {
                checked_at_unix: now_unix_secs(),
                latest_version: tag.clone(),
                release_url: release_url.clone(),
            },
        );
    }
    Ok(ReleaseCheck {
        current_version: current,
        latest_version: tag,
        update_available,
        release_url,
    })
}

fn platform_asset_name(tag: &str) -> Result<String> {
    if cfg!(target_os = "windows") && cfg!(target_arch = "x86_64") {
        Ok(format!("jujilin-{tag}-x86_64-pc-windows-msvc.zip"))
    } else if cfg!(target_os = "linux") && cfg!(target_arch = "x86_64") {
        Ok(format!("jujilin-{tag}-x86_64-unknown-linux-gnu.tar.gz"))
    } else if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
        Ok(format!("jujilin-{tag}-aarch64-apple-darwin.tar.gz"))
    } else {
        bail!("No prebuilt release binary for this OS/architecture; update via `cargo install --git https://github.com/{REPO_SLUG}.git --force`")
    }
}

fn sha256_file_hex(path: &Path) -> Result<String> {
    let bytes = fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

pub fn update_binary_from_github() -> Result<String> {
    let info = check_latest_release()?;
    if !info.update_available {
        return Ok(format!(
            "Already up to date (current v{}, latest {}).",
            info.current_version, info.latest_version
        ));
    }

    let asset = platform_asset_name(&info.latest_version)?;
    let tmp_dir = std::env::temp_dir().join(format!("jujilin-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir)?;

    let res = install_release_asset(&info, &asset, &tmp_dir);
    let _ = fs::remove_dir_all(&tmp_dir);
    res
}

fn install_release_asset(info: &ReleaseCheck, asset: &str, tmp_dir: &Path) -> Result<String> {
    let base = format!(
        "https://github.com/{REPO_SLUG}/releases/download/{}",
        info.latest_version
    );
    let archive_url = format!("{base}/{asset}");
    let sums_url = format!("{base}/SHA256SUMS.txt");

    let archive_path = tmp_dir.join(asset);
    download_url_to_file(&archive_url, &archive_path)?;

    // Verify SHA-256 when SHA256SUMS.txt is published.
    if let Ok(sums_text) = fetch_url_text(&sums_url) {
        let actual = sha256_file_hex(&archive_path)?;
        if let Some(line) = sums_text.lines().find(|l| l.contains(asset)) {
            let expected = line.split_whitespace().next().unwrap_or("");
            if !expected.is_empty() && !actual.eq_ignore_ascii_case(expected) {
                bail!("SHA-256 mismatch for {asset}: expected {expected}, got {actual}");
            }
        }
    }

    let extract_dir = tmp_dir.join("out");
    fs::create_dir_all(&extract_dir)?;
    let extract_ok = if asset.ends_with(".zip") {
        let archive_esc = ps_escape_single_quoted(&archive_path.to_string_lossy());
        let extract_esc = ps_escape_single_quoted(&extract_dir.to_string_lossy());
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!(
                    "Expand-Archive -Path '{archive_esc}' -DestinationPath '{extract_esc}' -Force"
                ),
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    } else {
        Command::new("tar")
            .args([
                "-xzf",
                &archive_path.to_string_lossy(),
                "-C",
                &extract_dir.to_string_lossy(),
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    if !extract_ok {
        bail!("Failed to extract {asset}");
    }

    let bin_name = if cfg!(target_os = "windows") {
        "jujilin.exe"
    } else {
        "jujilin"
    };
    let new_bin = extract_dir.join(bin_name);
    if !new_bin.exists() {
        bail!("Extracted archive did not contain {bin_name}");
    }

    let current_exe = std::env::current_exe().context("Failed to locate current executable")?;
    if cfg!(target_os = "windows") {
        let backup = current_exe.with_extension("exe.old");
        let _ = fs::remove_file(&backup);
        fs::rename(&current_exe, &backup)
            .with_context(|| format!("Failed to rename running exe {}", current_exe.display()))?;
        if let Err(err) = fs::copy(&new_bin, &current_exe) {
            let _ = fs::rename(&backup, &current_exe);
            return Err(err).with_context(|| {
                format!("Failed to copy new exe to {}", current_exe.display())
            });
        }
    } else {
        let staged = current_exe.with_extension("new");
        fs::copy(&new_bin, &staged)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&staged)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&staged, perms)?;
        }
        fs::rename(&staged, &current_exe)?;
    }

    Ok(format!(
        "Updated jujilin from v{} to {} at {}",
        info.current_version,
        info.latest_version,
        current_exe.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps_escape_single_quoted_doubles_apostrophes() {
        assert_eq!(
            ps_escape_single_quoted(r"C:\Users\O'Connor\Temp"),
            r"C:\Users\O''Connor\Temp"
        );
    }

    #[test]
    fn is_newer_version_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("v0.9.0", "0.8.0"));
        assert!(!is_newer_version("0.8.0", "v0.8.0"));
        assert!(is_newer_version("0.8.1-rc1", "0.8.0"));
        assert!(!is_newer_version("not-a-version", "0.8.0"));
    }

    #[test]
    fn merge_claude_hooks_preserves_custom_hooks_and_upgrades_jujilin() {
        let mut target = serde_json::json!({
            "hooks": {
                "PreToolUse": [
                    {
                        "matcher": "Bash",
                        "hooks": [{ "type": "command", "command": "echo custom" }]
                    },
                    {
                        "matcher": "Edit|Write|Bash",
                        "hooks": [{ "type": "command", "command": "jujilin gate pre-edit" }]
                    }
                ]
            }
        });
        let starter: serde_json::Value = serde_json::from_str(setup::CLAUDE_SETTINGS_JSON).unwrap();
        merge_claude_hooks(&mut target, &starter);

        let pre = target["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 2);
        assert!(pre.iter().any(|e| {
            e["hooks"][0]["command"].as_str() == Some("echo custom")
        }));
        assert!(pre.iter().any(|e| {
            e["hooks"][0]["command"].as_str() == Some("jujilin gate pre-edit --protocol claude")
        }));
        assert!(!pre.iter().any(|e| {
            e["hooks"][0]["command"].as_str() == Some("jujilin gate pre-edit")
        }));

        let stop = target["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(
            stop[0]["hooks"][0]["command"].as_str(),
            Some("jujilin gate post-edit --protocol claude")
        );
    }

    #[test]
    fn check_workspace_status_flags_claude_hooks_missing_protocol_flag() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::create_dir_all(root.join(".claude")).unwrap();
        fs::write(
            root.join(CONFIG_FILENAME),
            "language: \"auto\"\nrouting:\n  scoped_subtask:\n    model_tier: \"low\"\n",
        )
        .unwrap();
        fs::write(
            root.join(".claude/settings.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "hooks": {
                    "PreToolUse": [{
                        "matcher": "Edit|Write|Bash",
                        "hooks": [{ "type": "command", "command": "jujilin gate pre-edit" }]
                    }],
                    "Stop": [{
                        "hooks": [{ "type": "command", "command": "jujilin gate post-edit" }]
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        write_setup_meta(root, vec!["claude".to_string()]).unwrap();

        let status = check_workspace_status(root);
        assert!(status.configured);
        assert!(status.needs_update);
        assert!(
            status.reasons.iter().any(|r| r.contains("--protocol claude")),
            "expected --protocol claude drift reason, got {:?}",
            status.reasons
        );

        upgrade_workspace(root, false).unwrap();
        let after = check_workspace_status(root);
        assert!(!after.needs_update, "unexpected drift after upgrade: {:?}", after.reasons);
    }
}
