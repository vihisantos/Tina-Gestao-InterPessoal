//! Commands Tauri das avaliações profissionais dos funcionários
//! (issue #60).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão
//! desbloqueada, escopo (instalação + empresa + funcionário) e
//! validação de estado acontecem no backend. O frontend envia apenas
//! seletores e o conteúdo da avaliação — IDs recebidos nunca são
//! tratados como prova de autorização.
//!
//! **Proveniência não forjável:** nenhum pedido carrega tipo ou
//! identidade do avaliador. O caminho do proprietário grava sempre o
//! proprietário como avaliador e revisor. Rascunhos da Tina Central
//! ou de superior terão caminhos próprios futuros (NVIDIA NIM e
//! supervisão).
//!
//! Erros devolvidos à UI são mensagens em pt-BR sem detalhes internos:
//! falhas técnicas (banco, I/O, migração) viram uma mensagem genérica.

use serde::Deserialize;
use tauri::State;
use tina::core::performance::{
    criterion_from_persisted, evidence_from_persisted, review_draft_from_persisted,
    validate_supersession_reason, PerformanceReviewDetail,
};
use tina::infra::{OutcomeCounts, PerformanceReview, ReviewCriterion, ReviewEvidence};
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
            "Não foi possível concluir a operação de avaliação. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Lista o histórico completo de avaliações de um funcionário
/// (rascunhos, vigentes e substituídas).
#[tauri::command]
pub async fn list_performance_reviews(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<PerformanceReview>, String> {
    state
        .owner_list_performance_reviews(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Detalha uma avaliação com seus critérios e evidências.
#[tauri::command]
pub async fn performance_review_detail(
    state: State<'_, TinaApp>,
    employee_id: String,
    review_id: String,
) -> Result<PerformanceReviewDetail, String> {
    state
        .owner_performance_review_detail(&employee_id, &review_id)
        .await
        .map_err(user_facing_error)
}

/// Conta os resultados das avaliações vigentes do funcionário
/// (recusa legítima é contada separadamente de falha).
#[tauri::command]
pub async fn performance_outcome_counts(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<OutcomeCounts, String> {
    state
        .owner_performance_outcome_counts(&employee_id)
        .await
        .map_err(user_facing_error)
}

/// Pedido de criação de um rascunho de avaliação.
///
/// `outcome` chega como o valor persistido (`success`, `failure`,
/// `rework`, `legitimate_refusal`, `mixed`) e as datas como
/// `AAAA-MM-DD`; tudo é validado no backend. Não há campo de
/// avaliador: o proprietário é gravado como avaliador.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePerformanceReviewRequest {
    pub period_start: String,
    pub period_end: String,
    pub outcome: String,
    pub summary: String,
}

/// Cria um rascunho de avaliação. Ele só vira registro após
/// evidências, critérios e conclusão com revisão do proprietário.
#[tauri::command]
pub async fn create_performance_review(
    state: State<'_, TinaApp>,
    employee_id: String,
    request: CreatePerformanceReviewRequest,
) -> Result<PerformanceReview, String> {
    let draft = review_draft_from_persisted(
        &request.period_start,
        &request.period_end,
        &request.outcome,
        &request.summary,
    )?;
    state
        .owner_create_performance_review(&employee_id, draft)
        .await
        .map_err(user_facing_error)
}

/// Pedido de evidência referenciada para um rascunho de avaliação.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddPerformanceEvidenceRequest {
    pub evidence_kind: String,
    pub evidence_ref: String,
    pub description: String,
    pub occurred_at: Option<String>,
}

/// Adiciona uma evidência referenciada a um rascunho de avaliação.
#[tauri::command]
pub async fn add_performance_evidence(
    state: State<'_, TinaApp>,
    employee_id: String,
    review_id: String,
    request: AddPerformanceEvidenceRequest,
) -> Result<ReviewEvidence, String> {
    let evidence = evidence_from_persisted(
        &request.evidence_kind,
        &request.evidence_ref,
        &request.description,
        request.occurred_at.as_deref(),
    )?;
    state
        .owner_add_performance_evidence(&employee_id, &review_id, evidence)
        .await
        .map_err(user_facing_error)
}

/// Pedido de critério estruturado para um rascunho de avaliação.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddPerformanceCriterionRequest {
    pub criterion_key: String,
    pub verdict: String,
    pub justification: String,
}

/// Adiciona um critério estruturado a um rascunho de avaliação.
#[tauri::command]
pub async fn add_performance_criterion(
    state: State<'_, TinaApp>,
    employee_id: String,
    review_id: String,
    request: AddPerformanceCriterionRequest,
) -> Result<ReviewCriterion, String> {
    let criterion = criterion_from_persisted(
        &request.criterion_key,
        &request.verdict,
        &request.justification,
    )?;
    state
        .owner_add_performance_criterion(&employee_id, &review_id, criterion)
        .await
        .map_err(user_facing_error)
}

/// Conclui um rascunho de avaliação com a revisão do proprietário.
/// Rascunhos de supersessão concluem substituindo a versão anterior.
#[tauri::command]
pub async fn complete_performance_review(
    state: State<'_, TinaApp>,
    employee_id: String,
    review_id: String,
) -> Result<PerformanceReview, String> {
    state
        .owner_complete_performance_review(&employee_id, &review_id)
        .await
        .map_err(user_facing_error)
}

/// Pedido de correção de uma avaliação concluída por supersessão.
/// O motivo é obrigatório; a nova versão nasce como rascunho e só
/// substitui a atual ao ser concluída com lastro e revisão.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupersedePerformanceReviewRequest {
    pub reason: String,
    pub period_start: String,
    pub period_end: String,
    pub outcome: String,
    pub summary: String,
}

/// Cria o rascunho de supersessão que corrige uma avaliação
/// concluída.
#[tauri::command]
pub async fn supersede_performance_review(
    state: State<'_, TinaApp>,
    employee_id: String,
    review_id: String,
    request: SupersedePerformanceReviewRequest,
) -> Result<PerformanceReview, String> {
    let reason = validate_supersession_reason(&request.reason)?.to_string();
    let draft = review_draft_from_persisted(
        &request.period_start,
        &request.period_end,
        &request.outcome,
        &request.summary,
    )?;
    state
        .owner_supersede_performance_review(&employee_id, &review_id, &reason, draft)
        .await
        .map_err(user_facing_error)
}
