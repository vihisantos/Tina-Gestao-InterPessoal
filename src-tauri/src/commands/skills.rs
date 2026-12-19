//! Commands Tauri da biblioteca de habilidades (issue #39).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão
//! desbloqueada, escopo (instalação + empresa + funcionário),
//! ciclo de vida das versões e validação do manifesto acontecem no
//! backend. O frontend envia apenas seletores e o conteúdo do
//! procedimento — IDs recebidos nunca são tratados como prova de
//! autorização.
//!
//! Erros devolvidos à UI são mensagens em pt-BR sem detalhes
//! internos: falhas técnicas (banco, I/O, migração) viram uma
//! mensagem genérica.

use serde::Deserialize;
use tauri::State;
use tina::infra::skills::{
    EmployeeSkillAssignment, PositionSkillLink, SkillLibraryEntry, SkillValidationRun,
};
use tina::{TinaApp, TinaError};

/// Converte um erro do backend em mensagem segura para a UI
/// (mesmo padrão dos commands de memória).
fn user_facing_error(error: TinaError) -> String {
    match error {
        TinaError::Database(_)
        | TinaError::Migration(_)
        | TinaError::MigrationChecksumConflict(_)
        | TinaError::Io(_)
        | TinaError::Config(_)
        | TinaError::TomlParse(_)
        | TinaError::TomlWrite(_) => {
            "Não foi possível concluir a operação de habilidades. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Lista a biblioteca de habilidades da instalação (habilidades e
/// versões com estado e escopo).
#[tauri::command]
pub async fn list_skill_library(
    state: State<'_, TinaApp>,
) -> Result<Vec<SkillLibraryEntry>, String> {
    state
        .owner_list_skill_library()
        .await
        .map_err(user_facing_error)
}

/// Lista as habilidades vinculadas a um funcionário.
#[tauri::command]
pub async fn list_employee_skills(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<EmployeeSkillAssignment>, String> {
    state
        .owner_list_employee_skills(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Pedido de criação de habilidade na biblioteca.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSkillRequest {
    pub company_id: String,
    pub name: String,
    pub objective: String,
}

/// Cria uma habilidade na empresa indicada. Devolve o id criado.
#[tauri::command]
pub async fn create_skill(
    state: State<'_, TinaApp>,
    request: CreateSkillRequest,
) -> Result<String, String> {
    state
        .owner_create_skill(&request.company_id, &request.name, &request.objective)
        .await
        .map_err(user_facing_error)
}

/// Cria a próxima versão de uma habilidade, em rascunho. O
/// manifesto (JSON com passos e ferramentas requeridas) é validado
/// no backend. Devolve o número da versão criada.
#[tauri::command]
pub async fn create_skill_version(
    state: State<'_, TinaApp>,
    skill_id: String,
    manifest: String,
) -> Result<i64, String> {
    state
        .owner_create_skill_version(&skill_id, &manifest)
        .await
        .map_err(user_facing_error)
}

/// Roda a validação determinística de uma versão candidata e
/// registra a rodada (migration 038). Rodada aprovada avança um
/// rascunho para validada; rodada reprovada bloqueia a publicação.
/// Devolve a rodada com as checagens executadas.
#[tauri::command]
pub async fn validate_skill_version(
    state: State<'_, TinaApp>,
    skill_id: String,
    version: i64,
) -> Result<SkillValidationRun, String> {
    state
        .owner_validate_skill_version(&skill_id, version)
        .await
        .map_err(user_facing_error)
}

/// Avança o ciclo de vida de uma versão: publicar ou descontinuar.
/// Publicar exige rodada de validação aprovada para o conteúdo
/// atual (gate da 038); transições inválidas são recusadas no
/// backend.
#[tauri::command]
pub async fn transition_skill_version(
    state: State<'_, TinaApp>,
    skill_id: String,
    version: i64,
    target_status: String,
) -> Result<(), String> {
    state
        .owner_transition_skill_version(&skill_id, version, &target_status)
        .await
        .map_err(user_facing_error)
}

/// Vincula uma versão publicada de habilidade a um funcionário.
/// O vínculo orienta execuções; não concede permissões.
#[tauri::command]
pub async fn assign_employee_skill(
    state: State<'_, TinaApp>,
    employee_id: String,
    skill_id: String,
    version: i64,
    justification: String,
) -> Result<(), String> {
    state
        .owner_assign_employee_skill(&employee_id, &skill_id, version, &justification)
        .await
        .map_err(user_facing_error)
}

/// Remove o vínculo de uma habilidade do funcionário.
#[tauri::command]
pub async fn unassign_employee_skill(
    state: State<'_, TinaApp>,
    employee_id: String,
    skill_id: String,
) -> Result<(), String> {
    state
        .owner_unassign_employee_skill(&employee_id, &skill_id)
        .await
        .map_err(user_facing_error)
}

/// Lista o conjunto recomendado de habilidades de um cargo.
#[tauri::command]
pub async fn list_position_skills(
    state: State<'_, TinaApp>,
    position_id: String,
) -> Result<Vec<PositionSkillLink>, String> {
    state
        .owner_list_position_skills(&position_id)
        .await
        .map_err(user_facing_error)
}

/// Adiciona uma versão publicada ao conjunto recomendado de um
/// cargo. Vale para contratações futuras; funcionários atuais só
/// recebem a habilidade por atribuição explícita.
#[tauri::command]
pub async fn add_position_skill(
    state: State<'_, TinaApp>,
    position_id: String,
    skill_id: String,
    version: i64,
) -> Result<(), String> {
    state
        .owner_add_position_skill(&position_id, &skill_id, version)
        .await
        .map_err(user_facing_error)
}

/// Remove uma habilidade do conjunto recomendado de um cargo.
#[tauri::command]
pub async fn remove_position_skill(
    state: State<'_, TinaApp>,
    position_id: String,
    skill_id: String,
) -> Result<(), String> {
    state
        .owner_remove_position_skill(&position_id, &skill_id)
        .await
        .map_err(user_facing_error)
}
