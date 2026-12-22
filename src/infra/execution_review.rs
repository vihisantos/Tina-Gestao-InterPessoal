//! Revisão do responsável na execução (issue #158): retenção durável
//! do resultado, decisão do responsável e entrega.
//!
//! O gateway ([`super::agent_execution`]) retém o conteúdo de uma
//! execução com `require_review` chamando [`retain_for_review`]:
//! transição `working` → `awaiting_approval` e a linha da revisão
//! (`employee_execution_reviews`, migration 037) pousam na mesma
//! transação, sem evento `executed` e sem entrega ao chamador.
//!
//! [`decide_review`] é o único caminho que entrega o conteúdo
//! retido, nesta ordem:
//!
//! 1. revalida escopo, estado cadastral e estado operacional
//!    (funcionário suspenso, desligado ou inativo durante a espera
//!    encerra a revisão pelo sistema, fail-closed, sem entrega);
//! 2. marca a revisão `deciding` e grava o evento assinado da
//!    decisão (`executed` na aprovação, `denied` na recusa — o
//!    trabalho executou bem; quem nega a entrega é a decisão do
//!    responsável, não uma falha de execução);
//! 3. conclui as transições da trilha (`awaiting_approval` →
//!    `working` → `available` na aprovação; `awaiting_approval` →
//!    `available` na recusa) e marca a revisão decidida, na mesma
//!    transação.
//!
//! Aprovação sem evento assinado gravado não entrega: se a
//! assinatura falhar, a revisão volta a `pending` e continua
//! decidível. Recusa sem assinatura conclui com o rastro
//! organizacional (o conteúdo não é entregue de qualquer forma).
//! A entrega ([`delivered_content`]) exige revisão aprovada com
//! evento assinado e confere o digest do conteúdo retido a cada
//! leitura.
//!
//! O vínculo entre o evento assinado e a revisão é conferido por
//! inteiro — tarefa, credencial do funcionário, desfecho e digest
//! de payload — na retomada da decisão, na conclusão e na entrega:
//! um `audit_event_id` presente não basta, e evento de outra tarefa
//! ou com digest divergente nunca entrega.
//!
//! Limites de concorrência e de trilha (issue #160): as decisões
//! de revisão são serializadas no processo (a Tina é um aplicativo
//! desktop de processo único), de modo que uma decisão dupla
//! concorrente tem exatamente um vencedor — o perdedor recebe
//! "revisão já decidida", sem erro de banco bloqueado, e a recusa
//! vencedora grava o seu `denied` assinado sem contenção (item
//! m2). Se o funcionário for bloqueado entre a gravação do evento
//! assinado e a conclusão, a revisão é encerrada pelo sistema sem
//! entrega e o evento `executed` já gravado permanece na cadeia
//! como registro do trabalho executado — evento e entrega podem
//! divergir nessa corrida extrema, mas a entrega continua
//! fail-closed e o encerramento grava o seu `denied` pelo caminho
//! que o encerrou — uma única vez, inclusive sob concorrência: a
//! gravação do `denied` de encerramento é serializada no processo
//! no ponto único de gravação, cobrindo também a fila genérica de
//! suspensão/desligamento (item n2). O item m3 é da mesma classe
//! do limite F9 do gateway:
//! fechar a divergência por completo exigiria outbox entre evento
//! e entrega). Um registro retido com digest divergente aparece
//! isolado e bloqueado na fila da empresa, sem derrubar as demais
//! revisões (item m5). O evento organizacional `experimental_run`
//! de uma execução com revisão só é gravado na decisão — sucesso
//! na aprovação, negado na recusa — nunca antes dela (item m4).
//! Se a delegação vinculada
//! não sustenta a conclusão da decisão (encerrada durante a espera,
//! regra da #61; fora do escopo da empresa da revisão ou não
//! localizada), ou se o funcionário foi transferido para outra
//! empresa durante a espera, a revisão é encerrada pelo sistema,
//! fail-closed e com o motivo registrado, liberando o funcionário
//! na empresa atual sem depender do elo de delegação — nenhuma
//! revisão fica presa sem saída, nenhum encerramento entrega
//! conteúdo e a recuperação pós-reinício nunca aborta por causa de
//! uma revisão. A transferência entre empresas encerra as revisões
//! que tira de escopo na própria transação, sem ser bloqueada.

use serde_json::Value;
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use crate::core::execution_review::{
    ExecutionReview, ReviewDecision, ReviewState, SupervisionCentralMetrics, SupervisionQueueEntry,
};
use crate::core::operational_state::{
    delegation_link_allowed, delegation_status_label_pt, validate_transition_reason,
    OperationalState, TransitionOrigin,
};
use crate::error::{Result, TinaError};
use crate::infra::agent_audit_chain::digest_payload;
use crate::infra::agent_credentials::active_credential_for_employee;
use crate::infra::agent_execution::{
    build_input_with_digest, digest_from_hex, digest_hex, minimized_digest,
    record_execution_organizational, record_outcome_with_digest, AuditEventRecorder,
    ExecutionRequest,
};
use crate::infra::operational_state::{DelegationScope, OperationalStateService};

/// Teto do JSON retido (o resultado entregável da execução
/// experimental é uma resposta de até 32 mil caracteres; o teto dá
/// folga sem transformar a revisão em depósito de payloads).
const MAX_RETAINED_JSON_BYTES: usize = 256 * 1024;

const REVIEW_COLUMNS: &str = "r.id, r.installation_id, r.company_id, r.employee_id, \
    r.task_id, r.delegation_id, r.requester_id, r.delegator_id, r.action, \
    r.resource_type, r.resource_id, r.model_id, r.model_version, \
    r.retained_content_json, r.retained_digest, r.payload_digest, r.state, \
    r.decision_reason, r.decided_by, r.audit_event_id, r.created_at, r.decided_at";

/// Linha de `employee_execution_reviews`.
#[derive(sqlx::FromRow, Debug)]
struct ReviewRecord {
    id: String,
    installation_id: String,
    company_id: String,
    employee_id: String,
    task_id: String,
    delegation_id: Option<String>,
    requester_id: String,
    delegator_id: Option<String>,
    action: String,
    resource_type: String,
    resource_id: String,
    model_id: String,
    model_version: String,
    retained_content_json: String,
    retained_digest: String,
    payload_digest: String,
    state: String,
    decision_reason: Option<String>,
    decided_by: Option<String>,
    audit_event_id: Option<String>,
    created_at: String,
    decided_at: Option<String>,
}

impl ReviewRecord {
    /// `true` quando o conteúdo retido persistido diverge do
    /// digest registrado ou está ilegível. A divergência só pode
    /// nascer fora do backend (o trigger da migration 037 torna o
    /// conteúdo imutável): adulteração do arquivo do banco ou
    /// corrupção de armazenamento.
    fn integrity_blocked(&self) -> bool {
        let computed = digest_hex(&digest_payload(self.retained_content_json.as_bytes()));
        computed != self.retained_digest
            || serde_json::from_str::<Value>(&self.retained_content_json).is_err()
    }

    /// Converte conferindo a integridade do conteúdo retido: digest
    /// divergente ou JSON ilegível reprova a leitura (fail-closed),
    /// nunca entrega conteúdo adulterado. É a conversão das
    /// leituras de um único registro (entrega, decisão, leitura do
    /// funcionário): o erro fica isolado naquele registro.
    fn into_review(self) -> Result<ExecutionReview> {
        let computed = digest_hex(&digest_payload(self.retained_content_json.as_bytes()));
        if computed != self.retained_digest {
            return Err(TinaError::Other(
                "conteúdo retido da revisão divergiu do digest registrado; entrega bloqueada"
                    .into(),
            ));
        }
        let retained_content: Value =
            serde_json::from_str(&self.retained_content_json).map_err(|_| {
                TinaError::Other("conteúdo retido da revisão ilegível; entrega bloqueada".into())
            })?;
        Ok(ExecutionReview {
            id: self.id,
            installation_id: self.installation_id,
            company_id: self.company_id,
            employee_id: self.employee_id,
            task_id: self.task_id,
            delegation_id: self.delegation_id,
            requester_id: self.requester_id,
            delegator_id: self.delegator_id,
            action: self.action,
            resource_type: self.resource_type,
            resource_id: self.resource_id,
            model_id: self.model_id,
            model_version: self.model_version,
            retained_content,
            integrity_blocked: false,
            retained_digest: self.retained_digest,
            payload_digest: self.payload_digest,
            state: ReviewState::from_db(&self.state).unwrap_or(ReviewState::Rejected),
            decision_reason: self.decision_reason,
            decided_by: self.decided_by,
            audit_event_id: self.audit_event_id,
            created_at: self.created_at,
            decided_at: self.decided_at,
        })
    }

    /// Converte para a fila da empresa isolando um registro com
    /// integridade divergente (issue #160, item m5): em vez de a
    /// divergência derrubar a listagem inteira, a revisão aparece
    /// com `integrity_blocked` e conteúdo `Null` — o conteúdo
    /// adulterado nunca é exposto, a entrega continua bloqueada
    /// nas leituras estritas e a tentativa de decisão encerra a
    /// revisão pelo sistema. As demais revisões da fila seguem
    /// legíveis e decidíveis.
    fn into_review_for_listing(self) -> ExecutionReview {
        if !self.integrity_blocked() {
            return self
                .into_review()
                .expect("integridade conferida na conversão da fila");
        }
        ExecutionReview {
            id: self.id,
            installation_id: self.installation_id,
            company_id: self.company_id,
            employee_id: self.employee_id,
            task_id: self.task_id,
            delegation_id: self.delegation_id,
            requester_id: self.requester_id,
            delegator_id: self.delegator_id,
            action: self.action,
            resource_type: self.resource_type,
            resource_id: self.resource_id,
            model_id: self.model_id,
            model_version: self.model_version,
            retained_content: Value::Null,
            integrity_blocked: true,
            retained_digest: self.retained_digest,
            payload_digest: self.payload_digest,
            state: ReviewState::from_db(&self.state).unwrap_or(ReviewState::Rejected),
            decision_reason: self.decision_reason,
            decided_by: self.decided_by,
            audit_event_id: self.audit_event_id,
            created_at: self.created_at,
            decided_at: self.decided_at,
        }
    }
}

/// Motivo registrado quando o conteúdo retido diverge do digest
/// registrado: a revisão é encerrada pelo sistema, sem entrega,
/// liberando o funcionário — um registro adulterado nunca fica
/// pendente para sempre nem entrega conteúdo.
const INTEGRITY_CLOSE_REASON: &str = "Encerrada pelo sistema: o conteúdo retido divergiu do digest registrado na retenção; resultado retido não entregue.";

/// Evento assinado vinculado a uma revisão, para conferência do
/// vínculo (tarefa, credencial do funcionário, desfecho e digest).
#[derive(sqlx::FromRow, Debug)]
struct BoundEventRecord {
    task_id: String,
    outcome: String,
    employee_id: String,
    payload_digest: Vec<u8>,
}

/// Digest em hex minúsculo a partir dos bytes persistidos.
fn digest_bytes_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Desfecho do evento assinado vinculado, quando o vínculo confere
/// por inteiro: o evento existe, é da tarefa da revisão, foi
/// assinado com credencial do funcionário da revisão, carrega o
/// digest de payload persistido na retenção e tem desfecho de
/// decisão (`executed`/`denied`). Qualquer divergência — incluindo
/// evento inexistente ou `audit_event_id` ausente — retorna `None`:
/// presença de um ID não é vínculo.
async fn bound_event_outcome<'e, E>(executor: E, review: &ExecutionReview) -> Result<Option<String>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let Some(audit_event_id) = &review.audit_event_id else {
        return Ok(None);
    };
    let bound: Option<BoundEventRecord> = sqlx::query_as(
        "SELECT ev.task_id, ev.outcome, cred.employee_id, ev.payload_digest \
         FROM agent_audit_events ev \
         JOIN agent_credentials cred ON cred.id = ev.credential_id \
         WHERE ev.id = ?",
    )
    .bind(audit_event_id)
    .fetch_optional(executor)
    .await?;
    Ok(match bound {
        Some(event)
            if event.task_id == review.task_id
                && event.employee_id == review.employee_id
                && digest_bytes_hex(&event.payload_digest) == review.payload_digest
                && matches!(event.outcome.as_str(), "executed" | "denied") =>
        {
            Some(event.outcome)
        }
        _ => None,
    })
}

/// `true` quando o evento vinculado confere por inteiro e tem o
/// desfecho esperado.
async fn bound_event_matches<'e, E>(
    executor: E,
    review: &ExecutionReview,
    expected_outcome: &str,
) -> Result<bool>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    Ok(bound_event_outcome(executor, review).await?.as_deref() == Some(expected_outcome))
}

/// Por que a delegação vinculada não sustenta concluir a decisão:
/// estado final que não sustenta o desfecho, saída do escopo da
/// empresa da revisão (transferência entre empresas durante a
/// espera) ou delegação não localizada. Cada causa tem o seu
/// motivo registrado — delegação viva fora de escopo nunca é
/// descrita como "estado não reconhecido".
enum DelegationBlock {
    /// Delegação em estado final que não sustenta a conclusão.
    Closed(&'static str),
    /// Delegação fora do escopo da empresa da revisão.
    OutOfScope,
    /// Delegação vinculada não localizada.
    Missing,
}

impl DelegationBlock {
    /// Motivo persistido na revisão encerrada pelo sistema.
    fn reason(&self) -> String {
        match self {
            DelegationBlock::Closed(label) => delegation_close_reason(label),
            DelegationBlock::OutOfScope => "Encerrada pelo sistema: a delegação vinculada saiu do escopo da empresa da revisão durante a espera; resultado retido não entregue.".to_string(),
            DelegationBlock::Missing => "Encerrada pelo sistema: a delegação vinculada não foi localizada no escopo da revisão; resultado retido não entregue.".to_string(),
        }
    }

    /// Motivo do evento de encerramento gravado em melhor esforço.
    fn event_reason(&self) -> &'static str {
        match self {
            DelegationBlock::Closed(_) => "revisão encerrada pelo sistema: a delegação vinculada não sustenta a conclusão da decisão; resultado retido não entregue",
            DelegationBlock::OutOfScope => "revisão encerrada pelo sistema: a delegação vinculada saiu do escopo da empresa da revisão; resultado retido não entregue",
            DelegationBlock::Missing => "revisão encerrada pelo sistema: a delegação vinculada não foi localizada no escopo da revisão; resultado retido não entregue",
        }
    }

    /// Mensagem de erro devolvida a quem tentou decidir.
    fn error_message(&self) -> &'static str {
        match self {
            DelegationBlock::Closed(_) => "a delegação vinculada foi encerrada durante a espera e não sustenta a conclusão da decisão; revisão encerrada sem entrega",
            DelegationBlock::OutOfScope => "a delegação vinculada saiu do escopo da empresa da revisão durante a espera; revisão encerrada sem entrega",
            DelegationBlock::Missing => "a delegação vinculada não foi localizada no escopo da revisão; revisão encerrada sem entrega",
        }
    }
}

/// Bloqueio da delegação quando ela não sustenta concluir o
/// desfecho (aprovação exige retomar `working` e depois liberar;
/// recusa exige liberar para `available` fechando o elo vigente),
/// ou `None` quando a conclusão é sustentável — incluindo revisão
/// sem delegação. Delegação fora de escopo ou não localizada
/// também bloqueia: sem delegação conferível não há conclusão
/// segura.
async fn delegation_blocks_outcome(
    conn: &mut SqliteConnection,
    review: &ExecutionReview,
    approve: bool,
) -> Result<Option<DelegationBlock>> {
    let Some(delegation_id) = &review.delegation_id else {
        return Ok(None);
    };
    let status = match OperationalStateService::delegation_scope_in_transaction(
        conn,
        delegation_id,
        &review.employee_id,
        &review.company_id,
    )
    .await?
    {
        DelegationScope::InScope(status) => status,
        DelegationScope::OutOfScope => return Ok(Some(DelegationBlock::OutOfScope)),
        DelegationScope::Missing => return Ok(Some(DelegationBlock::Missing)),
    };
    let current_link =
        OperationalStateService::current_delegation_link_in_transaction(conn, &review.employee_id)
            .await?;
    let closes_current_link = current_link.as_deref() == Some(delegation_id.as_str());
    let sustains = if approve {
        delegation_link_allowed(&status, OperationalState::Working, closes_current_link)
            && delegation_link_allowed(&status, OperationalState::Available, true)
    } else {
        delegation_link_allowed(&status, OperationalState::Available, closes_current_link)
    };
    Ok(if sustains {
        None
    } else {
        Some(DelegationBlock::Closed(delegation_status_label_pt(&status)))
    })
}

/// Resultado de um encerramento pelo sistema: a revisão foi
/// encerrada por esta chamada, ou já estava decidida (corrida com
/// outra operação) — nesse caso nenhum evento de encerramento é
/// gravado de novo e o chamador recebe a decisão vigente, sem
/// erro enganoso de "encerrada sem entrega" sobre uma revisão
/// aprovada.
enum CloseOutcome {
    /// Revisão encerrada por esta chamada, com o funcionário
    /// liberado na empresa atual.
    Closed(ExecutionReview),
    /// Revisão já decidida por outra operação; carrega o estado
    /// vigente relido.
    AlreadyDecided(ExecutionReview),
}

/// Encerra a revisão pelo sistema dentro da transação, fail-closed
/// e sem entrega, com o motivo registrado, e libera o funcionário
/// na empresa atual dele (que pode ser outra, após transferência
/// entre empresas durante a espera) sem depender do elo de
/// delegação. A revisão é encerrada antes da liberação (a guarda
/// de revisão `pending` bloquearia a saída); se a liberação
/// falhar, o encerramento permanece — a revisão nunca fica presa,
/// e a recuperação libera o funcionário sem abortar. O UPDATE
/// confere `rows_affected`: encerramento sobre revisão já decidida
/// é no-op detectado, não um segundo encerramento.
async fn close_by_system_in_transaction(
    conn: &mut SqliteConnection,
    review: &ExecutionReview,
    reason: &str,
) -> Result<CloseOutcome> {
    let updated = sqlx::query(
        "UPDATE employee_execution_reviews \
         SET state = 'rejected', decision_reason = ?, \
             decided_by = 'system', decided_at = datetime('now') \
         WHERE id = ? AND state IN ('pending', 'deciding')",
    )
    .bind(reason)
    .bind(&review.id)
    .execute(&mut *conn)
    .await?;
    if updated.rows_affected() == 0 {
        let current: ReviewRecord = sqlx::query_as(&format!(
            "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r WHERE r.id = ?"
        ))
        .bind(&review.id)
        .fetch_one(&mut *conn)
        .await?;
        // A releitura usa a conversão da fila: uma revisão já
        // decidida com conteúdo adulterado continua reportável como
        // decidida, sem o erro de integridade mascarar o desfecho
        // vigente (a entrega dela segue bloqueada nas leituras
        // estritas).
        return Ok(CloseOutcome::AlreadyDecided(
            current.into_review_for_listing(),
        ));
    }

    let _ = OperationalStateService::release_after_system_close_in_transaction(
        conn,
        &review.employee_id,
        TransitionOrigin::System,
        "Revisão encerrada pelo sistema: resultado retido não entregue",
    )
    .await;

    let mut closed = review.clone();
    closed.state = ReviewState::Rejected;
    closed.decision_reason = Some(reason.to_string());
    closed.decided_by = Some("system".into());
    Ok(CloseOutcome::Closed(closed))
}

/// Converte um encerramento já decidido em erro para o chamador da
/// decisão: aprovação vigente continua entregável pelo caminho de
/// entrega; encerramento anterior pelo sistema continua sem
/// entrega — sem gravar um segundo evento de encerramento.
fn already_decided_error(review: &ExecutionReview) -> TinaError {
    match review.state {
        ReviewState::Approved => {
            TinaError::Validation("revisão já decidida; a decisão registrada não é alterada".into())
        }
        ReviewState::Rejected if review.decided_by.as_deref() == Some("system") => {
            TinaError::PermissionDenied("revisão encerrada pelo sistema sem entrega".into())
        }
        _ => {
            TinaError::Validation("revisão já decidida; a decisão registrada não é alterada".into())
        }
    }
}

/// Motivo registrado quando o funcionário foi transferido para
/// outra empresa durante a espera: a revisão pertence à empresa
/// de origem e o resultado retido nunca é entregue na nova
/// empresa.
const TRANSFERRED_EMPLOYEE_CLOSE_REASON: &str = "Encerrada pelo sistema: funcionário transferido para outra empresa durante a espera; a revisão pertence à empresa de origem e o resultado retido não é entregue na nova empresa.";

/// Motivo registrado quando a delegação encerrada durante a espera
/// não sustenta a conclusão da decisão.
fn delegation_close_reason(label: &str) -> String {
    format!(
        "Encerrada pelo sistema: delegação {label} durante a espera não sustenta a conclusão da decisão; resultado retido não entregue."
    )
}

/// Motivo registrado quando o evento assinado vinculado não confere
/// com a revisão.
const INVALID_BINDING_REASON: &str = "Encerrada pelo sistema: o evento assinado vinculado não confere com esta revisão (tarefa, credencial, desfecho ou digest divergente); resultado retido não entregue.";

fn review_request(review: &ExecutionReview) -> ExecutionRequest {
    ExecutionRequest {
        task_id: review.task_id.clone(),
        delegation_id: review.delegation_id.clone(),
        requester_id: review.requester_id.clone(),
        delegator_id: review.delegator_id.clone(),
        action: review.action.clone(),
        resource_type: review.resource_type.clone(),
        resource_id: review.resource_id.clone(),
        model_id: review.model_id.clone(),
        model_version: review.model_version.clone(),
        payload_before: None,
        require_review: true,
    }
}

/// Retém o resultado de uma execução para revisão do responsável.
///
/// Transição `working` → `awaiting_approval` (origem `executor`) e
/// a linha da revisão pousam na mesma transação. Nenhum evento
/// `executed` é gravado aqui — ele nasce na decisão.
pub async fn retain_for_review(
    pool: &SqlitePool,
    installation_id: &str,
    company_id: &str,
    employee_id: &str,
    request: &ExecutionRequest,
    retained_content: &Value,
    payload_after: Option<&Value>,
) -> Result<String> {
    let retained_json = retained_content.to_string();
    if retained_json.len() > MAX_RETAINED_JSON_BYTES {
        return Err(TinaError::Validation(
            "conteúdo retido excede o limite da revisão".into(),
        ));
    }
    let retained_digest = digest_hex(&digest_payload(retained_json.as_bytes()));
    let payload_digest = digest_hex(&minimized_digest(
        request.payload_before.as_ref(),
        payload_after,
    ));
    let review_id = Uuid::new_v4().to_string();

    let mut conn = pool.acquire().await?;
    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
    let outcome = retain_in_transaction(
        &mut conn,
        &review_id,
        installation_id,
        company_id,
        employee_id,
        request,
        &retained_json,
        &retained_digest,
        &payload_digest,
    )
    .await;
    match outcome {
        Ok(()) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            Ok(review_id)
        }
        Err(error) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn retain_in_transaction(
    conn: &mut SqliteConnection,
    review_id: &str,
    installation_id: &str,
    company_id: &str,
    employee_id: &str,
    request: &ExecutionRequest,
    retained_json: &str,
    retained_digest: &str,
    payload_digest: &str,
) -> Result<()> {
    OperationalStateService::transition_in_transaction(
        conn,
        employee_id,
        company_id,
        OperationalState::AwaitingApproval,
        TransitionOrigin::Executor,
        &format!("Revisão do responsável solicitada: {}", request.action),
        Some(employee_id),
        request.delegation_id.as_deref(),
    )
    .await?;
    sqlx::query(
        "INSERT INTO employee_execution_reviews \
         (id, installation_id, company_id, employee_id, task_id, delegation_id, \
          requester_id, delegator_id, action, resource_type, resource_id, \
          model_id, model_version, retained_content_json, retained_digest, \
          payload_digest, state) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending')",
    )
    .bind(review_id)
    .bind(installation_id)
    .bind(company_id)
    .bind(employee_id)
    .bind(&request.task_id)
    .bind(request.delegation_id.as_deref())
    .bind(&request.requester_id)
    .bind(request.delegator_id.as_deref())
    .bind(&request.action)
    .bind(&request.resource_type)
    .bind(&request.resource_id)
    .bind(&request.model_id)
    .bind(&request.model_version)
    .bind(retained_json)
    .bind(retained_digest)
    .bind(payload_digest)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Revisão por ID dentro da instalação, com a empresa conferida
/// pela cadeia real do funcionário. Revisão de outra instalação ou
/// empresa é indistinguível de inexistente.
pub async fn get_review(
    pool: &SqlitePool,
    installation_id: &str,
    review_id: &str,
) -> Result<Option<ExecutionReview>> {
    let record: Option<ReviewRecord> = sqlx::query_as(&format!(
        "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r \
         JOIN employees e ON e.id = r.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE r.id = ? AND r.installation_id = ? AND c.id = r.company_id"
    ))
    .bind(review_id)
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    record.map(ReviewRecord::into_review).transpose()
}

/// Estado vigente de uma revisão, sem ler o conteúdo retido.
/// Existe para a tela de origem distinguir o desfecho quando a
/// leitura de entrega falha (issue #160, item UX): falha
/// transitória com revisão aprovada não é encerramento sem
/// entrega, e só um `rejected` confirmado autoriza afirmar o
/// encerramento. Não expõe conteúdo — nem de registro com digest
/// divergente, cujo estado continua legível para a tela orientar
/// a conferência na supervisão.
pub async fn review_state(
    pool: &SqlitePool,
    installation_id: &str,
    review_id: &str,
) -> Result<Option<ReviewState>> {
    let state: Option<String> = sqlx::query_scalar(
        "SELECT r.state FROM employee_execution_reviews r \
         JOIN employees e ON e.id = r.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE r.id = ? AND r.installation_id = ? AND c.id = r.company_id",
    )
    .bind(review_id)
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    Ok(state.and_then(|value| ReviewState::from_db(&value)))
}

/// Revisão ativa (`pending`/`deciding`) do funcionário no escopo.
pub async fn active_review_for_employee(
    pool: &SqlitePool,
    installation_id: &str,
    company_id: &str,
    employee_id: &str,
) -> Result<Option<ExecutionReview>> {
    let record: Option<ReviewRecord> = sqlx::query_as(&format!(
        "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r \
         WHERE r.employee_id = ? AND r.installation_id = ? AND r.company_id = ? \
           AND r.state IN ('pending', 'deciding') \
         ORDER BY r.created_at DESC, r.id DESC LIMIT 1"
    ))
    .bind(employee_id)
    .bind(installation_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    record.map(ReviewRecord::into_review).transpose()
}

/// Revisão ativa (`pending`/`deciding`) do funcionário na
/// instalação, sem filtrar pela empresa atual. Existe para a fila
/// genérica de estados encontrar uma revisão fora de escopo por
/// transferência entre empresas e resolvê-la pela decisão (que a
/// encerra pelo sistema, sem entrega), em vez de bloquear a saída
/// do funcionário sem caminho de resolução. Leituras de conteúdo
/// continuam escopadas por empresa ([`get_review`],
/// [`delivered_content`]).
pub async fn active_review_for_employee_any_company(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
) -> Result<Option<ExecutionReview>> {
    let record: Option<ReviewRecord> = sqlx::query_as(&format!(
        "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r \
         WHERE r.employee_id = ? AND r.installation_id = ? \
           AND r.state IN ('pending', 'deciding') \
         ORDER BY r.created_at DESC, r.id DESC LIMIT 1"
    ))
    .bind(employee_id)
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    record.map(ReviewRecord::into_review).transpose()
}

/// Encerra pelo sistema, na transação da transferência entre
/// empresas (issue #57), as revisões ativas que a transferência
/// tira de escopo: a revisão do próprio funcionário transferido e
/// as revisões cuja delegação tem o funcionário transferido como
/// delegante. O encerramento é fail-closed, com o motivo
/// registrado, sem entrega, e libera cada funcionário revisado na
/// empresa atual dele — a transferência não é bloqueada, e nenhuma
/// revisão fica pendente sem saída por causa dela. Revisões já
/// decididas não são tocadas. Deve ser chamado depois da
/// atualização do cargo, para a liberação pousar na empresa
/// destino. O evento assinado `denied` não é gravado aqui (a
/// transferência não tem registrador); a trilha organizacional do
/// encerramento é gerada pelo trigger da migration 037, como na
/// recuperação.
pub(crate) async fn close_active_reviews_on_transfer(
    conn: &mut SqliteConnection,
    transferred_employee_id: &str,
) -> Result<()> {
    let records: Vec<ReviewRecord> = sqlx::query_as(&format!(
        "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r \
         LEFT JOIN delegations dg ON dg.id = r.delegation_id \
         WHERE r.state IN ('pending', 'deciding') \
           AND (r.employee_id = ? OR dg.delegante_id = ?) \
         ORDER BY r.created_at, r.id"
    ))
    .bind(transferred_employee_id)
    .bind(transferred_employee_id)
    .fetch_all(&mut *conn)
    .await?;
    for record in records {
        // Conversão da fila: uma revisão com conteúdo adulterado
        // também é encerrada pela transferência, sem entrega — a
        // divergência não bloqueia a transferência nem deixa a
        // revisão pendente sem saída.
        let review = record.into_review_for_listing();
        let reason = if review.employee_id == transferred_employee_id {
            TRANSFERRED_EMPLOYEE_CLOSE_REASON
        } else {
            "Encerrada pelo sistema: o delegante foi transferido para outra empresa durante a espera e a delegação saiu do escopo da revisão; resultado retido não entregue."
        };
        close_by_system_in_transaction(conn, &review, reason).await?;
    }
    Ok(())
}

/// Revisões ativas da empresa, da mais antiga à mais nova (a ordem
/// da fila de decisão). Um registro com digest divergente aparece
/// isolado com `integrity_blocked`, sem derrubar a fila inteira
/// (issue #160, item m5); as leituras de entrega e de decisão
/// continuam fail-closed para ele.
pub async fn list_active_reviews_by_company(
    pool: &SqlitePool,
    installation_id: &str,
    company_id: &str,
) -> Result<Vec<ExecutionReview>> {
    let records: Vec<ReviewRecord> = sqlx::query_as(&format!(
        "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r \
         JOIN employees e ON e.id = r.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         WHERE r.installation_id = ? AND r.company_id = ? AND d.company_id = ? \
           AND r.state IN ('pending', 'deciding') \
         ORDER BY r.created_at, r.id"
    ))
    .bind(installation_id)
    .bind(company_id)
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(records
        .into_iter()
        .map(ReviewRecord::into_review_for_listing)
        .collect())
}

/// Conteúdo entregue de uma revisão aprovada.
///
/// Só entrega com revisão `approved`, vínculo do evento assinado
/// conferido por inteiro (tarefa, credencial do funcionário,
/// desfecho `executed` e digest de payload) e digest do conteúdo
/// conferido. Recusa, pendência, aprovação sem evento e evento de
/// outra tarefa ou com digest divergente nunca devolvem o conteúdo
/// retido.
pub async fn delivered_content(
    pool: &SqlitePool,
    installation_id: &str,
    review_id: &str,
) -> Result<Value> {
    let review = get_review(pool, installation_id, review_id)
        .await?
        .ok_or_else(|| TinaError::Unauthorized("revisão não encontrada nesta instalação".into()))?;
    if review.state != ReviewState::Approved {
        return Err(TinaError::PermissionDenied(
            "conteúdo retido só é entregue após a aprovação da revisão".into(),
        ));
    }
    if !bound_event_matches(pool, &review, "executed").await? {
        return Err(TinaError::PermissionDenied(
            "entrega bloqueada: o evento assinado vinculado não confere com esta revisão".into(),
        ));
    }
    Ok(review.retained_content)
}

/// Marcador estruturado dos motivos do evento `denied` de
/// encerramento pelo sistema: todo motivo gravado por
/// [`record_system_close_event`] começa com este prefixo, e a
/// deduplicação casa o prefixo exato (nunca uma substring solta no
/// meio do texto) junto de tarefa e digest exatos (issue #160,
/// itens n2 e F4 da auditoria da PR #175).
const SYSTEM_CLOSE_EVENT_REASON_PREFIX: &str = "revisão encerrada pelo sistema:";

/// Serializa a gravação do `denied` de encerramento pelo sistema
/// no processo (issue #160, item n2). A reconferência de estado, a
/// deduplicação e a gravação formam um check-then-act: sem
/// serialização, duas chamadas concorrentes para o mesmo
/// encerramento passam as duas verificações antes de qualquer
/// gravação e duplicam o evento. Todos os chamadores passam por
/// [`record_system_close_event`] — os caminhos da decisão (já sob
/// a trava do item m2) e a fila genérica de suspensão/
/// desligamento em `lib.rs`, que não está sob aquela trava —,
/// então a trava aqui, no ponto único de gravação, cobre todos.
/// Como no m2, a Tina é desktop de processo único e os
/// encerramentos são raros: uma única trava assíncrona basta, e as
/// guardas transacionais do banco continuam valendo.
fn system_close_event_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Registra, em melhor esforço, o evento `denied` de um
/// encerramento pelo sistema (suspensão, desligamento ou aprovação
/// tardia bloqueada). Assinado quando há credencial ativa; caso
/// contrário, o rastro fica na trilha organizacional. Nunca altera
/// o encerramento já decidido.
///
/// O estado vigente da revisão é reconferido antes de gravar
/// (issue #160, item n2): o `review` recebido pode ser um snapshot
/// lido antes de uma operação concorrente decidir a revisão. O
/// evento só é gravado se a revisão estiver de fato encerrada pelo
/// sistema (`rejected` com autor `system`) — revisão aprovada ou
/// recusada pelo responsável nunca ganha um `denied` de
/// encerramento — e uma única vez: se um `denied` de encerramento
/// pelo sistema já existir para esta tarefa e digest (assinado ou
/// organizacional), nada é gravado de novo. Reconferência,
/// deduplicação e gravação rodam sob a trava de
/// [`system_close_event_lock`], então a unicidade vale também sob
/// concorrência (decisão que encerra pelo sistema × suspensão
/// pela fila genérica), não só no caso sequencial.
pub async fn record_system_close_event(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    review: &ExecutionReview,
    reason: &str,
    recorder: &dyn AuditEventRecorder,
) {
    let _close_guard = system_close_event_lock().lock().await;
    record_system_close_event_serialized(pool, installation_id, owner_id, review, reason, recorder)
        .await
}

/// Corpo da gravação do `denied` de encerramento, executado sob a
/// trava de [`system_close_event_lock`].
async fn record_system_close_event_serialized(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    review: &ExecutionReview,
    reason: &str,
    recorder: &dyn AuditEventRecorder,
) {
    let current: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT state, decided_by FROM employee_execution_reviews \
         WHERE id = ? AND installation_id = ?",
    )
    .bind(&review.id)
    .bind(installation_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    if !matches!(
        current,
        Some((state, Some(decided_by))) if state == "rejected" && decided_by == "system"
    ) {
        return;
    }
    let request = review_request(review);
    let Some(digest) = digest_from_hex(&review.payload_digest) else {
        return;
    };
    if system_close_denied_already_recorded(pool, review, &digest).await {
        return;
    }
    // O motivo gravado sempre carrega o marcador de encerramento
    // pelo sistema: é ele que a deduplicação reconhece, junto de
    // tarefa e digest exatos. Todos os chamadores atuais já usam
    // motivos com o prefixo; a normalização mantém a invariante
    // para qualquer chamador futuro.
    let reason = if reason.starts_with(SYSTEM_CLOSE_EVENT_REASON_PREFIX) {
        reason.to_string()
    } else {
        format!("{SYSTEM_CLOSE_EVENT_REASON_PREFIX} {reason}")
    };
    let reason = reason.as_str();
    let reviewer_id = OperationalStateService::new(pool)
        .resolve_responsibility(&review.employee_id, &review.company_id)
        .await
        .ok()
        .and_then(|resolution| resolution.responsible_employee_id)
        .unwrap_or_else(|| owner_id.to_string());
    let credential_id = active_credential_for_employee(pool, &review.employee_id)
        .await
        .ok()
        .flatten()
        .map(|credential| credential.id);
    match credential_id {
        Some(credential_id) => {
            // A gravação assinada disputa a cabeça da cadeia com
            // qualquer outro evento do mesmo funcionário gravado
            // ao mesmo tempo (ex.: o `executed` da decisão que a
            // suspensão interrompeu): quem perde a corrida recebe
            // erro de elo anterior e nada é gravado. Sem nova
            // tentativa, o encerramento ficaria só no fallback
            // organizacional — ou sem rastro reconhecível pela
            // deduplicação. A tentativa é repetida de forma
            // limitada, reconferindo a deduplicação entre elas (a
            // gravação pode ter pousado mesmo com erro posterior,
            // ex.: falha ao atualizar a âncora); esgotadas as
            // tentativas, o rastro fica na trilha organizacional
            // com o marcador no início do motivo.
            let mut recorded = false;
            for _ in 0..3 {
                let input =
                    build_input_with_digest(&request, &reviewer_id, "denied", Some(reason), digest);
                match recorder
                    .record(pool, installation_id, &credential_id, input)
                    .await
                {
                    Ok(_) => {
                        recorded = true;
                        break;
                    }
                    Err(_) => {
                        if system_close_denied_already_recorded(pool, review, &digest).await {
                            recorded = true;
                            break;
                        }
                    }
                }
            }
            if !recorded {
                record_execution_organizational(
                    pool,
                    installation_id,
                    &review.employee_id,
                    &request,
                    "denied",
                    &format!(
                        "{SYSTEM_CLOSE_EVENT_REASON_PREFIX} registro assinado do encerramento falhou; {reason}"
                    ),
                )
                .await;
            }
        }
        None => {
            record_execution_organizational(
                pool,
                installation_id,
                &review.employee_id,
                &request,
                "denied",
                reason,
            )
            .await;
        }
    }
}

/// `true` quando um `denied` de encerramento pelo sistema já foi
/// gravado para esta revisão: assinado na cadeia de auditoria ou
/// organizacional no fallback sem assinatura. O casamento é exato
/// — funcionário, tarefa e digest de payload idênticos e motivo
/// começando com o marcador [`SYSTEM_CLOSE_EVENT_REASON_PREFIX`]
/// — e procura qualquer evento correspondente, não só o mais
/// recente: um `denied` posterior com outro motivo (ex.: recusa
/// do responsável registrada depois) não esconde o encerramento
/// já gravado. Um `denied` de recusa do responsável não conta —
/// ele registra outra decisão; a duplicidade evitada aqui é a de
/// dois encerramentos pelo sistema gravando o mesmo evento (issue
/// #160, item n2). Na trilha organizacional o digest não é
/// persistido nos metadados; a identidade exata ali é a tarefa
/// (UUID por execução) com o marcador presente no motivo — no
/// início, como esta gravação escreve, ou embutido após a nota de
/// falha do fallback organizacional genérico, que preserva o
/// motivo original depois do prefixo dele.
async fn system_close_denied_already_recorded(
    pool: &SqlitePool,
    review: &ExecutionReview,
    payload_digest: &[u8; 32],
) -> bool {
    let signed: Option<bool> = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_audit_events ev \
         JOIN agent_credentials cred ON cred.id = ev.credential_id \
         WHERE cred.employee_id = ? AND ev.task_id = ? AND ev.outcome = 'denied' \
           AND ev.payload_digest = ? \
           AND substr(ev.reason, 1, length(?)) = ?)",
    )
    .bind(&review.employee_id)
    .bind(&review.task_id)
    .bind(payload_digest.as_slice())
    .bind(SYSTEM_CLOSE_EVENT_REASON_PREFIX)
    .bind(SYSTEM_CLOSE_EVENT_REASON_PREFIX)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    if signed == Some(true) {
        return true;
    }
    let organizational: Option<bool> = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'agent_execution' \
           AND entity_id = ? AND action = ? AND outcome = 'denied' \
           AND json_extract(metadata_json, '$.task_id') = ? \
           AND json_extract(metadata_json, '$.signed_outcome') = 'denied' \
           AND instr(json_extract(metadata_json, '$.reason'), ?) > 0)",
    )
    .bind(&review.installation_id)
    .bind(&review.employee_id)
    .bind(&review.action)
    .bind(&review.task_id)
    .bind(SYSTEM_CLOSE_EVENT_REASON_PREFIX)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    organizational == Some(true)
}

/// Evento assinado já gravado para a tarefa neste resultado, quando
/// houver — a decisão retomada após uma interrupção adota o evento
/// existente em vez de gravar um segundo. A adoção exige o vínculo
/// completo: mesma tarefa, credencial do funcionário, mesmo
/// desfecho e o digest de payload persistido na retenção; evento
/// com digest divergente não é adotado (um evento novo é gravado).
async fn existing_decision_event(
    pool: &SqlitePool,
    employee_id: &str,
    task_id: &str,
    outcome: &str,
    payload_digest: &[u8; 32],
) -> Result<Option<String>> {
    let event_id: Option<String> = sqlx::query_scalar(
        "SELECT ev.id FROM agent_audit_events ev \
         JOIN agent_credentials cred ON cred.id = ev.credential_id \
         WHERE cred.employee_id = ? AND ev.task_id = ? AND ev.outcome = ? \
           AND ev.payload_digest = ? \
         ORDER BY ev.rowid DESC LIMIT 1",
    )
    .bind(employee_id)
    .bind(task_id)
    .bind(outcome)
    .bind(payload_digest.as_slice())
    .fetch_optional(pool)
    .await?;
    Ok(event_id)
}

/// Grava o vínculo com o evento assinado da decisão e confere o
/// resultado: se outra operação concorrente já vinculou um evento,
/// o vínculo vigente é relido e só é aceito se conferir por inteiro
/// com o desfecho esperado.
async fn link_decision_event(
    pool: &SqlitePool,
    review: &ExecutionReview,
    event_id: &str,
    outcome: &str,
) -> Result<String> {
    let updated = sqlx::query(
        "UPDATE employee_execution_reviews SET audit_event_id = ? \
         WHERE id = ? AND state = 'deciding' AND audit_event_id IS NULL",
    )
    .bind(event_id)
    .bind(&review.id)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 1 {
        return Ok(event_id.to_string());
    }
    let mut current = review.clone();
    current.audit_event_id =
        sqlx::query_scalar("SELECT audit_event_id FROM employee_execution_reviews WHERE id = ?")
            .bind(&review.id)
            .fetch_optional(pool)
            .await?
            .flatten();
    if bound_event_matches(pool, &current, outcome).await? {
        return Ok(current.audit_event_id.expect("vínculo conferido"));
    }
    // O vínculo não pousou porque outra operação encerrou a
    // revisão durante a gravação do evento (ex.: suspensão do
    // funcionário): o erro nomeia o encerramento vigente em vez
    // de um genérico de concorrência — a entrega continua
    // bloqueada e o evento já gravado permanece na cadeia como
    // registro do trabalho (limite m3, documentado no módulo).
    let current_state: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT state, decided_by FROM employee_execution_reviews WHERE id = ?")
            .bind(&review.id)
            .fetch_optional(pool)
            .await?;
    if matches!(
        current_state,
        Some((state, Some(decided_by))) if state == "rejected" && decided_by == "system"
    ) {
        return Err(TinaError::PermissionDenied(
            "revisão encerrada pelo sistema sem entrega".into(),
        ));
    }
    Err(TinaError::Validation(
        "a decisão foi alterada por outra operação concorrente; verifique o estado da revisão"
            .into(),
    ))
}

/// Encerra a revisão pelo sistema fora da fase de abertura/conclusão
/// (vínculo do evento divergente detectado na retomada da decisão):
/// transação própria, evento de encerramento em melhor esforço e
/// erro fail-closed para o chamador — nunca entrega.
async fn close_review_by_system(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    review: &ExecutionReview,
    reason: &str,
    recorder: &dyn AuditEventRecorder,
) -> Result<()> {
    let mut conn = pool.acquire().await?;
    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
    let outcome = close_by_system_in_transaction(&mut conn, review, reason).await;
    match outcome {
        Ok(CloseOutcome::Closed(closed)) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            record_system_close_event(
                pool,
                installation_id,
                owner_id,
                &closed,
                "revisão encerrada pelo sistema: resultado retido não entregue",
                recorder,
            )
            .await;
            Ok(())
        }
        Ok(CloseOutcome::AlreadyDecided(current)) => {
            // Outra operação já decidiu: nenhum evento de
            // encerramento é gravado de novo.
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            Err(already_decided_error(&current))
        }
        Err(error) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            Err(error)
        }
    }
}

async fn revert_deciding(pool: &SqlitePool, review_id: &str) {
    let _ = sqlx::query(
        "UPDATE employee_execution_reviews SET state = 'pending' \
         WHERE id = ? AND state = 'deciding' AND audit_event_id IS NULL",
    )
    .bind(review_id)
    .execute(pool)
    .await;
}

/// Serializa as decisões de revisão no processo (issue #160, item
/// m2). A Tina é um aplicativo desktop de processo único e as
/// decisões são atos humanos raros: uma única trava assíncrona
/// garante que uma decisão dupla concorrente (duplo clique, duas
/// chamadas IPC simultâneas) tenha exatamente um vencedor. Sem a
/// trava, as duas decisões disputavam as fases de gravação do
/// evento assinado e de conclusão — o perdedor podia receber erro
/// de banco bloqueado e a recusa vencedora podia cair no fallback
/// organizacional sem o seu `denied` assinado. Com a trava, o
/// perdedor espera a decisão vencedora pousar e recebe "revisão
/// já decidida", sem gravar evento contraditório. A trava não
/// substitui as guardas transacionais do banco (que continuam
/// valendo para os demais caminhos: fila genérica, transferência
/// e recuperação).
fn decision_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Decide uma revisão pendente (aprovar ou recusar).
///
/// O motivo é obrigatório nos dois casos (mesma validação de texto
/// visível das transições). Aprovação entrega o conteúdo retido no
/// retorno; recusa nunca devolve conteúdo.
pub async fn decide_review(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    review_id: &str,
    approve: bool,
    reason: &str,
    recorder: &dyn AuditEventRecorder,
) -> Result<ReviewDecision> {
    let _decision_guard = decision_lock().lock().await;
    decide_review_serialized(
        pool,
        installation_id,
        owner_id,
        review_id,
        approve,
        reason,
        recorder,
    )
    .await
}

/// Corpo da decisão, executado sob a trava de [`decision_lock`].
#[allow(clippy::too_many_arguments)]
async fn decide_review_serialized(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    review_id: &str,
    approve: bool,
    reason: &str,
    recorder: &dyn AuditEventRecorder,
) -> Result<ReviewDecision> {
    let reason = validate_transition_reason(reason)
        .map_err(TinaError::Validation)?
        .to_string();

    // Fase 1 (transação): escopo, revalidação fail-closed e abertura
    // da decisão (`deciding`). Funcionário bloqueado, delegação que
    // não sustenta a conclusão ou vínculo de evento divergente
    // encerram a revisão pelo sistema já na abertura, sem entrega.
    let review = open_decision(
        pool,
        installation_id,
        owner_id,
        review_id,
        approve,
        recorder,
    )
    .await?;

    // Fase 2: evento assinado da decisão (antes das transições de
    // conclusão; a revisão `deciding` já libera a guarda do banco).
    let outcome = if approve { "executed" } else { "denied" };
    // O evento assinado é o registro da decisão: se uma tentativa
    // anterior já gravou o evento de um desfecho, a decisão retomada
    // conclui esse desfecho — trocar de desfecho depois do evento
    // gravaria dois eventos contraditórios para a mesma tarefa. O
    // vínculo é conferido por inteiro (tarefa, credencial, desfecho
    // e digest): evento vinculado que não confere encerra a revisão
    // pelo sistema, sem entrega.
    if review.audit_event_id.is_some() {
        match bound_event_outcome(pool, &review).await? {
            Some(recorded) if recorded == outcome => {}
            Some(_) => {
                return Err(TinaError::Validation(
                    "a decisão já foi registrada em evento assinado com outro desfecho; conclua a decisão registrada".into(),
                ));
            }
            None => {
                close_review_by_system(
                    pool,
                    installation_id,
                    owner_id,
                    &review,
                    INVALID_BINDING_REASON,
                    recorder,
                )
                .await?;
                return Err(TinaError::PermissionDenied(
                    "o evento assinado vinculado não confere com esta revisão; revisão encerrada sem entrega".into(),
                ));
            }
        }
    }
    let mut audit_event_id = review.audit_event_id.clone();
    if audit_event_id.is_none() {
        let digest = digest_from_hex(&review.payload_digest).ok_or_else(|| {
            TinaError::Other("digest da revisão ilegível; decisão bloqueada".into())
        })?;
        if let Some(existing) =
            existing_decision_event(pool, &review.employee_id, &review.task_id, outcome, &digest)
                .await?
        {
            audit_event_id = Some(link_decision_event(pool, &review, &existing, outcome).await?);
        }
    }
    if audit_event_id.is_none() {
        let credential_id = active_credential_for_employee(pool, &review.employee_id)
            .await?
            .map(|credential| credential.id);
        match credential_id {
            Some(credential_id) => {
                let digest = digest_from_hex(&review.payload_digest).ok_or_else(|| {
                    TinaError::Other("digest da revisão ilegível; decisão bloqueada".into())
                })?;
                let reviewer_id = OperationalStateService::new(pool)
                    .resolve_responsibility(&review.employee_id, &review.company_id)
                    .await?
                    .responsible_employee_id
                    .unwrap_or_else(|| owner_id.to_string());
                let request = review_request(&review);
                let event_reason = if approve { None } else { Some(reason.as_str()) };
                match record_outcome_with_digest(
                    pool,
                    installation_id,
                    &review.employee_id,
                    &credential_id,
                    &request,
                    &reviewer_id,
                    outcome,
                    event_reason,
                    digest,
                    recorder,
                )
                .await
                {
                    Ok(event) => {
                        audit_event_id =
                            Some(link_decision_event(pool, &review, &event.id, outcome).await?);
                    }
                    Err(error) => {
                        if approve {
                            // Sem evento assinado não há entrega: a
                            // revisão volta a pendente e continua
                            // decidível.
                            revert_deciding(pool, review_id).await;
                            return Err(TinaError::Auth(format!(
                                "evento de auditoria da aprovação não foi gravado; revisão permanece pendente: {error}"
                            )));
                        }
                        // Recusa sem assinatura conclui com o rastro
                        // organizacional já gravado pelo fallback: o
                        // conteúdo não é entregue de qualquer forma.
                    }
                }
            }
            None => {
                if approve {
                    revert_deciding(pool, review_id).await;
                    return Err(TinaError::PermissionDenied(
                        "funcionário sem credencial de assinatura ativa; aprovação bloqueada e revisão permanece pendente".into(),
                    ));
                }
                let request = review_request(&review);
                record_execution_organizational(
                    pool,
                    installation_id,
                    &review.employee_id,
                    &request,
                    "denied",
                    &reason,
                )
                .await;
            }
        }
    }

    // Fase 3 (transação): transições da trilha e estado final da
    // revisão, com revalidação — funcionário bloqueado entre a
    // abertura e a conclusão encerra a revisão sem entrega.
    finalize_decision(
        pool,
        installation_id,
        owner_id,
        review_id,
        approve,
        &reason,
        recorder,
    )
    .await
}

/// Fase 1 da decisão: valida escopo e estado, encerra pelo sistema
/// quando o funcionário já não pode receber a entrega, quando a
/// delegação vinculada não sustenta a conclusão ou quando o evento
/// já vinculado não confere — sempre sem entrega — e marca a
/// revisão `deciding`.
async fn open_decision(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    review_id: &str,
    approve: bool,
    recorder: &dyn AuditEventRecorder,
) -> Result<ExecutionReview> {
    let mut conn = pool.acquire().await?;
    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
    let outcome =
        open_decision_in_transaction(&mut conn, installation_id, review_id, approve).await;
    match outcome {
        Ok(OpenOutcome::Opened(review)) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            Ok(review)
        }
        Ok(OpenOutcome::ClosedBySystem {
            review,
            event_reason,
            error_message,
        }) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            record_system_close_event(
                pool,
                installation_id,
                owner_id,
                &review,
                &event_reason,
                recorder,
            )
            .await;
            Err(TinaError::PermissionDenied(error_message))
        }
        Err(error) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            Err(error)
        }
    }
}

enum OpenOutcome {
    Opened(ExecutionReview),
    ClosedBySystem {
        review: ExecutionReview,
        event_reason: String,
        error_message: String,
    },
}

/// Converte o resultado de um encerramento pelo sistema na
/// abertura da decisão: encerramento desta chamada vira
/// `ClosedBySystem` (com evento de encerramento); revisão já
/// decidida por outra operação vira o erro da decisão vigente,
/// sem evento novo.
fn open_close_outcome(
    outcome: CloseOutcome,
    event_reason: &str,
    error_message: &str,
) -> Result<OpenOutcome> {
    match outcome {
        CloseOutcome::Closed(review) => Ok(OpenOutcome::ClosedBySystem {
            review,
            event_reason: event_reason.to_string(),
            error_message: error_message.to_string(),
        }),
        CloseOutcome::AlreadyDecided(current) => Err(already_decided_error(&current)),
    }
}

async fn open_decision_in_transaction(
    conn: &mut SqliteConnection,
    installation_id: &str,
    review_id: &str,
    approve: bool,
) -> Result<OpenOutcome> {
    // A revisão é localizada pela instalação, sem exigir que a
    // empresa atual do funcionário ainda seja a da revisão:
    // revisão de outra instalação continua indistinguível de
    // inexistente, mas revisão fora de escopo por transferência
    // entre empresas durante a espera é encerrada pelo sistema
    // (fail-closed, sem entrega) em vez de ficar pendente para
    // sempre com o funcionário preso em `awaiting_approval`.
    let record: Option<ReviewRecord> = sqlx::query_as(&format!(
        "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r \
         WHERE r.id = ? AND r.installation_id = ?"
    ))
    .bind(review_id)
    .bind(installation_id)
    .fetch_optional(&mut *conn)
    .await?;
    let record = record
        .ok_or_else(|| TinaError::Unauthorized("revisão não encontrada nesta instalação".into()))?;
    // Conteúdo retido adulterado (digest divergente): a revisão é
    // encerrada pelo sistema já na abertura, sem entrega e
    // liberando o funcionário — nunca fica pendente para sempre
    // nem entrega conteúdo (issue #160, item m5).
    if record.integrity_blocked() {
        let review = record.into_review_for_listing();
        if matches!(review.state, ReviewState::Approved | ReviewState::Rejected) {
            return Err(TinaError::Validation(
                "revisão já decidida; a decisão registrada não é alterada".into(),
            ));
        }
        let outcome = close_by_system_in_transaction(conn, &review, INTEGRITY_CLOSE_REASON).await?;
        return open_close_outcome(
            outcome,
            "revisão encerrada pelo sistema: o conteúdo retido divergiu do digest registrado; resultado retido não entregue",
            "o conteúdo retido divergiu do digest registrado; revisão encerrada sem entrega",
        );
    }
    let review = record.into_review()?;

    match review.state {
        ReviewState::Approved | ReviewState::Rejected => {
            return Err(TinaError::Validation(
                "revisão já decidida; a decisão registrada não é alterada".into(),
            ));
        }
        ReviewState::Pending | ReviewState::Deciding => {}
    }

    let current_company_id =
        OperationalStateService::current_company_id_in_transaction(conn, &review.employee_id)
            .await?
            .ok_or_else(|| {
                TinaError::Unauthorized("revisão não encontrada nesta instalação".into())
            })?;
    if current_company_id != review.company_id {
        let outcome =
            close_by_system_in_transaction(conn, &review, TRANSFERRED_EMPLOYEE_CLOSE_REASON)
                .await?;
        return open_close_outcome(
            outcome,
            "revisão encerrada pelo sistema: funcionário transferido para outra empresa durante a espera; resultado retido não entregue",
            "funcionário transferido para outra empresa durante a espera; revisão encerrada sem entrega",
        );
    }

    let snapshot = OperationalStateService::snapshot_in_transaction(
        conn,
        &review.employee_id,
        &review.company_id,
    )
    .await?;
    let blocked = !snapshot.cadastral_active
        || matches!(
            snapshot.state,
            OperationalState::Suspended | OperationalState::Terminated
        );
    if blocked {
        let outcome = close_by_system_in_transaction(
            conn,
            &review,
            "Encerrada pelo sistema: funcionário bloqueado na decisão; resultado retido não entregue.",
        )
        .await?;
        return open_close_outcome(
            outcome,
            "revisão encerrada pelo sistema: funcionário bloqueado na decisão; resultado retido não entregue",
            "funcionário bloqueado para receber a entrega; revisão encerrada sem entrega",
        );
    }
    if snapshot.state != OperationalState::AwaitingApproval {
        return Err(TinaError::Validation(format!(
            "revisão não decidível no estado atual do funcionário ({})",
            snapshot.state.label_pt()
        )));
    }

    // Vínculo do evento já gravado (decisão retomada): evento que
    // não confere por inteiro encerra a revisão pelo sistema, sem
    // entrega — presença de `audit_event_id` não é vínculo.
    let governing_approve = if review.audit_event_id.is_some() {
        match bound_event_outcome(&mut *conn, &review).await? {
            Some(recorded) => recorded == "executed",
            None => {
                let outcome =
                    close_by_system_in_transaction(conn, &review, INVALID_BINDING_REASON).await?;
                return open_close_outcome(
                    outcome,
                    "revisão encerrada pelo sistema: o evento assinado vinculado não confere com esta revisão; resultado retido não entregue",
                    "o evento assinado vinculado não confere com esta revisão; revisão encerrada sem entrega",
                );
            }
        }
    } else {
        approve
    };

    // Delegação que não sustenta a conclusão do desfecho que
    // governa a decisão (o registrado no evento, quando houver;
    // senão o solicitado) — encerrada durante a espera, fora de
    // escopo ou não localizada: a revisão é encerrada pelo
    // sistema já na abertura, antes de gravar um `executed` que a
    // conclusão não poderia sustentar, liberando o funcionário e
    // sem entregar conteúdo.
    if let Some(block) = delegation_blocks_outcome(conn, &review, governing_approve).await? {
        let outcome = close_by_system_in_transaction(conn, &review, &block.reason()).await?;
        return open_close_outcome(outcome, block.event_reason(), block.error_message());
    }

    if review.state == ReviewState::Pending {
        let opened = sqlx::query(
            "UPDATE employee_execution_reviews SET state = 'deciding' \
             WHERE id = ? AND state = 'pending'",
        )
        .bind(review_id)
        .execute(&mut *conn)
        .await?;
        if opened.rows_affected() != 1 {
            return Err(TinaError::Validation(
                "revisão já decidida; a decisão registrada não é alterada".into(),
            ));
        }
    }
    let mut opened = review;
    opened.state = ReviewState::Deciding;
    Ok(OpenOutcome::Opened(opened))
}

/// Fase 3 da decisão: transições da trilha e estado final, na mesma
/// transação, com revalidação do estado do funcionário.
async fn finalize_decision(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    review_id: &str,
    approve: bool,
    reason: &str,
    recorder: &dyn AuditEventRecorder,
) -> Result<ReviewDecision> {
    let mut conn = pool.acquire().await?;
    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
    let outcome = finalize_in_transaction(&mut conn, owner_id, review_id, approve, reason).await;
    match outcome {
        Ok(FinalizeOutcome::Decided(review)) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            let delivered = if approve {
                Some(review.retained_content.clone())
            } else {
                None
            };
            Ok(ReviewDecision {
                review,
                delivered_content: delivered,
            })
        }
        Ok(FinalizeOutcome::ClosedBySystem {
            review,
            event_reason,
            error_message,
            record_event,
        }) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            if record_event {
                record_system_close_event(
                    pool,
                    installation_id,
                    owner_id,
                    &review,
                    &event_reason,
                    recorder,
                )
                .await;
            }
            Err(TinaError::PermissionDenied(error_message))
        }
        Err(error) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            Err(error)
        }
    }
}

enum FinalizeOutcome {
    Decided(ExecutionReview),
    ClosedBySystem {
        review: ExecutionReview,
        event_reason: String,
        error_message: String,
        /// `false` quando o encerramento já tinha acontecido em
        /// outra operação: nenhum evento de encerramento é gravado
        /// de novo.
        record_event: bool,
    },
}

/// Converte o resultado de um encerramento pelo sistema na
/// conclusão da decisão, no mesmo padrão da abertura.
fn finalize_close_outcome(
    outcome: CloseOutcome,
    event_reason: &str,
    error_message: &str,
) -> Result<FinalizeOutcome> {
    match outcome {
        CloseOutcome::Closed(review) => Ok(FinalizeOutcome::ClosedBySystem {
            review,
            event_reason: event_reason.to_string(),
            error_message: error_message.to_string(),
            record_event: true,
        }),
        CloseOutcome::AlreadyDecided(current) => Err(already_decided_error(&current)),
    }
}

async fn finalize_in_transaction(
    conn: &mut SqliteConnection,
    owner_id: &str,
    review_id: &str,
    approve: bool,
    reason: &str,
) -> Result<FinalizeOutcome> {
    let record: Option<ReviewRecord> = sqlx::query_as(&format!(
        "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r WHERE r.id = ?"
    ))
    .bind(review_id)
    .fetch_optional(&mut *conn)
    .await?;
    let record = record.ok_or_else(|| TinaError::Unauthorized("revisão não encontrada".into()))?;
    // Integridade divergente detectada na conclusão (adulteração
    // entre a abertura e a conclusão): encerramento pelo sistema,
    // sem entrega — a aprovação nunca entrega conteúdo que não
    // confere com o digest registrado (issue #160, item m5).
    if record.integrity_blocked() {
        let review = record.into_review_for_listing();
        if review.state == ReviewState::Deciding {
            let outcome =
                close_by_system_in_transaction(conn, &review, INTEGRITY_CLOSE_REASON).await?;
            return finalize_close_outcome(
                outcome,
                "revisão encerrada pelo sistema: o conteúdo retido divergiu do digest registrado; resultado retido não entregue",
                "o conteúdo retido divergiu do digest registrado; revisão encerrada sem entrega",
            );
        }
        if review.state == ReviewState::Rejected && review.decided_by.as_deref() == Some("system") {
            return Ok(FinalizeOutcome::ClosedBySystem {
                review,
                event_reason: "revisão encerrada pelo sistema: resultado retido não entregue"
                    .to_string(),
                error_message: "revisão encerrada pelo sistema sem entrega".to_string(),
                record_event: false,
            });
        }
        return Err(TinaError::Validation(
            "revisão já decidida; a decisão registrada não é alterada".into(),
        ));
    }
    let review = record.into_review()?;
    if review.state == ReviewState::Rejected && review.decided_by.as_deref() == Some("system") {
        return Ok(FinalizeOutcome::ClosedBySystem {
            review,
            event_reason: "revisão encerrada pelo sistema: resultado retido não entregue"
                .to_string(),
            error_message: "revisão encerrada pelo sistema sem entrega".to_string(),
            record_event: false,
        });
    }
    if review.state != ReviewState::Deciding {
        return Err(TinaError::Validation(
            "revisão já decidida; a decisão registrada não é alterada".into(),
        ));
    }

    // Vínculo do evento conferido por inteiro na conclusão:
    // aprovação exige o `executed` desta revisão (tarefa,
    // credencial, desfecho e digest); recusa com evento vinculado
    // exige o `denied` desta revisão. Vínculo divergente encerra a
    // revisão pelo sistema, sem entrega; aprovação sem evento
    // continua bloqueada.
    let expected_outcome = if approve { "executed" } else { "denied" };
    if review.audit_event_id.is_some() {
        if !bound_event_matches(&mut *conn, &review, expected_outcome).await? {
            let outcome =
                close_by_system_in_transaction(conn, &review, INVALID_BINDING_REASON).await?;
            return finalize_close_outcome(
                outcome,
                "revisão encerrada pelo sistema: o evento assinado vinculado não confere com esta revisão; resultado retido não entregue",
                "o evento assinado vinculado não confere com esta revisão; revisão encerrada sem entrega",
            );
        }
    } else if approve {
        return Err(TinaError::PermissionDenied(
            "aprovação sem evento de auditoria assinado não entrega o resultado".into(),
        ));
    }

    // Transferência entre empresas entre a abertura e a conclusão:
    // a revisão pertence à empresa de origem e é encerrada pelo
    // sistema, sem entrega na nova empresa, com o funcionário
    // liberado na empresa atual.
    let current_company_id =
        OperationalStateService::current_company_id_in_transaction(conn, &review.employee_id)
            .await?;
    if current_company_id.as_deref() != Some(review.company_id.as_str()) {
        let outcome =
            close_by_system_in_transaction(conn, &review, TRANSFERRED_EMPLOYEE_CLOSE_REASON)
                .await?;
        return finalize_close_outcome(
            outcome,
            "revisão encerrada pelo sistema: funcionário transferido para outra empresa durante a espera; resultado retido não entregue",
            "funcionário transferido para outra empresa durante a espera; revisão encerrada sem entrega",
        );
    }

    let snapshot = OperationalStateService::snapshot_in_transaction(
        conn,
        &review.employee_id,
        &review.company_id,
    )
    .await?;
    if !snapshot.cadastral_active || snapshot.state != OperationalState::AwaitingApproval {
        let outcome = close_by_system_in_transaction(
            conn,
            &review,
            "Encerrada pelo sistema: funcionário bloqueado durante a decisão; resultado retido não entregue.",
        )
        .await?;
        return finalize_close_outcome(
            outcome,
            "revisão encerrada pelo sistema: funcionário bloqueado durante a decisão; resultado retido não entregue",
            "funcionário bloqueado durante a decisão; revisão encerrada sem entrega",
        );
    }

    // Delegação que deixou de sustentar a conclusão entre a
    // abertura e a conclusão (encerrada, fora de escopo ou não
    // localizada): a revisão é encerrada pelo sistema, com o
    // motivo registrado e o funcionário liberado, em vez de falhar
    // na transição e ficar presa em `deciding` com o evento já
    // gravado.
    if let Some(block) = delegation_blocks_outcome(conn, &review, approve).await? {
        let outcome = close_by_system_in_transaction(conn, &review, &block.reason()).await?;
        return finalize_close_outcome(outcome, block.event_reason(), block.error_message());
    }

    let delegation_id = review.delegation_id.as_deref();
    if approve {
        OperationalStateService::transition_in_transaction(
            conn,
            &review.employee_id,
            &review.company_id,
            OperationalState::Working,
            TransitionOrigin::Owner,
            &format!("Revisão aprovada: {reason}"),
            Some(owner_id),
            delegation_id,
        )
        .await?;
        OperationalStateService::transition_in_transaction(
            conn,
            &review.employee_id,
            &review.company_id,
            OperationalState::Available,
            TransitionOrigin::Executor,
            &format!(
                "Execução concluída após aprovação da revisão: {}",
                review.action
            ),
            Some(&review.employee_id),
            delegation_id,
        )
        .await?;
    } else {
        OperationalStateService::transition_in_transaction(
            conn,
            &review.employee_id,
            &review.company_id,
            OperationalState::Available,
            TransitionOrigin::Owner,
            &format!("Revisão recusada: {reason}"),
            Some(owner_id),
            delegation_id,
        )
        .await?;
    }

    let updated = sqlx::query(
        "UPDATE employee_execution_reviews \
         SET state = ?, decision_reason = ?, decided_by = 'owner', \
             decided_at = datetime('now') \
         WHERE id = ? AND state = 'deciding'",
    )
    .bind(if approve { "approved" } else { "rejected" })
    .bind(reason)
    .bind(review_id)
    .execute(&mut *conn)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(TinaError::Validation(
            "revisão já decidida; a decisão registrada não é alterada".into(),
        ));
    }

    // Trilha organizacional da execução experimental (issue #160,
    // item m4): o evento `experimental_run` nasce aqui, na
    // decisão — sucesso na aprovação, negado na recusa — e não
    // mais dentro do trabalho, antes da retenção. Mesma transação
    // da decisão: trilha e decisão pousam juntas.
    record_experimental_run_decision_event(
        &mut *conn,
        &review.installation_id,
        &review.company_id,
        &review.employee_id,
        &review.action,
        &review.retained_content,
        approve,
        "owner",
        Some(owner_id),
        &review.id,
    )
    .await?;

    let decided: ReviewRecord = sqlx::query_as(&format!(
        "SELECT {REVIEW_COLUMNS} FROM employee_execution_reviews r WHERE r.id = ?"
    ))
    .bind(review_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(FinalizeOutcome::Decided(decided.into_review()?))
}

/// Grava o evento organizacional `experimental_run` de uma
/// execução com revisão no instante da decisão (issue #160, item
/// m4): `success` na aprovação e `denied` na recusa, com os
/// metadados da execução (modelo, ferramenta, latência e
/// referências de habilidades/memórias exibidas) reconstruídos do
/// conteúdo retido — sem a resposta do funcionário, como no
/// evento original do trabalho. Revisões de outras ações não
/// geram este evento (a trilha delas é o evento assinado e os
/// eventos de revisão dos triggers da migration 037). Nos
/// encerramentos pelo sistema nenhum `experimental_run` de
/// sucesso é gravado: a trilha registra o encerramento pelos
/// triggers e pelo `denied` do encerramento.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_experimental_run_decision_event<'e, E>(
    executor: E,
    installation_id: &str,
    company_id: &str,
    employee_id: &str,
    action: &str,
    retained_content: &Value,
    approve: bool,
    actor_type: &str,
    actor_id: Option<&str>,
    review_id: &str,
) -> Result<()>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    if action != "experimental_run" {
        return Ok(());
    }
    let metadata = serde_json::json!({
        "model": retained_content.get("model").cloned().unwrap_or(Value::Null),
        "tool": retained_content.get("tool").cloned().unwrap_or(Value::Null),
        "inference_ms": retained_content.get("inference_ms").cloned().unwrap_or(Value::Null),
        "skills": retained_content.get("skills").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
        "skills_truncated": retained_content.get("skills_truncated").cloned().unwrap_or(Value::Bool(false)),
        "skills_total": retained_content.get("skills_total").cloned().unwrap_or(Value::Null),
        "memories": retained_content.get("memories").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
        "memories_truncated": retained_content.get("memories_truncated").cloned().unwrap_or(Value::Bool(false)),
        "memories_total": retained_content.get("memories_total").cloned().unwrap_or(Value::Null),
        "review_id": review_id,
        "decision": if approve { "approved" } else { "rejected" },
    });
    sqlx::query(
        "INSERT INTO organizational_audit_events \
         (id, installation_id, company_id, entity_type, entity_id, action, outcome, actor_type, actor_id, metadata_json) \
         VALUES (?, ?, ?, 'employee', ?, 'experimental_run', ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(installation_id)
    .bind(company_id)
    .bind(employee_id)
    .bind(if approve { "success" } else { "denied" })
    .bind(actor_type)
    .bind(actor_id)
    .bind(metadata.to_string())
    .execute(executor)
    .await?;
    Ok(())
}

/// Quadro de supervisão do Comando Central: presença por estado em
/// toda a instalação e a fila aguardando aprovação, com a revisão
/// pendente vinculada quando houver resultado retido.
pub async fn supervision_central_metrics(
    pool: &SqlitePool,
    installation_id: &str,
) -> Result<SupervisionCentralMetrics> {
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT ev.state, COUNT(*) \
         FROM employee_current_operational_state ev \
         JOIN employees e ON e.id = ev.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE c.installation_id = ? \
         GROUP BY ev.state",
    )
    .bind(installation_id)
    .fetch_all(pool)
    .await?;
    let mut metrics = SupervisionCentralMetrics::default();
    for (state, count) in counts {
        metrics.total_employees += count;
        match state.as_str() {
            "available" => metrics.available = count,
            "working" => metrics.working = count,
            "awaiting_approval" => metrics.awaiting_approval = count,
            "suspended" => metrics.suspended = count,
            "terminated" => metrics.terminated = count,
            _ => {}
        }
    }

    metrics.pending_reviews = sqlx::query_scalar(
        "SELECT COUNT(*) FROM employee_execution_reviews \
         WHERE installation_id = ? AND state IN ('pending', 'deciding')",
    )
    .bind(installation_id)
    .fetch_one(pool)
    .await?;

    #[derive(sqlx::FromRow)]
    struct QueueRecord {
        employee_id: String,
        employee_name: String,
        company_name: String,
        state_since: String,
        review_id: Option<String>,
        review_action: Option<String>,
    }
    let queue: Vec<QueueRecord> = sqlx::query_as(
        "SELECT e.id AS employee_id, e.name AS employee_name, c.name AS company_name, \
                ev.since AS state_since, r.id AS review_id, r.action AS review_action \
         FROM employee_current_operational_state ev \
         JOIN employees e ON e.id = ev.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         LEFT JOIN employee_execution_reviews r \
           ON r.employee_id = e.id AND r.state IN ('pending', 'deciding') \
         WHERE c.installation_id = ? AND ev.state = 'awaiting_approval' \
         ORDER BY ev.since, e.name, e.id",
    )
    .bind(installation_id)
    .fetch_all(pool)
    .await?;
    metrics.queue = queue
        .into_iter()
        .map(|row| SupervisionQueueEntry {
            employee_id: row.employee_id,
            employee_name: row.employee_name,
            company_name: row.company_name,
            state_since: row.state_since,
            review_id: row.review_id,
            review_action: row.review_action,
        })
        .collect();

    Ok(metrics)
}
