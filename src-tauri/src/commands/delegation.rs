//! Commands Tauri da delegação controlada (issue #24).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão,
//! escopo de empresa, autorização, profundidade, teto de
//! autoridade, máquina de estados e idempotência acontecem no
//! backend. O frontend envia apenas seletores e a ação pedida.
//!
//! Sessão antes da validação nos commands de escrita (padrão M4).
//! Erros técnicos viram mensagem genérica em pt-BR, sem detalhe
//! interno.

use serde::{Deserialize, Serialize};
use tauri::State;
use tina::core::delegation::{DelegationAction, DelegationOrigin, DelegationQueueEntry};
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
            "Não foi possível concluir a operação de delegação. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Evento da trilha legível de uma delegação.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegationEventDto {
    pub from_state_label: Option<String>,
    pub to_state: String,
    pub to_state_label: String,
    pub actor_kind: String,
    pub note: Option<String>,
    pub created_at: String,
}

/// Delegação controlada para a tela de supervisão.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegationDto {
    pub delegation_id: String,
    pub company_name: String,
    pub delegator_name: String,
    pub assignee_name: String,
    pub parent_delegation_id: Option<String>,
    pub task_description: String,
    pub origin: String,
    pub origin_label: String,
    pub requires_approval: bool,
    pub depth: i64,
    pub authority_ceiling: i64,
    /// `proposed`, `awaiting_approval`, `executing`, `awaiting`,
    /// `completed`, `failed` ou `cancelled`.
    pub state: String,
    pub state_label: String,
    pub result_summary: Option<String>,
    pub failure_reason: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub events: Vec<DelegationEventDto>,
}

impl From<DelegationQueueEntry> for DelegationDto {
    fn from(entry: DelegationQueueEntry) -> Self {
        let delegation = entry.delegation;
        Self {
            delegation_id: delegation.id,
            company_name: entry.company_name,
            delegator_name: entry.delegator_name,
            assignee_name: entry.assignee_name,
            parent_delegation_id: delegation.parent_delegation_id,
            task_description: delegation.task_description,
            origin: delegation.origin.as_str().to_string(),
            origin_label: delegation.origin.label_pt().to_string(),
            requires_approval: delegation.requires_approval,
            depth: delegation.depth,
            authority_ceiling: delegation.authority_ceiling,
            state: delegation.state.as_str().to_string(),
            state_label: delegation.state.label_pt().to_string(),
            result_summary: delegation.result_summary,
            failure_reason: delegation.failure_reason,
            created_at: delegation.created_at,
            completed_at: delegation.completed_at,
            events: entry
                .events
                .into_iter()
                .map(|event| DelegationEventDto {
                    from_state_label: event.from_state.map(|state| state.label_pt().to_string()),
                    to_state: event.to_state.as_str().to_string(),
                    to_state_label: event.to_state.label_pt().to_string(),
                    actor_kind: event.actor_kind,
                    note: event.note,
                    created_at: event.created_at,
                })
                .collect(),
        }
    }
}

async fn dto_for(
    state: &TinaApp,
    company_id: &str,
    delegation_id: &str,
) -> Result<DelegationDto, String> {
    state
        .owner_company_delegations(company_id)
        .await
        .map_err(user_facing_error)?
        .into_iter()
        .find(|entry| entry.delegation.id == delegation_id)
        .map(DelegationDto::from)
        .ok_or_else(|| {
            "Não foi possível concluir a operação de delegação. Tente novamente.".to_string()
        })
}

/// Pedido de criação de delegação controlada.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateDelegationRequest {
    pub company_id: String,
    pub delegator_id: String,
    pub assignee_id: String,
    pub parent_delegation_id: Option<String>,
    pub task_description: String,
    /// `tina` ou `supervisor`.
    pub origin: String,
    pub requires_approval: bool,
    pub idempotency_key: String,
}

/// Cria a delegação em proposta, com autorização no backend.
#[tauri::command]
pub async fn create_delegation(
    state: State<'_, TinaApp>,
    request: CreateDelegationRequest,
) -> Result<DelegationDto, String> {
    state
        .ensure_owner_delegation_write(&request.assignee_id, "delegation_create")
        .await
        .map_err(user_facing_error)?;
    let origin = DelegationOrigin::from_str(&request.origin).map_err(user_facing_error)?;
    let created = state
        .owner_create_delegation(
            &request.company_id,
            &request.delegator_id,
            &request.assignee_id,
            request.parent_delegation_id.as_deref(),
            &request.task_description,
            origin,
            request.requires_approval,
            &request.idempotency_key,
        )
        .await
        .map_err(user_facing_error)?;
    dto_for(&state, &created.company_id, &created.id).await
}

/// Fila de delegações controladas da empresa, com a trilha.
#[tauri::command]
pub async fn list_company_delegations(
    state: State<'_, TinaApp>,
    company_id: String,
) -> Result<Vec<DelegationDto>, String> {
    state
        .owner_company_delegations(&company_id)
        .await
        .map(|entries| entries.into_iter().map(DelegationDto::from).collect())
        .map_err(user_facing_error)
}

/// Pedido de transição: ação da máquina de estados, nota/resumo/
/// motivo opcional e chave de idempotência da conclusão.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionDelegationRequest {
    pub action: String,
    pub note: Option<String>,
    pub completion_key: Option<String>,
}

/// Transiciona a delegação (enviar, aprovar, aguardar, retomar,
/// concluir, falhar ou cancelar).
#[tauri::command]
pub async fn transition_delegation(
    state: State<'_, TinaApp>,
    delegation_id: String,
    request: TransitionDelegationRequest,
) -> Result<DelegationDto, String> {
    state
        .ensure_owner_delegation_write(&delegation_id, "delegation_transition")
        .await
        .map_err(user_facing_error)?;
    let action = DelegationAction::from_str(&request.action).map_err(user_facing_error)?;
    let updated = state
        .owner_transition_delegation(
            &delegation_id,
            action,
            request.note.as_deref(),
            request.completion_key.as_deref(),
        )
        .await
        .map_err(user_facing_error)?;
    dto_for(&state, &updated.company_id, &updated.id).await
}
