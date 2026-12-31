use std::fs;
use std::path::Path;
use std::process::Command;

use crate::branding;
use crate::cli::Stage;
use crate::config::{CONFIG_FILENAME, JujilinConfig};
use crate::schema;
use crate::state::{self, Dossier, Scope};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
}

impl CheckStatus {
    pub fn label(self) -> &'static str {
        match self {
            CheckStatus::Ok => "OK",
            CheckStatus::Warn => "WARN",
            CheckStatus::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DoctorCheck {
    pub name: String,
    pub status: CheckStatus,
    pub detail: String,
}

fn check_git(root: &Path) -> DoctorCheck {
    let git_ok = Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !git_ok {
        return DoctorCheck {
            name: "git".to_string(),
            status: CheckStatus::Warn,
            detail: "git binary not found; real git diff capture will be empty.".to_string(),
        };
    }

    let in_repo = root.join(".git").exists()
        || Command::new("git")
            .args(["-C", &root.to_string_lossy(), "rev-parse", "--is-inside-work-tree"])
            .output()
            .is_ok_and(|o| o.status.success());

    if in_repo {
        DoctorCheck {
            name: "git".to_string(),
            status: CheckStatus::Ok,
            detail: "git available and workspace is a git repository.".to_string(),
        }
    } else {
        DoctorCheck {
            name: "git".to_string(),
            status: CheckStatus::Warn,
            detail: "workspace is not a git repo; git diffs will be empty until initialized.".to_string(),
        }
    }
}

fn check_hooks(root: &Path) -> DoctorCheck {
    let candidates = [
        root.join(".agents/hooks.json"),
        root.join(".claude/settings.json"),
    ];
    let present: Vec<_> = candidates.into_iter().filter(|p| p.exists()).collect();
    if present.is_empty() {
        return DoctorCheck {
            name: "hooks".to_string(),
            status: CheckStatus::Warn,
            detail: "no .agents/hooks.json or .claude/settings.json found; run `jujilin setup` to install gates.".to_string(),
        };
    }

    let mut details = Vec::new();
    let mut worst = CheckStatus::Ok;
    for path in present {
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                worst = CheckStatus::Fail;
                details.push(format!("{}: unreadable ({e})", path.display()));
                continue;
            }
        };
        if serde_json::from_str::<serde_json::Value>(&raw).is_err() {
            worst = CheckStatus::Fail;
            details.push(format!("{}: invalid JSON", path.display()));
            continue;
        }
        if raw.contains("jujilin gate") {
            details.push(format!("{} wired to jujilin gate", path.file_name().and_then(|n| n.to_str()).unwrap_or("hooks")));
        } else {
            if worst == CheckStatus::Ok {
                worst = CheckStatus::Warn;
            }
            details.push(format!("{}: valid JSON but missing `jujilin gate` command", path.display()));
        }
    }

    DoctorCheck {
        name: "hooks".to_string(),
        status: worst,
        detail: details.join("; "),
    }
}

/// Run workspace diagnostics across config, git, branding, external repos, hooks, and active run.
pub fn run_doctor(root: &Path) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();

    // 1. Git
    checks.push(check_git(root));

    // 2. jujilin.yaml
    let config_path = root.join(CONFIG_FILENAME);
    let config = if !config_path.exists() {
        checks.push(DoctorCheck {
            name: "config".to_string(),
            status: CheckStatus::Warn,
            detail: format!("{CONFIG_FILENAME} not found (using defaults). Run `jujilin setup` to create one."),
        });
        None
    } else {
        match JujilinConfig::load_optional(root) {
            Ok(cfg) => {
                checks.push(DoctorCheck {
                    name: "config".to_string(),
                    status: CheckStatus::Ok,
                    detail: format!(
                        "loaded {CONFIG_FILENAME} (modules: {}, global external repos: {})",
                        cfg.modules.len(),
                        cfg.external_projects.len()
                    ),
                });
                Some(cfg)
            }
            Err(e) => {
                checks.push(DoctorCheck {
                    name: "config".to_string(),
                    status: CheckStatus::Fail,
                    detail: format!("{e:#}"),
                });
                None
            }
        }
    };

    // 3. Branding (optional)
    if let Some(cfg) = config.as_ref()
        && cfg.branding.is_some()
    {
        match branding::resolve_branding(root, cfg.branding.as_ref(), None, None) {
            Ok(b) => checks.push(DoctorCheck {
                name: "branding".to_string(),
                status: CheckStatus::Ok,
                detail: format!("resolved {} (primary={}, accent={})", b.source, b.primary, b.accent),
            }),
            Err(e) => checks.push(DoctorCheck {
                name: "branding".to_string(),
                status: CheckStatus::Fail,
                detail: format!("{e:#}"),
            }),
        }
    } else {
        checks.push(DoctorCheck {
            name: "branding".to_string(),
            status: CheckStatus::Ok,
            detail: "not configured (optional; default neutral palette will be used).".to_string(),
        });
    }

    // 4. External projects (from config + active run scope)
    let mut missing_ext = Vec::new();
    let mut checked_ext = 0usize;
    if let Some(cfg) = config.as_ref() {
        for spec in &cfg.external_projects {
            checked_ext += 1;
            let p = Path::new(&spec.path);
            let full = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
            if !full.exists() {
                missing_ext.push(format!("{} ({})", spec.name, full.display()));
            }
        }
        for (mname, mcfg) in &cfg.modules {
            for spec in &mcfg.external_projects {
                checked_ext += 1;
                let p = Path::new(&spec.path);
                let full = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
                if !full.exists() {
                    missing_ext.push(format!("{mname}/{} ({})", spec.name, full.display()));
                }
            }
        }
    }

    let active_run = state::read_active_run(root).ok().flatten();
    if let Some(ref run_id) = active_run {
        let rdir = state::run_dir(root, run_id);
        if let Ok(scope) = state::read_json::<Scope>(&rdir.join("scope.json")) {
            for ext in &scope.external_projects {
                checked_ext += 1;
                if !Path::new(&ext.path).exists() {
                    missing_ext.push(format!("run:{run_id}/{} ({})", ext.name, ext.path));
                }
            }
        }
    }

    if missing_ext.is_empty() {
        checks.push(DoctorCheck {
            name: "external_projects".to_string(),
            status: CheckStatus::Ok,
            detail: if checked_ext == 0 {
                "no external projects declared yet.".to_string()
            } else {
                format!("all {checked_ext} external project path(s) exist.")
            },
        });
    } else {
        checks.push(DoctorCheck {
            name: "external_projects".to_string(),
            status: CheckStatus::Fail,
            detail: format!("missing path(s): {}", missing_ext.join(", ")),
        });
    }

    // 5. Hooks
    checks.push(check_hooks(root));

    // 5a. Setup version / hook drift check
    let sync = crate::updater::check_workspace_status(root);
    if sync.configured {
        if sync.needs_update {
            checks.push(DoctorCheck {
                name: "setup_version".to_string(),
                status: CheckStatus::Warn,
                detail: format!(
                    "{} — run `jujilin update --workspace-only` (or press `u` in `jujilin tui`)",
                    sync.reasons.join("; ")
                ),
            });
        } else {
            checks.push(DoctorCheck {
                name: "setup_version".to_string(),
                status: CheckStatus::Ok,
                detail: format!("hooks, skill & config match v{}", sync.current_version),
            });
        }
    }

    // 5a2. Cached CLI binary update check (zero network)
    let updates_cfg = config.as_ref().map(|c| &c.updates).cloned().unwrap_or_default();
    if let Some(notice) = crate::updater::cached_update_notice(&updates_cfg) {
        checks.push(DoctorCheck {
            name: "cli_version".to_string(),
            status: CheckStatus::Warn,
            detail: notice,
        });
    } else {
        checks.push(DoctorCheck {
            name: "cli_version".to_string(),
            status: CheckStatus::Ok,
            detail: format!("jujilin v{}", env!("CARGO_PKG_VERSION")),
        });
    }

    // 5b. Optional configured database CLIs / env vars
    if let Some(cfg) = config.as_ref()
        && !cfg.databases.is_empty()
    {
        let mut db_notes = Vec::new();
        let mut db_status = CheckStatus::Ok;
        for db in &cfg.databases {
            if let Some(bin) = crate::db::cli_binary_for_engine(&db.engine) {
                let finder = if cfg!(target_os = "windows") {
                    "where"
                } else {
                    "which"
                };
                let has_bin = Command::new(finder)
                    .arg(bin)
                    .output()
                    .is_ok_and(|o| o.status.success());
                if !has_bin {
                    db_status = CheckStatus::Warn;
                    db_notes.push(format!("{}: `{bin}` not on PATH", db.name));
                }
            } else {
                db_status = CheckStatus::Warn;
                db_notes.push(format!("{}: unsupported engine '{}'", db.name, db.engine));
            }
            if let Some(env_name) = db.dsn_env.as_deref()
                && std::env::var(env_name).is_err()
            {
                db_status = CheckStatus::Warn;
                db_notes.push(format!("{}: env `{env_name}` not set", db.name));
            }
        }
        checks.push(DoctorCheck {
            name: "databases".to_string(),
            status: db_status,
            detail: if db_notes.is_empty() {
                format!("{} database target(s) ready.", cfg.databases.len())
            } else {
                db_notes.join("; ")
            },
        });
    }

    // 5c. Optional git policy (local_only / gitignore)
    if let Some(cfg) = config.as_ref() {
        let (gi, lo) = crate::git_policy::effective_patterns(&cfg.git);
        if !gi.is_empty() || !lo.is_empty() {
            let tracked = crate::git_policy::find_tracked_matches(root, &lo);
            let exclude_ok = lo.is_empty() || crate::git_policy::has_exclude_block(root);
            if !tracked.is_empty() {
                checks.push(DoctorCheck {
                    name: "git_policy".to_string(),
                    status: CheckStatus::Warn,
                    detail: format!(
                        "local_only path(s) already tracked by git: {}",
                        tracked.join(", ")
                    ),
                });
            } else if !exclude_ok {
                checks.push(DoctorCheck {
                    name: "git_policy".to_string(),
                    status: CheckStatus::Warn,
                    detail: "git.local_only configured; run `jujilin git sync` to update .git/info/exclude.".to_string(),
                });
            } else {
                checks.push(DoctorCheck {
                    name: "git_policy".to_string(),
                    status: CheckStatus::Ok,
                    detail: format!(
                        "synced (gitignore: {}, local_only: {})",
                        gi.len(),
                        lo.len()
                    ),
                });
            }
        }
    }

    // 6. Active run
    match active_run {
        Some(run_id) => {
            let rdir = state::run_dir(root, &run_id);
            match (
                state::read_json::<Scope>(&rdir.join("scope.json")),
                state::read_json::<Dossier>(&rdir.join("dossier.json")),
            ) {
                (Ok(scope), Ok(dossier)) => {
                    let pre_errs = schema::validate_dossier(&scope, &dossier, Stage::PreEdit);
                    checks.push(DoctorCheck {
                        name: "active_run".to_string(),
                        status: CheckStatus::Ok,
                        detail: format!(
                            "'{run_id}' (stage={}, pre-edit: {})",
                            dossier.stage,
                            if pre_errs.is_empty() {
                                "VALID".to_string()
                            } else {
                                format!("{} issue(s)", pre_errs.len())
                            }
                        ),
                    });
                }
                _ => checks.push(DoctorCheck {
                    name: "active_run".to_string(),
                    status: CheckStatus::Warn,
                    detail: format!("active run '{run_id}' is missing or has unreadable scope/dossier JSON."),
                }),
            }
        }
        None => checks.push(DoctorCheck {
            name: "active_run".to_string(),
            status: CheckStatus::Ok,
            detail: "no active run (start one with `jujilin init`).".to_string(),
        }),
    }

    checks
}
