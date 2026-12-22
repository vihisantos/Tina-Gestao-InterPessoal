//! Reporte de incapacidade e escalonamento ao supervisor
//! (issues #31 e #22, migration 039).
//!
//! [`file_capacity_report`] registra o reporte em uma única
//! transação `BEGIN IMMEDIATE`: resolve o escopo do funcionário
//! (instalação + empresa pela cadeia real), confere que ele pode
//! estar trabalhando (cadastro ativo e estado operacional
//! `available`/`working`/`awaiting_approval` — suspenso, desligado
//! ou inativo não reporta, fail-closed), resolve o supervisor
//! hierárquico real (primeiro superior cadastralmente ativo e
//! operacionalmente apto, a mesma regra da cadeia de
//! responsabilidade da #61; sem elo elegível, a responsabilidade
//! recai sobre o proprietário e `supervisor_id` fica `NULL`) e
//! insere o reporte. Nenhuma transição operacional e nenhuma
//! alteração da tarefa acontecem aqui: a tarefa é preservada como
//! está, e o registro é o único efeito, além do evento na trilha
//! organizacional gerado pelo trigger da migration.
//!
//! A classe de tratamento deriva do motivo no domínio
//! ([`crate::core::capacity_report`]): falha técnica transitória
//! (`technical_failure`) vira `transient_retry` e nunca fundamenta
//! contratação; incapacidade real escala ao supervisor. Os CHECKs
//! da migration 039 impõem a mesma correspondência no banco.
//!
//! [`resolve_capacity_report`] é o caminho do proprietário:
//! transação com contexto de autoria da trilha organizacional,
//! resolução validada contra a classe do reporte e transição
//! `open` → `resolved` imposta também pelo trigger. As leituras são
//! sempre escopadas por instalação (e empresa/supervisor quando
//! aplicável): reporte de outra empresa ou instalação não vaza.

use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use crate::core::capacity_report::{
    validate_resolution, CapacityQueueEntry, CapacityReason, CapacityReport, ReportHandling,
    ReportState, ResolutionCode, ValidatedCapacityReport,
};
use crate::error::{Result, TinaError};
use crate::infra::audit::{begin_owner_write_immediate, commit_owner_write};

/// Limite defensivo de profundidade da cadeia de supervisão, o
/// mesmo da resolução de responsabilidade (#61): apenas evita laço
/// infinito em dados legados com ciclo.
const RECURSION_GUARD: i64 = 10_000;

const REPORT_COLUMNS: &str = "r.id, r.installation_id, r.company_id, r.employee_id, \
    r.supervisor_id, r.task_id, r.reason_code, r.handling, r.context_summary, \
    r.evidence_json, r.state, r.resolution_code, r.resolution_note, \
    r.resolved_by, r.created_at, r.resolved_at";

/// Linha de `agent_capacity_reports`.
#[derive(sqlx::FromRow, Debug)]
struct ReportRecord {
    id: String,
    installation_id: String,
    company_id: String,
    employee_id: String,
    supervisor_id: Option<String>,
    task_id: String,
    reason_code: String,
    handling: String,
    context_summary: String,
    evidence_json: String,
    state: String,
    resolution_code: Option<String>,
    resolution_note: Option<String>,
    resolved_by: Option<String>,
    created_at: String,
    resolved_at: Option<String>,
}

impl ReportRecord {
    /// Converte conferindo o domínio persistido: motivo, classe,
    /// estado ou resolução fora do domínio — ou classe divergente
    /// da derivada do motivo — reprova a leitura (fail-closed).
    fn into_report(self) -> Result<CapacityReport> {
        let dados_invalidos = || {
            TinaError::Other(
                "reporte de incapacidade com dados fora do domínio; leitura bloqueada".into(),
            )
        };
        let reason = CapacityReason::from_db(&self.reason_code).ok_or_else(dados_invalidos)?;
        let handling = ReportHandling::from_db(&self.handling).ok_or_else(dados_invalidos)?;
        if handling != reason.handling() {
            return Err(dados_invalidos());
        }
        let state = ReportState::from_db(&self.state).ok_or_else(dados_invalidos)?;
        let resolution_code = match &self.resolution_code {
            Some(code) => Some(ResolutionCode::from_db(code).ok_or_else(dados_invalidos)?),
            None => None,
        };
        let evidence: Vec<String> =
            serde_json::from_str(&self.evidence_json).map_err(|_| dados_invalidos())?;
        Ok(CapacityReport {
            id: self.id,
            installation_id: self.installation_id,
            company_id: self.company_id,
            employee_id: self.employee_id,
            supervisor_id: self.supervisor_id,
            task_id: self.task_id,
            reason,
            handling,
            context_summary: self.context_summary,
            evidence,
            state,
            resolution_code,
            resolution_note: self.resolution_note,
            resolved_by: self.resolved_by,
            created_at: self.created_at,
            resolved_at: self.resolved_at,
        })
    }
}

/// Linha da fila com nomes resolvidos.
#[derive(sqlx::FromRow, Debug)]
struct QueueRecord {
    #[sqlx(flatten)]
    report: ReportRecord,
    employee_name: String,
    supervisor_name: Option<String>,
}

/// Escopo resolvido do funcionário que reporta.
#[derive(sqlx::FromRow, Debug)]
struct EmployeeScope {
    company_id: String,
    status: String,
    operational_state: Option<String>,
}

/// Resolve o supervisor hierárquico real do funcionário: primeiro
/// superior da cadeia (do direto à raiz) cadastralmente ativo e
/// operacionalmente apto a responder (`available`/`working`; sem
/// evento operacional, vale `available`). É a mesma regra da
/// cadeia de responsabilidade da #61, com a mesma defesa contra
/// ciclos forjados (caminho visitado). Sem elo elegível, retorna
/// `None`: a responsabilidade recai sobre o proprietário.
async fn resolve_supervisor(
    conn: &mut SqliteConnection,
    employee_id: &str,
    company_id: &str,
) -> Result<Option<String>> {
    let supervisor: Option<String> = sqlx::query_scalar(
        "WITH RECURSIVE chain(id, supervisor_id, depth, path) AS ( \
             SELECT e.id, e.supervisor_id, 0, '/' || e.id || '/' \
             FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             WHERE e.id = ?1 AND d.company_id = ?2 \
             UNION ALL \
             SELECT e.id, e.supervisor_id, c.depth + 1, \
                    c.path || e.id || '/' \
             FROM employees e \
             JOIN chain c ON e.id = c.supervisor_id \
             WHERE c.depth < ?3 \
               AND instr(c.path, '/' || e.id || '/') = 0 \
         ) \
         SELECT e.id \
         FROM chain c \
         JOIN employees e ON e.id = c.id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         WHERE c.depth > 0 AND c.id <> ?1 AND d.company_id = ?2 \
           AND e.status = 'active' \
           AND COALESCE(( \
                SELECT ev.new_state FROM employee_operational_events ev \
                WHERE ev.employee_id = e.id ORDER BY ev.rowid DESC LIMIT 1 \
           ), 'available') IN ('available', 'working') \
         ORDER BY c.depth \
         LIMIT 1",
    )
    .bind(employee_id)
    .bind(company_id)
    .bind(RECURSION_GUARD)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(supervisor)
}

/// Registra um reporte de incapacidade, resolvendo o supervisor
/// pela cadeia real e preservando a tarefa.
///
/// `owner_actor` é `Some(owner_uuid)` quando o registro parte do
/// caminho do proprietário (IPC): a transação carrega o contexto de
/// autoria da trilha organizacional. O caminho do runtime registra
/// com `None` (o reporte é do funcionário). Em ambos os casos o
/// supervisor gravado é resolvido no backend — nenhum chamador
/// declara supervisor, empresa ou classe.
pub async fn file_capacity_report(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    report: &ValidatedCapacityReport,
    owner_actor: Option<&str>,
) -> Result<CapacityReport> {
    let mut tx = match owner_actor {
        Some(owner_id) => begin_owner_write_immediate(pool, installation_id, owner_id).await?,
        None => pool.begin_with("BEGIN IMMEDIATE").await?,
    };

    let scope: Option<EmployeeScope> = sqlx::query_as(
        "SELECT c.id AS company_id, e.status, \
                (SELECT ev.new_state FROM employee_operational_events ev \
                 WHERE ev.employee_id = e.id ORDER BY ev.rowid DESC LIMIT 1) \
                    AS operational_state \
         FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE e.id = ? AND c.installation_id = ?",
    )
    .bind(employee_id)
    .bind(installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let scope = scope.ok_or_else(|| {
        TinaError::Validation("funcionário não localizado nesta instalação".into())
    })?;
    if scope.status != "active" {
        return Err(TinaError::Validation(
            "funcionário inativo não registra reporte de incapacidade".into(),
        ));
    }
    let operational_state = scope.operational_state.as_deref().unwrap_or("available");
    if !matches!(
        operational_state,
        "available" | "working" | "awaiting_approval"
    ) {
        return Err(TinaError::Validation(
            "funcionário suspenso ou desligado não registra reporte de incapacidade".into(),
        ));
    }

    let duplicate: Option<String> = sqlx::query_scalar(
        "SELECT id FROM agent_capacity_reports \
         WHERE employee_id = ? AND task_id = ? AND state = 'open'",
    )
    .bind(employee_id)
    .bind(&report.task_id)
    .fetch_optional(&mut *tx)
    .await?;
    if duplicate.is_some() {
        return Err(TinaError::Validation(
            "já existe um reporte aberto para esta tarefa; resolva-o antes de registrar outro"
                .into(),
        ));
    }

    let supervisor_id = resolve_supervisor(&mut tx, employee_id, &scope.company_id).await?;

    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO agent_capacity_reports \
           (id, installation_id, company_id, employee_id, supervisor_id, task_id, \
            reason_code, handling, context_summary, evidence_json, state) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'open')",
    )
    .bind(&id)
    .bind(installation_id)
    .bind(&scope.company_id)
    .bind(employee_id)
    .bind(supervisor_id.as_deref())
    .bind(&report.task_id)
    .bind(report.reason.as_str())
    .bind(report.handling().as_str())
    .bind(&report.context_summary)
    .bind(report.evidence_json())
    .execute(&mut *tx)
    .await?;

    let filed = fetch_report(&mut tx, installation_id, &id).await?;
    match owner_actor {
        Some(_) => commit_owner_write(tx, installation_id).await?,
        None => tx.commit().await?,
    }
    Ok(filed)
}

/// Lê um reporte pelo ID, escopado por instalação.
async fn fetch_report(
    conn: &mut SqliteConnection,
    installation_id: &str,
    report_id: &str,
) -> Result<CapacityReport> {
    let record: Option<ReportRecord> = sqlx::query_as(&format!(
        "SELECT {REPORT_COLUMNS} FROM agent_capacity_reports r \
         WHERE r.id = ? AND r.installation_id = ?"
    ))
    .bind(report_id)
    .bind(installation_id)
    .fetch_optional(&mut *conn)
    .await?;
    record
        .ok_or_else(|| TinaError::Validation("reporte de incapacidade não localizado".into()))?
        .into_report()
}

/// Reporte pelo ID, escopado por instalação (somente leitura).
pub async fn get_capacity_report(
    pool: &SqlitePool,
    installation_id: &str,
    report_id: &str,
) -> Result<Option<CapacityReport>> {
    let record: Option<ReportRecord> = sqlx::query_as(&format!(
        "SELECT {REPORT_COLUMNS} FROM agent_capacity_reports r \
         WHERE r.id = ? AND r.installation_id = ?"
    ))
    .bind(report_id)
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    record.map(ReportRecord::into_report).transpose()
}

/// Fila de reportes de uma empresa da instalação, do mais antigo ao
/// mais novo, com nomes resolvidos para a tela de supervisão.
pub async fn list_capacity_reports_by_company(
    pool: &SqlitePool,
    installation_id: &str,
    company_id: &str,
    only_open: bool,
) -> Result<Vec<CapacityQueueEntry>> {
    let records: Vec<QueueRecord> = sqlx::query_as(&format!(
        "SELECT {REPORT_COLUMNS}, emp.name AS employee_name, sup.name AS supervisor_name \
         FROM agent_capacity_reports r \
         JOIN employees emp ON emp.id = r.employee_id \
         LEFT JOIN employees sup ON sup.id = r.supervisor_id \
         WHERE r.installation_id = ? AND r.company_id = ? \
           AND (? = 0 OR r.state = 'open') \
         ORDER BY r.created_at, r.rowid"
    ))
    .bind(installation_id)
    .bind(company_id)
    .bind(i64::from(only_open))
    .fetch_all(pool)
    .await?;
    records
        .into_iter()
        .map(|record| {
            Ok(CapacityQueueEntry {
                report: record.report.into_report()?,
                employee_name: record.employee_name,
                supervisor_name: record.supervisor_name,
            })
        })
        .collect()
}

/// Fila de reportes escalados a um supervisor (o supervisor
/// hierárquico resolvido no registro), do mais antigo ao mais
/// novo. Reportes sem supervisor elegível pertencem à fila do
/// proprietário e não aparecem aqui.
pub async fn list_capacity_reports_for_supervisor(
    pool: &SqlitePool,
    installation_id: &str,
    supervisor_id: &str,
    only_open: bool,
) -> Result<Vec<CapacityQueueEntry>> {
    let records: Vec<QueueRecord> = sqlx::query_as(&format!(
        "SELECT {REPORT_COLUMNS}, emp.name AS employee_name, sup.name AS supervisor_name \
         FROM agent_capacity_reports r \
         JOIN employees emp ON emp.id = r.employee_id \
         LEFT JOIN employees sup ON sup.id = r.supervisor_id \
         WHERE r.installation_id = ? AND r.supervisor_id = ? \
           AND r.handling = 'escalated_to_supervisor' \
           AND (? = 0 OR r.state = 'open') \
         ORDER BY r.created_at, r.rowid"
    ))
    .bind(installation_id)
    .bind(supervisor_id)
    .bind(i64::from(only_open))
    .fetch_all(pool)
    .await?;
    records
        .into_iter()
        .map(|record| {
            Ok(CapacityQueueEntry {
                report: record.report.into_report()?,
                employee_name: record.employee_name,
                supervisor_name: record.supervisor_name,
            })
        })
        .collect()
}

/// Resolve um reporte aberto pelo caminho do proprietário.
///
/// A resolução é validada contra a classe do reporte (transitório
/// não fundamenta contratação; incapacidade não se encerra como
/// nova tentativa) e a transição `open` → `resolved` é imposta
/// também pelo trigger da migration 039. O evento de resolução na
/// trilha organizacional nasce na mesma transação.
pub async fn resolve_capacity_report(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    report_id: &str,
    resolution_code: &str,
    resolution_note: Option<&str>,
) -> Result<CapacityReport> {
    let mut tx = begin_owner_write_immediate(pool, installation_id, owner_id).await?;

    let current = fetch_report(&mut tx, installation_id, report_id).await?;
    if current.state != ReportState::Open {
        return Err(TinaError::Validation(
            "este reporte já foi resolvido".into(),
        ));
    }
    let resolution = validate_resolution(resolution_code, resolution_note, current.handling)?;

    let updated = sqlx::query(
        "UPDATE agent_capacity_reports \
         SET state = 'resolved', resolution_code = ?, resolution_note = ?, \
             resolved_by = 'owner', resolved_at = datetime('now') \
         WHERE id = ? AND installation_id = ? AND state = 'open'",
    )
    .bind(resolution.code.as_str())
    .bind(resolution.note.as_deref())
    .bind(report_id)
    .bind(installation_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(TinaError::Validation(
            "este reporte já foi resolvido".into(),
        ));
    }

    let resolved = fetch_report(&mut tx, installation_id, report_id).await?;
    commit_owner_write(tx, installation_id).await?;
    Ok(resolved)
}
