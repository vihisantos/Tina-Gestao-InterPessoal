//! Commands Tauri da memória profissional dos funcionários (issue #59).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão
//! desbloqueada, escopo (instalação + empresa + funcionário) e
//! validação de estado acontecem no backend. O frontend envia apenas
//! seletores e o conteúdo do aprendizado — IDs recebidos nunca são
//! tratados como prova de autorização.
//!
//! Erros devolvidos à UI são mensagens em pt-BR sem detalhes internos:
//! falhas técnicas (banco, I/O, migração) viram uma mensagem genérica.

use serde::Deserialize;
use tauri::State;
use tina::core::memory::{
    normalize_optional, owner_candidate_from_persisted, validate_revocation_reason,
    EmployeeMemoryEntry,
};
use tina::infra::memory_extraction::MemoryExtractionSummary;
use tina::{TinaApp, TinaError};

/// Converte um erro do backend em mensagem segura para a UI.
///
/// Mensagens de domínio (validação, memória, acesso negado) já são
/// escritas para o proprietário e passam como estão. Falhas técnicas
/// carregam detalhes internos (SQL, caminhos, checksums) e são
/// substituídas por uma mensagem genérica.
fn user_facing_error(error: TinaError) -> String {
    match error {
        TinaError::Database(_)
        | TinaError::Migration(_)
        | TinaError::MigrationChecksumConflict(_)
        | TinaError::Io(_)
        | TinaError::Config(_)
        | TinaError::TomlParse(_)
        | TinaError::TomlWrite(_) => {
            "Não foi possível concluir a operação de memória. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Lista a memória vigente (aprovada) de um funcionário.
#[tauri::command]
pub async fn list_employee_memories(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<EmployeeMemoryEntry>, String> {
    state
        .owner_list_employee_memories(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Lista as candidatas aguardando revisão supervisionada.
#[tauri::command]
pub async fn list_pending_employee_memories(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<EmployeeMemoryEntry>, String> {
    state
        .owner_list_pending_employee_memories(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Lista o histórico completo e auditável da memória do funcionário.
#[tauri::command]
pub async fn employee_memory_history(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<EmployeeMemoryEntry>, String> {
    state
        .owner_employee_memory_history(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Pedido de registro de um aprendizado candidato.
///
/// `category` e `sourceKind` chegam como os valores persistidos
/// (`preference`, `owner`, …) e são validados no backend. Este é o
/// caminho do proprietário: qualquer `sourceKind` diferente de
/// `"owner"` é rejeitado — a proveniência só pode ser declarada por
/// quem realmente a produziu. `supersedesId` marca uma correção de
/// memória vigente.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposeMemoryRequest {
    pub category: String,
    pub content: String,
    pub source_kind: String,
    pub source_ref: String,
    pub source_context: Option<String>,
    pub supersedes_id: Option<String>,
}

/// Registra um aprendizado candidato. Ele nasce aguardando revisão e
/// só vira memória vigente após aprovação. Devolve o id da candidata.
#[tauri::command]
pub async fn propose_employee_memory(
    state: State<'_, TinaApp>,
    employee_id: String,
    request: ProposeMemoryRequest,
) -> Result<String, String> {
    let candidate = owner_candidate_from_persisted(
        &request.category,
        &request.content,
        &request.source_kind,
        &request.source_ref,
        request.source_context.as_deref(),
        request.supersedes_id.as_deref(),
    )?;
    state
        .owner_propose_employee_memory(&employee_id, candidate)
        .await
        .map_err(user_facing_error)
}

/// Aprova uma candidata na revisão supervisionada, tornando-a
/// memória vigente. Correções aprovadas substituem a versão anterior.
#[tauri::command]
pub async fn approve_employee_memory(
    state: State<'_, TinaApp>,
    employee_id: String,
    memory_id: String,
    review_note: Option<String>,
) -> Result<(), String> {
    state
        .owner_approve_employee_memory(
            &employee_id,
            &memory_id,
            normalize_optional(review_note.as_deref()),
        )
        .await
        .map_err(user_facing_error)
}

/// Rejeita uma candidata na revisão supervisionada. A entrada
/// permanece no histórico e nunca é utilizável.
#[tauri::command]
pub async fn reject_employee_memory(
    state: State<'_, TinaApp>,
    employee_id: String,
    memory_id: String,
    review_note: Option<String>,
) -> Result<(), String> {
    state
        .owner_reject_employee_memory(
            &employee_id,
            &memory_id,
            normalize_optional(review_note.as_deref()),
        )
        .await
        .map_err(user_facing_error)
}

/// Extrai aprendizados candidatos de uma conversa do proprietário
/// para a memória de um funcionário, usando o modelo NIM do chat.
///
/// As candidatas nascem com proveniência `chat` declarada pelo
/// caminho de extração e aguardam a revisão supervisionada
/// existente — extração nunca aprova memória. Devolve o resumo com
/// as contagens de criadas e ignoradas por duplicidade (os ids são
/// internos e não vão ao payload, F6 da #150). Resposta do modelo
/// fora do formato é erro e nenhuma candidata é gravada.
#[tauri::command]
pub async fn extract_employee_memory_from_chat(
    state: State<'_, TinaApp>,
    employee_id: String,
    session_id: String,
) -> Result<MemoryExtractionSummary, String> {
    state
        .owner_extract_employee_memory_from_chat(&employee_id, &session_id)
        .await
        .map_err(user_facing_error)
}

/// Revoga uma memória vigente. O motivo é obrigatório: sem texto
/// visível (vazio, só com espaços ou só com caracteres invisíveis)
/// é rejeitado antes de qualquer escrita.
#[tauri::command]
pub async fn revoke_employee_memory(
    state: State<'_, TinaApp>,
    employee_id: String,
    memory_id: String,
    reason: String,
) -> Result<(), String> {
    let reason = validate_revocation_reason(&reason)?;
    state
        .owner_revoke_employee_memory(&employee_id, &memory_id, reason)
        .await
        .map_err(user_facing_error)
}
