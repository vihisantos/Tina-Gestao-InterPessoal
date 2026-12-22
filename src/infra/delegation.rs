//! Delegação controlada registrada e acompanhável (issue #24,
//! migration 041).
//!
//! Integra o existente em vez de criar estrutura isolada: a
//! delegação é uma linha da tabela `delegations` (migration 001),
//! a mesma que o estado operacional (#61), a revisão de execução
//! (#158) e as avaliações (#60) já leem, com o `status` legado
//! sincronizado a cada transição. A autorização acontece no
//! backend: delegante e delegado ativos e da mesma empresa da
//! instalação, profundidade máxima 3, teto de autoridade nunca
//! acima do delegante nem da delegação pai (sem elevar privilégio)
//! e contexto do delegado sempre de funcionário, nunca
//! proprietário. Criação e conclusão são idempotentes pelas chaves
//! registradas; cancelamento vale de qualquer estado não final.
//!
//! Limite nomeado deste recorte: a execução real da tarefa pelo
//! executor e o retorno ao chat principal dependem do chat por
//! funcionário (#76–#82), que aguarda palavra de Vitor. Aqui a
//! delegação nasce, é aprovada, acompanhada, concluída/falhada/
//! cancelada e auditada; o elo `delegations.id` já é o que o
//! executor e a supervisão consomem.
//!
//! Trilha legível em `delegation_events` e auditoria organizacional
//! pelos triggers da migration 041, sem conteúdo da tarefa nem
//! resultado nos metadados.

use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use crate::core::delegation::{
    validate_event_note, validate_idempotency_key, validate_reason, validate_result_summary,
    validate_task_description, ControlledDelegation, DelegationAction, DelegationEvent,
    DelegationOrigin, DelegationQueueEntry, DelegationState, MAX_DELEGATION_DEPTH,
};
use crate::error::{Result, TinaError};
use crate::infra::audit::{begin_owner_write_immediate, commit_owner_write};

const DELEGATION_COLUMNS: &str = "d.id, d.installation_id, d.company_id, \
    d.delegante_id, d.delegado_id, d.parent_delegation_id, d.task_description, \
    d.origin_kind, d.requires_approval, d.depth, d.authority_ceiling, \
    d.controlled_state, d.result, d.error_message, d.created_at, \
    d.state_changed_at, d.completed_at, d.idempotency_key, d.completion_key";

#[derive(sqlx::FromRow, Debug)]
struct DelegationRecord {
    id: String,
    installation_id: String,
    company_id: String,
    delegante_id: String,
    delegado_id: String,
    parent_delegation_id: Option<String>,
    task_description: String,
    origin_kind: String,
    requires_approval: i64,
    depth: i64,
    authority_ceiling: i64,
    controlled_state: String,
    result: Option<String>,
    error_message: Option<String>,
    created_at: String,
    state_changed_at: Option<String>,
    completed_at: Option<String>,
    idempotency_key: String,
    completion_key: Option<String>,
}

impl DelegationRecord {
    fn into_delegation(self) -> Result<ControlledDelegation> {
        let invalid =
            || TinaError::Other("delegação com dados fora do domínio; leitura bloqueada".into());
        Ok(ControlledDelegation {
            state: DelegationState::from_db(&self.controlled_state).ok_or_else(invalid)?,
            origin: DelegationOrigin::from_str(&self.origin_kind).map_err(|_| invalid())?,
            requires_approval: self.requires_approval == 1,
            id: self.id,
            installation_id: self.installation_id,
            company_id: self.company_id,
            delegator_id: self.delegante_id,
            assignee_id: self.delegado_id,
            parent_delegation_id: self.parent_delegation_id,
            task_description: self.task_description,
            depth: self.depth,
            authority_ceiling: self.authority_ceiling,
            result_summary: self.result,
            failure_reason: self.error_message,
            created_at: self.created_at,
            state_changed_at: self.state_changed_at,
            completed_at: self.completed_at,
        })
    }
}

/// Pedido de criação já validado na borda (textos e chaves).
pub struct CreateDelegation<'a> {
    /// Empresa da delegação.
    pub company_id: &'a str,
    /// Funcionário que delega.
    pub delegator_id: &'a str,
    /// Funcionário especialista que executa.
    pub assignee_id: &'a str,
    /// Delegação pai, quando é subdelegação.
    pub parent_delegation_id: Option<&'a str>,
    /// Descrição da tarefa.
    pub task_description: &'a str,
    /// Origem: Tina coordenadora ou supervisor.
    pub origin: DelegationOrigin,
    /// Se exige aprovação antes de executar.
    pub requires_approval: bool,
    /// Chave de idempotência da criação.
    pub idempotency_key: &'a str,
}

async fn fetch_by_id(
    conn: &mut SqliteConnection,
    installation_id: &str,
    delegation_id: &str,
) -> Result<Option<DelegationRecord>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {DELEGATION_COLUMNS} FROM delegations d \
         WHERE d.id = ? AND d.installation_id = ? \
           AND d.controlled_state IS NOT NULL"
    ))
    .bind(delegation_id)
    .bind(installation_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// Funcionário ativo da empresa, com o nível de autoridade do cargo.
/// Empresa divergente, inativo ou inexistente é a mesma recusa
/// sanitizada: não vaza quem existe em outra empresa.
async fn active_employee_authority(
    conn: &mut SqliteConnection,
    installation_id: &str,
    company_id: &str,
    employee_id: &str,
) -> Result<i64> {
    let authority: Option<i64> = sqlx::query_scalar(
        "SELECT p.authority_level FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments dep ON dep.id = p.department_id \
         JOIN companies c ON c.id = dep.company_id \
         WHERE e.id = ? AND e.status = 'active' \
           AND p.status = 'active' AND dep.status = 'active' \
           AND dep.company_id = ? AND c.installation_id = ? \
           AND c.status = 'active'",
    )
    .bind(employee_id)
    .bind(company_id)
    .bind(installation_id)
    .fetch_optional(&mut *conn)
    .await?;
    authority.ok_or_else(|| {
        TinaError::Validation(
            "funcionário não localizado ativo nesta empresa; delegação bloqueada".into(),
        )
    })
}

async fn insert_event(
    conn: &mut SqliteConnection,
    delegation: &ControlledDelegation,
    from_state: Option<DelegationState>,
    actor_kind: &str,
    note: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO delegation_events \
         (id, delegation_id, installation_id, company_id, from_state, \
          to_state, actor_kind, actor_employee_id, note) \
         VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&delegation.id)
    .bind(&delegation.installation_id)
    .bind(&delegation.company_id)
    .bind(from_state.map(|state| state.as_str()))
    .bind(delegation.state.as_str())
    .bind(actor_kind)
    .bind(note)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Cria a delegação controlada em `proposed`. Repetir com a mesma
/// chave de idempotência e o mesmo conteúdo devolve a existente,
/// sem duplicar; mesma chave com conteúdo diverso é recusada.
pub async fn create_controlled_delegation(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    request: &CreateDelegation<'_>,
) -> Result<ControlledDelegation> {
    let task_description = validate_task_description(request.task_description)?;
    let idempotency_key = validate_idempotency_key(request.idempotency_key)?;
    if request.delegator_id == request.assignee_id {
        return Err(TinaError::Validation(
            "o funcionário não delega para si mesmo".into(),
        ));
    }

    let mut tx = begin_owner_write_immediate(pool, installation_id, owner_id).await?;

    let existing: Option<DelegationRecord> = sqlx::query_as(&format!(
        "SELECT {DELEGATION_COLUMNS} FROM delegations d \
         WHERE d.installation_id = ? AND d.idempotency_key = ? \
           AND d.controlled_state IS NOT NULL"
    ))
    .bind(installation_id)
    .bind(&idempotency_key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(existing) = existing {
        let same = existing.company_id == request.company_id
            && existing.delegante_id == request.delegator_id
            && existing.delegado_id == request.assignee_id
            && existing.parent_delegation_id.as_deref() == request.parent_delegation_id
            && existing.task_description == task_description
            && existing.origin_kind == request.origin.as_str()
            && (existing.requires_approval == 1) == request.requires_approval;
        if !same {
            return Err(TinaError::Validation(
                "chave de idempotência já usada com outra delegação".into(),
            ));
        }
        let delegation = existing.into_delegation()?;
        commit_owner_write(tx, installation_id).await?;
        return Ok(delegation);
    }

    let delegator_authority = active_employee_authority(
        &mut tx,
        installation_id,
        request.company_id,
        request.delegator_id,
    )
    .await?;
    active_employee_authority(
        &mut tx,
        installation_id,
        request.company_id,
        request.assignee_id,
    )
    .await?;

    // Profundidade e teto: raiz nasce no nível do delegante;
    // subdelegação herda o menor teto e soma um nível, até o máximo.
    let (depth, authority_ceiling) = match request.parent_delegation_id {
        None => (1, delegator_authority),
        Some(parent_id) => {
            let parent = fetch_by_id(&mut tx, installation_id, parent_id)
                .await?
                .ok_or_else(|| TinaError::Validation("delegação pai não localizada".into()))?;
            if parent.company_id != request.company_id
                || parent.delegado_id != request.delegator_id
                || !matches!(parent.controlled_state.as_str(), "executing" | "awaiting")
            {
                return Err(TinaError::Validation(
                    "subdelegação exige delegação pai em execução ou aguardando, \
                     na mesma empresa e com o delegante como delegado do pai"
                        .into(),
                ));
            }
            let depth = parent.depth + 1;
            if depth > MAX_DELEGATION_DEPTH {
                return Err(TinaError::Validation(format!(
                    "profundidade máxima de delegação é {MAX_DELEGATION_DEPTH}"
                )));
            }
            (depth, delegator_authority.min(parent.authority_ceiling))
        }
    };

    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO delegations \
         (id, delegante_id, delegado_id, parent_delegation_id, \
          task_description, status, installation_id, company_id, \
          controlled_state, origin_kind, requires_approval, depth, \
          authority_ceiling, idempotency_key, state_changed_at) \
         VALUES (?, ?, ?, ?, ?, 'pending', ?, ?, 'proposed', ?, ?, ?, ?, ?, \
                 datetime('now'))",
    )
    .bind(&id)
    .bind(request.delegator_id)
    .bind(request.assignee_id)
    .bind(request.parent_delegation_id)
    .bind(&task_description)
    .bind(installation_id)
    .bind(request.company_id)
    .bind(request.origin.as_str())
    .bind(i64::from(request.requires_approval))
    .bind(depth)
    .bind(authority_ceiling)
    .bind(&idempotency_key)
    .execute(&mut *tx)
    .await?;

    let created = fetch_by_id(&mut tx, installation_id, &id)
        .await?
        .ok_or_else(|| TinaError::Other("delegação criada não localizada".into()))?
        .into_delegation()?;
    insert_event(&mut tx, &created, None, "owner", None).await?;
    commit_owner_write(tx, installation_id).await?;
    Ok(created)
}

/// Transiciona a delegação pela máquina de estados guardada.
///
/// Concluir de novo com a mesma chave de conclusão devolve a
/// delegação já concluída sem duplicar evento; cancelar uma já
/// cancelada também é idempotente. Aprovar, retomar e concluir
/// revalidam delegante e delegado ativos na mesma empresa.
#[allow(clippy::too_many_arguments)]
pub async fn transition_controlled_delegation(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    delegation_id: &str,
    action: DelegationAction,
    note: Option<&str>,
    completion_key: Option<&str>,
) -> Result<ControlledDelegation> {
    // Para concluir/falhar, a nota é o resumo/motivo e tem teto
    // próprio; para as demais ações é nota curta da trilha.
    let note = match action {
        DelegationAction::Complete | DelegationAction::Fail => {
            note.map(|raw| raw.trim().to_string())
        }
        _ => validate_event_note(note)?,
    };
    let completion_key = match completion_key {
        Some(raw) => Some(validate_idempotency_key(raw)?),
        None => None,
    };

    let mut tx = begin_owner_write_immediate(pool, installation_id, owner_id).await?;
    let current = fetch_by_id(&mut tx, installation_id, delegation_id)
        .await?
        .ok_or_else(|| TinaError::Validation("delegação não localizada".into()))?;
    let current_state = DelegationState::from_db(&current.controlled_state)
        .ok_or_else(|| TinaError::Other("delegação fora do domínio".into()))?;

    // Idempotência de conclusão e de cancelamento. Mesma chave com
    // resumo diverso é recusada, como na criação: repetir a
    // conclusão não troca o resultado registrado em silêncio.
    if action == DelegationAction::Complete && current_state == DelegationState::Completed {
        if completion_key.is_some()
            && current.completion_key.as_deref() == completion_key.as_deref()
        {
            let summary = validate_result_summary(note.as_deref().unwrap_or_default())?;
            if current.result.as_deref() != Some(summary.as_str()) {
                return Err(TinaError::Validation(
                    "chave de conclusão já usada com outro resumo".into(),
                ));
            }
            let delegation = current.into_delegation()?;
            commit_owner_write(tx, installation_id).await?;
            return Ok(delegation);
        }
        return Err(TinaError::Validation(
            "delegação já concluída; nova conclusão recusada".into(),
        ));
    }
    if action == DelegationAction::Cancel && current_state == DelegationState::Cancelled {
        let delegation = current.into_delegation()?;
        commit_owner_write(tx, installation_id).await?;
        return Ok(delegation);
    }

    let target = action
        .target_state(current_state, current.requires_approval == 1)
        .ok_or_else(|| {
            TinaError::Validation(format!(
                "transição não permitida a partir do estado {}",
                current_state.label_pt()
            ))
        })?;

    if matches!(
        action,
        DelegationAction::Approve | DelegationAction::Resume | DelegationAction::Complete
    ) {
        active_employee_authority(
            &mut tx,
            installation_id,
            &current.company_id,
            &current.delegante_id,
        )
        .await?;
        active_employee_authority(
            &mut tx,
            installation_id,
            &current.company_id,
            &current.delegado_id,
        )
        .await?;
    }

    let (result, failure, completed_at): (Option<String>, Option<String>, bool) = match action {
        DelegationAction::Complete => {
            let summary = validate_result_summary(note.as_deref().unwrap_or_default())?;
            if completion_key.is_none() {
                return Err(TinaError::Validation(
                    "concluir exige chave de idempotência da conclusão".into(),
                ));
            }
            (Some(summary), None, true)
        }
        DelegationAction::Fail => (
            None,
            Some(validate_reason(note.as_deref().unwrap_or_default())?),
            true,
        ),
        DelegationAction::Cancel => (None, None, true),
        _ => (None, None, false),
    };
    // A nota da trilha não copia resultado nem motivo de falha.
    let event_note = match action {
        DelegationAction::Complete | DelegationAction::Fail => None,
        _ => note.as_deref(),
    };

    let updated = sqlx::query(
        "UPDATE delegations SET controlled_state = ?, status = ?, \
         result = COALESCE(?, result), \
         error_message = COALESCE(?, error_message), \
         completion_key = COALESCE(?, completion_key), \
         completed_at = CASE WHEN ? THEN datetime('now') ELSE completed_at END, \
         state_changed_at = datetime('now') \
         WHERE id = ? AND installation_id = ? AND controlled_state = ?",
    )
    .bind(target.as_str())
    .bind(target.legacy_status())
    .bind(&result)
    .bind(&failure)
    .bind(&completion_key)
    .bind(i64::from(completed_at))
    .bind(delegation_id)
    .bind(installation_id)
    .bind(current_state.as_str())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(TinaError::Validation(
            "delegação mudou durante a transição; recarregue e tente de novo".into(),
        ));
    }

    let updated_delegation = fetch_by_id(&mut tx, installation_id, delegation_id)
        .await?
        .ok_or_else(|| TinaError::Other("delegação atualizada não localizada".into()))?
        .into_delegation()?;
    insert_event(
        &mut tx,
        &updated_delegation,
        Some(current_state),
        "owner",
        event_note,
    )
    .await?;
    commit_owner_write(tx, installation_id).await?;
    Ok(updated_delegation)
}

/// Fila de delegações controladas da empresa, com nomes e trilha.
pub async fn list_delegations_by_company(
    pool: &SqlitePool,
    installation_id: &str,
    company_id: &str,
) -> Result<Vec<DelegationQueueEntry>> {
    #[derive(sqlx::FromRow)]
    struct QueueRecord {
        #[sqlx(flatten)]
        record: DelegationRecord,
        company_name: String,
        delegator_name: String,
        assignee_name: String,
    }
    let rows: Vec<QueueRecord> = sqlx::query_as(&format!(
        "SELECT {DELEGATION_COLUMNS}, c.name AS company_name, \
         delegator.name AS delegator_name, assignee.name AS assignee_name \
         FROM delegations d \
         JOIN companies c ON c.id = d.company_id \
         JOIN employees delegator ON delegator.id = d.delegante_id \
         JOIN employees assignee ON assignee.id = d.delegado_id \
         WHERE d.installation_id = ? AND d.company_id = ? \
           AND d.controlled_state IS NOT NULL \
         ORDER BY d.created_at DESC, d.rowid DESC"
    ))
    .bind(installation_id)
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        #[derive(sqlx::FromRow)]
        struct EventRecord {
            id: String,
            delegation_id: String,
            from_state: Option<String>,
            to_state: String,
            actor_kind: String,
            note: Option<String>,
            created_at: String,
        }
        let event_rows: Vec<EventRecord> = sqlx::query_as(
            "SELECT id, delegation_id, from_state, to_state, actor_kind, \
             note, created_at FROM delegation_events \
             WHERE delegation_id = ? AND installation_id = ? \
             ORDER BY created_at, rowid",
        )
        .bind(&row.record.id)
        .bind(installation_id)
        .fetch_all(pool)
        .await?;
        let invalid = || TinaError::Other("evento de delegação fora do domínio".into());
        let mut events = Vec::with_capacity(event_rows.len());
        for event in event_rows {
            events.push(DelegationEvent {
                from_state: match event.from_state.as_deref() {
                    None => None,
                    Some(raw) => Some(DelegationState::from_db(raw).ok_or_else(invalid)?),
                },
                to_state: DelegationState::from_db(&event.to_state).ok_or_else(invalid)?,
                id: event.id,
                delegation_id: event.delegation_id,
                actor_kind: event.actor_kind,
                note: event.note,
                created_at: event.created_at,
            });
        }
        entries.push(DelegationQueueEntry {
            delegation: row.record.into_delegation()?,
            company_name: row.company_name,
            delegator_name: row.delegator_name,
            assignee_name: row.assignee_name,
            events,
        });
    }
    Ok(entries)
}
