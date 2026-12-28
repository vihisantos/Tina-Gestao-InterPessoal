//! Tarefas programadas persistentes (issues #26 e #30, etapa núcleo).
//!
//! Agenda local do proprietário: tarefa única, diária ou semanal para a
//! Tina (`employee_id = None`) ou para um funcionário designado, com
//! histórico de execuções e claim atômico idempotente das vencidas.
//!
//! **Honestidade operacional:** nada executa com o app fechado ou o PC
//! desligado. A verificação de vencidas roda com o app aberto; uma
//! ocorrência vencida há mais que [`MISSED_GRACE_MINUTES`] minutos é
//! registrada como `skipped` com motivo, sem catch-up silencioso e sem
//! declarar execução que não houve. Ocorrência vencida dentro da
//! tolerância é reivindicada (`queued`) uma única vez, garantido pela
//! chave de idempotência `tarefa:horário previsto` e pela transação
//! `BEGIN IMMEDIATE` do claim.
//!
//! **Fuso:** horários são America/Sao_Paulo (UTC-3 fixo, sem horário de
//! verão desde 2019). `next_run_at`/`scheduled_for` guardam o instante
//! UTC em RFC 3339; a tela converte de volta para o fuso registrado.
//!
//! **Escopo desta etapa:** persistência, claim e histórico. O disparo
//! para o agente (criar conversa/execução do funcionário designado pelo
//! executor existente, respeitando aprovações) é o próximo passo e não
//! é simulado aqui: execução reivindicada fica `queued` aguardando
//! disparo, nunca `completed` sem trabalho real.

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Utc, Weekday};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::error::{Result, TinaError};

/// Tolerância, em minutos, para reivindicar uma ocorrência vencida com
/// o app aberto. Além disso ela é registrada como perdida (`skipped`).
pub const MISSED_GRACE_MINUTES: i64 = 30;

/// Fuso registrado das tarefas (único aceito nesta etapa).
pub const SCHEDULE_TIMEZONE: &str = "America/Sao_Paulo";

/// Deslocamento fixo de America/Sao_Paulo em relação ao UTC.
const SAO_PAULO_OFFSET_HOURS: i64 = -3;

/// Tipo de agendamento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleKind {
    /// Uma única vez, em instante informado.
    Once,
    /// Todo dia no horário informado.
    Daily,
    /// Toda semana no dia e horário informados.
    Weekly,
}

impl ScheduleKind {
    /// Valor persistido.
    pub fn as_str(&self) -> &'static str {
        match self {
            ScheduleKind::Once => "once",
            ScheduleKind::Daily => "daily",
            ScheduleKind::Weekly => "weekly",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "once" => Ok(ScheduleKind::Once),
            "daily" => Ok(ScheduleKind::Daily),
            "weekly" => Ok(ScheduleKind::Weekly),
            _ => Err(TinaError::Validation(
                "Tipo de agendamento inválido.".into(),
            )),
        }
    }
}

/// Pedido de criação já validado em forma (sem sessão: quem chama é o
/// caminho do proprietário em `TinaApp`).
#[derive(Debug, Clone)]
pub struct NewScheduledTask {
    /// Título curto.
    pub title: String,
    /// Instrução do que deve ser feito.
    pub instruction: String,
    /// Funcionário designado; `None` é a Tina.
    pub employee_id: Option<String>,
    /// Tipo de agendamento.
    pub kind: ScheduleKind,
    /// Instante da tarefa única (UTC), obrigatório em `Once`.
    pub run_at: Option<DateTime<Utc>>,
    /// Horário do dia `HH:MM` em America/Sao_Paulo (diária/semanal).
    pub time_of_day: Option<String>,
    /// Dia da semana 0=domingo..6=sábado (semanal).
    pub weekday: Option<i64>,
}

/// Tarefa programada persistida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledTask {
    /// ID.
    pub id: String,
    /// Funcionário designado; `None` é a Tina.
    pub employee_id: Option<String>,
    /// Nome do funcionário designado, quando houver.
    pub employee_name: Option<String>,
    /// Título.
    pub title: String,
    /// Instrução.
    pub instruction: String,
    /// Tipo de agendamento (`once`/`daily`/`weekly`).
    pub schedule_kind: String,
    /// Horário do dia `HH:MM` (diária/semanal).
    pub time_of_day: Option<String>,
    /// Dia da semana 0=domingo..6=sábado (semanal).
    pub weekday: Option<i64>,
    /// Fuso registrado.
    pub timezone: String,
    /// Estado (`active`/`paused`/`completed`/`removed`).
    pub state: String,
    /// Próxima ocorrência prevista (UTC RFC 3339).
    pub next_run_at: Option<String>,
    /// Última ocorrência reivindicada ou perdida (UTC RFC 3339).
    pub last_run_at: Option<String>,
    /// Criação (UTC RFC 3339).
    pub created_at: String,
    /// Última alteração (UTC RFC 3339).
    pub updated_at: String,
}

/// Execução (ou ocorrência perdida) registrada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledTaskRun {
    /// ID.
    pub id: String,
    /// Tarefa.
    pub task_id: String,
    /// Título da tarefa no momento da leitura.
    pub task_title: String,
    /// Horário previsto (UTC RFC 3339).
    pub scheduled_for: String,
    /// Estado (`queued`/`running`/`completed`/`failed`/`skipped`).
    pub status: String,
    /// Motivo, quando houver (perda, falha).
    pub reason: Option<String>,
    /// Quando foi reivindicada (UTC RFC 3339).
    pub claimed_at: Option<String>,
    /// Quando terminou (UTC RFC 3339).
    pub finished_at: Option<String>,
    /// Registro (UTC RFC 3339).
    pub created_at: String,
}

fn fmt_utc(instant: DateTime<Utc>) -> String {
    instant.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn parse_utc(value: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|parsed| parsed.with_timezone(&Utc))
        .map_err(|_| TinaError::Validation("Horário inválido.".into()))
}

/// Converte data+horário de America/Sao_Paulo para o instante UTC.
fn sao_paulo_to_utc(date: NaiveDate, time: NaiveTime) -> DateTime<Utc> {
    let naive = date.and_time(time) - Duration::hours(SAO_PAULO_OFFSET_HOURS);
    Utc.from_utc_datetime(&naive)
}

/// Data/horário de parede em America/Sao_Paulo para um instante UTC.
fn utc_to_sao_paulo(instant: DateTime<Utc>) -> (NaiveDate, NaiveTime) {
    let local = instant + Duration::hours(SAO_PAULO_OFFSET_HOURS);
    (local.date_naive(), local.time())
}

fn parse_time_of_day(value: &str) -> Result<NaiveTime> {
    NaiveTime::parse_from_str(value, "%H:%M")
        .map_err(|_| TinaError::Validation("Horário inválido. Use o formato HH:MM.".into()))
}

/// Próxima ocorrência estritamente depois de `after`, para agendamentos
/// recorrentes. `None` para tarefa única já vencida/reivindicada.
fn next_occurrence(
    kind: ScheduleKind,
    time_of_day: Option<NaiveTime>,
    weekday: Option<i64>,
    after: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let time = time_of_day?;
    let (today, _) = utc_to_sao_paulo(after);
    match kind {
        ScheduleKind::Once => None,
        ScheduleKind::Daily => {
            let candidate = sao_paulo_to_utc(today, time);
            if candidate > after {
                Some(candidate)
            } else {
                Some(sao_paulo_to_utc(today + Duration::days(1), time))
            }
        }
        ScheduleKind::Weekly => {
            let target = weekday?;
            // Weekday do chrono: seg=0..dom=6; nosso registro: dom=0..sáb=6.
            let target_chrono = (target + 6) % 7;
            for offset in 0..=7 {
                let date = today + Duration::days(offset);
                if date.weekday().num_days_from_monday() as i64 != target_chrono {
                    continue;
                }
                let candidate = sao_paulo_to_utc(date, time);
                if candidate > after {
                    return Some(candidate);
                }
            }
            None
        }
    }
}

/// Valida o pedido e calcula a primeira ocorrência.
fn validate_new_task(input: &NewScheduledTask, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
    let title = input.title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(TinaError::Validation(
            "Dê um título de até 120 caracteres para a tarefa.".into(),
        ));
    }
    let instruction = input.instruction.trim();
    if instruction.is_empty() || instruction.chars().count() > 2000 {
        return Err(TinaError::Validation(
            "Descreva a instrução da tarefa (até 2000 caracteres).".into(),
        ));
    }
    match input.kind {
        ScheduleKind::Once => {
            let run_at = input.run_at.ok_or_else(|| {
                TinaError::Validation("Informe a data e o horário da tarefa.".into())
            })?;
            if run_at <= now {
                return Err(TinaError::Validation(
                    "O horário da tarefa única precisa estar no futuro.".into(),
                ));
            }
            Ok(run_at)
        }
        ScheduleKind::Daily | ScheduleKind::Weekly => {
            let time_raw = input
                .time_of_day
                .as_deref()
                .ok_or_else(|| TinaError::Validation("Informe o horário do dia (HH:MM).".into()))?;
            let time = parse_time_of_day(time_raw)?;
            if input.kind == ScheduleKind::Weekly {
                match input.weekday {
                    Some(day) if (0..=6).contains(&day) => {}
                    _ => {
                        return Err(TinaError::Validation(
                            "Escolha o dia da semana da tarefa.".into(),
                        ))
                    }
                }
            }
            next_occurrence(input.kind, Some(time), input.weekday, now).ok_or_else(|| {
                TinaError::Validation("Não foi possível calcular a próxima ocorrência.".into())
            })
        }
    }
}

const TASK_COLUMNS: &str = "t.id, t.employee_id, e.name AS employee_name, t.title, \
    t.instruction, t.schedule_kind, t.time_of_day, t.weekday, t.timezone, \
    t.state, t.next_run_at, t.last_run_at, t.created_at, t.updated_at";

fn task_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<ScheduledTask> {
    Ok(ScheduledTask {
        id: row.try_get("id")?,
        employee_id: row.try_get("employee_id")?,
        employee_name: row.try_get("employee_name")?,
        title: row.try_get("title")?,
        instruction: row.try_get("instruction")?,
        schedule_kind: row.try_get("schedule_kind")?,
        time_of_day: row.try_get("time_of_day")?,
        weekday: row.try_get("weekday")?,
        timezone: row.try_get("timezone")?,
        state: row.try_get("state")?,
        next_run_at: row.try_get("next_run_at")?,
        last_run_at: row.try_get("last_run_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn fetch_task(
    pool: &SqlitePool,
    installation_id: &str,
    task_id: &str,
) -> Result<Option<ScheduledTask>> {
    let row = sqlx::query(&format!(
        "SELECT {TASK_COLUMNS} FROM scheduled_tasks t \
         LEFT JOIN employees e ON e.id = t.employee_id \
         WHERE t.installation_id = ? AND t.id = ?"
    ))
    .bind(installation_id)
    .bind(task_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(task_from_row).transpose()
}

/// Cria a tarefa. Funcionário designado precisa existir, estar ativo e
/// pertencer à instalação (a trigger da migration 046 impõe o mesmo).
pub async fn create_scheduled_task(
    pool: &SqlitePool,
    installation_id: &str,
    input: &NewScheduledTask,
    now: DateTime<Utc>,
) -> Result<ScheduledTask> {
    let next_run = validate_new_task(input, now)?;
    if let Some(employee_id) = &input.employee_id {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE e.id = ? AND e.is_active = 1 AND c.installation_id = ?",
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(pool)
        .await?;
        if found.is_none() {
            return Err(TinaError::Validation(
                "Funcionário designado não encontrado ou inativo nesta instalação.".into(),
            ));
        }
    }
    let id = Uuid::new_v4().to_string();
    let now_text = fmt_utc(now);
    sqlx::query(
        "INSERT INTO scheduled_tasks \
         (id, installation_id, employee_id, title, instruction, schedule_kind, \
          time_of_day, weekday, timezone, state, next_run_at, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'active', ?, ?, ?)",
    )
    .bind(&id)
    .bind(installation_id)
    .bind(&input.employee_id)
    .bind(input.title.trim())
    .bind(input.instruction.trim())
    .bind(input.kind.as_str())
    .bind(match input.kind {
        ScheduleKind::Once => None,
        _ => input.time_of_day.as_deref(),
    })
    .bind(match input.kind {
        ScheduleKind::Weekly => input.weekday,
        _ => None,
    })
    .bind(SCHEDULE_TIMEZONE)
    .bind(fmt_utc(next_run))
    .bind(&now_text)
    .bind(&now_text)
    .execute(pool)
    .await?;
    fetch_task(pool, installation_id, &id)
        .await?
        .ok_or_else(|| TinaError::Other("tarefa recém-criada não encontrada".into()))
}

/// Lista as tarefas não removidas, próximas ocorrências primeiro.
pub async fn list_scheduled_tasks(
    pool: &SqlitePool,
    installation_id: &str,
) -> Result<Vec<ScheduledTask>> {
    let rows = sqlx::query(&format!(
        "SELECT {TASK_COLUMNS} FROM scheduled_tasks t \
         LEFT JOIN employees e ON e.id = t.employee_id \
         WHERE t.installation_id = ? AND t.state <> 'removed' \
         ORDER BY (t.next_run_at IS NULL), t.next_run_at, t.created_at"
    ))
    .bind(installation_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(task_from_row).collect()
}

/// Pausa uma tarefa ativa. Pausada nunca é reivindicada.
pub async fn pause_scheduled_task(
    pool: &SqlitePool,
    installation_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<ScheduledTask> {
    let updated = sqlx::query(
        "UPDATE scheduled_tasks SET state = 'paused', updated_at = ? \
         WHERE installation_id = ? AND id = ? AND state = 'active'",
    )
    .bind(fmt_utc(now))
    .bind(installation_id)
    .bind(task_id)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(TinaError::Validation(
            "Só uma tarefa ativa pode ser pausada.".into(),
        ));
    }
    fetch_task(pool, installation_id, task_id)
        .await?
        .ok_or_else(|| TinaError::Validation("Tarefa não encontrada.".into()))
}

/// Retoma uma tarefa pausada recalculando a próxima ocorrência a partir
/// de agora: ocorrências do período pausado não são recuperadas.
pub async fn resume_scheduled_task(
    pool: &SqlitePool,
    installation_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<ScheduledTask> {
    let task = fetch_task(pool, installation_id, task_id)
        .await?
        .ok_or_else(|| TinaError::Validation("Tarefa não encontrada.".into()))?;
    if task.state != "paused" {
        return Err(TinaError::Validation(
            "Só uma tarefa pausada pode ser retomada.".into(),
        ));
    }
    let kind = ScheduleKind::parse(&task.schedule_kind)?;
    let next_run = match kind {
        ScheduleKind::Once => {
            let scheduled = task
                .next_run_at
                .as_deref()
                .map(parse_utc)
                .transpose()?
                .ok_or_else(|| TinaError::Validation("Tarefa sem horário previsto.".into()))?;
            if scheduled <= now {
                return Err(TinaError::Validation(
                    "O horário desta tarefa única já passou enquanto ela estava pausada. \
                     Crie uma nova tarefa com horário futuro."
                        .into(),
                ));
            }
            scheduled
        }
        _ => {
            let time = task
                .time_of_day
                .as_deref()
                .map(parse_time_of_day)
                .transpose()?;
            next_occurrence(kind, time, task.weekday, now).ok_or_else(|| {
                TinaError::Validation("Não foi possível calcular a próxima ocorrência.".into())
            })?
        }
    };
    let updated = sqlx::query(
        "UPDATE scheduled_tasks SET state = 'active', next_run_at = ?, updated_at = ? \
         WHERE installation_id = ? AND id = ? AND state = 'paused'",
    )
    .bind(fmt_utc(next_run))
    .bind(fmt_utc(now))
    .bind(installation_id)
    .bind(task_id)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(TinaError::Validation(
            "Só uma tarefa pausada pode ser retomada.".into(),
        ));
    }
    fetch_task(pool, installation_id, task_id)
        .await?
        .ok_or_else(|| TinaError::Validation("Tarefa não encontrada.".into()))
}

/// Remove logicamente: sai da lista, histórico permanece auditável.
pub async fn remove_scheduled_task(
    pool: &SqlitePool,
    installation_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let updated = sqlx::query(
        "UPDATE scheduled_tasks SET state = 'removed', next_run_at = NULL, updated_at = ? \
         WHERE installation_id = ? AND id = ? AND state <> 'removed'",
    )
    .bind(fmt_utc(now))
    .bind(installation_id)
    .bind(task_id)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(TinaError::Validation("Tarefa não encontrada.".into()));
    }
    Ok(())
}

/// Histórico de execuções, mais recentes primeiro. Com `task_id`,
/// filtra a tarefa; sem ele, o histórico geral da instalação.
pub async fn list_scheduled_task_runs(
    pool: &SqlitePool,
    installation_id: &str,
    task_id: Option<&str>,
    limit: i64,
) -> Result<Vec<ScheduledTaskRun>> {
    let limit = limit.clamp(1, 200);
    let rows = sqlx::query(
        "SELECT r.id, r.task_id, t.title AS task_title, r.scheduled_for, \
                r.status, r.reason, r.claimed_at, r.finished_at, r.created_at \
         FROM scheduled_task_runs r \
         JOIN scheduled_tasks t ON t.id = r.task_id \
         WHERE r.installation_id = ? AND (? IS NULL OR r.task_id = ?) \
         ORDER BY r.scheduled_for DESC, r.created_at DESC LIMIT ?",
    )
    .bind(installation_id)
    .bind(task_id)
    .bind(task_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ScheduledTaskRun {
                id: row.try_get("id")?,
                task_id: row.try_get("task_id")?,
                task_title: row.try_get("task_title")?,
                scheduled_for: row.try_get("scheduled_for")?,
                status: row.try_get("status")?,
                reason: row.try_get("reason")?,
                claimed_at: row.try_get("claimed_at")?,
                finished_at: row.try_get("finished_at")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect()
}

/// Resultado de uma verificação de vencidas com o app aberto.
#[derive(Debug, Default)]
pub struct ClaimOutcome {
    /// Ocorrências reivindicadas nesta verificação (`queued`).
    pub claimed: Vec<ScheduledTaskRun>,
    /// Ocorrências registradas como perdidas nesta verificação.
    pub skipped: Vec<ScheduledTaskRun>,
}

/// Reivindica atomicamente as ocorrências vencidas das tarefas ativas.
///
/// Para cada tarefa ativa com `next_run_at <= now`:
/// - vencida além da tolerância: registra `skipped` com motivo e
///   avança para a próxima ocorrência futura (sem catch-up);
/// - vencida dentro da tolerância: insere a execução `queued` com a
///   chave de idempotência da ocorrência e avança o agendamento
///   (tarefa única vira `completed`).
///
/// Tudo numa transação `BEGIN IMMEDIATE`: verificações concorrentes ou
/// repetidas nunca geram duas execuções para o mesmo horário previsto
/// (a chave única é a segunda trava).
pub async fn claim_due_scheduled_tasks(
    pool: &SqlitePool,
    installation_id: &str,
    now: DateTime<Utc>,
) -> Result<ClaimOutcome> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let due = sqlx::query(
        "SELECT id, schedule_kind, time_of_day, weekday, next_run_at \
         FROM scheduled_tasks \
         WHERE installation_id = ? AND state = 'active' \
           AND next_run_at IS NOT NULL AND next_run_at <= ? \
         ORDER BY next_run_at",
    )
    .bind(installation_id)
    .bind(fmt_utc(now))
    .fetch_all(&mut *tx)
    .await?;

    let mut outcome = ClaimOutcome::default();
    let grace = Duration::minutes(MISSED_GRACE_MINUTES);
    for row in &due {
        let task_id: String = row.try_get("id")?;
        let kind = ScheduleKind::parse(&row.try_get::<String, _>("schedule_kind")?)?;
        let time = row
            .try_get::<Option<String>, _>("time_of_day")?
            .as_deref()
            .map(parse_time_of_day)
            .transpose()?;
        let weekday: Option<i64> = row.try_get("weekday")?;
        let mut scheduled = parse_utc(&row.try_get::<String, _>("next_run_at")?)?;

        // Ocorrências perdidas além da tolerância viram `skipped`, uma
        // por horário previsto, até alcançar a janela reivindicável.
        // Teto de segurança contra relógio muito adiantado.
        let mut guard = 0;
        while scheduled + grace < now && guard < 1000 {
            guard += 1;
            if let Some(run) = insert_run(
                &mut tx,
                installation_id,
                &task_id,
                scheduled,
                "skipped",
                Some(
                    "Horário perdido: a Tina estava fechada ou o PC desligado. \
                     Nada foi executado.",
                ),
                None,
                now,
            )
            .await?
            {
                outcome.skipped.push(run);
            }
            match next_occurrence(kind, time, weekday, scheduled) {
                Some(next) => scheduled = next,
                None => break,
            }
        }

        if scheduled <= now && scheduled + grace >= now {
            if let Some(run) = insert_run(
                &mut tx,
                installation_id,
                &task_id,
                scheduled,
                "queued",
                None,
                Some(now),
                now,
            )
            .await?
            {
                outcome.claimed.push(run);
            }
            match next_occurrence(kind, time, weekday, scheduled) {
                Some(next) => {
                    sqlx::query(
                        "UPDATE scheduled_tasks \
                         SET next_run_at = ?, last_run_at = ?, updated_at = ? \
                         WHERE id = ? AND state = 'active'",
                    )
                    .bind(fmt_utc(next))
                    .bind(fmt_utc(scheduled))
                    .bind(fmt_utc(now))
                    .bind(&task_id)
                    .execute(&mut *tx)
                    .await?;
                }
                None => {
                    sqlx::query(
                        "UPDATE scheduled_tasks \
                         SET state = 'completed', next_run_at = NULL, \
                             last_run_at = ?, updated_at = ? \
                         WHERE id = ? AND state = 'active'",
                    )
                    .bind(fmt_utc(scheduled))
                    .bind(fmt_utc(now))
                    .bind(&task_id)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        } else if scheduled > now {
            // Só houve perdas: avança para a próxima ocorrência futura.
            sqlx::query(
                "UPDATE scheduled_tasks SET next_run_at = ?, updated_at = ? \
                 WHERE id = ? AND state = 'active'",
            )
            .bind(fmt_utc(scheduled))
            .bind(fmt_utc(now))
            .bind(&task_id)
            .execute(&mut *tx)
            .await?;
        } else if kind == ScheduleKind::Once {
            // Tarefa única perdida além da tolerância: encerra sem
            // declarar execução.
            sqlx::query(
                "UPDATE scheduled_tasks \
                 SET state = 'completed', next_run_at = NULL, \
                     last_run_at = ?, updated_at = ? \
                 WHERE id = ? AND state = 'active'",
            )
            .bind(fmt_utc(scheduled))
            .bind(fmt_utc(now))
            .bind(&task_id)
            .execute(&mut *tx)
            .await?;
        } else {
            // Recorrente que bateu o teto de perdas por verificação:
            // continua ativa com `next_run_at` no ponto alcançado,
            // para a próxima verificação seguir registrando as
            // perdas. Recorrente nunca encerra por guard.
            sqlx::query(
                "UPDATE scheduled_tasks SET next_run_at = ?, updated_at = ? \
                 WHERE id = ? AND state = 'active'",
            )
            .bind(fmt_utc(scheduled))
            .bind(fmt_utc(now))
            .bind(&task_id)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(outcome)
}

/// Insere a execução da ocorrência; `Ok(None)` quando a chave de
/// idempotência já existia (claim repetido/concorrente).
#[allow(clippy::too_many_arguments)]
async fn insert_run(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    installation_id: &str,
    task_id: &str,
    scheduled_for: DateTime<Utc>,
    status: &str,
    reason: Option<&str>,
    claimed_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<Option<ScheduledTaskRun>> {
    let scheduled_text = fmt_utc(scheduled_for);
    let id = Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO scheduled_task_runs \
         (id, task_id, installation_id, scheduled_for, idempotency_key, \
          status, reason, claimed_at, finished_at, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(idempotency_key) DO NOTHING",
    )
    .bind(&id)
    .bind(task_id)
    .bind(installation_id)
    .bind(&scheduled_text)
    .bind(format!("{task_id}:{scheduled_text}"))
    .bind(status)
    .bind(reason)
    .bind(claimed_at.map(fmt_utc))
    .bind(if status == "skipped" {
        Some(fmt_utc(now))
    } else {
        None
    })
    .bind(fmt_utc(now))
    .execute(&mut **tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Ok(None);
    }
    let title: String = sqlx::query_scalar("SELECT title FROM scheduled_tasks WHERE id = ?")
        .bind(task_id)
        .fetch_one(&mut **tx)
        .await?;
    Ok(Some(ScheduledTaskRun {
        id,
        task_id: task_id.to_string(),
        task_title: title,
        scheduled_for: scheduled_text,
        status: status.to_string(),
        reason: reason.map(str::to_string),
        claimed_at: claimed_at.map(fmt_utc),
        finished_at: if status == "skipped" {
            Some(fmt_utc(now))
        } else {
            None
        },
        created_at: fmt_utc(now),
    }))
}

/// Dia da semana de uma data (domingo=0..sábado=6), para a tela e testes.
pub fn weekday_number(date: NaiveDate) -> i64 {
    match date.weekday() {
        Weekday::Sun => 0,
        Weekday::Mon => 1,
        Weekday::Tue => 2,
        Weekday::Wed => 3,
        Weekday::Thu => 4,
        Weekday::Fri => 5,
        Weekday::Sat => 6,
    }
}
