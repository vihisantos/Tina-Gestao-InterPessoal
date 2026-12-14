//! Testes de evasão da migration 035 (auditoria da PR #140, F1–F11).
//!
//! Cada teste reproduz por SQL direto um ataque descrito na auditoria
//! independente e prova a rejeição pós-035, além de provar que o fluxo
//! legítimo (supersessão, decisão, autorização e execução de plano)
//! continua funcionando. Bancos são descartáveis e criados pelas próprias
//! migrations do repositório.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use sqlx::migrate::{Migration, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::error::TinaError;
use crate::infra::AgentModelProfileRepository;
use crate::orchestration::store;
use crate::{Database, TinaApp};

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tina-035-{}-{}", name, uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn raw_pool(path: &Path) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_secs(5))
                .foreign_keys(true),
        )
        .await
        .unwrap()
}

fn migrator_through(through: i64) -> Migrator {
    let migrations: Vec<Migration> = sqlx::migrate!("./migration")
        .iter()
        .filter(|m| m.version <= through && !m.migration_type.is_down_migration())
        .cloned()
        .collect();
    Migrator {
        migrations: Cow::Owned(migrations),
        ..Migrator::DEFAULT
    }
}

async fn exec(pool: &SqlitePool, sql: &str) {
    sqlx::query(sql).execute(pool).await.unwrap();
}

async fn exec_err(pool: &SqlitePool, sql: &str) {
    let result = sqlx::query(sql).execute(pool).await;
    assert!(result.is_err(), "escrita deveria ser rejeitada: {sql}");
}

/// Semeia instalação, empresa, departamento, sessões e mensagens mínimas.
async fn seed(pool: &SqlitePool, installation: &str) {
    exec(
        pool,
        &format!(
            "INSERT INTO companies(id,installation_id,name,status,kind) VALUES ('C1','{installation}','Empresa','active','business')"
        ),
    )
    .await;
    exec(
        pool,
        "INSERT INTO departments(id,company_id,name,code,status) VALUES ('D1','C1','Departamento','DP','active')",
    )
    .await;
    for session in ["S1", "S2"] {
        exec(
            pool,
            &format!(
                "INSERT INTO chat_sessions(id,installation_id,title) VALUES ('{session}','{installation}','Conversa')"
            ),
        )
        .await;
    }
    for (id, session) in [
        ("u1", "S1"),
        ("m1", "S1"),
        ("u2", "S1"),
        ("m2", "S1"),
        ("u3", "S2"),
        ("m3", "S2"),
        ("u4", "S1"),
        ("m4", "S1"),
        ("u5", "S1"),
        ("m5", "S1"),
        ("u6", "S1"),
        ("m6", "S1"),
        ("u7", "S1"),
        ("m7", "S1"),
        ("u8", "S1"),
        ("m8", "S1"),
    ] {
        exec(
            pool,
            &format!(
                "INSERT INTO chat_messages(id,session_id,installation_id,role,content) VALUES ('{id}','{session}','{installation}','user','texto')"
            ),
        )
        .await;
    }
}

fn dept_sql(id: &str, user: &str, message: &str, installation: &str) -> String {
    format!(
        "INSERT INTO chat_department_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,name,code) VALUES ('{id}','{installation}','S1','{user}','{message}','C1','Empresa','business','Nome {id}','COD{id}')"
    )
}

fn org_sql(id: &str, user: &str, message: &str, installation: &str) -> String {
    format!(
        "INSERT INTO chat_organization_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,name,organization_kind,reason) VALUES ('{id}','{installation}','S1','{user}','{message}','Organização {id}','business','motivo')"
    )
}

fn pos_sql(id: &str, user: &str, message: &str, installation: &str) -> String {
    format!(
        "INSERT INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason) VALUES ('{id}','{installation}','S1','{user}','{message}','C1','Empresa','business','D1','Departamento','Cargo {id}',1,'descrição','motivo')"
    )
}

async fn fresh_app(name: &str) -> (TinaApp, PathBuf, String) {
    let dir = tmp(name);
    let path = dir.join("tina.db");
    let installation = format!("inst-{name}");
    let app = TinaApp::initialize_at(&path, &installation, &format!("owner-{name}"))
        .await
        .unwrap();
    seed(app.database().pool(), &installation).await;
    (app, dir, installation)
}

#[tokio::test]
async fn proposal_supersession_chain_still_works_and_evasions_are_rejected() {
    let (app, dir, installation) = fresh_app("proposals").await;
    let pool = app.database().pool();

    // Fluxo legítimo: cadeia dept -> org -> dept (D2) e cargo -> cargo.
    exec(pool, &dept_sql("A1", "u1", "m1", &installation)).await;
    exec(pool, &org_sql("O1", "u2", "m2", &installation)).await;
    let row: (String, Option<String>) = sqlx::query_as(
        "SELECT lifecycle_status,superseded_by FROM chat_department_proposals WHERE id='A1'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(row, ("superseded".to_string(), Some("O1".to_string())));
    exec(pool, &dept_sql("A2", "u4", "m4", &installation)).await;
    exec(pool, &pos_sql("P1", "u5", "m5", &installation)).await;
    exec(pool, &pos_sql("P2", "u6", "m6", &installation)).await;
    let row: (String, Option<String>) = sqlx::query_as(
        "SELECT lifecycle_status,superseded_by FROM chat_position_proposals WHERE id='P1'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(row, ("superseded".to_string(), Some("P2".to_string())));

    // F1: alvo inexistente, de família errada e futuro.
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET superseded_by='NOPE' WHERE id='P1'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET superseded_by='A2' WHERE id='P1'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET superseded_by='FUTURO' WHERE id='P1'",
    )
    .await;
    exec_err(
        pool,
        "INSERT INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason,lifecycle_status,status,superseded_by) VALUES ('PX','inst-proposals','S1','u7','m7','C1','Empresa','business','D1','Departamento','Cargo X',1,'d','r','superseded','rejected','NOPE')",
    )
    .await;

    // F2: mover escopo/mensagem/id não lava elo inválido.
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET session_id='S2' WHERE id='P1'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET proposal_message_id='m8' WHERE id='P1'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET id='P2X' WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET name='Outro' WHERE id='P1'",
    )
    .await;

    // F3: ressuscitar pendente e duplicar pendente dept+org.
    exec_err(
        pool,
        "UPDATE chat_department_proposals SET lifecycle_status='pending',status='pending',superseded_by=NULL WHERE id='A1'",
    )
    .await;

    // F4: DELETE e REPLACE sem rastro.
    exec_err(pool, "DELETE FROM chat_position_proposals WHERE id='P2'").await;
    exec_err(
        pool,
        "INSERT OR REPLACE INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason) VALUES ('P2','inst-proposals','S1','u8','m8','C1','Empresa','business','D1','Departamento','X',1,'d','r')",
    )
    .await;
    exec_err(
        pool,
        "INSERT OR REPLACE INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason) VALUES ('PNOVO','inst-proposals','S1','u5','m8','C1','Empresa','business','D1','Departamento','X',1,'d','r')",
    )
    .await;

    // F8: elo residual e status dessincronizado.
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET superseded_by='P2' WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET status='pending' WHERE id='P1'",
    )
    .await;

    // Decisão legítima continua funcionando.
    exec(
        pool,
        "UPDATE chat_position_proposals SET lifecycle_status='approved',status='approved',decided_at=datetime('now') WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET lifecycle_status='pending',status='pending' WHERE id='P2'",
    )
    .await;

    app.database().pool().close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn audit_events_and_plan_guards_reject_tampering() {
    let (app, dir, installation) = fresh_app("plans").await;
    let pool = app.database().pool();

    // F5: REPLACE sobre evento de auditoria.
    let event: String = sqlx::query_scalar("SELECT id FROM organizational_audit_events LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();
    exec_err(
        pool,
        &format!(
            "INSERT OR REPLACE INTO organizational_audit_events(id,installation_id,entity_type,entity_id,action,outcome) VALUES ('{event}','{installation}','x','y','adulterado','success')"
        ),
    )
    .await;

    // Plano legítimo via SQL: criar, autorizar, executar, concluir.
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PL1','{installation}','S1','u1','awaiting_authorization','fp1','[]',1)"
        ),
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plan_steps(id,plan_id,installation_id,session_id,step_index,tool_call_id,tool_name,arguments_json,depends_on_json,effects_json,idempotency_key,state) VALUES ('ST1','PL1','{installation}','S1',0,'tc1','create_department','{{}}','[]','[]','ik1','planned')"
        ),
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plan_events(id,plan_id,installation_id,action,detail_json) VALUES ('EV1','PL1','{installation}','planned','{{}}')"
        ),
    )
    .await;

    // F6: fingerprint e fingerprint autorizado divergente.
    exec_err(
        pool,
        "UPDATE chat_tool_plans SET fingerprint='fpX' WHERE id='PL1'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_tool_plans SET state='authorized',authorized_fingerprint='outro' WHERE id='PL1'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='authorized',authorized_fingerprint='fp1',decided_at=datetime('now') WHERE id='PL1'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plan_steps SET state='authorized' WHERE id='ST1'",
    )
    .await;

    // F6: argumentos pós-autorização, DELETE/REPLACE de etapa e evento.
    exec_err(
        pool,
        "UPDATE chat_tool_plan_steps SET arguments_json='{\"x\":1}' WHERE id='ST1'",
    )
    .await;
    exec_err(pool, "DELETE FROM chat_tool_plan_steps WHERE id='ST1'").await;
    exec_err(
        pool,
        &format!(
            "INSERT OR REPLACE INTO chat_tool_plan_steps(id,plan_id,installation_id,session_id,step_index,tool_call_id,tool_name,arguments_json,depends_on_json,effects_json,idempotency_key,state) VALUES ('ST1','PL1','{installation}','S1',0,'tc1','t','{{}}','[]','[]','ik1','planned')"
        ),
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_tool_plan_events SET action='x' WHERE id='EV1'",
    )
    .await;
    exec_err(
        pool,
        &format!(
            "INSERT OR REPLACE INTO chat_tool_plan_events(id,plan_id,installation_id,action,detail_json) VALUES ('EV1','PL1','{installation}','adulterado','{{}}')"
        ),
    )
    .await;
    exec_err(
        pool,
        &format!(
            "INSERT INTO chat_tool_plan_steps(id,plan_id,installation_id,session_id,step_index,tool_call_id,tool_name,arguments_json,depends_on_json,effects_json,idempotency_key,state) VALUES ('ST9','PL1','{installation}','S2',1,'tc9','t','{{}}','[]','[]','ik9','planned')"
        ),
    )
    .await;

    // F6: superseded_by de plano para outra sessão.
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PL2','{installation}','S2','u3','awaiting_authorization','fp2','[]',1)"
        ),
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_tool_plans SET state='superseded',superseded_by='PL2' WHERE id='PL1'",
    )
    .await;

    // Fluxo legítimo de execução e imutabilidade terminal.
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='running' WHERE id='PL1'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plan_steps SET state='running',attempts=1 WHERE id='ST1'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plan_steps SET state='executed',result_json='{}' WHERE id='ST1'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='completed',finished_at=datetime('now') WHERE id='PL1'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_tool_plans SET last_error='x' WHERE id='PL1'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_tool_plan_steps SET result_json='{\"x\":1}' WHERE id='ST1'",
    )
    .await;

    app.database().pool().close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn step_completion_guards_and_session_guard_hold() {
    let (app, dir, installation) = fresh_app("guards").await;
    let pool = app.database().pool();
    let owner = app.config().owner_uuid.clone();

    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PL1','{installation}','S1','u1','awaiting_authorization','fp1','[]',1)"
        ),
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plan_steps(id,plan_id,installation_id,session_id,step_index,tool_call_id,tool_name,arguments_json,depends_on_json,effects_json,idempotency_key,state) VALUES ('ST1','PL1','{installation}','S1',0,'tc1','create_department','{{}}','[]','[]','ik1','planned')"
        ),
    )
    .await;

    // F10: guarda de sessão falhando aborta a autorização sem gravar nada.
    let denied = store::authorize_plan(
        pool,
        &installation,
        &owner,
        "S1",
        "PL1",
        "fp1",
        true,
        &|| Err(TinaError::Unauthorized("sessão expirada".into())),
    )
    .await;
    assert!(denied.is_err());
    let state: String = sqlx::query_scalar("SELECT state FROM chat_tool_plans WHERE id='PL1'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(state, "awaiting_authorization");

    let authorized = store::authorize_plan(
        pool,
        &installation,
        &owner,
        "S1",
        "PL1",
        "fp1",
        true,
        &|| Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(authorized.state, "authorized");

    // F11: etapa cancelada durante a execução não volta a executed.
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='running' WHERE id='PL1'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plan_steps SET state='running',attempts=1 WHERE id='ST1'",
    )
    .await;
    exec(pool, "UPDATE chat_tool_plan_steps SET state='cancelled',finished_at=datetime('now') WHERE id='ST1'").await;
    let applied = store::complete_step(
        pool,
        &installation,
        "PL1",
        "ST1",
        &json!({"status": "ok"}),
        "m1",
    )
    .await
    .unwrap();
    assert!(
        !applied,
        "complete_step não pode ressuscitar etapa cancelada"
    );
    let state: String = sqlx::query_scalar("SELECT state FROM chat_tool_plan_steps WHERE id='ST1'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(state, "cancelled");

    app.database().pool().close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn executable_profile_rejects_model_outside_catalog() {
    let (app, dir, installation) = fresh_app("catalog").await;
    app.unlock_owner_for_test().unwrap();
    let pool = app.database().pool();
    let owner = app.config().owner_uuid.clone();

    use crate::infra::{
        CompanyRepository, DepartmentRepository, EmployeeRepository, PositionRepository,
    };
    let company = CompanyRepository::new(pool)
        .create(&installation, "Empresa catálogo")
        .await
        .unwrap();
    let department = DepartmentRepository::new(pool)
        .create(&company.id, "D-9", "Departamento catálogo", None)
        .await
        .unwrap();
    let position = PositionRepository::new(pool)
        .create(&department.id, "Cargo catálogo", 1, 1, None)
        .await
        .unwrap();
    let employee = EmployeeRepository::new(pool)
        .create(&position.id, "Funcionário catálogo", None, None)
        .await
        .unwrap();
    app.owner_approve_agent_model(
        &employee.id,
        &company.id,
        &department.id,
        &position.id,
        "nvidia/nemotron-3.5-bolt-e4b",
        "aprovação em teste",
    )
    .await
    .unwrap();

    let repository = AgentModelProfileRepository::new(pool);
    let found = repository
        .find_executable_for_employee(&installation, &owner, &employee.id)
        .await
        .unwrap();
    assert!(found.is_some(), "modelo do catálogo deve ser executável");

    // F9: modelo fora do catálogo gravado fora do caminho de aprovação
    // (ex.: removido do catálogo em versão futura) não executa.
    exec(
        pool,
        "UPDATE agent_model_profiles SET nvidia_model_id='nvidia/modelo-fora-do-catalogo'",
    )
    .await;
    let found = repository
        .find_executable_for_employee(&installation, &owner, &employee.id)
        .await
        .unwrap();
    assert!(found.is_none(), "modelo fora do catálogo não pode executar");

    app.database().pool().close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upgrade_to_035_repairs_damage_from_pre_035_holes() {
    let dir = tmp("upgrade");
    let path = dir.join("tina.db");
    let installation = "inst-upgrade";
    {
        let pool = raw_pool(&path).await;
        migrator_through(34).run(&pool).await.unwrap();
        exec(
            &pool,
            &format!(
                "INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('{installation}','Upgrade','/tmp/upgrade','0.1.0','owner-upgrade')"
            ),
        )
        .await;
        seed(&pool, installation).await;
        exec(&pool, &dept_sql("A1", "u1", "m1", installation)).await;
        exec(&pool, &org_sql("O1", "u2", "m2", installation)).await;
        exec(&pool, &pos_sql("P1", "u5", "m5", installation)).await;
        exec(&pool, &pos_sql("P2", "u6", "m6", installation)).await;
        // Danos explorando os furos pré-035 (F1/F3/F6).
        exec(
            &pool,
            "UPDATE chat_department_proposals SET lifecycle_status='pending',status='pending' WHERE id='A1'",
        )
        .await;
        exec(
            &pool,
            "UPDATE chat_position_proposals SET superseded_by='NOPE' WHERE id='P1'",
        )
        .await;
        exec(
            &pool,
            "UPDATE chat_position_proposals SET superseded_by='A1' WHERE id='P2'",
        )
        .await;
        exec(
            &pool,
            &format!(
                "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,authorized_fingerprint,calls_json,steps_count) VALUES ('PL1','{installation}','S1','u1','authorized','fpADULTERADO','fp1','[]',1)"
            ),
        )
        .await;
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    let pool = db.pool();

    // Journal final e D2 restaurada.
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(versions, (1..=32).chain([34, 35]).collect::<Vec<_>>());
    let pendentes: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM chat_department_proposals WHERE session_id='S1' AND lifecycle_status='pending') + (SELECT COUNT(*) FROM chat_organization_proposals WHERE session_id='S1' AND lifecycle_status='pending')",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(pendentes, 1, "D2: uma única pendente dept+org após a 035");

    // Elos reparados sem apagar linhas.
    let p1: Option<String> =
        sqlx::query_scalar("SELECT superseded_by FROM chat_position_proposals WHERE id='P1'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(p1, Some("P2".to_string()));
    let p2: (String, Option<String>) = sqlx::query_as(
        "SELECT lifecycle_status,superseded_by FROM chat_position_proposals WHERE id='P2'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(p2, ("pending".to_string(), None));
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM chat_department_proposals), (SELECT COUNT(*) FROM chat_position_proposals)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 2), "saneamento não apaga linhas");

    // Fingerprint restaurado a partir do autorizado.
    let fingerprint: String =
        sqlx::query_scalar("SELECT fingerprint FROM chat_tool_plans WHERE id='PL1'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(fingerprint, "fp1");

    // E os furos fecham após o upgrade.
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET superseded_by='NOPE' WHERE id='P1'",
    )
    .await;
    exec_err(pool, "DELETE FROM chat_position_proposals WHERE id='P2'").await;

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
