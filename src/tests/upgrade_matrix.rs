//! Matriz de upgrades com bancos temporários reais (001 → 024).
//!
//! Nenhum teste aqui usa banco de produção nem simula migrations: todos os
//! bancos são criados com o `Migrator` embutido e limitado a uma versão.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::migrate::{MigrateError, Migration, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::error::TinaError;
use crate::Database;

fn embedded() -> Migrator {
    sqlx::migrate!("./migration")
}

fn migrator_through(through: i64) -> Migrator {
    let migrations: Vec<Migration> = embedded()
        .iter()
        .filter(|m| m.version <= through && !m.migration_type.is_down_migration())
        .cloned()
        .collect();
    Migrator {
        migrations: Cow::Owned(migrations),
        ..Migrator::DEFAULT
    }
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tina-matrix-{}-{}", name, uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn raw_pool(path: &Path) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(5)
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

async fn seed(path: &Path, through: i64) {
    let pool = raw_pool(path).await;
    migrator_through(through).run(&pool).await.unwrap();
    pool.close().await;
}

async fn versions(path: &Path) -> Vec<i64> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let rows =
        sqlx::query_scalar::<_, i64>("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    pool.close().await;
    rows
}

async fn integrity_ok(path: &Path) {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let value: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(value, "ok");
    pool.close().await;
}

fn expected_versions() -> Vec<i64> {
    embedded().iter().map(|m| m.version).collect::<Vec<_>>()
}

async fn insert_organization(path: &Path, installation: &str) {
    let pool = raw_pool(path).await;
    sqlx::query("INSERT OR IGNORE INTO installations(id,name,root_path,version,owner_uuid) VALUES (?,?,?,?,?)")
        .bind(installation)
        .bind(format!("Instalação {installation}"))
        .bind(format!("/tmp/{installation}"))
        .bind("0.1.0")
        .bind(format!("owner-{installation}"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT OR IGNORE INTO companies(id,installation_id,name,status) VALUES (?,?,?,'active')",
    )
    .bind(format!("{installation}-company"))
    .bind(installation)
    .bind(format!("Empresa {installation}"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT OR IGNORE INTO departments(id,company_id,name,code,status) VALUES (?,?,?,?,'active')")
        .bind(format!("{installation}-dept"))
        .bind(format!("{installation}-company"))
        .bind("Finanças")
        .bind("FIN")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT OR IGNORE INTO positions(id,department_id,name,level,authority_level,status) VALUES (?,?,?,1,0,'active')")
        .bind(format!("{installation}-position"))
        .bind(format!("{installation}-dept"))
        .bind("Analista")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT OR IGNORE INTO employees(id,position_id,name,model_config,is_active) VALUES (?,?,?,'{}',1)")
        .bind(format!("{installation}-employee"))
        .bind(format!("{installation}-position"))
        .bind("Ana")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}

#[tokio::test]
async fn empty_database_reaches_latest_with_integrity() {
    let dir = tmp("empty");
    let path = dir.join("tina.db");

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    for required in [
        "companies",
        "departments",
        "positions",
        "employees",
        "chat_tool_plans",
        "chat_tool_plan_steps",
        "chat_tool_plan_events",
        "employee_supervisor_history",
        "employee_assignment_history",
    ] {
        assert!(tables.iter().any(|t| t == required), "falta {required}");
    }
    assert!(!tables
        .iter()
        .any(|t| t == "tina_legacy_001_compatibility_audit"));
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upgrade_21_to_22_adds_plan_links_without_altering_existing_rows() {
    let dir = tmp("21-to-22");
    let path = dir.join("tina.db");
    seed(&path, 21).await;
    insert_organization(&path, "inst-a").await;
    assert_eq!(versions(&path).await, (1..=21).collect::<Vec<_>>());

    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,created_at,updated_at) VALUES ('session-a','inst-a','Sessão','2026-01-01 00:00:00','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content,created_at) VALUES ('msg-user','session-a','inst-a','user','Criar Finanças','2026-01-01 00:00:00'),('msg-prop','session-a','inst-a','assistant','Proposta','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_department_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,name,code,status) VALUES ('prop-a','inst-a','session-a','msg-user','msg-prop','inst-a-company','Empresa inst-a','business','Operações','OPS','pending')")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let plan_id: Option<String> =
        sqlx::query_scalar("SELECT plan_id FROM chat_department_proposals WHERE id='prop-a'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(plan_id, None, "proposta legada não pode ganhar plano");
    let indexes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_chat_department_proposals_plan'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(indexes, 1);
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn history_rows_block_023_until_explicit_preflight_is_applied() {
    let dir = tmp("22-to-23");
    let path = dir.join("tina.db");
    seed(&path, 22).await;
    insert_organization(&path, "inst-a").await;

    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO employee_supervisor_history(id,employee_id,operation,created_at) VALUES ('sup-1','inst-a-employee','assigned','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }

    // Defeito real: a 023 faz UPDATE em tabela protegida pela 006.
    let err = Database::open(&path)
        .await
        .expect_err("023 não pode atualizar histórico append-only sem preflight");
    assert!(err.to_string().contains("append-only"), "{err}");
    assert_eq!(versions(&path).await, (1..=22).collect::<Vec<_>>());
    assert!(!dir.join("backups").exists());

    use crate::infra::upgrade_preflight::{
        upgrade_with_history_preflight, PreflightOptions, REQUIRED_CONFIRMATION,
    };
    let diagnostic = crate::infra::upgrade_preflight::diagnose(&path)
        .await
        .unwrap();
    assert_eq!(diagnostic.latest_version, 22);
    assert_eq!(diagnostic.supervisor_rows, 1);
    assert!(diagnostic.supervisor_trigger && diagnostic.assignment_trigger);

    let bad = PreflightOptions {
        operator: "operador-teste",
        reason: "ticket TEST-023",
        confirmation: "ERRADO",
    };
    assert!(matches!(
        upgrade_with_history_preflight(&path, bad).await,
        Err(TinaError::Config(_))
    ));
    assert!(!dir.join("backups").exists());

    let options = PreflightOptions {
        operator: "operador-teste",
        reason: "ticket TEST-023",
        confirmation: REQUIRED_CONFIRMATION,
    };
    let report = upgrade_with_history_preflight(&path, options)
        .await
        .unwrap();
    assert_eq!(report.final_versions, expected_versions());
    assert!(report.backup_path.exists());
    assert!(report.attestation_id > 0);

    let db = Database::open(&path).await.unwrap();
    let scope: String = sqlx::query_scalar(
        "SELECT installation_id FROM employee_supervisor_history WHERE id='sup-1'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(
        scope, "inst-a",
        "backfill deve ser determinístico pela cadeia RH"
    );
    let unique_index: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='uq_companies_id_installation'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(unique_index, 1);
    let update_triggers: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name LIKE '%_scope_update'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(update_triggers >= 10);

    // A proteção append-only da 006 foi restaurada.
    assert!(
        sqlx::query("UPDATE employee_supervisor_history SET reason='x' WHERE id='sup-1'")
            .execute(db.pool())
            .await
            .is_err()
    );
    let audit: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tina_upgrade_preflight_audit")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(audit, 1);
    drop(db);
    integrity_ok(&path).await;
    integrity_ok(&report.backup_path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upgrade_from_v1_to_latest_preserves_all_legacy_data() {
    let dir = tmp("1-to-latest");
    let path = dir.join("tina.db");
    seed(&path, 1).await;

    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legado','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO companies(id,installation_id,name,status) VALUES ('comp-legacy','inst-legacy','Empresa Legacy','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO departments(id,company_id,name,code) VALUES ('dept-legacy','comp-legacy','Finanças','FIN')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO positions(id,department_id,name,level,authority_level) VALUES ('pos-legacy','dept-legacy','Analista',1,0)")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO employees(id,position_id,name,model_config,is_active) VALUES ('emp-legacy','pos-legacy','Ana','{}',0)")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let (name, status): (String, String) =
        sqlx::query_as("SELECT e.name, e.status FROM employees e WHERE e.id='emp-legacy'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(name, "Ana");
    assert_eq!(status, "inactive");
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn interrupted_migration_fails_closed_and_explicit_resume_succeeds() {
    let dir = tmp("resume");
    let path = dir.join("tina.db");
    seed(&path, 22).await;
    insert_organization(&path, "inst-a").await;
    std::fs::write(dir.join("tina.toml"), "sentinela = true\n").unwrap();

    // Simula interrupção da 023 depois do DDL, antes do commit do journal:
    // uma linha `success=0` permanece e o SQLx se recusa a continuar.
    {
        let pool = raw_pool(&path).await;
        let checksum = embedded()
            .iter()
            .find(|m| m.version == 23)
            .unwrap()
            .checksum
            .as_ref()
            .to_vec();
        sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (23,'installation_scope',0,?,0)")
            .bind(checksum)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let err = Database::open(&path)
        .await
        .expect_err("journal sujo impede inicialização automática");
    assert!(matches!(
        err,
        TinaError::Migration(MigrateError::Dirty(_)) | TinaError::MigrationChecksumConflict(_)
    ));
    assert!(dir.join("tina.toml").exists());
    assert!(!dir.join("backups").exists());

    // Retomada explícita do operador: remove apenas a linha suja da 023 e
    // reaplica as migrations pendentes. Nenhum dado é apagado.
    {
        let pool = raw_pool(&path).await;
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version=23 AND success=0")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let name: String = sqlx::query_scalar("SELECT name FROM installations WHERE id='inst-a'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(name, "Instalação inst-a");
    assert!(dir.join("tina.toml").exists());
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn orphan_history_rows_keep_empty_scope_and_fail_closed() {
    use crate::infra::upgrade_preflight::{
        upgrade_with_history_preflight, PreflightOptions, REQUIRED_CONFIRMATION,
    };

    let dir = tmp("orphan");
    let path = dir.join("tina.db");
    seed(&path, 22).await;
    insert_organization(&path, "inst-a").await;

    // Linha órfã real: FK desativada somente nesta conexão de teste, para
    // reproduzir dado legado inconsistente sem apagar nada.
    {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(false)
                    .journal_mode(SqliteJournalMode::Wal)
                    .foreign_keys(false),
            )
            .await
            .unwrap();
        sqlx::query("INSERT INTO employee_supervisor_history(id,employee_id,operation) VALUES ('orphan','employee-inexistente','assigned')")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    let options = PreflightOptions {
        operator: "operador-teste",
        reason: "ticket TEST-ORPHAN",
        confirmation: REQUIRED_CONFIRMATION,
    };
    let report = upgrade_with_history_preflight(&path, options)
        .await
        .unwrap();
    assert_eq!(report.final_versions, expected_versions());

    let db = Database::open(&path).await.unwrap();
    let scope: String = sqlx::query_scalar(
        "SELECT installation_id FROM employee_supervisor_history WHERE id='orphan'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(scope, "", "órfão não pode ser atribuído a uma instalação");

    let history = crate::infra::AssignmentService::new(db.pool())
        .history_in_installation("employee-inexistente", "inst-a-company", "inst-a")
        .await
        .unwrap();
    assert!(
        history.is_empty(),
        "órfão não pode vazar em leitura escopada"
    );

    assert!(sqlx::query(
        "UPDATE employee_supervisor_history SET installation_id='inst-a' WHERE id='orphan'"
    )
    .execute(db.pool())
    .await
    .is_err());
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Avaliação de prontidão para FKs compostas: o índice da 023 existe, mas as
/// FKs atuais continuam sendo de coluna única. Não há reconstrução de tabelas.
#[tokio::test]
async fn published_migrations_have_different_idempotency_profiles() {
    let dir = tmp("idempotency");
    let path = dir.join("tina.db");
    let pool = raw_pool(&path).await;

    // A 001 usa IF NOT EXISTS e pode ser reexecutada sem dano.
    sqlx::raw_sql(crate::infra::legacy_001::LEGACY_001_SQL)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(crate::infra::legacy_001::LEGACY_001_SQL)
        .execute(&pool)
        .await
        .unwrap();

    pool.close().await;

    // A 022 usa ALTER TABLE ADD COLUMN e NÃO é idempotente: uma retomada com
    // journal perdido exige decisão manual. Isto é registrado, não ocultado.
    let path_022 = dir.join("022.db");
    seed(&path_022, 22).await;
    let pool_022 = raw_pool(&path_022).await;
    let sql_022 = embedded()
        .iter()
        .find(|m| m.version == 22)
        .unwrap()
        .sql
        .to_string();
    assert!(
        sqlx::raw_sql(&sql_022).execute(&pool_022).await.is_err(),
        "022 não pode ser reaplicada cegamente"
    );
    pool_022.close().await;
    integrity_ok(&path).await;
    integrity_ok(&path_022).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn composite_fk_readiness_is_indexed_without_rewriting_legacy_tables() {
    let dir = tmp("composite-fk");
    let path = dir.join("tina.db");
    let db = Database::open(&path).await.unwrap();

    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_index_info('uq_companies_id_installation') ORDER BY seqno",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(names, vec!["id", "installation_id"]);

    #[derive(sqlx::FromRow)]
    struct FkRow {
        table: String,
        from: String,
        to: Option<String>,
    }
    let fks: Vec<FkRow> = sqlx::query_as(
        "SELECT \"table\",\"from\",\"to\" FROM pragma_foreign_key_list('employee_tool_grants')",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert!(
        fks.iter()
            .any(|fk| fk.table == "companies" && fk.from == "company_id"),
        "a FK de empresa continua sendo de coluna única"
    );
    assert!(
        fks.iter().all(|fk| fk.to.is_some()),
        "FKs existentes permanecem válidas"
    );
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn integrity_is_checked_after_each_incremental_upgrade() {
    let dir = tmp("incremental");
    let path = dir.join("tina.db");
    for through in 1..=24 {
        seed(&path, through).await;
        integrity_ok(&path).await;
        assert_eq!(versions(&path).await, (1..=through).collect::<Vec<_>>());
    }
    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}
