use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;
use jujilin::cli::{
    AuditAction, CacheAction, CheckpointAction, CiAction, Cli, Commands, DbAction, GateCommand,
    GitAction, MemoryAction, RecordAction, ScopeAction, SnapshotAction, Stage, WorktreeAction,
};
use jujilin::config::{
    CONFIG_FILENAME, DatabaseConfig, DatabasePermissions, JujilinConfig, find_project_root,
};
use jujilin::state::{
    Approval, Dossier, EdgeCase, EvidenceItem, ExternalImpact, ExternalProjectEntry, RenderMeta,
    Scope, WorkflowStep, compute_run_hash, resolve_external_spec,
};
use jujilin::{
    audit, branding, brief, cache, checkpoint, ci, db, diff, doctor, gate, git_policy, i18n,
    installer, mcp, memory, portal, renderer, risk, scanner, schema, setup, state, tui, updater,
    verify, worktree,
};

fn main() {
    // Windows defaults to a 1 MB main-thread stack, which debug builds of large clap enums can overflow.
    let builder = std::thread::Builder::new()
        .name("jujilin-main".to_string())
        .stack_size(8 * 1024 * 1024);
    let handle = builder
        .spawn(real_main)
        .expect("failed to spawn main thread");
    match handle.join() {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(e) => std::panic::resume_unwind(e),
    }
}

fn real_main() -> i32 {
    // Double-clicking jujilin.exe in Windows Explorer launches an interactive self-installer.
    if std::env::args_os().len() == 1 && installer::launched_from_explorer() {
        return installer::run_interactive_explorer_installer();
    }

    let cli = Cli::parse();

    // Hook gates emit JSON (exit 0) for Antigravity, or exit 2 + stderr for Claude Code.
    if let Commands::Gate { hook } = cli.command {
        return match hook {
            GateCommand::PreEdit { protocol } => gate::run_pre_edit_hook(protocol),
            GateCommand::PostEdit { protocol } => gate::run_post_edit_hook(protocol),
        };
    }

    if let Err(err) = run(cli) {
        eprintln!("error: {err:#}");
        return 1;
    }
    0
}

fn maybe_print_update_notice(root: &Path) {
    if let Ok(cfg) = JujilinConfig::load_optional(root)
        && let Some(notice) = updater::cached_update_notice(&cfg.updates)
    {
        eprintln!("{notice}");
    }
}

fn resolve_dir(dir: Option<PathBuf>) -> Result<PathBuf> {
    let base = match dir {
        Some(p) => p,
        None => std::env::current_dir().context("Failed to read current directory")?,
    };
    Ok(find_project_root(&base))
}

fn resolve_run_id(root: &Path, explicit: Option<String>) -> Result<String> {
    if let Some(id) = explicit {
        return Ok(id);
    }
    state::read_active_run(root)?
        .context("No active run found. Run `jujilin init --task <id> --title \"...\"` first or pass --run <id>.")
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Commands::Setup {
            dir,
            adapter,
            local_only,
            force,
        } => {
            let root = match dir {
                Some(p) => p,
                None => std::env::current_dir().context("Failed to read current directory")?,
            };
            let report = setup::run_setup(&root, adapter, local_only, force)?;
            println!("jujilin setup complete in {}", root.display());
            for created in report.created {
                println!("  + {}", created.display());
            }
            for skipped in report.skipped {
                println!("  = {} (already exists; use --force to overwrite)", skipped.display());
            }
            if local_only {
                println!("  * local-only mode enabled (.git/info/exclude updated; .gitignore untouched)");
            }
            Ok(())
        }

        Commands::Init {
            task,
            title,
            modules,
            symbols,
            external_repos,
            lang,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let config = JujilinConfig::load_optional(&root)?;

            let mut ext_map = std::collections::BTreeMap::<String, ExternalProjectEntry>::new();
            let mut merged_symbols = symbols.clone();

            // Global external projects from config.
            for spec in &config.external_projects {
                let resolved = resolve_external_path(&root, &spec.path);
                ext_map.insert(
                    spec.name.clone(),
                    ExternalProjectEntry {
                        name: spec.name.clone(),
                        path: resolved.to_string_lossy().to_string(),
                        role: spec.role.clone(),
                        coupling: spec.coupling.clone(),
                        source: "config:global".to_string(),
                    },
                );
            }

            // Module-scoped external projects and entities.
            for mod_name in &modules {
                if let Some(module) = config.modules.get(mod_name) {
                    for ent in &module.entities {
                        if !merged_symbols.contains(ent) {
                            merged_symbols.push(ent.clone());
                        }
                    }
                    for spec in &module.external_projects {
                        let resolved = resolve_external_path(&root, &spec.path);
                        ext_map.insert(
                            spec.name.clone(),
                            ExternalProjectEntry {
                                name: spec.name.clone(),
                                path: resolved.to_string_lossy().to_string(),
                                role: spec.role.clone(),
                                coupling: spec.coupling.clone(),
                                source: format!("config:module:{mod_name}"),
                            },
                        );
                    }
                } else {
                    eprintln!("warning: module '{mod_name}' not found in {CONFIG_FILENAME}");
                }
            }

            // Ad-hoc external repos from CLI.
            for raw in &external_repos {
                let mut entry = resolve_external_spec(raw, &root)?;
                entry.source = "cli:ad-hoc".to_string();
                ext_map.insert(entry.name.clone(), entry);
            }

            let external_projects: Vec<ExternalProjectEntry> = ext_map.into_values().collect();
            let run_dir = state::run_dir(&root, &task);
            fs::create_dir_all(&run_dir)
                .with_context(|| format!("Failed to create run directory {}", run_dir.display()))?;

            let scope = Scope {
                task_id: task.clone(),
                title: title.clone(),
                project_name: config.display_project_name(&root),
                primary_repo: root.to_string_lossy().to_string(),
                modules,
                symbols: merged_symbols,
                external_projects,
                created_at: chrono::Utc::now().to_rfc3339(),
            };

            let mut dossier = Dossier::starter(&scope);
            if let Some(l) = lang {
                dossier.language = l;
            }
            state::write_json(&run_dir.join("scope.json"), &scope)?;
            state::write_json(&run_dir.join("dossier.json"), &dossier)?;
            state::write_active_run(&root, &task)?;

            let hash = compute_run_hash(&scope, &dossier)?;
            println!("Initialized run '{task}' ({title})");
            println!("  run dir:  {}", run_dir.display());
            println!("  dossier:  {}", run_dir.join("dossier.json").display());
            println!("  ext repos: {}", scope.external_projects.len());
            println!("  hash:     {}", &hash[..12]);
            Ok(())
        }

        Commands::Scope { action } => match action {
            ScopeAction::AddRepo {
                spec,
                role,
                couplings,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let mut scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;

                let mut entry = resolve_external_spec(&spec, &root)?;
                if let Some(r) = role {
                    entry.role = r;
                }
                if !couplings.is_empty() {
                    entry.coupling = couplings.clone();
                }

                let repo_name = entry.name.clone();
                if let Some(existing) = scope
                    .external_projects
                    .iter_mut()
                    .find(|e| e.name == repo_name)
                {
                    *existing = entry;
                } else {
                    scope.external_projects.push(entry);
                }

                if !dossier
                    .external_impacts
                    .iter()
                    .any(|i| i.project == repo_name)
                {
                    dossier.external_impacts.push(ExternalImpact {
                        project: repo_name.clone(),
                        checked: false,
                        coupling: if couplings.is_empty() {
                            "TBD".to_string()
                        } else {
                            couplings.join(", ")
                        },
                        risk: "UNKNOWN".to_string(),
                        analysis: String::new(),
                        references: Vec::new(),
                        action_required: String::new(),
                    });
                }

                state::write_json(&run_dir.join("scope.json"), &scope)?;
                state::write_json(&run_dir.join("dossier.json"), &dossier)?;
                let hash = compute_run_hash(&scope, &dossier)?;
                println!(
                    "Added external repo '{repo_name}' to run '{run_id}' (new hash: {}; prior approval invalidated)",
                    &hash[..12]
                );
                Ok(())
            }
            ScopeAction::AddSymbol { symbol, run, dir } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let mut scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                if !scope.symbols.contains(&symbol) {
                    scope.symbols.push(symbol.clone());
                    state::write_json(&run_dir.join("scope.json"), &scope)?;
                }
                println!("Tracked symbol '{symbol}' in run '{run_id}' ({} total)", scope.symbols.len());
                Ok(())
            }
        },

        Commands::Runs { dir } => {
            let root = resolve_dir(dir)?;
            let active = state::read_active_run(&root)?;
            let ids = state::list_runs(&root)?;
            if ids.is_empty() {
                println!("No runs found in {}", state::state_root(&root).join("runs").display());
                return Ok(());
            }
            for id in ids {
                let rdir = state::run_dir(&root, &id);
                let marker = if active.as_deref() == Some(id.as_str()) {
                    "*"
                } else {
                    " "
                };
                let scope = state::read_optional_json::<Scope>(&rdir.join("scope.json"))?;
                let dossier = state::read_optional_json::<Dossier>(&rdir.join("dossier.json"))?;
                let approval = state::read_optional_json::<Approval>(&rdir.join("approval.json"))?;
                let (title, ext_n) = scope
                    .as_ref()
                    .map(|s| (s.title.as_str(), s.external_projects.len()))
                    .unwrap_or(("", 0));
                let (stage, risk) = dossier
                    .as_ref()
                    .map(|d| (d.stage.as_str(), d.risk_level.as_str()))
                    .unwrap_or(("?", "?"));
                let app_lbl = match (scope.as_ref(), dossier.as_ref(), approval.as_ref()) {
                    (Some(s), Some(d), Some(a)) => {
                        let h = compute_run_hash(s, d).unwrap_or_default();
                        if a.dossier_sha256 == h {
                            "APPROVED"
                        } else {
                            "STALE"
                        }
                    }
                    _ => "PENDING",
                };
                println!("{marker} {id:<20} [{stage:<8}] [{risk:<8}] [{app_lbl:<8}] ext={ext_n}  {title}");
            }
            Ok(())
        }

        Commands::Use { task, dir } => {
            let root = resolve_dir(dir)?;
            let rdir = state::run_dir(&root, &task);
            if !rdir.join("scope.json").exists() {
                bail!("Run '{task}' does not exist in {}", rdir.display());
            }
            state::write_active_run(&root, &task)?;
            println!("Active run switched to '{task}'");
            Ok(())
        }

        Commands::Brief {
            run,
            repo,
            all,
            out,
            lang: cli_lang,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let config = JujilinConfig::load_optional(&root)?;
            let run_id = resolve_run_id(&root, run)?;
            let run_dir = state::run_dir(&root, &run_id);
            let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
            let dossier_opt = state::read_optional_json::<Dossier>(&run_dir.join("dossier.json"))?;
            let sample = format!(
                "{} {}",
                scope.title,
                dossier_opt
                    .as_ref()
                    .map(|d| d.problem.description.as_str())
                    .unwrap_or("")
            );
            let lang = i18n::resolve_lang(
                cli_lang.as_deref(),
                dossier_opt.as_ref().map(|d| d.language.as_str()),
                Some(&config.language),
                &sample,
            );
            let blast_path = run_dir.join("blast-radius.json");
            let blast = if blast_path.exists() {
                Some(state::read_json(&blast_path)?)
            } else {
                None
            };

            if all {
                let briefs_dir = run_dir.join("briefs");
                fs::create_dir_all(&briefs_dir)?;
                let mut repos = vec!["primary".to_string()];
                for ext in &scope.external_projects {
                    repos.push(ext.name.clone());
                }
                for name in repos {
                    let mut md = brief::build_repo_brief_with_options(
                        &scope,
                        blast.as_ref(),
                        &name,
                        lang,
                        &config.routing,
                    );
                    let guidelines = config.resolve_guidelines(&scope);
                    brief::append_guidelines_section(&mut md, &guidelines, lang);
                    let memories = memory::query_memory(
                        &root,
                        &scope.symbols,
                        &[],
                        &scope.modules,
                        Some(&run_id),
                        5,
                    )
                    .unwrap_or_default();
                    brief::append_memory_section(&mut md, &memories);
                    let path = briefs_dir.join(format!("{name}.md"));
                    fs::write(&path, md)?;
                    println!("  + {}", path.display());
                }
                let db_path = run_dir.join("db-objects.json");
                if db_path.exists() {
                    let live_db: db::LiveDbReport = state::read_json(&db_path)?;
                    let md = brief::build_database_brief_with_options(
                        &scope,
                        &live_db,
                        lang,
                        &config.routing,
                    );
                    let path = briefs_dir.join("database.md");
                    fs::write(&path, md)?;
                    println!("  + {}", path.display());
                }
                return Ok(());
            }

            let target = repo.unwrap_or_else(|| "primary".to_string());
            let mut md = brief::build_repo_brief_with_options(
                &scope,
                blast.as_ref(),
                &target,
                lang,
                &config.routing,
            );
            let guidelines = config.resolve_guidelines(&scope);
            brief::append_guidelines_section(&mut md, &guidelines, lang);
            if let Some(p) = out {
                if let Some(parent) = p.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&p, &md)?;
                println!("Wrote brief for '{target}' to {}", p.display());
            } else {
                print!("{md}");
            }
            Ok(())
        }

        Commands::Snapshot { action } => match action {
            SnapshotAction::Before {
                name,
                cmd,
                repo,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let (rec, _) = verify::capture_snapshot(
                    &root,
                    &run_id,
                    "before",
                    &name,
                    &cmd,
                    repo.as_deref(),
                )?;
                println!(
                    "Captured BEFORE snapshot '{name}' (exit={}, json={})",
                    rec.exit_code, rec.is_json
                );
                Ok(())
            }
            SnapshotAction::After {
                name,
                cmd,
                repo,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let (rec, diff_opt) = verify::capture_snapshot(
                    &root,
                    &run_id,
                    "after",
                    &name,
                    &cmd,
                    repo.as_deref(),
                )?;
                println!(
                    "Captured AFTER snapshot '{name}' (exit={}, json={})",
                    rec.exit_code, rec.is_json
                );
                if let Some(d) = diff_opt {
                    println!(
                        "  diff: {}",
                        if d.changed { "CHANGED" } else { "UNCHANGED" }
                    );
                }
                Ok(())
            }
            SnapshotAction::Diff { name, run, dir } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let d = verify::compute_and_save_snapshot_diff(&root, &run_id, &name)?;
                println!(
                    "Snapshot '{name}': {} (before exit={}, after exit={})",
                    if d.changed { "CHANGED" } else { "UNCHANGED" },
                    d.before_exit_code,
                    d.after_exit_code
                );
                for line in &d.diff_lines {
                    let prefix = match line.kind.as_str() {
                        "add" => "+",
                        "del" => "-",
                        _ => " ",
                    };
                    println!("{prefix}{}", line.text);
                }
                Ok(())
            }
        },

        Commands::Verify {
            run,
            commands,
            smart,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let config = JujilinConfig::load_optional(&root)?;
            let run_id = resolve_run_id(&root, run)?;
            let mut all_cmds = if smart {
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let diffs = diff::collect_diffs(&scope)?;
                let (mods, smart_cmds) = verify::select_smart_commands(&config, &diffs);
                if !mods.is_empty() {
                    println!("Smart verify matched module(s): {}", mods.join(", "));
                }
                smart_cmds
            } else {
                config.verification.commands.clone()
            };
            for c in commands {
                if !all_cmds.contains(&c) {
                    all_cmds.push(c);
                }
            }
            let record = verify::run_verify(&root, &run_id, &all_cmds)?;
            println!(
                "Verification {} ({} command(s), diff sha: {})",
                if record.all_passed { "PASSED" } else { "FAILED" },
                record.results.len(),
                &record.diff_sha256[..record.diff_sha256.len().min(12)]
            );
            for r in &record.results {
                println!(
                    "  [exit={} | {}ms] {}",
                    r.exit_code, r.duration_ms, r.command
                );
            }
            if !record.all_passed {
                bail!("One or more verification commands failed.");
            }
            Ok(())
        }

        Commands::Scan {
            run,
            symbols,
            max_per_file,
            max_total,
            regex,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let run_id = resolve_run_id(&root, run)?;
            let run_dir = state::run_dir(&root, &run_id);
            let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;

            let mut all_symbols = scope.symbols.clone();
            for sym in symbols {
                if !all_symbols.contains(&sym) {
                    all_symbols.push(sym);
                }
            }

            if all_symbols.is_empty() {
                bail!(
                    "No symbols configured to scan. Pass --symbol <pattern> or add entities in jujilin.yaml."
                );
            }

            let report = scanner::scan_scope(&scope, &all_symbols, max_per_file, max_total, regex)?;
            state::write_json(&run_dir.join("blast-radius.json"), &report)?;

            println!(
                "Scanned {} repo(s) for {} pattern(s): {} match(es), {} SQL finding(s), {} contract finding(s), {} call-graph edge(s) [cache: {} hit / {} miss]{}",
                report.repos_scanned,
                report.symbols.len(),
                report.total_matches,
                report.sql_findings.len(),
                report.contract_findings.len(),
                report.call_graph.len(),
                report.cache_hits,
                report.cache_misses,
                if report.truncated { " (truncated)" } else { "" }
            );
            for warn in &report.warnings {
                eprintln!("warning: {warn}");
            }
            println!("  saved: {}", run_dir.join("blast-radius.json").display());
            Ok(())
        }

        Commands::Validate { run, stage, dir } => {
            let root = resolve_dir(dir)?;
            let run_id = resolve_run_id(&root, run)?;
            let run_dir = state::run_dir(&root, &run_id);
            let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
            let dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;

            let errors = schema::validate_dossier(&scope, &dossier, stage);
            if errors.is_empty() {
                let hash = compute_run_hash(&scope, &dossier)?;
                println!(
                    "OK: run '{}' is valid for stage '{}' (sha: {})",
                    run_id,
                    stage.as_str(),
                    &hash[..12]
                );
                Ok(())
            } else {
                eprintln!(
                    "Validation failed for run '{}' (stage '{}'):",
                    run_id,
                    stage.as_str()
                );
                for err in &errors {
                    eprintln!("  - {err}");
                }
                bail!("{} validation error(s)", errors.len());
            }
        }

        Commands::Render {
            run,
            stage,
            logo,
            favicon,
            out,
            lang: cli_lang,
            theme: cli_theme,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let config = JujilinConfig::load_optional(&root)?;
            let run_id = resolve_run_id(&root, run)?;
            let run_dir = state::run_dir(&root, &run_id);
            let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
            let dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
            let blast_path = run_dir.join("blast-radius.json");
            let blast = if blast_path.exists() {
                Some(state::read_json(&blast_path)?)
            } else {
                None
            };

            let resolved_branding = branding::resolve_branding(
                &root,
                config.branding.as_ref(),
                logo.as_deref(),
                favicon.as_deref(),
            )?;

            let diff_bundle = diff::collect_diffs(&scope)?;
            let dossier_hash = compute_run_hash(&scope, &dossier)?;
            let approval = state::read_optional_json::<Approval>(&run_dir.join("approval.json"))?;
            let snapshots = verify::load_snapshot_diffs(&root, &run_id);
            let db_path = run_dir.join("db-objects.json");
            let live_db: Option<db::LiveDbReport> = if db_path.exists() {
                Some(state::read_json(&db_path)?)
            } else {
                None
            };
            let audit_report: Option<audit::AuditReport> =
                state::read_optional_json(&run_dir.join("audit.json"))?;

            let sample = format!("{} {}", scope.title, dossier.problem.description);
            let lang = i18n::resolve_lang(
                cli_lang.as_deref(),
                Some(&dossier.language),
                Some(&config.language),
                &sample,
            );
            let theme = i18n::resolve_theme(cli_theme.as_deref(), config.branding.as_ref());

            let guidelines = config.resolve_guidelines(&scope);
            let dry_run: Option<db::DbDryRunReport> =
                state::read_optional_json(&run_dir.join("db-dry-run.json"))?;
            let memories = memory::query_memory(
                &root,
                &scope.symbols,
                &dossier.proposed_fix.files_to_modify,
                &scope.modules,
                Some(&run_id),
                5,
            )
            .unwrap_or_default();
            let html = renderer::render_html_with_extras(
                &renderer::RenderContext {
                    scope: &scope,
                    dossier: &dossier,
                    blast: blast.as_ref(),
                    live_db: live_db.as_ref(),
                    audit: audit_report.as_ref(),
                    diffs: &diff_bundle,
                    snapshots: &snapshots,
                    branding: &resolved_branding,
                    stage,
                    dossier_sha: &dossier_hash,
                    approval: approval.as_ref(),
                    config_project_name: &config.display_project_name(&root),
                    guidelines: &guidelines,
                    lang,
                    theme,
                },
                dry_run.as_ref(),
                &memories,
            );

            let out_path = out.unwrap_or_else(|| match stage {
                Stage::PreEdit => run_dir.join("01-pre-edit-review.html"),
                Stage::Final => run_dir.join("02-final-verification.html"),
            });
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&out_path, html)
                .with_context(|| format!("Failed to write HTML report {}", out_path.display()))?;

            let mut meta = state::read_optional_json::<RenderMeta>(&run_dir.join("render-meta.json"))?
                .unwrap_or_default();
            let now = chrono::Utc::now().to_rfc3339();
            match stage {
                Stage::PreEdit => {
                    meta.pre_edit_html = Some(out_path.to_string_lossy().to_string());
                    meta.pre_edit_sha = Some(dossier_hash.clone());
                    meta.pre_edit_rendered_at = Some(now);
                }
                Stage::Final => {
                    meta.final_html = Some(out_path.to_string_lossy().to_string());
                    meta.final_sha = Some(dossier_hash.clone());
                    meta.final_diff_sha = Some(diff_bundle.diff_sha256.clone());
                    meta.final_rendered_at = Some(now);
                }
            }
            state::write_json(&run_dir.join("render-meta.json"), &meta)?;

            println!("Rendered {} report:", stage.as_str());
            println!("  file:     {}", out_path.display());
            println!("  sha:      {}", &dossier_hash[..12]);
            println!(
                "  branding: {} (primary={}, accent={})",
                resolved_branding.source,
                resolved_branding.primary,
                resolved_branding.accent
            );
            println!(
                "  diffs:    {} file(s) (+{} / -{})",
                diff_bundle.files.len(),
                diff_bundle.total_additions,
                diff_bundle.total_deletions
            );
            maybe_print_update_notice(&root);
            Ok(())
        }

        Commands::Approve {
            run,
            sha,
            by,
            note,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let run_id = resolve_run_id(&root, run)?;
            let run_dir = state::run_dir(&root, &run_id);
            let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
            let dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;

            let errors = schema::validate_dossier(&scope, &dossier, Stage::PreEdit);
            if !errors.is_empty() {
                eprintln!("Cannot approve run '{run_id}': pre-edit validation failed:");
                for err in &errors {
                    eprintln!("  - {err}");
                }
                bail!("Fix validation errors before approving.");
            }

            let actual_hash = compute_run_hash(&scope, &dossier)?;
            if let Some(expected) = sha {
                let expected = expected.trim().to_lowercase();
                if expected.len() < 8 || !actual_hash.starts_with(&expected) {
                    bail!(
                        "SHA mismatch: expected '{expected}', current dossier hash is '{}'. Re-render and inspect the latest HTML report before approving.",
                        &actual_hash[..12]
                    );
                }
            }

            let approval = Approval {
                task_id: run_id.clone(),
                dossier_sha256: actual_hash.clone(),
                approved_by: by.unwrap_or_else(|| "human".to_string()),
                approved_at: chrono::Utc::now().to_rfc3339(),
                note: note.unwrap_or_default(),
            };
            state::write_json(&run_dir.join("approval.json"), &approval)?;
            let _ = memory::index_run(&root, &run_id);

            println!("Approved run '{run_id}' (sha: {})", &actual_hash[..12]);
            println!("  by: {}", approval.approved_by);
            Ok(())
        }

        Commands::Status { run, dir } => {
            let root = resolve_dir(dir)?;
            let run_id = resolve_run_id(&root, run)?;
            let run_dir = state::run_dir(&root, &run_id);
            let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
            let dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
            let hash = compute_run_hash(&scope, &dossier)?;
            let pre_errors = schema::validate_dossier(&scope, &dossier, Stage::PreEdit);
            let final_errors = schema::validate_dossier(&scope, &dossier, Stage::Final);
            let approval = state::read_optional_json::<Approval>(&run_dir.join("approval.json"))?;
            let meta = state::read_optional_json::<RenderMeta>(&run_dir.join("render-meta.json"))?;

            println!("Run:       {} — {}", scope.task_id, scope.title);
            println!("Project:   {}", scope.project_name);
            println!("Stage:     {}", dossier.stage);
            println!("Risk:      {}", dossier.risk_level);
            println!("Hash:      {} ({})", &hash[..12], hash);
            println!(
                "External:  {} repo(s) in scope, {} checked",
                scope.external_projects.len(),
                dossier
                    .external_impacts
                    .iter()
                    .filter(|e| e.checked)
                    .count()
            );
            println!(
                "Pre-edit:  {}",
                if pre_errors.is_empty() {
                    "VALID".to_string()
                } else {
                    format!("INVALID ({} errors)", pre_errors.len())
                }
            );
            println!(
                "Final:     {}",
                if final_errors.is_empty() {
                    "VALID".to_string()
                } else {
                    format!("INVALID ({} errors)", final_errors.len())
                }
            );
            match approval {
                Some(a) if a.dossier_sha256 == hash => {
                    println!("Approval:  APPROVED by {} at {}", a.approved_by, a.approved_at);
                }
                Some(a) => {
                    println!(
                        "Approval:  STALE (approved sha {}, current {})",
                        &a.dossier_sha256[..12],
                        &hash[..12]
                    );
                }
                None => println!("Approval:  PENDING"),
            }
            if let Some(m) = meta {
                if let Some(p) = m.pre_edit_html {
                    println!("HTML(pre): {p}");
                }
                if let Some(p) = m.final_html {
                    println!("HTML(fin): {p}");
                }
            }
            if let Ok(cfg) = JujilinConfig::load_optional(&root)
                && let Ok(diffs) = diff::collect_diffs(&scope)
            {
                let blast_opt: Option<scanner::BlastRadiusReport> =
                    state::read_optional_json(&run_dir.join("blast-radius.json"))
                        .ok()
                        .flatten();
                let rr = risk::assess_diff_risk(&root, &diffs, blast_opt.as_ref(), &cfg.budget);
                println!("DiffRisk:  {} ({})", rr.score, rr.recommended_risk);
                for h in &rr.hotspots {
                    println!("  ! hotspot: {} ({} commits)", h.path, h.commits);
                }
                for v in &rr.budget_violations {
                    println!("  ! budget:  {v}");
                }
            }
            maybe_print_update_notice(&root);
            Ok(())
        }

        Commands::Doctor { dir } => {
            let root = resolve_dir(dir)?;
            let checks = doctor::run_doctor(&root);
            let mut failed = 0usize;
            for c in &checks {
                println!("[{:<4}] {:<18} {}", c.status.label(), c.name, c.detail);
                if c.status == doctor::CheckStatus::Fail {
                    failed += 1;
                }
            }
            if failed > 0 {
                bail!("{failed} doctor check(s) failed.");
            }
            maybe_print_update_notice(&root);
            Ok(())
        }

        Commands::Schema => {
            let doc = serde_json::json!({
                "stage": "pre-edit | final",
                "risk_level": "LOW | MEDIUM | HIGH | CRITICAL",
                "problem": {
                    "summary": "Short one-line summary",
                    "description": "Exact bug or requirement description (no TODO/placeholder)",
                    "acceptance_criteria": ["Verifiable acceptance criterion"]
                },
                "workflow_map": {
                    "entry_point": "Route, form, RPC, job, or CLI command",
                    "mermaid": "Optional Mermaid flowchart source",
                    "steps": [
                        {
                            "order": 1,
                            "layer": "entry | validation | domain | persistence | event",
                            "component": "ComponentName.method",
                            "location": "path/to/file:line",
                            "inputs": "Incoming parameters / payload",
                            "defaults_and_transforms": "Defaults applied and transformations",
                            "outputs_and_side_effects": "DB writes, triggers, events, HTTP calls"
                        }
                    ]
                },
                "diagnostic": {
                    "root_cause": "Why the current behavior happens",
                    "current_behavior_proof": "Repro steps, trace, query output, or failing test",
                    "evidence": [
                        {
                            "title": "Evidence title",
                            "kind": "trace | query | log | test",
                            "location": "path/to/file:line",
                            "content": "Raw excerpt"
                        }
                    ]
                },
                "proposed_fix": {
                    "strategy": "Minimal change rationale",
                    "files_to_modify": ["path/to/file"],
                    "proposed_patch": "Optional unified diff preview before editing",
                    "rollback_plan": "How to revert safely"
                },
                "external_impacts": [
                    {
                        "project": "Must match every name in scope.json external_projects",
                        "checked": true,
                        "coupling": "db:table | http:/path | event:name | proto:Service",
                        "risk": "LOW | MEDIUM | HIGH | CRITICAL",
                        "analysis": "Required non-empty impact analysis",
                        "references": ["path/to/file:line"],
                        "action_required": "None | required follow-up"
                    }
                ],
                "edge_cases": [
                    {
                        "id": "EC-01",
                        "category": "defaults | validation | concurrency | triggers | contract",
                        "title": "Short edge-case title",
                        "severity": "LOW | MEDIUM | HIGH | CRITICAL",
                        "scenario": "When could this fail or behave unexpectedly?",
                        "context": "How/where this happens (caller, form, trigger, concurrency window)",
                        "example": "Concrete input payload, SQL row, or repro sequence",
                        "expected_behavior": "Expected result once handled properly",
                        "references": ["path/to/file:line"],
                        "mitigation": "How the fix handles or prevents it",
                        "status": "needs_human_check | mitigated | verified | out_of_scope",
                        "resolution_note": "Required for final stage if status is needs_human_check"
                    }
                ],
                "verification": {
                    "commands_run": [
                        {
                            "command": "Populated automatically by `jujilin verify`",
                            "exit_code": 0,
                            "stdout_excerpt": "Captured output",
                            "duration_ms": 0,
                            "verified_diff_sha": "sha256"
                        }
                    ],
                    "behavioral_checks": [
                        {
                            "name": "Before/after characterization check",
                            "before": "Observed baseline",
                            "after": "Observed post-fix",
                            "passed": true
                        }
                    ]
                }
            });
            println!("{}", serde_json::to_string_pretty(&doc)?);
            Ok(())
        }

        Commands::Db { action } => match action {
            DbAction::Inspect {
                run,
                engine,
                dsn,
                dsn_env,
                name,
                schemas,
                all_objects,
                ttl,
                refresh,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;

                let mut targets = config.databases.clone();
                if let Some(eng) = engine {
                    targets.push(DatabaseConfig {
                        name: name.unwrap_or_else(|| format!("adhoc-{eng}")),
                        engine: eng,
                        dsn,
                        dsn_env,
                        schemas,
                        permissions: DatabasePermissions::default(),
                    });
                }
                if targets.is_empty() {
                    bail!(
                        "No databases configured. Add `databases:` in jujilin.yaml or pass --engine <sqlite|postgres|mysql|mssql|oracle> --dsn/--dsn-env."
                    );
                }

                let report = db::inspect_databases_cached(
                    &root,
                    &targets,
                    &scope.symbols,
                    all_objects,
                    ttl,
                    refresh,
                );
                state::write_json(&run_dir.join("db-objects.json"), &report)?;
                println!(
                    "Inspected {} database(s): {} object(s) matched [cache hits: {}]",
                    report.databases_inspected,
                    report.objects.len(),
                    report.cache_hits
                );
                for w in &report.warnings {
                    eprintln!("warning: {w}");
                }
                println!("  saved: {}", run_dir.join("db-objects.json").display());
                Ok(())
            }
            DbAction::Permissions { db: db_filter, dir } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let matched: Vec<&DatabaseConfig> = config
                    .databases
                    .iter()
                    .filter(|d| db_filter.as_deref().is_none_or(|f| f == d.name))
                    .collect();
                if matched.is_empty() {
                    println!("No matching databases configured in {CONFIG_FILENAME}.");
                    return Ok(());
                }
                for d in matched {
                    let p = &d.permissions;
                    println!(
                        "{} ({}) mode={} select={} dry_run={} dml={} ddl={} sp_exec={} max_rows={} timeout={}s",
                        d.name,
                        d.engine,
                        p.access_mode,
                        p.allow_select,
                        p.allow_dry_run,
                        p.allow_dml,
                        p.allow_ddl,
                        p.allow_stored_proc_exec,
                        p.max_rows,
                        p.timeout_secs
                    );
                    if !p.allowed_tables.is_empty() {
                        println!("  allowed_tables: {}", p.allowed_tables.join(", "));
                    }
                    if !p.denied_tables.is_empty() {
                        println!("  denied_tables:  {}", p.denied_tables.join(", "));
                    }
                }
                Ok(())
            }
            DbAction::Query { db: db_name, sql, dir } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let db_cfg = config
                    .databases
                    .iter()
                    .find(|d| d.name == db_name)
                    .with_context(|| format!("Database '{db_name}' not found in {CONFIG_FILENAME}"))?;
                let res = db::run_db_query(&root, db_cfg, &sql)?;
                println!("{}", serde_json::to_string_pretty(&res)?);
                Ok(())
            }
            DbAction::DryRun {
                db: db_name,
                sql,
                watch_tables,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let db_cfg = config
                    .databases
                    .iter()
                    .find(|d| d.name == db_name)
                    .with_context(|| format!("Database '{db_name}' not found in {CONFIG_FILENAME}"))?;
                let report = db::run_db_dry_run(&root, db_cfg, &sql, &watch_tables)?;
                if let Ok(run_id) = resolve_run_id(&root, run) {
                    let out = state::run_dir(&root, &run_id).join("db-dry-run.json");
                    state::write_json(&out, &report)?;
                    println!("  saved: {}", out.display());
                }
                println!(
                    "Dry-run complete on '{}' (rolled_back={}):",
                    report.database, report.rolled_back
                );
                for td in &report.table_diffs {
                    println!(
                        "  {} : rows {} -> {} (+{} ~{} -{})",
                        td.table,
                        td.before_count,
                        td.after_count,
                        td.inserted.len(),
                        td.modified.len(),
                        td.deleted.len()
                    );
                }
                Ok(())
            }
        },

        Commands::Portal {
            out,
            logo,
            favicon,
            lang: cli_lang,
            theme: cli_theme,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let config = JujilinConfig::load_optional(&root)?;
            let resolved_branding = branding::resolve_branding(
                &root,
                config.branding.as_ref(),
                logo.as_deref(),
                favicon.as_deref(),
            )?;
            let project_name = config.display_project_name(&root);
            let lang = i18n::resolve_lang(
                cli_lang.as_deref(),
                None,
                Some(&config.language),
                &project_name,
            );
            let theme = i18n::resolve_theme(cli_theme.as_deref(), config.branding.as_ref());
            let html = portal::render_portal_html_with_options(
                &root,
                &resolved_branding,
                &project_name,
                lang,
                theme,
            )?;
            let out_path = out.unwrap_or_else(|| state::state_root(&root).join("index.html"));
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&out_path, html)?;
            println!("Rendered portal: {}", out_path.display());
            Ok(())
        }

        Commands::Open {
            run,
            stage,
            portal: open_portal,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let target = if open_portal {
                let p = state::state_root(&root).join("index.html");
                if !p.exists() {
                    let config = JujilinConfig::load_optional(&root)?;
                    let resolved_branding =
                        branding::resolve_branding(&root, config.branding.as_ref(), None, None)?;
                    let html = portal::render_portal_html(
                        &root,
                        &resolved_branding,
                        &config.display_project_name(&root),
                    )?;
                    fs::create_dir_all(state::state_root(&root))?;
                    fs::write(&p, html)?;
                }
                p
            } else {
                let run_id = resolve_run_id(&root, run)?;
                let rdir = state::run_dir(&root, &run_id);
                let p = match stage {
                    Stage::PreEdit => rdir.join("01-pre-edit-review.html"),
                    Stage::Final => rdir.join("02-final-verification.html"),
                };
                if !p.exists() {
                    bail!(
                        "Report {} does not exist yet. Run `jujilin render --run {} --stage {}` first.",
                        p.display(),
                        run_id,
                        stage.as_str()
                    );
                }
                p
            };
            let opened = portal::open_in_browser(&target)?;
            println!("Opened {}", opened.display());
            Ok(())
        }

        Commands::Record { action } => match action {
            RecordAction::Problem {
                summary,
                description,
                acceptance_criteria,
                risk,
                lang,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
                if let Some(s) = summary {
                    dossier.problem.summary = s;
                }
                if let Some(d) = description {
                    dossier.problem.description = d;
                }
                if !acceptance_criteria.is_empty() {
                    dossier.problem.acceptance_criteria = acceptance_criteria;
                }
                if let Some(r) = risk {
                    dossier.risk_level = r.to_ascii_uppercase();
                }
                if let Some(l) = lang {
                    dossier.language = l;
                }
                state::write_json(&run_dir.join("dossier.json"), &dossier)?;
                let hash = compute_run_hash(&scope, &dossier)?;
                println!("Updated problem in run '{run_id}' (sha: {})", &hash[..12]);
                Ok(())
            }
            RecordAction::Step {
                layer,
                component,
                location,
                inputs,
                defaults,
                outputs,
                order,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
                // Replace starter TODO placeholder step on first real record.
                dossier
                    .workflow_map
                    .steps
                    .retain(|s| !s.component.trim().starts_with("TODO:"));
                let ord = order.unwrap_or(dossier.workflow_map.steps.len() + 1);
                dossier.workflow_map.steps.push(WorkflowStep {
                    order: ord,
                    layer,
                    component,
                    location,
                    inputs,
                    defaults_and_transforms: defaults,
                    outputs_and_side_effects: outputs,
                });
                state::write_json(&run_dir.join("dossier.json"), &dossier)?;
                let hash = compute_run_hash(&scope, &dossier)?;
                println!(
                    "Recorded workflow step #{ord} in run '{run_id}' (sha: {})",
                    &hash[..12]
                );
                Ok(())
            }
            RecordAction::Diagnostic {
                root_cause,
                proof,
                evidence_title,
                evidence_kind,
                evidence_location,
                evidence_content,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
                if let Some(rc) = root_cause {
                    dossier.diagnostic.root_cause = rc;
                }
                if let Some(p) = proof {
                    dossier.diagnostic.current_behavior_proof = p;
                }
                if let Some(title) = evidence_title {
                    dossier.diagnostic.evidence.push(EvidenceItem {
                        title,
                        kind: evidence_kind,
                        location: evidence_location,
                        content: evidence_content,
                    });
                }
                state::write_json(&run_dir.join("dossier.json"), &dossier)?;
                let hash = compute_run_hash(&scope, &dossier)?;
                println!("Updated diagnostic in run '{run_id}' (sha: {})", &hash[..12]);
                Ok(())
            }
            RecordAction::Impact {
                project,
                coupling,
                risk,
                analysis,
                references,
                action,
                checked,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
                let entry = ExternalImpact {
                    project: project.clone(),
                    checked,
                    coupling,
                    risk: risk.to_ascii_uppercase(),
                    analysis,
                    references,
                    action_required: action,
                };
                if let Some(existing) = dossier
                    .external_impacts
                    .iter_mut()
                    .find(|i| i.project == project)
                {
                    *existing = entry;
                } else {
                    dossier.external_impacts.push(entry);
                }
                state::write_json(&run_dir.join("dossier.json"), &dossier)?;
                let hash = compute_run_hash(&scope, &dossier)?;
                println!(
                    "Recorded impact for '{project}' in run '{run_id}' (sha: {})",
                    &hash[..12]
                );
                Ok(())
            }
            RecordAction::EdgeCase {
                id,
                category,
                title,
                severity,
                scenario,
                context,
                example,
                expected,
                references,
                mitigation,
                status,
                resolution,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
                dossier
                    .edge_cases
                    .retain(|e| !e.title.trim().starts_with("TODO:"));
                let entry = EdgeCase {
                    id: id.clone(),
                    category,
                    title,
                    severity: severity.to_ascii_uppercase(),
                    scenario,
                    context,
                    example,
                    expected_behavior: expected,
                    references,
                    mitigation,
                    status,
                    resolution_note: resolution,
                };
                if let Some(existing) = dossier.edge_cases.iter_mut().find(|e| e.id == id) {
                    *existing = entry;
                } else {
                    dossier.edge_cases.push(entry);
                }
                state::write_json(&run_dir.join("dossier.json"), &dossier)?;
                let hash = compute_run_hash(&scope, &dossier)?;
                println!(
                    "Recorded edge case '{id}' in run '{run_id}' (sha: {})",
                    &hash[..12]
                );
                Ok(())
            }
            RecordAction::Fix {
                strategy,
                files,
                rollback,
                stage,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let mut dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
                if let Some(s) = strategy {
                    dossier.proposed_fix.strategy = s;
                }
                for f in files {
                    if !dossier.proposed_fix.files_to_modify.contains(&f) {
                        dossier.proposed_fix.files_to_modify.push(f);
                    }
                }
                if let Some(r) = rollback {
                    dossier.proposed_fix.rollback_plan = r;
                }
                if let Some(st) = stage {
                    dossier.stage = st;
                }
                state::write_json(&run_dir.join("dossier.json"), &dossier)?;
                let hash = compute_run_hash(&scope, &dossier)?;
                println!("Updated fix plan in run '{run_id}' (sha: {})", &hash[..12]);
                Ok(())
            }
        },

        Commands::Ci { action } => match action {
            CiAction::Check {
                run,
                base,
                require_approval,
                require_audit,
                pr_comment,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let rep = ci::run_ci_check(
                    &root,
                    &config,
                    run.as_deref(),
                    base.as_deref(),
                    require_approval,
                    require_audit,
                );
                let md = rep.to_markdown();
                if let Some(p) = pr_comment {
                    if let Some(parent) = p.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&p, &md)?;
                }
                print!("{md}");
                if !rep.passed {
                    bail!("CI verification check failed ({} issue(s))", rep.errors.len());
                }
                Ok(())
            }
        },

        Commands::Git { action } => match action {
            GitAction::Sync { dir } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let rep = git_policy::sync_git_policy(&root, &config.git)?;
                println!(
                    "Synced git policy (mode='{}'): .gitignore={} pattern(s) (updated={}), .git/info/exclude={} pattern(s) (updated={})",
                    config.git.mode,
                    rep.gitignore_count,
                    rep.gitignore_updated,
                    rep.exclude_count,
                    rep.exclude_updated
                );
                for w in &rep.warnings {
                    eprintln!("warning: {w}");
                }
                Ok(())
            }
            GitAction::Status { dir } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let (gi, lo) = git_policy::effective_patterns(&config.git);
                println!("mode:       {}", if config.git.mode.is_empty() { "(unset)" } else { &config.git.mode });
                println!("gitignore:  {:?}", gi);
                println!("local_only: {:?}", lo);
                println!("exclude ok: {}", git_policy::has_exclude_block(&root));
                for tracked in git_policy::find_tracked_matches(&root, &lo) {
                    eprintln!("warning: already tracked by git: {tracked}");
                }
                Ok(())
            }
        },

        Commands::Audit { action } => match action {
            AuditAction::Init {
                task,
                title,
                symbols,
                external_repos,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let mut ext_list = Vec::new();
                for raw in &external_repos {
                    ext_list.push(resolve_external_spec(raw, &root)?);
                }

                let temp_scope = Scope {
                    task_id: task.clone(),
                    title: title.clone(),
                    project_name: config.display_project_name(&root),
                    primary_repo: root.to_string_lossy().to_string(),
                    modules: Vec::new(),
                    symbols: symbols.clone(),
                    external_projects: ext_list,
                    created_at: chrono::Utc::now().to_rfc3339(),
                };
                let diff_bundle = diff::collect_diffs(&temp_scope)?;
                let mut effective_symbols = symbols;
                if effective_symbols.is_empty() {
                    for fd in &diff_bundle.files {
                        if let Some(stem) = Path::new(&fd.path).file_stem().and_then(|s| s.to_str())
                            && stem.len() >= 3
                            && !effective_symbols.contains(&stem.to_string())
                        {
                            effective_symbols.push(stem.to_string());
                        }
                    }
                }
                let mut scope = temp_scope;
                scope.symbols = effective_symbols.clone();

                let run_dir = state::run_dir(&root, &task);
                fs::create_dir_all(&run_dir)?;
                let dossier = Dossier::starter(&scope);
                state::write_json(&run_dir.join("scope.json"), &scope)?;
                state::write_json(&run_dir.join("dossier.json"), &dossier)?;
                state::write_active_run(&root, &task)?;

                let blast = if !effective_symbols.is_empty() {
                    let b = scanner::scan_scope(&scope, &effective_symbols, 20, 500, false)?;
                    state::write_json(&run_dir.join("blast-radius.json"), &b)?;
                    Some(b)
                } else {
                    None
                };

                let brief_md = audit::build_blind_audit_brief(
                    &scope,
                    &dossier,
                    &diff_bundle,
                    blast.as_ref(),
                    None,
                    None,
                    &[],
                );
                let brief_path = run_dir.join("briefs").join("blind-audit.md");
                if let Some(parent) = brief_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&brief_path, brief_md)?;
                println!("Initialized blind audit run '{task}'");
                println!("  diff files: {}", diff_bundle.files.len());
                println!("  symbols:    {}", scope.symbols.join(", "));
                println!("  brief:      {}", brief_path.display());
                Ok(())
            }
            AuditAction::Brief {
                run,
                out,
                lang: cli_lang,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let config = JujilinConfig::load_optional(&root)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
                let diffs = diff::collect_diffs(&scope)?;
                let blast: Option<scanner::BlastRadiusReport> =
                    state::read_optional_json(&run_dir.join("blast-radius.json"))?;
                let live_db: Option<db::LiveDbReport> =
                    state::read_optional_json(&run_dir.join("db-objects.json"))?;
                let ver: Option<verify::VerificationRecord> =
                    state::read_optional_json(&run_dir.join("verification.json"))?;
                let snapshots = verify::load_snapshot_diffs(&root, &run_id);
                let sample = format!("{} {}", scope.title, dossier.problem.description);
                let lang = i18n::resolve_lang(
                    cli_lang.as_deref(),
                    Some(&dossier.language),
                    Some(&config.language),
                    &sample,
                );

                let md = audit::build_blind_audit_brief_with_options(
                    &scope,
                    &dossier,
                    &diffs,
                    blast.as_ref(),
                    live_db.as_ref(),
                    ver.as_ref(),
                    &snapshots,
                    lang,
                    &config.routing,
                );
                let out_path = out.unwrap_or_else(|| run_dir.join("briefs").join("blind-audit.md"));
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&out_path, md)?;
                println!("Wrote blind audit brief: {}", out_path.display());
                Ok(())
            }
            AuditAction::Record {
                verdict,
                summary,
                reviewer,
                mode,
                findings,
                missed_repos,
                missed_edges,
                run,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let run_dir = state::run_dir(&root, &run_id);
                let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
                let diffs = diff::collect_diffs(&scope)?;

                let v_upper = verdict.trim().to_ascii_uppercase();
                if !matches!(v_upper.as_str(), "PASS" | "CONCERNS" | "REJECT") {
                    bail!("Invalid --verdict '{verdict}'. Must be PASS, CONCERNS, or REJECT.");
                }
                let mut parsed_findings = Vec::new();
                for f in &findings {
                    parsed_findings.push(audit::parse_finding_spec(f)?);
                }

                let rep = audit::AuditReport {
                    audited_at: chrono::Utc::now().to_rfc3339(),
                    reviewer,
                    mode,
                    verdict: v_upper.clone(),
                    summary,
                    audited_diff_sha: diffs.diff_sha256,
                    bias_guards: audit::default_bias_guards(),
                    findings: parsed_findings,
                    missed_external_repos: missed_repos,
                    missed_edge_cases: missed_edges,
                };
                state::write_json(&run_dir.join("audit.json"), &rep)?;
                println!(
                    "Recorded independent audit for run '{run_id}': verdict={v_upper}, findings={}",
                    rep.findings.len()
                );
                Ok(())
            }
        },

        Commands::Handoff {
            run,
            blind,
            out,
            lang: cli_lang,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let config = JujilinConfig::load_optional(&root)?;
            let run_id = resolve_run_id(&root, run)?;
            let run_dir = state::run_dir(&root, &run_id);
            let scope: Scope = state::read_json(&run_dir.join("scope.json"))?;
            let dossier: Dossier = state::read_json(&run_dir.join("dossier.json"))?;
            let diffs = diff::collect_diffs(&scope)?;
            let ver: Option<verify::VerificationRecord> =
                state::read_optional_json(&run_dir.join("verification.json"))?;
            let sample = format!("{} {}", scope.title, dossier.problem.description);
            let lang = i18n::resolve_lang(
                cli_lang.as_deref(),
                Some(&dossier.language),
                Some(&config.language),
                &sample,
            );

            let md = if blind {
                let blast: Option<scanner::BlastRadiusReport> =
                    state::read_optional_json(&run_dir.join("blast-radius.json"))?;
                let live_db: Option<db::LiveDbReport> =
                    state::read_optional_json(&run_dir.join("db-objects.json"))?;
                let snapshots = verify::load_snapshot_diffs(&root, &run_id);
                audit::build_blind_audit_brief_with_options(
                    &scope,
                    &dossier,
                    &diffs,
                    blast.as_ref(),
                    live_db.as_ref(),
                    ver.as_ref(),
                    &snapshots,
                    lang,
                    &config.routing,
                )
            } else {
                let audit_rep: Option<audit::AuditReport> =
                    state::read_optional_json(&run_dir.join("audit.json"))?;
                audit::build_handoff_doc_with_options(
                    &scope,
                    &dossier,
                    &diffs,
                    ver.as_ref(),
                    audit_rep.as_ref(),
                    lang,
                    &config.routing,
                )
            };

            if let Some(p) = out {
                if let Some(parent) = p.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&p, md)?;
                println!("Wrote handoff to {}", p.display());
            } else {
                print!("{md}");
            }
            Ok(())
        }

        Commands::Cache { action } => match action {
            CacheAction::Status { dir } => {
                let root = resolve_dir(dir)?;
                let st = cache::cache_status(&root);
                println!("Cache dir:  {}", st.dir.display());
                println!("Exists:     {}", st.exists);
                println!("File defs:  {} cached file(s)", st.file_def_entries);
                println!("DB caches:  {} database(s)", st.db_cache_files);
                println!("Total size: {} bytes", st.total_bytes);
                Ok(())
            }
            CacheAction::Clear { dir } => {
                let root = resolve_dir(dir)?;
                let removed = cache::clear_cache(&root)?;
                if removed {
                    println!("Cleared {}", cache::cache_root(&root).display());
                } else {
                    println!("No cache directory to clear.");
                }
                Ok(())
            }
        },

        Commands::SelfInstall { dir } => {
            let res = installer::install_self(dir.as_deref())?;
            if res.copied {
                println!("Installed jujilin to {}", res.target_path.display());
            } else {
                println!("Already running from {}", res.target_path.display());
            }
            println!("{}", res.path_note);
            Ok(())
        }

        Commands::Tui { dir, palette } => {
            let root = resolve_dir(dir)?;
            tui::run_tui_with_palette(&root, palette.as_deref())
        }

        Commands::Update {
            workspace_only,
            binary_only,
            check,
            force_docs,
            dir,
        } => {
            let root = resolve_dir(dir)?;
            let do_workspace = !binary_only;
            let do_binary = !workspace_only;

            if check {
                if do_workspace {
                    let st = updater::check_workspace_status(&root);
                    if !st.configured {
                        println!("Workspace: not configured (run `jujilin setup`).");
                    } else if st.needs_update {
                        println!(
                            "Workspace: UPDATE AVAILABLE (installed={}, cli=v{})",
                            st.installed_version.as_deref().unwrap_or("untracked"),
                            st.current_version
                        );
                        for r in &st.reasons {
                            println!("  - {r}");
                        }
                    } else {
                        println!("Workspace: UP TO DATE (v{})", st.current_version);
                    }
                }
                if do_binary {
                    match updater::check_latest_release() {
                        Ok(rc) if rc.update_available => {
                            println!(
                                "Binary:    UPDATE AVAILABLE (v{} -> {}, {})",
                                rc.current_version, rc.latest_version, rc.release_url
                            );
                        }
                        Ok(rc) => {
                            println!(
                                "Binary:    UP TO DATE (v{}, latest {})",
                                rc.current_version, rc.latest_version
                            );
                        }
                        Err(e) => println!("Binary:    unable to check ({e:#})"),
                    }
                }
                return Ok(());
            }

            if do_workspace {
                let st = updater::check_workspace_status(&root);
                if st.configured {
                    let rep = updater::upgrade_workspace(&root, force_docs)?;
                    println!("Workspace upgraded to v{}:", env!("CARGO_PKG_VERSION"));
                    for f in &rep.updated_files {
                        println!("  ~ {}", f.display());
                    }
                    for f in &rep.preserved_files {
                        println!("  = {} (preserved)", f.display());
                    }
                    for n in &rep.notes {
                        println!("  * {n}");
                    }
                } else {
                    println!("Workspace not configured; skipped hook upgrade.");
                }
            }

            if do_binary {
                let msg = updater::update_binary_from_github()?;
                println!("{msg}");
            }
            Ok(())
        }

        Commands::Worktree { action } => match action {
            WorktreeAction::Create {
                task,
                branch,
                base,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let path = worktree::create_worktree(
                    &root,
                    &task,
                    branch.as_deref(),
                    base.as_deref(),
                )?;
                println!("Created worktree at {}", path.display());
                Ok(())
            }
            WorktreeAction::List { dir } => {
                let root = resolve_dir(dir)?;
                print!("{}", worktree::list_worktrees(&root)?);
                Ok(())
            }
            WorktreeAction::Clean { task, force, dir } => {
                let root = resolve_dir(dir)?;
                let path = worktree::clean_worktree(&root, &task, force)?;
                println!("Removed worktree {}", path.display());
                Ok(())
            }
        },

        Commands::Mcp { dir } => {
            let root = resolve_dir(dir)?;
            mcp::run_stdio_server(&root)
        }

        Commands::Memory { action } => match action {
            MemoryAction::Sync { dir } => {
                let root = resolve_dir(dir)?;
                let n = memory::sync_all_approved_runs(&root)?;
                println!("Indexed {n} approved run(s) into {}", memory::memory_path(&root).display());
                Ok(())
            }
            MemoryAction::Query {
                symbols,
                files,
                modules,
                limit,
                dir,
            } => {
                let root = resolve_dir(dir)?;
                let hits = memory::query_memory(&root, &symbols, &files, &modules, None, limit)?;
                if hits.is_empty() {
                    println!("No matching tribal-knowledge memories found.");
                } else {
                    print!("{}", memory::render_memory_markdown(&hits));
                }
                Ok(())
            }
            MemoryAction::Prune { run, dir } => {
                let root = resolve_dir(dir)?;
                let removed = memory::prune_memory(&root, run.as_deref())?;
                println!("Removed {removed} memory entry(ies).");
                Ok(())
            }
        },

        Commands::Checkpoint { action } => match action {
            CheckpointAction::Save { label, run, dir } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let cp = checkpoint::save_checkpoint(&root, &run_id, &label)?;
                println!(
                    "Saved checkpoint #{} ({}) -> {} ({} file(s))",
                    cp.step,
                    cp.label,
                    cp.ref_name,
                    cp.files_changed
                );
                Ok(())
            }
            CheckpointAction::List { run, dir } => {
                let root = resolve_dir(dir)?;
                let run_id = resolve_run_id(&root, run)?;
                let entries = checkpoint::list_checkpoints(&root, &run_id)?;
                if entries.is_empty() {
                    println!("No checkpoints recorded for run '{run_id}'.");
                } else {
                    for cp in entries {
                        println!(
                            "#{:<3} {}  {}  ({})",
                            cp.step,
                            &cp.commit_oid[..cp.commit_oid.len().min(8)],
                            cp.label,
                            cp.created_at
                        );
                    }
                }
                Ok(())
            }
        },

        Commands::Rewind { step, run, dir } => {
            let root = resolve_dir(dir)?;
            let run_id = resolve_run_id(&root, run)?;
            let cp = checkpoint::rewind_checkpoint(&root, &run_id, step)?;
            println!(
                "Rewound working tree to checkpoint #{} ({}) — safety snapshot saved.",
                cp.step, cp.label
            );
            Ok(())
        }

        Commands::Gate { .. } => unreachable!("handled in main"),
    }
}

fn resolve_external_path(root: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}
