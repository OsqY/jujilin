use crate::cli::Stage;
use crate::state::{Dossier, Scope};

fn is_blank_or_placeholder(s: &str) -> bool {
    let t = s.trim();
    t.is_empty()
        || t.starts_with("TODO:")
        || t.starts_with("TODO ")
        || t.contains("<fill")
        || t.eq_ignore_ascii_case("tbd")
}

/// Validate dossier completeness for `pre-edit` or `final` stage.
pub fn validate_dossier(scope: &Scope, dossier: &Dossier, stage: Stage) -> Vec<String> {
    let mut errors = Vec::new();

    // Problem
    if is_blank_or_placeholder(&dossier.problem.description) {
        errors.push("problem.description must be filled in (no placeholder/TODO).".to_string());
    }

    // Diagnostic
    if is_blank_or_placeholder(&dossier.diagnostic.root_cause) {
        errors.push("diagnostic.root_cause must be filled in.".to_string());
    }
    if is_blank_or_placeholder(&dossier.diagnostic.current_behavior_proof) {
        errors.push("diagnostic.current_behavior_proof must be filled in.".to_string());
    }

    // Workflow map
    if dossier.workflow_map.steps.is_empty() {
        errors.push("workflow_map.steps must contain at least 1 step.".to_string());
    } else {
        for (i, step) in dossier.workflow_map.steps.iter().enumerate() {
            if is_blank_or_placeholder(&step.component) || is_blank_or_placeholder(&step.layer) {
                errors.push(format!(
                    "workflow_map.steps[{i}] must have non-empty 'layer' and 'component'."
                ));
            }
        }
    }

    // Proposed fix
    if is_blank_or_placeholder(&dossier.proposed_fix.strategy) {
        errors.push("proposed_fix.strategy must be filled in.".to_string());
    }

    // Edge cases
    if dossier.edge_cases.is_empty() {
        errors.push("edge_cases must contain at least 1 analyzed edge case.".to_string());
    } else {
        for (i, ec) in dossier.edge_cases.iter().enumerate() {
            if is_blank_or_placeholder(&ec.title)
                || is_blank_or_placeholder(&ec.scenario)
                || is_blank_or_placeholder(&ec.mitigation)
            {
                errors.push(format!(
                    "edge_cases[{i}] ({}) must have non-empty title, scenario, and mitigation.",
                    ec.id
                ));
            }
        }
    }

    // Every external project in scope.json must be explicitly checked.
    for ext in &scope.external_projects {
        match dossier
            .external_impacts
            .iter()
            .find(|item| item.project == ext.name)
        {
            None => errors.push(format!(
                "External project '{}' is in scope.json but missing from dossier.external_impacts.",
                ext.name
            )),
            Some(item) => {
                if !item.checked {
                    errors.push(format!(
                        "External project '{}' must have checked=true in dossier.external_impacts.",
                        ext.name
                    ));
                }
                if is_blank_or_placeholder(&item.analysis) {
                    errors.push(format!(
                        "External project '{}' must have a non-empty analysis in dossier.external_impacts.",
                        ext.name
                    ));
                }
            }
        }
    }

    // Final-stage requirements.
    if stage == Stage::Final {
        if !dossier.stage.eq_ignore_ascii_case("final") {
            errors.push("dossier.stage must be set to \"final\" for final verification.".to_string());
        }

        let has_passing_cmd = dossier
            .verification
            .commands_run
            .iter()
            .any(|c| !c.command.trim().is_empty() && c.exit_code == 0);
        let has_passing_check = dossier
            .verification
            .behavioral_checks
            .iter()
            .any(|c| !c.name.trim().is_empty() && c.passed);
        if !has_passing_cmd && !has_passing_check {
            errors.push(
                "Final verification requires at least 1 passing command (exit_code=0) or behavioral check (passed=true)."
                    .to_string(),
            );
        }

        for ec in &dossier.edge_cases {
            if ec.status == "needs_human_check" && is_blank_or_placeholder(&ec.resolution_note) {
                errors.push(format!(
                    "Edge case '{}' is still 'needs_human_check' without a resolution_note.",
                    ec.id
                ));
            }
        }
    }

    errors
}
