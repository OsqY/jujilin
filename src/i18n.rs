use crate::config::BrandingConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Es,
    Pt,
    Fr,
    De,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dark" => ThemeMode::Dark,
            "light" => ThemeMode::Light,
            _ => ThemeMode::Auto,
        }
    }

    pub fn as_attr(self) -> &'static str {
        match self {
            ThemeMode::Auto => "auto",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        }
    }

    pub fn initial_html_theme(self) -> &'static str {
        match self {
            ThemeMode::Dark => "dark",
            ThemeMode::Auto | ThemeMode::Light => "light",
        }
    }
}

pub fn resolve_theme(cli_theme: Option<&str>, branding: Option<&BrandingConfig>) -> ThemeMode {
    if let Some(t) = cli_theme.map(str::trim).filter(|s| !s.is_empty()) {
        return ThemeMode::parse(t);
    }
    if let Some(b) = branding
        && !b.theme.trim().is_empty()
    {
        return ThemeMode::parse(&b.theme);
    }
    ThemeMode::Auto
}

impl Lang {
    pub fn parse(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() || lower == "auto" {
            return None;
        }
        let primary = lower.split(['-', '_']).next().unwrap_or("");
        match primary {
            "en" | "english" => Some(Lang::En),
            "es" | "spanish" | "español" => Some(Lang::Es),
            "pt" | "portuguese" | "português" => Some(Lang::Pt),
            "fr" | "french" | "français" => Some(Lang::Fr),
            "de" | "german" | "deutsch" => Some(Lang::De),
            _ => None,
        }
    }

    pub fn html_lang(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
            Lang::Pt => "pt",
            Lang::Fr => "fr",
            Lang::De => "de",
        }
    }

    pub fn stage_label(self, stage: &str) -> String {
        let norm = stage.trim().to_ascii_lowercase();
        match (self, norm.as_str()) {
            (Lang::En, "pre-edit" | "pre_edit") => "Pre-Edit Review".to_string(),
            (Lang::En, "final") => "Final Verification".to_string(),
            (Lang::Es, "pre-edit" | "pre_edit") => "Revisión previa".to_string(),
            (Lang::Es, "final") => "Verificación final".to_string(),
            (Lang::Pt, "pre-edit" | "pre_edit") => "Revisão pré-edição".to_string(),
            (Lang::Pt, "final") => "Verificação final".to_string(),
            (Lang::Fr, "pre-edit" | "pre_edit") => "Revue pré-édition".to_string(),
            (Lang::Fr, "final") => "Vérification finale".to_string(),
            (Lang::De, "pre-edit" | "pre_edit") => "Vorab-Prüfung".to_string(),
            (Lang::De, "final") => "Abschlussprüfung".to_string(),
            _ => humanize_token(stage),
        }
    }

    pub fn risk_label(self, risk: &str) -> String {
        let norm = risk.trim().to_ascii_uppercase();
        match (self, norm.as_str()) {
            (Lang::En, "LOW") => "Low".to_string(),
            (Lang::En, "MEDIUM") => "Medium".to_string(),
            (Lang::En, "HIGH") => "High".to_string(),
            (Lang::En, "CRITICAL") => "Critical".to_string(),
            (Lang::En, "UNKNOWN") => "Unknown".to_string(),
            (Lang::Es, "LOW") => "Bajo".to_string(),
            (Lang::Es, "MEDIUM") => "Medio".to_string(),
            (Lang::Es, "HIGH") => "Alto".to_string(),
            (Lang::Es, "CRITICAL") => "Crítico".to_string(),
            (Lang::Es, "UNKNOWN") => "Desconocido".to_string(),
            (Lang::Pt, "LOW") => "Baixo".to_string(),
            (Lang::Pt, "MEDIUM") => "Médio".to_string(),
            (Lang::Pt, "HIGH") => "Alto".to_string(),
            (Lang::Pt, "CRITICAL") => "Crítico".to_string(),
            (Lang::Pt, "UNKNOWN") => "Desconhecido".to_string(),
            (Lang::Fr, "LOW") => "Faible".to_string(),
            (Lang::Fr, "MEDIUM") => "Moyen".to_string(),
            (Lang::Fr, "HIGH") => "Élevé".to_string(),
            (Lang::Fr, "CRITICAL") => "Critique".to_string(),
            (Lang::Fr, "UNKNOWN") => "Inconnu".to_string(),
            (Lang::De, "LOW") => "Niedrig".to_string(),
            (Lang::De, "MEDIUM") => "Mittel".to_string(),
            (Lang::De, "HIGH") => "Hoch".to_string(),
            (Lang::De, "CRITICAL") => "Kritisch".to_string(),
            (Lang::De, "UNKNOWN") => "Unbekannt".to_string(),
            _ => humanize_token(risk),
        }
    }

    pub fn edge_status_label(self, status: &str) -> String {
        let norm = status.trim().to_ascii_lowercase();
        match (self, norm.as_str()) {
            (Lang::En, "needs_human_check" | "needs_check") => "Needs Human Review".to_string(),
            (Lang::En, "mitigated") => "Mitigated".to_string(),
            (Lang::En, "verified") => "Verified".to_string(),
            (Lang::En, "out_of_scope") => "Out of Scope".to_string(),
            (Lang::Es, "needs_human_check" | "needs_check") => "Requiere revisión humana".to_string(),
            (Lang::Es, "mitigated") => "Mitigado".to_string(),
            (Lang::Es, "verified") => "Verificado".to_string(),
            (Lang::Es, "out_of_scope") => "Fuera de alcance".to_string(),
            (Lang::Pt, "needs_human_check" | "needs_check") => "Requer revisão humana".to_string(),
            (Lang::Pt, "mitigated") => "Mitigado".to_string(),
            (Lang::Pt, "verified") => "Verificado".to_string(),
            (Lang::Pt, "out_of_scope") => "Fora de escopo".to_string(),
            (Lang::Fr, "needs_human_check" | "needs_check") => "Vérification humaine requise".to_string(),
            (Lang::Fr, "mitigated") => "Atténué".to_string(),
            (Lang::Fr, "verified") => "Vérifié".to_string(),
            (Lang::Fr, "out_of_scope") => "Hors périmètre".to_string(),
            (Lang::De, "needs_human_check" | "needs_check") => "Menschliche Prüfung nötig".to_string(),
            (Lang::De, "mitigated") => "Gemindert".to_string(),
            (Lang::De, "verified") => "Verifiziert".to_string(),
            (Lang::De, "out_of_scope") => "Außerhalb des Umfangs".to_string(),
            _ => humanize_token(status),
        }
    }

    pub fn finding_kind_label(self, kind: &str) -> String {
        let norm = kind.trim().to_ascii_lowercase();
        match (self, norm.as_str()) {
            (Lang::En, "trigger") => "Trigger".to_string(),
            (Lang::En, "stored_proc" | "stored_procedure") => "Stored Procedure".to_string(),
            (Lang::En, "function") => "Function".to_string(),
            (Lang::En, "package") => "Package".to_string(),
            (Lang::En, "view") => "View".to_string(),
            (Lang::En, "materialized_view") => "Materialized View".to_string(),
            (Lang::En, "foreign_key") => "Foreign Key".to_string(),
            (Lang::En, "check_constraint") => "Check Constraint".to_string(),
            (Lang::En, "proc_call") => "Procedure Call".to_string(),
            (Lang::En, "write_update") => "SQL Update".to_string(),
            (Lang::En, "write_insert") => "SQL Insert".to_string(),
            (Lang::En, "write_delete") => "SQL Delete".to_string(),
            (Lang::En, "write_merge") => "SQL Merge".to_string(),
            (Lang::En, "http_route") => "HTTP Route".to_string(),
            (Lang::En, "event_bus") => "Event Bus".to_string(),
            (Lang::En, "proto_contract") => "Protobuf Contract".to_string(),
            (Lang::En, "graphql_contract") => "GraphQL Contract".to_string(),
            (Lang::En, "openapi_contract") => "OpenAPI Contract".to_string(),
            (Lang::En, "index") => "Index".to_string(),

            (Lang::Es, "trigger") => "Disparador (trigger)".to_string(),
            (Lang::Es, "stored_proc" | "stored_procedure") => "Procedimiento almacenado".to_string(),
            (Lang::Es, "function") => "Función".to_string(),
            (Lang::Es, "package") => "Paquete".to_string(),
            (Lang::Es, "view") => "Vista".to_string(),
            (Lang::Es, "materialized_view") => "Vista materializada".to_string(),
            (Lang::Es, "foreign_key") => "Clave foránea".to_string(),
            (Lang::Es, "check_constraint") => "Restricción CHECK".to_string(),
            (Lang::Es, "proc_call") => "Llamada a procedimiento".to_string(),
            (Lang::Es, "write_update") => "Actualización SQL".to_string(),
            (Lang::Es, "write_insert") => "Inserción SQL".to_string(),
            (Lang::Es, "write_delete") => "Eliminación SQL".to_string(),
            (Lang::Es, "write_merge") => "Fusión SQL (MERGE)".to_string(),
            (Lang::Es, "http_route") => "Ruta HTTP".to_string(),
            (Lang::Es, "event_bus") => "Bus de eventos".to_string(),
            (Lang::Es, "proto_contract") => "Contrato Protobuf".to_string(),
            (Lang::Es, "graphql_contract") => "Contrato GraphQL".to_string(),
            (Lang::Es, "openapi_contract") => "Contrato OpenAPI".to_string(),
            (Lang::Es, "index") => "Índice".to_string(),

            (Lang::Pt, "stored_proc" | "stored_procedure") => "Procedimento armazenado".to_string(),
            (Lang::Pt, "foreign_key") => "Chave estrangeira".to_string(),
            (Lang::Pt, "write_update") => "Atualização SQL".to_string(),
            (Lang::Pt, "write_insert") => "Inserção SQL".to_string(),
            (Lang::Pt, "write_delete") => "Exclusão SQL".to_string(),
            (Lang::Pt, "trigger") => "Gatilho (trigger)".to_string(),
            (Lang::Pt, "view") => "Visão".to_string(),

            (Lang::Fr, "stored_proc" | "stored_procedure") => "Procédure stockée".to_string(),
            (Lang::Fr, "foreign_key") => "Clé étrangère".to_string(),
            (Lang::Fr, "write_update") => "Mise à jour SQL".to_string(),
            (Lang::Fr, "write_insert") => "Insertion SQL".to_string(),
            (Lang::Fr, "write_delete") => "Suppression SQL".to_string(),
            (Lang::Fr, "trigger") => "Déclencheur".to_string(),
            (Lang::Fr, "view") => "Vue".to_string(),

            (Lang::De, "stored_proc" | "stored_procedure") => "Gespeicherte Prozedur".to_string(),
            (Lang::De, "foreign_key") => "Fremdschlüssel".to_string(),
            (Lang::De, "write_update") => "SQL-Aktualisierung".to_string(),
            (Lang::De, "write_insert") => "SQL-Einfügung".to_string(),
            (Lang::De, "write_delete") => "SQL-Löschung".to_string(),
            (Lang::De, "view") => "Ansicht".to_string(),

            _ => humanize_token(kind),
        }
    }

    pub fn category_label(self, cat: &str) -> String {
        let norm = cat.trim().to_ascii_lowercase();
        match (self, norm.as_str()) {
            (Lang::En, "defaults") => "Defaults".to_string(),
            (Lang::En, "concurrency") => "Concurrency".to_string(),
            (Lang::En, "triggers") => "Triggers".to_string(),
            (Lang::En, "contract") => "Contract".to_string(),
            (Lang::En, "edge-case" | "edge_case") => "Edge Case".to_string(),
            (Lang::En, "validation") => "Validation".to_string(),
            (Lang::En, "security") => "Security".to_string(),
            (Lang::En, "performance") => "Performance".to_string(),
            (Lang::En, "style") => "Style".to_string(),
            (Lang::En, "trace") => "Trace".to_string(),
            (Lang::En, "query") => "Query".to_string(),
            (Lang::En, "log") => "Log".to_string(),
            (Lang::En, "input") => "Input".to_string(),
            (Lang::En, "domain") => "Domain".to_string(),
            (Lang::En, "persistence") => "Persistence".to_string(),
            (Lang::En, "http") => "HTTP".to_string(),
            (Lang::En, "ui") => "UI".to_string(),
            (Lang::En, "service") => "Service".to_string(),
            (Lang::En, "database") => "Database".to_string(),

            (Lang::Es, "defaults") => "Valores por defecto".to_string(),
            (Lang::Es, "concurrency") => "Concurrencia".to_string(),
            (Lang::Es, "triggers") => "Disparadores".to_string(),
            (Lang::Es, "contract") => "Contrato".to_string(),
            (Lang::Es, "edge-case" | "edge_case") => "Caso borde".to_string(),
            (Lang::Es, "validation") => "Validación".to_string(),
            (Lang::Es, "security") => "Seguridad".to_string(),
            (Lang::Es, "performance") => "Rendimiento".to_string(),
            (Lang::Es, "style") => "Estilo".to_string(),
            (Lang::Es, "trace") => "Traza".to_string(),
            (Lang::Es, "query") => "Consulta".to_string(),
            (Lang::Es, "log") => "Registro".to_string(),
            (Lang::Es, "input") => "Entrada".to_string(),
            (Lang::Es, "domain") => "Dominio".to_string(),
            (Lang::Es, "persistence") => "Persistencia".to_string(),
            (Lang::Es, "http") => "HTTP".to_string(),
            (Lang::Es, "ui") => "Interfaz".to_string(),
            (Lang::Es, "service") => "Servicio".to_string(),
            (Lang::Es, "database") => "Base de datos".to_string(),

            _ => humanize_token(cat),
        }
    }

    pub fn verdict_label(self, verdict: &str) -> String {
        let norm = verdict.trim().to_ascii_uppercase();
        match (self, norm.as_str()) {
            (Lang::En, "PASS") => "Passed".to_string(),
            (Lang::En, "CONCERNS") => "Concerns".to_string(),
            (Lang::En, "REJECT") => "Rejected".to_string(),
            (Lang::Es, "PASS") => "Aprobado".to_string(),
            (Lang::Es, "CONCERNS") => "Con observaciones".to_string(),
            (Lang::Es, "REJECT") => "Rechazado".to_string(),
            (Lang::Pt, "PASS") => "Aprovado".to_string(),
            (Lang::Pt, "CONCERNS") => "Com ressalvas".to_string(),
            (Lang::Pt, "REJECT") => "Rejeitado".to_string(),
            (Lang::Fr, "PASS") => "Validé".to_string(),
            (Lang::Fr, "CONCERNS") => "Réserves".to_string(),
            (Lang::Fr, "REJECT") => "Rejeté".to_string(),
            (Lang::De, "PASS") => "Bestanden".to_string(),
            (Lang::De, "CONCERNS") => "Bedenken".to_string(),
            (Lang::De, "REJECT") => "Abgelehnt".to_string(),
            _ => humanize_token(verdict),
        }
    }

    pub fn audit_mode_label(self, mode: &str) -> String {
        let norm = mode.trim().to_ascii_lowercase();
        match (self, norm.as_str()) {
            (Lang::En, "blind") => "Blind Audit".to_string(),
            (Lang::En, "handoff") => "Handoff Review".to_string(),
            (Lang::Es, "blind") => "Auditoría ciega".to_string(),
            (Lang::Es, "handoff") => "Revisión de traspaso".to_string(),
            (Lang::Pt, "blind") => "Auditoria cega".to_string(),
            (Lang::Pt, "handoff") => "Revisão de repasse".to_string(),
            (Lang::Fr, "blind") => "Audit à l'aveugle".to_string(),
            (Lang::Fr, "handoff") => "Revue de transfert".to_string(),
            (Lang::De, "blind") => "Blindprüfung".to_string(),
            (Lang::De, "handoff") => "Übergabeprüfung".to_string(),
            _ => humanize_token(mode),
        }
    }

    pub fn checked_label(self, checked: bool) -> &'static str {
        match (self, checked) {
            (Lang::En, true) => "Checked",
            (Lang::En, false) => "Unchecked",
            (Lang::Es, true) => "Revisado",
            (Lang::Es, false) => "Sin revisar",
            (Lang::Pt, true) => "Verificado",
            (Lang::Pt, false) => "Pendente",
            (Lang::Fr, true) => "Vérifié",
            (Lang::Fr, false) => "Non vérifié",
            (Lang::De, true) => "Geprüft",
            (Lang::De, false) => "Ungeprüft",
        }
    }

    pub fn approval_status_label(self, state: &str) -> &'static str {
        match (self, state.trim().to_ascii_uppercase().as_str()) {
            (Lang::En, "APPROVED") => "Approved",
            (Lang::En, "STALE") => "Stale",
            (Lang::En, _) => "Pending",
            (Lang::Es, "APPROVED") => "Aprobado",
            (Lang::Es, "STALE") => "Desactualizado",
            (Lang::Es, _) => "Pendiente",
            (Lang::Pt, "APPROVED") => "Aprovado",
            (Lang::Pt, "STALE") => "Desatualizado",
            (Lang::Pt, _) => "Pendente",
            (Lang::Fr, "APPROVED") => "Approuvé",
            (Lang::Fr, "STALE") => "Obsolète",
            (Lang::Fr, _) => "En attente",
            (Lang::De, "APPROVED") => "Freigegeben",
            (Lang::De, "STALE") => "Veraltet",
            (Lang::De, _) => "Ausstehend",
        }
    }

    pub fn tier_label(self, tier: &str) -> &'static str {
        match (self, tier.trim().to_ascii_lowercase().as_str()) {
            (Lang::En, "low") => "Low",
            (Lang::En, "medium") => "Medium",
            (Lang::En, _) => "High",
            (Lang::Es, "low") => "Bajo",
            (Lang::Es, "medium") => "Medio",
            (Lang::Es, _) => "Alto",
            (Lang::Pt, "low") => "Baixo",
            (Lang::Pt, "medium") => "Médio",
            (Lang::Pt, _) => "Alto",
            (Lang::Fr, "low") => "Faible",
            (Lang::Fr, "medium") => "Moyen",
            (Lang::Fr, _) => "Élevé",
            (Lang::De, "low") => "Niedrig",
            (Lang::De, "medium") => "Mittel",
            (Lang::De, _) => "Hoch",
        }
    }

    pub fn strings(self) -> &'static Strings {
        match self {
            Lang::En => &STR_EN,
            Lang::Es => &STR_ES,
            Lang::Pt => &STR_PT,
            Lang::Fr => &STR_FR,
            Lang::De => &STR_DE,
        }
    }
}

/// Convert raw snake_case / kebab-case tokens into readable Title Case text.
pub fn humanize_token(raw: &str) -> String {
    let words: Vec<String> = raw
        .split(['_', '-', ':'])
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => {
                    let mut s = first.to_uppercase().to_string();
                    s.push_str(&chars.as_str().to_lowercase());
                    s
                }
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        raw.trim().to_string()
    } else {
        words.join(" ")
    }
}

/// Heuristic language detection from dossier/scope text.
/// Returns `Lang::En` unless a non-English language clearly wins (score >= 2).
pub fn detect_lang_from_text(text: &str) -> Lang {
    if text.trim().is_empty() {
        return Lang::En;
    }
    let lower = text.to_lowercase();
    let mut es = 0i32;
    let mut pt = 0i32;
    let mut fr = 0i32;
    let mut de = 0i32;

    for ch in lower.chars() {
        match ch {
            'ñ' | '¿' | '¡' => es += 3,
            'ã' | 'õ' => pt += 3,
            'ç' => {
                pt += 1;
                fr += 1;
            }
            'à' | 'è' | 'ê' | 'ë' | 'î' | 'ï' | 'ô' | 'ù' | 'û' => fr += 1,
            'ß' | 'ä' | 'ö' => de += 2,
            'á' | 'é' | 'í' | 'ó' | 'ú' => {
                es += 1;
                pt += 1;
            }
            _ => {}
        }
    }

    for word in lower.split(|c: char| !c.is_alphabetic()) {
        match word {
            "el" | "la" | "los" | "las" | "con" | "que" | "del" | "por" | "como"
            | "cuando" | "revisión" | "actualización" | "verificar" | "módulo" | "cambio"
            | "factura" | "facturación" | "cliente" | "tabla" | "error" | "problema"
            | "humano" | "requiere" | "sobre" | "entre" => es += 1,
            "para" => {
                es += 1;
                pt += 1;
            }
            "das" => {
                pt += 1;
                de += 1;
            }
            "não" | "com" | "uma" | "dos" | "pela" | "pelo" | "ação"
            | "revisão" | "verificação" | "alteração" => pt += 1,
            "les" | "des" | "avec" | "pour" | "dans" | "sur" | "une" | "est" | "vérifier"
            | "modification" | "erreur" => fr += 1,
            "der" | "die" | "und" | "nicht" | "mit" | "für" | "eine" | "prüfen"
            | "fehler" | "änderung" => de += 1,
            _ => {}
        }
    }

    let best = [(Lang::Es, es), (Lang::Pt, pt), (Lang::Fr, fr), (Lang::De, de)]
        .into_iter()
        .max_by_key(|(_, score)| *score);

    match best {
        Some((lang, score)) if score >= 2 => lang,
        _ => Lang::En,
    }
}

pub fn resolve_lang(
    cli_lang: Option<&str>,
    dossier_lang: Option<&str>,
    config_lang: Option<&str>,
    sample_text: &str,
) -> Lang {
    for candidate in [cli_lang, dossier_lang, config_lang] {
        if let Some(raw) = candidate
            && let Some(parsed) = Lang::parse(raw)
        {
            return parsed;
        }
    }
    detect_lang_from_text(sample_text)
}

pub struct Strings {
    pub filter_chapters: &'static str,
    pub toggle_sidebar: &'static str,
    pub all_chapters: &'static str,
    pub book_view: &'static str,
    pub pdf_print: &'static str,
    pub dark_mode: &'static str,
    pub light_mode: &'static str,
    pub keys_hint: &'static str,
    pub sidebar_label: &'static str,

    pub approved_by: &'static str,
    pub stale_approval: &'static str,
    pub pending_signoff: &'static str,

    pub ch_overview: &'static str,
    pub ch_workflow: &'static str,
    pub ch_diagnostic: &'static str,
    pub ch_diagnostic_full: &'static str,
    pub ch_impact: &'static str,
    pub ch_impact_full: &'static str,
    pub ch_edge_cases: &'static str,
    pub ch_edge_cases_full: &'static str,
    pub ch_diffs: &'static str,
    pub ch_verification: &'static str,
    pub ch_audit: &'static str,
    pub ch_audit_full: &'static str,
    pub ch_signoff: &'static str,

    pub kpi_risk: &'static str,
    pub kpi_stage_prefix: &'static str,
    pub kpi_external: &'static str,
    pub kpi_external_sub: &'static str,
    pub kpi_edge_cases: &'static str,
    pub kpi_need_check: &'static str,
    pub kpi_diff_footprint: &'static str,
    pub kpi_files: &'static str,
    pub kpi_lines: &'static str,
    pub kpi_verification: &'static str,
    pub kpi_passing_checks: &'static str,
    pub kpi_audit_verdict: &'static str,
    pub kpi_not_audited: &'static str,
    pub pending_label: &'static str,

    pub banner_warn_prefix: &'static str,
    pub banner_unchecked_ext: &'static str,
    pub banner_edge_need_review: &'static str,
    pub banner_ok_prefix: &'static str,
    pub banner_ok_body: &'static str,

    pub acceptance_criteria: &'static str,
    pub project_guidelines: &'static str,
    pub guideline_signoff_tag: &'static str,
    pub entry_prefix: &'static str,
    pub step_word: &'static str,
    pub inputs: &'static str,
    pub defaults_transforms: &'static str,
    pub outputs_side_effects: &'static str,
    pub mermaid_source: &'static str,
    pub root_cause: &'static str,
    pub current_behavior_proof: &'static str,

    pub primary_project_caps: &'static str,
    pub live_database: &'static str,
    pub objects_matched: &'static str,
    pub filter_impacts: &'static str,
    pub th_project: &'static str,
    pub th_status: &'static str,
    pub th_coupling: &'static str,
    pub th_risk: &'static str,
    pub th_analysis_refs: &'static str,
    pub th_action: &'static str,
    pub no_external_projects: &'static str,
    pub blast_radius_hits: &'static str,
    pub structural_findings: &'static str,
    pub call_graph_callers: &'static str,
    pub live_db_objects: &'static str,
    pub th_repo: &'static str,
    pub th_file_line: &'static str,
    pub th_symbol: &'static str,
    pub th_snippet: &'static str,
    pub th_kind: &'static str,
    pub th_entity_symbol: &'static str,
    pub th_hop: &'static str,
    pub th_caller: &'static str,
    pub th_callee: &'static str,

    pub filter_all: &'static str,
    pub filter_needs_check: &'static str,
    pub filter_mitigated: &'static str,
    pub filter_verified: &'static str,
    pub filter_out_of_scope: &'static str,
    pub scenario: &'static str,
    pub edge_context: &'static str,
    pub edge_example: &'static str,
    pub edge_expected: &'static str,
    pub edge_refs: &'static str,
    pub mitigation: &'static str,
    pub resolution: &'static str,

    pub strategy: &'static str,
    pub rollback_plan: &'static str,
    pub planned_files: &'static str,
    pub filter_diff_files: &'static str,
    pub split_view: &'static str,
    pub unified_view: &'static str,
    pub expand_all: &'static str,
    pub collapse_all: &'static str,
    pub proposed_patch_preview: &'static str,
    pub no_diffs_yet: &'static str,

    pub no_verification_yet: &'static str,
    pub exit_ok: &'static str,
    pub failed_label: &'static str,
    pub diff_verified: &'static str,
    pub snapshots_heading: &'static str,
    pub changed_label: &'static str,
    pub unchanged_label: &'static str,
    pub th_behavioral_check: &'static str,
    pub th_before: &'static str,
    pub th_after: &'static str,
    pub th_result: &'static str,
    pub pass_label: &'static str,
    pub fail_label: &'static str,

    pub diff_matched: &'static str,
    pub stale_label: &'static str,
    pub not_audited_badge: &'static str,
    pub reviewer: &'static str,
    pub anti_bias_guards: &'static str,
    pub th_severity: &'static str,
    pub th_category: &'static str,
    pub th_location: &'static str,
    pub th_finding: &'static str,
    pub th_recommendation: &'static str,
    pub missed_external_repos: &'static str,
    pub missed_edge_cases: &'static str,
    pub no_audit_yet_body: &'static str,

    pub check_1: &'static str,
    pub check_2: &'static str,
    pub check_3: &'static str,
    pub check_4: &'static str,
    pub check_5: &'static str,
    pub approve_note_placeholder: &'static str,
    pub copy_command: &'static str,
    pub copy_btn: &'static str,
    pub copied_btn: &'static str,
    pub prev_btn: &'static str,
    pub next_btn: &'static str,
    pub footer_generated_by: &'static str,
    pub footer_branding: &'static str,
    pub footer_offline: &'static str,

    pub portal_title: &'static str,
    pub portal_total_runs: &'static str,
    pub portal_approved: &'static str,
    pub portal_pending_stale: &'static str,
    pub portal_high_critical: &'static str,
    pub portal_search_placeholder: &'static str,
    pub portal_th_task: &'static str,
    pub portal_th_stage: &'static str,
    pub portal_th_risk: &'static str,
    pub portal_th_approval: &'static str,
    pub portal_th_ext_repos: &'static str,
    pub portal_th_reports: &'static str,
    pub portal_empty: &'static str,
    pub portal_pre_edit_btn: &'static str,
    pub portal_final_btn: &'static str,

    pub brief_repo_heading: &'static str,
    pub brief_db_heading: &'static str,
    pub brief_task: &'static str,
    pub brief_primary_project: &'static str,
    pub brief_repo_path: &'static str,
    pub brief_role: &'static str,
    pub brief_role_primary: &'static str,
    pub brief_coupling: &'static str,
    pub brief_symbols: &'static str,
    pub brief_questions_heading: &'static str,
    pub brief_matches_heading: &'static str,
    pub brief_sql_heading: &'static str,
    pub brief_contract_heading: &'static str,
    pub brief_callgraph_heading: &'static str,
    pub brief_return_heading: &'static str,
    pub brief_dbs_inspected: &'static str,
    pub brief_objects_matched: &'static str,

    pub delegation_heading: &'static str,
    pub delegation_model_tier: &'static str,
    pub delegation_effort: &'static str,
    pub delegation_reason: &'static str,

    pub blind_title: &'static str,
    pub blind_protocol: &'static str,
    pub handoff_title: &'static str,
    pub handoff_next_cmd: &'static str,
}

static STR_EN: Strings = Strings {
    filter_chapters: "Filter chapters & files...",
    toggle_sidebar: "Toggle sidebar ([)",
    all_chapters: "All Chapters",
    book_view: "Book View",
    pdf_print: "PDF / Print",
    dark_mode: "Dark Mode",
    light_mode: "Light Mode",
    keys_hint: "Keys: [ sidebar · ←/→ chapter",
    sidebar_label: "Book navigation",

    approved_by: "Approved",
    stale_approval: "Stale Approval",
    pending_signoff: "Pending Sign-Off",

    ch_overview: "Overview & Problem",
    ch_workflow: "Workflow & Data Flow",
    ch_diagnostic: "Diagnostic & Proof",
    ch_diagnostic_full: "Diagnostic & Current-Behavior Proof",
    ch_impact: "Cross-Project Impact",
    ch_impact_full: "Cross-Project Impact Matrix",
    ch_edge_cases: "Edge Cases & Invariants",
    ch_edge_cases_full: "Detected Edge Cases & Invariants",
    ch_diffs: "Proposed Fix & Code Diffs",
    ch_verification: "Verification Evidence",
    ch_audit: "Independent Audit",
    ch_audit_full: "Independent Unbiased Audit",
    ch_signoff: "Human Sign-Off",

    kpi_risk: "Risk Level",
    kpi_stage_prefix: "Stage:",
    kpi_external: "External Projects",
    kpi_external_sub: "Checked in scope",
    kpi_edge_cases: "Edge Cases",
    kpi_need_check: "need human review",
    kpi_diff_footprint: "Diff Footprint",
    kpi_files: "files",
    kpi_lines: "lines",
    kpi_verification: "Verification",
    kpi_passing_checks: "Passing checks",
    kpi_audit_verdict: "Audit Verdict",
    kpi_not_audited: "Not audited yet",
    pending_label: "Pending",

    banner_warn_prefix: "Attention before sign-off:",
    banner_unchecked_ext: "unchecked external repo(s)",
    banner_edge_need_review: "edge case(s) need human review",
    banner_ok_prefix: "Ready for review:",
    banner_ok_body: "external repo(s) checked and no unresolved blockers.",

    acceptance_criteria: "Acceptance Criteria",
    project_guidelines: "Project Guidelines",
    guideline_signoff_tag: "Guideline",
    entry_prefix: "Entry:",
    step_word: "Step",
    inputs: "Inputs:",
    defaults_transforms: "Defaults / Transforms:",
    outputs_side_effects: "Outputs / Side Effects:",
    mermaid_source: "Mermaid flow source",
    root_cause: "Root Cause:",
    current_behavior_proof: "Current Behavior Proof:",

    primary_project_caps: "PRIMARY PROJECT",
    live_database: "Live Database",
    objects_matched: "object(s) matched",
    filter_impacts: "Filter projects, couplings, or file paths...",
    th_project: "Project",
    th_status: "Status",
    th_coupling: "Coupling",
    th_risk: "Risk",
    th_analysis_refs: "Analysis & References",
    th_action: "Action",
    no_external_projects: "No external projects registered in scope.",
    blast_radius_hits: "Deterministic Blast-Radius Hits",
    structural_findings: "Structural Findings: SQL & API/Event Contracts",
    call_graph_callers: "Call-Graph Callers (1-Hop & 2-Hop)",
    live_db_objects: "Live Database Objects: Stored Procedures, Triggers, Views & FKs",
    th_repo: "Repo",
    th_file_line: "File:Line",
    th_symbol: "Symbol",
    th_snippet: "Snippet",
    th_kind: "Kind",
    th_entity_symbol: "Entity / Symbol",
    th_hop: "Hop",
    th_caller: "Caller",
    th_callee: "Callee",

    filter_all: "All",
    filter_needs_check: "Needs Review",
    filter_mitigated: "Mitigated",
    filter_verified: "Verified",
    filter_out_of_scope: "Out of Scope",
    scenario: "Scenario:",
    edge_context: "Context:",
    edge_example: "Concrete Example:",
    edge_expected: "Expected Behavior:",
    edge_refs: "References:",
    mitigation: "Mitigation:",
    resolution: "Resolution:",

    strategy: "Strategy:",
    rollback_plan: "Rollback Plan:",
    planned_files: "Planned Files:",
    filter_diff_files: "Filter diff files...",
    split_view: "Split View",
    unified_view: "Unified View",
    expand_all: "Expand All",
    collapse_all: "Collapse All",
    proposed_patch_preview: "No working-tree git diff yet. Showing proposed patch preview:",
    no_diffs_yet: "No code diffs captured yet for this run.",

    no_verification_yet: "No post-edit verification results recorded yet.",
    exit_ok: "Passed",
    failed_label: "Failed",
    diff_verified: "Diff Verified",
    snapshots_heading: "Characterization Snapshots (Before / After)",
    changed_label: "Changed",
    unchanged_label: "Unchanged",
    th_behavioral_check: "Behavioral Check",
    th_before: "Before",
    th_after: "After",
    th_result: "Result",
    pass_label: "Pass",
    fail_label: "Fail",

    diff_matched: "Diff Matched",
    stale_label: "Stale",
    not_audited_badge: "Not Audited",
    reviewer: "Reviewer:",
    anti_bias_guards: "Anti-Bias Guards Applied",
    th_severity: "Severity",
    th_category: "Category",
    th_location: "Location",
    th_finding: "Finding",
    th_recommendation: "Recommendation",
    missed_external_repos: "Missed External Repos:",
    missed_edge_cases: "Missed Edge Cases:",
    no_audit_yet_body: "No independent audit recorded yet. Generate a blind brief for a fresh reviewer, then record its verdict.",

    check_1: "Workflow map accurately reflects entry point, inputs, defaults, transforms, and side effects.",
    check_2: "Root cause diagnostic is backed by concrete reproduction proof.",
    check_3: "Every registered external project and blast-radius hit has been accounted for.",
    check_4: "All detected edge cases have acceptable mitigations or explicit human notes.",
    check_5: "Diff footprint and verification outputs match the intended change.",
    approve_note_placeholder: "Optional sign-off note (appended as --note \"...\")...",
    copy_command: "Copy Command",
    copy_btn: "Copy",
    copied_btn: "Copied!",
    prev_btn: "← Previous",
    next_btn: "Next →",
    footer_generated_by: "Generated by",
    footer_branding: "Branding:",
    footer_offline: "Self-contained offline verification book",

    portal_title: "jujilin Verification Archive",
    portal_total_runs: "Total Runs",
    portal_approved: "Approved",
    portal_pending_stale: "Pending / Stale",
    portal_high_critical: "High / Critical",
    portal_search_placeholder: "Search task ID, title, stage, or risk...",
    portal_th_task: "Task",
    portal_th_stage: "Stage",
    portal_th_risk: "Risk",
    portal_th_approval: "Approval",
    portal_th_ext_repos: "Ext Repos",
    portal_th_reports: "Reports",
    portal_empty: "No runs recorded yet. Start with",
    portal_pre_edit_btn: "Pre-Edit Book",
    portal_final_btn: "Final Book",

    brief_repo_heading: "Investigation Brief",
    brief_db_heading: "Live Database Audit Brief",
    brief_task: "Task",
    brief_primary_project: "Primary Project",
    brief_repo_path: "Repo Path",
    brief_role: "Role",
    brief_role_primary: "Primary repository under change",
    brief_coupling: "Declared Coupling",
    brief_symbols: "Tracked Symbols",
    brief_questions_heading: "Required Audit Questions",
    brief_matches_heading: "Deterministic Matches",
    brief_sql_heading: "SQL & Data-Layer Findings",
    brief_contract_heading: "API & Event Contract Findings",
    brief_callgraph_heading: "Call-Graph Callers",
    brief_return_heading: "Return Format",
    brief_dbs_inspected: "Databases Inspected",
    brief_objects_matched: "Objects Matched",

    delegation_heading: "Recommended Model & Effort Delegation",
    delegation_model_tier: "Model Tier",
    delegation_effort: "Reasoning Effort",
    delegation_reason: "Rationale",

    blind_title: "Blind Independent Audit Brief",
    blind_protocol: "Anti-Bias Isolation Protocol",
    handoff_title: "Handoff Pack",
    handoff_next_cmd: "Next Recommended Command",
};

static STR_ES: Strings = Strings {
    filter_chapters: "Filtrar capítulos y archivos...",
    toggle_sidebar: "Mostrar/ocultar barra lateral ([)",
    all_chapters: "Todos los capítulos",
    book_view: "Vista libro",
    pdf_print: "PDF / Imprimir",
    dark_mode: "Modo oscuro",
    light_mode: "Modo claro",
    keys_hint: "Teclas: [ barra · ←/→ capítulo",
    sidebar_label: "Navegación del libro",

    approved_by: "Aprobado",
    stale_approval: "Aprobación desactualizada",
    pending_signoff: "Pendiente de aprobación",

    ch_overview: "Resumen y Problema",
    ch_workflow: "Flujo de Trabajo y Datos",
    ch_diagnostic: "Diagnóstico y Evidencia",
    ch_diagnostic_full: "Diagnóstico y Prueba del Comportamiento Actual",
    ch_impact: "Impacto entre Proyectos",
    ch_impact_full: "Matriz de Impacto entre Proyectos",
    ch_edge_cases: "Casos Borde e Invariantes",
    ch_edge_cases_full: "Casos Borde e Invariantes Detectados",
    ch_diffs: "Solución Propuesta y Diferencias",
    ch_verification: "Evidencia de Verificación",
    ch_audit: "Auditoría Independiente",
    ch_audit_full: "Auditoría Independiente sin Sesgo",
    ch_signoff: "Aprobación Humana",

    kpi_risk: "Nivel de Riesgo",
    kpi_stage_prefix: "Etapa:",
    kpi_external: "Proyectos Externos",
    kpi_external_sub: "Revisados en alcance",
    kpi_edge_cases: "Casos Borde",
    kpi_need_check: "requieren revisión",
    kpi_diff_footprint: "Alcance del Diff",
    kpi_files: "archivos",
    kpi_lines: "líneas",
    kpi_verification: "Verificación",
    kpi_passing_checks: "Pruebas exitosas",
    kpi_audit_verdict: "Veredicto de Auditoría",
    kpi_not_audited: "Sin auditar",
    pending_label: "Pendiente",

    banner_warn_prefix: "Atención antes de aprobar:",
    banner_unchecked_ext: "repositorio(s) externo(s) sin revisar",
    banner_edge_need_review: "caso(s) borde requieren revisión humana",
    banner_ok_prefix: "Listo para revisión:",
    banner_ok_body: "repositorio(s) externo(s) revisados y sin bloqueos pendientes.",

    acceptance_criteria: "Criterios de Aceptación",
    project_guidelines: "Lineamientos del Proyecto",
    guideline_signoff_tag: "Lineamiento",
    entry_prefix: "Entrada:",
    step_word: "Paso",
    inputs: "Entradas:",
    defaults_transforms: "Valores por defecto / Transformaciones:",
    outputs_side_effects: "Salidas / Efectos secundarios:",
    mermaid_source: "Fuente del diagrama Mermaid",
    root_cause: "Causa raíz:",
    current_behavior_proof: "Prueba del comportamiento actual:",

    primary_project_caps: "PROYECTO PRINCIPAL",
    live_database: "Base de Datos",
    objects_matched: "objeto(s) coincidente(s)",
    filter_impacts: "Filtrar proyectos, acoplamientos o rutas...",
    th_project: "Proyecto",
    th_status: "Estado",
    th_coupling: "Acoplamiento",
    th_risk: "Riesgo",
    th_analysis_refs: "Análisis y Referencias",
    th_action: "Acción",
    no_external_projects: "No hay proyectos externos registrados en el alcance.",
    blast_radius_hits: "Coincidencias de Radio de Impacto",
    structural_findings: "Hallazgos Estructurales: SQL y Contratos API/Eventos",
    call_graph_callers: "Llamadores en Grafo de Llamadas (1 y 2 saltos)",
    live_db_objects: "Objetos de Base de Datos: Procedimientos, Disparadores, Vistas y Claves",
    th_repo: "Repositorio",
    th_file_line: "Archivo:Línea",
    th_symbol: "Símbolo",
    th_snippet: "Fragmento",
    th_kind: "Tipo",
    th_entity_symbol: "Entidad / Símbolo",
    th_hop: "Salto",
    th_caller: "Llamador",
    th_callee: "Invocado",

    filter_all: "Todos",
    filter_needs_check: "Requiere revisión",
    filter_mitigated: "Mitigado",
    filter_verified: "Verificado",
    filter_out_of_scope: "Fuera de alcance",
    scenario: "Escenario:",
    edge_context: "Contexto:",
    edge_example: "Ejemplo concreto:",
    edge_expected: "Comportamiento esperado:",
    edge_refs: "Referencias:",
    mitigation: "Mitigación:",
    resolution: "Resolución:",

    strategy: "Estrategia:",
    rollback_plan: "Plan de reversión:",
    planned_files: "Archivos planificados:",
    filter_diff_files: "Filtrar archivos modificados...",
    split_view: "Vista dividida",
    unified_view: "Vista unificada",
    expand_all: "Expandir todo",
    collapse_all: "Contraer todo",
    proposed_patch_preview: "Aún no hay diff en el árbol de trabajo. Vista previa del parche:",
    no_diffs_yet: "No hay diferencias de código capturadas para esta ejecución.",

    no_verification_yet: "Aún no hay resultados de verificación posteriores a la edición.",
    exit_ok: "Exitoso",
    failed_label: "Fallido",
    diff_verified: "Verificado en diff",
    snapshots_heading: "Capturas de Caracterización (Antes / Después)",
    changed_label: "Con cambios",
    unchanged_label: "Sin cambios",
    th_behavioral_check: "Prueba de Comportamiento",
    th_before: "Antes",
    th_after: "Después",
    th_result: "Resultado",
    pass_label: "Aprobado",
    fail_label: "Fallido",

    diff_matched: "Coincide con diff",
    stale_label: "Desactualizado",
    not_audited_badge: "Sin auditar",
    reviewer: "Revisor:",
    anti_bias_guards: "Controles anti-sesgo aplicados",
    th_severity: "Severidad",
    th_category: "Categoría",
    th_location: "Ubicación",
    th_finding: "Hallazgo",
    th_recommendation: "Recomendación",
    missed_external_repos: "Repositorios externos omitidos:",
    missed_edge_cases: "Casos borde omitidos:",
    no_audit_yet_body: "Aún no hay auditoría independiente registrada. Genera un informe ciego para otro agente revisor y registra su veredicto.",

    check_1: "El mapa de flujo refleja con precisión la entrada, valores por defecto, transformaciones y efectos secundarios.",
    check_2: "El diagnóstico de causa raíz está respaldado por evidencia reproducible.",
    check_3: "Cada proyecto externo registrado y coincidencia de impacto ha sido evaluado.",
    check_4: "Todos los casos borde detectados tienen mitigaciones aceptables o notas explícitas.",
    check_5: "Las diferencias de código y pruebas coinciden con el cambio solicitado.",
    approve_note_placeholder: "Nota opcional de aprobación (se agrega como --note \"...\")...",
    copy_command: "Copiar comando",
    copy_btn: "Copiar",
    copied_btn: "¡Copiado!",
    prev_btn: "← Anterior",
    next_btn: "Siguiente →",
    footer_generated_by: "Generado por",
    footer_branding: "Marca:",
    footer_offline: "Libro de verificación autónomo sin conexión",

    portal_title: "Archivo de Verificación jujilin",
    portal_total_runs: "Ejecuciones totales",
    portal_approved: "Aprobadas",
    portal_pending_stale: "Pendientes / Desact.",
    portal_high_critical: "Alto / Crítico",
    portal_search_placeholder: "Buscar tarea, título, etapa o riesgo...",
    portal_th_task: "Tarea",
    portal_th_stage: "Etapa",
    portal_th_risk: "Riesgo",
    portal_th_approval: "Aprobación",
    portal_th_ext_repos: "Repos ext.",
    portal_th_reports: "Informes",
    portal_empty: "Aún no hay ejecuciones registradas. Inicia con",
    portal_pre_edit_btn: "Libro previo",
    portal_final_btn: "Libro final",

    brief_repo_heading: "Informe de Investigación",
    brief_db_heading: "Informe de Auditoría de Base de Datos",
    brief_task: "Tarea",
    brief_primary_project: "Proyecto principal",
    brief_repo_path: "Ruta del repositorio",
    brief_role: "Rol",
    brief_role_primary: "Repositorio principal bajo cambio",
    brief_coupling: "Acoplamiento declarado",
    brief_symbols: "Símbolos rastreados",
    brief_questions_heading: "Preguntas Obligatorias de Auditoría",
    brief_matches_heading: "Coincidencias Deterministas",
    brief_sql_heading: "Hallazgos SQL y Capa de Datos",
    brief_contract_heading: "Hallazgos de Contratos API y Eventos",
    brief_callgraph_heading: "Llamadores en Grafo de Llamadas",
    brief_return_heading: "Formato de Respuesta",
    brief_dbs_inspected: "Bases de datos inspeccionadas",
    brief_objects_matched: "Objetos coincidentes",

    delegation_heading: "Delegación Recomendada de Modelo y Esfuerzo",
    delegation_model_tier: "Nivel de modelo",
    delegation_effort: "Esfuerzo de razonamiento",
    delegation_reason: "Justificación",

    blind_title: "Informe de Auditoría Independiente a Ciegas",
    blind_protocol: "Protocolo de Aislamiento Anti-Sesgo",
    handoff_title: "Paquete de Traspaso",
    handoff_next_cmd: "Siguiente Comando Recomendado",
};

static STR_PT: Strings = Strings {
    ch_overview: "Visão Geral e Problema",
    ch_workflow: "Fluxo de Trabalho e Dados",
    ch_diagnostic: "Diagnóstico e Evidências",
    ch_diagnostic_full: "Diagnóstico e Prova de Comportamento",
    ch_impact: "Impacto entre Projetos",
    ch_impact_full: "Matriz de Impacto entre Projetos",
    ch_edge_cases: "Casos de Borda e Invariantes",
    ch_edge_cases_full: "Casos de Borda Detectados",
    ch_diffs: "Correção Proposta e Diffs",
    ch_verification: "Evidências de Verificação",
    ch_audit: "Auditoria Independente",
    ch_audit_full: "Auditoria Independente sem Viés",
    ch_signoff: "Aprovação Humana",
    dark_mode: "Modo escuro",
    light_mode: "Modo claro",
    portal_title: "Arquivo de Verificação jujilin",
    project_guidelines: "Diretrizes do Projeto",
    guideline_signoff_tag: "Diretriz",
    delegation_heading: "Delegação Recomendada de Modelo e Esforço",
    delegation_model_tier: "Nível de modelo",
    delegation_effort: "Esforço de raciocínio",
    delegation_reason: "Justificativa",
    ..STR_EN
};

static STR_FR: Strings = Strings {
    ch_overview: "Aperçu et Problème",
    ch_workflow: "Flux de Travail et Données",
    ch_diagnostic: "Diagnostic et Preuves",
    ch_diagnostic_full: "Diagnostic et Preuve du Comportement",
    ch_impact: "Impact Inter-Projets",
    ch_impact_full: "Matrice d'Impact Inter-Projets",
    ch_edge_cases: "Cas Limites et Invariants",
    ch_edge_cases_full: "Cas Limites Détectés",
    ch_diffs: "Correctif Proposé et Diffs",
    ch_verification: "Preuves de Vérification",
    ch_audit: "Audit Indépendant",
    ch_audit_full: "Audit Indépendant sans Biais",
    ch_signoff: "Validation Humaine",
    dark_mode: "Mode sombre",
    light_mode: "Mode clair",
    portal_title: "Archive de Vérification jujilin",
    project_guidelines: "Directives du Projet",
    guideline_signoff_tag: "Directive",
    delegation_heading: "Délégation Recommandée de Modèle et d'Effort",
    delegation_model_tier: "Niveau de modèle",
    delegation_effort: "Effort de raisonnement",
    delegation_reason: "Justification",
    ..STR_EN
};

static STR_DE: Strings = Strings {
    ch_overview: "Übersicht und Problem",
    ch_workflow: "Arbeits- und Datenfluss",
    ch_diagnostic: "Diagnose und Nachweise",
    ch_diagnostic_full: "Diagnose und Verhaltensnachweis",
    ch_impact: "Projektübergreifende Auswirkung",
    ch_impact_full: "Auswirkungsmatrix",
    ch_edge_cases: "Grenzfälle und Invarianten",
    ch_edge_cases_full: "Erkannte Grenzfälle",
    ch_diffs: "Lösungsvorschlag und Diffs",
    ch_verification: "Verifizierungsnachweise",
    ch_audit: "Unabhängiges Audit",
    ch_audit_full: "Unvoreingenommenes Audit",
    ch_signoff: "Menschliche Freigabe",
    dark_mode: "Dunkler Modus",
    light_mode: "Heller Modus",
    portal_title: "jujilin Verifizierungsarchiv",
    project_guidelines: "Projektrichtlinien",
    guideline_signoff_tag: "Richtlinie",
    delegation_heading: "Empfohlene Modell- und Aufwandsdelegation",
    delegation_model_tier: "Modellstufe",
    delegation_effort: "Denkaufwand",
    delegation_reason: "Begründung",
    ..STR_EN
};
