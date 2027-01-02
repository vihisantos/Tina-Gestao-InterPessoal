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
//! `BEGIN IMMEDIATE` do claim. A mesma tolerância vale para a
//! ocorrência já reivindicada: `queued` que aguardou além dela (app
//! fechado entre o claim e o disparo, ou conversa ocupada adiando)
//! vira `skipped` com motivo no disparo, em vez de executar instrução
//! velha muito depois do horário.
//!
//! **Fuso:** horários são America/Sao_Paulo (UTC-3 fixo, sem horário de
//! verão desde 2019). `next_run_at`/`scheduled_for` guardam o instante
//! UTC em RFC 3339; a tela converte de volta para o fuso registrado.
//!
//! **Disparo:** a ocorrência `queued` é despachada pelo caminho real
//! existente (chat da Tina ou executor auditado do funcionário, em
//! `TinaApp::owner_dispatch_due_scheduled_tasks`), respeitando
//! aprovações e permissões como qualquer conversa manual. Aqui ficam
//! as transições atômicas do histórico: `queued` → `running` →
//! `completed`/`failed`, ou `skipped` quando o funcionário designado
//! não está mais ativo no escopo no momento do disparo. Nada é
//! declarado `completed` sem trabalho real.

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Utc, Weekday};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::error::{Result, TinaError};
use crate::infra::audit::{begin_owner_write, commit_owner_write, record_owner_success_event};

/// Tolerância, em minutos, para reivindicar uma ocorrência vencida com
/// o app aberto. Além disso ela é registrada como perdida (`skipped`).
pub const MISSED_GRACE_MINUTES: i64 = 30;

/// Fuso registrado das tarefas (único aceito nesta etapa).
pub const SCHEDULE_TIMEZONE: &str = "America/Sao_Paulo";

/// Limite de caracteres do título. É o mesmo teto de título de
/// conversa do chat (`infra::chat`, 120 caracteres), porque o título
/// vira nome da conversa no disparo.
pub const MAX_SCHEDULED_TASK_TITLE_CHARS: usize = 120;

/// Limite de caracteres da instrução. É o mesmo teto de tarefa da
/// delegação (`core::delegation::MAX_TASK_CHARS`, 2000 caracteres) e
/// o `maxlength` que a tela já declara.
pub const MAX_SCHEDULED_TASK_INSTRUCTION_CHARS: usize = 2000;

/// Monta a mensagem que o disparo entrega ao chat da Tina ou do
/// funcionário. Validação na criação e disparo usam esta mesma
/// montagem, para a conta de tamanho nunca divergir do que executa.
pub fn scheduled_task_prompt(title: &str, instruction: &str) -> String {
    format!("[Tarefa programada: {title}]\n\n{instruction}")
}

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
    /// Estado (`queued`/`running`/`completed`/`failed`/`skipped`/`cancelled`).
    pub status: String,
    /// Motivo, quando houver (perda, falha).
    pub reason: Option<String>,
    /// Quando foi reivindicada (UTC RFC 3339).
    pub claimed_at: Option<String>,
    /// Quando o disparo realmente começou (UTC RFC 3339).
    pub started_at: Option<String>,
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
    if title.is_empty() || title.chars().count() > MAX_SCHEDULED_TASK_TITLE_CHARS {
        return Err(TinaError::Validation(format!(
            "Dê um título de até {MAX_SCHEDULED_TASK_TITLE_CHARS} caracteres para a tarefa."
        )));
    }
    let instruction = input.instruction.trim();
    if instruction.is_empty() || instruction.chars().count() > MAX_SCHEDULED_TASK_INSTRUCTION_CHARS
    {
        return Err(TinaError::Validation(format!(
            "Descreva a instrução da tarefa (até {MAX_SCHEDULED_TASK_INSTRUCTION_CHARS} caracteres)."
        )));
    }
    // Os tetos em caracteres não bastam: texto multibyte dentro deles
    // pode estourar o limite de bytes da mensagem do chat que executa
    // a tarefa (Tina e funcionário usam o mesmo
    // `MAX_USER_MESSAGE_BYTES`), e aí a tarefa só falharia no disparo.
    // Recusar na criação, com a mesma montagem do disparo, garante
    // que toda tarefa aceita cabe na mensagem que será entregue.
    if scheduled_task_prompt(title, instruction).len() > crate::infra::chat::MAX_USER_MESSAGE_BYTES
    {
        return Err(TinaError::Validation(
            "Título e instrução juntos são longos demais para a conversa que executa \
             a tarefa. Encurte a instrução e tente de novo."
                .into(),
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

/// Empresa do funcionário designado, para escopar o evento de
/// auditoria; `None` quando a tarefa é da Tina (sem funcionário).
async fn task_company_id(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    installation_id: &str,
    task_id: &str,
) -> Result<Option<String>> {
    let company_id: Option<Option<String>> = sqlx::query_scalar(
        "SELECT c.id FROM scheduled_tasks t \
         LEFT JOIN employees e ON e.id = t.employee_id \
         LEFT JOIN positions p ON p.id = e.position_id \
         LEFT JOIN departments d ON d.id = p.department_id \
         LEFT JOIN companies c ON c.id = d.company_id \
         WHERE t.installation_id = ? AND t.id = ?",
    )
    .bind(installation_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(company_id.flatten())
}

/// Evento organizacional de alteração da agenda, na mesma transação da
/// escrita. Metadados mínimos: tipo de agendamento e funcionário
/// designado — nunca título nem instrução, que podem ser sensíveis.
async fn audit_scheduled_task_write(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    installation_id: &str,
    owner_id: &str,
    task_id: &str,
    action: &str,
    schedule_kind: &str,
    employee_id: Option<&str>,
) -> Result<()> {
    let company_id = task_company_id(tx, installation_id, task_id).await?;
    let metadata = serde_json::json!({
        "schedule_kind": schedule_kind,
        "employee_id": employee_id,
    });
    record_owner_success_event(
        tx,
        installation_id,
        company_id.as_deref(),
        "scheduled_task",
        task_id,
        action,
        owner_id,
        &metadata.to_string(),
    )
    .await
}

/// Cria a tarefa. Funcionário designado precisa existir, estar ativo e
/// pertencer à instalação (a trigger da migration 046 impõe o mesmo).
/// A criação e o evento organizacional de sucesso pousam na mesma
/// transação, com autoria do proprietário validada contra a instalação.
pub async fn create_scheduled_task(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    input: &NewScheduledTask,
    now: DateTime<Utc>,
) -> Result<ScheduledTask> {
    let next_run = validate_new_task(input, now)?;
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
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
        .fetch_optional(&mut *tx)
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
    .execute(&mut *tx)
    .await?;
    audit_scheduled_task_write(
        &mut tx,
        installation_id,
        owner_id,
        &id,
        "scheduled_task_create",
        input.kind.as_str(),
        input.employee_id.as_deref(),
    )
    .await?;
    commit_owner_write(tx, installation_id).await?;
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

/// Pausa uma tarefa ativa. Pausada nunca é reivindicada. A transição e
/// o evento organizacional de sucesso pousam na mesma transação;
/// tarefa que não está ativa falha sem evento de sucesso.
pub async fn pause_scheduled_task(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<ScheduledTask> {
    let task = fetch_task(pool, installation_id, task_id)
        .await?
        .ok_or_else(|| TinaError::Validation("Só uma tarefa ativa pode ser pausada.".into()))?;
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    let updated = sqlx::query(
        "UPDATE scheduled_tasks SET state = 'paused', updated_at = ? \
         WHERE installation_id = ? AND id = ? AND state = 'active'",
    )
    .bind(fmt_utc(now))
    .bind(installation_id)
    .bind(task_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(TinaError::Validation(
            "Só uma tarefa ativa pode ser pausada.".into(),
        ));
    }
    audit_scheduled_task_write(
        &mut tx,
        installation_id,
        owner_id,
        task_id,
        "scheduled_task_pause",
        &task.schedule_kind,
        task.employee_id.as_deref(),
    )
    .await?;
    commit_owner_write(tx, installation_id).await?;
    fetch_task(pool, installation_id, task_id)
        .await?
        .ok_or_else(|| TinaError::Validation("Tarefa não encontrada.".into()))
}

/// Retoma uma tarefa pausada recalculando a próxima ocorrência a partir
/// de agora: ocorrências do período pausado não são recuperadas. A
/// transição e o evento organizacional de sucesso pousam na mesma
/// transação; falha de estado não gera evento de sucesso.
pub async fn resume_scheduled_task(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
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
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    let updated = sqlx::query(
        "UPDATE scheduled_tasks SET state = 'active', next_run_at = ?, updated_at = ? \
         WHERE installation_id = ? AND id = ? AND state = 'paused'",
    )
    .bind(fmt_utc(next_run))
    .bind(fmt_utc(now))
    .bind(installation_id)
    .bind(task_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(TinaError::Validation(
            "Só uma tarefa pausada pode ser retomada.".into(),
        ));
    }
    audit_scheduled_task_write(
        &mut tx,
        installation_id,
        owner_id,
        task_id,
        "scheduled_task_resume",
        &task.schedule_kind,
        task.employee_id.as_deref(),
    )
    .await?;
    commit_owner_write(tx, installation_id).await?;
    fetch_task(pool, installation_id, task_id)
        .await?
        .ok_or_else(|| TinaError::Validation("Tarefa não encontrada.".into()))
}

/// Remove logicamente: sai da lista, histórico permanece auditável. A
/// remoção e o evento organizacional de sucesso pousam na mesma
/// transação; tarefa inexistente ou já removida falha sem evento.
pub async fn remove_scheduled_task(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let task = fetch_task(pool, installation_id, task_id)
        .await?
        .ok_or_else(|| TinaError::Validation("Tarefa não encontrada.".into()))?;
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    let updated = sqlx::query(
        "UPDATE scheduled_tasks SET state = 'removed', next_run_at = NULL, updated_at = ? \
         WHERE installation_id = ? AND id = ? AND state <> 'removed'",
    )
    .bind(fmt_utc(now))
    .bind(installation_id)
    .bind(task_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(TinaError::Validation("Tarefa não encontrada.".into()));
    }
    audit_scheduled_task_write(
        &mut tx,
        installation_id,
        owner_id,
        task_id,
        "scheduled_task_remove",
        &task.schedule_kind,
        task.employee_id.as_deref(),
    )
    .await?;
    commit_owner_write(tx, installation_id).await?;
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
                r.status, r.reason, r.claimed_at, r.started_at, r.finished_at, r.created_at \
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
                started_at: row.try_get("started_at")?,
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
        started_at: None,
        finished_at: if status == "skipped" {
            Some(fmt_utc(now))
        } else {
            None
        },
        created_at: fmt_utc(now),
    }))
}

/// Resultado de uma verificação global com disparo (#26/#30).
#[derive(Debug, Default)]
pub struct DispatchOutcome {
    /// Ocorrências reivindicadas nesta verificação.
    pub claimed: Vec<ScheduledTaskRun>,
    /// Ocorrências perdidas registradas nesta verificação.
    pub skipped: Vec<ScheduledTaskRun>,
    /// Ocorrências despachadas com desfecho final nesta verificação
    /// (`completed`, `failed` ou `skipped` na revalidação), incluindo
    /// execuções interrompidas recuperadas.
    pub dispatched: Vec<ScheduledTaskRun>,
    /// Ocorrências que voltaram para a fila porque outra conversa
    /// estava em andamento; a próxima verificação tenta de novo.
    pub deferred: Vec<ScheduledTaskRun>,
    /// `true` quando esta chamada não verificou nada porque outra
    /// verificação (tick global ou botão manual) já estava em
    /// andamento neste processo. É o aviso honesto para a tela: a
    /// verificação em curso cobre as vencidas, sem disparo em dobro.
    pub already_running: bool,
}

/// Trabalho de disparo de uma ocorrência reivindicada: tudo que o
/// caminho real de execução precisa, lido da tarefa no momento do
/// disparo (nunca do frontend).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchJob {
    /// Execução (`scheduled_task_runs.id`).
    pub run_id: String,
    /// Tarefa de origem.
    pub task_id: String,
    /// Título da tarefa.
    pub title: String,
    /// Instrução a executar.
    pub instruction: String,
    /// Funcionário designado; `None` é a Tina.
    pub employee_id: Option<String>,
    /// Nome do funcionário designado, quando houver.
    pub employee_name: Option<String>,
    /// Horário previsto da ocorrência (UTC RFC 3339).
    pub scheduled_for: String,
}

/// Desfecho de tentar iniciar o disparo de uma ocorrência `queued`.
#[derive(Debug)]
pub enum BeginDispatch {
    /// Transição `queued` → `running` feita: executar este trabalho.
    Started(DispatchJob),
    /// Ocorrência não será executada (motivo registrado no histórico).
    Skipped(ScheduledTaskRun),
    /// Outra verificação já pegou a ocorrência; nada a fazer.
    AlreadyTaken,
}

async fn fetch_run(
    pool: &SqlitePool,
    installation_id: &str,
    run_id: &str,
) -> Result<Option<ScheduledTaskRun>> {
    let row = sqlx::query(
        "SELECT r.id, r.task_id, t.title AS task_title, r.scheduled_for, \
                r.status, r.reason, r.claimed_at, r.started_at, r.finished_at, r.created_at \
         FROM scheduled_task_runs r \
         JOIN scheduled_tasks t ON t.id = r.task_id \
         WHERE r.installation_id = ? AND r.id = ?",
    )
    .bind(installation_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await?;
    row.map(|row| {
        Ok(ScheduledTaskRun {
            id: row.try_get("id")?,
            task_id: row.try_get("task_id")?,
            task_title: row.try_get("task_title")?,
            scheduled_for: row.try_get("scheduled_for")?,
            status: row.try_get("status")?,
            reason: row.try_get("reason")?,
            claimed_at: row.try_get("claimed_at")?,
            started_at: row.try_get("started_at")?,
            finished_at: row.try_get("finished_at")?,
            created_at: row.try_get("created_at")?,
        })
    })
    .transpose()
}

/// Próxima ocorrência `queued` aguardando disparo, a mais antiga
/// primeiro. Inclui ocorrências reivindicadas em verificação anterior
/// (ex.: app fechou entre o claim e o disparo): elas são avaliadas na
/// próxima verificação com o app aberto, sem novo claim — e só
/// disparam se ainda estiverem dentro da tolerância de perda
/// ([`MISSED_GRACE_MINUTES`] a partir do horário previsto); além
/// dela, `begin_dispatch` as registra como `skipped`.
pub async fn next_queued_run_id(
    pool: &SqlitePool,
    installation_id: &str,
) -> Result<Option<String>> {
    let run_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM scheduled_task_runs \
         WHERE installation_id = ? AND status = 'queued' \
         ORDER BY scheduled_for, created_at LIMIT 1",
    )
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    Ok(run_id)
}

/// Inicia o disparo de uma ocorrência `queued`, atomicamente.
///
/// Revalida no momento do disparo (não só na criação): tarefa pausada
/// ou removida depois do claim não executa, funcionário designado
/// precisa continuar ativo em toda a cadeia (funcionário, cargo,
/// departamento e empresa ativos, mesma instalação) e a ocorrência
/// precisa estar dentro da tolerância de perda
/// ([`MISSED_GRACE_MINUTES`] minutos a partir do horário previsto,
/// mesma fronteira do claim) — `queued` velha demais, adiada por
/// conversa ocupada ou reivindicada antes de o app fechar, não
/// executa instrução fora do horário. Inválido vira `skipped` com
/// motivo, sem executar nada. Válido vira `running` com
/// `started_at` — é esse instante que autoriza o indicador na tela.
pub async fn begin_dispatch(
    pool: &SqlitePool,
    installation_id: &str,
    run_id: &str,
    now: DateTime<Utc>,
) -> Result<BeginDispatch> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row = sqlx::query(
        "SELECT r.task_id, r.scheduled_for, r.status, t.title, t.instruction, \
                t.employee_id, t.state AS task_state, e.name AS employee_name \
         FROM scheduled_task_runs r \
         JOIN scheduled_tasks t ON t.id = r.task_id \
         LEFT JOIN employees e ON e.id = t.employee_id \
         WHERE r.installation_id = ? AND r.id = ?",
    )
    .bind(installation_id)
    .bind(run_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        tx.commit().await?;
        return Ok(BeginDispatch::AlreadyTaken);
    };
    if row.try_get::<String, _>("status")? != "queued" {
        tx.commit().await?;
        return Ok(BeginDispatch::AlreadyTaken);
    }
    let task_state: String = row.try_get("task_state")?;
    let employee_id: Option<String> = row.try_get("employee_id")?;
    let scheduled_for = parse_utc(&row.try_get::<String, _>("scheduled_for")?)?;
    let skip_reason = if scheduled_for + Duration::minutes(MISSED_GRACE_MINUTES) < now {
        Some(
            "Horário perdido: a ocorrência aguardou além da tolerância \
             de 30 minutos. Nada foi executado.",
        )
    } else if task_state == "removed" {
        Some("Tarefa removida antes do disparo. Nada foi executado.")
    } else if task_state == "paused" {
        Some("Tarefa pausada antes do disparo. Nada foi executado.")
    } else if let Some(employee) = &employee_id {
        let active: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE e.id = ? AND e.is_active = 1 AND e.status = 'active' \
               AND p.status = 'active' AND d.status = 'active' \
               AND c.status = 'active' AND c.installation_id = ?",
        )
        .bind(employee)
        .bind(installation_id)
        .fetch_optional(&mut *tx)
        .await?;
        if active.is_none() {
            Some(
                "Funcionário designado não está mais ativo nesta instalação. \
                 Nada foi executado.",
            )
        } else {
            None
        }
    } else {
        None
    };
    if let Some(reason) = skip_reason {
        sqlx::query(
            "UPDATE scheduled_task_runs \
             SET status = 'skipped', reason = ?, finished_at = ? \
             WHERE id = ? AND status = 'queued'",
        )
        .bind(reason)
        .bind(fmt_utc(now))
        .bind(run_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let run = fetch_run(pool, installation_id, run_id)
            .await?
            .ok_or_else(|| TinaError::Other("execução não encontrada após skip".into()))?;
        return Ok(BeginDispatch::Skipped(run));
    }
    let updated = sqlx::query(
        "UPDATE scheduled_task_runs \
         SET status = 'running', started_at = ?, reason = NULL \
         WHERE id = ? AND status = 'queued'",
    )
    .bind(fmt_utc(now))
    .bind(run_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        tx.commit().await?;
        return Ok(BeginDispatch::AlreadyTaken);
    }
    let job = DispatchJob {
        run_id: run_id.to_string(),
        task_id: row.try_get("task_id")?,
        title: row.try_get("title")?,
        instruction: row.try_get("instruction")?,
        employee_id,
        employee_name: row.try_get("employee_name")?,
        scheduled_for: row.try_get("scheduled_for")?,
    };
    tx.commit().await?;
    Ok(BeginDispatch::Started(job))
}

/// Encerra uma ocorrência em execução com o desfecho real
/// (`completed` com resumo do resultado, ou `failed` com o motivo
/// sanitizado). Só transiciona a partir de `running`: quem já
/// registrou um desfecho não é sobrescrito (corrida entre conclusão
/// natural e cancelamento — quem termina primeiro vence).
pub async fn finish_dispatch(
    pool: &SqlitePool,
    installation_id: &str,
    run_id: &str,
    completed: bool,
    reason: Option<&str>,
    now: DateTime<Utc>,
) -> Result<ScheduledTaskRun> {
    finish_dispatch_as(
        pool,
        installation_id,
        run_id,
        if completed { "completed" } else { "failed" },
        reason,
        now,
    )
    .await
}

/// Encerra uma ocorrência em execução como `cancelled`: o
/// proprietário interrompeu o trabalho em andamento e a geração
/// parou de verdade. Status próprio (migration 047) para o
/// histórico não confundir a decisão dele com uma falha comum.
/// Só transiciona a partir de `running`, sem sobrescrever desfecho
/// já registrado.
pub async fn cancel_dispatch(
    pool: &SqlitePool,
    installation_id: &str,
    run_id: &str,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<ScheduledTaskRun> {
    finish_dispatch_as(
        pool,
        installation_id,
        run_id,
        "cancelled",
        Some(reason),
        now,
    )
    .await
}

async fn finish_dispatch_as(
    pool: &SqlitePool,
    installation_id: &str,
    run_id: &str,
    status: &str,
    reason: Option<&str>,
    now: DateTime<Utc>,
) -> Result<ScheduledTaskRun> {
    sqlx::query(
        "UPDATE scheduled_task_runs \
         SET status = ?, reason = ?, finished_at = ? \
         WHERE installation_id = ? AND id = ? AND status = 'running'",
    )
    .bind(status)
    .bind(reason)
    .bind(fmt_utc(now))
    .bind(installation_id)
    .bind(run_id)
    .execute(pool)
    .await?;
    fetch_run(pool, installation_id, run_id)
        .await?
        .ok_or_else(|| TinaError::Other("execução não encontrada ao encerrar".into()))
}

/// Execução pelo ID, escopada à instalação: execução de outra
/// instalação é indistinguível de inexistente (`None`), sem vazar
/// existência nem estado.
pub async fn fetch_scheduled_task_run(
    pool: &SqlitePool,
    installation_id: &str,
    run_id: &str,
) -> Result<Option<ScheduledTaskRun>> {
    fetch_run(pool, installation_id, run_id).await
}

/// Devolve uma ocorrência `running` para `queued` sem declarar falha:
/// outra conversa estava em andamento e a geração é uma por vez. A
/// próxima verificação tenta de novo; o claim continua o mesmo.
pub async fn requeue_dispatch(
    pool: &SqlitePool,
    installation_id: &str,
    run_id: &str,
) -> Result<ScheduledTaskRun> {
    sqlx::query(
        "UPDATE scheduled_task_runs \
         SET status = 'queued', started_at = NULL, \
             reason = 'Aguardando: outra conversa estava em andamento.' \
         WHERE installation_id = ? AND id = ? AND status = 'running'",
    )
    .bind(installation_id)
    .bind(run_id)
    .execute(pool)
    .await?;
    fetch_run(pool, installation_id, run_id)
        .await?
        .ok_or_else(|| TinaError::Other("execução não encontrada ao reenfileirar".into()))
}

/// Execuções `running` velhas demais são interrupção real (app fechou
/// ou caiu durante a execução): viram `failed` com motivo, para o
/// histórico e o indicador nunca fingirem trabalho em andamento.
pub async fn recover_interrupted_dispatches(
    pool: &SqlitePool,
    installation_id: &str,
    now: DateTime<Utc>,
    stale_after_minutes: i64,
) -> Result<Vec<ScheduledTaskRun>> {
    let stale_before = fmt_utc(now - Duration::minutes(stale_after_minutes));
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM scheduled_task_runs \
         WHERE installation_id = ? AND status = 'running' \
           AND (started_at IS NULL OR started_at < ?)",
    )
    .bind(installation_id)
    .bind(&stale_before)
    .fetch_all(pool)
    .await?;
    let mut recovered = Vec::new();
    for run_id in ids {
        let updated = sqlx::query(
            "UPDATE scheduled_task_runs \
             SET status = 'failed', finished_at = ?, \
                 reason = 'Execução interrompida: a Tina foi fechada durante o trabalho. \
                           Nada foi declarado concluído.' \
             WHERE installation_id = ? AND id = ? AND status = 'running'",
        )
        .bind(fmt_utc(now))
        .bind(installation_id)
        .bind(&run_id)
        .execute(pool)
        .await?;
        if updated.rows_affected() == 1 {
            if let Some(run) = fetch_run(pool, installation_id, &run_id).await? {
                recovered.push(run);
            }
        }
    }
    Ok(recovered)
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
