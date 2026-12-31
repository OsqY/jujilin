use std::fmt::Write as _;

use crate::config::RoutingConfig;
use crate::db::LiveDbReport;
use crate::diff::DiffBundle;
use crate::i18n::Lang;
use crate::scanner::BlastRadiusReport;
use crate::state::{Dossier, Scope};

#[derive(Debug, Clone)]
pub struct DelegationAdvice {
    pub profile_name: String,
    pub model_tier: String,
    pub effort: String,
    pub reason: String,
}

pub fn recommend_for_repo_brief(
    _scope: &Scope,
    blast: Option<&BlastRadiusReport>,
    repo_name: &str,
    cfg: &RoutingConfig,
    lang: Lang,
) -> DelegationAdvice {
    let Some(report) = blast else {
        let tier = &cfg.no_context_discovery;
        let reason = match lang {
            Lang::Es => "No hay escaneo previo ni referencias exactas; tarea abierta de descubrimiento.",
            _ => "No prior blast-radius scan or exact file pointers; open-ended discovery task.",
        };
        return DelegationAdvice {
            profile_name: "no_context_discovery".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        };
    };

    let repo_matches = report.matches.iter().filter(|m| m.repo == repo_name).count();
    let sql_hits = report
        .sql_findings
        .iter()
        .filter(|f| f.repo == repo_name)
        .count();
    let contract_hits = report
        .contract_findings
        .iter()
        .filter(|f| f.repo == repo_name)
        .count();

    if repo_matches == 0 || repo_matches > 80 {
        let tier = &cfg.no_context_discovery;
        let reason = match (lang, repo_matches == 0) {
            (Lang::Es, true) => "Sin coincidencias literales: requiere exploración profunda para detectar acoplamiento indirecto.",
            (Lang::Es, false) => "Alto volumen de coincidencias (>80): requiere razonamiento amplio.",
            (_, true) => "Zero literal hits: requires deep open-ended exploration for indirect coupling.",
            (_, false) => "Large match volume (>80): requires high-capacity reasoning.",
        };
        DelegationAdvice {
            profile_name: "no_context_discovery".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    } else if repo_matches <= 25 && sql_hits <= 5 && contract_hits <= 5 {
        let tier = &cfg.scoped_subtask;
        let reason = match lang {
            Lang::Es => "Contexto acotado con referencias archivo:línea exactas; ideal para modelo rápido y esfuerzo bajo.",
            _ => "Tightly scoped brief with exact file:line context; safe to delegate to a fast model with low effort.",
        };
        DelegationAdvice {
            profile_name: "scoped_subtask".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    } else {
        let tier = &cfg.complex_synthesis;
        let reason = match lang {
            Lang::Es => "Alcance moderado con múltiples hallazgos SQL/contratos; usar modelo y esfuerzo medios.",
            _ => "Moderate scope with multiple SQL/contract hits; use a balanced medium model and effort.",
        };
        DelegationAdvice {
            profile_name: "complex_synthesis".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    }
}

pub fn recommend_for_database_brief(
    live_db: &LiveDbReport,
    cfg: &RoutingConfig,
    lang: Lang,
) -> DelegationAdvice {
    let n = live_db.objects.len();
    if n == 0 || n > 30 {
        let tier = &cfg.no_context_discovery;
        let reason = match lang {
            Lang::Es => "Sin objetos filtrados o esquema muy extenso (>30 objetos); usar modelo grande y esfuerzo alto.",
            _ => "No filtered objects or large schema surface (>30 objects); use a big model with high effort.",
        };
        DelegationAdvice {
            profile_name: "no_context_discovery".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    } else if n <= 10 {
        let tier = &cfg.scoped_subtask;
        let reason = match lang {
            Lang::Es => "Conjunto pequeño de objetos SQL (<=10) con DDL completo incluido; ideal para esfuerzo bajo.",
            _ => "Small set of SQL objects (<=10) with full DDL included; safe for low model and low effort.",
        };
        DelegationAdvice {
            profile_name: "scoped_subtask".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    } else {
        let tier = &cfg.complex_synthesis;
        let reason = match lang {
            Lang::Es => "Superficie de BD moderada (11–30 objetos); usar modelo y esfuerzo medios.",
            _ => "Moderate database surface (11–30 objects); use medium model and effort.",
        };
        DelegationAdvice {
            profile_name: "complex_synthesis".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    }
}

pub fn recommend_for_blind_audit(cfg: &RoutingConfig, lang: Lang) -> DelegationAdvice {
    let tier = &cfg.no_context_discovery;
    let reason = match lang {
        Lang::Es => "Auditoría ciega sin hipótesis previas: requiere modelo grande y esfuerzo alto.",
        _ => "Blind audit with prior claims withheld: always use a big model with high effort.",
    };
    DelegationAdvice {
        profile_name: "no_context_discovery".to_string(),
        model_tier: tier.model_tier.clone(),
        effort: tier.effort.clone(),
        reason: reason.to_string(),
    }
}

pub fn recommend_for_handoff(
    scope: &Scope,
    dossier: &Dossier,
    diffs: &DiffBundle,
    cfg: &RoutingConfig,
    lang: Lang,
) -> DelegationAdvice {
    let high_risk = matches!(
        dossier.risk_level.trim().to_ascii_uppercase().as_str(),
        "HIGH" | "CRITICAL"
    );
    let planned_n = dossier.proposed_fix.files_to_modify.len();

    if dossier.stage.eq_ignore_ascii_case("final")
        || (!high_risk && planned_n > 0 && planned_n <= 3)
    {
        let tier = &cfg.scoped_subtask;
        let reason = match lang {
            Lang::Es => "Traspaso con contexto completo y alcance pequeño; ideal para modelo rápido y esfuerzo bajo.",
            _ => "Continuation with full context and small scope; safe for low model and low effort.",
        };
        DelegationAdvice {
            profile_name: "scoped_subtask".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    } else if high_risk || diffs.files.len() > 8 || scope.external_projects.len() > 2 {
        let tier = &cfg.no_context_discovery;
        let reason = match lang {
            Lang::Es => "Cambio de alto riesgo o multi-repositorio extenso; usar modelo grande y esfuerzo alto.",
            _ => "High-risk or broad multi-repo change; use a big model with high effort.",
        };
        DelegationAdvice {
            profile_name: "no_context_discovery".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    } else {
        let tier = &cfg.complex_synthesis;
        let reason = match lang {
            Lang::Es => "Contexto parcial o alcance moderado; usar modelo y esfuerzo medios.",
            _ => "Moderate scope or partial context; use medium model and effort.",
        };
        DelegationAdvice {
            profile_name: "complex_synthesis".to_string(),
            model_tier: tier.model_tier.clone(),
            effort: tier.effort.clone(),
            reason: reason.to_string(),
        }
    }
}

pub fn render_delegation_markdown(advice: &DelegationAdvice, lang: Lang) -> String {
    let s = lang.strings();
    let mut out = String::with_capacity(256);
    let _ = writeln!(out, "## {}", s.delegation_heading);
    let _ = writeln!(
        out,
        "- **{}:** `{}`",
        s.delegation_model_tier,
        lang.tier_label(&advice.model_tier)
    );
    let _ = writeln!(
        out,
        "- **{}:** `{}`",
        s.delegation_effort,
        lang.tier_label(&advice.effort)
    );
    let _ = writeln!(out, "- **{}:** {}", s.delegation_reason, advice.reason);
    let _ = writeln!(out);
    out
}
