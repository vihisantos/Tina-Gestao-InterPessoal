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
    begin_dispatch, claim_due_scheduled_tasks, create_scheduled_task, list_scheduled_task_runs,
    list_scheduled_tasks, pause_scheduled_task, remove_scheduled_task, resume_scheduled_task,
    scheduled_task_prompt, BeginDispatch, DispatchJob, NewScheduledTask, ScheduleKind,
    MAX_SCHEDULED_TASK_INSTRUCTION_CHARS, MAX_SCHEDULED_TASK_TITLE_CHARS,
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
    let task = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("Resumo diário", "09:30"),
        now,
    )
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
    let task = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("Pausável", "09:30"),
        now,
    )
    .await
    .unwrap();
    pause_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &task.id,
        now,
    )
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
    let resumed = resume_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &task.id,
        at(2026, 12, 29, 15, 0),
    )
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
    let task = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("Diária", "09:30"),
        now,
    )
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
    let task = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &input,
        now,
    )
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
    remove_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &task.id,
        now,
    )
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
    assert!(create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &input,
        now
    )
    .await
    .is_err());

    // Horário inválido e título vazio são recusados.
    assert!(create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("X", "25:99"),
        now
    )
    .await
    .is_err());
    assert!(create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("  ", "09:30"),
        now
    )
    .await
    .is_err());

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
    assert!(create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &past,
        now
    )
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
    let task = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &weekly,
        now,
    )
    .await
    .unwrap();
    assert_eq!(task.next_run_at.as_deref(), Some("2026-12-30T12:30:00Z"));
    cleanup(&path);
}

#[tokio::test]
async fn tamanho_titulo_e_instrucao_validado_na_criacao() {
    let (pool, path) = migrated_pool("size").await;
    let (installation, _employee) = seed_chain(&pool, "size").await;
    let now = at(2026, 12, 28, 12, 0);

    // Instrução no teto de caracteres, mas multibyte: 'á' tem 2 bytes,
    // então 2000 caracteres ocupam 4000 bytes. Com título de 9 bytes a
    // mensagem do disparo fica exatamente no limite de bytes do chat
    // (4032) e a criação passa; um byte a mais no título recusa na
    // criação, em vez de falhar só no disparo, e nada persiste.
    let instruction = "á".repeat(MAX_SCHEDULED_TASK_INSTRUCTION_CHARS);
    assert_eq!(
        scheduled_task_prompt("123456789", &instruction).len(),
        crate::infra::chat::MAX_USER_MESSAGE_BYTES
    );
    let mut input = daily("1234567890", "09:30");
    input.instruction = instruction.clone();
    let error = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &input,
        now,
    )
    .await
    .expect_err("acima do limite combinado precisa recusar na criação");
    assert!(
        error.to_string().contains("longos demais"),
        "mensagem de domínio clara, sem detalhe interno: {error}"
    );
    assert!(list_scheduled_tasks(&pool, &installation)
        .await
        .unwrap()
        .is_empty());

    let mut input = daily("123456789", "09:30");
    input.instruction = instruction;
    create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &input,
        now,
    )
    .await
    .expect("exatamente no limite combinado precisa passar");
    assert_eq!(
        list_scheduled_tasks(&pool, &installation)
            .await
            .unwrap()
            .len(),
        1
    );

    // Tetos em caracteres dos dois lados: no limite passa, acima
    // recusa e nada novo persiste.
    let title_at_limit = "t".repeat(MAX_SCHEDULED_TASK_TITLE_CHARS);
    create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily(&title_at_limit, "09:30"),
        now,
    )
    .await
    .expect("título no limite precisa passar");
    let title_over = "t".repeat(MAX_SCHEDULED_TASK_TITLE_CHARS + 1);
    assert!(create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily(&title_over, "09:30"),
        now
    )
    .await
    .is_err());
    let mut input = daily("Instrução longa", "09:30");
    input.instruction = "a".repeat(MAX_SCHEDULED_TASK_INSTRUCTION_CHARS + 1);
    assert!(create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &input,
        now
    )
    .await
    .is_err());
    assert_eq!(
        list_scheduled_tasks(&pool, &installation)
            .await
            .unwrap()
            .len(),
        2
    );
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
    assert!(app
        .owner_cancel_scheduled_task_run("qualquer")
        .await
        .is_err());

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

#[tokio::test]
async fn schema_recusa_horario_acima_de_23_59() {
    let (pool, path) = migrated_pool("schema-time").await;
    let (installation, _employee) = seed_chain(&pool, "schema-time").await;
    // Insert direto (sem a validação do app): o CHECK da migration 046
    // é a defesa em profundidade e precisa recusar 24:00 e 29:59.
    for (id, time_of_day) in [("bad-24", "24:00"), ("bad-29", "29:59")] {
        let result = sqlx::query(
            "INSERT INTO scheduled_tasks \
             (id, installation_id, title, instruction, schedule_kind, \
              time_of_day, next_run_at, created_at, updated_at) \
             VALUES (?, ?, 'X', 'Y', 'daily', ?, \
                     '2026-12-29T12:30:00Z', '2026-12-28T12:00:00Z', \
                     '2026-12-28T12:00:00Z')",
        )
        .bind(id)
        .bind(&installation)
        .bind(time_of_day)
        .execute(&pool)
        .await;
        assert!(result.is_err(), "{time_of_day} deveria ser recusado");
    }
    // 23:59 continua válido no schema.
    sqlx::query(
        "INSERT INTO scheduled_tasks \
         (id, installation_id, title, instruction, schedule_kind, \
          time_of_day, next_run_at, created_at, updated_at) \
         VALUES ('ok-2359', ?, 'X', 'Y', 'daily', '23:59', \
                 '2026-12-29T02:59:00Z', '2026-12-28T12:00:00Z', \
                 '2026-12-28T12:00:00Z')",
    )
    .bind(&installation)
    .execute(&pool)
    .await
    .unwrap();
    cleanup(&path);
}

#[tokio::test]
async fn teto_de_perdas_nao_encerra_recorrente() {
    let (pool, path) = migrated_pool("guard").await;
    let (installation, _employee) = seed_chain(&pool, "guard").await;
    let now = at(2026, 12, 28, 12, 0);
    let task = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("Antiga", "09:30"),
        now,
    )
    .await
    .unwrap();
    // Simula app fechado por quase 4 anos: mais de 1000 ocorrências
    // diárias perdidas, acima do teto por verificação.
    sqlx::query("UPDATE scheduled_tasks SET next_run_at = '2023-01-01T12:30:00Z' WHERE id = ?")
        .bind(&task.id)
        .execute(&pool)
        .await
        .unwrap();

    let first = claim_due_scheduled_tasks(&pool, &installation, now)
        .await
        .unwrap();
    assert_eq!(first.skipped.len(), 1000);
    let tasks = list_scheduled_tasks(&pool, &installation).await.unwrap();
    // Recorrente não encerra por guard: segue ativa no ponto alcançado.
    assert_eq!(tasks[0].state, "active");
    assert!(tasks[0].next_run_at.as_deref() < Some("2026-12-28T12:00:00Z"));

    // A verificação seguinte continua registrando as perdas restantes
    // e alcança a próxima ocorrência futura.
    let second = claim_due_scheduled_tasks(&pool, &installation, now)
        .await
        .unwrap();
    assert!(!second.skipped.is_empty());
    let tasks = list_scheduled_tasks(&pool, &installation).await.unwrap();
    assert_eq!(tasks[0].state, "active");
    assert_eq!(
        tasks[0].next_run_at.as_deref(),
        Some("2026-12-28T12:30:00Z")
    );
    cleanup(&path);
}

/// App desbloqueado com funcionário ativo semeado, para os testes de
/// disparo ponta a ponta com executor injetado.
async fn app_with_employee(name: &str) -> (crate::TinaApp, String, String, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-scheduled-{name}-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();
    let installation = format!("{name}-install");
    let app = crate::TinaApp::initialize_at(&path, &installation, &format!("{name}-owner"))
        .await
        .expect("initialize app");
    // Sessão bloqueada nega o disparo como nega o resto.
    assert!(app
        .owner_dispatch_due_scheduled_tasks(|_| {})
        .await
        .is_err());
    app.unlock_owner_for_test().expect("unlock for test");
    let pool = app
        .owner_database(crate::core::authorization::Operation::Write)
        .unwrap()
        .pool()
        .clone();
    let company = format!("{name}-company");
    let department = format!("{name}-department");
    let position = format!("{name}-position");
    let employee = format!("{name}-employee");
    sqlx::query("INSERT INTO companies (id, installation_id, name) VALUES (?, ?, 'Empresa')")
        .bind(&company)
        .bind(&installation)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO departments (id, company_id, name, code) VALUES (?, ?, 'Depto', ?)")
        .bind(&department)
        .bind(&company)
        .bind(format!("D-{name}"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO positions (id, department_id, name) VALUES (?, ?, 'Cargo')")
        .bind(&position)
        .bind(&department)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config) VALUES (?, ?, 'Lia', '{}')",
    )
    .bind(&employee)
    .bind(&position)
    .execute(&pool)
    .await
    .unwrap();
    (app, path_str, installation, employee)
}

/// Cria tarefa única vencida dentro da tolerância (claim no disparo).
async fn due_once_task(app: &crate::TinaApp, employee: Option<String>) -> String {
    let task = app
        .owner_create_scheduled_task(NewScheduledTask {
            title: "Resumo programado".into(),
            instruction: "Resumir as pendências.".into(),
            employee_id: employee,
            kind: ScheduleKind::Once,
            run_at: Some(Utc::now() + Duration::minutes(10)),
            time_of_day: None,
            weekday: None,
        })
        .await
        .unwrap();
    let pool = app
        .owner_database(crate::core::authorization::Operation::Write)
        .unwrap()
        .pool()
        .clone();
    let due =
        (Utc::now() - Duration::minutes(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    sqlx::query("UPDATE scheduled_tasks SET next_run_at = ? WHERE id = ?")
        .bind(due)
        .bind(&task.id)
        .execute(&pool)
        .await
        .unwrap();
    task.id
}

#[tokio::test]
async fn disparo_completa_registra_e_nao_repete() {
    let (app, path, _installation, employee) = app_with_employee("dispatch-ok").await;
    due_once_task(&app, Some(employee.clone())).await;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_exec = seen.clone();
    let started = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let started_cb = started.clone();
    let outcome = app
        .dispatch_due_scheduled_tasks_with(
            move |job| {
                let seen = seen_exec.clone();
                async move {
                    seen.lock().unwrap().push(job);
                    Ok("Concluída no chat de Lia.".to_string())
                }
            },
            move |_| *started_cb.lock().unwrap() += 1,
        )
        .await
        .unwrap();
    assert_eq!(outcome.claimed.len(), 1);
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "completed");
    assert!(outcome.dispatched[0].started_at.is_some());
    assert!(outcome.dispatched[0].finished_at.is_some());
    assert_eq!(
        outcome.dispatched[0].reason.as_deref(),
        Some("Concluída no chat de Lia.")
    );
    assert_eq!(*started.lock().unwrap(), 1);
    {
        let jobs = seen.lock().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].employee_id.as_deref(), Some(employee.as_str()));
        assert_eq!(jobs[0].instruction, "Resumir as pendências.");
    }
    // Segunda verificação: nada dispara de novo para o mesmo horário.
    let seen_again = seen.clone();
    let outcome = app
        .dispatch_due_scheduled_tasks_with(
            move |job| {
                let seen = seen_again.clone();
                async move {
                    seen.lock().unwrap().push(job);
                    Ok("não deveria rodar".to_string())
                }
            },
            |_| {},
        )
        .await
        .unwrap();
    assert!(outcome.dispatched.is_empty());
    assert_eq!(seen.lock().unwrap().len(), 1);
    cleanup(&path);
}

#[tokio::test]
async fn funcionario_inativo_no_disparo_vira_skipped_sem_executar() {
    let (app, path, _installation, employee) = app_with_employee("dispatch-inactive").await;
    due_once_task(&app, Some(employee.clone())).await;
    // Funcionário desativado depois da criação (M5 da auditoria #221).
    let pool = app
        .owner_database(crate::core::authorization::Operation::Write)
        .unwrap()
        .pool()
        .clone();
    sqlx::query("UPDATE employees SET is_active = 0 WHERE id = ?")
        .bind(&employee)
        .execute(&pool)
        .await
        .unwrap();
    let outcome = app
        .dispatch_due_scheduled_tasks_with(
            |_| async { Ok("não deveria rodar".to_string()) },
            |_| panic!("indicador não pode nascer sem execução"),
        )
        .await
        .unwrap();
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "skipped");
    assert!(outcome.dispatched[0]
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("não está mais ativo"));
    assert!(outcome.dispatched[0].started_at.is_none());
    cleanup(&path);
}

#[tokio::test]
async fn conversa_ocupada_volta_para_fila_e_depois_completa() {
    let (app, path, _installation, _employee) = app_with_employee("dispatch-busy").await;
    due_once_task(&app, None).await;
    let first = app
        .dispatch_due_scheduled_tasks_with(
            |_| async { Err(crate::error::TinaError::GenerationBusy) },
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!(first.deferred.len(), 1);
    assert_eq!(first.deferred[0].status, "queued");
    assert!(first.dispatched.is_empty());
    let second = app
        .dispatch_due_scheduled_tasks_with(
            |_| async { Ok("Concluída na conversa da Tina.".to_string()) },
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!(second.dispatched.len(), 1);
    assert_eq!(second.dispatched[0].status, "completed");
    cleanup(&path);
}

#[tokio::test]
async fn texto_de_ocupado_sem_tipo_nao_volta_para_fila() {
    // O reconhecimento de "geração ocupada" é pelo tipo do erro,
    // nunca por substring: um erro genérico com o mesmo texto é
    // falha registrada, não fila.
    let (app, path, _installation, _employee) = app_with_employee("dispatch-busy-texto").await;
    due_once_task(&app, None).await;
    let outcome = app
        .dispatch_due_scheduled_tasks_with(
            |_| async {
                Err(crate::error::TinaError::Other(
                    "já existe uma geração ativa".into(),
                ))
            },
            |_| {},
        )
        .await
        .unwrap();
    assert!(outcome.deferred.is_empty());
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "failed");
    cleanup(&path);
}

#[tokio::test]
async fn falha_do_disparo_registra_motivo() {
    let (app, path, _installation, _employee) = app_with_employee("dispatch-fail").await;
    due_once_task(&app, None).await;
    let outcome = app
        .dispatch_due_scheduled_tasks_with(
            |_| async {
                Err(crate::error::TinaError::Validation(
                    "configure a chave NVIDIA".into(),
                ))
            },
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "failed");
    assert!(outcome.dispatched[0]
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("chave NVIDIA"));
    cleanup(&path);
}

#[tokio::test]
async fn tina_ocupada_nao_duplica_conversa_nem_mensagem() {
    // B1 da auditoria da PR #224: no caminho real da Tina, tentativa
    // com outra geração ativa não pode criar uma conversa órfã nova a
    // cada tick. Conversa e mensagem têm IDs determinísticos da
    // ocorrência; ocupado nem anexa, e repetir não duplica.
    let (app, path, _installation, _employee) = app_with_employee("dispatch-tina-busy").await;
    let job = DispatchJob {
        run_id: "ocorrencia-tina-ocupada".into(),
        task_id: "tarefa-tina-ocupada".into(),
        title: "Resumo programado".into(),
        instruction: "Resumir as pendências.".into(),
        employee_id: None,
        employee_name: None,
        scheduled_for: "2026-12-28T12:00:00Z".into(),
    };
    // Outra geração em andamento segura o cadeado do chat.
    let guard = app.chat_generation.lock().await;
    for _ in 0..3 {
        let error = app.execute_scheduled_job(&job).await.unwrap_err();
        assert!(
            matches!(error, crate::error::TinaError::GenerationBusy),
            "ocupado precisa ser reconhecido como fila pelo tipo: {error}"
        );
        assert_eq!(error.to_string(), "já existe uma geração ativa");
        assert_eq!(
            error.ipc_message("chat"),
            "já existe uma geração ativa",
            "a mensagem ao usuário não muda com o erro tipado"
        );
    }
    let sessions = app.owner_list_chats().await.unwrap();
    assert!(
        sessions.is_empty(),
        "ocupado não cria conversa nenhuma (m1: sem conversa vazia órfã)"
    );
    drop(guard);
    // Liberado o cadeado, conversa e instrução nascem juntas, uma
    // única vez. A geração em si falha neste ambiente sem
    // chave/cofre, mas repetir a tentativa não duplica sessão nem
    // mensagem.
    let _ = app.execute_scheduled_job(&job).await;
    let _ = app.execute_scheduled_job(&job).await;
    let sessions = app.owner_list_chats().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title, "Tarefa programada: Resumo programado");
    let messages = app.owner_chat_messages(&sessions[0].id).await.unwrap();
    assert_eq!(messages.len(), 1, "instrução registrada uma única vez");
    assert!(messages[0].content.contains("Resumir as pendências."));
    cleanup(&path);
}

#[tokio::test]
async fn queued_adiada_alem_da_tolerancia_vira_skipped_sem_executar() {
    // B2 da auditoria da PR #224: a tolerância de perda de 30 min vale
    // também para ocorrência já reivindicada. Adiada por conversa
    // ocupada além do limite, ou reivindicada antes de o app fechar e
    // só vista horas depois, ela vira `skipped` com motivo em vez de
    // executar instrução velha fora do horário.
    let (app, path, _installation, _employee) = app_with_employee("dispatch-stale").await;
    let pool = app
        .owner_database(crate::core::authorization::Operation::Write)
        .unwrap()
        .pool()
        .clone();
    let executions = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // Fase 1: adiada por conversa ocupada e depois envelhecida.
    due_once_task(&app, None).await;
    let first = app
        .dispatch_due_scheduled_tasks_with(
            |_| async { Err(crate::error::TinaError::GenerationBusy) },
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!(first.deferred.len(), 1);
    let stale =
        (Utc::now() - Duration::minutes(31)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    sqlx::query("UPDATE scheduled_task_runs SET scheduled_for = ? WHERE status = 'queued'")
        .bind(&stale)
        .execute(&pool)
        .await
        .unwrap();
    let seen = executions.clone();
    let outcome = app
        .dispatch_due_scheduled_tasks_with(
            move |_| {
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok("não deveria rodar".to_string())
                }
            },
            |_| panic!("indicador não pode nascer sem execução"),
        )
        .await
        .unwrap();
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "skipped");
    assert!(outcome.dispatched[0]
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("tolerância de 30 minutos"));
    assert!(outcome.deferred.is_empty());
    // Fase 2: reivindicada e só avaliada muito depois (app fechou
    // entre o claim e o disparo).
    due_once_task(&app, None).await;
    let claim = app.owner_claim_due_scheduled_tasks().await.unwrap();
    assert_eq!(claim.claimed.len(), 1);
    let stale =
        (Utc::now() - Duration::hours(2)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    sqlx::query("UPDATE scheduled_task_runs SET scheduled_for = ? WHERE status = 'queued'")
        .bind(&stale)
        .execute(&pool)
        .await
        .unwrap();
    let seen = executions.clone();
    let outcome = app
        .dispatch_due_scheduled_tasks_with(
            move |_| {
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok("não deveria rodar".to_string())
                }
            },
            |_| panic!("indicador não pode nascer sem execução"),
        )
        .await
        .unwrap();
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "skipped");
    assert_eq!(
        executions.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "ocorrência velha nunca executa"
    );
    cleanup(&path);
}

#[tokio::test]
async fn fronteira_da_tolerancia_no_disparo_igual_ao_claim() {
    // Mesma fronteira do claim: exatamente 30 min depois do horário
    // ainda dispara; um segundo além vira `skipped`.
    let (pool, path) = migrated_pool("grace-boundary").await;
    let (installation, _employee) = seed_chain(&pool, "grace").await;
    let now = at(2026, 12, 28, 12, 0);
    let task = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("Resumo", "09:30"),
        now,
    )
    .await
    .unwrap();
    let outra = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("Outra", "09:30"),
        now,
    )
    .await
    .unwrap();
    for (run_id, key, task) in [("run-no-limite", "a", &task), ("run-alem", "b", &outra)] {
        sqlx::query(
            "INSERT INTO scheduled_task_runs \
             (id, task_id, installation_id, scheduled_for, idempotency_key, \
              status, claimed_at, created_at) \
             VALUES (?, ?, ?, '2026-12-28T12:30:00Z', ?, 'queued', \
                     '2026-12-28T12:30:00Z', '2026-12-28T12:30:00Z')",
        )
        .bind(run_id)
        .bind(&task.id)
        .bind(&installation)
        .bind(format!("{}:{key}", task.id))
        .execute(&pool)
        .await
        .unwrap();
    }
    match begin_dispatch(
        &pool,
        &installation,
        "run-no-limite",
        at(2026, 12, 28, 13, 0),
    )
    .await
    .unwrap()
    {
        BeginDispatch::Started(job) => assert_eq!(job.run_id, "run-no-limite"),
        other => panic!("no limite ainda dispara: {other:?}"),
    }
    match begin_dispatch(
        &pool,
        &installation,
        "run-alem",
        at(2026, 12, 28, 13, 0) + Duration::seconds(1),
    )
    .await
    .unwrap()
    {
        BeginDispatch::Skipped(run) => {
            assert_eq!(run.status, "skipped");
            assert!(run
                .reason
                .as_deref()
                .unwrap_or_default()
                .contains("tolerância de 30 minutos"));
        }
        other => panic!("além do limite não executa: {other:?}"),
    }
    cleanup(&path);
}

#[tokio::test]
async fn verificacoes_concorrentes_nao_marcam_failed_execucao_longa() {
    // B3 da auditoria da PR #224: tick e botão manual concorrentes não
    // podem disputar o disparo. A segunda verificação retorna sem
    // despachar, não marca `failed` uma execução `running` legítima
    // longa da primeira e o `completed` real fica preservado.
    let (app, path, _installation, employee) = app_with_employee("dispatch-concurrent").await;
    due_once_task(&app, Some(employee)).await;
    let pool = app
        .owner_database(crate::core::authorization::Operation::Write)
        .unwrap()
        .pool()
        .clone();
    let app = std::sync::Arc::new(app);
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let executions = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let first_app = app.clone();
    let first_started = started.clone();
    let first_release = release.clone();
    let first_executions = executions.clone();
    let first = tokio::spawn(async move {
        first_app
            .dispatch_due_scheduled_tasks_with(
                move |_| {
                    let started = first_started.clone();
                    let release = first_release.clone();
                    let executions = first_executions.clone();
                    async move {
                        executions.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        started.notify_one();
                        release.notified().await;
                        Ok("Concluída no chat de Lia.".to_string())
                    }
                },
                |_| {},
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .expect("primeira verificação começou a executar");
    // Execução legítima longa: começou há mais de 30 min e segue
    // rodando neste processo.
    let long_ago =
        (Utc::now() - Duration::minutes(31)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    sqlx::query("UPDATE scheduled_task_runs SET started_at = ? WHERE status = 'running'")
        .bind(&long_ago)
        .execute(&pool)
        .await
        .unwrap();
    let second_executions = executions.clone();
    let second = app
        .dispatch_due_scheduled_tasks_with(
            move |_| {
                let executions = second_executions.clone();
                async move {
                    executions.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok("não deveria rodar em dobro".to_string())
                }
            },
            |_| panic!("segunda verificação não inicia trabalho"),
        )
        .await
        .unwrap();
    assert!(
        second.already_running,
        "m2: segunda verificação avisa que já há uma em andamento"
    );
    assert!(second.claimed.is_empty());
    assert!(second.skipped.is_empty());
    assert!(
        second.dispatched.is_empty(),
        "nada de failed por recuperação"
    );
    assert!(second.deferred.is_empty());
    let status: String = sqlx::query_scalar("SELECT status FROM scheduled_task_runs LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "running", "execução longa segue viva");
    release.notify_one();
    let first = first.await.unwrap().unwrap();
    assert!(!first.already_running, "a primeira é quem verifica");
    assert_eq!(first.dispatched.len(), 1);
    assert_eq!(first.dispatched[0].status, "completed");
    assert_eq!(
        executions.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "uma execução só, sem disparo em dobro"
    );
    let status: String = sqlx::query_scalar("SELECT status FROM scheduled_task_runs LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "completed", "completed real preservado");
    cleanup(&path);
}

#[tokio::test]
async fn tina_ocupada_depois_skipped_sem_conversa_vazia_orfa() {
    // m1 da reauditoria da PR #224: tentativa com a Tina ocupada não
    // cria conversa; se a ocorrência depois virar `skipped` por
    // idade, não resta conversa vazia órfã no histórico. Cobre
    // também a conversa vazia determinística que uma versão anterior
    // já tenha criado: ao virar `skipped`, só ela (vazia) é removida.
    let (app, path, _installation, _employee) =
        app_with_employee("dispatch-tina-busy-skipped").await;
    let pool = app
        .owner_database(crate::core::authorization::Operation::Write)
        .unwrap()
        .pool()
        .clone();
    due_once_task(&app, None).await;
    // Conversa ativa do proprietário: tentativa ocupada não pode
    // arquivá-la nem criar outra.
    let manual = app.owner_create_chat("Conversa manual").await.unwrap();
    // Outra geração em andamento segura o cadeado do chat; o caminho
    // real de disparo adia a ocorrência sem criar conversa.
    let guard = app.chat_generation.lock().await;
    let first = app
        .owner_dispatch_due_scheduled_tasks(|_| {})
        .await
        .unwrap();
    assert_eq!(first.deferred.len(), 1, "ocupado volta para a fila");
    assert_eq!(first.deferred[0].status, "queued");
    let sessions = app.owner_list_chats().await.unwrap();
    assert_eq!(sessions.len(), 1, "nenhuma conversa nova nasceu");
    assert_eq!(sessions[0].id, manual.id);
    assert!(sessions[0].archived_at.is_none(), "ativa não arquivou");
    drop(guard);
    // Legado: conversa vazia determinística já existente (tentativa
    // ocupada de versão anterior), arquivada como ficaria.
    let run_id = first.deferred[0].id.clone();
    let legacy_id = crate::scheduled_message_id(&run_id, "session");
    sqlx::query(
        "INSERT INTO chat_sessions(id, installation_id, title, archived_at) \
         SELECT ?, installation_id, 'Tarefa programada: Resumo programado', \
                datetime('now') FROM scheduled_task_runs WHERE id = ?",
    )
    .bind(&legacy_id)
    .bind(&run_id)
    .execute(&pool)
    .await
    .unwrap();
    // A ocorrência envelhece além da tolerância e vira `skipped`.
    let stale =
        (Utc::now() - Duration::minutes(31)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    sqlx::query("UPDATE scheduled_task_runs SET scheduled_for = ? WHERE status = 'queued'")
        .bind(&stale)
        .execute(&pool)
        .await
        .unwrap();
    let outcome = app
        .owner_dispatch_due_scheduled_tasks(|_| panic!("indicador não pode nascer sem execução"))
        .await
        .unwrap();
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "skipped");
    assert!(outcome.dispatched[0]
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("tolerância de 30 minutos"));
    // Sem conversa vazia órfã: só a manual, intacta e ativa.
    let sessions = app.owner_list_chats().await.unwrap();
    assert_eq!(sessions.len(), 1, "conversa vazia legada removida");
    assert_eq!(sessions[0].id, manual.id);
    assert!(sessions[0].archived_at.is_none());
    let empty: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_sessions s \
         WHERE NOT EXISTS (SELECT 1 FROM chat_messages m \
                           WHERE m.session_id = s.id \
                             AND m.installation_id = s.installation_id)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(empty, 1, "só a manual (ainda sem mensagem) resta");
    cleanup(&path);
}

#[tokio::test]
async fn cancelar_running_sinaliza_e_historico_vira_cancelled() {
    // Cancelamento ponta a ponta no disparo: a execução está
    // `running` com trabalho ativo, o proprietário pede o
    // cancelamento (retorno ainda `running`, sem declarar
    // cancelada antes da confirmação), a geração para com o erro
    // tipado e o histórico registra `cancelled` com motivo próprio,
    // distinguível de falha. Depois, a próxima ocorrência dispara
    // normalmente: nenhum cadeado fica preso.
    let (app, path, _installation, _employee) = app_with_employee("cancel-running").await;
    due_once_task(&app, None).await;
    let app = std::sync::Arc::new(app);
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let dispatch_app = app.clone();
    let dispatch_started = started.clone();
    let dispatch_release = release.clone();
    let dispatch = tokio::spawn(async move {
        dispatch_app
            .dispatch_due_scheduled_tasks_with(
                move |_| {
                    let started = dispatch_started.clone();
                    let release = dispatch_release.clone();
                    async move {
                        started.notify_one();
                        release.notified().await;
                        Err(crate::error::TinaError::GenerationCancelled)
                    }
                },
                |_| {},
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .expect("execução começou");
    let runs = app.owner_scheduled_task_runs(None, 10).await.unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "running");
    let run_id = runs[0].id.clone();
    let requested = app
        .owner_cancel_scheduled_task_run(&run_id)
        .await
        .expect("cancelar running com trabalho ativo");
    assert_eq!(
        requested.status, "running",
        "pedido sinalizado não declara cancelada antes da confirmação"
    );
    release.notify_one();
    let outcome = dispatch.await.unwrap().unwrap();
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "cancelled");
    assert!(outcome.dispatched[0]
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("Cancelada pelo proprietário"));
    assert!(outcome.dispatched[0].finished_at.is_some());
    // Cancelar de novo, já encerrada: recusa sem fingir sucesso e
    // sem tocar o desfecho registrado.
    assert!(app.owner_cancel_scheduled_task_run(&run_id).await.is_err());
    let runs = app.owner_scheduled_task_runs(None, 10).await.unwrap();
    assert_eq!(runs[0].status, "cancelled");
    // A próxima ocorrência consegue começar e concluir.
    due_once_task(&app, None).await;
    let outcome = app
        .dispatch_due_scheduled_tasks_with(
            |_| async { Ok("Concluída na conversa da Tina.".to_string()) },
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!(outcome.dispatched.len(), 1);
    assert_eq!(outcome.dispatched[0].status, "completed");
    cleanup(&path);
}

#[tokio::test]
async fn corrida_conclusao_antes_do_cancelamento_vence() {
    // Quem termina primeiro vence: o cancelamento foi pedido, mas o
    // trabalho concluiu antes de a geração observar o sinal. O
    // histórico registra `completed` e o cancelamento posterior é
    // recusado, sem sobrescrever o desfecho.
    let (app, path, _installation, _employee) = app_with_employee("cancel-race").await;
    due_once_task(&app, None).await;
    let app = std::sync::Arc::new(app);
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let dispatch_app = app.clone();
    let dispatch_started = started.clone();
    let dispatch_release = release.clone();
    let dispatch = tokio::spawn(async move {
        dispatch_app
            .dispatch_due_scheduled_tasks_with(
                move |_| {
                    let started = dispatch_started.clone();
                    let release = dispatch_release.clone();
                    async move {
                        started.notify_one();
                        release.notified().await;
                        Ok("Concluída antes do cancelamento.".to_string())
                    }
                },
                |_| {},
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .expect("execução começou");
    let run_id = app.owner_scheduled_task_runs(None, 10).await.unwrap()[0]
        .id
        .clone();
    app.owner_cancel_scheduled_task_run(&run_id).await.unwrap();
    release.notify_one();
    let outcome = dispatch.await.unwrap().unwrap();
    assert_eq!(outcome.dispatched[0].status, "completed");
    assert!(app.owner_cancel_scheduled_task_run(&run_id).await.is_err());
    assert_eq!(
        app.owner_scheduled_task_runs(None, 10).await.unwrap()[0].status,
        "completed"
    );
    cleanup(&path);
}

#[tokio::test]
async fn cancelar_fora_de_andamento_escopo_e_sessao() {
    let (app, path, installation, _employee) = app_with_employee("cancel-scope").await;
    let pool = app
        .owner_database(crate::core::authorization::Operation::Write)
        .unwrap()
        .pool()
        .clone();
    // Na fila: recusa definida, sem fingir sucesso, e a ocorrência
    // continua aguardando disparo.
    due_once_task(&app, None).await;
    let claim = app.owner_claim_due_scheduled_tasks().await.unwrap();
    assert_eq!(claim.claimed.len(), 1);
    let queued_id = claim.claimed[0].id.clone();
    let error = app
        .owner_cancel_scheduled_task_run(&queued_id)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("em andamento"),
        "recusa nomeia o estado exigido: {error}"
    );
    assert_eq!(
        app.owner_scheduled_task_runs(None, 10).await.unwrap()[0].status,
        "queued"
    );
    // Inexistente e de outra instalação: mesma resposta, sem vazar
    // existência nem estado da outra instalação.
    let missing = app
        .owner_cancel_scheduled_task_run("nao-existe")
        .await
        .unwrap_err()
        .to_string();
    let (other_installation, _other_employee) = seed_chain(&pool, "cancel-other").await;
    let other_task = create_scheduled_task(
        &pool,
        &other_installation,
        &other_installation.replace("-installation", "-owner"),
        &daily("De outra instalação", "09:30"),
        at(2026, 12, 28, 12, 0),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO scheduled_task_runs \
         (id, task_id, installation_id, scheduled_for, idempotency_key, \
          status, claimed_at, started_at, created_at) \
         VALUES ('run-outra', ?, ?, '2026-12-28T12:30:00Z', 'outra:1', \
                 'running', '2026-12-28T12:30:00Z', '2026-12-28T12:30:01Z', \
                 '2026-12-28T12:30:00Z')",
    )
    .bind(&other_task.id)
    .bind(&other_installation)
    .execute(&pool)
    .await
    .unwrap();
    let foreign = app
        .owner_cancel_scheduled_task_run("run-outra")
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(missing, foreign, "sem oráculo de existência/escopo");
    let foreign_status: String =
        sqlx::query_scalar("SELECT status FROM scheduled_task_runs WHERE id = 'run-outra'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        foreign_status, "running",
        "nada foi sinalizado fora do escopo"
    );
    // `running` sem trabalho ativo neste processo (interrompida por
    // fechamento do app): recusa honesta, sem declarar cancelada.
    sqlx::query(
        "UPDATE scheduled_task_runs SET status = 'running', \
         started_at = '2026-12-28T12:30:01Z' WHERE id = ?",
    )
    .bind(&queued_id)
    .execute(&pool)
    .await
    .unwrap();
    let error = app
        .owner_cancel_scheduled_task_run(&queued_id)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("não está ativa neste processo"),
        "motivo exato da recusa: {error}"
    );
    assert_eq!(
        app.owner_scheduled_task_runs(None, 10).await.unwrap()[0].status,
        "running"
    );
    let _ = installation;
    cleanup(&path);
}

#[tokio::test]
async fn migration_047_preserva_historico_e_aceita_cancelled() {
    // Banco descartável parado na 046, com histórico existente: a
    // 047 reconstrói a tabela sem perder linhas, passa a aceitar
    // `cancelled`, continua recusando status desconhecido e mantém
    // a trigger de escopo da 046.
    use sqlx::migrate::{Migration, Migrator};
    use std::borrow::Cow;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-scheduled-047-{timestamp}.db"));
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
    let through_046 = Migrator {
        migrations: Cow::Owned(
            sqlx::migrate!("./migration")
                .iter()
                .filter(|m| m.version <= 46 && !m.migration_type.is_down_migration())
                .cloned()
                .collect::<Vec<Migration>>(),
        ),
        ..Migrator::DEFAULT
    };
    through_046.run(&pool).await.unwrap();
    let (installation, _employee) = seed_chain(&pool, "mig047").await;
    let (other_installation, _other) = seed_chain(&pool, "mig047b").await;
    let task = create_scheduled_task(
        &pool,
        &installation,
        &installation.replace("-installation", "-owner"),
        &daily("Histórico", "09:30"),
        at(2026, 12, 28, 12, 0),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO scheduled_task_runs \
         (id, task_id, installation_id, scheduled_for, idempotency_key, \
          status, reason, claimed_at, started_at, finished_at, created_at) \
         VALUES ('run-antiga', ?, ?, '2026-12-28T12:30:00Z', 'antiga:1', \
                 'failed', 'motivo antigo', '2026-12-28T12:30:00Z', \
                 '2026-12-28T12:30:01Z', '2026-12-28T12:31:00Z', \
                 '2026-12-28T12:30:00Z')",
    )
    .bind(&task.id)
    .bind(&installation)
    .execute(&pool)
    .await
    .unwrap();
    // Na 046, `cancelled` ainda é recusado pelo CHECK.
    assert!(sqlx::query(
        "INSERT INTO scheduled_task_runs \
         (id, task_id, installation_id, scheduled_for, idempotency_key, \
          status, created_at) \
         VALUES ('run-cedo', ?, ?, '2026-12-29T12:30:00Z', 'cedo:1', \
                 'cancelled', '2026-12-29T12:30:00Z')",
    )
    .bind(&task.id)
    .bind(&installation)
    .execute(&pool)
    .await
    .is_err());
    // Aplica o restante (047) sobre o banco com dados.
    sqlx::migrate!("./migration").run(&pool).await.unwrap();
    let runs = list_scheduled_task_runs(&pool, &installation, Some(&task.id), 50)
        .await
        .unwrap();
    assert_eq!(runs.len(), 1, "histórico preservado na reconstrução");
    assert_eq!(runs[0].status, "failed");
    assert_eq!(runs[0].reason.as_deref(), Some("motivo antigo"));
    // Agora `cancelled` é aceito e status desconhecido segue recusado.
    sqlx::query(
        "INSERT INTO scheduled_task_runs \
         (id, task_id, installation_id, scheduled_for, idempotency_key, \
          status, reason, finished_at, created_at) \
         VALUES ('run-cancelada', ?, ?, '2026-12-29T12:30:00Z', 'cancelada:1', \
                 'cancelled', 'Cancelada pelo proprietário.', \
                 '2026-12-29T12:31:00Z', '2026-12-29T12:30:00Z')",
    )
    .bind(&task.id)
    .bind(&installation)
    .execute(&pool)
    .await
    .unwrap();
    assert!(sqlx::query(
        "INSERT INTO scheduled_task_runs \
         (id, task_id, installation_id, scheduled_for, idempotency_key, \
          status, created_at) \
         VALUES ('run-invalida', ?, ?, '2026-12-30T12:30:00Z', 'invalida:1', \
                 'explodiu', '2026-12-30T12:30:00Z')",
    )
    .bind(&task.id)
    .bind(&installation)
    .execute(&pool)
    .await
    .is_err());
    // Trigger de escopo recriada: execução fora da instalação da
    // tarefa continua recusada.
    assert!(sqlx::query(
        "INSERT INTO scheduled_task_runs \
         (id, task_id, installation_id, scheduled_for, idempotency_key, \
          status, created_at) \
         VALUES ('run-cruzada', ?, ?, '2026-12-31T12:30:00Z', 'cruzada:1', \
                 'queued', '2026-12-31T12:30:00Z')",
    )
    .bind(&task.id)
    .bind(&other_installation)
    .execute(&pool)
    .await
    .is_err());
    cleanup(&path_str);
}

/// Lacuna (a) do item 3 do follow-up de auditoria: criar, pausar,
/// retomar e remover tarefa programada gera evento organizacional de
/// sucesso na mesma transação, com autoria do proprietário e metadados
/// mínimos (sem título nem instrução). Falha de validação, de estado ou
/// de autoria não gera evento de sucesso enganoso.
#[tokio::test]
async fn alteracoes_da_agenda_geram_evento_organizacional_do_proprietario() {
    let (pool, path) = migrated_pool("audit-agenda").await;
    let (installation, employee) = seed_chain(&pool, "audit-agenda").await;
    let owner = "audit-agenda-owner";
    let now = at(2026, 12, 28, 12, 0);
    let input = NewScheduledTask {
        title: "Título sigiloso da agenda".into(),
        instruction: "Instrução sigilosa que não pode ir para a auditoria.".into(),
        employee_id: Some(employee.clone()),
        kind: ScheduleKind::Daily,
        run_at: None,
        time_of_day: Some("09:30".into()),
        weekday: None,
    };
    let task = create_scheduled_task(&pool, &installation, owner, &input, now)
        .await
        .unwrap();
    pause_scheduled_task(&pool, &installation, owner, &task.id, now)
        .await
        .unwrap();
    resume_scheduled_task(&pool, &installation, owner, &task.id, now)
        .await
        .unwrap();
    remove_scheduled_task(&pool, &installation, owner, &task.id, now)
        .await
        .unwrap();

    let events: Vec<(
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
    )> = sqlx::query_as(
        "SELECT action, actor_type, actor_id, company_id, metadata_json \
             FROM organizational_audit_events \
             WHERE installation_id = ? AND entity_type = 'scheduled_task' \
               AND entity_id = ? AND outcome = 'success' ORDER BY rowid",
    )
    .bind(&installation)
    .bind(&task.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let actions: Vec<&str> = events.iter().map(|event| event.0.as_str()).collect();
    assert_eq!(
        actions,
        [
            "scheduled_task_create",
            "scheduled_task_pause",
            "scheduled_task_resume",
            "scheduled_task_remove"
        ]
    );
    for event in &events {
        assert_eq!(event.1.as_deref(), Some("owner"));
        assert_eq!(event.2.as_deref(), Some(owner));
        assert_eq!(event.3.as_deref(), Some("audit-agenda-company"));
        assert!(
            event.4.contains("\"schedule_kind\":\"daily\""),
            "{}",
            event.4
        );
        assert!(event.4.contains(&employee), "{}", event.4);
        assert!(
            !event.4.contains("sigiloso"),
            "metadado vazou conteúdo: {}",
            event.4
        );
        assert!(
            !event.4.contains("sigilosa"),
            "metadado vazou conteúdo: {}",
            event.4
        );
    }

    // Falhas não geram evento de sucesso: estado inválido, remoção
    // repetida, funcionário inexistente e autoria que não é a do
    // proprietário da instalação.
    assert!(
        pause_scheduled_task(&pool, &installation, owner, &task.id, now)
            .await
            .is_err()
    );
    assert!(
        remove_scheduled_task(&pool, &installation, owner, &task.id, now)
            .await
            .is_err()
    );
    let ghost = NewScheduledTask {
        employee_id: Some("funcionario-fantasma".into()),
        ..input.clone()
    };
    assert!(
        create_scheduled_task(&pool, &installation, owner, &ghost, now)
            .await
            .is_err()
    );
    assert!(
        create_scheduled_task(&pool, &installation, "intruso", &input, now)
            .await
            .is_err()
    );
    let success_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'scheduled_task' \
           AND outcome = 'success'",
    )
    .bind(&installation)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(success_events, 4, "falha não pode gerar evento de sucesso");
    let tasks: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM scheduled_tasks WHERE installation_id = ?")
            .bind(&installation)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(tasks, 1, "criação recusada não pode deixar tarefa parcial");
    cleanup(&path);
}
