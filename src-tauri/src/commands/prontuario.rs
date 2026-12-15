//! Commands Tauri do prontuário profissional dos funcionários
//! (issue #57).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão
//! desbloqueada, escopo (instalação + funcionário), origem do
//! registro e auditoria das consultas acontecem no backend. O
//! frontend envia apenas seletores e o conteúdo do registro — IDs
//! recebidos nunca são tratados como prova de autorização, e nenhum
//! pedido carrega empresa de origem, autor ou instante: a origem
//! gravada é sempre a empresa atual do funcionário resolvida pelo
//! backend (migration 036).
//!
//! Erros devolvidos à UI são mensagens em pt-BR sem detalhes internos:
//! falhas técnicas (banco, I/O, migração) viram uma mensagem genérica.

use serde::Deserialize;
use tauri::State;
use tina::core::prontuario::record_draft_from_persisted;
use tina::infra::{CompanyTransfer, ProfessionalRecord, TransferTarget};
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
            "Não foi possível concluir a operação de prontuário. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Lista o histórico completo do prontuário do funcionário, com a
/// empresa de origem de cada registro. A consulta é auditada.
#[tauri::command]
pub async fn list_employee_record_history(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<ProfessionalRecord>, String> {
    state
        .owner_employee_record_history(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Lista o perfil vigente do prontuário do funcionário (versões
/// atuais). A consulta é auditada.
#[tauri::command]
pub async fn list_employee_current_records(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<ProfessionalRecord>, String> {
    state
        .owner_employee_current_records(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Pedido de registro de um fato no prontuário.
///
/// `category` e `evidenceStatus` chegam como os valores persistidos
/// (`skill`, `claimed`, `verified`, …) e são validados no backend.
/// Evidência (`verified`) exige `evidenceRef` com a referência à
/// comprovação; sem ela, o registro é uma declaração.
/// `supersedesId` marca uma correção/comprovação da versão anterior.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppendEmployeeRecordRequest {
    pub category: String,
    pub description: String,
    pub evidence_status: String,
    pub evidence_ref: Option<String>,
    pub supersedes_id: Option<String>,
}

/// Acrescenta um registro ao prontuário. Devolve o registro gravado,
/// com a empresa de origem resolvida pelo backend.
#[tauri::command]
pub async fn append_employee_record(
    state: State<'_, TinaApp>,
    employee_id: String,
    request: AppendEmployeeRecordRequest,
) -> Result<ProfessionalRecord, String> {
    let draft = record_draft_from_persisted(
        &request.category,
        &request.description,
        &request.evidence_status,
        request.evidence_ref.as_deref(),
        request.supersedes_id.as_deref(),
    )?;
    state
        .owner_append_employee_record(&employee_id, draft)
        .await
        .map_err(user_facing_error)
}

/// Pedido de transferência do funcionário para um cargo de outra
/// empresa. O motivo é obrigatório e fica registrado.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferEmployeeCompanyRequest {
    pub to_position_id: String,
    pub reason: String,
}

/// Transfere o funcionário entre empresas, preservando o prontuário
/// e as origens dos registros. Devolve a transferência registrada.
#[tauri::command]
pub async fn transfer_employee_company(
    state: State<'_, TinaApp>,
    employee_id: String,
    request: TransferEmployeeCompanyRequest,
) -> Result<CompanyTransfer, String> {
    state
        .owner_transfer_employee_company(&employee_id, &request.to_position_id, &request.reason)
        .await
        .map_err(user_facing_error)
}

/// Lista as transferências entre empresas do funcionário. A consulta
/// é auditada.
#[tauri::command]
pub async fn list_employee_company_transfers(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<CompanyTransfer>, String> {
    state
        .owner_list_employee_transfers(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Lista os cargos de outras empresas que podem receber o
/// funcionário em uma transferência.
#[tauri::command]
pub async fn list_transfer_targets(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<TransferTarget>, String> {
    state
        .owner_list_transfer_targets(&employee_id)
        .await
        .map_err(user_facing_error)
}
