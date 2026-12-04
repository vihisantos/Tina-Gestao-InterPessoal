//! Compatibilidade com a `001_initial.sql` real publicada em `d42d7e1`.
//!
//! Diferente de `legacy_upgrade.rs`, aqui o banco é construído com os bytes
//! exatos da fixture historical e com o checksum SHA-384 publicado. Nenhuma
//! migration publicada é alterada e nenhum banco real é tocado.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::migrate::Migration;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::error::TinaError;
use crate::infra::legacy_001::{
    apply_compatibility, diagnose, CompatibilityOptions, Legacy001Status, REQUIRED_CONFIRMATION,
};
use crate::Database;

const LEGACY_SHA384_LF: &str = "131f65b5c370e596b42c3e6d3a2ce14ae3b611dce158a2591f56a5aaac14df7efb8d52303839a686b0b8b214d32bc93d";

fn tmp(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tina-001-compat-{}-{}", name, uuid::Uuid::new_v4()));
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

fn embedded_v1() -> Migration {
    sqlx::migrate!("./migration")
        .iter()
        .find(|migration| migration.version == 1 && !migration.migration_type.is_down_migration())
        .unwrap()
        .clone()
}

fn legacy_checksum() -> Vec<u8> {
    let template = embedded_v1();
    Migration::new(
        template.version,
        template.description.clone(),
        template.migration_type,
        Cow::Owned(crate::infra::legacy_001::LEGACY_001_SQL.to_owned()),
        template.no_tx,
    )
    .checksum
    .into_owned()
}

/// Cria um banco com o SQL e o checksum exatos de `d42d7e1`.
async fn seed_true_legacy(path: &Path) {
    let legacy_sql = crate::infra::legacy_001::LEGACY_001_SQL;
    assert!(legacy_sql.len() > 10_000, "fixture incompleta");

    let pool = raw_pool(path).await;
    sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
);
"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) \
         VALUES (1,'initial',1,?,0)",
    )
    .bind(legacy_checksum())
    .execute(&pool)
    .await
    .unwrap();

    // Aplica exatamente o SQL histórico: sem `departments.status` e sem
    // `positions.status`.
    sqlx::raw_sql(legacy_sql).execute(&pool).await.unwrap();

    sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-001','Legado 001','/tmp/legacy-001','0.1.0','owner-001')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO companies(id,installation_id,name,status) VALUES ('comp-001','inst-001','Empresa 001','active')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO departments(id,company_id,name,code) VALUES ('dept-001','comp-001','Finanças','FIN')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO positions(id,department_id,name,level,authority_level) VALUES ('pos-001','dept-001','Analista',1,0)")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO employees(id,position_id,name,model_config,is_active) VALUES ('emp-001','pos-001','Ana','{}',0)")
        .execute(&pool).await.unwrap();
    pool.close().await;

    let dep_status: i64 = {
        let pool = raw_pool(path).await;
        let value = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('departments') WHERE name='status'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        pool.close().await;
        value
    };
    assert_eq!(dep_status, 0, "fixture não pode conter departments.status");
}

async fn journal_checksum_v1(path: &Path) -> Vec<u8> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let value: Vec<u8> =
        sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version=1")
            .fetch_one(&pool)
            .await
            .unwrap();
    pool.close().await;
    value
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

#[tokio::test]
async fn fixture_has_published_sha384_and_is_not_current() {
    let bytes = crate::infra::legacy_001::LEGACY_001_SQL.as_bytes();
    assert_eq!(bytes.len(), 10_822);
    assert!(!bytes.windows(2).any(|pair| pair == b"\r\n"));

    let template = embedded_v1();
    let digest = crate::infra::migration_repair::hex(
        crate::infra::migration_repair::checksum_for_sql(
            template.version,
            template.description.clone(),
            template.migration_type,
            template.no_tx,
            std::str::from_utf8(bytes).unwrap(),
        )
        .as_slice(),
    );
    assert_eq!(digest, LEGACY_SHA384_LF);
    assert!(crate::infra::legacy_001::known_legacy_checksums()
        .iter()
        .any(|candidate| candidate == LEGACY_SHA384_LF));
}

#[tokio::test]
async fn true_legacy_001_is_diagnosed_and_upgraded_with_explicit_approval() {
    let dir = tmp("full");
    let path = dir.join("tina.db");
    seed_true_legacy(&path).await;
    std::fs::write(dir.join("tina.toml"), "sentinela = true\n").unwrap();

    let before_checksum = journal_checksum_v1(&path).await;
    assert_eq!(before_checksum, legacy_checksum());

    // Startup rigoroso não pode normalizar divergência semântica.
    let err = Database::open(&path)
        .await
        .expect_err("startup deve falhar");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert_eq!(journal_checksum_v1(&path).await, before_checksum);
    assert!(!dir.join("backups").exists());

    let report = diagnose(&path).await.unwrap();
    assert_eq!(report.status, Legacy001Status::SemanticDivergenceEligible);
    assert_eq!(report.stored_checksum.as_deref(), Some(LEGACY_SHA384_LF));
    assert!(!report.departments_status_column);
    assert!(!report.positions_status_column);
    assert!(!report.departments_status_index);
    assert!(!report.positions_status_index);
    assert_eq!(report.integrity, "ok");

    // Confirmação incorreta não cria backup nem grava auditoria.
    let bad = CompatibilityOptions {
        operator: "operador-teste",
        reason: "ticket TEST-001",
        confirmation: "ERRADO",
    };
    let err = apply_compatibility(&path, bad)
        .await
        .expect_err("confirmação literal é obrigatória");
    assert!(matches!(err, TinaError::Config(_)));
    assert!(!dir.join("backups").exists());
    assert_eq!(journal_checksum_v1(&path).await, before_checksum);

    let options = CompatibilityOptions {
        operator: "operador-teste",
        reason: "ticket TEST-001",
        confirmation: REQUIRED_CONFIRMATION,
    };
    let applied = apply_compatibility(&path, options).await.unwrap();
    assert!(applied.applied_ddl);
    assert!(applied.backup_path.exists());
    assert_eq!(applied.diagnostic.status, Legacy001Status::Current);
    assert_eq!(
        journal_checksum_v1(&path).await,
        embedded_v1().checksum.as_ref()
    );

    // Dados e configuração do usuário foram preservados.
    let db = Database::open(&path).await.unwrap();
    let name: String = sqlx::query_scalar("SELECT name FROM installations WHERE id='inst-001'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(name, "Legado 001");
    let (status, active): (String, i64) =
        sqlx::query_as("SELECT status,is_active FROM employees WHERE id='emp-001'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(status, "inactive");
    assert_eq!(active, 0);
    let dep_status: String =
        sqlx::query_scalar("SELECT status FROM departments WHERE id='dept-001'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(dep_status, "active");
    let pos_status: String = sqlx::query_scalar("SELECT status FROM positions WHERE id='pos-001'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(pos_status, "active");

    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(versions, (1..=24).collect::<Vec<_>>());

    let audit_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tina_legacy_001_compatibility_audit")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(audit_rows, 1);
    let audit_operator: String =
        sqlx::query_scalar("SELECT operator FROM tina_legacy_001_compatibility_audit")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(audit_operator, "operador-teste");
    let audit_ddl: String =
        sqlx::query_scalar("SELECT applied_ddl FROM tina_legacy_001_compatibility_audit")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert!(audit_ddl.contains("departments.status"));
    assert!(audit_ddl.contains("positions.status"));
    assert!(audit_ddl.contains("idx_departments_status"));
    assert!(audit_ddl.contains("idx_positions_status"));

    // Auditoria é append-only.
    assert!(
        sqlx::query("DELETE FROM tina_legacy_001_compatibility_audit")
            .execute(db.pool())
            .await
            .is_err()
    );

    drop(db);
    integrity_ok(&path).await;
    integrity_ok(&applied.backup_path).await;
    assert!(dir.join("tina.toml").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn schema_already_compatible_only_normalizes_checksum() {
    let dir = tmp("schema-ready");
    let path = dir.join("tina.db");
    seed_true_legacy(&path).await;

    {
        let pool = raw_pool(&path).await;
        sqlx::raw_sql(
            "ALTER TABLE departments ADD COLUMN status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','inactive','suspended'));
             CREATE INDEX IF NOT EXISTS idx_departments_status ON departments(status);
             ALTER TABLE positions ADD COLUMN status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','inactive','suspended'));
             CREATE INDEX IF NOT EXISTS idx_positions_status ON positions(status);",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
    }

    let report = diagnose(&path).await.unwrap();
    assert_eq!(report.status, Legacy001Status::SchemaAlreadyCompatible);

    let options = CompatibilityOptions {
        operator: "operador-teste",
        reason: "ticket TEST-002",
        confirmation: REQUIRED_CONFIRMATION,
    };
    let applied = apply_compatibility(&path, options).await.unwrap();
    assert!(!applied.applied_ddl, "não pode aplicar DDL duplicado");
    assert_eq!(applied.diagnostic.status, Legacy001Status::Current);

    let db = Database::open(&path).await.unwrap();
    let name: String = sqlx::query_scalar("SELECT name FROM installations WHERE id='inst-001'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(name, "Legado 001");
    drop(db);
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn unknown_checksum_and_inconsistent_schema_fail_closed() {
    let dir = tmp("fail-closed");
    let path = dir.join("tina.db");
    seed_true_legacy(&path).await;

    {
        let pool = raw_pool(&path).await;
        sqlx::query("UPDATE _sqlx_migrations SET checksum=x'00' WHERE version=1")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    let report = diagnose(&path).await.unwrap();
    assert_eq!(report.status, Legacy001Status::UnknownChecksum);
    let options = CompatibilityOptions {
        operator: "operador-teste",
        reason: "ticket TEST-003",
        confirmation: REQUIRED_CONFIRMATION,
    };
    let err = apply_compatibility(&path, options)
        .await
        .expect_err("checksum fora da allowlist nunca é normalizado");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert!(!dir.join("backups").exists());
    assert_eq!(journal_checksum_v1(&path).await, vec![0]);

    // Checksum atual com schema incompleto também exige intervenção manual.
    {
        let pool = raw_pool(&path).await;
        sqlx::query("UPDATE _sqlx_migrations SET checksum=? WHERE version=1")
            .bind(embedded_v1().checksum.as_ref())
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let report = diagnose(&path).await.unwrap();
    assert_eq!(report.status, Legacy001Status::SchemaInconsistent);
    let err = apply_compatibility(&path, options)
        .await
        .expect_err("checksum atual com schema incompleto não é compatibilizado");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert!(!dir.join("backups").exists());

    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn missing_journal_is_reported_without_writes() {
    let dir = tmp("missing-journal");
    let path = dir.join("tina.db");
    {
        let pool = raw_pool(&path).await;
        sqlx::raw_sql(crate::infra::legacy_001::LEGACY_001_SQL)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let report = diagnose(&path).await.unwrap();
    assert_eq!(report.status, Legacy001Status::MissingJournal);
    let options = CompatibilityOptions {
        operator: "operador-teste",
        reason: "ticket TEST-004",
        confirmation: REQUIRED_CONFIRMATION,
    };
    let err = apply_compatibility(&path, options)
        .await
        .expect_err("sem journal não há compatibilidade");
    assert!(matches!(err, TinaError::MigrationChecksumConflict(_)));
    assert!(!dir.join("backups").exists());
    integrity_ok(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
}
