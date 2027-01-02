use std::fs;
use std::path::Path;
use std::process::Command;

use image::{ImageBuffer, Rgba};
use jujilin::branding::resolve_branding;
use jujilin::brief::build_repo_brief;
use jujilin::cli::{AdapterKind, Stage};
use jujilin::config::BrandingConfig;
use jujilin::diff::{collect_diffs, parse_unified_diff};
use jujilin::gate::{
    PreToolUseInput, StopHookInput, ToolCallPayload, evaluate_post_edit, evaluate_pre_edit,
};
use jujilin::renderer::{RenderContext, render_html};
use jujilin::scanner::scan_scope;
use jujilin::schema::validate_dossier;
use jujilin::setup::run_setup;
use jujilin::state::{
    Approval, BehavioralCheck, CommandResult, Dossier, EdgeCase, EvidenceItem,
    ExternalImpact, ExternalProjectEntry, RenderMeta, Scope, WorkflowStep, compute_run_hash,
    list_runs, read_json, write_active_run, write_json,
};
use jujilin::verify::{capture_snapshot, load_snapshot_diffs, run_verify};
use tempfile::tempdir;

fn make_logo_png(path: &Path) {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(96, 96, |x, y| {
        if x < 60 {
            Rgba([14, 116, 144, 255]) // deep teal
        } else if y < 48 {
            Rgba([234, 88, 12, 255]) // warm orange accent
        } else {
            Rgba([255, 255, 255, 255])
        }
    });
    img.save(path).expect("save synthetic png logo");
}

fn fill_valid_pre_edit_dossier(scope: &Scope, dossier: &mut Dossier) {
    dossier.risk_level = "HIGH".to_string();
    dossier.problem.summary = "Prevent stale defaults during row update".to_string();
    dossier.problem.description =
        "Updating an existing record overwrites discount_rate with the form default 0 when the field is omitted.".to_string();
    dossier.problem.acceptance_criteria = vec![
        "Omitted optional fields preserve persisted values.".to_string(),
        "External webhook payload contract stays backwards compatible.".to_string(),
    ];
    dossier.workflow_map.entry_point = "PATCH /api/v1/orders/:id".to_string();
    dossier.workflow_map.steps = vec![
        WorkflowStep {
            order: 1,
            layer: "http".to_string(),
            component: "OrderFormController.update".to_string(),
            location: "src/orders/controller.rs:42".to_string(),
            inputs: "JSON patch payload".to_string(),
            defaults_and_transforms: "Default struct fills missing discount_rate = 0.0".to_string(),
            outputs_and_side_effects: "Calls OrderService::apply_update".to_string(),
        },
        WorkflowStep {
            order: 2,
            layer: "persistence".to_string(),
            component: "OrderRepository.save".to_string(),
            location: "src/orders/repo.rs:88".to_string(),
            inputs: "Validated OrderUpdate".to_string(),
            defaults_and_transforms: "Writes updated row inside transaction".to_string(),
            outputs_and_side_effects: "Emits order.updated event".to_string(),
        },
    ];
    dossier.diagnostic.root_cause =
        "Deserialization uses #[serde(default)] instead of Option<T> for patch payloads.".to_string();
    dossier.diagnostic.current_behavior_proof =
        "PATCH {\"note\":\"ok\"} resets discount_rate from 0.15 to 0.00 in integration test.".to_string();
    dossier.diagnostic.evidence = vec![EvidenceItem {
        title: "Before-patch payload trace".to_string(),
        kind: "trace".to_string(),
        location: "src/orders/controller.rs:48".to_string(),
        content: "before.discount_rate=0.15 -> after.discount_rate=0.00".to_string(),
    }];
    dossier.proposed_fix.strategy =
        "Switch patch DTO fields to Option<T> and only overwrite columns explicitly present.".to_string();
    dossier.proposed_fix.files_to_modify = vec!["src/orders/controller.rs".to_string()];
    dossier.proposed_fix.rollback_plan = "Revert single commit; no schema migration.".to_string();
    dossier.edge_cases = vec![EdgeCase {
        id: "EC-01".to_string(),
        category: "defaults".to_string(),
        title: "Explicit zero vs omitted field".to_string(),
        severity: "HIGH".to_string(),
        scenario: "Caller intentionally sends discount_rate: 0.0 to clear a discount.".to_string(),
        context: "Partial update endpoint is shared by admin UI and external sync worker.".to_string(),
        example: "{\"discount_rate\": 0.0}".to_string(),
        expected_behavior: "Updates discount_rate to 0.0 without touching omitted fields.".to_string(),
        references: vec!["src/orders/controller.rs:12".to_string()],
        mitigation: "Option<f64> distinguishes None (keep) from Some(0.0) (clear).".to_string(),
        status: "mitigated".to_string(),
        resolution_note: "Covered by unit tests for None and Some(0.0).".to_string(),
    }];
    dossier.external_impacts = scope
        .external_projects
        .iter()
        .map(|ext| ExternalImpact {
            project: ext.name.clone(),
            checked: true,
            coupling: "event:order.updated".to_string(),
            risk: "LOW".to_string(),
            analysis: format!("Verified {} ignores unchanged fields and tolerates existing schema.", ext.name),
            references: vec!["src/consumer.rs:19".to_string()],
            action_required: "None".to_string(),
        })
        .collect();
}

#[test]
fn branding_optional_default_and_logo_auto_palette() {
    let dir = tempdir().unwrap();

    // No branding config -> neutral default, no embedded data URI.
    let def = resolve_branding(dir.path(), None, None, None).unwrap();
    assert_eq!(def.source, "default");
    assert!(def.logo_data_uri.is_none());
    assert!(def.favicon_data_uri.is_none());

    // Logo PNG -> auto-extracted palette + embedded base64 logo & favicon fallback.
    let logo_path = dir.path().join("logo.png");
    make_logo_png(&logo_path);
    let cfg = BrandingConfig {
        company_name: Some("Acme Systems".to_string()),
        logo: Some(logo_path),
        favicon: None,
        palette_mode: "auto".to_string(),
        theme: "auto".to_string(),
        colors: None,
    };
    let auto = resolve_branding(dir.path(), Some(&cfg), None, None).unwrap();
    assert_eq!(auto.source, "logo:auto");
    assert!(auto.logo_data_uri.as_deref().unwrap().starts_with("data:image/png;base64,"));
    assert_eq!(auto.favicon_data_uri, auto.logo_data_uri);
    assert_ne!(auto.primary, def.primary);
}

#[test]
fn multi_repo_scan_and_validation_and_html_render() {
    let ws = tempdir().unwrap();
    let primary = ws.path().join("primary");
    let ext = ws.path().join("notifier-service");
    fs::create_dir_all(primary.join("src")).unwrap();
    fs::create_dir_all(ext.join("src")).unwrap();

    fs::write(
        primary.join("src/orders.rs"),
        "pub fn update_order_row(discount_rate: f64) {}\n",
    )
    .unwrap();
    fs::write(
        ext.join("src/consumer.rs"),
        "pub fn on_order_updated() { let _ = \"discount_rate\"; }\n",
    )
    .unwrap();

    let scope = Scope {
        task_id: "ord-42".to_string(),
        title: "Fix omitted field overwrite".to_string(),
        project_name: "orders-core".to_string(),
        primary_repo: primary.to_string_lossy().to_string(),
        modules: vec!["orders".to_string()],
        symbols: vec!["discount_rate".to_string()],
        external_projects: vec![ExternalProjectEntry {
            name: "notifier-service".to_string(),
            path: ext.to_string_lossy().to_string(),
            role: "Webhook notifier".to_string(),
            coupling: vec!["event:order.updated".to_string()],
            source: "cli:ad-hoc".to_string(),
        }],
        created_at: "2026-12-30T00:00:00Z".to_string(),
    };

    // Multi-repo blast radius scan finds both primary and external repo.
    let blast = scan_scope(&scope, &scope.symbols, 20, 100, false).unwrap();
    assert_eq!(blast.repos_scanned, 2);
    assert_eq!(blast.total_matches, 2);
    assert!(blast.matches.iter().any(|m| m.repo == "primary"));
    assert!(blast.matches.iter().any(|m| m.repo == "notifier-service"));

    // Starter dossier fails validation.
    let mut dossier = Dossier::starter(&scope);
    let errs = validate_dossier(&scope, &dossier, Stage::PreEdit);
    assert!(!errs.is_empty());

    // Validated dossier passes and renders self-contained HTML with escaped XSS payloads.
    fill_valid_pre_edit_dossier(&scope, &mut dossier);
    assert!(validate_dossier(&scope, &dossier, Stage::PreEdit).is_empty());

    let fake_diff = "diff --git a/src/orders.rs b/src/orders.rs\n--- a/src/orders.rs\n+++ b/src/orders.rs\n@@ -1,2 +1,2 @@\n-let tag = \"<script>alert(1)</script>\";\n+let tag = \"safe\";\n";
    let parsed_files = parse_unified_diff("primary", fake_diff);
    let diff_bundle = jujilin::diff::DiffBundle {
        files: parsed_files,
        total_additions: 1,
        total_deletions: 1,
        diff_sha256: "abc123".to_string(),
        has_non_state_changes: true,
    };

    let logo_path = ws.path().join("logo.png");
    make_logo_png(&logo_path);
    let branding = resolve_branding(ws.path(), None, Some(&logo_path), None).unwrap();
    let sha = compute_run_hash(&scope, &dossier).unwrap();

    let html = render_html(&RenderContext {
        scope: &scope,
        dossier: &dossier,
        blast: Some(&blast),
        live_db: None,
        audit: None,
        diffs: &diff_bundle,
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: &sha,
        approval: None,
        config_project_name: "orders-core",
        guidelines: &[],
        lang: jujilin::i18n::Lang::En,
        theme: jujilin::i18n::ThemeMode::Auto,
    });

    assert!(html.contains("data:image/png;base64,"));
    assert!(html.contains("notifier-service"));
    assert!(html.contains("EC-01"));
    assert!(html.contains(&format!("jujilin approve --run ord-42 --sha {}", &sha[..12])));
    assert!(!html.contains("<script>alert(1)</script>"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(html.contains(r#"class="sidebar""#));
    assert!(html.contains(r#"id="sidebar-toggle""#));
    assert!(html.contains(r#"id="view-toggle""#));
    assert!(html.contains(r#"data-chapter="overview""#));
    assert!(html.contains(r#"data-chapter="diffs""#));
    assert!(html.contains(r#"id="chapter-pager""#));
    assert!(html.contains(r##"href="#diff-file-0""##));
    assert!(html.contains(r##"href="#edge-0""##));
    assert!(html.contains(r#"class="workflow-svg""#));
    assert!(html.contains("OrderFormController"));
}

#[test]
fn hook_gate_enforces_pre_edit_and_post_edit_lifecycle() {
    let ws = tempdir().unwrap();
    let root = ws.path();

    // Initialize git repo with one committed source file.
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.email", "test@example.com"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.name", "Tester"]).current_dir(root).status().unwrap();
    fs::write(root.join("app.rs"), "fn main() {}\n").unwrap();
    Command::new("git").args(["add", "app.rs"]).current_dir(root).status().unwrap();
    Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(root).status().unwrap();

    let run_id = "gate-test";
    let run_dir = jujilin::state::run_dir(root, run_id);
    let scope = Scope {
        task_id: run_id.to_string(),
        title: "Test gate".to_string(),
        project_name: "demo".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec![],
        external_projects: vec![],
        created_at: "2026-12-30T00:00:00Z".to_string(),
    };
    let mut dossier = Dossier::starter(&scope);
    write_json(&run_dir.join("scope.json"), &scope).unwrap();
    write_json(&run_dir.join("dossier.json"), &dossier).unwrap();
    write_active_run(root, run_id).unwrap();

    let edit_source = PreToolUseInput {
        cwd: Some(root.to_string_lossy().to_string()),
        workspace_paths: vec![],
        tool_call: Some(ToolCallPayload {
            name: "edit_file".to_string(),
            args: serde_json::json!({ "Path": root.join("app.rs").to_string_lossy() }),
        }),
        ..Default::default()
    };
    let edit_dossier = PreToolUseInput {
        cwd: Some(root.to_string_lossy().to_string()),
        workspace_paths: vec![],
        tool_call: Some(ToolCallPayload {
            name: "edit_file".to_string(),
            args: serde_json::json!({ "Path": run_dir.join("dossier.json").to_string_lossy() }),
        }),
        ..Default::default()
    };

    // 1. Source edit denied while dossier incomplete; dossier edit allowed!
    assert_eq!(evaluate_pre_edit(&edit_source).decision, "deny");
    assert_eq!(evaluate_pre_edit(&edit_dossier).decision, "allow");

    // 2. Valid dossier, still denied without rendered HTML.
    fill_valid_pre_edit_dossier(&scope, &mut dossier);
    write_json(&run_dir.join("dossier.json"), &dossier).unwrap();
    let sha = compute_run_hash(&scope, &dossier).unwrap();
    assert_eq!(evaluate_pre_edit(&edit_source).decision, "deny");

    // 3. Rendered HTML, still denied without approval.
    let mut meta = RenderMeta {
        pre_edit_sha: Some(sha.clone()),
        ..Default::default()
    };
    write_json(&run_dir.join("render-meta.json"), &meta).unwrap();
    assert_eq!(evaluate_pre_edit(&edit_source).decision, "deny");

    // 4. Approved -> source edit allowed!
    let approval = Approval {
        task_id: run_id.to_string(),
        dossier_sha256: sha.clone(),
        approved_by: "alice".to_string(),
        approved_at: "2026-12-30T00:00:00Z".to_string(),
        note: String::new(),
    };
    write_json(&run_dir.join("approval.json"), &approval).unwrap();
    assert_eq!(evaluate_pre_edit(&edit_source).decision, "allow");

    // 5. Modify source file -> Stop hook requests continuation until final verification rendered.
    fs::write(root.join("app.rs"), "fn main() { println!(\"ok\"); }\n").unwrap();
    let stop = StopHookInput {
        cwd: Some(root.to_string_lossy().to_string()),
        workspace_paths: vec![],
        continuation_active: false,
        termination_reason: "NO_TOOL_CALL".to_string(),
    };
    assert_eq!(evaluate_post_edit(&stop).decision, "continue");

    // Continuation guard prevents infinite loop.
    let stop_cont = StopHookInput {
        continuation_active: true,
        ..stop.clone()
    };
    assert_eq!(evaluate_post_edit(&stop_cont).decision, "allow");

    // Complete final dossier + matching diff SHA -> Stop hook allows finishing!
    dossier.stage = "final".to_string();
    dossier.verification.commands_run.push(CommandResult {
        command: "cargo test".to_string(),
        exit_code: 0,
        stdout_excerpt: "test result: ok".to_string(),
        duration_ms: 42,
        verified_diff_sha: String::new(),
    });
    dossier.verification.behavioral_checks.push(BehavioralCheck {
        name: "preserves defaults".to_string(),
        before: "reset to 0".to_string(),
        after: "preserved 0.15".to_string(),
        passed: true,
    });
    write_json(&run_dir.join("dossier.json"), &dossier).unwrap();
    let final_sha = compute_run_hash(&scope, &dossier).unwrap();
    let diff_bundle = collect_diffs(&scope).unwrap();
    meta.final_sha = Some(final_sha);
    meta.final_diff_sha = Some(diff_bundle.diff_sha256);
    write_json(&run_dir.join("render-meta.json"), &meta).unwrap();
    assert_eq!(evaluate_post_edit(&stop).decision, "allow");

    // 6. Changing dossier invalidates pre-edit approval automatically.
    dossier.proposed_fix.strategy.push_str(" Extra change.");
    write_json(&run_dir.join("dossier.json"), &dossier).unwrap();
    assert_eq!(evaluate_pre_edit(&edit_source).decision, "deny");
}

#[test]
fn setup_scaffolds_expected_files_without_clobbering() {
    let dir = tempdir().unwrap();
    let first = run_setup(dir.path(), AdapterKind::Antigravity, false, false).unwrap();
    assert_eq!(first.created.len(), 4);
    assert!(dir.path().join("jujilin.yaml").exists());
    assert!(dir.path().join(".agents/hooks.json").exists());
    assert!(dir.path().join(".agents/skills/jujilin-verify/SKILL.md").exists());
    assert!(dir.path().join("AGENTS.md").exists());

    // Second run skips existing files.
    let second = run_setup(dir.path(), AdapterKind::Antigravity, false, false).unwrap();
    assert!(second.created.is_empty());
    assert_eq!(second.skipped.len(), 4);
    let _loaded: serde_json::Value = read_json(&dir.path().join(".agents/hooks.json")).unwrap();

    // Claude adapter scaffolds .claude/settings.json and CLAUDE.md.
    let claude = run_setup(dir.path(), AdapterKind::Claude, false, false).unwrap();
    assert_eq!(claude.created.len(), 2);
    assert!(dir.path().join(".claude/settings.json").exists());
    assert!(dir.path().join("CLAUDE.md").exists());
}

#[test]
fn structural_analyzers_and_brief_generation() {
    let ws = tempdir().unwrap();
    let primary = ws.path().join("primary");
    let ext = ws.path().join("billing-svc");
    fs::create_dir_all(primary.join("db")).unwrap();
    fs::create_dir_all(ext.join("api")).unwrap();

    fs::write(
        primary.join("db/orders.sql"),
        "CREATE TRIGGER trg_orders_audit AFTER UPDATE ON orders;\nUPDATE orders SET total = 1;\n",
    )
    .unwrap();
    fs::write(
        ext.join("api/orders.proto"),
        "  rpc SyncOrders(OrdersReq) returns (OrdersRes);\n",
    )
    .unwrap();

    let scope = Scope {
        task_id: "struct-1".to_string(),
        title: "Audit structural findings".to_string(),
        project_name: "core".to_string(),
        primary_repo: primary.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec!["orders".to_string()],
        external_projects: vec![ExternalProjectEntry {
            name: "billing-svc".to_string(),
            path: ext.to_string_lossy().to_string(),
            role: "Sync".to_string(),
            coupling: vec!["proto:Orders".to_string()],
            source: "cli:ad-hoc".to_string(),
        }],
        created_at: "2026-12-30T00:00:00Z".to_string(),
    };

    let blast = scan_scope(&scope, &scope.symbols, 20, 100, false).unwrap();
    assert!(blast.sql_findings.iter().any(|f| f.kind == "trigger" && f.repo == "primary"));
    assert!(blast.sql_findings.iter().any(|f| f.kind == "write_update" && f.repo == "primary"));
    assert!(blast.contract_findings.iter().any(|f| f.kind == "proto" && f.repo == "billing-svc"));

    let ext_brief = build_repo_brief(&scope, Some(&blast), "billing-svc");
    assert!(ext_brief.contains("billing-svc"));
    assert!(ext_brief.contains("api/orders.proto"));
    assert!(!ext_brief.contains("db/orders.sql")); // strictly isolated to target repo!
}

#[test]
fn verify_staleness_and_characterization_snapshots() {
    let ws = tempdir().unwrap();
    let root = ws.path();
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.email", "test@example.com"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.name", "Tester"]).current_dir(root).status().unwrap();
    fs::write(root.join("lib.rs"), "pub fn v() -> i32 { 1 }\n").unwrap();
    Command::new("git").args(["add", "lib.rs"]).current_dir(root).status().unwrap();
    Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(root).status().unwrap();

    let run_id = "ver-1";
    let run_dir = jujilin::state::run_dir(root, run_id);
    let scope = Scope {
        task_id: run_id.to_string(),
        title: "Verify & snapshot".to_string(),
        project_name: "demo".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec![],
        external_projects: vec![],
        created_at: "2026-12-30T00:00:00Z".to_string(),
    };
    let mut dossier = Dossier::starter(&scope);
    fill_valid_pre_edit_dossier(&scope, &mut dossier);
    dossier.stage = "final".to_string();
    write_json(&run_dir.join("scope.json"), &scope).unwrap();
    write_json(&run_dir.join("dossier.json"), &dossier).unwrap();
    write_active_run(root, run_id).unwrap();

    assert_eq!(list_runs(root).unwrap(), vec!["ver-1"]);

    // Capture JSON before/after snapshot using temp files (shell-quoting safe on Windows & Unix).
    let before_file = root.join(".jujilin/snap_before.json");
    let after_file = root.join(".jujilin/snap_after.json");
    fs::create_dir_all(before_file.parent().unwrap()).unwrap();
    fs::write(&before_file, r#"{"b":2,"a":1}"#).unwrap();
    fs::write(&after_file, r#"{"a":1,"b":3}"#).unwrap();
    let (before_cmd, after_cmd) = if cfg!(target_os = "windows") {
        (
            r"type .jujilin\snap_before.json".to_string(),
            r"type .jujilin\snap_after.json".to_string(),
        )
    } else {
        (
            "cat .jujilin/snap_before.json".to_string(),
            "cat .jujilin/snap_after.json".to_string(),
        )
    };
    capture_snapshot(root, run_id, "before", "patch-dto", &before_cmd, None).unwrap();
    let (_after, diff_opt) =
        capture_snapshot(root, run_id, "after", "patch-dto", &after_cmd, None).unwrap();
    let snap = diff_opt.unwrap();
    assert!(snap.changed);
    assert!(snap.diff_lines.iter().any(|l| l.kind == "del" && l.text.contains("\"b\": 2")));
    assert!(snap.diff_lines.iter().any(|l| l.kind == "add" && l.text.contains("\"b\": 3")));
    assert_eq!(load_snapshot_diffs(root, run_id).len(), 1);

    // Edit source, run verify, render meta, and verify stop hook allows.
    fs::write(root.join("lib.rs"), "pub fn v() -> i32 { 2 }\n").unwrap();
    let rec = run_verify(root, run_id, &["echo all-good".to_string()]).unwrap();
    assert!(rec.all_passed);

    let dossier_after: Dossier = read_json(&run_dir.join("dossier.json")).unwrap();
    let sha = compute_run_hash(&scope, &dossier_after).unwrap();
    let diff_bundle = collect_diffs(&scope).unwrap();
    write_json(
        &run_dir.join("render-meta.json"),
        &RenderMeta {
            final_sha: Some(sha),
            final_diff_sha: Some(diff_bundle.diff_sha256),
            ..Default::default()
        },
    )
    .unwrap();

    let stop = StopHookInput {
        cwd: Some(root.to_string_lossy().to_string()),
        workspace_paths: vec![],
        continuation_active: false,
        termination_reason: "NO_TOOL_CALL".to_string(),
    };
    assert_eq!(evaluate_post_edit(&stop).decision, "allow");

    // Mutate source AFTER verification -> Stop hook blocks stop because verification.json is stale!
    fs::write(root.join("lib.rs"), "pub fn v() -> i32 { 99 }\n").unwrap();
    let res = evaluate_post_edit(&stop);
    assert_eq!(res.decision, "continue");
    assert!(res.reason.unwrap_or_default().contains("jujilin verify"));
}

#[test]
fn cli_binary_end_to_end_scope_and_gate() {
    let ws = tempdir().unwrap();
    let root = ws.path();
    let ext = ws.path().join("ext-svc");
    fs::create_dir_all(&ext).unwrap();
    fs::write(ext.join("handler.js"), "const x = 'order_total';\n").unwrap();

    let bin = env!("CARGO_BIN_EXE_jujilin");

    let status = Command::new(bin)
        .args(["init", "--task", "cli-1", "--title", "CLI test", "--symbol", "order_total", "--dir"])
        .arg(root)
        .status()
        .unwrap();
    assert!(status.success());

    let status = Command::new(bin)
        .args(["scope", "add-repo", &format!("ext-svc={}", ext.display()), "--dir"])
        .arg(root)
        .status()
        .unwrap();
    assert!(status.success());

    let status = Command::new(bin)
        .args(["scan", "--dir"])
        .arg(root)
        .status()
        .unwrap();
    assert!(status.success());

    let status = Command::new(bin)
        .args(["brief", "--all", "--dir"])
        .arg(root)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(root.join(".jujilin/runs/cli-1/briefs/primary.md").exists());
    assert!(root.join(".jujilin/runs/cli-1/briefs/ext-svc.md").exists());

    // Invoke `jujilin gate pre-edit` over stdin; must exit 0 with camelCase JSON decision=deny.
    let mut child = Command::new(bin)
        .args(["gate", "pre-edit"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let payload = serde_json::json!({
            "cwd": root.to_string_lossy(),
            "toolCall": {
                "name": "edit_file",
                "args": { "TargetFile": root.join("src/main.rs").to_string_lossy() }
            }
        });
        child.stdin.as_mut().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "hook must always exit 0");
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["decision"], "deny");
    assert!(json["reason"].as_str().is_some());

    // `jujilin schema` emits valid JSON contract.
    let schema_out = Command::new(bin).arg("schema").output().unwrap();
    assert!(schema_out.status.success());
    let schema_json: serde_json::Value = serde_json::from_slice(&schema_out.stdout).unwrap();
    assert!(schema_json["external_impacts"].is_array());
    assert!(schema_json["edge_cases"].is_array());
}

#[test]
fn doctor_reports_missing_external_repo_and_passes_after_setup() {
    use jujilin::doctor::{CheckStatus, run_doctor};

    let ws = tempdir().unwrap();
    let root = ws.path();
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    run_setup(root, AdapterKind::Antigravity, false, false).unwrap();

    let ok_checks = run_doctor(root);
    assert!(
        ok_checks.iter().all(|c| c.status != CheckStatus::Fail),
        "unexpected doctor failures: {ok_checks:?}"
    );

    // Declare a missing external project -> doctor reports Fail.
    fs::write(
        root.join("jujilin.yaml"),
        "project:\n  name: demo\nexternal_projects:\n  - name: ghost\n    path: ./does-not-exist\n",
    )
    .unwrap();
    let fail_checks = run_doctor(root);
    assert!(fail_checks
        .iter()
        .any(|c| c.name == "external_projects" && c.status == CheckStatus::Fail));
}

#[test]
fn v2_shell_gate_live_sqlite_callgraph_and_portal() {
    use jujilin::config::DatabaseConfig;
    use jujilin::db::inspect_databases;
    use jujilin::portal::render_portal_html;

    let ws = tempdir().unwrap();
    let root = ws.path();
    let ext = ws.path().join("ext-api");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(&ext).unwrap();

    // Multi-repo call-graph: 1-hop `apply_discount` touches `discount_rate`; 2-hop `handle_patch` calls `apply_discount`.
    fs::write(
        root.join("src/orders.rs"),
        "pub fn apply_discount(discount_rate: f64) -> f64 { discount_rate }\n",
    )
    .unwrap();
    fs::write(
        ext.join("handler.rs"),
        "pub fn handle_patch() { apply_discount(0.1); }\n",
    )
    .unwrap();

    let run_id = "v2-run";
    let run_dir = jujilin::state::run_dir(root, run_id);
    let scope = Scope {
        task_id: run_id.to_string(),
        title: "v2 verification".to_string(),
        project_name: "demo".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec!["orders".to_string(), "discount_rate".to_string()],
        external_projects: vec![ExternalProjectEntry {
            name: "ext-api".to_string(),
            path: ext.to_string_lossy().to_string(),
            role: "API".to_string(),
            coupling: vec!["http:/orders".to_string()],
            source: "cli:ad-hoc".to_string(),
        }],
        created_at: "2026-12-30T00:00:00Z".to_string(),
    };
    let mut dossier = Dossier::starter(&scope);
    write_json(&run_dir.join("scope.json"), &scope).unwrap();
    write_json(&run_dir.join("dossier.json"), &dossier).unwrap();
    write_active_run(root, run_id).unwrap();

    let blast = scan_scope(&scope, &scope.symbols, 20, 100, false).unwrap();
    assert!(blast.call_graph.iter().any(|e| e.hop == 1 && e.caller_symbol == "apply_discount"));
    assert!(
        blast
            .call_graph
            .iter()
            .any(|e| e.hop == 2 && e.caller_symbol == "handle_patch" && e.caller_repo == "ext-api")
    );

    // Shell-edit gate blocks mutating shell commands before approval, allows read-only & jujilin commands.
    let mutating_shell = PreToolUseInput {
        cwd: Some(root.to_string_lossy().to_string()),
        workspace_paths: vec![],
        tool_call: Some(ToolCallPayload {
            name: "run_command".to_string(),
            args: serde_json::json!({ "CommandLine": "sed -i 's/a/b/' src/orders.rs" }),
        }),
        ..Default::default()
    };
    let readonly_shell = PreToolUseInput {
        cwd: Some(root.to_string_lossy().to_string()),
        workspace_paths: vec![],
        tool_call: Some(ToolCallPayload {
            name: "run_command".to_string(),
            args: serde_json::json!({ "CommandLine": "git status && rg discount_rate src/ 2>&1" }),
        }),
        ..Default::default()
    };
    assert_eq!(evaluate_pre_edit(&mutating_shell).decision, "deny");
    assert_eq!(evaluate_pre_edit(&readonly_shell).decision, "allow");

    // Live SQLite introspection (if `sqlite3` is available on PATH).
    let has_sqlite = Command::new("sqlite3").arg("--version").output().is_ok_and(|o| o.status.success());
    let live_db = if has_sqlite {
        let db_file = root.join("demo.db");
        let schema_sql = "\
CREATE TABLE orders (id INTEGER PRIMARY KEY, total REAL);
CREATE TABLE order_items (id INTEGER PRIMARY KEY, order_id INTEGER, FOREIGN KEY (order_id) REFERENCES orders(id) ON DELETE CASCADE);
CREATE VIEW v_orders AS SELECT id, total FROM orders;
CREATE TRIGGER trg_orders_touch AFTER UPDATE ON orders BEGIN SELECT 1; END;
";
        let st = Command::new("sqlite3")
            .arg(&db_file)
            .arg(schema_sql)
            .status()
            .unwrap();
        assert!(st.success());

        let rep = inspect_databases(
            root,
            &[DatabaseConfig {
                name: "demo_sqlite".to_string(),
                engine: "sqlite".to_string(),
                dsn: Some(db_file.to_string_lossy().to_string()),
                dsn_env: None,
                schemas: vec![],
                permissions: jujilin::config::DatabasePermissions::default(),
            }],
            &["orders".to_string()],
            false,
        );
        assert_eq!(rep.databases_inspected, 1);
        assert!(rep.objects.iter().any(|o| o.kind == "trigger"));
        assert!(rep.objects.iter().any(|o| o.kind == "view"));
        assert!(rep.objects.iter().any(|o| o.kind == "foreign_key" && o.definition.contains("CASCADE")));
        Some(rep)
    } else {
        None
    };

    // Render HTML book with call graph + live DB objects + portal archive.
    fill_valid_pre_edit_dossier(&scope, &mut dossier);
    write_json(&run_dir.join("dossier.json"), &dossier).unwrap();
    let branding = resolve_branding(root, None, None, None).unwrap();
    let sha = compute_run_hash(&scope, &dossier).unwrap();
    let html = render_html(&RenderContext {
        scope: &scope,
        dossier: &dossier,
        blast: Some(&blast),
        live_db: live_db.as_ref(),
        audit: None,
        diffs: &jujilin::diff::DiffBundle::default(),
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: &sha,
        approval: None,
        config_project_name: "demo",
        guidelines: &[],
        lang: jujilin::i18n::Lang::En,
        theme: jujilin::i18n::ThemeMode::Auto,
    });
    assert!(html.contains(r#"id="call-graph""#));
    if live_db.is_some() {
        assert!(html.contains(r#"id="live-db-objects""#));
        assert!(html.contains("trg_orders_touch"));
    }

    let portal_html = render_portal_html(root, &branding, "demo").unwrap();
    assert!(portal_html.contains("jujilin Verification Archive"));
    assert!(portal_html.contains("v2-run"));
}

#[test]
fn v02_scope_lock_record_cli_ci_check_and_book_upgrades() {
    use jujilin::ci::run_ci_check;
    use jujilin::config::JujilinConfig;

    let ws = tempdir().unwrap();
    let root = ws.path();
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.email", "t@example.com"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.name", "T"]).current_dir(root).status().unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/allowed.rs"), "pub fn a() {}\n").unwrap();
    fs::write(root.join("src/other.rs"), "pub fn b() {}\n").unwrap();
    Command::new("git").args(["add", "."]).current_dir(root).status().unwrap();
    Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(root).status().unwrap();

    fs::write(
        root.join("jujilin.yaml"),
        "project:\n  name: v02\nenforce_planned_files: true\nmodules:\n  core:\n    paths: ['src/**']\n",
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_jujilin");
    assert!(
        Command::new(bin)
            .args(["init", "--task", "r1", "--title", "Scope lock test", "--dir"])
            .arg(root)
            .status()
            .unwrap()
            .success()
    );

    // Populate complete dossier using atomic `jujilin record` commands!
    for args in [
        vec!["record", "problem", "--description", "Prevent unintended edits", "--risk", "HIGH"],
        vec!["record", "step", "--layer", "http", "--component", "Handler", "--location", "src/allowed.rs:1"],
        vec!["record", "diagnostic", "--root-cause", "Missing guard", "--proof", "Repro fails"],
        vec!["record", "edge-case", "--id", "EC-01", "--title", "Null input", "--scenario", "Empty body", "--mitigation", "Return 400", "--status", "verified"],
        vec!["record", "fix", "--strategy", "Guard allowed.rs only", "--file", "src/allowed.rs"],
    ] {
        let mut cmd = Command::new(bin);
        cmd.args(args).arg("--dir").arg(root);
        assert!(cmd.status().unwrap().success());
    }

    assert!(Command::new(bin).args(["render", "--stage", "pre-edit", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["approve", "--run", "r1", "--dir"]).arg(root).status().unwrap().success());

    // Scope lock allows editing src/allowed.rs and denies src/other.rs!
    let edit_allowed = PreToolUseInput {
        cwd: Some(root.to_string_lossy().to_string()),
        workspace_paths: vec![],
        tool_call: Some(ToolCallPayload {
            name: "edit_file".to_string(),
            args: serde_json::json!({ "Path": root.join("src/allowed.rs").to_string_lossy() }),
        }),
        ..Default::default()
    };
    let edit_other = PreToolUseInput {
        cwd: Some(root.to_string_lossy().to_string()),
        workspace_paths: vec![],
        tool_call: Some(ToolCallPayload {
            name: "edit_file".to_string(),
            args: serde_json::json!({ "Path": root.join("src/other.rs").to_string_lossy() }),
        }),
        ..Default::default()
    };
    assert_eq!(evaluate_pre_edit(&edit_allowed).decision, "allow");
    assert_eq!(evaluate_pre_edit(&edit_other).decision, "deny");

    // Edit allowed file, mark final, verify, render final HTML book (with split diff & approve note).
    fs::write(root.join("src/allowed.rs"), "pub fn a() { let _ = 1; }\n").unwrap();
    assert!(Command::new(bin).args(["record", "fix", "--stage", "final", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["verify", "--cmd", "echo ok", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["render", "--stage", "final", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["approve", "--run", "r1", "--dir"]).arg(root).status().unwrap().success());

    let final_html = fs::read_to_string(root.join(".jujilin/runs/r1/02-final-verification.html")).unwrap();
    assert!(final_html.contains("diff-table-split"));
    assert!(final_html.contains(r#"id="diff-mode-toggle""#));
    assert!(final_html.contains(r#"id="diff-filter""#));
    assert!(final_html.contains(r#"id="approve-note""#));

    // CI check passes and emits PR Markdown summary.
    let cfg = JujilinConfig::load_optional(root).unwrap();
    let ci_rep = run_ci_check(root, &cfg, Some("r1"), None, true, false);
    assert!(ci_rep.passed, "CI errors: {:?}", ci_rep.errors);
    assert!(ci_rep.touched_modules.contains(&"core".to_string()));
    assert!(ci_rep.to_markdown().contains("**PASSED**"));
}

#[test]
fn v03_git_policy_local_only_hides_without_touching_gitignore() {
    let ws = tempdir().unwrap();
    let root = ws.path();
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.email", "t@example.com"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.name", "T"]).current_dir(root).status().unwrap();
    fs::write(root.join("app.rs"), "fn main() {}\n").unwrap();
    Command::new("git").args(["add", "app.rs"]).current_dir(root).status().unwrap();
    Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(root).status().unwrap();

    run_setup(root, AdapterKind::All, true, false).unwrap();

    // `.gitignore` MUST NOT be created in local_only mode.
    assert!(!root.join(".gitignore").exists());
    // `.git/info/exclude` MUST contain jujilin managed entries.
    let exclude = fs::read_to_string(root.join(".git/info/exclude")).unwrap();
    assert!(exclude.contains("# >>> jujilin managed >>>"));
    assert!(exclude.contains(".jujilin/"));
    assert!(exclude.contains("jujilin.yaml"));
    // Working tree MUST appear completely clean to git!
    let status = Command::new("git")
        .args(["-C", &root.to_string_lossy(), "status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&status.stdout).trim().is_empty(),
        "expected clean git status, got: {}",
        String::from_utf8_lossy(&status.stdout)
    );
}

#[test]
fn v03_blind_audit_isolates_bias_and_gates_ci() {
    use jujilin::ci::run_ci_check;
    use jujilin::config::JujilinConfig;

    let ws = tempdir().unwrap();
    let root = ws.path();
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.email", "t@example.com"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.name", "T"]).current_dir(root).status().unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/app.rs"), "pub fn calc() -> i32 { 1 }\n").unwrap();
    Command::new("git").args(["add", "."]).current_dir(root).status().unwrap();
    Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(root).status().unwrap();

    // Previous agent edits src/app.rs and leaves a biased rationalization in dossier.json.
    fs::write(root.join("src/app.rs"), "pub fn calc() -> i32 { 2 }\n").unwrap();
    let bin = env!("CARGO_BIN_EXE_jujilin");

    assert!(Command::new(bin).args(["init", "--task", "aud-1", "--title", "Audit test", "--symbol", "calc", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["record", "problem", "--description", "Ensure calc returns 2", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["record", "step", "--layer", "domain", "--component", "calc", "--location", "src/app.rs:1", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["record", "diagnostic", "--root-cause", "BIASED_CLAIM_MARKER_123", "--proof", "BIASED_PROOF_MARKER_456", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["record", "edge-case", "--id", "EC-01", "--title", "Overflow", "--scenario", "Max int", "--mitigation", "BIASED_MITIGATION_789", "--status", "verified", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["record", "fix", "--strategy", "BIASED_FIX_000", "--stage", "final", "--dir"]).arg(root).status().unwrap().success());
    assert!(Command::new(bin).args(["verify", "--cmd", "echo ok", "--dir"]).arg(root).status().unwrap().success());

    // Generate blind audit brief: MUST contain real diff & requirement, MUST NOT leak prior agent's rationalizations!
    assert!(Command::new(bin).args(["audit", "brief", "--dir"]).arg(root).status().unwrap().success());
    let brief = fs::read_to_string(root.join(".jujilin/runs/aud-1/briefs/blind-audit.md")).unwrap();
    assert!(brief.contains("Anti-Bias Isolation Protocol"));
    assert!(brief.contains("Ensure calc returns 2"));
    assert!(brief.contains("pub fn calc() -> i32 { 2 }"));
    assert!(!brief.contains("BIASED_CLAIM_MARKER_123"));
    assert!(!brief.contains("BIASED_PROOF_MARKER_456"));
    assert!(!brief.contains("BIASED_MITIGATION_789"));
    assert!(!brief.contains("BIASED_FIX_000"));

    // Record independent PASS verdict and render final HTML book with Chapter 8 Independent Audit.
    assert!(
        Command::new(bin)
            .args([
                "audit", "record",
                "--verdict", "PASS",
                "--reviewer", "fresh-auditor",
                "--summary", "Verified independently",
                "--finding", "LOW|style|src/app.rs:1|Consider doc comment|Add rustdoc",
                "--dir",
            ])
            .arg(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(Command::new(bin).args(["render", "--stage", "final", "--dir"]).arg(root).status().unwrap().success());
    let html = fs::read_to_string(root.join(".jujilin/runs/aud-1/02-final-verification.html")).unwrap();
    assert!(html.contains(r#"data-chapter="audit""#));
    assert!(html.contains("fresh-auditor"));
    assert!(html.contains("Anti-Bias Guards Applied"));

    let cfg = JujilinConfig::load_optional(root).unwrap();
    assert!(run_ci_check(root, &cfg, Some("aud-1"), None, false, true).passed);

    // Mutate src/app.rs after audit -> CI --require-audit MUST fail due to stale diff SHA!
    fs::write(root.join("src/app.rs"), "pub fn calc() -> i32 { 3 }\n").unwrap();
    let stale_ci = run_ci_check(root, &cfg, Some("aud-1"), None, false, true);
    assert!(!stale_ci.passed);
    assert!(stale_ci.errors.iter().any(|e| e.contains("stale")));
}

#[test]
fn v04_incremental_scan_db_cache_and_book_polish() {
    use jujilin::cache::{cache_status, clear_cache};
    use jujilin::config::DatabaseConfig;
    use jujilin::db::inspect_databases_cached;

    let ws = tempdir().unwrap();
    let root = ws.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/orders.rs"),
        "pub fn update_order(discount_rate: f64) -> f64 { discount_rate }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/caller.rs"),
        "pub fn run() { update_order(0.1); }\n",
    )
    .unwrap();

    let scope = Scope {
        task_id: "c1".to_string(),
        title: "Cache test".to_string(),
        project_name: "demo".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec!["discount_rate".to_string()],
        external_projects: vec![],
        created_at: "2026-12-31T00:00:00Z".to_string(),
    };

    // First scan populates cache (misses > 0).
    let s1 = scan_scope(&scope, &scope.symbols, 20, 100, false).unwrap();
    assert!(s1.cache_misses > 0);
    // Second scan on unchanged files hits cache (hits > 0) and is deterministically ordered.
    let s2 = scan_scope(&scope, &scope.symbols, 20, 100, false).unwrap();
    assert!(s2.cache_hits > 0);
    assert_eq!(s1.matches.len(), s2.matches.len());
    assert_eq!(s1.call_graph, s2.call_graph);

    // DB TTL cache hits on second call without re-querying sqlite3.
    let has_sqlite = Command::new("sqlite3").arg("--version").output().is_ok_and(|o| o.status.success());
    if has_sqlite {
        let db_file = root.join("cache_test.db");
        let st = Command::new("sqlite3")
            .arg(&db_file)
            .arg("CREATE TABLE orders (id INT); CREATE VIEW v_orders AS SELECT id FROM orders;")
            .status()
            .unwrap();
        assert!(st.success());

        let db_cfg = vec![DatabaseConfig {
            name: "local_cache_db".to_string(),
            engine: "sqlite".to_string(),
            dsn: Some(db_file.to_string_lossy().to_string()),
            dsn_env: None,
            schemas: vec![],
            permissions: jujilin::config::DatabasePermissions::default(),
        }];
        let d1 = inspect_databases_cached(root, &db_cfg, &["orders".to_string()], false, 3600, false);
        assert_eq!(d1.cache_hits, 0);
        let d2 = inspect_databases_cached(root, &db_cfg, &["orders".to_string()], false, 3600, false);
        assert_eq!(d2.cache_hits, 1);
        assert_eq!(d2.objects.len(), d1.objects.len());
        let d3 = inspect_databases_cached(root, &db_cfg, &["orders".to_string()], false, 3600, true);
        assert_eq!(d3.cache_hits, 0);
    }

    let st = cache_status(root);
    assert!(st.exists);
    assert!(st.file_def_entries > 0);
    assert!(clear_cache(root).unwrap());
    assert!(!cache_status(root).exists);

    // HTML book includes print button and Audit Verdict KPI card.
    let mut dossier = Dossier::starter(&scope);
    fill_valid_pre_edit_dossier(&scope, &mut dossier);
    let branding = resolve_branding(root, None, None, None).unwrap();
    let html = render_html(&RenderContext {
        scope: &scope,
        dossier: &dossier,
        blast: Some(&s2),
        live_db: None,
        audit: None,
        diffs: &jujilin::diff::DiffBundle::default(),
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: "abcdef1234567890",
        approval: None,
        config_project_name: "demo",
        guidelines: &[],
        lang: jujilin::i18n::Lang::En,
        theme: jujilin::i18n::ThemeMode::Auto,
    });
    assert!(html.contains(r#"id="print-btn""#));
    assert!(html.contains("Audit Verdict"));
}

#[test]
fn self_install_copies_binary_to_target_dir() {
    use jujilin::installer::install_self;

    let ws = tempdir().unwrap();
    let dst_dir = ws.path().join("bin");
    let res = install_self(Some(&dst_dir)).unwrap();
    assert!(res.copied);
    assert!(res.target_path.exists());
    // Re-running succeeds idempotently.
    let res2 = install_self(Some(&dst_dir)).unwrap();
    assert!(res2.target_path.exists());
}

#[test]
fn v05_tui_vim_navigation_and_ex_commands() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use jujilin::tui::{AppState, DetailTab, InputMode, Pane};

    let press = |code: KeyCode| KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press);
    let release = |code: KeyCode| KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Release);

    let ws = tempdir().unwrap();
    let root = ws.path();
    fs::write(
        root.join("jujilin.yaml"),
        "# keep comment\nproject:\n  name: tui-demo\nstrict_gate: false\nenforce_planned_files: false\n",
    )
    .unwrap();

    // Create two runs: run-a (valid pre-edit) and run-b (starter/blocked).
    for (id, title, valid) in [
        ("run-a", "Alpha valid run", true),
        ("run-b", "Beta blocked run", false),
    ] {
        let rdir = jujilin::state::run_dir(root, id);
        let scope = Scope {
            task_id: id.to_string(),
            title: title.to_string(),
            project_name: "tui-demo".to_string(),
            primary_repo: root.to_string_lossy().to_string(),
            modules: vec![],
            symbols: vec![],
            external_projects: vec![],
            created_at: "2026-12-31T00:00:00Z".to_string(),
        };
        let mut dossier = Dossier::starter(&scope);
        if valid {
            fill_valid_pre_edit_dossier(&scope, &mut dossier);
        }
        write_json(&rdir.join("scope.json"), &scope).unwrap();
        write_json(&rdir.join("dossier.json"), &dossier).unwrap();
    }
    write_active_run(root, "run-a").unwrap();

    let mut app = AppState::new(root).unwrap();
    assert_eq!(app.filtered_count(), 2);
    assert_eq!(app.selected_run().unwrap().task_id, "run-a");

    // Release events are ignored (Windows double-fire protection).
    app.handle_key(release(KeyCode::Char('j')));
    assert_eq!(app.selected_run().unwrap().task_id, "run-a");

    // Vim j/k/gg/G navigation.
    app.handle_key(press(KeyCode::Char('j')));
    assert_eq!(app.selected_run().unwrap().task_id, "run-b");
    app.handle_key(press(KeyCode::Char('k')));
    assert_eq!(app.selected_run().unwrap().task_id, "run-a");
    app.handle_key(press(KeyCode::Char('G')));
    assert_eq!(app.selected_run().unwrap().task_id, "run-b");
    app.handle_key(press(KeyCode::Char('g')));
    app.handle_key(press(KeyCode::Char('g')));
    assert_eq!(app.selected_run().unwrap().task_id, "run-a");

    // Pane & tab switching via h/l/Tab/1-6.
    app.handle_key(press(KeyCode::Tab));
    assert_eq!(app.focus(), Pane::Detail);
    app.handle_key(press(KeyCode::Char('l')));
    assert_eq!(app.tab(), DetailTab::Workflow);
    app.handle_key(press(KeyCode::Char('h')));
    assert_eq!(app.tab(), DetailTab::Overview);
    app.handle_key(press(KeyCode::Char('4')));
    assert_eq!(app.tab(), DetailTab::EdgeCases);

    // Search filter `/` and Esc clear.
    app.handle_key(press(KeyCode::Char('/')));
    assert_eq!(app.mode(), &InputMode::Search);
    app.handle_key(press(KeyCode::Char('b')));
    app.handle_key(press(KeyCode::Char('e')));
    app.handle_key(press(KeyCode::Char('t')));
    app.handle_key(press(KeyCode::Char('a')));
    app.handle_key(press(KeyCode::Enter));
    assert_eq!(app.filtered_count(), 1);
    assert_eq!(app.selected_run().unwrap().task_id, "run-b");
    app.handle_key(press(KeyCode::Char('/')));
    app.handle_key(press(KeyCode::Esc));
    assert_eq!(app.filtered_count(), 2);

    // Help overlay `?`.
    app.handle_key(press(KeyCode::Char('?')));
    assert_eq!(app.mode(), &InputMode::Help);
    app.handle_key(press(KeyCode::Esc));
    assert_eq!(app.mode(), &InputMode::Normal);

    // Ex-commands: `:use run-a`, `:render pre`, `:approve`, `:audit`, `:strict`, `:lock`, `:q`.
    app.execute_command("use run-a");
    assert_eq!(app.active_run(), Some("run-a"));

    app.execute_command("render pre");
    assert!(root.join(".jujilin/runs/run-a/01-pre-edit-review.html").exists());

    app.execute_command("approve Looks great");
    assert!(root.join(".jujilin/runs/run-a/approval.json").exists());

    app.execute_command("audit");
    assert!(root.join(".jujilin/runs/run-a/briefs/blind-audit.md").exists());

    app.execute_command("strict");
    assert!(app.config().strict_gate);
    app.execute_command("lock");
    assert!(app.config().enforce_planned_files);
    let yaml = fs::read_to_string(root.join("jujilin.yaml")).unwrap();
    assert!(yaml.contains("# keep comment"));
    assert!(yaml.contains("strict_gate: true"));
    assert!(yaml.contains("enforce_planned_files: true"));

    app.execute_command("q");
    assert!(app.should_quit());
}

#[test]
fn v05_spanish_unicode_symbols_latin1_and_utf16_support() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use jujilin::diff::collect_diffs;
    use jujilin::tui::AppState;

    let ws = tempdir().unwrap();
    let root = ws.path();
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.email", "t@example.com"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.name", "T"]).current_dir(root).status().unwrap();

    // 1. UTF-8 file where byte offset 6 lands inside a multi-byte Spanish character (`ñ`, `í`, `ó`).
    let accented_dir = root.join("src/módulo facturación");
    fs::create_dir_all(&accented_dir).unwrap();
    let accented_path = accented_dir.join("cálculo_año.sql");
    fs::write(
        &accented_path,
        "-- año fiscal\n-- día hábil\n// código de facturación\nSELECT * FROM facturación;\n",
    )
    .unwrap();
    Command::new("git").args(["add", "."]).current_dir(root).status().unwrap();
    Command::new("git").args(["commit", "-q", "-m", "inicial"]).current_dir(root).status().unwrap();

    // Modify accented file with spaces to verify unescaped git diff paths.
    fs::write(
        &accented_path,
        "-- año fiscal\n-- día hábil\n// código de facturación\nSELECT total, año FROM facturación WHERE cliente = 'Peña';\n",
    )
    .unwrap();

    // 2. Legacy Windows-1252 / Latin-1 encoded SQL file (0xF3 = ó, 0xF1 = ñ, 0x80 = €).
    let cp1252_sql: &[u8] = &[
        b'C', b'R', b'E', b'A', b'T', b'E', b' ', b'P', b'R', b'O', b'C', b'E', b'D', b'U', b'R', b'E', b' ',
        b's', b'p', b'_', b'f', b'a', b'c', b't', b'u', b'r', b'a', b'c', b'i', 0xF3, b'n', b'\n',
        b'U', b'P', b'D', b'A', b'T', b'E', b' ', b'f', b'a', b'c', b't', b'u', b'r', b'a', b'c', b'i', 0xF3, b'n',
        b' ', b'S', b'E', b'T', b' ', b'm', b'o', b'n', b'e', b'd', b'a', b' ', b'=', b' ', b'\'', 0x80, b'\'', b'\n',
        b'f', b'u', b'n', b'c', b't', b'i', b'o', b'n', b' ', b'c', b'a', b'l', b'c', b'u', b'l', b'a', b'r', b'_',
        b'c', b'o', b'm', b'i', b's', b'i', 0xF3, b'n', b'(', b')', b' ', b'{', b' ', b'a', 0xF1, b'o', b';',
        b' ', b'F', b'A', b'C', b'T', b'U', b'R', b'A', b'C', b'I', 0xD3, b'N', b';', b' ', b'}', b'\n',
    ];
    fs::write(root.join("src/legacy_cp1252.sql"), cp1252_sql).unwrap();

    // 3. UTF-16 LE BOM SQL file (e.g. SSMS export).
    let utf16_text = "CREATE TRIGGER trg_año ON facturación\nBEGIN SELECT 1; END;\n";
    let mut utf16_bytes = vec![0xFF, 0xFE];
    for unit in utf16_text.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(root.join("src/ssms_utf16.sql"), &utf16_bytes).unwrap();

    let scope = Scope {
        task_id: "es-1".to_string(),
        title: "Revisión de FACTURACIÓN y año".to_string(),
        project_name: "demo-es".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec!["facturación".to_string()],
        external_projects: vec![],
        created_at: "2026-12-31T00:00:00Z".to_string(),
    };

    // Scan must not panic on UTF-8 byte boundary 6 and must decode both CP1252 & UTF-16 LE files.
    let blast = scan_scope(&scope, &scope.symbols, 20, 100, false).unwrap();
    assert!(
        blast.matches.iter().any(|m| m.path.contains("legacy_cp1252.sql")),
        "expected CP1252 match, got: {:?}",
        blast.matches
    );
    assert!(
        blast.matches.iter().any(|m| m.path.contains("legacy_cp1252.sql") && m.snippet.contains('€')),
        "expected € decoded from CP1252 0x80"
    );
    assert!(
        blast.matches.iter().any(|m| m.path.contains("ssms_utf16.sql")),
        "expected UTF-16 LE BOM match, got: {:?}",
        blast.matches
    );
    assert!(
        blast.sql_findings.iter().any(|f| f.kind == "stored_proc" && f.path.contains("legacy_cp1252.sql")),
        "expected stored_proc finding in CP1252 file, got: {:?}",
        blast.sql_findings
    );
    assert!(
        blast.sql_findings.iter().any(|f| f.kind == "write_update" && f.path.contains("legacy_cp1252.sql")),
        "expected write_update finding in CP1252 file, got: {:?}",
        blast.sql_findings
    );
    assert!(
        blast.sql_findings.iter().any(|f| f.kind == "trigger" && f.path.contains("ssms_utf16.sql")),
        "expected trigger finding in UTF-16 LE file, got: {:?}",
        blast.sql_findings
    );
    assert!(
        blast.call_graph.iter().any(|e| e.caller_symbol == "calcular_comisión"),
        "expected Unicode call-graph identifier 'calcular_comisión', got: {:?}",
        blast.call_graph
    );

    // Git diff must preserve unescaped Spanish path with spaces.
    let diffs = collect_diffs(&scope).unwrap();
    assert!(
        diffs
            .files
            .iter()
            .any(|f| f.path == "src/módulo facturación/cálculo_año.sql"),
        "expected unescaped accented path with spaces, got: {:?}",
        diffs.files.iter().map(|f| &f.path).collect::<Vec<_>>()
    );

    // HTML book renders Spanish accents cleanly.
    let mut dossier = Dossier::starter(&scope);
    fill_valid_pre_edit_dossier(&scope, &mut dossier);
    let branding = resolve_branding(root, None, None, None).unwrap();
    let html = render_html(&RenderContext {
        scope: &scope,
        dossier: &dossier,
        blast: Some(&blast),
        live_db: None,
        audit: None,
        diffs: &diffs,
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: "abcdef1234567890",
        approval: None,
        config_project_name: "demo-es",
        guidelines: &[],
        lang: jujilin::i18n::Lang::Es,
        theme: jujilin::i18n::ThemeMode::Auto,
    });
    assert!(html.contains("src/módulo facturación/cálculo_año.sql"));
    assert!(html.contains("Peña"));

    // TUI search matches uppercase `FACTURACIÓN` with lowercase query `facturación`.
    let rdir = jujilin::state::run_dir(root, "es-1");
    write_json(&rdir.join("scope.json"), &scope).unwrap();
    write_json(&rdir.join("dossier.json"), &dossier).unwrap();
    write_active_run(root, "es-1").unwrap();

    let press = |code: KeyCode| KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press);
    let mut app = AppState::new(root).unwrap();
    app.handle_key(press(KeyCode::Char('/')));
    for ch in "facturación".chars() {
        app.handle_key(press(KeyCode::Char(ch)));
    }
    app.handle_key(press(KeyCode::Enter));
    assert_eq!(app.filtered_count(), 1);
    assert_eq!(app.selected_run().unwrap().task_id, "es-1");
}

#[test]
fn v06_i18n_human_labels_dark_theme_and_delegation_routing() {
    use jujilin::analyzers::SqlFinding;
    use jujilin::audit::build_blind_audit_brief_with_options;
    use jujilin::brief::build_repo_brief_with_options;
    use jujilin::config::RoutingConfig;
    use jujilin::i18n::{Lang, ThemeMode, detect_lang_from_text};
    use jujilin::portal::render_portal_html_with_options;
    use jujilin::scanner::{BlastRadiusReport, ScanMatch};

    let ws = tempdir().unwrap();
    let root = ws.path();
    run_setup(root, AdapterKind::Antigravity, false, false).unwrap();

    // Setup scaffolds language, routing, and delegation rules in SKILL.md & AGENTS.md.
    let yaml = fs::read_to_string(root.join("jujilin.yaml")).unwrap();
    assert!(yaml.contains("language: \"auto\""));
    assert!(yaml.contains("routing:"));
    let skill = fs::read_to_string(root.join(".agents/skills/jujilin-verify/SKILL.md")).unwrap();
    assert!(skill.contains("Low model / Low effort"));
    assert!(skill.contains("High model / High effort"));
    let agents = fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(agents.contains("low-tier / low-effort"));
    assert!(agents.contains("high-tier / high-effort"));

    // Spanish auto-detection.
    assert_eq!(
        detect_lang_from_text("Revisión de actualización en el módulo de facturación del cliente"),
        Lang::Es
    );
    assert_eq!(
        detect_lang_from_text("Fix discount calculation bug in orders table"),
        Lang::En
    );

    let scope_es = Scope {
        task_id: "es-06".to_string(),
        title: "Revisión de actualización en facturación".to_string(),
        project_name: "erp-es".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec!["facturación".to_string()],
        external_projects: vec![],
        created_at: "2026-12-31T00:00:00Z".to_string(),
    };
    let mut dossier = Dossier::starter(&scope_es);
    dossier.language = "es".to_string();
    dossier.edge_cases[0].status = "needs_human_check".to_string();
    dossier.edge_cases[0].title = "Nulos en cliente".to_string();
    dossier.edge_cases[0].scenario = "Cuando falta RFC".to_string();
    dossier.edge_cases[0].mitigation = "Validar antes de guardar".to_string();

    let blast = BlastRadiusReport {
        generated_at: "2026-12-31T00:00:00Z".to_string(),
        symbols: vec!["facturación".to_string()],
        repos_scanned: 1,
        total_matches: 2,
        truncated: false,
        warnings: vec![],
        matches: vec![
            ScanMatch {
                repo: "primary".to_string(),
                path: "src/facturacion.sql".to_string(),
                line: 10,
                symbol: "facturación".to_string(),
                snippet: "UPDATE facturación SET total = 0".to_string(),
            },
            ScanMatch {
                repo: "primary".to_string(),
                path: "src/sp.sql".to_string(),
                line: 3,
                symbol: "facturación".to_string(),
                snippet: "CREATE PROCEDURE sp_facturación".to_string(),
            },
        ],
        sql_findings: vec![
            SqlFinding {
                repo: "primary".to_string(),
                path: "src/sp.sql".to_string(),
                line: 3,
                kind: "stored_proc".to_string(),
                entity: "facturación".to_string(),
                snippet: "CREATE PROCEDURE sp_facturación".to_string(),
            },
            SqlFinding {
                repo: "primary".to_string(),
                path: "src/facturacion.sql".to_string(),
                line: 10,
                kind: "write_update".to_string(),
                entity: "facturación".to_string(),
                snippet: "UPDATE facturación SET total = 0".to_string(),
            },
        ],
        contract_findings: vec![],
        call_graph: vec![],
        cache_hits: 0,
        cache_misses: 0,
    };

    let branding = resolve_branding(root, None, None, None).unwrap();

    // Spanish HTML book with forced dark theme.
    let html_es = render_html(&RenderContext {
        scope: &scope_es,
        dossier: &dossier,
        blast: Some(&blast),
        live_db: None,
        audit: None,
        diffs: &jujilin::diff::DiffBundle::default(),
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: "abcdef1234567890",
        approval: None,
        config_project_name: "erp-es",
        guidelines: &[],
        lang: Lang::Es,
        theme: ThemeMode::Dark,
    });
    assert!(html_es.contains(r#"lang="es""#));
    assert!(html_es.contains(r#"data-theme="dark""#));
    assert!(html_es.contains(r#"data-default-theme="dark""#));
    assert!(html_es.contains("color-scheme: dark"));
    assert!(html_es.contains("prefers-color-scheme: dark"));
    assert!(html_es.contains("Resumen y Problema"));
    assert!(html_es.contains("Casos Borde e Invariantes"));
    assert!(html_es.contains("Aprobación Humana"));
    assert!(html_es.contains("Requiere revisión humana"));
    assert!(html_es.contains("Procedimiento almacenado"));
    assert!(html_es.contains("Actualización SQL"));
    // No raw snake_case token in visible banner/badges!
    assert!(!html_es.contains("<code>needs_human_check</code>"));
    assert!(!html_es.contains(">STORED_PROC<"));
    assert!(!html_es.contains(">WRITE_UPDATE<"));

    // English HTML book uses human-readable labels too.
    let html_en = render_html(&RenderContext {
        scope: &scope_es,
        dossier: &dossier,
        blast: Some(&blast),
        live_db: None,
        audit: None,
        diffs: &jujilin::diff::DiffBundle::default(),
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: "abcdef1234567890",
        approval: None,
        config_project_name: "erp-en",
        guidelines: &[],
        lang: Lang::En,
        theme: ThemeMode::Auto,
    });
    assert!(html_en.contains("Needs Human Review"));
    assert!(html_en.contains("Stored Procedure"));
    assert!(html_en.contains("SQL Update"));
    assert!(html_en.contains("Pre-Edit Review"));
    assert!(!html_en.contains("<code>needs_human_check</code>"));

    // Portal supports localized Spanish + dark theme + OS preference script.
    let portal_es =
        render_portal_html_with_options(root, &branding, "erp-es", Lang::Es, ThemeMode::Dark)
            .unwrap();
    assert!(portal_es.contains(r#"lang="es""#));
    assert!(portal_es.contains(r#"data-theme="dark""#));
    assert!(portal_es.contains("Archivo de Verificación jujilin"));
    assert!(portal_es.contains("prefers-color-scheme: dark"));

    // Delegation routing: scoped brief with hits -> Low / Low; no scan context -> High / High; blind audit -> High / High.
    let routing = RoutingConfig::default();
    let scoped_brief_es =
        build_repo_brief_with_options(&scope_es, Some(&blast), "primary", Lang::Es, &routing);
    assert!(scoped_brief_es.contains("Delegación Recomendada de Modelo y Esfuerzo"));
    assert!(scoped_brief_es.contains("`Bajo`"));
    assert!(scoped_brief_es.contains("Procedimiento almacenado"));

    let no_ctx_brief_en =
        build_repo_brief_with_options(&scope_es, None, "primary", Lang::En, &routing);
    assert!(no_ctx_brief_en.contains("Recommended Model & Effort Delegation"));
    assert!(no_ctx_brief_en.contains("`High`"));

    let blind_brief = build_blind_audit_brief_with_options(
        &scope_es,
        &dossier,
        &jujilin::diff::DiffBundle::default(),
        Some(&blast),
        None,
        None,
        &[],
        Lang::En,
        &routing,
    );
    assert!(blind_brief.contains("Recommended Model & Effort Delegation"));
    assert!(blind_brief.contains("`High`"));
}

#[test]
fn v06_rich_edge_cases_and_non_destructive_workspace_update() {
    use jujilin::doctor::{CheckStatus, run_doctor};
    use jujilin::i18n::{Lang, ThemeMode};
    use jujilin::tui::AppState;
    use jujilin::updater::{check_workspace_status, is_newer_version};

    // 1. Semver comparison helper.
    assert!(is_newer_version("v0.6.0", "0.5.0"));
    assert!(is_newer_version("1.0.0", "0.9.9"));
    assert!(!is_newer_version("v0.6.0", "0.6.0"));
    assert!(!is_newer_version("0.5.9", "0.6.0"));

    // 2. Rich edge-case recording via CLI flags and HTML rendering.
    let ws = tempdir().unwrap();
    let root = ws.path();
    let bin = env!("CARGO_BIN_EXE_jujilin");
    assert!(
        Command::new(bin)
            .args(["init", "--task", "ec-rich", "--title", "Rich edge cases", "--dir"])
            .arg(root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(bin)
            .args([
                "record",
                "edge-case",
                "--id",
                "EC-99",
                "--category",
                "concurrency",
                "--title",
                "Double submit race",
                "--severity",
                "HIGH",
                "--scenario",
                "User clicks Save twice before first response finishes",
                "--context",
                "Both POST requests hit update_order simultaneously without idempotency key",
                "--example",
                "POST /orders/42 {\"total\": 100}\nPOST /orders/42 {\"total\": 100}",
                "--expected",
                "Second request is deduplicated or rejected with 409 Conflict",
                "--ref",
                "src/orders.rs:42",
                "--mitigation",
                "Require Idempotency-Key header and unique DB index",
                "--status",
                "needs_human_check",
                "--dir",
            ])
            .arg(root)
            .status()
            .unwrap()
            .success()
    );

    let rdir = jujilin::state::run_dir(root, "ec-rich");
    let scope: Scope = jujilin::state::read_json(&rdir.join("scope.json")).unwrap();
    let dossier: Dossier = jujilin::state::read_json(&rdir.join("dossier.json")).unwrap();
    assert_eq!(dossier.edge_cases[0].references, vec!["src/orders.rs:42"]);
    let branding = resolve_branding(root, None, None, None).unwrap();
    let html = render_html(&RenderContext {
        scope: &scope,
        dossier: &dossier,
        blast: None,
        live_db: None,
        audit: None,
        diffs: &jujilin::diff::DiffBundle::default(),
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: "abcdef1234567890",
        approval: None,
        config_project_name: "demo",
        guidelines: &[],
        lang: Lang::En,
        theme: ThemeMode::Auto,
    });
    assert!(html.contains("Context:"));
    assert!(html.contains("Both POST requests hit update_order"));
    assert!(html.contains("Concrete Example:"));
    assert!(html.contains("Expected Behavior:"));
    assert!(html.contains("409 Conflict"));
    assert!(html.contains("src/orders.rs:42"));

    // 3. Older workspace drift detection & non-destructive upgrade via TUI `:update-hooks`.
    fs::create_dir_all(root.join(".agents/skills/jujilin-verify")).unwrap();
    fs::write(
        root.join("jujilin.yaml"),
        "# user custom comment\nproject:\n  name: legacy-erp\nstrict_gate: true\n",
    )
    .unwrap();
    fs::write(
        root.join(".agents/hooks.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "my-custom-hook": { "Stop": [] },
            "jujilin-gate": { "PreToolUse": [{ "matcher": "edit_file", "hooks": [] }] }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(root.join(".agents/skills/jujilin-verify/SKILL.md"), "# old skill\n").unwrap();
    fs::write(root.join("AGENTS.md"), "# MY CUSTOM TEAM RULES\n").unwrap();
    write_json(
        &root.join(".jujilin/setup-meta.json"),
        &jujilin::updater::SetupMeta {
            cli_version: "0.4.0".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            adapters: vec!["antigravity".to_string()],
        },
    )
    .unwrap();

    let st_before = check_workspace_status(root);
    assert!(st_before.configured);
    assert!(st_before.needs_update);
    let checks = run_doctor(root);
    assert!(
        checks
            .iter()
            .any(|c| c.name == "setup_version" && c.status == CheckStatus::Warn)
    );

    let mut app = AppState::new(root).unwrap();
    assert!(app.workspace_status().needs_update);
    app.execute_command("update-hooks");
    assert!(!app.workspace_status().needs_update);

    // Custom hook, AGENTS.md, and jujilin.yaml comments/settings MUST be preserved.
    let hooks_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join(".agents/hooks.json")).unwrap()).unwrap();
    assert!(hooks_after.get("my-custom-hook").is_some());
    assert!(
        hooks_after["jujilin-gate"]["PreToolUse"][0]["matcher"]
            .as_str()
            .unwrap()
            .contains("run_command")
    );
    assert_eq!(
        fs::read_to_string(root.join("AGENTS.md")).unwrap(),
        "# MY CUSTOM TEAM RULES\n"
    );
    let yaml_after = fs::read_to_string(root.join("jujilin.yaml")).unwrap();
    assert!(yaml_after.contains("# user custom comment"));
    assert!(yaml_after.contains("strict_gate: true"));
    assert!(yaml_after.contains("language: \"auto\""));
    assert!(yaml_after.contains("routing:"));
}

#[test]
fn v061_cached_auto_update_check_and_tui_badge() {
    use jujilin::config::UpdatesConfig;
    use jujilin::tui::AppState;
    use jujilin::updater::{
        CachedReleaseCheck, is_cache_fresh, read_cached_release, release_from_cache_path,
        update_check_disabled, write_cached_release,
    };

    let ws = tempdir().unwrap();
    let cache_file = ws.path().join("update-check.json");

    // Disabled config suppresses background checks.
    assert!(update_check_disabled(&UpdatesConfig {
        auto_check: false,
        check_interval_hours: 24,
    }));

    // Write a newer release entry and verify freshness + update detection (zero network).
    let entry_new = CachedReleaseCheck {
        checked_at_unix: 1_700_000_000,
        latest_version: "v9.9.9".to_string(),
        release_url: "https://github.com/OsqY/jujilin/releases/tag/v9.9.9".to_string(),
    };
    write_cached_release(&cache_file, &entry_new).unwrap();
    let loaded = read_cached_release(&cache_file).unwrap();
    assert_eq!(loaded.latest_version, "v9.9.9");
    assert!(is_cache_fresh(&loaded, 24, 1_700_000_000 + 3600));
    assert!(!is_cache_fresh(&loaded, 24, 1_700_000_000 + 25 * 3600));

    let rc_new = release_from_cache_path(&cache_file).unwrap();
    assert!(rc_new.update_available);
    assert_eq!(rc_new.latest_version, "v9.9.9");

    // TUI loads cached release state and surfaces it for the header badge.
    let mut app = AppState::new(ws.path()).unwrap();
    app.load_cached_release_from(&cache_file);
    assert!(app.available_release().unwrap().update_available);
    assert_eq!(app.available_release().unwrap().latest_version, "v9.9.9");

    // Older cached version reports update_available = false.
    write_cached_release(
        &cache_file,
        &CachedReleaseCheck {
            checked_at_unix: 1_700_000_000,
            latest_version: "v0.1.0".to_string(),
            release_url: "https://github.com/OsqY/jujilin/releases/tag/v0.1.0".to_string(),
        },
    )
    .unwrap();
    assert!(!release_from_cache_path(&cache_file).unwrap().update_available);
}

#[test]
fn v07_claude_exit2_smart_verify_risk_budget_worktree_and_tui_diff() {
    use jujilin::ci::run_ci_check;
    use jujilin::config::JujilinConfig;
    use jujilin::diff::collect_diffs;
    use jujilin::risk::assess_diff_risk;
    use jujilin::tui::AppState;
    use jujilin::verify::select_smart_commands;
    use jujilin::worktree::{clean_worktree, create_worktree, list_worktrees};
    use std::io::Write;
    use std::process::Stdio;

    let ws = tempdir().unwrap();
    let root = ws.path();
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.email", "t@example.com"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.name", "T"]).current_dir(root).status().unwrap();
    fs::create_dir_all(root.join("src/billing")).unwrap();
    fs::write(root.join("src/billing/invoice.rs"), "pub fn total() -> i32 { 1 }\n").unwrap();
    Command::new("git").args(["add", "."]).current_dir(root).status().unwrap();
    Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(root).status().unwrap();

    fs::write(
        root.join("jujilin.yaml"),
        r#"project:
  name: v07-demo
strict_gate: true
budget:
  max_files: 1
  max_lines: 10
  warn_churn_commits: 1
modules:
  billing:
    paths: ["src/billing/**"]
    verify_commands: ["echo billing-ok"]
  other:
    paths: ["src/other/**"]
    verify_commands: ["echo other-should-not-run"]
"#,
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_jujilin");

    // 1. Claude Code `--protocol claude` returns exit code 2 + stderr on block.
    let mut child = Command::new(bin)
        .args(["gate", "pre-edit", "--protocol", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = serde_json::json!({
        "cwd": root.to_string_lossy(),
        "tool_name": "Edit",
        "tool_input": { "file_path": root.join("src/billing/invoice.rs").to_string_lossy() }
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2), "expected exit 2 for Claude hook deny");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("strict_gate"),
        "expected stderr reason, got: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 2. Smart module-targeted verify selects only `billing`.
    assert!(
        Command::new(bin)
            .args(["init", "--task", "v07-run", "--title", "v0.7 test", "--dir"])
            .arg(root)
            .status()
            .unwrap()
            .success()
    );
    fs::write(root.join("src/billing/invoice.rs"), "pub fn total() -> i32 { 2 }\n").unwrap();
    let scope: Scope =
        jujilin::state::read_json(&jujilin::state::run_dir(root, "v07-run").join("scope.json"))
            .unwrap();
    let diffs = collect_diffs(&scope).unwrap();
    let cfg = JujilinConfig::load_optional(root).unwrap();
    let (mods, smart_cmds) = select_smart_commands(&cfg, &diffs);
    assert_eq!(mods, vec!["billing".to_string()]);
    assert_eq!(smart_cmds, vec!["echo billing-ok".to_string()]);

    // 3. Diff-risk churn hotspot + budget enforcement in CI check.
    fs::write(root.join("src/extra.rs"), "pub fn extra() {}\n").unwrap();
    Command::new("git").args(["add", "src/extra.rs"]).current_dir(root).status().unwrap();
    let diffs2 = collect_diffs(&scope).unwrap();
    let risk_rep = assess_diff_risk(root, &diffs2, None, &cfg.budget);
    assert!(!risk_rep.hotspots.is_empty());
    assert!(!risk_rep.budget_violations.is_empty());
    let ci_rep = run_ci_check(root, &cfg, Some("v07-run"), None, false, false);
    assert!(!ci_rep.passed);
    assert!(
        ci_rep.errors.iter().any(|e| e.contains("budget.max_files")),
        "expected budget.max_files error, got: {:?}",
        ci_rep.errors
    );

    // 4. Isolated Git worktree create -> list -> clean.
    let wt_path = create_worktree(root, "wt-1", None, None).unwrap();
    assert!(wt_path.exists());
    let listed = list_worktrees(root).unwrap();
    assert!(listed.contains("wt-1"));
    clean_worktree(root, "wt-1", true).unwrap();
    assert!(!wt_path.exists());

    // 5. TUI loads real diffs and `:ec-status` updates edge case status in dossier.json.
    let mut app = AppState::new(root).unwrap();
    assert!(!app.selected_run().unwrap().diffs.files.is_empty());
    app.execute_command("ec-status EC-01 verified Confirmed in TUI");
    let updated: Dossier =
        jujilin::state::read_json(&jujilin::state::run_dir(root, "v07-run").join("dossier.json"))
            .unwrap();
    assert_eq!(updated.edge_cases[0].status, "verified");
    assert_eq!(updated.edge_cases[0].resolution_note, "Confirmed in TUI");
}

#[test]
fn v071_project_and_module_custom_guidelines_in_html_and_brief() {
    use jujilin::brief::append_guidelines_section;
    use jujilin::config::JujilinConfig;
    use jujilin::i18n::{Lang, ThemeMode};

    let ws = tempdir().unwrap();
    let root = ws.path();
    fs::write(
        root.join("jujilin.yaml"),
        r#"project:
  name: erp-acme
guidelines:
  - "Never drop audit columns on UPDATE"
  - title: "Preserve rounding precision"
    severity: "HIGH"
    category: "compliance"
    description: "Keep DECIMAL(18,4) across tax calculations."
    check_item: "Verified DECIMAL(18,4) precision"
    require_signoff: true
  - title: "Inventory-only rule"
    modules: ["inventory"]
    description: "Must not show up in billing runs."
external_projects:
  - name: tax-adapter
    path: ../tax-adapter
    guidelines:
      - "Validate tax payload schema v2"
modules:
  billing:
    paths: ["src/billing/**"]
    guidelines:
      - "Keep invoice sequence monotonic"
"#,
    )
    .unwrap();

    let cfg = JujilinConfig::load_optional(root).unwrap();
    let scope = Scope {
        task_id: "g-1".to_string(),
        title: "Billing rounding".to_string(),
        project_name: "erp-acme".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec!["billing".to_string()],
        symbols: vec![],
        external_projects: vec![ExternalProjectEntry {
            name: "tax-adapter".to_string(),
            path: "../tax-adapter".to_string(),
            role: "Tax sync".to_string(),
            coupling: vec!["http:/tax".to_string()],
            source: "config:global".to_string(),
        }],
        created_at: "2026-12-31T00:00:00Z".to_string(),
    };

    let resolved = cfg.resolve_guidelines(&scope);
    assert_eq!(resolved.len(), 4, "got: {resolved:?}");
    assert!(resolved.iter().all(|g| g.title != "Inventory-only rule"));

    let mut dossier = Dossier::starter(&scope);
    fill_valid_pre_edit_dossier(&scope, &mut dossier);
    let branding = resolve_branding(root, None, None, None).unwrap();

    let html_en = render_html(&RenderContext {
        scope: &scope,
        dossier: &dossier,
        blast: None,
        live_db: None,
        audit: None,
        diffs: &jujilin::diff::DiffBundle::default(),
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: "abcdef1234567890",
        approval: None,
        config_project_name: "erp-acme",
        guidelines: &resolved,
        lang: Lang::En,
        theme: ThemeMode::Auto,
    });
    assert!(html_en.contains(r#"id="project-guidelines""#));
    assert!(html_en.contains("Project Guidelines"));
    assert!(html_en.contains("Never drop audit columns on UPDATE"));
    assert!(html_en.contains("Preserve rounding precision"));
    assert!(html_en.contains("Keep DECIMAL(18,4) across tax calculations."));
    assert!(html_en.contains("Verified DECIMAL(18,4) precision"));
    assert!(html_en.contains("Keep invoice sequence monotonic"));
    assert!(html_en.contains("Validate tax payload schema v2"));
    assert!(!html_en.contains("Inventory-only rule"));

    let html_es = render_html(&RenderContext {
        scope: &scope,
        dossier: &dossier,
        blast: None,
        live_db: None,
        audit: None,
        diffs: &jujilin::diff::DiffBundle::default(),
        snapshots: &[],
        branding: &branding,
        stage: Stage::PreEdit,
        dossier_sha: "abcdef1234567890",
        approval: None,
        config_project_name: "erp-acme",
        guidelines: &resolved,
        lang: Lang::Es,
        theme: ThemeMode::Auto,
    });
    assert!(html_es.contains("Lineamientos del Proyecto"));
    assert!(html_es.contains("Lineamiento"));

    let mut md = String::new();
    append_guidelines_section(&mut md, &resolved, Lang::En);
    assert!(md.contains("## Project Guidelines"));
    assert!(md.contains("Validate tax payload schema v2"));
}

#[test]
fn v08_tui_multi_worktree_management_and_switching() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use jujilin::tui::AppState;
    use jujilin::worktree::{paths_equal, parse_worktrees_porcelain};

    // Parser sanity check.
    let parsed = parse_worktrees_porcelain(
        "worktree /repo\nHEAD abcdef123456\nbranch refs/heads/main\n\nworktree /repo/.jujilin/worktrees/feat-a\nHEAD 123456abcdef\nbranch refs/heads/jujilin/feat-a\n\n",
    );
    assert_eq!(parsed.len(), 2);
    assert!(parsed[0].is_main);
    assert_eq!(parsed[0].branch, "main");
    assert!(!parsed[1].is_main);
    assert_eq!(parsed[1].branch, "jujilin/feat-a");

    let ws = tempdir().unwrap();
    let root = ws.path();
    Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.email", "t@example.com"]).current_dir(root).status().unwrap();
    Command::new("git").args(["config", "user.name", "T"]).current_dir(root).status().unwrap();
    fs::write(root.join("README.md"), "# demo\n").unwrap();
    Command::new("git").args(["add", "."]).current_dir(root).status().unwrap();
    Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(root).status().unwrap();

    // Create a run in the main worktree.
    let main_scope = Scope {
        task_id: "main-run".to_string(),
        title: "Main worktree run".to_string(),
        project_name: "wt-demo".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec![],
        external_projects: vec![],
        created_at: "2026-12-31T00:00:00Z".to_string(),
    };
    let main_rdir = jujilin::state::run_dir(root, "main-run");
    write_json(&main_rdir.join("scope.json"), &main_scope).unwrap();
    write_json(&main_rdir.join("dossier.json"), &Dossier::starter(&main_scope)).unwrap();
    write_active_run(root, "main-run").unwrap();

    let mut app = AppState::new(root).unwrap();
    assert_eq!(app.worktrees().len(), 1);
    assert_eq!(app.selected_run().unwrap().task_id, "main-run");

    // Create two worktrees from inside the TUI.
    app.execute_command("wt-create feat-a");
    app.execute_command("wt-create feat-b");
    assert_eq!(app.worktrees().len(), 3);

    // Switch into feat-a and verify isolated run state.
    app.execute_command("wt-use feat-a");
    let wt_a_root = app.current_root().to_path_buf();
    assert!(!paths_equal(&wt_a_root, root));

    let wt_scope = Scope {
        task_id: "wt-run".to_string(),
        title: "Worktree feat-a run".to_string(),
        project_name: "wt-demo".to_string(),
        primary_repo: wt_a_root.to_string_lossy().to_string(),
        modules: vec![],
        symbols: vec![],
        external_projects: vec![],
        created_at: "2026-12-31T00:00:00Z".to_string(),
    };
    let wt_rdir = jujilin::state::run_dir(&wt_a_root, "wt-run");
    write_json(&wt_rdir.join("scope.json"), &wt_scope).unwrap();
    write_json(&wt_rdir.join("dossier.json"), &Dossier::starter(&wt_scope)).unwrap();
    write_active_run(&wt_a_root, "wt-run").unwrap();
    app.reload().unwrap();
    assert_eq!(app.selected_run().unwrap().task_id, "wt-run");

    // Cycle worktrees using `]` and `[` keys.
    let press = |code: KeyCode| KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press);
    let before_cycle = app.current_root().to_path_buf();
    app.handle_key(press(KeyCode::Char(']')));
    assert!(!paths_equal(app.current_root(), &before_cycle));
    app.handle_key(press(KeyCode::Char('[')));
    assert!(paths_equal(app.current_root(), &before_cycle));

    // Clean both worktrees; switching back to main automatically when removing active one.
    app.execute_command("wt-clean feat-a --force");
    assert_eq!(app.worktrees().len(), 2);
    assert!(paths_equal(app.current_root(), root));
    assert_eq!(app.selected_run().unwrap().task_id, "main-run");

    app.execute_command("wt-clean feat-b --force");
    assert_eq!(app.worktrees().len(), 1);
}

#[test]
fn v09_db_permissions_dry_run_memory_checkpoint_mcp_and_graph() {
    use jujilin::config::{DatabaseConfig, DatabasePermissions};
    use jujilin::db::{DbOperation, evaluate_db_permission, run_db_dry_run};
    use jujilin::diff::DiffBundle;
    use jujilin::i18n::{Lang, ThemeMode};
    use jujilin::mcp::handle_jsonrpc_message;
    use jujilin::memory::{index_run, query_memory};
    use jujilin::renderer::render_html_with_extras;

    let ws = tempfile::tempdir().unwrap();
    let root = ws.path();

    // 1. Seed two runs so tribal memory surfaces run-1 inside run-2.
    let s1 = Scope {
        task_id: "orders-prev".to_string(),
        title: "Orders tax rounding fix".to_string(),
        project_name: "erp".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec!["billing".to_string()],
        symbols: vec!["orders".to_string()],
        external_projects: vec![],
        created_at: "2027-01-01T00:00:00Z".to_string(),
    };
    let mut d1 = Dossier::starter(&s1);
    d1.diagnostic.root_cause = "Trigger overwrote tax_total with stale default".to_string();
    d1.proposed_fix.files_to_modify = vec!["src/orders.rs".to_string()];
    d1.edge_cases.push(jujilin::state::EdgeCase {
        id: "EC-1".to_string(),
        title: "Negative discount".to_string(),
        scenario: "Discount > total".to_string(),
        mitigation: "Clamp at zero".to_string(),
        status: "verified".to_string(),
        ..Default::default()
    });
    let r1 = jujilin::state::run_dir(root, "orders-prev");
    write_json(&r1.join("scope.json"), &s1).unwrap();
    write_json(&r1.join("dossier.json"), &d1).unwrap();
    let h1 = compute_run_hash(&s1, &d1).unwrap();
    write_json(
        &r1.join("approval.json"),
        &jujilin::state::Approval {
            task_id: "orders-prev".to_string(),
            dossier_sha256: h1,
            approved_by: "qa".to_string(),
            approved_at: "2027-01-01T00:00:00Z".to_string(),
            note: String::new(),
        },
    )
    .unwrap();
    index_run(root, "orders-prev").unwrap();

    let s2 = Scope {
        task_id: "orders-next".to_string(),
        title: "Update orders status".to_string(),
        project_name: "erp".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec!["billing".to_string()],
        symbols: vec!["orders".to_string()],
        external_projects: vec![],
        created_at: "2027-01-01T01:00:00Z".to_string(),
    };
    let d2 = Dossier::starter(&s2);
    let memories = query_memory(
        root,
        &s2.symbols,
        &["src/orders.rs".to_string()],
        &s2.modules,
        Some("orders-next"),
        5,
    )
    .unwrap();
    assert_eq!(memories.len(), 1);
    assert_eq!(memories[0].entry.run_id, "orders-prev");

    // 2. DB Permissions & optional live SQLite shadow dry-run with trigger verification.
    let mut db_cfg = DatabaseConfig {
        name: "stage_db".to_string(),
        engine: "sqlite".to_string(),
        dsn: Some("stage.db".to_string()),
        dsn_env: None,
        schemas: vec![],
        permissions: DatabasePermissions {
            access_mode: "dry_run_rollback".to_string(),
            allow_select: true,
            allow_dry_run: true,
            allow_dml: true,
            allow_ddl: false,
            allow_stored_proc_exec: false,
            allowed_tables: vec![],
            denied_tables: vec!["payroll".to_string()],
            max_rows: 50,
            timeout_secs: 15,
            require_approval_for_write: true,
        },
    };
    assert!(!evaluate_db_permission(&db_cfg, DbOperation::DryRun, Some("UPDATE payroll SET salary = 0"), &[]).allowed);
    assert!(evaluate_db_permission(&db_cfg, DbOperation::DryRun, Some("UPDATE orders SET status = 'paid'"), &[]).allowed);

    let mut dry_run_report = None;
    if Command::new("sqlite3").arg("--version").output().is_ok_and(|o| o.status.success()) {
        let db_file = root.join("stage.db");
        let setup_sql = r#"
CREATE TABLE orders (id INTEGER PRIMARY KEY, status TEXT, total REAL);
CREATE TABLE audit_log (id INTEGER PRIMARY KEY AUTOINCREMENT, order_id INTEGER, note TEXT);
CREATE TRIGGER trg_order_audit AFTER UPDATE ON orders
BEGIN
  INSERT INTO audit_log (order_id, note) VALUES (NEW.id, 'changed:' || NEW.status);
END;
INSERT INTO orders (id, status, total) VALUES (1, 'pending', 100.0);
"#;
        let st = Command::new("sqlite3")
            .arg(&db_file)
            .arg(setup_sql)
            .status()
            .unwrap();
        assert!(st.success());
        db_cfg.dsn = Some(db_file.to_string_lossy().to_string());

        let dr = run_db_dry_run(
            root,
            &db_cfg,
            "UPDATE orders SET status = 'paid' WHERE id = 1",
            &["orders".to_string(), "audit_log".to_string()],
        )
        .unwrap();
        assert!(dr.rolled_back);
        assert_eq!(dr.table_diffs[0].modified.len(), 1);
        assert!(dr.table_diffs[0].modified[0].changed_columns.contains(&"status".to_string()));
        assert_eq!(dr.table_diffs[1].inserted.len(), 1);

        // Verify ROLLBACK truly left the database untouched.
        let check = Command::new("sqlite3")
            .arg(&db_file)
            .arg("SELECT status FROM orders WHERE id = 1; SELECT count(*) FROM audit_log;")
            .output()
            .unwrap();
        let out_txt = String::from_utf8_lossy(&check.stdout);
        assert!(out_txt.contains("pending"));
        assert!(out_txt.contains('0'));
        dry_run_report = Some(dr);
    }

    // 3. Render HTML with tribal memory, interactive blast-radius graph, and optional dry-run.
    let branding = resolve_branding(root, None, None, None).unwrap();
    let html = render_html_with_extras(
        &RenderContext {
            scope: &s2,
            dossier: &d2,
            blast: None,
            live_db: None,
            audit: None,
            diffs: &DiffBundle::default(),
            snapshots: &[],
            branding: &branding,
            stage: Stage::PreEdit,
            dossier_sha: "abc123456789",
            approval: None,
            config_project_name: "erp",
            guidelines: &[],
            lang: Lang::En,
            theme: ThemeMode::Auto,
        },
        dry_run_report.as_ref(),
        &memories,
    );
    assert!(html.contains(r#"id="tribal-memory""#));
    assert!(html.contains("Trigger overwrote tax_total"));
    assert!(html.contains(r#"id="blast-graph""#));
    if dry_run_report.is_some() {
        assert!(html.contains(r#"id="db-dry-run""#));
        assert!(html.contains("ROLLED BACK"));
    }

    // 4. MCP server searches tribal memory cleanly.
    let mcp_resp = handle_jsonrpc_message(
        root,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"jujilin_search_memory","arguments":{"symbols":["orders"]}}}"#,
    )
    .unwrap();
    assert_eq!(mcp_resp["result"]["isError"], false);
    assert!(
        mcp_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("orders-prev")
    );
}

#[test]
fn v091_html_report_stress_input_lengths_and_overflow_hardening() {
    use jujilin::diff::DiffBundle;
    use jujilin::i18n::{Lang, ThemeMode};
    use jujilin::memory::{MemoryEdgeCase, MemoryEntry, MemoryMatch};
    use jujilin::renderer::render_html_with_extras;
    use jujilin::state::EdgeCase;

    let ws = tempfile::tempdir().unwrap();
    let root = ws.path();
    let scope = Scope {
        task_id: "stress-test-v091".to_string(),
        title: "Extreme input lengths: overflow, edge cases, and multi-step strategy legibility".to_string(),
        project_name: "legacy-erp".to_string(),
        primary_repo: root.to_string_lossy().to_string(),
        modules: vec!["billing".to_string()],
        symbols: vec!["orders".to_string(), "sp_recalc_invoice_totals".to_string()],
        external_projects: vec![],
        created_at: "2027-01-02T00:00:00Z".to_string(),
    };
    let mut dossier = Dossier::starter(&scope);
    dossier.problem.summary = "Prevent invoice rounding drift across legacy triggers and partial updates".to_string();
    dossier.problem.description = "When updating a row in `dbo.orders`, two separate paths mutate `tax_total`.\n\n- Path A: Web form submits partial payload\n- Path B: Nightly sync worker calls `sp_recalc_invoice_totals`".to_string();
    dossier.proposed_fix.strategy = "1. Validate `discount_rate` before opening transaction 2. Acquire row lock on `dbo.orders` inside `BEGIN TRAN` 3. Recalculate `tax_total` using exact decimal arithmetic and keep audit trigger firing once 4. Emit `invoice.updated` event after commit".to_string();
    dossier.proposed_fix.rollback_plan = "Revert commit `83a0815` and re-run `sp_recalc_invoice_totals` dry-run against staging.".to_string();
    dossier.proposed_fix.files_to_modify = vec![
        "src/modules/billing/services/enterprise_invoice_recalculation_and_tax_adjustment_handler_v2.rs".to_string(),
        "db/migrations/20270102_fix_trigger_trg_orders_after_update_tax_recalculation_rounding_edge_cases.sql".to_string(),
    ];

    let long_ref = "src/legacy/monolith/erp/modules/accounting/billing/invoices/handlers/UpdateInvoiceRowWithExtremelyLongUnbrokenPathSegmentNameForOverflowTesting.cs:1428";
    dossier.edge_cases = vec![
        EdgeCase {
            id: "EC-01".to_string(),
            title: "Tiny".to_string(),
            category: "validation".to_string(),
            severity: "LOW".to_string(),
            scenario: "Null input.".to_string(),
            mitigation: "Reject 400.".to_string(),
            status: "verified".to_string(),
            ..Default::default()
        },
        EdgeCase {
            id: "EC-02".to_string(),
            title: "Super-long edge case title verifying wrapping across desktop and mobile viewports when encountering legacy ERP database trigger cascades and multi-language German/Spanish terminology".to_string(),
            category: "db".to_string(),
            severity: "CRITICAL".to_string(),
            scenario: "Al actualizar un pedido simultáneamente desde el formulario web y el trabajador de sincronización externo, el disparador `trg_orders_audit` sobrescribe `tax_total` con el valor predeterminado antiguo. Rechnungsbetragsrundungsdifferenz muss deterministisch vermieden werden.".to_string(),
            mitigation: "Use `SELECT ... FOR UPDATE` row locking and idempotency key validation before running the update statement.\n\n- Check version stamp\n- Return `409 Conflict` on mismatch".to_string(),
            context: "Occurs during month-end batch close when 500+ concurrent workers hit `dbo.orders`.".to_string(),
            example: "POST /api/v2/orders/12345/partial-update\n{\"discount_rate\": 0.15, \"version\": 7, \"source\": \"external_sync_worker_with_very_long_identifier_name_that_should_scroll_inside_pre_block_without_expanding_card\"}".to_string(),
            expected_behavior: "Only the first writer commits; the second receives `409 Conflict` without mutating `tax_total`.".to_string(),
            references: vec![
                long_ref.to_string(),
                "sql/stored_procedures/sp_recalc_invoice_totals_and_apply_regional_tax_rules_v4_final_backup.sql:88".to_string(),
                "services/tax-adapter/src/sync/OrderUpdatedEventConsumerWithRetryPolicy.ts:219".to_string(),
                "docs/runbooks/month-end-closing-procedures-for-erp-billing-and-ledger-reconciliation.md#section-4-2".to_string(),
            ],
            status: "needs_human_check".to_string(),
            resolution_note: "Pending staging dry-run confirmation with `jujilin db dry-run`.".to_string(),
        },
    ];

    let memories = vec![MemoryMatch {
        entry: MemoryEntry {
            run_id: "inv-prev-42".to_string(),
            title: "Prior rounding regression".to_string(),
            approved_at: "2026-11-15T10:00:00Z".to_string(),
            risk_level: "HIGH".to_string(),
            modules: vec!["billing".to_string()],
            symbols: vec!["orders".to_string()],
            files: vec!["src/orders.rs".to_string()],
            sql_tables: vec!["orders".to_string()],
            problem_summary: "Rounding drift".to_string(),
            root_cause: "Float math instead of decimal".to_string(),
            edge_cases: vec![MemoryEdgeCase {
                id: "EC-9".to_string(),
                title: "Zero tax".to_string(),
                mitigation: "Handle exempt region".to_string(),
                status: "verified".to_string(),
            }],
            guidelines: vec![],
        },
        score: 9,
        matched_on: vec!["symbol:orders".to_string()],
    }];

    let branding = resolve_branding(root, None, None, None).unwrap();
    let html = render_html_with_extras(
        &RenderContext {
            scope: &scope,
            dossier: &dossier,
            blast: None,
            live_db: None,
            audit: None,
            diffs: &DiffBundle::default(),
            snapshots: &[],
            branding: &branding,
            stage: Stage::PreEdit,
            dossier_sha: "deadbeef1234",
            approval: None,
            config_project_name: "legacy-erp",
            guidelines: &[],
            lang: Lang::En,
            theme: ThemeMode::Auto,
        },
        None,
        &memories,
    );

    // Tribal memory appears ONCE (in Chapter 1), NOT duplicated inside Chapter 5 Edge Cases.
    assert_eq!(html.matches(r#"id="tribal-memory""#).count(), 1);
    // Dedicated wrapping ref chips replace nowrap badges.
    assert!(html.contains(r#"class="ref-chip""#));
    assert!(html.contains(long_ref));
    // Strategy renders inline numbered steps as a real <ol class="prose-list">.
    assert!(html.contains(r#"<ol class="prose-list">"#));
    assert!(html.contains(r#"class="fix-plan-stack""#));
    assert!(html.contains(r#"id="edge-empty-state""#));

    // Also verify empty edge cases renders cleanly with visible empty state.
    let mut empty_dossier = dossier.clone();
    empty_dossier.edge_cases.clear();
    let empty_html = render_html_with_extras(
        &RenderContext {
            scope: &scope,
            dossier: &empty_dossier,
            blast: None,
            live_db: None,
            audit: None,
            diffs: &DiffBundle::default(),
            snapshots: &[],
            branding: &branding,
            stage: Stage::PreEdit,
            dossier_sha: "deadbeef1234",
            approval: None,
            config_project_name: "legacy-erp",
            guidelines: &[],
            lang: Lang::En,
            theme: ThemeMode::Auto,
        },
        None,
        &[],
    );
    assert!(empty_html.contains(r#"<div id="edge-empty-state" class="edge-empty-state">"#));

    // Write stress report to conversation scratch dir for visual inspection via impeccable shot.
    if let Ok(scratch) = std::env::var("JUJILIN_WRITE_STRESS_HTML") {
        fs::write(&scratch, &html).unwrap();
    }
}
