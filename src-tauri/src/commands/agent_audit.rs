//! Commands Tauri da auditoria assinada de agentes (issues #56 e
//! #55).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão
//! desbloqueada, escopo (instalação + funcionário) e validação
//! acontecem no backend. O frontend envia apenas seletores e
//! filtros de consulta — IDs recebidos nunca são tratados como
//! prova de autorização.
//!
//! Erros devolvidos à UI são mensagens em pt-BR sem detalhes
//! internos: falhas técnicas (banco, I/O, migração) viram uma
//! mensagem genérica.

use tauri::State;
use tina::infra::agent_audit_chain::{AuditEventRecord, AuditHistoryVerification};
use tina::infra::agent_credentials::EmployeeCredentialStatus;
use tina::{TinaApp, TinaError};

/// Converte um erro do backend em mensagem segura para a UI.
///
/// Mensagens de domínio (validação, acesso negado) já são escritas
/// para o proprietário e passam como estão. Falhas técnicas carregam
/// detalhes internos (SQL, caminhos, checksums) e são substituídas
/// por uma mensagem genérica.
fn user_facing_error(error: TinaError) -> String {
    match error {
        TinaError::Database(_)
        | TinaError::Migration(_)
        | TinaError::MigrationChecksumConflict(_)
        | TinaError::Io(_)
        | TinaError::Config(_)
        | TinaError::TomlParse(_)
        | TinaError::TomlWrite(_) => {
            "Não foi possível concluir a operação de auditoria. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Lista eventos de auditoria assinados de um funcionário, do mais
/// recente ao mais antigo, com filtros opcionais de resultado e
/// período.
#[tauri::command]
pub async fn list_agent_audit_events(
    state: State<'_, TinaApp>,
    employee_id: String,
    outcome: Option<String>,
    occurred_from: Option<String>,
    occurred_to: Option<String>,
    limit: i64,
) -> Result<Vec<AuditEventRecord>, String> {
    state
        .owner_list_agent_audit_events(
            &employee_id,
            outcome.as_deref(),
            occurred_from.as_deref(),
            occurred_to.as_deref(),
            limit,
        )
        .await
        .map_err(user_facing_error)
}

/// Lista somente as recusas assinadas de um funcionário,
/// separadamente das execuções.
#[tauri::command]
pub async fn list_agent_refusals(
    state: State<'_, TinaApp>,
    employee_id: String,
    occurred_from: Option<String>,
    occurred_to: Option<String>,
    limit: i64,
) -> Result<Vec<AuditEventRecord>, String> {
    state
        .owner_list_agent_refusals(
            &employee_id,
            occurred_from.as_deref(),
            occurred_to.as_deref(),
            limit,
        )
        .await
        .map_err(user_facing_error)
}

/// Verifica as cadeias de auditoria de um funcionário contra as
/// âncoras do cofre Windows.
#[tauri::command]
pub async fn verify_agent_audit_history(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<AuditHistoryVerification, String> {
    state
        .owner_verify_agent_audit_history(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Estado da credencial de assinatura de um funcionário, sem expor
/// material de chave.
#[tauri::command]
pub async fn employee_credential_status(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Option<EmployeeCredentialStatus>, String> {
    state
        .owner_employee_credential_status(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Provisiona a credencial de assinatura de um funcionário (chave
/// privada no cofre Windows). Retorna a identidade da credencial.
#[tauri::command]
pub async fn provision_employee_credential(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<String, String> {
    state
        .owner_provision_employee_credential(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Revoga permanentemente a credencial ativa de um funcionário.
#[tauri::command]
pub async fn revoke_employee_credential(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<(), String> {
    state
        .owner_revoke_employee_credential(&employee_id)
        .await
        .map_err(user_facing_error)
}
