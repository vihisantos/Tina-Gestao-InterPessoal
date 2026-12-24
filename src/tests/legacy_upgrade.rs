//! Upgrades de bancos legados e política de checksum das migrations publicadas.
//!
//! Os bancos de teste são criados com as próprias migrations versionadas do
//! repositório, filtradas até uma versão anterior. Nenhum SQL externo é usado.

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

/// Migrator com as mesmas versões e checksums do binário, limitado a `through`.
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

fn expected_versions() -> Vec<i64> {
    let mut versions: Vec<i64> = embedded().iter().map(|m| m.version).collect();
    versions.sort_unstable();
    versions
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tina-upgrade-{}-{}", name, uuid::Uuid::new_v4()));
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

async fn seed_legacy_db(path: &Path, through: i64) {
    let pool = raw_pool(path).await;
    migrator_through(through).run(&pool).await.unwrap();
    pool.close().await;
}

async fn journal(path: &Path) -> Vec<(i64, Vec<u8>, bool)> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let rows =
        sqlx::query_as("SELECT version,checksum,success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    pool.close().await;
    rows
}

async fn versions(path: &Path) -> Vec<i64> {
    journal(path)
        .await
        .into_iter()
        .map(|(version, _, _)| version)
        .collect()
}

async fn integrity_ok(path: &Path) {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let result: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(result, "ok");
    pool.close().await;
}

fn checksum_for(m: &Migration, sql: &str) -> Vec<u8> {
    Migration::new(
        m.version,
        m.description.clone(),
        m.migration_type,
        Cow::Owned(sql.to_owned()),
        m.no_tx,
    )
    .checksum
    .into_owned()
}

/// Checksum da mesma SQL com a quebra de linha oposta à incorporada.
fn alternate_eol_checksum(m: &Migration) -> Vec<u8> {
    let lf = m.sql.replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    let lf_sum = checksum_for(m, &lf);
    let crlf_sum = checksum_for(m, &crlf);
    let chosen = if lf_sum.as_slice() == m.checksum.as_ref() {
        crlf_sum
    } else {
        lf_sum
    };
    assert_ne!(chosen.as_slice(), m.checksum.as_ref());
    chosen
}

/// Checksum de uma SQL realmente diferente — modelo da dívida histórica do 001.
fn real_divergence_checksum(m: &Migration) -> Vec<u8> {
    checksum_for(m, &format!("{}\n-- conteúdo publicado divergente\n", m.sql))
}

async fn set_checksum(path: &Path, version: i64, checksum: &[u8]) {
    let pool = raw_pool(path).await;
    sqlx::query("UPDATE _sqlx_migrations SET checksum=? WHERE version=?")
        .bind(checksum)
        .bind(version)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}

fn migration(version: i64) -> Migration {
    embedded()
        .iter()
        .find(|m| m.version == version)
        .unwrap()
        .clone()
}

#[tokio::test]
async fn upgrade_from_v1_preserves_employee_status_and_history_tables() {
    let dir = tmp("v1");
    let path = dir.join("tina.db");
    seed_legacy_db(&path, 1).await;
    assert_eq!(versions(&path).await, vec![1]);

    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO companies(id,installation_id,name) VALUES ('comp-legacy','inst-legacy','Empresa Legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO departments(id,company_id,name,code) VALUES ('dept-legacy','comp-legacy','Dept Legacy','DEPT')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO positions(id,department_id,name) VALUES ('pos-legacy','dept-legacy','Cargo Legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO employees(id,position_id,name,model_config,is_active) VALUES ('legacy-inactive','pos-legacy','Inativo','{}',0)")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let (status, active): (String, i64) =
        sqlx::query_as("SELECT status,is_active FROM employees WHERE id='legacy-inactive'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(status, "inactive");
    assert_eq!(active, 0);
    let in_view: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM active_employees WHERE id='legacy-inactive'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(in_view, 0);
    for table in [
        "employee_supervisor_history",
        "employee_assignment_history",
        "organizational_audit_events",
    ] {
        let sql = format!("SELECT COUNT(*) FROM {}", table);
        let count: i64 = sqlx::query_scalar(&sql).fetch_one(db.pool()).await.unwrap();
        assert_eq!(count, 0, "tabela {} deveria começar vazia", table);
    }
    let triggers: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type='trigger' AND name LIKE '%reject_%' ORDER BY name",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    for expected in [
        "employee_assignment_history_reject_delete",
        "employee_assignment_history_reject_update",
        "employee_supervisor_history_reject_delete",
        "employee_supervisor_history_reject_update",
    ] {
        assert!(
            triggers.iter().any(|name| name == expected),
            "falta {}",
            expected
        );
    }
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upgrade_from_v12_backfills_company_kind_and_enforces_one_personal() {
    let dir = tmp("v12");
    let path = dir.join("tina.db");
    seed_legacy_db(&path, 12).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO companies(id,installation_id,name) VALUES ('comp-legacy','inst-legacy','Empresa Legacy')")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    let kind: String = sqlx::query_scalar("SELECT kind FROM companies WHERE id='comp-legacy'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(kind, "business");
    let index: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_companies_one_personal'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(index, 1);
    sqlx::query("INSERT INTO companies(id,installation_id,name,kind) VALUES ('personal-legacy','inst-legacy','Pessoal','personal')")
        .execute(db.pool()).await.unwrap();
    assert!(sqlx::query("INSERT INTO companies(id,installation_id,name,kind) VALUES ('personal-extra','inst-legacy','Outra Pessoal','personal')")
        .execute(db.pool()).await.is_err());
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upgrade_from_v15_keeps_only_the_latest_pending_proposal_active() {
    let dir = tmp("v15-proposals");
    let path = dir.join("tina.db");
    seed_legacy_db(&path, 15).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO companies(id,installation_id,name,kind) VALUES ('comp-legacy','inst-legacy','Empresa Legacy','business')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,created_at,updated_at) VALUES ('session-legacy','inst-legacy','Legado','2026-01-01 00:00:00','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        for (id, role, content) in [
            ("msg-user-1", "user", "Crie Finanças"),
            ("msg-prop-1", "assistant", "Proposta de departamento"),
            ("msg-user-2", "user", "Crie uma organização pessoal"),
            ("msg-prop-2", "assistant", "Proposta de organização"),
            ("msg-user-3", "user", "Crie Operações"),
            ("msg-prop-3", "assistant", "Proposta aprovada"),
            ("msg-result-3", "assistant", "Departamento criado"),
            ("msg-user-4", "user", "Mensagem posterior à proposta"),
            ("msg-after-4", "assistant", "Resposta posterior"),
        ] {
            sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content,created_at) VALUES (?, 'session-legacy', 'inst-legacy', ?, ?, '2026-01-01 00:00:00')")
                .bind(id).bind(role).bind(content).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO chat_department_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,name,code,status) VALUES ('dept-old','inst-legacy','session-legacy','msg-user-1','msg-prop-1','comp-legacy','Empresa Legacy','business','Finanças','FIN','pending')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_organization_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,name,organization_kind,reason,status) VALUES ('org-new','inst-legacy','session-legacy','msg-user-2','msg-prop-2','Pessoal','personal','Separar rotina','pending')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_department_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,name,code,status,result_message_id) VALUES ('dept-approved','inst-legacy','session-legacy','msg-user-3','msg-prop-3','comp-legacy','Empresa Legacy','business','Operações','OPS','approved','msg-result-3')")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let (state, by): (String, Option<String>) = sqlx::query_as(
        "SELECT lifecycle_status,superseded_by FROM chat_department_proposals WHERE id='dept-old'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(state, "superseded");
    assert_eq!(by.as_deref(), Some("org-new"));
    let legacy_status: String =
        sqlx::query_scalar("SELECT status FROM chat_department_proposals WHERE id='dept-old'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(legacy_status, "rejected");
    let approved: String = sqlx::query_scalar(
        "SELECT lifecycle_status FROM chat_department_proposals WHERE id='dept-approved'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(approved, "approved");

    let active = crate::infra::chat_tools::pending(db.pool(), "inst-legacy", "session-legacy")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.id, "org-new");
    assert_eq!(active.tool_name, "create_organization");
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upgrade_from_v19_unifies_rh_proposal_lifecycle_after_019() {
    let dir = tmp("v19-rh-lifecycle");
    let path = dir.join("tina.db");
    seed_legacy_db(&path, 19).await;
    assert_eq!(versions(&path).await, (1..=19).collect::<Vec<_>>());
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO companies(id,installation_id,name,kind,status) VALUES ('comp-legacy','inst-legacy','Empresa Legacy','business','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO departments(id,company_id,name,code,status) VALUES ('dept-legacy','comp-legacy','Finanças','FIN','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO positions(id,department_id,name,level,authority_level,description,status) VALUES ('pos-legacy','dept-legacy','Analista',1,0,'Acompanhar orçamento','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO employees(id,position_id,name,model_config,is_active) VALUES ('emp-legacy','pos-legacy','Ana','{}',1)")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,created_at,updated_at) VALUES ('session-legacy','inst-legacy','Legado','2026-01-01 00:00:00','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        for (id, role, content) in [
            ("msg-user-1", "user", "Alterar ferramentas"),
            ("msg-prop-1", "assistant", "Proposta de acesso"),
            ("msg-user-2", "user", "Criar Analista II"),
            ("msg-prop-2", "assistant", "Proposta de cargo"),
        ] {
            sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content,created_at) VALUES (?, 'session-legacy', 'inst-legacy', ?, ?, '2026-01-01 00:00:00')")
                .bind(id).bind(role).bind(content).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO chat_tool_access_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,employee_id,employee_name,company_id,company_name,organization_kind,department_id,department_name,action,tool_keys,reason,status) VALUES ('access-old','inst-legacy','session-legacy','msg-user-1','msg-prop-1','emp-legacy','Ana','comp-legacy','Empresa Legacy','business','dept-legacy','Finanças','assign_tool','[\"create_position\"]','Rotina','pending')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason,status) VALUES ('position-new','inst-legacy','session-legacy','msg-user-2','msg-prop-2','comp-legacy','Empresa Legacy','business','dept-legacy','Finanças','Analista II',1,'Apoiar rotina','Nova demanda','pending')")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let (state, by, legacy): (String, Option<String>, String) = sqlx::query_as(
        "SELECT lifecycle_status,superseded_by,status FROM chat_tool_access_proposals WHERE id='access-old'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(state, "pending");
    assert_eq!(by, None);
    assert_eq!(legacy, "pending");
    let active = crate::infra::chat_tools::pending(db.pool(), "inst-legacy", "session-legacy")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.id, "position-new");
    assert_eq!(active.tool_name, "create_position");
    let access_state: String = sqlx::query_scalar(
        "SELECT lifecycle_status FROM chat_tool_access_proposals WHERE id='access-old'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(access_state, "pending");
    let columns: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('chat_contract_drafts') WHERE name='lifecycle_status'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(columns, 1);
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upgrade_from_v20_creates_tool_orchestration_schema_preserving_chats() {
    let dir = tmp("v20-tool-orchestration");
    let path = dir.join("tina.db");
    seed_legacy_db(&path, 20).await;
    assert_eq!(versions(&path).await, (1..=20).collect::<Vec<_>>());
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,created_at,updated_at) VALUES ('session-legacy','inst-legacy','Legado','2026-01-01 00:00:00','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content,created_at) VALUES ('msg-legacy','session-legacy','inst-legacy','user','Conversa antiga','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let plans: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='chat_tool_plans'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(plans, 1);
    let message_columns: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('chat_messages') \
         WHERE name IN ('tool_call_id','tool_calls_json')",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(message_columns, 2);
    let content: String =
        sqlx::query_scalar("SELECT content FROM chat_messages WHERE id='msg-legacy'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(content, "Conversa antiga");
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn startup_refuses_checksum_drift_and_explicit_repair_creates_backup() {
    let dir = tmp("eol");
    let path = dir.join("tina.db");
    seed_legacy_db(&path, 13).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }
    std::fs::write(dir.join("tina.toml"), "sentinela = true\n").unwrap();

    let m = migration(13);
    set_checksum(&path, 13, &alternate_eol_checksum(&m)).await;
    let before = journal(&path).await;

    let err = Database::open(&path)
        .await
        .expect_err("startup não pode reparar");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert!(err.to_string().contains("repair_migration_checksums"));
    assert_eq!(journal(&path).await, before);
    assert!(!dir.join("backups").exists());
    assert!(dir.join("tina.toml").exists());

    let db = Database::open_with_checksum_repair(&path, true)
        .await
        .expect("ferramenta explícita deve reparar apenas LF/CRLF");
    assert_eq!(versions(&path).await, expected_versions());
    let after = journal(&path).await;
    assert_eq!(
        after.iter().find(|(v, _, _)| *v == 13).unwrap().1,
        m.checksum.as_ref()
    );
    drop(db);

    let backups: Vec<PathBuf> = std::fs::read_dir(dir.join("backups"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("migration-checksum-"))
        })
        .collect();
    assert_eq!(backups.len(), 1);
    integrity_ok(&backups[0]).await;
    integrity_ok(&path).await;
    assert!(dir.join("tina.toml").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn real_checksum_divergence_is_never_repaired() {
    let dir = tmp("real-divergence");
    let path = dir.join("tina.db");
    let db = Database::open(&path).await.unwrap();
    sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
        .execute(db.pool()).await.unwrap();
    drop(db);
    std::fs::write(dir.join("tina.toml"), "sentinela = true\n").unwrap();

    let m = migration(1);
    set_checksum(&path, 1, &real_divergence_checksum(&m)).await;
    let before = journal(&path).await;

    for allow in [false, true] {
        let err = Database::open_with_checksum_repair(&path, allow)
            .await
            .expect_err("divergência real de SQL nunca é reparada");
        assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
        assert_eq!(journal(&path).await, before);
        assert!(!dir.join("backups").exists());
    }
    assert!(dir.join("tina.toml").exists());
    {
        let pool = raw_pool(&path).await;
        let name: String =
            sqlx::query_scalar("SELECT name FROM installations WHERE id='inst-legacy'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(name, "Legacy");
        pool.close().await;
    }
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn unknown_and_failed_migration_versions_fail_closed() {
    let dir = tmp("journal");
    let path = dir.join("tina.db");
    let db = Database::open(&path).await.unwrap();
    drop(db);

    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (99,'future',1,x'00',0)")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }
    let err = Database::open(&path)
        .await
        .expect_err("versão futura deve falhar");
    assert!(matches!(
        err,
        TinaError::Migration(MigrateError::VersionMissing(99))
    ));
    assert!(!dir.join("backups").exists());

    {
        let pool = raw_pool(&path).await;
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version=99")
            .execute(&pool)
            .await
            .unwrap();
        let latest = *expected_versions().last().unwrap();
        sqlx::query("UPDATE _sqlx_migrations SET success=0 WHERE version=?")
            .bind(latest)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let err = Database::open(&path)
        .await
        .expect_err("migration marcada como falha deve impedir a inicialização");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert!(!dir.join("backups").exists());
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Migrator restrito a um conjunto explícito de versões (simula journal parcial).
fn migrator_versions(wanted: &[i64]) -> Migrator {
    let migrations: Vec<Migration> = embedded()
        .iter()
        .filter(|m| wanted.contains(&m.version) && !m.migration_type.is_down_migration())
        .cloned()
        .collect();
    Migrator {
        migrations: Cow::Owned(migrations),
        ..Migrator::DEFAULT
    }
}

#[tokio::test]
async fn upgrade_from_v19_backfill_never_links_superseded_across_sessions() {
    let dir = tmp("v19-multisession");
    let path = dir.join("tina.db");
    seed_legacy_db(&path, 19).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO companies(id,installation_id,name,kind,status) VALUES ('comp-legacy','inst-legacy','Empresa Legacy','business','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO departments(id,company_id,name,code,status) VALUES ('dept-legacy','comp-legacy','Finanças','FIN','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO positions(id,department_id,name,level,authority_level,description,status) VALUES ('pos-legacy','dept-legacy','Analista',1,0,'Acompanhar orçamento','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO employees(id,position_id,name,model_config,is_active) VALUES ('emp-legacy','pos-legacy','Ana','{}',1)")
            .execute(&pool).await.unwrap();
        for session in ["session-a", "session-b"] {
            sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,created_at,updated_at) VALUES (?,'inst-legacy','Legado','2026-01-01 00:00:00','2026-01-01 00:00:00')")
                .bind(session).execute(&pool).await.unwrap();
        }
        // Ordem de inserção importa: o backfill ordena por rowid da mensagem.
        let mut seq = 0;
        let mut msg = |pool: &SqlitePool, session: &str, role: &str| {
            seq += 1;
            let id = format!("msg-{seq}");
            let session = session.to_owned();
            let role = role.to_owned();
            let pool = pool.clone();
            async move {
                sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content,created_at) VALUES (?,?,'inst-legacy',?,'Texto','2026-01-01 00:00:00')")
                    .bind(&id).bind(&session).bind(&role).execute(&pool).await.unwrap();
                id
            }
        };
        for session in ["session-a", "session-b"] {
            let tag = if session == "session-a" { "a" } else { "b" };
            for round in ["old", "new"] {
                let user = msg(&pool, session, "user").await;
                let prop = msg(&pool, session, "assistant").await;
                sqlx::query("INSERT INTO chat_tool_access_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,employee_id,employee_name,company_id,company_name,organization_kind,department_id,department_name,action,tool_keys,reason,status) VALUES (?,?,?,?,?,'emp-legacy','Ana','comp-legacy','Empresa Legacy','business','dept-legacy','Finanças','assign_tool','[\"create_position\"]','Rotina','pending')")
                    .bind(format!("access-{tag}-{round}")).bind("inst-legacy").bind(session).bind(&user).bind(&prop)
                    .execute(&pool).await.unwrap();
                let user = msg(&pool, session, "user").await;
                let prop = msg(&pool, session, "assistant").await;
                sqlx::query("INSERT INTO chat_contract_drafts(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,position_id,position_name,name,description,reason,status) VALUES (?,?,?,?,?,'comp-legacy','Empresa Legacy','business','dept-legacy','Finanças','pos-legacy','Analista','Minuta','Texto','Rotina','pending')")
                    .bind(format!("contract-{tag}-{round}")).bind("inst-legacy").bind(session).bind(&user).bind(&prop)
                    .execute(&pool).await.unwrap();
                let user = msg(&pool, session, "user").await;
                let prop = msg(&pool, session, "assistant").await;
                sqlx::query("INSERT INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason,status) VALUES (?,?,?,?,?,'comp-legacy','Empresa Legacy','business','dept-legacy','Finanças','Analista II',1,'Apoiar rotina','Nova demanda','pending')")
                    .bind(format!("position-{tag}-{round}")).bind("inst-legacy").bind(session).bind(&user).bind(&prop)
                    .execute(&pool).await.unwrap();
            }
        }
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    for (table, prefix) in [
        ("chat_tool_access_proposals", "access"),
        ("chat_contract_drafts", "contract"),
        ("chat_position_proposals", "position"),
    ] {
        for tag in ["a", "b"] {
            let (state, by): (String, Option<String>) = sqlx::query_as(&format!(
                "SELECT lifecycle_status,superseded_by FROM {table} WHERE id='{prefix}-{tag}-old'"
            ))
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(state, "superseded", "{table} {tag}-old");
            assert_eq!(
                by.as_deref(),
                Some(format!("{prefix}-{tag}-new").as_str()),
                "{table}: superseded_by deve apontar para o vencedor da mesma sessão"
            );
            let winner: String = sqlx::query_scalar(&format!(
                "SELECT lifecycle_status FROM {table} WHERE id='{prefix}-{tag}-new'"
            ))
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(winner, "pending", "{table} {tag}-new");
        }
        // Nenhum elo pode cruzar sessões.
        let crossed: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM {table} old JOIN {table} new ON new.id = old.superseded_by \
             WHERE old.session_id <> new.session_id OR old.installation_id <> new.installation_id"
        ))
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(crossed, 0, "{table}: elo superseded_by entre sessões");
    }
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn gap_fill_applies_missing_versions_below_already_applied_maximum() {
    let dir = tmp("gap-fill");
    let path = dir.join("tina.db");
    // Journal parcial: 001-012 + 023 aplicadas (como um banco que só viu a
    // pilha A); o migrator completo precisa preencher 013-021 e 032.
    let mut seeded: Vec<i64> = (1..=12).collect();
    seeded.push(23);
    {
        let pool = raw_pool(&path).await;
        migrator_versions(&seeded).run(&pool).await.unwrap();
        pool.close().await;
    }
    assert_eq!(versions(&path).await, seeded);

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let profiles: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='agent_model_profiles'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(profiles, 1);
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Forward-fix D3 (migration 034): um banco que aplicou a 020 original fica
/// com elos `superseded_by` quebrados (NULL em cargo; subconsulta sem
/// correlação em acesso/contrato). A 034 precisa reparar os elos para a
/// sucessora imediata da mesma sessão, sem tocar nos elos válidos, e os
/// gatilhos de validação precisam barrar novos elos inválidos.
#[tokio::test]
async fn forward_fix_034_repairs_broken_superseded_by_from_020_backfill() {
    let dir = tmp("v20-forward-fix-034");
    let path = dir.join("tina.db");
    seed_legacy_db(&path, 19).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legacy','/tmp/legacy','0.1.0','owner-legacy')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO companies(id,installation_id,name,kind,status) VALUES ('comp-legacy','inst-legacy','Empresa Legacy','business','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO departments(id,company_id,name,code,status) VALUES ('dept-legacy','comp-legacy','Finanças','FIN','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO positions(id,department_id,name,level,authority_level,description,status) VALUES ('pos-legacy','dept-legacy','Analista',1,0,'Acompanhar orçamento','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO employees(id,position_id,name,model_config,is_active) VALUES ('emp-legacy','pos-legacy','Ana','{}',1)")
            .execute(&pool).await.unwrap();
        for session in ["session-a", "session-b"] {
            sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,created_at,updated_at) VALUES (?,'inst-legacy','Legado','2026-01-01 00:00:00','2026-01-01 00:00:00')")
                .bind(session).execute(&pool).await.unwrap();
        }
        // Três rodadas por sessão: a cadeia esperada é old -> mid -> new.
        let mut seq = 0;
        for session in ["session-a", "session-b"] {
            let tag = if session == "session-a" { "a" } else { "b" };
            for round in ["old", "mid", "new"] {
                for (table, prefix) in [
                    ("chat_tool_access_proposals", "access"),
                    ("chat_contract_drafts", "contract"),
                    ("chat_position_proposals", "position"),
                ] {
                    seq += 1;
                    let user = format!("msg-{seq}");
                    sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content,created_at) VALUES (?,?,'inst-legacy','user','Texto','2026-01-01 00:00:00')")
                        .bind(&user).bind(session).execute(&pool).await.unwrap();
                    seq += 1;
                    let prop = format!("msg-{seq}");
                    sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content,created_at) VALUES (?,?,'inst-legacy','assistant','Texto','2026-01-01 00:00:00')")
                        .bind(&prop).bind(session).execute(&pool).await.unwrap();
                    let id = format!("{prefix}-{tag}-{round}");
                    let sql = match table {
                        "chat_tool_access_proposals" => "INSERT INTO chat_tool_access_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,employee_id,employee_name,company_id,company_name,organization_kind,department_id,department_name,action,tool_keys,reason,status) VALUES (?,?,?,?,?,'emp-legacy','Ana','comp-legacy','Empresa Legacy','business','dept-legacy','Finanças','assign_tool','[\"create_position\"]','Rotina','pending')",
                        "chat_contract_drafts" => "INSERT INTO chat_contract_drafts(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,position_id,position_name,name,description,reason,status) VALUES (?,?,?,?,?,'comp-legacy','Empresa Legacy','business','dept-legacy','Finanças','pos-legacy','Analista','Minuta','Texto','Rotina','pending')",
                        _ => "INSERT INTO chat_position_proposals(id,installation_id,session_id,user_message_id,proposal_message_id,company_id,company_name,organization_kind,department_id,department_name,name,level,description,reason,status) VALUES (?,?,?,?,?,'comp-legacy','Empresa Legacy','business','dept-legacy','Finanças','Analista II',1,'Apoiar rotina','Nova demanda','pending')",
                    };
                    sqlx::query(sql)
                        .bind(&id)
                        .bind("inst-legacy")
                        .bind(session)
                        .bind(&user)
                        .bind(&prop)
                        .execute(&pool)
                        .await
                        .unwrap();
                }
            }
        }
        pool.close().await;
    }

    // Aplica somente até a 020 original: o backfill defeituoso grava elos
    // quebrados (cargo fica com NULL; acesso/contrato podem cruzar sessões).
    {
        let pool = raw_pool(&path).await;
        migrator_through(20).run(&pool).await.unwrap();
        let null_links: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM chat_position_proposals \
             WHERE lifecycle_status = 'superseded' AND superseded_by IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(null_links, 4, "backfill da 020 deixa cargo sem elo");
        pool.close().await;
    }
    assert_eq!(versions(&path).await, (1..=20).collect::<Vec<_>>());

    // O upgrade completo aplica 021, 022-032 e o forward-fix 034.
    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    for (table, prefix) in [
        ("chat_tool_access_proposals", "access"),
        ("chat_contract_drafts", "contract"),
        ("chat_position_proposals", "position"),
    ] {
        for tag in ["a", "b"] {
            // `mid` sempre termina apontando para `new`: ou o backfill já
            // gravou a vencedora da própria sessão, ou a 034 reparou o elo
            // cruzado para a sucessora imediata. Para `old`, cargo (elo NULL
            // no backfill) é reparado para `mid`; em acesso/contrato, um elo
            // válido para a vencedora da própria sessão é preservado pela
            // 034, então `old` pode apontar para `mid` ou `new` — nunca
            // para outra sessão.
            let (mid_state, mid_by): (String, Option<String>) = sqlx::query_as(&format!(
                "SELECT lifecycle_status,superseded_by FROM {table} WHERE id='{prefix}-{tag}-mid'"
            ))
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(mid_state, "superseded", "{table} {tag}-mid");
            assert_eq!(
                mid_by.as_deref(),
                Some(format!("{prefix}-{tag}-new").as_str()),
                "{table}: mid aponta para a vencedora da mesma sessão"
            );
            let (old_state, old_by): (String, Option<String>) = sqlx::query_as(&format!(
                "SELECT lifecycle_status,superseded_by FROM {table} WHERE id='{prefix}-{tag}-old'"
            ))
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(old_state, "superseded", "{table} {tag}-old");
            let old_by = old_by.expect("elo de old reparado, nunca NULL");
            if table == "chat_position_proposals" {
                assert_eq!(
                    old_by,
                    format!("{prefix}-{tag}-mid"),
                    "{table}: NULL vira sucessora imediata"
                );
            } else {
                assert!(
                    old_by == format!("{prefix}-{tag}-mid")
                        || old_by == format!("{prefix}-{tag}-new"),
                    "{table}: elo de old dentro da mesma sessão, obtido {old_by}"
                );
            }
            let winner: (String, Option<String>) = sqlx::query_as(&format!(
                "SELECT lifecycle_status,superseded_by FROM {table} WHERE id='{prefix}-{tag}-new'"
            ))
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(winner.0, "pending", "{table} {tag}-new");
            assert_eq!(winner.1, None, "{table} {tag}-new sem elo residual");
        }
        let crossed: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM {table} old JOIN {table} new ON new.id = old.superseded_by \
             WHERE old.session_id <> new.session_id OR old.installation_id <> new.installation_id"
        ))
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(crossed, 0, "{table}: nenhum elo entre sessões após a 034");
    }

    // Gatilhos de validação da 034: elo entre sessões e autorreferência são
    // barrados; regravar o elo válido continua permitido.
    let crossed_write = sqlx::query(
        "UPDATE chat_position_proposals SET superseded_by = 'position-b-new' WHERE id = 'position-a-old'",
    )
    .execute(db.pool())
    .await;
    assert!(crossed_write
        .unwrap_err()
        .to_string()
        .contains("superseded_by fora da mesma instalação e sessão"));
    let self_write = sqlx::query(
        "UPDATE chat_contract_drafts SET superseded_by = 'contract-a-mid' WHERE id = 'contract-a-mid'",
    )
    .execute(db.pool())
    .await;
    assert!(self_write
        .unwrap_err()
        .to_string()
        .contains("superseded_by fora da mesma instalação e sessão"));
    sqlx::query(
        "UPDATE chat_tool_access_proposals SET superseded_by = 'access-a-new' WHERE id = 'access-a-mid'",
    )
    .execute(db.pool())
    .await
    .unwrap();

    drop(db);
    // Reabrir é idempotente: journal e elos não mudam.
    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let by: Option<String> = sqlx::query_scalar(
        "SELECT superseded_by FROM chat_position_proposals WHERE id = 'position-a-old'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(by.as_deref(), Some("position-a-mid"));
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Gap-fill a partir do journal da main (001-012 + 022-031): o migrator
/// completo precisa aplicar 013-021, 032, 034–042 abaixo do máximo já
/// aplicado, preservando os dados. A versão 033 fica vaga de propósito (D3
/// reserva a 034 para o forward-fix); o journal final é 1..=32 + 34..=42.
#[tokio::test]
async fn gap_fill_from_main_journal_applies_pilha_b_and_034() {
    let dir = tmp("gap-fill-main-journal");
    let path = dir.join("tina.db");
    assert_eq!(
        expected_versions(),
        (1..=32).chain(34..=43).collect::<Vec<_>>(),
        "journal canônico final: 1..=32 + 34..=43, com 033 vaga"
    );
    let seeded: Vec<i64> = (1..=12).chain(22..=31).collect();
    {
        let pool = raw_pool(&path).await;
        migrator_versions(&seeded).run(&pool).await.unwrap();
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-main','Main','/tmp/main','0.1.0','owner-main')")
            .execute(&pool).await.unwrap();
        // Neste journal a coluna `kind` ainda não existe (entra na 013).
        sqlx::query("INSERT INTO companies(id,installation_id,name,status) VALUES ('comp-main','inst-main','Empresa Main','active')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,created_at,updated_at) VALUES ('session-main','inst-main','Conversa','2026-01-01 00:00:00','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content,created_at) VALUES ('msg-main','session-main','inst-main','user','Texto preservado','2026-01-01 00:00:00')")
            .execute(&pool).await.unwrap();
        pool.close().await;
    }
    assert_eq!(versions(&path).await, seeded);

    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, expected_versions());
    let kind: String = sqlx::query_scalar("SELECT kind FROM companies WHERE id = 'comp-main'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(kind, "business", "013 classifica registros anteriores");
    let content: String =
        sqlx::query_scalar("SELECT content FROM chat_messages WHERE id = 'msg-main'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(content, "Texto preservado");
    for table in [
        "chat_tool_plans",
        "agent_model_profiles",
        "chat_position_proposals",
    ] {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
        )
        .bind(table)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(count, 1, "tabela {table} criada pelo gap-fill");
    }
    let validators: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE '%superseded_by_valid%'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(validators, 10, "gatilhos de validação estritos da 035");
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migration_043_archives_legacy_duplicates_and_guards_continuations() {
    let dir = tmp("employee-chat-lifecycle");
    let path = dir.join("tina.db");
    {
        let pool = raw_pool(&path).await;
        migrator_through(42).run(&pool).await.unwrap();
        sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-chat','Chat','/tmp/chat','0.1.0','owner-chat')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO companies(id,installation_id,name,kind) VALUES ('company-chat','inst-chat','Empresa Chat','business')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO departments(id,company_id,name,code) VALUES ('dept-chat','company-chat','Departamento','CHAT')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO positions(id,department_id,name) VALUES ('position-chat','dept-chat','Analista')")
            .execute(&pool).await.unwrap();
        for employee in ["employee-chat-a", "employee-chat-b"] {
            sqlx::query("INSERT INTO employees(id,position_id,name,model_config) VALUES (?, 'position-chat', ?, '{}')")
                .bind(employee)
                .bind(employee)
                .execute(&pool)
                .await
                .unwrap();
        }
        for (id, employee, updated_at) in [
            ("session-a-old", "employee-chat-a", "2026-01-01 10:00:00"),
            ("session-a-latest", "employee-chat-a", "2026-01-02 10:00:00"),
            ("session-b-old", "employee-chat-b", "2026-01-01 10:00:00"),
            ("session-b-latest", "employee-chat-b", "2026-01-02 10:00:00"),
        ] {
            sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,employee_id,updated_at) VALUES (?, 'inst-chat', ?, ?, ?)")
                .bind(id)
                .bind(id)
                .bind(employee)
                .bind(updated_at)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO chat_messages(id,session_id,installation_id,role,content) VALUES (?, ?, 'inst-chat', 'user', 'histórico preservado')")
                .bind(format!("message-{id}"))
                .bind(id)
                .execute(&pool)
                .await
                .unwrap();
        }
        pool.close().await;
    }

    let db = Database::open(&path).await.unwrap();
    for (employee, expected_archived, expected_active) in [
        ("employee-chat-a", 1_i64, 1_i64),
        ("employee-chat-b", 1_i64, 1_i64),
    ] {
        let counts: (i64, i64) = sqlx::query_as(
            "SELECT
                SUM(CASE WHEN archived_at IS NOT NULL THEN 1 ELSE 0 END),
                SUM(CASE WHEN archived_at IS NULL THEN 1 ELSE 0 END)
             FROM chat_sessions WHERE installation_id='inst-chat' AND employee_id=?",
        )
        .bind(employee)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(counts, (expected_archived, expected_active));
    }
    let preserved: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM chat_messages WHERE installation_id='inst-chat'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(preserved, 4, "migration não remove mensagens antigas");

    // A continuação cria uma nova sessão ativa; primeiro arquiva a sessão
    // ativa atual, respeitando o índice parcial de unicidade.
    sqlx::query("UPDATE chat_sessions SET archived_at=datetime('now') WHERE id='session-a-latest'")
        .execute(db.pool())
        .await
        .unwrap();

    sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,employee_id,continued_from_session_id) VALUES ('session-a-continuation','inst-chat','Continuação','employee-chat-a','session-a-old')")
        .execute(db.pool())
        .await
        .unwrap();

    assert!(
        sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,employee_id,continued_from_session_id) VALUES ('session-cross-scope','inst-chat','Inválida','employee-chat-a','session-b-old')")
            .execute(db.pool()).await.is_err(),
        "continuação não pode apontar para sessão de outro funcionário"
    );
    assert!(
        sqlx::query("UPDATE chat_sessions SET continued_from_session_id='session-a-latest' WHERE id='session-a-continuation'")
            .execute(db.pool()).await.is_err(),
        "referência de continuação é imutável"
    );
    assert!(
        sqlx::query("INSERT INTO chat_sessions(id,installation_id,title,employee_id) VALUES ('session-duplicate-active','inst-chat','Duplicada','employee-chat-a')")
            .execute(db.pool()).await.is_err(),
        "índice parcial impede duas sessões ativas para o mesmo funcionário"
    );

    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}
