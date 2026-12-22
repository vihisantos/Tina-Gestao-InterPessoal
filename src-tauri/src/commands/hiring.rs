//! Commands Tauri da contratação por aprovação do proprietário
//! (issue #31).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão,
//! escopo, candidato, modelo pelo perfil do cargo e a transação de
//! contratação acontecem no backend. O frontend envia apenas o
//! reporte de origem e, na decisão, uma das três decisões do
//! cartão, nota opcional e nome editado opcional.
//!
//! Sessão antes da validação nos commands de escrita (padrão M4),
//! reusando a porta de escrita de reportes. Erros técnicos viram
//! mensagem genérica em pt-BR, sem detalhe interno.

use serde::{Deserialize, Serialize};
use tauri::State;
use tina::core::hiring::{HiringDecision, HiringQueueEntry};
use tina::{TinaApp, TinaError};

fn user_facing_error(error: TinaError) -> String {
    match error {
        TinaError::Database(_)
        | TinaError::Migration(_)
        | TinaError::MigrationChecksumConflict(_)
        | TinaError::Io(_)
        | TinaError::Config(_)
        | TinaError::TomlParse(_)
        | TinaError::TomlWrite(_)
        | TinaError::Other(_) => {
            "Não foi possível concluir a operação de contratação. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Cartão de decisão de contratação para a tela de supervisão.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HiringRequestDto {
    pub request_id: String,
    pub company_name: String,
    pub department_name: String,
    pub position_name: String,
    pub supervisor_name: Option<String>,
    pub reporter_name: String,
    pub originating_report_id: String,
    pub originating_task_id: String,
    pub candidate_name: String,
    /// Currículo funcional fictício, já declarado como personagem
    /// de IA no próprio conteúdo.
    pub candidate_cv: serde_json::Value,
    pub business_justification: String,
    pub proposed_competencies: Vec<String>,
    pub proposed_model_id: String,
    pub model_justification: String,
    pub proposed_permissions: Vec<String>,
    /// `pending_owner`, `hired`, `rejected` ou
    /// `adjustments_requested`.
    pub status: String,
    pub status_label: String,
    pub decision_note: Option<String>,
    pub hired_employee_name: Option<String>,
    pub created_at: String,
    pub owner_decision_at: Option<String>,
}

impl From<HiringQueueEntry> for HiringRequestDto {
    fn from(entry: HiringQueueEntry) -> Self {
        let request = entry.request;
        Self {
            request_id: request.id,
            company_name: entry.company_name,
            department_name: entry.department_name,
            position_name: entry.position_name,
            supervisor_name: entry.supervisor_name,
            reporter_name: entry.reporter_name,
            originating_report_id: request.originating_report_id,
            originating_task_id: request.originating_task_id,
            candidate_name: request.candidate_name,
            candidate_cv: request.candidate_cv,
            business_justification: request.business_justification,
            proposed_competencies: request.proposed_competencies,
            proposed_model_id: request.proposed_model_id,
            model_justification: request.model_justification,
            proposed_permissions: request.proposed_permissions,
            status: request.status.as_str().to_string(),
            status_label: request.status.label_pt().to_string(),
            decision_note: request.decision_note,
            hired_employee_name: entry.hired_employee_name,
            created_at: request.created_at,
            owner_decision_at: request.owner_decision_at,
        }
    }
}

async fn dto_for(
    state: &TinaApp,
    company_id: &str,
    request_id: &str,
) -> Result<HiringRequestDto, String> {
    state
        .owner_company_hiring_requests(company_id)
        .await
        .map_err(user_facing_error)?
        .into_iter()
        .find(|entry| entry.request.id == request_id)
        .map(HiringRequestDto::from)
        .ok_or_else(|| {
            "Não foi possível concluir a operação de contratação. Tente novamente.".to_string()
        })
}

/// Gera a requisição de contratação a partir de um reporte aberto
/// e escalado. Antes da aprovação, nenhum agente é criado.
#[tauri::command]
pub async fn create_hiring_request(
    state: State<'_, TinaApp>,
    report_id: String,
) -> Result<HiringRequestDto, String> {
    state
        .ensure_owner_capacity_write(&report_id, "hiring_request_create")
        .await
        .map_err(user_facing_error)?;
    let created = state
        .owner_create_hiring_request(&report_id)
        .await
        .map_err(user_facing_error)?;
    dto_for(&state, &created.company_id, &created.id).await
}

/// Fila de requisições de contratação da empresa.
#[tauri::command]
pub async fn list_company_hiring_requests(
    state: State<'_, TinaApp>,
    company_id: String,
) -> Result<Vec<HiringRequestDto>, String> {
    state
        .owner_company_hiring_requests(&company_id)
        .await
        .map(|entries| entries.into_iter().map(HiringRequestDto::from).collect())
        .map_err(user_facing_error)
}

/// Pedido de decisão do proprietário: `approve`,
/// `request_adjustments` ou `reject`, com nota e nome editado
/// opcionais.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecideHiringRequestRequest {
    pub decision: String,
    pub decision_note: Option<String>,
    pub candidate_name: Option<String>,
}

/// Registra a decisão do proprietário. Aprovar cria o funcionário
/// em transação idempotente; as outras decisões não criam agente.
#[tauri::command]
pub async fn decide_hiring_request(
    state: State<'_, TinaApp>,
    request_id: String,
    request: DecideHiringRequestRequest,
) -> Result<HiringRequestDto, String> {
    state
        .ensure_owner_capacity_write(&request_id, "hiring_request_decide")
        .await
        .map_err(user_facing_error)?;
    let decision = HiringDecision::from_str(&request.decision).map_err(user_facing_error)?;
    let decided = state
        .owner_decide_hiring_request(
            &request_id,
            decision,
            request.decision_note.as_deref(),
            request.candidate_name.as_deref(),
        )
        .await
        .map_err(user_facing_error)?;
    dto_for(&state, &decided.company_id, &decided.id).await
}
