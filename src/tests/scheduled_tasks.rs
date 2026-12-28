//! Testes das tarefas programadas persistentes (issues #26 e #30).
//!
//! Cobrem: criação/listagem com próxima ocorrência calculada, claim
//! atômico idempotente (repetir a verificação não gera segunda
//! execução), pausada não dispara, ocorrência perdida além da
//! tolerância vira `skipped` com motivo e avança o agendamento,
//! tarefa única encerra após o claim, funcionário de outra instalação
//! é recusado e sessão do proprietário bloqueada nega tudo.
//! Bancos descartáveis em arquivos temporários, migration 046 aplicada
//! pelo migrator real sobre o schema completo.

use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Duration, TimeZone, Utc};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;

use crate::infra::scheduled_tasks::{
    claim_due_scheduled_tasks, create_scheduled_task, list_scheduled_task_runs,
    list_scheduled_tasks, pause_scheduled_task, remove_scheduled_task, resume_scheduled_task,
    NewScheduledTask, ScheduleKind,
};

fn cleanup(path: &str) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{path}{suffix}"));
    }
}

async fn migrated_pool(name: &str) -> (SqlitePool, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-scheduled-{name}-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();
    let options = SqliteConnectOptions::from_str(&format!("sqlite://{path_str}"))
        .unwrap()
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("./migration").run(&pool).await.unwrap();
    (pool, path_str)
}

/// Instalação + empresa + departamento + cargo + funcionário ativos.
async fn seed_chain(pool: &SqlitePool, prefix: &str) -> (String, String) {
    let installation_id = format!("{prefix}-installation");
    let company_id = format!("{prefix}-company");
    let department_id = format!("{prefix}-department");
    let position_id = format!("{prefix}-position");
    let employee_id = format!("{prefix}-employee");
    sqlx::query(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES (?, ?, ?, 'test', ?)",
    )
    .bind(&installation_id)
    .bind(format!("Instalação {prefix}"))
    .bind(format!("/tmp/{prefix}-scheduled"))
    .bind(format!("{prefix}-owner"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO companies (id, installation_id, name) VALUES (?, ?, ?)")
        .bind(&company_id)
        .bind(&installation_id)
        .bind(format!("Empresa {prefix}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO departments (id, company_id, name, code) VALUES (?, ?, ?, ?)")
        .bind(&department_id)
        .bind(&company_id)
        .bind(format!("Departamento {prefix}"))
        .bind(format!("DEPT-{prefix}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO positions (id, department_id, name) VALUES (?, ?, ?)")
        .bind(&position_id)
        .bind(&department_id)
        .bind(format!("Cargo {prefix}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config) VALUES (?, ?, ?, '{}')",
    )
    .bind(&employee_id)
    .bind(&position_id)
    .bind(format!("Funcionário {prefix}"))
    .execute(pool)
    .await
    .unwrap();
    (installation_id, employee_id)
}

fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, 0)
        .unwrap()
}

fn daily(title: &str, time_of_day: &str) -> NewScheduledTask {
    NewScheduledTask {
        title: title.into(),
        instruction: "Resumir as pendências do dia.".into(),
        employee_id: None,
        kind: ScheduleKind::Daily,
        run_at: None,
        time_of_day: Some(time_of_day.into()),
        weekday: None,
    }
}

#[tokio::test]
async fn claim_idempotente_e_avanco_diario() {
    let (pool, path) = migrated_pool("claim").await;
    let (installation, _employee) = seed_chain(&pool, "claim").await;
    // 2026-12-28 12:00 UTC = 09:00 em São Paulo.
    let now = at(2026, 12, 28, 12, 0);
    let task = create_scheduled_task(&pool, &installation, &daily("Resumo diário", "09:30"), now)
        .await
        .unwrap();
    // Próxima ocorrência hoje 09:30 SP = 12:30 UTC.
    assert_eq!(task.next_run_at.as_deref(), Some("2026-12-28T12:30:00Z"));
    assert_eq!(task.timezone, "America/Sao_Paulo");

    // Antes do horário: nada reivindicado.
    let early = claim_due_scheduled_tasks(&pool, &installation, at(2026, 12, 28, 12, 29))
        .await
        .unwrap();
    assert!(early.claimed.is_empty() && early.skipped.is_empty());

    // No horário, com o app aberto: reivindica uma vez.
    let first = claim_due_scheduled_tasks(&pool, &installation, at(2026, 12, 28, 12, 31))
        .await
        .unwrap();
    assert_eq!(first.claimed.len(), 1);
    assert_eq!(first.claimed[0].status, "queued");
    assert_eq!(first.claimed[0].scheduled_for, "2026-12-28T12:30:00Z");

    // Repetir a verificação não gera segunda execução do mesmo horário.
    let second = claim_due_scheduled_tasks(&pool, &installation, at(2026, 12, 28, 12, 32))
        .await
        .unwrap();
    assert!(second.claimed.is_empty() && second.skipped.is_empty());
    let runs = list_scheduled_task_runs(&pool, &installation, Some(&task.id), 50)
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);

    // Agendamento avançou para amanhã no mesmo horário.
    let tasks = list_scheduled_tasks(&pool, &installation).await.unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].next_run_at.as_deref(),
        Some("2026-12-29T12:30:00Z")
    );
    assert_eq!(
        tasks[0].last_run_at.as_deref(),
        Some("2026-12-28T12:30:00Z")
    );
    cleanup(&path);
}

#[tokio::test]
async fn pausada_nao_dispara_e_retomada_recalcula() {
    let (pool, path) = migrated_pool("paused").await;
    let (installation, _employee) = seed_chain(&pool, "paused").await;
    let now = at(2026, 12, 28, 12, 0);
    let task = create_scheduled_task(&pool, &installation, &daily("Pausável", "09:30"), now)
        .await
        .unwrap();
    pause_scheduled_task(&pool, &installation, &task.id, now)
        .await
        .unwrap();

    // Horário passa com a tarefa pausada: nenhum claim, nenhum skipped.
    let outcome = claim_due_scheduled_tasks(&pool, &installation, at(2026, 12, 29, 15, 0))
        .await
        .unwrap();
    assert!(outcome.claimed.is_empty() && outcome.skipped.is_empty());
    assert!(list_scheduled_task_runs(&pool, &installation, None, 50)
        .await
        .unwrap()
        .is_empty());

    // Retomar recalcula a partir de agora, sem recuperar o período pausado.
    let resumed = resume_scheduled_task(&pool, &installation, &task.id, at(2026, 12, 29, 15, 0))
        .await
        .unwrap();
    assert_eq!(resumed.state, "active");
    assert_eq!(resumed.next_run_at.as_deref(), Some("2026-12-30T12:30:00Z"));
    cleanup(&path);
}

#[tokio::test]
async fn ocorrencia_perdida_vira_skipped_com_motivo() {
    let (pool, path) = migrated_pool("missed").await;
    let (installation, _employee) = seed_chain(&pool, "missed").await;
    let now = at(2026, 12, 28, 12, 0);
    let task = create_scheduled_task(&pool, &installation, &daily("Diária", "09:30"), now)
        .await
        .unwrap();

    // App reabre dois dias depois: as duas ocorrências perdidas viram
    // skipped (nada declarado executado) e a próxima é futura.
    let outcome = claim_due_scheduled_tasks(&pool, &installation, at(2026, 12, 30, 11, 0))
        .await
        .unwrap();
    assert!(outcome.claimed.is_empty());
    assert_eq!(outcome.skipped.len(), 2);
    assert!(outcome
        .skipped
        .iter()
        .all(|run| run.status == "skipped" && run.reason.is_some()));
    let tasks = list_scheduled_tasks(&pool, &installation).await.unwrap();
    assert_eq!(
        tasks[0].next_run_at.as_deref(),
        Some("2026-12-30T12:30:00Z")
    );
    let runs = list_scheduled_task_runs(&pool, &installation, Some(&task.id), 50)
        .await
        .unwrap();
    assert_eq!(runs.len(), 2);
    cleanup(&path);
}

#[tokio::test]
async fn tarefa_unica_encerra_apos_claim_e_remocao_preserva_historico() {
    let (pool, path) = migrated_pool("once").await;
    let (installation, employee) = seed_chain(&pool, "once").await;
    let now = at(2026, 12, 28, 12, 0);
    let input = NewScheduledTask {
        title: "Lembrete único".into(),
        instruction: "Preparar o relatório semanal.".into(),
        employee_id: Some(employee.clone()),
        kind: ScheduleKind::Once,
        run_at: Some(now + Duration::minutes(10)),
        time_of_day: None,
        weekday: None,
    };
    let task = create_scheduled_task(&pool, &installation, &input, now)
        .await
        .unwrap();
    assert_eq!(task.employee_id.as_deref(), Some(employee.as_str()));
    assert!(task.employee_name.is_some());

    let outcome = claim_due_scheduled_tasks(&pool, &installation, now + Duration::minutes(11))
        .await
        .unwrap();
    assert_eq!(outcome.claimed.len(), 1);
    let tasks = list_scheduled_tasks(&pool, &installation).await.unwrap();
    assert_eq!(tasks[0].state, "completed");
    assert!(tasks[0].next_run_at.is_none());

    // Remoção lógica: some da lista, histórico continua consultável.
    remove_scheduled_task(&pool, &installation, &task.id, now)
        .await
        .unwrap();
    assert!(list_scheduled_tasks(&pool, &installation)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        list_scheduled_task_runs(&pool, &installation, Some(&task.id), 50)
            .await
            .unwrap()
            .len(),
        1
    );
    cleanup(&path);
}

#[tokio::test]
async fn validacao_e_isolamento_entre_instalacoes() {
    let (pool, path) = migrated_pool("isolation").await;
    let (installation, _employee) = seed_chain(&pool, "iso-a").await;
    let (_other_installation, other_employee) = seed_chain(&pool, "iso-b").await;
    let now = at(2026, 12, 28, 12, 0);

    // Funcionário de outra instalação é recusado.
    let mut input = daily("Cruzada", "09:30");
    input.employee_id = Some(other_employee);
    assert!(create_scheduled_task(&pool, &installation, &input, now)
        .await
        .is_err());

    // Horário inválido e título vazio são recusados.
    assert!(
        create_scheduled_task(&pool, &installation, &daily("X", "25:99"), now)
            .await
            .is_err()
    );
    assert!(
        create_scheduled_task(&pool, &installation, &daily("  ", "09:30"), now)
            .await
            .is_err()
    );

    // Tarefa única no passado é recusada.
    let past = NewScheduledTask {
        title: "Passada".into(),
        instruction: "Algo.".into(),
        employee_id: None,
        kind: ScheduleKind::Once,
        run_at: Some(now - Duration::minutes(1)),
        time_of_day: None,
        weekday: None,
    };
    assert!(create_scheduled_task(&pool, &installation, &past, now)
        .await
        .is_err());

    // Semanal: 2026-12-28 é segunda; quarta 09:30 SP = 2026-12-30 12:30 UTC.
    let weekly = NewScheduledTask {
        title: "Semanal".into(),
        instruction: "Revisar a semana.".into(),
        employee_id: None,
        kind: ScheduleKind::Weekly,
        run_at: None,
        time_of_day: Some("09:30".into()),
        weekday: Some(3),
    };
    let task = create_scheduled_task(&pool, &installation, &weekly, now)
        .await
        .unwrap();
    assert_eq!(task.next_run_at.as_deref(), Some("2026-12-30T12:30:00Z"));
    cleanup(&path);
}

#[tokio::test]
async fn sessao_do_proprietario_bloqueada_nega_tudo() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-scheduled-owner-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();
    let app = crate::TinaApp::initialize_at(&path, "scheduled-owner-install", "owner-scheduled")
        .await
        .expect("initialize app");

    // Sem sessão desbloqueada: criar, listar, claim e histórico negados.
    assert!(app
        .owner_create_scheduled_task(daily("Negada", "09:30"))
        .await
        .is_err());
    assert!(app.owner_list_scheduled_tasks().await.is_err());
    assert!(app.owner_claim_due_scheduled_tasks().await.is_err());
    assert!(app.owner_scheduled_task_runs(None, 10).await.is_err());
    assert!(app.owner_pause_scheduled_task("qualquer").await.is_err());
    assert!(app.owner_remove_scheduled_task("qualquer").await.is_err());

    app.unlock_owner_for_test().expect("unlock for test");
    let task = app
        .owner_create_scheduled_task(daily("Do proprietário", "23:59"))
        .await
        .expect("create with owner session");
    assert_eq!(app.owner_list_scheduled_tasks().await.unwrap().len(), 1);
    app.owner_pause_scheduled_task(&task.id).await.unwrap();
    app.owner_resume_scheduled_task(&task.id).await.unwrap();
    app.owner_remove_scheduled_task(&task.id).await.unwrap();
    assert!(app.owner_list_scheduled_tasks().await.unwrap().is_empty());
    cleanup(&path_str);
}
