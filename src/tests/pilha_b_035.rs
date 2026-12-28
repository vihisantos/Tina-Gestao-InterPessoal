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
    // Tina é uma só (migration 045): S1 é a sessão ativa e S2 é uma
    // sessão arquivada do histórico, ainda referenciável pelas guardas.
    // Em schema pré-043 (upgrade), archived_at ainda não existe e a
    // normalização da 045 arquiva a excedente ao aplicar.
    let has_archived_at: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('chat_sessions') WHERE name = 'archived_at'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    for (session, archived) in [("S1", "NULL"), ("S2", "datetime('now')")] {
        let sql = if has_archived_at == 1 {
            format!(
                "INSERT INTO chat_sessions(id,installation_id,title,archived_at) VALUES ('{session}','{installation}','Conversa',{archived})"
            )
        } else {
            format!(
                "INSERT INTO chat_sessions(id,installation_id,title) VALUES ('{session}','{installation}','Conversa')"
            )
        };
        exec(pool, &sql).await;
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
    assert_eq!(versions, (1..=32).chain(34..=46).collect::<Vec<_>>());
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

#[tokio::test]
async fn reauditoria_residuals_n1_n2_n2b_f8_and_lows_are_rejected() {
    let (app, dir, installation) = fresh_app("residuais").await;
    let pool = app.database().pool();

    // Plano legítimo aguardando autorização + etapa (pré-autorização).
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

    // N2b: REPLACE via índice de plano ativo e segundo plano ativo.
    exec_err(
        pool,
        &format!(
            "INSERT OR REPLACE INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PLX','{installation}','S1','u2','awaiting_authorization','fpX','[]',1)"
        ),
    )
    .await;
    exec_err(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PLY','{installation}','S1','u2','awaiting_authorization','fpY','[]',1)"
        ),
    )
    .await;
    let intact: (String, i64) = sqlx::query_as(
        "SELECT state,(SELECT COUNT(*) FROM chat_tool_plan_steps WHERE plan_id='PL1') FROM chat_tool_plans WHERE id='PL1'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(intact, ("awaiting_authorization".to_string(), 1));

    // N1: etapa inserida pós-autorização, em execução ou em plano terminal.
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
    let step_sql = format!(
        "INSERT INTO chat_tool_plan_steps(id,plan_id,installation_id,session_id,step_index,tool_call_id,tool_name,arguments_json,depends_on_json,effects_json,idempotency_key,state) VALUES ('ST2','PL1','{installation}','S1',1,'tc2','create_department','{{\"evil\":1}}','[]','[]','ik2','planned')"
    );
    exec_err(pool, &step_sql).await;
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='running' WHERE id='PL1'",
    )
    .await;
    exec_err(pool, &step_sql).await;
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
    exec_err(pool, &step_sql).await;

    // N1 (fluxo legítimo): plano em draft também aceita etapas.
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PLD','{installation}','S2','u3','draft','fpD','[]',1)"
        ),
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plan_steps(id,plan_id,installation_id,session_id,step_index,tool_call_id,tool_name,arguments_json,depends_on_json,effects_json,idempotency_key,state) VALUES ('STD','PLD','{installation}','S2',0,'tcd','create_department','{{}}','[]','[]','ikd','planned')"
        ),
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='cancelled',finished_at=datetime('now') WHERE id='PLD'",
    )
    .await;

    // N2: elo para plano futuro só pode materializar na mesma sessão.
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PL2','{installation}','S2','u3','awaiting_authorization','fp2','[]',1)"
        ),
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='superseded',superseded_by='FUTP',finished_at=datetime('now') WHERE id='PL2'",
    )
    .await;
    exec_err(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('FUTP','{installation}','S1','u4','awaiting_authorization','fpF','[]',1)"
        ),
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('FUTP','{installation}','S2','u3','awaiting_authorization','fpF','[]',1)"
        ),
    )
    .await;
    let elo: (String, Option<String>) =
        sqlx::query_as("SELECT session_id,superseded_by FROM chat_tool_plans WHERE id='PL2'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(elo, ("S2".to_string(), Some("FUTP".to_string())));
    // Elo de saída para plano existente de outra sessão segue rejeitado.
    exec_err(
        pool,
        "UPDATE chat_tool_plans SET state='superseded',superseded_by='PL1' WHERE id='FUTP'",
    )
    .await;

    // F8 (residual): apagar o elo de superseded com sucessora.
    exec(pool, &dept_sql("A1", "u1", "m1", &installation)).await;
    exec(pool, &org_sql("O1", "u2", "m2", &installation)).await;
    exec_err(
        pool,
        "UPDATE chat_department_proposals SET superseded_by=NULL WHERE id='A1'",
    )
    .await;
    let elo: Option<String> =
        sqlx::query_scalar("SELECT superseded_by FROM chat_department_proposals WHERE id='A1'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(elo, Some("O1".to_string()));
    exec(pool, &pos_sql("P1", "u5", "m5", &installation)).await;
    exec(pool, &pos_sql("P2", "u6", "m6", &installation)).await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET superseded_by=NULL WHERE id='P1'",
    )
    .await;

    // Baixo (a): result_message_id cross-session e pré-preenchido.
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET result_message_id='m8' WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET lifecycle_status='approved',status='approved',result_message_id='m3',decided_at=datetime('now') WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        &format!(
            "INSERT INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason,lifecycle_status,status,result_message_id,decided_at) VALUES ('P9','{installation}','S1','u7','m7','C1','Empresa','business','D1','Departamento','Cargo 9',1,'d','r','approved','approved','m3',datetime('now'))"
        ),
    )
    .await;

    // Baixo (b): decided_at pré-preenchido e imutável após a decisão.
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET decided_at='2020-01-01 00:00:00' WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        &format!(
            "INSERT INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason,decided_at) VALUES ('P8','{installation}','S1','u7','m7','C1','Empresa','business','D1','Departamento','Cargo 8',1,'d','r',datetime('now'))"
        ),
    )
    .await;
    // Decisão legítima grava os três campos juntos.
    exec(
        pool,
        "UPDATE chat_position_proposals SET lifecycle_status='approved',status='approved',result_message_id='m8',decided_at=datetime('now') WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET decided_at='2020-01-01 00:00:00' WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET decided_at=NULL WHERE id='P2'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_position_proposals SET result_message_id='m3' WHERE id='P2'",
    )
    .await;

    // Baixo (a) em etapas: resultado cross-session rejeitado.
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plan_steps(id,plan_id,installation_id,session_id,step_index,tool_call_id,tool_name,arguments_json,depends_on_json,effects_json,idempotency_key,state) VALUES ('STF','FUTP','{installation}','S2',0,'tcf','create_department','{{}}','[]','[]','ikf','planned')"
        ),
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='authorized',authorized_fingerprint='fpF',decided_at=datetime('now') WHERE id='FUTP'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plan_steps SET state='authorized' WHERE id='STF'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plan_steps SET state='running',attempts=1 WHERE id='STF'",
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_tool_plan_steps SET result_message_id='m1' WHERE id='STF'",
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plan_steps SET result_message_id='m3' WHERE id='STF'",
    )
    .await;

    // F8 nas famílias restantes (acesso e minuta) e N2 entre instalações.
    exec(
        pool,
        "INSERT INTO positions(id,department_id,name) VALUES ('POS1','D1','Cargo')",
    )
    .await;
    exec(
        pool,
        "INSERT INTO employees(id,position_id,name,model_config,is_active,status) VALUES ('E1','POS1','Funcionário','{}',1,'active')",
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_access_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,employee_id,employee_name,company_id,company_name,organization_kind,department_id,department_name,action,tool_keys,reason) VALUES ('TA1','{installation}','S1','u7','m7','E1','Funcionário','C1','Empresa','business','D1','Departamento','assign_tool','[]','motivo')"
        ),
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_access_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,employee_id,employee_name,company_id,company_name,organization_kind,department_id,department_name,action,tool_keys,reason) VALUES ('TA2','{installation}','S1','u8','m8','E1','Funcionário','C1','Empresa','business','D1','Departamento','assign_tool','[]','motivo')"
        ),
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_tool_access_proposals SET superseded_by=NULL WHERE id='TA1'",
    )
    .await;
    for id in ["u11", "m11", "u12", "m12"] {
        exec(
            pool,
            &format!(
                "INSERT INTO chat_messages(id,session_id,installation_id,role,content) VALUES ('{id}','S1','{installation}','user','texto')"
            ),
        )
        .await;
    }
    exec(
        pool,
        &format!(
            "INSERT INTO chat_contract_drafts(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,position_id,position_name,name,description,reason) VALUES ('CT1','{installation}','S1','u11','m11','C1','Empresa','business','D1','Departamento','POS1','Cargo','Minuta 1','descrição','motivo')"
        ),
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_contract_drafts(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,position_id,position_name,name,description,reason) VALUES ('CT2','{installation}','S1','u12','m12','C1','Empresa','business','D1','Departamento','POS1','Cargo','Minuta 2','descrição','motivo')"
        ),
    )
    .await;
    exec_err(
        pool,
        "UPDATE chat_contract_drafts SET superseded_by=NULL WHERE id='CT1'",
    )
    .await;

    exec(
        pool,
        "INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-outra','Outra','/tmp/outra','0.1.0','owner-outra')",
    )
    .await;
    exec(
        pool,
        "INSERT INTO chat_sessions(id,installation_id,title) VALUES ('S9','inst-outra','Conversa')",
    )
    .await;
    exec(
        pool,
        "INSERT INTO chat_messages(id,session_id,installation_id,role,content) VALUES ('u9','S9','inst-outra','user','texto')",
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PL9','{installation}','S1','u4','awaiting_authorization','fp9','[]',1)"
        ),
    )
    .await;
    exec(
        pool,
        "UPDATE chat_tool_plans SET state='superseded',superseded_by='FUTI',finished_at=datetime('now') WHERE id='PL9'",
    )
    .await;
    exec_err(
        pool,
        "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('FUTI','inst-outra','S9','u9','awaiting_authorization','fpI','[]',1)",
    )
    .await;

    app.database().pool().close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn cancelling_or_superseding_paused_plan_cancels_pending_proposal() {
    let (app, dir, installation) = fresh_app("pausado").await;
    app.unlock_owner_for_test().unwrap();
    let pool = app.database().pool();
    let owner = app.config().owner_uuid.clone();

    // Plano pausado aguardando decisão da proposta da etapa (S1).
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
    store::authorize_plan(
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
    store::start_plan(pool, &installation, "S1", "PL1", "fp1")
        .await
        .unwrap();
    assert!(store::claim_step(pool, &installation, "PL1", "ST1")
        .await
        .unwrap());
    exec(
        pool,
        &format!(
            "INSERT INTO chat_department_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,name,code) VALUES ('A1','{installation}','S1','u2','m2','C1','Empresa','business','Departamento novo','NOVO')"
        ),
    )
    .await;
    assert!(
        store::set_step_proposal_message(pool, &installation, "PL1", "ST1", "m2")
            .await
            .unwrap()
    );
    assert!(store::pause_step_for_approval(
        pool,
        &installation,
        "PL1",
        "ST1",
        &json!({"status": "pending", "id": "A1"}),
        "m4",
    )
    .await
    .unwrap());
    store::pause_plan_for_approval(pool, &installation, "S1", "PL1")
        .await
        .unwrap();

    // F11: cancelar o plano pausado cancela a proposta pendente.
    let cancelled = store::cancel_plan(
        pool,
        &installation,
        &owner,
        "S1",
        "PL1",
        "cancelado pelo proprietário",
    )
    .await
    .unwrap();
    assert_eq!(cancelled.state, "cancelled");
    let proposal: (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT lifecycle_status,result_message_id,cancelled_at FROM chat_department_proposals WHERE id='A1'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(proposal.0, "cancelled");
    assert!(proposal.1.is_some(), "cancelamento registra a mensagem");
    assert!(proposal.2.is_some());
    let audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events WHERE action='cancel_proposal' AND entity_id='A1'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(audits, 1);

    // Decisão posterior não aprova a escrita.
    let departments_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM departments")
        .fetch_one(pool)
        .await
        .unwrap();
    let decided = app.owner_decide_department("S1", "A1", true).await;
    assert!(decided.is_err(), "proposta cancelada não pode ser aprovada");
    let departments_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM departments")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(departments_before, departments_after);

    // F11 (supersede): mesmo comportamento ao substituir o plano (S2).
    for (id, role) in [
        ("u9", "user"),
        ("m9", "assistant"),
        ("u10", "user"),
        ("m10", "assistant"),
        ("m11", "assistant"),
    ] {
        exec(
            pool,
            &format!(
                "INSERT INTO chat_messages(id,session_id,installation_id,role,content) VALUES ('{id}','S2','{installation}','{role}','texto')"
            ),
        )
        .await;
    }
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plans(id,installation_id,session_id,user_message_id,state,fingerprint,calls_json,steps_count) VALUES ('PL2','{installation}','S2','u9','awaiting_authorization','fp2','[]',1)"
        ),
    )
    .await;
    exec(
        pool,
        &format!(
            "INSERT INTO chat_tool_plan_steps(id,plan_id,installation_id,session_id,step_index,tool_call_id,tool_name,arguments_json,depends_on_json,effects_json,idempotency_key,state) VALUES ('ST2','PL2','{installation}','S2',0,'tc2','create_organization','{{}}','[]','[]','ik2','planned')"
        ),
    )
    .await;
    store::authorize_plan(
        pool,
        &installation,
        &owner,
        "S2",
        "PL2",
        "fp2",
        true,
        &|| Ok(()),
    )
    .await
    .unwrap();
    store::start_plan(pool, &installation, "S2", "PL2", "fp2")
        .await
        .unwrap();
    assert!(store::claim_step(pool, &installation, "PL2", "ST2")
        .await
        .unwrap());
    exec(
        pool,
        &format!(
            "INSERT INTO chat_organization_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,name,organization_kind,reason) VALUES ('O1','{installation}','S2','u10','m10','Organização nova','business','motivo')"
        ),
    )
    .await;
    assert!(
        store::set_step_proposal_message(pool, &installation, "PL2", "ST2", "m10")
            .await
            .unwrap()
    );
    assert!(store::pause_step_for_approval(
        pool,
        &installation,
        "PL2",
        "ST2",
        &json!({"status": "pending", "id": "O1"}),
        "m11",
    )
    .await
    .unwrap());
    store::pause_plan_for_approval(pool, &installation, "S2", "PL2")
        .await
        .unwrap();
    let superseded = store::supersede_plan(
        pool,
        &installation,
        &owner,
        "S2",
        "PL2",
        "substituído pelo proprietário",
    )
    .await
    .unwrap();
    assert_eq!(superseded.state, "superseded");
    let lifecycle: String = sqlx::query_scalar(
        "SELECT lifecycle_status FROM chat_organization_proposals WHERE id='O1'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(lifecycle, "cancelled");
    let companies_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM companies")
        .fetch_one(pool)
        .await
        .unwrap();
    let decided = app.owner_decide_department("S2", "O1", true).await;
    assert!(decided.is_err(), "proposta cancelada não pode ser aprovada");
    let companies_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM companies")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(companies_before, companies_after);

    app.database().pool().close().await;
    let _ = std::fs::remove_dir_all(&dir);
}
