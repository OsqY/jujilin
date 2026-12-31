use std::fs;
use std::path::Path;

use image::{ImageBuffer, Rgba};
use jujilin::analyzers::{ContractFinding, SqlFinding};
use jujilin::audit::{AuditFinding, AuditReport, default_bias_guards};
use jujilin::branding::resolve_branding;
use jujilin::callgraph::CallEdge;
use jujilin::cli::Stage;
use jujilin::db::{DbObject, LiveDbReport};
use jujilin::diff::{DiffBundle, parse_unified_diff};
use jujilin::renderer::{RenderContext, render_html};
use jujilin::scanner::{BlastRadiusReport, ScanMatch};
use jujilin::state::{
    Approval, BehavioralCheck, CommandResult, Dossier, EdgeCase, EvidenceItem, ExternalImpact,
    ExternalProjectEntry, Scope, WorkflowStep, compute_run_hash,
};
use jujilin::verify::{SnapshotDiff, SnapshotDiffLine};

fn main() {
    let out_dir = Path::new("examples");
    fs::create_dir_all(out_dir).expect("create examples dir");

    // Generate a crisp geometric dual-color sample logo PNG.
    let logo_path = out_dir.join("sample-logo.png");
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(128, 64, |x, y| {
        let in_diamond = (x as i32 - 32).abs() + (y as i32 - 32).abs() < 22;
        if in_diamond {
            Rgba([15, 118, 110, 255]) // deep teal
        } else if (68..=110).contains(&x) && (22..=42).contains(&y) {
            Rgba([234, 88, 12, 255]) // warm orange accent
        } else {
            Rgba([255, 255, 255, 0])
        }
    });
    img.save(&logo_path).expect("save sample logo");

    let scope = Scope {
        task_id: "ord-142".to_string(),
        title: "Preserve existing fields when PATCH omits optional keys".to_string(),
        project_name: "orders-platform".to_string(),
        primary_repo: ".".to_string(),
        modules: vec!["orders".to_string()],
        symbols: vec!["discount_rate".to_string(), "OrderPatchDto".to_string()],
        external_projects: vec![
            ExternalProjectEntry {
                name: "notification-worker".to_string(),
                path: "../notification-worker".to_string(),
                role: "Consumes order.updated events".to_string(),
                coupling: vec!["event:order.updated".to_string()],
                source: "config:module:orders".to_string(),
            },
            ExternalProjectEntry {
                name: "reporting-sync".to_string(),
                path: "../reporting-sync".to_string(),
                role: "Replicates orders snapshot nightly".to_string(),
                coupling: vec!["db:orders".to_string()],
                source: "cli:ad-hoc".to_string(),
            },
        ],
        created_at: "2026-12-30T21:00:00Z".to_string(),
    };

    let mut dossier = Dossier::starter(&scope);
    dossier.stage = "final".to_string();
    dossier.risk_level = "HIGH".to_string();
    dossier.problem.summary = "Omitted fields reset to default 0.0 during partial updates".to_string();
    dossier.problem.description =
        "PATCH /api/v1/orders/:id deserializes payloads using struct defaults, so omitting discount_rate overwrites persisted values with 0.0.".to_string();
    dossier.problem.acceptance_criteria = vec![
        "Omitting discount_rate keeps the persisted value unchanged.".to_string(),
        "Explicitly passing discount_rate: 0.0 clears the discount.".to_string(),
        "Downstream event and replica schemas remain backwards compatible.".to_string(),
    ];
    dossier.workflow_map.entry_point = "PATCH /api/v1/orders/:id".to_string();
    dossier.workflow_map.mermaid =
        "flowchart LR\n  A[Client PATCH] --> B[OrderPatchDto]\n  B --> C[OrderService::apply_patch]\n  C --> D[(orders table)]\n  C --> E[order.updated event]".to_string();
    dossier.workflow_map.steps = vec![
        WorkflowStep {
            order: 1,
            layer: "http".to_string(),
            component: "OrderController.patch".to_string(),
            location: "src/orders/controller.rs:42".to_string(),
            inputs: "JSON body + order_id".to_string(),
            defaults_and_transforms: "Previously used #[serde(default)] filling 0.0; now Option<f64>.".to_string(),
            outputs_and_side_effects: "Forwards OrderPatchDto to service layer.".to_string(),
        },
        WorkflowStep {
            order: 2,
            layer: "domain".to_string(),
            component: "OrderService.apply_patch".to_string(),
            location: "src/orders/service.rs:71".to_string(),
            inputs: "OrderPatchDto + current Order".to_string(),
            defaults_and_transforms: "Applies only Some(v) fields; validates range 0.0..=1.0.".to_string(),
            outputs_and_side_effects: "Persists updated row and emits order.updated event.".to_string(),
        },
    ];
    dossier.diagnostic.root_cause =
        "OrderPatchDto used non-optional fields with #[serde(default)], making omitted keys indistinguishable from explicit zeros.".to_string();
    dossier.diagnostic.current_behavior_proof =
        "Integration test sending {\"note\":\"updated\"} changed discount_rate from 0.15 to 0.00.".to_string();
    dossier.diagnostic.evidence = vec![EvidenceItem {
        title: "Captured before/after row state".to_string(),
        kind: "trace".to_string(),
        location: "tests/orders_patch.rs:34".to_string(),
        content: "before: { id: 881, discount_rate: 0.15, note: \"vip\" }\nafter:  { id: 881, discount_rate: 0.00, note: \"updated\" }".to_string(),
    }];
    dossier.proposed_fix.strategy =
        "Change optional patch DTO fields to Option<T> and only mutate persisted columns when Some(value) is provided.".to_string();
    dossier.proposed_fix.files_to_modify = vec![
        "src/orders/dto.rs".to_string(),
        "src/orders/service.rs".to_string(),
    ];
    dossier.proposed_fix.rollback_plan = "Revert single commit; zero DB schema migration required.".to_string();
    dossier.external_impacts = vec![
        ExternalImpact {
            project: "notification-worker".to_string(),
            checked: true,
            coupling: "event:order.updated".to_string(),
            risk: "LOW".to_string(),
            analysis: "Event payload always emits full persisted Order snapshot; no contract change.".to_string(),
            references: vec!["src/handlers/order_updated.ts:28".to_string()],
            action_required: "None".to_string(),
        },
        ExternalImpact {
            project: "reporting-sync".to_string(),
            checked: true,
            coupling: "db:orders".to_string(),
            risk: "LOW".to_string(),
            analysis: "Reads orders.discount_rate directly; fix stops unintended 0.0 overwrites in replicas.".to_string(),
            references: vec!["jobs/sync_orders.py:61".to_string()],
            action_required: "None (existing dirty rows can be audited separately)".to_string(),
        },
    ];
    dossier.edge_cases = vec![
        EdgeCase {
            id: "EC-01".to_string(),
            category: "defaults".to_string(),
            title: "Explicit zero vs omitted key".to_string(),
            severity: "HIGH".to_string(),
            scenario: "Client explicitly sends discount_rate: 0.0 to remove an existing discount.".to_string(),
            context: "PATCH /orders/{id} previously coerced both missing and zero values to 0.0.".to_string(),
            example: "{\"discount_rate\": 0.0}".to_string(),
            expected_behavior: "Clears existing discount to 0.0 while omitted key keeps prior value.".to_string(),
            references: vec!["src/orders/controller.rs:42".to_string()],
            mitigation: "Option<f64> maps omitted -> None (preserve) and 0.0 -> Some(0.0) (clear).".to_string(),
            status: "verified".to_string(),
            resolution_note: "Both cases covered in patch regression tests.".to_string(),
        },
        EdgeCase {
            id: "EC-02".to_string(),
            category: "validation".to_string(),
            title: "Explicit null payload value".to_string(),
            severity: "MEDIUM".to_string(),
            scenario: "Client sends discount_rate: null instead of omitting the key.".to_string(),
            context: "Legacy mobile clients serialize cleared optional fields as null.".to_string(),
            example: "{\"discount_rate\": null}".to_string(),
            expected_behavior: "Returns 422 Unprocessable Entity with field error.".to_string(),
            references: vec!["src/orders/dto.rs:18".to_string()],
            mitigation: "Custom serde deserializer distinguishes missing vs explicit null if needed; rejected with 422 today.".to_string(),
            status: "mitigated".to_string(),
            resolution_note: "Documented in OpenAPI contract.".to_string(),
        },
    ];
    dossier.verification.commands_run = vec![CommandResult {
        command: "cargo test orders::patch".to_string(),
        exit_code: 0,
        stdout_excerpt: "test result: ok. 6 passed; 0 failed".to_string(),
        duration_ms: 148,
        verified_diff_sha: "samplediffsha".to_string(),
    }];
    dossier.verification.behavioral_checks = vec![
        BehavioralCheck {
            name: "PATCH omitting discount_rate".to_string(),
            before: "0.15 -> 0.00 (BUG)".to_string(),
            after: "0.15 -> 0.15".to_string(),
            passed: true,
        },
        BehavioralCheck {
            name: "PATCH sending discount_rate: 0.0".to_string(),
            before: "0.15 -> 0.00".to_string(),
            after: "0.15 -> 0.00".to_string(),
            passed: true,
        },
    ];

    let blast = BlastRadiusReport {
        generated_at: "2026-12-30T21:00:05Z".to_string(),
        symbols: scope.symbols.clone(),
        repos_scanned: 3,
        total_matches: 3,
        truncated: false,
        warnings: vec![],
        matches: vec![
            ScanMatch {
                repo: "primary".to_string(),
                path: "src/orders/dto.rs".to_string(),
                line: 14,
                symbol: "discount_rate".to_string(),
                snippet: "pub discount_rate: Option<f64>,".to_string(),
            },
            ScanMatch {
                repo: "notification-worker".to_string(),
                path: "src/handlers/order_updated.ts".to_string(),
                line: 28,
                symbol: "discount_rate".to_string(),
                snippet: "const rate = event.order.discount_rate;".to_string(),
            },
            ScanMatch {
                repo: "reporting-sync".to_string(),
                path: "jobs/sync_orders.py".to_string(),
                line: 61,
                symbol: "discount_rate".to_string(),
                snippet: "SELECT id, discount_rate FROM orders".to_string(),
            },
        ],
        sql_findings: vec![
            SqlFinding {
                repo: "primary".to_string(),
                path: "db/triggers/orders_audit.sql".to_string(),
                line: 12,
                kind: "trigger".to_string(),
                entity: "orders".to_string(),
                snippet: "CREATE OR REPLACE TRIGGER orders_audit_trg AFTER UPDATE ON orders".to_string(),
            },
            SqlFinding {
                repo: "primary".to_string(),
                path: "src/orders/repo.rs".to_string(),
                line: 88,
                kind: "write_update".to_string(),
                entity: "orders".to_string(),
                snippet: "UPDATE orders SET discount_rate = $1, note = $2 WHERE id = $3".to_string(),
            },
        ],
        contract_findings: vec![ContractFinding {
            repo: "notification-worker".to_string(),
            path: "src/handlers/order_updated.ts".to_string(),
            line: 22,
            kind: "event_bus".to_string(),
            symbol: "order.updated".to_string(),
            snippet: "eventBus.subscribe('order.updated', handleOrderUpdated);".to_string(),
        }],
        call_graph: vec![
            CallEdge {
                caller_repo: "primary".to_string(),
                caller_file: "src/orders/service.rs".to_string(),
                caller_line: 71,
                caller_symbol: "apply_patch".to_string(),
                callee_symbol: "discount_rate".to_string(),
                hop: 1,
            },
            CallEdge {
                caller_repo: "primary".to_string(),
                caller_file: "src/orders/controller.rs".to_string(),
                caller_line: 48,
                caller_symbol: "patch_order_handler".to_string(),
                callee_symbol: "apply_patch".to_string(),
                hop: 2,
            },
        ],
        cache_hits: 14,
        cache_misses: 3,
    };

    let live_db = LiveDbReport {
        generated_at: "2026-12-30T21:00:08Z".to_string(),
        databases_inspected: 1,
        cache_hits: 1,
        symbols: vec!["orders".to_string(), "discount_rate".to_string()],
        objects: vec![
            DbObject {
                database: "orders_prod_ro".to_string(),
                engine: "postgres".to_string(),
                schema: "public".to_string(),
                kind: "stored_procedure".to_string(),
                name: "sp_recalculate_order_totals".to_string(),
                parent_table: String::new(),
                matched_symbols: vec!["orders".to_string(), "discount_rate".to_string()],
                definition: "CREATE PROCEDURE public.sp_recalculate_order_totals(p_order_id bigint)\nLANGUAGE plpgsql AS $$\nBEGIN\n  UPDATE orders SET grand_total = subtotal * (1 - discount_rate) WHERE id = p_order_id;\nEND; $$;".to_string(),
            },
            DbObject {
                database: "orders_prod_ro".to_string(),
                engine: "postgres".to_string(),
                schema: "public".to_string(),
                kind: "trigger".to_string(),
                name: "trg_orders_audit".to_string(),
                parent_table: "orders".to_string(),
                matched_symbols: vec!["orders".to_string()],
                definition: "CREATE TRIGGER trg_orders_audit AFTER UPDATE ON public.orders FOR EACH ROW EXECUTE FUNCTION audit_orders_row()".to_string(),
            },
            DbObject {
                database: "orders_prod_ro".to_string(),
                engine: "postgres".to_string(),
                schema: "public".to_string(),
                kind: "foreign_key".to_string(),
                name: "fk_order_items_order_id".to_string(),
                parent_table: "order_items".to_string(),
                matched_symbols: vec!["orders".to_string()],
                definition: "FOREIGN KEY (order_id) REFERENCES public.orders(id) ON DELETE CASCADE".to_string(),
            },
        ],
        warnings: vec![],
    };

    let snapshots = vec![SnapshotDiff {
        name: "patch-omitting-discount-rate".to_string(),
        command: "curl -s -X PATCH localhost:8080/api/v1/orders/881 -d '{\"note\":\"updated\"}'".to_string(),
        before_exit_code: 0,
        after_exit_code: 0,
        changed: true,
        before_excerpt: "{\"discount_rate\": 0.0, \"note\": \"updated\"}".to_string(),
        after_excerpt: "{\"discount_rate\": 0.15, \"note\": \"updated\"}".to_string(),
        diff_lines: vec![
            SnapshotDiffLine { kind: "context".to_string(), text: "{".to_string() },
            SnapshotDiffLine { kind: "del".to_string(), text: "  \"discount_rate\": 0.0,".to_string() },
            SnapshotDiffLine { kind: "add".to_string(), text: "  \"discount_rate\": 0.15,".to_string() },
            SnapshotDiffLine { kind: "context".to_string(), text: "  \"note\": \"updated\"".to_string() },
            SnapshotDiffLine { kind: "context".to_string(), text: "}".to_string() },
        ],
        captured_at: "2026-12-30T21:01:30Z".to_string(),
    }];

    let raw_diff = r#"diff --git a/src/orders/dto.rs b/src/orders/dto.rs
--- a/src/orders/dto.rs
+++ b/src/orders/dto.rs
@@ -11,5 +11,5 @@
 pub struct OrderPatchDto {
     pub note: Option<String>,
-    #[serde(default)]
-    pub discount_rate: f64,
+    pub discount_rate: Option<f64>,
 }
diff --git a/src/orders/service.rs b/src/orders/service.rs
--- a/src/orders/service.rs
+++ b/src/orders/service.rs
@@ -71,4 +71,6 @@
-    order.discount_rate = dto.discount_rate;
+    if let Some(rate) = dto.discount_rate {
+        order.discount_rate = rate;
+    }
"#;
    let diff_bundle = DiffBundle {
        files: parse_unified_diff("primary", raw_diff),
        total_additions: 4,
        total_deletions: 3,
        diff_sha256: "samplediffsha".to_string(),
        has_non_state_changes: true,
    };

    let branding = resolve_branding(Path::new("."), None, Some(&logo_path), None)
        .expect("resolve sample branding");
    let sha = compute_run_hash(&scope, &dossier).expect("hash");
    let approval = Approval {
        task_id: scope.task_id.clone(),
        dossier_sha256: sha.clone(),
        approved_by: "oscar".to_string(),
        approved_at: "2026-12-30T21:02:00Z".to_string(),
        note: "Looks solid".to_string(),
    };

    let audit_rep = AuditReport {
        audited_at: "2026-12-30T21:02:30Z".to_string(),
        reviewer: "fresh-auditor-agent".to_string(),
        mode: "blind".to_string(),
        verdict: "PASS".to_string(),
        summary: "Diff cleanly isolates omitted fields vs explicit 0.0; verified no downstream contract break.".to_string(),
        audited_diff_sha: "samplediffsha".to_string(),
        bias_guards: default_bias_guards(),
        findings: vec![AuditFinding {
            severity: "LOW".to_string(),
            category: "validation".to_string(),
            location: "src/orders/dto.rs:14".to_string(),
            description: "Explicit null returns 422 instead of being ignored.".to_string(),
            recommendation: "Document in OpenAPI spec (no code change required).".to_string(),
        }],
        missed_external_repos: vec![],
        missed_edge_cases: vec![],
    };

    let html = render_html(&RenderContext {
        scope: &scope,
        dossier: &dossier,
        blast: Some(&blast),
        live_db: Some(&live_db),
        audit: Some(&audit_rep),
        diffs: &diff_bundle,
        snapshots: &snapshots,
        branding: &branding,
        stage: Stage::Final,
        dossier_sha: &sha,
        approval: Some(&approval),
        config_project_name: "orders-platform",
        guidelines: &[],
        lang: jujilin::i18n::Lang::En,
        theme: jujilin::i18n::ThemeMode::Auto,
    });

    let report_path = out_dir.join("sample-report.html");
    fs::write(&report_path, html).expect("write sample report");
    println!(
        "Generated {} (branding: {}, primary: {}, accent: {})",
        report_path.display(),
        branding.source,
        branding.primary,
        branding.accent
    );
}
