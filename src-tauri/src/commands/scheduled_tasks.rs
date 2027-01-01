//! Commands Tauri das tarefas programadas (issues #26 e #30).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão do
//! proprietário, validação do agendamento, claim atômico idempotente
//! e histórico acontecem no backend. O frontend envia apenas título,
//! instrução, funcionário designado e o agendamento escolhido.
//!
//! A verificação global (`dispatch_due_scheduled_tasks`) reivindica
//! as vencidas e dispara cada ocorrência pelo caminho real existente
//! (chat da Tina ou executor auditado do funcionário), respeitando
//! aprovações. O evento `scheduled-task-started` só sai depois da
//! transição para `running`: é ele que autoriza o indicador na tela.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tina::infra::scheduled_tasks::{
    ClaimOutcome, DispatchOutcome, NewScheduledTask, ScheduleKind, ScheduledTask, ScheduledTaskRun,
};
use tina::TinaApp;

/// Tarefa programada para a tela.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskDto {
    id: String,
    employee_id: Option<String>,
    employee_name: Option<String>,
    title: String,
    instruction: String,
    schedule_kind: String,
    time_of_day: Option<String>,
    weekday: Option<i64>,
    timezone: String,
    state: String,
    next_run_at: Option<String>,
    last_run_at: Option<String>,
    created_at: String,
    updated_at: String,
}

impl From<ScheduledTask> for ScheduledTaskDto {
    fn from(task: ScheduledTask) -> Self {
        Self {
            id: task.id,
            employee_id: task.employee_id,
            employee_name: task.employee_name,
            title: task.title,
            instruction: task.instruction,
            schedule_kind: task.schedule_kind,
            time_of_day: task.time_of_day,
            weekday: task.weekday,
            timezone: task.timezone,
            state: task.state,
            next_run_at: task.next_run_at,
            last_run_at: task.last_run_at,
            created_at: task.created_at,
            updated_at: task.updated_at,
        }
    }
}

/// Execução registrada para a tela.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskRunDto {
    id: String,
    task_id: String,
    task_title: String,
    scheduled_for: String,
    status: String,
    reason: Option<String>,
    claimed_at: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    created_at: String,
}

impl From<ScheduledTaskRun> for ScheduledTaskRunDto {
    fn from(run: ScheduledTaskRun) -> Self {
        Self {
            id: run.id,
            task_id: run.task_id,
            task_title: run.task_title,
            scheduled_for: run.scheduled_for,
            status: run.status,
            reason: run.reason,
            claimed_at: run.claimed_at,
            started_at: run.started_at,
            finished_at: run.finished_at,
            created_at: run.created_at,
        }
    }
}

/// Pedido de criação vindo da tela.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateScheduledTaskInput {
    title: String,
    instruction: String,
    employee_id: Option<String>,
    schedule_kind: String,
    /// Instante da tarefa única em RFC 3339 (UTC), quando `once`.
    run_at: Option<String>,
    time_of_day: Option<String>,
    weekday: Option<i64>,
}

/// Resultado da verificação de vencidas.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimDueDto {
    claimed: Vec<ScheduledTaskRunDto>,
    skipped: Vec<ScheduledTaskRunDto>,
}

impl From<ClaimOutcome> for ClaimDueDto {
    fn from(outcome: ClaimOutcome) -> Self {
        Self {
            claimed: outcome.claimed.into_iter().map(Into::into).collect(),
            skipped: outcome.skipped.into_iter().map(Into::into).collect(),
        }
    }
}

/// Cria uma tarefa programada do proprietário.
#[tauri::command]
pub async fn create_scheduled_task(
    app: State<'_, TinaApp>,
    input: CreateScheduledTaskInput,
) -> Result<ScheduledTaskDto, String> {
    let kind = match input.schedule_kind.as_str() {
        "once" => ScheduleKind::Once,
        "daily" => ScheduleKind::Daily,
        "weekly" => ScheduleKind::Weekly,
        _ => return Err("Tipo de agendamento inválido.".into()),
    };
    let run_at = match &input.run_at {
        Some(raw) => Some(
            chrono::DateTime::parse_from_rfc3339(raw)
                .map(|parsed| parsed.with_timezone(&chrono::Utc))
                .map_err(|_| "Data e horário inválidos.".to_string())?,
        ),
        None => None,
    };
    app.owner_create_scheduled_task(NewScheduledTask {
        title: input.title,
        instruction: input.instruction,
        employee_id: input.employee_id.filter(|id| !id.trim().is_empty()),
        kind,
        run_at,
        time_of_day: input.time_of_day,
        weekday: input.weekday,
    })
    .await
    .map(Into::into)
    .map_err(|error| error.ipc_message("tarefa programada"))
}

/// Lista as tarefas programadas do proprietário.
#[tauri::command]
pub async fn list_scheduled_tasks(
    app: State<'_, TinaApp>,
) -> Result<Vec<ScheduledTaskDto>, String> {
    app.owner_list_scheduled_tasks()
        .await
        .map(|tasks| tasks.into_iter().map(Into::into).collect())
        .map_err(|error| error.ipc_message("tarefas programadas"))
}

/// Pausa uma tarefa ativa.
#[tauri::command]
pub async fn pause_scheduled_task(
    app: State<'_, TinaApp>,
    task_id: String,
) -> Result<ScheduledTaskDto, String> {
    app.owner_pause_scheduled_task(&task_id)
        .await
        .map(Into::into)
        .map_err(|error| error.ipc_message("tarefa programada"))
}

/// Retoma uma tarefa pausada.
#[tauri::command]
pub async fn resume_scheduled_task(
    app: State<'_, TinaApp>,
    task_id: String,
) -> Result<ScheduledTaskDto, String> {
    app.owner_resume_scheduled_task(&task_id)
        .await
        .map(Into::into)
        .map_err(|error| error.ipc_message("tarefa programada"))
}

/// Remove logicamente uma tarefa (histórico permanece).
#[tauri::command]
pub async fn remove_scheduled_task(app: State<'_, TinaApp>, task_id: String) -> Result<(), String> {
    app.owner_remove_scheduled_task(&task_id)
        .await
        .map_err(|error| error.ipc_message("tarefa programada"))
}

/// Histórico de execuções, geral ou de uma tarefa.
#[tauri::command]
pub async fn scheduled_task_runs(
    app: State<'_, TinaApp>,
    task_id: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<ScheduledTaskRunDto>, String> {
    app.owner_scheduled_task_runs(task_id.as_deref(), limit.unwrap_or(50))
        .await
        .map(|runs| runs.into_iter().map(Into::into).collect())
        .map_err(|error| error.ipc_message("histórico de tarefas"))
}

/// Verifica vencidas com o app aberto: reivindica as devidas e
/// registra as perdidas, sem disparar (o disparo é a verificação
/// global `dispatch_due_scheduled_tasks`).
#[tauri::command]
pub async fn claim_due_scheduled_tasks(app: State<'_, TinaApp>) -> Result<ClaimDueDto, String> {
    app.owner_claim_due_scheduled_tasks()
        .await
        .map(Into::into)
        .map_err(|error| error.ipc_message("verificação de tarefas"))
}

/// Resultado da verificação global com disparo.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchDueDto {
    claimed: Vec<ScheduledTaskRunDto>,
    skipped: Vec<ScheduledTaskRunDto>,
    dispatched: Vec<ScheduledTaskRunDto>,
    deferred: Vec<ScheduledTaskRunDto>,
    /// `true` quando outra verificação já estava em andamento e
    /// esta chamada não verificou nada (sem disparo em dobro). A
    /// tela avisa o proprietário em vez de dizer que nada venceu.
    already_running: bool,
}

impl From<DispatchOutcome> for DispatchDueDto {
    fn from(outcome: DispatchOutcome) -> Self {
        Self {
            claimed: outcome.claimed.into_iter().map(Into::into).collect(),
            skipped: outcome.skipped.into_iter().map(Into::into).collect(),
            dispatched: outcome.dispatched.into_iter().map(Into::into).collect(),
            deferred: outcome.deferred.into_iter().map(Into::into).collect(),
            already_running: outcome.already_running,
        }
    }
}

/// Aviso de que uma tarefa programada realmente começou a executar.
/// Só é emitido após a transição para `running` no backend.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScheduledTaskStarted {
    run_id: String,
    title: String,
    employee_name: Option<String>,
}

/// Verificação global com o app aberto: reivindica vencidas e
/// dispara as ocorrências pelo caminho real, uma por vez. Chamada
/// pelo tick global da tela principal, não só pela tela de tarefas.
#[tauri::command]
pub async fn dispatch_due_scheduled_tasks(
    app: State<'_, TinaApp>,
    handle: AppHandle,
) -> Result<DispatchDueDto, String> {
    let outcome = app
        .owner_dispatch_due_scheduled_tasks(|job| {
            let _ = handle.emit(
                "scheduled-task-started",
                ScheduledTaskStarted {
                    run_id: job.run_id.clone(),
                    title: job.title.clone(),
                    employee_name: job.employee_name.clone(),
                },
            );
        })
        .await
        .map_err(|error| error.ipc_message("verificação de tarefas"))?;
    let _ = handle.emit("scheduled-task-finished", ());
    Ok(outcome.into())
}

/// Cancela uma execução programada em andamento, a pedido do
/// proprietário. Devolve a execução ainda `running` quando o pedido
/// foi sinalizado: o desfecho `cancelled` só entra no histórico
/// quando a geração para de verdade, e a tela acompanha pelo
/// histórico. Execução fora de andamento ou de outra instalação é
/// recusada sem fingir sucesso.
#[tauri::command]
pub async fn cancel_scheduled_task_run(
    app: State<'_, TinaApp>,
    run_id: String,
) -> Result<ScheduledTaskRunDto, String> {
    app.owner_cancel_scheduled_task_run(&run_id)
        .await
        .map(Into::into)
        .map_err(|error| error.ipc_message("tarefa programada"))
}
