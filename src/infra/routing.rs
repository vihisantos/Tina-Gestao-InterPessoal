//! Consulta de rota de demanda (issue #34), somente leitura.
//!
//! Integra o que existe, sem migration nem estrutura nova: aptidão
//! é habilidade publicada vinculada (`skill_assignments`, migration
//! 022) + cadeia organizacional ativa (funcionário, cargo,
//! departamento e empresa) + estado operacional que permite
//! execução (último evento de `employee_operational_events`,
//! migration 031; sem evento, o derivado cadastral da #61). A
//! carga de desempate conta as delegações controladas não finais
//! (migration 041) em que o funcionário é o delegado.
//!
//! Isolamento: empresa resolvida dentro da instalação; habilidade,
//! funcionário e carga só daquela empresa. Funcionário de outra
//! empresa (ou de outra instalação) nunca aparece, e habilidade de
//! outra empresa não conta como publicada aqui. A consulta não
//! cria delegação, não muda estado e não grava nada.
//!
//! Limite nomeado deste recorte: competência é só a habilidade
//! publicada vinculada — não há sinal de competência fora da
//! biblioteca (#39) no schema, então cargo/departamento sozinhos
//! não tornam ninguém apto para uma habilidade que ele não tem
//! vinculada. Criação dinâmica de estrutura, desligamento e o
//! restante da #34 seguem fora daqui.

use std::collections::HashMap;

use sqlx::SqlitePool;

use crate::core::operational_state::OperationalState;
use crate::core::routing::{
    order_candidates, validate_optional_department_id, validate_required_skill_ids, MatchedSkill,
    RouteCandidate, RouteOutcome,
};
use crate::error::{Result, TinaError};

#[derive(sqlx::FromRow)]
struct EmployeeRow {
    employee_id: String,
    employee_name: String,
    employee_status: String,
    position_id: String,
    position_name: String,
    position_status: String,
    department_id: String,
    department_name: String,
    department_status: String,
    supervisor_id: Option<String>,
    supervisor_name: Option<String>,
    operational_state: Option<String>,
    open_delegations: i64,
}

#[derive(sqlx::FromRow)]
struct MatchedSkillRow {
    employee_id: String,
    skill_id: String,
    name: String,
    version: i64,
}

fn outcome(
    company_id: &str,
    department_id: Option<String>,
    required_skill_ids: Vec<String>,
    candidates: Vec<RouteCandidate>,
    no_candidate_reason: Option<String>,
) -> RouteOutcome {
    let recommended_employee_id = candidates.first().map(|first| first.employee_id.clone());
    RouteOutcome {
        company_id: company_id.to_string(),
        department_id,
        required_skill_ids,
        candidates,
        recommended_employee_id,
        no_candidate_reason,
    }
}

/// Consulta quem pode receber uma demanda com as habilidades
/// requeridas nesta empresa (e departamento, quando filtrado).
///
/// Empresa fora da instalação é a mesma recusa sanitizada das
/// demais leituras do proprietário; departamento fora da empresa
/// também. Os demais casos sem apto voltam como resultado
/// explícito de "sem candidato", com o motivo — nunca como erro
/// nem como lista vazia muda.
pub async fn route_demand(
    pool: &SqlitePool,
    installation_id: &str,
    company_id: &str,
    department_id: Option<&str>,
    required_skill_ids: &[String],
) -> Result<RouteOutcome> {
    let required_skill_ids = validate_required_skill_ids(required_skill_ids)?;
    let department_id = validate_optional_department_id(department_id)?;

    let company_status: Option<String> =
        sqlx::query_scalar("SELECT status FROM companies WHERE id = ? AND installation_id = ?")
            .bind(company_id)
            .bind(installation_id)
            .fetch_optional(pool)
            .await?;
    let Some(company_status) = company_status else {
        return Err(TinaError::Unauthorized("empresa fora da instalação".into()));
    };
    if company_status != "active" {
        return Ok(outcome(
            company_id,
            department_id,
            required_skill_ids,
            Vec::new(),
            Some(
                "sem candidato: a empresa não está ativa, então ninguém dela pode receber a demanda agora"
                    .into(),
            ),
        ));
    }

    if let Some(department) = &department_id {
        let department_status: Option<String> =
            sqlx::query_scalar("SELECT status FROM departments WHERE id = ? AND company_id = ?")
                .bind(department)
                .bind(company_id)
                .fetch_optional(pool)
                .await?;
        let Some(department_status) = department_status else {
            return Err(TinaError::Validation(
                "departamento não localizado nesta empresa".into(),
            ));
        };
        if department_status != "active" {
            return Ok(outcome(
                company_id,
                department_id,
                required_skill_ids,
                Vec::new(),
                Some(
                    "sem candidato: o departamento filtrado não está ativo, então ninguém dele pode receber a demanda agora"
                        .into(),
                ),
            ));
        }
    }

    // Habilidade requerida precisa existir publicada nesta empresa;
    // id de outra empresa/instalação ou só em rascunho não conta, e
    // o motivo não nomeia o que existe fora daqui.
    for skill_id in &required_skill_ids {
        let published: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM skills s \
             JOIN skill_versions v ON v.skill_id = s.id AND v.status = 'published' \
             WHERE s.id = ? AND s.company_id = ?",
        )
        .bind(skill_id)
        .bind(company_id)
        .fetch_one(pool)
        .await?;
        if published == 0 {
            return Ok(outcome(
                company_id,
                department_id,
                required_skill_ids,
                Vec::new(),
                Some(
                    "sem candidato: uma ou mais habilidades requeridas não estão publicadas nesta empresa"
                        .into(),
                ),
            ));
        }
    }

    let employees: Vec<EmployeeRow> = sqlx::query_as(
        "SELECT e.id AS employee_id, e.name AS employee_name, \
                e.status AS employee_status, \
                p.id AS position_id, p.name AS position_name, \
                p.status AS position_status, \
                d.id AS department_id, d.name AS department_name, \
                d.status AS department_status, \
                sup.id AS supervisor_id, sup.name AS supervisor_name, \
                (SELECT ev.new_state FROM employee_operational_events ev \
                  WHERE ev.employee_id = e.id \
                  ORDER BY ev.rowid DESC LIMIT 1) AS operational_state, \
                (SELECT COUNT(*) FROM delegations del \
                  WHERE del.delegado_id = e.id \
                    AND del.installation_id = ? AND del.company_id = ? \
                    AND del.controlled_state IN \
                        ('proposed', 'awaiting_approval', 'executing', 'awaiting')) \
                    AS open_delegations \
         FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         LEFT JOIN employees sup ON sup.id = e.supervisor_id \
           AND EXISTS (SELECT 1 FROM positions sp \
                       JOIN departments sd ON sd.id = sp.department_id \
                       WHERE sp.id = sup.position_id AND sd.company_id = c.id) \
         WHERE d.company_id = ? AND c.installation_id = ? \
           AND (? IS NULL OR d.id = ?) \
         ORDER BY e.name, e.id",
    )
    .bind(installation_id)
    .bind(company_id)
    .bind(company_id)
    .bind(installation_id)
    .bind(&department_id)
    .bind(&department_id)
    .fetch_all(pool)
    .await?;

    // Vínculos publicados das habilidades requeridas, só desta
    // empresa. Funcionário com a cadeia inativa entra aqui para o
    // motivo de "sem candidato" nomear o impedimento real; a
    // aptidão abaixo continua exigindo a cadeia ativa inteira.
    let placeholders = required_skill_ids
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(", ");
    let matched_sql = format!(
        "SELECT a.employee_id, a.skill_id, s.name, a.version \
         FROM skill_assignments a \
         JOIN skill_versions v ON v.skill_id = a.skill_id AND v.version = a.version \
           AND v.status = 'published' \
         JOIN skills s ON s.id = a.skill_id AND s.company_id = ? \
         JOIN employees e ON e.id = a.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         WHERE d.company_id = ? AND a.skill_id IN ({placeholders}) \
         ORDER BY a.employee_id, a.skill_id"
    );
    let mut matched_query = sqlx::query_as::<_, MatchedSkillRow>(&matched_sql)
        .bind(company_id)
        .bind(company_id);
    for skill_id in &required_skill_ids {
        matched_query = matched_query.bind(skill_id);
    }
    let matched_rows = matched_query.fetch_all(pool).await?;
    let mut matched_by_employee: HashMap<String, HashMap<String, MatchedSkill>> = HashMap::new();
    for row in matched_rows {
        matched_by_employee
            .entry(row.employee_id)
            .or_default()
            .insert(
                row.skill_id.clone(),
                MatchedSkill {
                    skill_id: row.skill_id,
                    name: row.name,
                    version: row.version,
                },
            );
    }

    let mut candidates: Vec<RouteCandidate> = Vec::new();
    let mut anyone_with_all_skills = false;
    // Causas de impedimento de quem tem todas as habilidades, em
    // ordem fixa para o motivo ser determinístico.
    let mut impediments: Vec<&'static str> = Vec::new();
    let mut note_impediment = |label: &'static str| {
        if !impediments.contains(&label) {
            impediments.push(label);
        }
    };

    for employee in employees {
        let matched = matched_by_employee
            .get(&employee.employee_id)
            .cloned()
            .unwrap_or_default();
        if !required_skill_ids
            .iter()
            .all(|skill_id| matched.contains_key(skill_id))
        {
            continue;
        }
        anyone_with_all_skills = true;

        let operational_state = employee
            .operational_state
            .as_deref()
            .and_then(OperationalState::from_db)
            .unwrap_or(if employee.employee_status == "active" {
                OperationalState::Available
            } else {
                OperationalState::Terminated
            });

        let mut apt = true;
        if employee.employee_status != "active" {
            note_impediment("funcionário inativo");
            apt = false;
        }
        if employee.position_status != "active" {
            note_impediment("cargo inativo");
            apt = false;
        }
        if employee.department_status != "active" {
            note_impediment("departamento inativo");
            apt = false;
        }
        if !operational_state.allows_execution() {
            note_impediment("estado operacional impeditivo");
            apt = false;
        }
        if !apt {
            continue;
        }

        candidates.push(RouteCandidate {
            matched_skills: required_skill_ids
                .iter()
                .filter_map(|skill_id| matched.get(skill_id).cloned())
                .collect(),
            employee_id: employee.employee_id,
            employee_name: employee.employee_name,
            position_id: employee.position_id,
            position_name: employee.position_name,
            department_id: employee.department_id,
            department_name: employee.department_name,
            supervisor_id: employee.supervisor_id,
            supervisor_name: employee.supervisor_name,
            operational_state,
            open_delegations: employee.open_delegations,
        });
    }

    if candidates.is_empty() {
        let reason = if anyone_with_all_skills {
            format!(
                "sem candidato: há funcionário com todas as habilidades requeridas, \
                 mas nenhum está apto agora ({})",
                impediments.join(", ")
            )
        } else if department_id.is_some() {
            "sem candidato: nenhum funcionário deste departamento tem todas as \
             habilidades requeridas publicadas e vinculadas"
                .into()
        } else {
            "sem candidato: nenhum funcionário desta empresa tem todas as \
             habilidades requeridas publicadas e vinculadas"
                .into()
        };
        return Ok(outcome(
            company_id,
            department_id,
            required_skill_ids,
            Vec::new(),
            Some(reason),
        ));
    }

    order_candidates(&mut candidates);
    Ok(outcome(
        company_id,
        department_id,
        required_skill_ids,
        candidates,
        None,
    ))
}
