//! Commands Tauri da supervisão de estados operacionais (issue #61).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão
//! desbloqueada, escopo (instalação + empresa + funcionário), matriz
//! de transições e vínculo com a delegação acontecem no backend. O
//! frontend envia apenas seletores, o estado destino e o motivo — IDs
//! recebidos nunca são tratados como prova de autorização, e nenhum
//! pedido carrega origem, ator ou responsável: a origem gravada é
//! sempre a do proprietário e o responsável é resolvido pela cadeia
//! de supervisão na transação.
//!
//! **Sessão antes da validação:** no command de escrita, a sessão do
//! proprietário é conferida (com negação auditada) antes de validar
//! os valores recebidos, no mesmo padrão M4 das avaliações. O método
//! `owner_*` reconfere a sessão ao executar.
//!
//! Os DTOs são enxutos: carregam só o que a tela de supervisão usa.
//! IDs internos de escopo (instalação, empresa, cargo e departamento
//! do snapshot) e a identidade do evento não cruzam o IPC.
//!
//! Erros devolvidos à UI são mensagens em pt-BR sem detalhes internos:
//! falhas técnicas (banco, I/O, migração) viram uma mensagem genérica.

use serde::{Deserialize, Serialize};
use tauri::State;
use tina::core::execution_review::{ExecutionReview, ReviewDecision, SupervisionCentralMetrics};
use tina::core::operational_state::{
    normalize_transition_delegation, operational_state_from_persisted, validate_transition_reason,
    OperationalSnapshot, OperationalTransition, ResponsibilityResolution,
};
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
            "Não foi possível concluir a operação de supervisão. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Estado operacional atual de um funcionário, para a lista de
/// presença da supervisão. O nome é resolvido pela tela a partir do
/// diretório de funcionários já existente.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationalSnapshotDto {
    /// Matrícula permanente do funcionário.
    pub employee_id: String,
    /// Estado atual (`available`, `working`, `awaiting_approval`,
    /// `suspended` ou `terminated`).
    pub state: String,
    /// `true` quando o cadastro está ativo.
    pub cadastral_active: bool,
    /// Instante da transição que produziu o estado atual.
    pub state_since: String,
    /// Delegação vinculada à transição atual, quando houver: a
    /// aprovação/recusa da fila reaproveita o vínculo.
    pub delegation_id: Option<String>,
}

impl From<OperationalSnapshot> for OperationalSnapshotDto {
    fn from(snapshot: OperationalSnapshot) -> Self {
        Self {
            employee_id: snapshot.employee_id,
            state: snapshot.state.as_str().to_string(),
            cadastral_active: snapshot.cadastral_active,
            state_since: snapshot.last_transition.occurred_at,
            delegation_id: snapshot.last_transition.delegation_id,
        }
    }
}

/// Transição registrada do histórico operacional.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationalTransitionDto {
    /// Estado anterior; `null` apenas no registro inicial.
    pub previous_state: Option<String>,
    /// Estado resultante da transição.
    pub new_state: String,
    /// Origem (`system`, `owner`, `supervisor`, `employee`,
    /// `executor` ou `recovery`).
    pub origin: String,
    /// Motivo registrado da transição.
    pub reason: String,
    /// Ator da transição, quando houver identidade confiável. A tela
    /// resolve o nome pelo diretório; a origem `owner` é apresentada
    /// como o proprietário.
    pub actor_id: Option<String>,
    /// Delegação vinculada à transição, quando houver.
    pub delegation_id: Option<String>,
    /// Responsável resolvido no instante da transição; `null`
    /// significa que a responsabilidade recaía sobre o proprietário.
    pub responsible_id: Option<String>,
    /// Instante da transição.
    pub occurred_at: String,
}

impl From<OperationalTransition> for OperationalTransitionDto {
    fn from(transition: OperationalTransition) -> Self {
        Self {
            previous_state: transition
                .previous_state
                .map(|state| state.as_str().to_string()),
            new_state: transition.new_state.as_str().to_string(),
            origin: transition.origin.as_str().to_string(),
            reason: transition.reason,
            actor_id: transition.actor_id,
            delegation_id: transition.delegation_id,
            responsible_id: transition.responsible_id,
            occurred_at: transition.occurred_at,
        }
    }
}

/// Elo da cadeia de responsabilidade de um funcionário.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponsibilityLinkDto {
    /// Matrícula do superior neste elo.
    pub employee_id: String,
    /// Nome cadastrado do superior.
    pub name: String,
    /// Profundidade na cadeia: 1 é o superior direto.
    pub depth: i64,
    /// `true` quando o cadastro do superior está ativo.
    pub cadastral_active: bool,
    /// Estado operacional atual do superior.
    pub state: String,
    /// `true` quando este elo pode responder agora.
    pub eligible: bool,
}

/// Resolução da cadeia de responsabilidade de um funcionário.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponsibilityDto {
    /// Funcionário cuja responsabilidade foi resolvida.
    pub employee_id: String,
    /// Responsável atual (primeiro elo elegível); `null` quando a
    /// responsabilidade recai sobre o proprietário.
    pub responsible_employee_id: Option<String>,
    /// Cadeia completa de superiores, do direto à raiz.
    pub chain: Vec<ResponsibilityLinkDto>,
}

impl From<ResponsibilityResolution> for ResponsibilityDto {
    fn from(resolution: ResponsibilityResolution) -> Self {
        Self {
            employee_id: resolution.employee_id,
            responsible_employee_id: resolution.responsible_employee_id,
            chain: resolution
                .chain
                .into_iter()
                .map(|link| ResponsibilityLinkDto {
                    employee_id: link.employee_id,
                    name: link.name,
                    depth: link.depth,
                    cadastral_active: link.cadastral_active,
                    state: link.state.as_str().to_string(),
                    eligible: link.eligible,
                })
                .collect(),
        }
    }
}

/// Lista os estados operacionais atuais dos funcionários de uma
/// empresa da instalação.
#[tauri::command]
pub async fn list_company_operational_states(
    state: State<'_, TinaApp>,
    company_id: String,
) -> Result<Vec<OperationalSnapshotDto>, String> {
    state
        .owner_company_operational_states(&company_id)
        .await
        .map(|snapshots| {
            snapshots
                .into_iter()
                .map(OperationalSnapshotDto::from)
                .collect()
        })
        .map_err(user_facing_error)
}

/// Estado operacional atual de um funcionário. Funcionários legados
/// sem evento registrado recebem o estado inicial derivado do
/// cadastro pelo backend (nunca um estado inventado pela tela).
#[tauri::command]
pub async fn employee_operational_state(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<OperationalSnapshotDto, String> {
    state
        .owner_employee_operational_state(&employee_id)
        .await
        .map(OperationalSnapshotDto::from)
        .map_err(user_facing_error)
}

/// Pedido de transição de estado operacional.
///
/// `newState` chega como o valor persistido (`available`, `working`,
/// `awaiting_approval`, `suspended`, `terminated`) e `reason` é
/// obrigatório com texto visível. `delegationId` é opcional e vincula
/// a transição à delegação em revisão. Não há campo de origem, ator
/// ou responsável: a origem é a do proprietário e o responsável é
/// resolvido pela cadeia de supervisão no backend.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionEmployeeStateRequest {
    pub new_state: String,
    pub reason: String,
    pub delegation_id: Option<String>,
}

/// Transiciona o estado operacional do funcionário com a ação do
/// proprietário (aprovar, recusar, suspender, reintegrar, desligar,
/// readmitir). A matriz de transições, o gate cadastral e o vínculo
/// com a delegação são validados no backend na mesma transação do
/// registro; transições rejeitadas não gravam evento. Devolve a
/// transição registrada.
#[tauri::command]
pub async fn transition_employee_state(
    state: State<'_, TinaApp>,
    employee_id: String,
    request: TransitionEmployeeStateRequest,
) -> Result<OperationalTransitionDto, String> {
    state
        .ensure_owner_operational_write(&employee_id, "operational_transition")
        .await
        .map_err(user_facing_error)?;
    let new_state = operational_state_from_persisted(&request.new_state)?;
    let reason = validate_transition_reason(&request.reason)?.to_string();
    let delegation_id = normalize_transition_delegation(request.delegation_id.as_deref())?
        .map(|value| value.to_string());
    state
        .owner_transition_employee_state(&employee_id, new_state, &reason, delegation_id.as_deref())
        .await
        .map(OperationalTransitionDto::from)
        .map_err(user_facing_error)
}

/// Histórico completo de transições operacionais do funcionário, em
/// ordem cronológica.
#[tauri::command]
pub async fn employee_operational_history(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<OperationalTransitionDto>, String> {
    state
        .owner_employee_operational_history(&employee_id)
        .await
        .map(|transitions| {
            transitions
                .into_iter()
                .map(OperationalTransitionDto::from)
                .collect()
        })
        .map_err(user_facing_error)
}

/// Cadeia de responsabilidade atual do funcionário: quem responde por
/// ele agora e por que cada elo foi ou não elegível. Sem elo apto, o
/// responsável é o proprietário (`responsibleEmployeeId` nulo).
#[tauri::command]
pub async fn employee_responsibility(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<ResponsibilityDto, String> {
    state
        .owner_employee_responsibility(&employee_id)
        .await
        .map(ResponsibilityDto::from)
        .map_err(user_facing_error)
}

/// Revisão de execução ativa, com o conteúdo retido para o
/// proprietário decidir (issue #158). O conteúdo é o resultado da
/// execução na própria instalação e só cruza o IPC atrás da sessão
/// desbloqueada, para a tela de supervisão.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionReviewDto {
    /// ID da revisão.
    pub review_id: String,
    /// Matrícula do funcionário executor.
    pub employee_id: String,
    /// Tarefa da execução retida.
    pub task_id: String,
    /// Delegação vinculada, quando houver.
    pub delegation_id: Option<String>,
    /// Ação executada.
    pub action: String,
    /// Tipo do recurso afetado.
    pub resource_type: String,
    /// Identificador do recurso afetado.
    pub resource_id: String,
    /// Modelo aprovado que executou o trabalho.
    pub model_id: String,
    /// Conteúdo retido entregável (JSON do resultado). `null`
    /// quando `integrity_blocked`: o conteúdo adulterado nunca
    /// cruza o IPC.
    pub content: serde_json::Value,
    /// `true` quando o conteúdo retido diverge do digest
    /// registrado: a revisão aparece isolada na fila, sem
    /// entrega, e a tentativa de decisão a encerra pelo sistema
    /// (issue #160, item m5).
    pub integrity_blocked: bool,
    /// Estado da revisão (`pending` ou `deciding` nas ativas).
    pub state: String,
    /// Instante da retenção.
    pub created_at: String,
}

impl From<ExecutionReview> for ExecutionReviewDto {
    fn from(review: ExecutionReview) -> Self {
        Self {
            review_id: review.id,
            employee_id: review.employee_id,
            task_id: review.task_id,
            delegation_id: review.delegation_id,
            action: review.action,
            resource_type: review.resource_type,
            resource_id: review.resource_id,
            model_id: review.model_id,
            content: review.retained_content,
            integrity_blocked: review.integrity_blocked,
            state: review.state.as_str().to_string(),
            created_at: review.created_at,
        }
    }
}

/// Revisão ativa do funcionário, quando houver resultado retido
/// aguardando decisão.
#[tauri::command]
pub async fn employee_execution_review(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Option<ExecutionReviewDto>, String> {
    state
        .owner_employee_execution_review(&employee_id)
        .await
        .map(|review| review.map(ExecutionReviewDto::from))
        .map_err(user_facing_error)
}

/// Revisões ativas da empresa, da mais antiga à mais nova.
#[tauri::command]
pub async fn list_company_execution_reviews(
    state: State<'_, TinaApp>,
    company_id: String,
) -> Result<Vec<ExecutionReviewDto>, String> {
    state
        .owner_company_execution_reviews(&company_id)
        .await
        .map(|reviews| reviews.into_iter().map(ExecutionReviewDto::from).collect())
        .map_err(user_facing_error)
}

/// Pedido de decisão de uma revisão de execução. O motivo é
/// obrigatório com texto visível nos dois desfechos.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecideExecutionReviewRequest {
    pub approve: bool,
    pub reason: String,
}

/// Resultado de uma decisão de revisão: o conteúdo entregue só
/// aparece na aprovação.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDecisionDto {
    /// ID da revisão decidida.
    pub review_id: String,
    /// Estado final (`approved` ou `rejected`).
    pub state: String,
    /// Evento assinado gravado na decisão, quando houver.
    pub audit_event_id: Option<String>,
    /// Conteúdo entregue (apenas na aprovação).
    pub delivered_content: Option<serde_json::Value>,
}

impl From<ReviewDecision> for ReviewDecisionDto {
    fn from(decision: ReviewDecision) -> Self {
        Self {
            review_id: decision.review.id,
            state: decision.review.state.as_str().to_string(),
            audit_event_id: decision.review.audit_event_id,
            delivered_content: decision.delivered_content,
        }
    }
}

/// Decide uma revisão pendente: aprovação entrega o conteúdo retido
/// e grava o evento assinado; recusa encerra sem entregar. A sessão
/// é conferida antes da validação do motivo (padrão M4).
#[tauri::command]
pub async fn decide_execution_review(
    state: State<'_, TinaApp>,
    review_id: String,
    request: DecideExecutionReviewRequest,
) -> Result<ReviewDecisionDto, String> {
    state
        .ensure_owner_review_write(&review_id, "execution_review_decide")
        .await
        .map_err(user_facing_error)?;
    let reason = validate_transition_reason(&request.reason)?.to_string();
    state
        .owner_decide_execution_review(&review_id, request.approve, &reason)
        .await
        .map(ReviewDecisionDto::from)
        .map_err(user_facing_error)
}

/// Conteúdo entregue de uma revisão aprovada: permite à tela de
/// execução de origem mostrar a resposta aprovada depois da
/// decisão tomada na supervisão (issue #160, item UX). Só entrega
/// com revisão aprovada, evento assinado vinculado conferido e
/// digest do conteúdo conferido — recusa, pendência e conteúdo
/// adulterado nunca devolvem o resultado retido.
#[tauri::command]
pub async fn delivered_review_content(
    state: State<'_, TinaApp>,
    review_id: String,
) -> Result<serde_json::Value, String> {
    state
        .owner_delivered_review_content(&review_id)
        .await
        .map_err(user_facing_error)
}

/// Estado vigente de uma revisão (`pending`, `deciding`,
/// `approved` ou `rejected`), sem conteúdo retido: permite à tela
/// de origem distinguir falha transitória da leitura de entrega
/// de um encerramento sem entrega confirmado (issue #160, item
/// UX).
#[tauri::command]
pub async fn execution_review_state(
    state: State<'_, TinaApp>,
    review_id: String,
) -> Result<String, String> {
    state
        .owner_execution_review_state(&review_id)
        .await
        .map(|review_state| review_state.as_str().to_string())
        .map_err(user_facing_error)
}

/// Linha da fila de aprovação do Comando Central.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisionQueueEntryDto {
    pub employee_id: String,
    pub employee_name: String,
    pub company_name: String,
    pub state_since: String,
    pub review_id: Option<String>,
    pub review_action: Option<String>,
}

/// Quadro de supervisão do Comando Central: presença por estado e
/// fila aguardando aprovação da instalação.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisionCentralMetricsDto {
    pub available: i64,
    pub working: i64,
    pub awaiting_approval: i64,
    pub suspended: i64,
    pub terminated: i64,
    pub total_employees: i64,
    pub pending_reviews: i64,
    pub queue: Vec<SupervisionQueueEntryDto>,
}

impl From<SupervisionCentralMetrics> for SupervisionCentralMetricsDto {
    fn from(metrics: SupervisionCentralMetrics) -> Self {
        Self {
            available: metrics.available,
            working: metrics.working,
            awaiting_approval: metrics.awaiting_approval,
            suspended: metrics.suspended,
            terminated: metrics.terminated,
            total_employees: metrics.total_employees,
            pending_reviews: metrics.pending_reviews,
            queue: metrics
                .queue
                .into_iter()
                .map(|entry| SupervisionQueueEntryDto {
                    employee_id: entry.employee_id,
                    employee_name: entry.employee_name,
                    company_name: entry.company_name,
                    state_since: entry.state_since,
                    review_id: entry.review_id,
                    review_action: entry.review_action,
                })
                .collect(),
        }
    }
}

/// Métricas de supervisão da instalação para o Comando Central.
#[tauri::command]
pub async fn supervision_central_metrics(
    state: State<'_, TinaApp>,
) -> Result<SupervisionCentralMetricsDto, String> {
    state
        .owner_supervision_central_metrics()
        .await
        .map(SupervisionCentralMetricsDto::from)
        .map_err(user_facing_error)
}
