//! Domínio e validação pura do reporte de incapacidade
//! (issues #31 e #22, migration 039).
//!
//! Quando um funcionário não consegue concluir uma tarefa, ele
//! reporta a impossibilidade ao supervisor hierárquico com motivo e
//! evidências, preservando o contexto e o estado da tarefa: não
//! improvisa privilégio, não troca o modelo aprovado e não descarta
//! o trabalho. Este módulo é o dono dos tipos de domínio (motivos,
//! classe de tratamento, estados, resoluções) e das validações
//! puras, sem depender de Tauri nem da infra.
//!
//! **Transitório × incapacidade:** indisponibilidade transitória do
//! provedor (rede, limite de taxa, tempo esgotado) é
//! `technical_failure` e recebe tratamento `transient_retry` (nova
//! tentativa com espera); nunca fundamenta proposta de contratação.
//! Falta de habilidade, de ferramenta, negação de política e limite
//! de capacidade são incapacidade real e escalam ao supervisor
//! (`escalated_to_supervisor`). A correspondência motivo → classe é
//! função pura aqui e CHECK no banco (migration 039).
//!
//! A persistência, a resolução do supervisor pela cadeia real e o
//! escopo por instalação/empresa vivem no repositório
//! (`src/infra/capacity_report.rs`), que reexporta estes tipos.

use serde_json::Value;

use crate::core::memory::has_visible_content;
use crate::error::{Result as TinaResult, TinaError};

/// Teto de caracteres do resumo de contexto do reporte.
pub const MAX_CONTEXT_SUMMARY_CHARS: usize = 2000;
/// Mínimo de caracteres visíveis do resumo de contexto.
pub const MIN_CONTEXT_SUMMARY_CHARS: usize = 10;
/// Teto de caracteres do identificador da tarefa preservada.
pub const MAX_TASK_ID_CHARS: usize = 128;
/// Teto de evidências curtas por reporte.
pub const MAX_EVIDENCE_ITEMS: usize = 10;
/// Teto de caracteres de cada evidência curta.
pub const MAX_EVIDENCE_ITEM_CHARS: usize = 500;
/// Teto de caracteres da nota de resolução.
pub const MAX_RESOLUTION_NOTE_CHARS: usize = 1000;

/// Motivo pelo qual o funcionário não concluiu a tarefa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CapacityReason {
    /// Falta habilidade/competência para a tarefa.
    MissingSkill,
    /// Falta ferramenta ou acesso a aplicativo necessário.
    MissingTool,
    /// A política vigente negou a ação pretendida.
    PolicyDenied,
    /// Falha técnica transitória (provedor, rede, limite de taxa).
    TechnicalFailure,
    /// Limite de capacidade (carga, contexto, prazo) sem competência
    /// faltante específica.
    Capacity,
}

impl CapacityReason {
    /// Valor persistido no banco.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingSkill => "missing_skill",
            Self::MissingTool => "missing_tool",
            Self::PolicyDenied => "policy_denied",
            Self::TechnicalFailure => "technical_failure",
            Self::Capacity => "capacity",
        }
    }

    /// Converte o valor recebido; valores desconhecidos são
    /// rejeitados com mensagem clara.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value {
            "missing_skill" => Ok(Self::MissingSkill),
            "missing_tool" => Ok(Self::MissingTool),
            "policy_denied" => Ok(Self::PolicyDenied),
            "technical_failure" => Ok(Self::TechnicalFailure),
            "capacity" => Ok(Self::Capacity),
            other => Err(TinaError::Validation(format!(
                "motivo de incapacidade desconhecido: {other}"
            ))),
        }
    }

    /// Converte o valor persistido; `None` indica dado fora do
    /// domínio (leitura fail-closed no repositório).
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "missing_skill" => Some(Self::MissingSkill),
            "missing_tool" => Some(Self::MissingTool),
            "policy_denied" => Some(Self::PolicyDenied),
            "technical_failure" => Some(Self::TechnicalFailure),
            "capacity" => Some(Self::Capacity),
            _ => None,
        }
    }

    /// Rótulo em português para interface e mensagens.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::MissingSkill => "falta de habilidade",
            Self::MissingTool => "falta de ferramenta",
            Self::PolicyDenied => "política negou a ação",
            Self::TechnicalFailure => "falha técnica transitória",
            Self::Capacity => "limite de capacidade",
        }
    }

    /// `true` quando o motivo é indisponibilidade transitória do
    /// provedor: nova tentativa com espera, nunca contratação.
    pub fn is_transient(self) -> bool {
        matches!(self, Self::TechnicalFailure)
    }

    /// Classe de tratamento derivada do motivo.
    pub fn handling(self) -> ReportHandling {
        if self.is_transient() {
            ReportHandling::TransientRetry
        } else {
            ReportHandling::EscalatedToSupervisor
        }
    }
}

/// Classe de tratamento de um reporte de incapacidade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportHandling {
    /// Incapacidade real: o supervisor hierárquico (ou o
    /// proprietário, sem elo elegível) decide o destino da tarefa.
    EscalatedToSupervisor,
    /// Falha transitória: a tarefa aguarda nova tentativa com
    /// espera; nenhum escalonamento de contratação nasce daqui.
    TransientRetry,
}

impl ReportHandling {
    /// Valor persistido no banco.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EscalatedToSupervisor => "escalated_to_supervisor",
            Self::TransientRetry => "transient_retry",
        }
    }

    /// Converte o valor persistido.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "escalated_to_supervisor" => Some(Self::EscalatedToSupervisor),
            "transient_retry" => Some(Self::TransientRetry),
            _ => None,
        }
    }

    /// Rótulo em português para interface e mensagens.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::EscalatedToSupervisor => "escalado ao supervisor",
            Self::TransientRetry => "nova tentativa com espera",
        }
    }
}

/// Estado de um reporte de incapacidade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportState {
    /// Aguardando resolução; a tarefa segue preservada.
    Open,
    /// Resolvido pelo proprietário, com código de resolução.
    Resolved,
}

impl ReportState {
    /// Valor persistido no banco.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
        }
    }

    /// Converte o valor persistido.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "open" => Some(Self::Open),
            "resolved" => Some(Self::Resolved),
            _ => None,
        }
    }

    /// Rótulo em português para interface e mensagens.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Open => "aberto",
            Self::Resolved => "resolvido",
        }
    }
}

/// Como um reporte foi resolvido.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResolutionCode {
    /// A tarefa foi redistribuída a outro funcionário.
    Reassigned,
    /// O funcionário recebeu a habilidade faltante (treinamento).
    Trained,
    /// A ferramenta ou o acesso faltante foi concedido.
    ToolGranted,
    /// A política foi esclarecida ou ajustada pelo proprietário.
    PolicyClarified,
    /// O reporte fundamenta a requisição de contratação (etapa
    /// seguinte da #31). Só para incapacidade escalada.
    HiringRequested,
    /// A nova tentativa após a falha transitória concluiu a tarefa.
    RetrySucceeded,
    /// Reporte encerrado sem ação (ex.: tarefa cancelada).
    Dismissed,
}

impl ResolutionCode {
    /// Valor persistido no banco.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reassigned => "reassigned",
            Self::Trained => "trained",
            Self::ToolGranted => "tool_granted",
            Self::PolicyClarified => "policy_clarified",
            Self::HiringRequested => "hiring_requested",
            Self::RetrySucceeded => "retry_succeeded",
            Self::Dismissed => "dismissed",
        }
    }

    /// Converte o valor recebido; valores desconhecidos são
    /// rejeitados com mensagem clara.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value {
            "reassigned" => Ok(Self::Reassigned),
            "trained" => Ok(Self::Trained),
            "tool_granted" => Ok(Self::ToolGranted),
            "policy_clarified" => Ok(Self::PolicyClarified),
            "hiring_requested" => Ok(Self::HiringRequested),
            "retry_succeeded" => Ok(Self::RetrySucceeded),
            "dismissed" => Ok(Self::Dismissed),
            other => Err(TinaError::Validation(format!(
                "resolução de reporte desconhecida: {other}"
            ))),
        }
    }

    /// Converte o valor persistido.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "reassigned" => Some(Self::Reassigned),
            "trained" => Some(Self::Trained),
            "tool_granted" => Some(Self::ToolGranted),
            "policy_clarified" => Some(Self::PolicyClarified),
            "hiring_requested" => Some(Self::HiringRequested),
            "retry_succeeded" => Some(Self::RetrySucceeded),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }

    /// Rótulo em português para interface e mensagens.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Reassigned => "tarefa redistribuída",
            Self::Trained => "habilidade atribuída",
            Self::ToolGranted => "ferramenta concedida",
            Self::PolicyClarified => "política esclarecida",
            Self::HiringRequested => "contratação requisitada",
            Self::RetrySucceeded => "nova tentativa concluiu",
            Self::Dismissed => "encerrado sem ação",
        }
    }

    /// `true` quando a resolução é compatível com a classe do
    /// reporte. Erro transitório não gera contratação nem medida de
    /// incapacidade; incapacidade não se encerra como se uma nova
    /// tentativa tivesse bastado.
    pub fn compatible_with(self, handling: ReportHandling) -> bool {
        match handling {
            ReportHandling::TransientRetry => {
                matches!(self, Self::RetrySucceeded | Self::Dismissed)
            }
            ReportHandling::EscalatedToSupervisor => !matches!(self, Self::RetrySucceeded),
        }
    }
}

/// Classe de falha de execução que o runtime pode classificar em um
/// reporte, sem inventar comportamento: cada variante corresponde a
/// um ponto real de detecção do gateway de execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionFailureKind {
    /// A execução foi negada por política/permissão.
    PolicyDenied,
    /// Ferramenta requerida indisponível para o funcionário.
    MissingTool,
    /// Habilidade requerida não vinculada ao funcionário.
    MissingSkill,
    /// Provedor indisponível (rede, limite de taxa, tempo esgotado).
    ProviderTransient,
    /// Limite de capacidade atingido durante a execução.
    CapacityLimit,
}

/// Motivo de reporte correspondente a uma falha de execução.
///
/// Falha transitória do provedor nunca vira incapacidade: o motivo
/// correspondente é `technical_failure`, cuja classe é
/// `transient_retry`.
pub fn reason_for_execution_failure(kind: ExecutionFailureKind) -> CapacityReason {
    match kind {
        ExecutionFailureKind::PolicyDenied => CapacityReason::PolicyDenied,
        ExecutionFailureKind::MissingTool => CapacityReason::MissingTool,
        ExecutionFailureKind::MissingSkill => CapacityReason::MissingSkill,
        ExecutionFailureKind::ProviderTransient => CapacityReason::TechnicalFailure,
        ExecutionFailureKind::CapacityLimit => CapacityReason::Capacity,
    }
}

/// Motivo de um reporte **automático** do runtime, quando houver.
///
/// Só incapacidade real detectada em ponto estruturado do executor
/// gera reporte automático ao supervisor. Falha transitória/técnica
/// do provedor retorna `None`: não gera reporte, não escala e nunca
/// fundamenta contratação — a tarefa segue para nova tentativa pelo
/// caminho normal de execução. (O registro manual de
/// `technical_failure` continua existindo para a tela de supervisão;
/// é o caminho automático que não o cria.)
pub fn automatic_reason_for_execution_failure(
    kind: ExecutionFailureKind,
) -> Option<CapacityReason> {
    match kind {
        ExecutionFailureKind::ProviderTransient => None,
        other => Some(reason_for_execution_failure(other)),
    }
}

/// Sinal estruturado de falha detectado pelo runtime em um ponto
/// real de execução (nunca inferido do texto livre do modelo).
///
/// O contexto e as evidências são curtos e minimizados por quem
/// detecta: códigos e identificadores internos (ferramenta,
/// habilidade, `finish_reason`), sem payload da tarefa, sem saída
/// do modelo e sem segredos. A validação de tamanho/conteúdo é a
/// mesma do registro manual ([`validate_capacity_report`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedExecutionFailure {
    /// Classe da falha detectada.
    pub kind: ExecutionFailureKind,
    /// Resumo de contexto minimizado da impossibilidade.
    pub context_summary: String,
    /// Evidências curtas estruturadas da detecção.
    pub evidence: Vec<String>,
}

/// Reporte de incapacidade validado, pronto para persistência.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCapacityReport {
    /// Motivo validado.
    pub reason: CapacityReason,
    /// Tarefa preservada (aparada).
    pub task_id: String,
    /// Resumo de contexto minimizado (aparado).
    pub context_summary: String,
    /// Evidências curtas validadas (aparadas, sem vazias).
    pub evidence: Vec<String>,
}

impl ValidatedCapacityReport {
    /// Classe de tratamento derivada do motivo.
    pub fn handling(&self) -> ReportHandling {
        self.reason.handling()
    }

    /// Evidências serializadas para persistência (array JSON).
    pub fn evidence_json(&self) -> String {
        Value::Array(
            self.evidence
                .iter()
                .map(|item| Value::String(item.clone()))
                .collect(),
        )
        .to_string()
    }
}

/// Valida um reporte de incapacidade recebido da camada de uso.
///
/// Rejeita motivo desconhecido, tarefa vazia ou extensa demais,
/// resumo sem conteúdo visível, curto ou longo demais e evidências
/// vazias, longas demais ou em excesso. Nenhum campo carrega
/// supervisor, empresa ou classe: o supervisor é resolvido pela
/// cadeia real no repositório e a classe deriva do motivo.
pub fn validate_capacity_report(
    reason_code: &str,
    task_id: &str,
    context_summary: &str,
    evidence: &[String],
) -> TinaResult<ValidatedCapacityReport> {
    let reason = CapacityReason::from_str(reason_code.trim())?;

    let task_id = task_id.trim();
    if task_id.is_empty() || task_id.chars().count() > MAX_TASK_ID_CHARS {
        return Err(TinaError::Validation(
            "identifique a tarefa preservada (até 128 caracteres)".into(),
        ));
    }

    let context_summary = context_summary.trim();
    let summary_chars = context_summary.chars().count();
    if !has_visible_content(context_summary) || summary_chars < MIN_CONTEXT_SUMMARY_CHARS {
        return Err(TinaError::Validation(
            "descreva o contexto da impossibilidade com pelo menos 10 caracteres".into(),
        ));
    }
    if summary_chars > MAX_CONTEXT_SUMMARY_CHARS {
        return Err(TinaError::Validation(
            "o resumo de contexto deve ter no máximo 2000 caracteres".into(),
        ));
    }

    if evidence.len() > MAX_EVIDENCE_ITEMS {
        return Err(TinaError::Validation(
            "registre no máximo 10 evidências curtas".into(),
        ));
    }
    let mut validated_evidence = Vec::with_capacity(evidence.len());
    for item in evidence {
        let item = item.trim();
        if !has_visible_content(item) {
            return Err(TinaError::Validation(
                "evidência vazia não pode ser registrada".into(),
            ));
        }
        if item.chars().count() > MAX_EVIDENCE_ITEM_CHARS {
            return Err(TinaError::Validation(
                "cada evidência deve ter no máximo 500 caracteres".into(),
            ));
        }
        validated_evidence.push(item.to_string());
    }

    Ok(ValidatedCapacityReport {
        reason,
        task_id: task_id.to_string(),
        context_summary: context_summary.to_string(),
        evidence: validated_evidence,
    })
}

/// Resolução validada de um reporte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedResolution {
    /// Código de resolução validado.
    pub code: ResolutionCode,
    /// Nota de resolução aparada, quando informada.
    pub note: Option<String>,
}

/// Valida a resolução de um reporte contra a classe dele.
///
/// Erro transitório não gera proposta de contratação: resolução
/// `hiring_requested` sobre reporte transitório é rejeitada aqui e
/// no banco. Incapacidade escalada não se encerra como
/// `retry_succeeded`.
pub fn validate_resolution(
    resolution_code: &str,
    resolution_note: Option<&str>,
    handling: ReportHandling,
) -> TinaResult<ValidatedResolution> {
    let code = ResolutionCode::from_str(resolution_code.trim())?;
    if !code.compatible_with(handling) {
        return Err(TinaError::Validation(match handling {
            ReportHandling::TransientRetry => {
                "falha transitória não fundamenta contratação nem medida de incapacidade; \
                 resolva pela nova tentativa ou encerre sem ação"
                    .into()
            }
            ReportHandling::EscalatedToSupervisor => {
                "incapacidade escalada não se resolve como nova tentativa; \
                 redistribua, capacite, conceda a ferramenta, esclareça a política, \
                 requisite contratação ou encerre sem ação"
                    .into()
            }
        }));
    }

    let note = match resolution_note {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.chars().count() > MAX_RESOLUTION_NOTE_CHARS {
                return Err(TinaError::Validation(
                    "a nota de resolução deve ter no máximo 1000 caracteres".into(),
                ));
            } else {
                Some(trimmed.to_string())
            }
        }
        None => None,
    };

    Ok(ValidatedResolution { code, note })
}

/// Reporte de incapacidade persistido (migration 039).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityReport {
    /// ID do reporte.
    pub id: String,
    /// Instalação no instante do registro.
    pub installation_id: String,
    /// Empresa no instante do registro.
    pub company_id: String,
    /// Matrícula permanente do funcionário que reportou.
    pub employee_id: String,
    /// Supervisor resolvido pela cadeia real no registro; `None`
    /// significa que a responsabilidade recai sobre o proprietário.
    pub supervisor_id: Option<String>,
    /// Tarefa preservada.
    pub task_id: String,
    /// Motivo do reporte.
    pub reason: CapacityReason,
    /// Classe de tratamento derivada do motivo.
    pub handling: ReportHandling,
    /// Resumo de contexto minimizado.
    pub context_summary: String,
    /// Evidências curtas apresentadas.
    pub evidence: Vec<String>,
    /// Estado atual.
    pub state: ReportState,
    /// Código de resolução, quando resolvido.
    pub resolution_code: Option<ResolutionCode>,
    /// Nota de resolução, quando informada.
    pub resolution_note: Option<String>,
    /// Autor da resolução (`owner`), quando resolvido.
    pub resolved_by: Option<String>,
    /// Instante do registro (UTC, formato SQLite).
    pub created_at: String,
    /// Instante da resolução, quando resolvido.
    pub resolved_at: Option<String>,
}

/// Linha da fila de reportes de incapacidade, com nomes resolvidos
/// para a tela de supervisão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityQueueEntry {
    /// Reporte persistido.
    pub report: CapacityReport,
    /// Nome cadastrado do funcionário que reportou.
    pub employee_name: String,
    /// Nome cadastrado do supervisor, quando houver elo elegível.
    pub supervisor_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falha_tecnica_e_transitoria_e_nao_escala() {
        let reason = CapacityReason::from_str("technical_failure").expect("motivo válido");
        assert!(reason.is_transient());
        assert_eq!(reason.handling(), ReportHandling::TransientRetry);
    }

    #[test]
    fn incapacidade_escala_ao_supervisor() {
        for code in ["missing_skill", "missing_tool", "policy_denied", "capacity"] {
            let reason = CapacityReason::from_str(code).expect("motivo válido");
            assert!(!reason.is_transient(), "{code} não é transitório");
            assert_eq!(
                reason.handling(),
                ReportHandling::EscalatedToSupervisor,
                "{code} escala"
            );
        }
    }

    #[test]
    fn motivo_desconhecido_e_rejeitado() {
        assert!(CapacityReason::from_str("preguica").is_err());
        assert!(
            validate_capacity_report("preguica", "tarefa-1", "contexto suficiente", &[]).is_err()
        );
    }

    #[test]
    fn reporte_valido_apara_e_serializa_evidencias() {
        let report = validate_capacity_report(
            "missing_skill",
            "  tarefa-42  ",
            "  A tarefa exige análise fiscal que não domino.  ",
            &["  habilidade fiscal ausente no vínculo  ".to_string()],
        )
        .expect("reporte válido");
        assert_eq!(report.task_id, "tarefa-42");
        assert_eq!(report.handling(), ReportHandling::EscalatedToSupervisor);
        assert_eq!(
            report.evidence_json(),
            "[\"habilidade fiscal ausente no vínculo\"]"
        );
    }

    #[test]
    fn resumo_curto_invisivel_ou_longo_e_rejeitado() {
        assert!(validate_capacity_report("capacity", "t1", "curto", &[]).is_err());
        assert!(validate_capacity_report("capacity", "t1", "          ", &[]).is_err());
        let longo = "a".repeat(MAX_CONTEXT_SUMMARY_CHARS + 1);
        assert!(validate_capacity_report("capacity", "t1", &longo, &[]).is_err());
        assert!(validate_capacity_report("capacity", "", "contexto suficiente", &[]).is_err());
    }

    #[test]
    fn evidencias_em_excesso_ou_vazias_sao_rejeitadas() {
        let muitas = vec!["evidência válida".to_string(); MAX_EVIDENCE_ITEMS + 1];
        assert!(
            validate_capacity_report("capacity", "t1", "contexto suficiente", &muitas).is_err()
        );
        assert!(validate_capacity_report(
            "capacity",
            "t1",
            "contexto suficiente",
            &["   ".to_string()]
        )
        .is_err());
    }

    #[test]
    fn transitorio_nao_fundamenta_contratacao() {
        let erro = validate_resolution("hiring_requested", None, ReportHandling::TransientRetry)
            .expect_err("transitório não contrata");
        assert!(erro.to_string().contains("transitória"));
        assert!(
            validate_resolution("retry_succeeded", None, ReportHandling::TransientRetry).is_ok()
        );
    }

    #[test]
    fn incapacidade_nao_se_resolve_como_retry() {
        assert!(validate_resolution(
            "retry_succeeded",
            None,
            ReportHandling::EscalatedToSupervisor
        )
        .is_err());
        assert!(validate_resolution(
            "hiring_requested",
            Some("  sem cobertura na equipe  "),
            ReportHandling::EscalatedToSupervisor
        )
        .is_ok());
    }

    #[test]
    fn classificacao_de_falha_de_execucao() {
        assert_eq!(
            reason_for_execution_failure(ExecutionFailureKind::ProviderTransient),
            CapacityReason::TechnicalFailure
        );
        assert_eq!(
            reason_for_execution_failure(ExecutionFailureKind::PolicyDenied),
            CapacityReason::PolicyDenied
        );
        assert_eq!(
            reason_for_execution_failure(ExecutionFailureKind::MissingSkill),
            CapacityReason::MissingSkill
        );
    }

    #[test]
    fn automatico_so_para_incapacidade_real() {
        // Transitório/técnico não gera reporte automático nem
        // fundamenta contratação.
        assert_eq!(
            automatic_reason_for_execution_failure(ExecutionFailureKind::ProviderTransient),
            None
        );
        for (kind, reason) in [
            (
                ExecutionFailureKind::MissingSkill,
                CapacityReason::MissingSkill,
            ),
            (
                ExecutionFailureKind::MissingTool,
                CapacityReason::MissingTool,
            ),
            (
                ExecutionFailureKind::PolicyDenied,
                CapacityReason::PolicyDenied,
            ),
            (
                ExecutionFailureKind::CapacityLimit,
                CapacityReason::Capacity,
            ),
        ] {
            assert_eq!(
                automatic_reason_for_execution_failure(kind),
                Some(reason),
                "{kind:?} escala ao supervisor"
            );
            assert_eq!(reason.handling(), ReportHandling::EscalatedToSupervisor);
        }
    }
}
