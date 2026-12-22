//! Contratação por aprovação do proprietário (issue #31,
//! migration 040).
//!
//! [`create_hiring_request_from_report`] monta a requisição a
//! partir de um reporte de incapacidade aberto e escalado: candidato
//! fictício brasileiro, currículo funcional fictício, cargo,
//! departamento e empresa do reporte, supervisor hierárquico,
//! modelo NVIDIA NIM pela recomendação existente do perfil do
//! cargo (#22) e competências ligadas ao motivo. A requisição
//! nasce `pending_owner` e nenhum agente operacional, ferramenta
//! ou custo existe antes da decisão. Gerar de novo com uma
//! requisição pendente devolve a mesma (idempotente).
//!
//! [`decide_hiring_request`] é o ato do proprietário, com as três
//! decisões do cartão: aprovar cria funcionário, perfil de modelo
//! aprovado e currículo persistido em uma única transação
//! `BEGIN IMMEDIATE` (aprovar de novo devolve o já contratado, sem
//! duplicar); solicitar ajustes ou não contratar encerram a
//! requisição sem criar nada e preservam o reporte aberto para
//! nova proposta ou outra resolução. Na aprovação, o reporte
//! original é resolvido como `hiring_requested` na mesma
//! transação, preservado e ligado à requisição. A tarefa original
//! não é redelegada aqui: devolver à fila segue como follow-up
//! nomeado da #31.
//!
//! Todas as leituras e escritas são escopadas por instalação (e
//! empresa na fila): requisição de outra empresa ou instalação não
//! vaza nem pode ser decidida. Eventos na trilha organizacional
//! nascem pelos triggers da migration 040, sem currículo nem
//! justificativas nos metadados.

use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use crate::core::capacity_report::{CapacityReason, ReportHandling, ReportState};
use crate::core::hierarchy::HierarchyOperation;
use crate::core::hiring::{
    candidate_cv, candidate_name_for, proposed_competencies, proposed_responsibilities,
    validate_candidate_name, validate_decision_note, HiringDecision, HiringQueueEntry,
    HiringRequest, HiringStatus,
};
use crate::error::{Result, TinaError};
use crate::infra::agent_model_profile::{recommend_agent_model, ModelRecommendationSignals};
use crate::infra::audit::{begin_owner_write_immediate, commit_owner_write};

const REQUEST_COLUMNS: &str = "h.id, h.installation_id, h.company_id, h.department_id, \
    h.position_id, h.supervisor_id, h.originating_report_id, h.originating_task_id, \
    h.candidate_name, h.candidate_cv_json, h.business_justification, \
    h.proposed_competencies_json, h.proposed_model_id, h.model_justification, \
    h.proposed_permissions_json, h.status, h.owner_decision_at, h.decision_note, \
    h.hired_employee_id, h.created_at";

#[derive(sqlx::FromRow, Debug)]
struct RequestRecord {
    id: String,
    installation_id: String,
    company_id: String,
    department_id: String,
    position_id: String,
    supervisor_id: Option<String>,
    originating_report_id: String,
    originating_task_id: String,
    candidate_name: String,
    candidate_cv_json: String,
    business_justification: String,
    proposed_competencies_json: String,
    proposed_model_id: String,
    model_justification: String,
    proposed_permissions_json: String,
    status: String,
    owner_decision_at: Option<String>,
    decision_note: Option<String>,
    hired_employee_id: Option<String>,
    created_at: String,
}

impl RequestRecord {
    fn into_request(self) -> Result<HiringRequest> {
        let invalid = || {
            TinaError::Other(
                "requisição de contratação com dados fora do domínio; leitura bloqueada".into(),
            )
        };
        Ok(HiringRequest {
            status: HiringStatus::from_db(&self.status).ok_or_else(invalid)?,
            candidate_cv: serde_json::from_str(&self.candidate_cv_json).map_err(|_| invalid())?,
            proposed_competencies: serde_json::from_str(&self.proposed_competencies_json)
                .map_err(|_| invalid())?,
            proposed_permissions: serde_json::from_str(&self.proposed_permissions_json)
                .map_err(|_| invalid())?,
            id: self.id,
            installation_id: self.installation_id,
            company_id: self.company_id,
            department_id: self.department_id,
            position_id: self.position_id,
            supervisor_id: self.supervisor_id,
            originating_report_id: self.originating_report_id,
            originating_task_id: self.originating_task_id,
            candidate_name: self.candidate_name,
            business_justification: self.business_justification,
            proposed_model_id: self.proposed_model_id,
            model_justification: self.model_justification,
            owner_decision_at: self.owner_decision_at,
            decision_note: self.decision_note,
            hired_employee_id: self.hired_employee_id,
            created_at: self.created_at,
        })
    }
}

#[derive(sqlx::FromRow, Debug)]
struct QueueRecord {
    #[sqlx(flatten)]
    request: RequestRecord,
    company_name: String,
    department_name: String,
    position_name: String,
    supervisor_name: Option<String>,
    reporter_name: String,
    hired_employee_name: Option<String>,
}

async fn fetch_request(
    conn: &mut SqliteConnection,
    installation_id: &str,
    request_id: &str,
) -> Result<HiringRequest> {
    let record: Option<RequestRecord> = sqlx::query_as(&format!(
        "SELECT {REQUEST_COLUMNS} FROM hiring_requests h \
         WHERE h.id = ? AND h.installation_id = ?"
    ))
    .bind(request_id)
    .bind(installation_id)
    .fetch_optional(&mut *conn)
    .await?;
    record
        .ok_or_else(|| TinaError::Validation("requisição de contratação não localizada".into()))?
        .into_request()
}

/// Revalida, dentro da transação, que o reporte de origem segue
/// aberto e escalado e pertence ao escopo esperado. Reporte
/// resolvido manualmente com requisição pendente não fundamenta
/// mais contratação: aprovar (ou devolver a pendente como se
/// estivesse vigente) falha de forma sanitizada, sem criar
/// funcionário. Encerrar a requisição recusando ou pedindo
/// ajustes continua permitido.
async fn revalidate_origin_report(
    tx: &mut SqliteConnection,
    installation_id: &str,
    company_id: &str,
    report_id: &str,
    task_id: &str,
) -> Result<()> {
    let report: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT state, handling, company_id, task_id \
         FROM agent_capacity_reports \
         WHERE id = ? AND installation_id = ?",
    )
    .bind(report_id)
    .bind(installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let vigente = matches!(
        report,
        Some((ref state, ref handling, ref company, ref task))
            if state == "open"
                && handling == "escalated_to_supervisor"
                && company == company_id
                && task == task_id
    );
    if !vigente {
        return Err(TinaError::Validation(
            "o reporte de origem não está mais aberto e escalado; \
             a aprovação foi bloqueada sem criar funcionário. \
             Solicite ajustes ou não contrate para encerrar esta requisição"
                .into(),
        ));
    }
    Ok(())
}

/// Revalida, no ato da aprovação, supervisor, cargo, departamento
/// e empresa ativos e no mesmo escopo da requisição. O que foi
/// inativado entre a proposta e a decisão bloqueia a contratação
/// com erro de validação claro, sem criar funcionário.
async fn revalidate_approval_context(
    tx: &mut SqliteConnection,
    installation_id: &str,
    current: &HiringRequest,
) -> Result<()> {
    revalidate_origin_report(
        tx,
        installation_id,
        &current.company_id,
        &current.originating_report_id,
        &current.originating_task_id,
    )
    .await?;

    let chain_active: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM positions p \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE p.id = ? AND p.department_id = ? \
               AND d.company_id = ? AND c.installation_id = ? \
               AND p.status = 'active' AND d.status = 'active' \
               AND c.status = 'active')",
    )
    .bind(&current.position_id)
    .bind(&current.department_id)
    .bind(&current.company_id)
    .bind(installation_id)
    .fetch_one(&mut *tx)
    .await?;
    if !chain_active {
        return Err(TinaError::Validation(
            "cargo, departamento ou empresa não estão mais ativos; \
             a aprovação foi bloqueada sem criar funcionário"
                .into(),
        ));
    }

    if let Some(supervisor_id) = current.supervisor_id.as_deref() {
        let supervisor_active: bool = sqlx::query_scalar(
            "SELECT EXISTS( \
                 SELECT 1 FROM employees s \
                 JOIN positions sp ON sp.id = s.position_id \
                 JOIN departments sd ON sd.id = sp.department_id \
                 JOIN companies sc ON sc.id = sd.company_id \
                 WHERE s.id = ? AND s.status = 'active' \
                   AND sd.company_id = ? AND sc.installation_id = ? \
                   AND sp.status = 'active' AND sd.status = 'active' \
                   AND sc.status = 'active')",
        )
        .bind(supervisor_id)
        .bind(&current.company_id)
        .bind(installation_id)
        .fetch_one(&mut *tx)
        .await?;
        if !supervisor_active {
            return Err(TinaError::Validation(
                "o supervisor da proposta não está mais ativo nesta empresa; \
                 a aprovação foi bloqueada sem criar funcionário"
                    .into(),
            ));
        }
    }
    Ok(())
}

/// Contexto do reporte e do cargo para montar a proposta.
#[derive(sqlx::FromRow, Debug)]
struct ReportContext {
    company_id: String,
    department_id: String,
    position_id: String,
    supervisor_id: Option<String>,
    task_id: String,
    reason_code: String,
    handling: String,
    state: String,
    reporter_name: String,
    position_name: String,
    position_level: i32,
    authority_level: i32,
    position_description: Option<String>,
    department_name: String,
    company_name: String,
}

/// Gera (ou devolve a pendente) a requisição de contratação a
/// partir de um reporte aberto e escalado.
///
/// Reporte transitório, já resolvido ou de outra instalação é
/// rejeitado. A verificação de duplicidade de competências na
/// empresa entra na justificativa: se outro funcionário ativo do
/// mesmo cargo já cobre as habilidades publicadas do cargo, a
/// proposta declara isso para o proprietário decidir — a Tina
/// propõe, só o proprietário autoriza.
pub async fn create_hiring_request_from_report(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    report_id: &str,
) -> Result<HiringRequest> {
    let mut tx = begin_owner_write_immediate(pool, installation_id, owner_id).await?;

    let pending: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM hiring_requests \
         WHERE installation_id = ? AND originating_report_id = ? \
           AND status = 'pending_owner'",
    )
    .bind(installation_id)
    .bind(report_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((existing_id,)) = pending {
        let existing = fetch_request(&mut tx, installation_id, &existing_id).await?;
        // A pendente só é devolvida se o fundamento segue vigente:
        // reporte resolvido no intervalo não revive a proposta.
        revalidate_origin_report(
            &mut tx,
            installation_id,
            &existing.company_id,
            &existing.originating_report_id,
            &existing.originating_task_id,
        )
        .await?;
        commit_owner_write(tx, installation_id).await?;
        return Ok(existing);
    }

    let context: Option<ReportContext> = sqlx::query_as(
        "SELECT r.company_id, d.id AS department_id, p.id AS position_id, \
                r.supervisor_id, r.task_id, r.reason_code, r.handling, r.state, \
                emp.name AS reporter_name, p.name AS position_name, \
                p.level AS position_level, p.authority_level, \
                p.description AS position_description, \
                d.name AS department_name, c.name AS company_name \
         FROM agent_capacity_reports r \
         JOIN employees emp ON emp.id = r.employee_id \
         JOIN positions p ON p.id = emp.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE r.id = ? AND r.installation_id = ? AND c.installation_id = ?",
    )
    .bind(report_id)
    .bind(installation_id)
    .bind(installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let context = context.ok_or_else(|| {
        TinaError::Validation("reporte de incapacidade não localizado nesta instalação".into())
    })?;
    if ReportState::from_db(&context.state) != Some(ReportState::Open) {
        return Err(TinaError::Validation(
            "este reporte já foi resolvido; a requisição nasce de reporte aberto".into(),
        ));
    }
    if ReportHandling::from_db(&context.handling) != Some(ReportHandling::EscalatedToSupervisor) {
        return Err(TinaError::Validation(
            "falha transitória não fundamenta contratação; aguarde a nova tentativa".into(),
        ));
    }
    let reason = CapacityReason::from_db(&context.reason_code).ok_or_else(|| {
        TinaError::Other("reporte com motivo fora do domínio; leitura bloqueada".into())
    })?;

    // Duplicidade de competências: outro funcionário ativo do
    // mesmo cargo, além de quem reportou, já cobre o cargo.
    let covering: Vec<(String,)> = sqlx::query_as(
        "SELECT e.name FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         WHERE p.id = ? AND d.company_id = ? AND e.status = 'active' \
           AND e.id <> (SELECT employee_id FROM agent_capacity_reports WHERE id = ?) \
         ORDER BY e.name LIMIT 5",
    )
    .bind(&context.position_id)
    .bind(&context.company_id)
    .bind(report_id)
    .fetch_all(&mut *tx)
    .await?;

    // Nomes em uso no cargo e em propostas anteriores do reporte.
    let taken: Vec<(String,)> = sqlx::query_as(
        "SELECT name FROM employees WHERE position_id = ? \
         UNION SELECT candidate_name FROM hiring_requests \
               WHERE originating_report_id = ?",
    )
    .bind(&context.position_id)
    .bind(report_id)
    .fetch_all(&mut *tx)
    .await?;
    let taken_names: Vec<String> = taken.into_iter().map(|(name,)| name).collect();
    let candidate_name = candidate_name_for(report_id, &taken_names);

    let competencies = proposed_competencies(reason, &context.position_name);
    let responsibilities =
        proposed_responsibilities(reason, &context.position_name, &context.task_id);
    let cv = candidate_cv(
        &candidate_name,
        &context.position_name,
        &context.department_name,
        &context.company_name,
        &competencies,
        &responsibilities,
    );

    // Modelo pelo perfil do cargo, via recomendação existente.
    let recommendation = recommend_agent_model(&ModelRecommendationSignals {
        position_level: context.position_level,
        authority_level: context.authority_level,
        position_description: context.position_description.clone(),
        responsibilities: Some(responsibilities.clone()),
        allowed_tools: Vec::new(),
    });

    let coverage_note = if covering.is_empty() {
        "Nenhum outro funcionário ativo do cargo foi encontrado na empresa para absorver a demanda."
            .to_string()
    } else {
        let names: Vec<&str> = covering.iter().map(|(name,)| name.as_str()).collect();
        format!(
            "Já existem funcionários ativos no cargo ({}); a contratação só se justifica se a carga ou a competência faltante não puder ser redistribuída entre eles.",
            names.join(", ")
        )
    };
    let justification = format!(
        "{} reportou incapacidade ({}) na tarefa preservada {}. {coverage_note} \
         Benefício operacional esperado: cobrir a competência faltante no cargo {} \
         do departamento {} sem improvisar privilégio nem trocar o modelo de quem já trabalha.",
        context.reporter_name,
        reason.label_pt(),
        context.task_id,
        context.position_name,
        context.department_name,
    );
    let permissions = vec![
        "permissões mínimas do cargo; nenhuma ferramenta de escrita concedida na contratação"
            .to_string(),
        "sem credenciais do proprietário".to_string(),
    ];

    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO hiring_requests \
           (id, installation_id, company_id, department_id, position_id, supervisor_id, \
            originating_report_id, originating_task_id, candidate_name, candidate_cv_json, \
            business_justification, proposed_competencies_json, proposed_model_id, \
            model_justification, proposed_permissions_json, status, idempotency_key) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending_owner', ?)",
    )
    .bind(&id)
    .bind(installation_id)
    .bind(&context.company_id)
    .bind(&context.department_id)
    .bind(&context.position_id)
    .bind(context.supervisor_id.as_deref())
    .bind(report_id)
    .bind(&context.task_id)
    .bind(&candidate_name)
    .bind(cv.to_string())
    .bind(&justification)
    .bind(serde_json::to_string(&competencies).unwrap_or_else(|_| "[]".into()))
    .bind(&recommendation.recommended_model_id)
    .bind(&recommendation.justification)
    .bind(serde_json::to_string(&permissions).unwrap_or_else(|_| "[]".into()))
    .bind(format!("hiring-request-{id}"))
    .execute(&mut *tx)
    .await?;

    let created = fetch_request(&mut tx, installation_id, &id).await?;
    commit_owner_write(tx, installation_id).await?;
    Ok(created)
}

/// Fila de requisições de contratação de uma empresa da instalação.
pub async fn list_hiring_requests_by_company(
    pool: &SqlitePool,
    installation_id: &str,
    company_id: &str,
) -> Result<Vec<HiringQueueEntry>> {
    let records: Vec<QueueRecord> = sqlx::query_as(&format!(
        "SELECT {REQUEST_COLUMNS}, c.name AS company_name, d.name AS department_name, \
                p.name AS position_name, sup.name AS supervisor_name, \
                rep.name AS reporter_name, hired.name AS hired_employee_name \
         FROM hiring_requests h \
         JOIN companies c ON c.id = h.company_id \
         JOIN departments d ON d.id = h.department_id \
         JOIN positions p ON p.id = h.position_id \
         JOIN agent_capacity_reports r ON r.id = h.originating_report_id \
         JOIN employees rep ON rep.id = r.employee_id \
         LEFT JOIN employees sup ON sup.id = h.supervisor_id \
         LEFT JOIN employees hired ON hired.id = h.hired_employee_id \
         WHERE h.installation_id = ? AND h.company_id = ? \
         ORDER BY h.created_at, h.rowid"
    ))
    .bind(installation_id)
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    records
        .into_iter()
        .map(|record| {
            Ok(HiringQueueEntry {
                request: record.request.into_request()?,
                company_name: record.company_name,
                department_name: record.department_name,
                position_name: record.position_name,
                supervisor_name: record.supervisor_name,
                reporter_name: record.reporter_name,
                hired_employee_name: record.hired_employee_name,
            })
        })
        .collect()
}

/// Decisão do proprietário sobre a requisição.
///
/// Aprovar é idempotente: requisição já contratada devolve o
/// estado atual sem duplicar funcionário, perfil ou currículo.
/// Recusar ou pedir ajustes sobre requisição já decidida é erro,
/// assim como aprovar requisição recusada — ajuste gera nova
/// proposta a partir do reporte preservado.
pub async fn decide_hiring_request(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    request_id: &str,
    decision: HiringDecision,
    decision_note: Option<&str>,
    edited_candidate_name: Option<&str>,
) -> Result<HiringRequest> {
    let note = validate_decision_note(decision_note)?;
    let edited_name = match edited_candidate_name {
        Some(raw) if !raw.trim().is_empty() => Some(validate_candidate_name(raw)?),
        _ => None,
    };

    let mut tx = begin_owner_write_immediate(pool, installation_id, owner_id).await?;
    let current = fetch_request(&mut tx, installation_id, request_id).await?;

    match current.status {
        HiringStatus::Hired if decision == HiringDecision::Approve => {
            // Reenvio do mesmo aceite: nada duplica.
            commit_owner_write(tx, installation_id).await?;
            return Ok(current);
        }
        HiringStatus::PendingOwner => {}
        _ => {
            return Err(TinaError::Validation(
                "esta requisição já foi decidida; gere uma nova proposta a partir do reporte"
                    .into(),
            ));
        }
    }

    if decision != HiringDecision::Approve {
        sqlx::query(
            "UPDATE hiring_requests \
             SET status = ?, owner_decision_at = datetime('now'), decision_note = ? \
             WHERE id = ? AND installation_id = ? AND status = 'pending_owner'",
        )
        .bind(decision.resulting_status().as_str())
        .bind(note.as_deref())
        .bind(request_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        let decided = fetch_request(&mut tx, installation_id, request_id).await?;
        commit_owner_write(tx, installation_id).await?;
        return Ok(decided);
    }

    // Revalidação no ato da decisão: reporte aberto escalado e
    // supervisor/cargo/departamento/empresa ativos. Falha aqui
    // não cria funcionário nem encerra a requisição.
    revalidate_approval_context(&mut tx, installation_id, &current).await?;

    // Aprovação: funcionário + perfil de modelo + currículo
    // persistido + decisão + resolução do reporte, uma transação.
    let final_name = edited_name.unwrap_or_else(|| current.candidate_name.clone());
    let responsibilities = current
        .candidate_cv
        .get("responsibilities")
        .and_then(|value| value.as_str())
        .unwrap_or("Atribuições do cargo conforme proposta de contratação aprovada.")
        .to_string();

    let employee_id = Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO employees \
           (id, position_id, name, responsibilities, supervisor_id, model_config, \
            status, is_active, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, 'active', 1, datetime('now'), datetime('now'))",
    )
    .bind(&employee_id)
    .bind(&current.position_id)
    .bind(&final_name)
    .bind(&responsibilities)
    .bind(current.supervisor_id.as_deref())
    .bind(&current.proposed_model_id)
    .execute(&mut *tx)
    .await;
    if let Err(error) = inserted {
        let message = error.to_string();
        if message.contains("UNIQUE") {
            return Err(TinaError::Validation(
                "já existe funcionário com este nome no cargo; edite o nome do candidato".into(),
            ));
        }
        return Err(error.into());
    }

    if let Some(supervisor_id) = current.supervisor_id.as_deref() {
        super::hierarchy::HierarchyRepository::insert_history(
            &mut tx,
            &employee_id,
            None,
            Some(supervisor_id),
            HierarchyOperation::Assigned,
            Some("contratação aprovada pelo proprietário"),
            Some(owner_id),
        )
        .await?;
    }

    // Perfil de modelo aprovado no ato da contratação (revisão 1),
    // com a justificativa da recomendação pelo perfil do cargo.
    sqlx::query(
        "INSERT INTO agent_model_profiles \
           (employee_id, installation_id, company_id_at_approval, \
            department_id_at_approval, position_id_at_approval, nvidia_model_id, \
            approved_by, owner_uuid, justification, revision) \
         VALUES (?, ?, ?, ?, ?, ?, 'owner', ?, ?, 1)",
    )
    .bind(&employee_id)
    .bind(installation_id)
    .bind(&current.company_id)
    .bind(&current.department_id)
    .bind(&current.position_id)
    .bind(&current.proposed_model_id)
    .bind(owner_id)
    .bind(&current.model_justification)
    .execute(&mut *tx)
    .await?;

    // Decisão antes do currículo persistido: o guard de banco do
    // perfil exige requisição já `hired` ligada a este funcionário.
    let decided_rows = sqlx::query(
        "UPDATE hiring_requests \
         SET status = 'hired', candidate_name = ?, \
             owner_decision_at = datetime('now'), decision_note = ?, \
             hired_employee_id = ? \
         WHERE id = ? AND installation_id = ? AND status = 'pending_owner'",
    )
    .bind(&final_name)
    .bind(note.as_deref())
    .bind(&employee_id)
    .bind(request_id)
    .bind(installation_id)
    .execute(&mut *tx)
    .await?;
    if decided_rows.rows_affected() != 1 {
        return Err(TinaError::Validation(
            "esta requisição já foi decidida; gere uma nova proposta a partir do reporte".into(),
        ));
    }

    // Currículo fictício aprovado como parte do perfil, com o nome
    // final editado pelo proprietário quando houver.
    let mut approved_cv = current.candidate_cv.clone();
    if let Some(object) = approved_cv.as_object_mut() {
        object.insert(
            "name".to_string(),
            serde_json::Value::String(final_name.clone()),
        );
    }
    sqlx::query(
        "INSERT INTO employee_hiring_profiles \
           (employee_id, hiring_request_id, installation_id, company_id, \
            candidate_name, candidate_cv_json) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee_id)
    .bind(request_id)
    .bind(installation_id)
    .bind(&current.company_id)
    .bind(&final_name)
    .bind(approved_cv.to_string())
    .execute(&mut *tx)
    .await?;

    // Reporte original preservado e ligado: resolvido como
    // fundamento da contratação, na mesma transação. Linhas
    // afetadas conferidas: se o reporte deixou de estar aberto e
    // escalado, a transação inteira volta atrás.
    let report_rows = sqlx::query(
        "UPDATE agent_capacity_reports \
         SET state = 'resolved', resolution_code = 'hiring_requested', \
             resolution_note = 'contratação aprovada pelo proprietário', \
             resolved_by = 'owner', resolved_at = datetime('now') \
         WHERE id = ? AND installation_id = ? AND state = 'open' \
           AND handling = 'escalated_to_supervisor'",
    )
    .bind(&current.originating_report_id)
    .bind(installation_id)
    .execute(&mut *tx)
    .await?;
    if report_rows.rows_affected() != 1 {
        return Err(TinaError::Validation(
            "o reporte de origem não está mais aberto e escalado; \
             a aprovação foi bloqueada sem criar funcionário"
                .into(),
        ));
    }

    let decided = fetch_request(&mut tx, installation_id, request_id).await?;
    commit_owner_write(tx, installation_id).await?;
    Ok(decided)
}
