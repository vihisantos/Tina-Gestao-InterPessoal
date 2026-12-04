//! Auditoria operacional: interrupções, recuperação e falha fechada.
//!
//! Todos os bancos são criados em diretórios temporários. Nenhum banco real é
//! lido, nenhuma migration publicada é alterada e nenhum reparo automático é
//! executado pelo startup.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::migrate::{MigrateError, Migration};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::error::TinaError;
use crate::infra::legacy_001::{
    apply_compatibility_hooked, diagnose as diagnose_001, CompatibilityHooks, CompatibilityOptions,
    CompatibilityStage, Legacy001Status, LEGACY_001_SQL, REQUIRED_CONFIRMATION as CONFIRM_001,
};
use crate::infra::upgrade_preflight::{
    diagnose as diagnose_preflight, interrupted_marker_path, recover_interrupted_preflight,
    upgrade_with_history_preflight_hooked, PreflightHooks, PreflightOptions, PreflightStage,
    RecoveryOptions, RECOVERY_CONFIRMATION,
};
use crate::Database;

fn tmp(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tina-sec-{}-{}-{}",
        label,
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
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

fn embedded_sql(version: i64) -> String {
    sqlx::migrate!("./migration")
        .iter()
        .find(|migration| migration.version == version)
        .unwrap()
        .sql
        .to_string()
}

fn embedded_checksum(version: i64) -> Vec<u8> {
    sqlx::migrate!("./migration")
        .iter()
        .find(|migration| migration.version == version)
        .unwrap()
        .checksum
        .as_ref()
        .to_vec()
}

async fn seed(path: &Path, through: i64) {
    let pool = raw_pool(path).await;
    let migrations = sqlx::migrate!("./migration")
        .iter()
        .filter(|m| m.version <= through && !m.migration_type.is_down_migration())
        .cloned()
        .collect::<Vec<_>>();
    let migrator = sqlx::migrate::Migrator {
        migrations: Cow::Owned(migrations),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    migrator.run(&pool).await.unwrap();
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

async fn integrity(path: &Path) -> String {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let value: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&pool)
        .await
        .unwrap();
    pool.close().await;
    value
}

async fn append_only_triggers(path: &Path) -> (bool, bool) {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type='trigger' AND name LIKE '%_reject_update'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    pool.close().await;
    (
        names
            .iter()
            .any(|n| n == "employee_supervisor_history_reject_update"),
        names
            .iter()
            .any(|n| n == "employee_assignment_history_reject_update"),
    )
}

async fn table_exists(path: &Path, table: &str) -> bool {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?")
            .bind(table)
            .fetch_one(&pool)
            .await
            .unwrap();
    pool.close().await;
    count == 1
}

async fn audit_count(path: &Path, table: &str) -> i64 {
    if !table_exists(path, table).await {
        return 0;
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
        .fetch_one(&pool)
        .await
        .unwrap();
    pool.close().await;
    count
}

fn backup_paths(dir: &Path) -> Vec<PathBuf> {
    let backup_dir = dir.join("backups");
    if !backup_dir.is_dir() {
        return Vec::new();
    }
    let mut paths = std::fs::read_dir(backup_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

/// Banco 22 com histórico real e cadeia RH completa.
async fn setup_history(path: &Path) {
    seed(path, 22).await;
    let pool = raw_pool(path).await;
    sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-a','A','/tmp/a','0.1.0','owner-a')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO companies(id,installation_id,name,status) VALUES ('comp-a','inst-a','Empresa A','active')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO departments(id,company_id,name,code,status) VALUES ('dept-a','comp-a','Finanças','FIN','active')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO positions(id,department_id,name,level,authority_level,status) VALUES ('pos-a','dept-a','Analista',1,0,'active')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO employees(id,position_id,name,model_config,is_active) VALUES ('emp-a','pos-a','Ana','{}',1)")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO employee_supervisor_history(id,employee_id,operation,created_at) VALUES ('sup-a','emp-a','assigned','2026-01-01 00:00:00')")
        .execute(&pool).await.unwrap();
    pool.close().await;
}

fn preflight_options() -> PreflightOptions<'static> {
    PreflightOptions {
        operator: "auditor-operacional",
        reason: "TINA-EXEC-25",
        confirmation: crate::infra::upgrade_preflight::REQUIRED_CONFIRMATION,
    }
}

fn recovery_options() -> RecoveryOptions<'static> {
    RecoveryOptions {
        operator: "auditor-operacional",
        reason: "TINA-EXEC-25",
        confirmation: RECOVERY_CONFIRMATION,
    }
}

fn stopping_hooks(stage: PreflightStage) -> PreflightHooks {
    PreflightHooks {
        on_stage: Some(Box::new(move |observed| {
            if observed == stage {
                Err(TinaError::Other(format!(
                    "encerramento simulado em {stage:?}"
                )))
            } else {
                Ok(())
            }
        })),
    }
}

#[tokio::test]
async fn normal_startup_never_executes_preflight_or_compatibility() {
    let dir = tmp("startup");
    let path = dir.join("tina.db");
    setup_history(&path).await;

    let diagnostic = diagnose_preflight(&path).await.unwrap();
    assert_eq!(diagnostic.latest_version, 22);
    assert_eq!(diagnostic.supervisor_rows, 1);

    let err = Database::open(&path)
        .await
        .expect_err("023 não pode atualizar histórico append-only sozinha");
    assert!(err.to_string().contains("append-only"), "{err}");
    assert!(interrupted_marker_path(&path).is_none());
    assert!(backup_paths(&dir).is_empty());
    assert_eq!(audit_count(&path, "tina_upgrade_preflight_audit").await, 0);
    assert_eq!(versions(&path).await, (1..=22).collect::<Vec<_>>());
    assert_eq!(append_only_triggers(&path).await, (true, true));
    assert_eq!(integrity(&path).await, "ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn interruption_before_marker_leaves_database_protected() {
    let dir = tmp("before-marker");
    let path = dir.join("tina.db");
    setup_history(&path).await;

    let hooks = stopping_hooks(PreflightStage::AfterBackup);
    assert!(
        upgrade_with_history_preflight_hooked(&path, preflight_options(), hooks)
            .await
            .is_err()
    );

    assert!(interrupted_marker_path(&path).is_none());
    assert_eq!(backup_paths(&dir).len(), 1);
    assert_eq!(append_only_triggers(&path).await, (true, true));
    assert_eq!(versions(&path).await, (1..=22).collect::<Vec<_>>());
    assert_eq!(audit_count(&path, "tina_upgrade_preflight_audit").await, 0);
    assert_eq!(integrity(&path).await, "ok");
    assert_eq!(integrity(&backup_paths(&dir)[0]).await, "ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn interruptions_after_marker_are_recovered_without_unprotected_database() {
    for stage in [
        PreflightStage::AfterMarker,
        PreflightStage::AfterDropCommit,
        PreflightStage::AfterMigrations,
        PreflightStage::BeforeRestoreCommit,
        PreflightStage::AfterAuditCommit,
    ] {
        let dir = tmp(&format!("{stage:?}"));
        let path = dir.join("tina.db");
        setup_history(&path).await;

        let hooks = stopping_hooks(stage);
        let error = upgrade_with_history_preflight_hooked(&path, preflight_options(), hooks)
            .await
            .expect_err("interrupção simulada precisa ser reportada como falha");
        assert!(
            error.to_string().contains("encerramento simulado"),
            "{stage:?}: {error}"
        );

        // Marcador presente: o startup jamais tenta recuperar sozinho.
        assert!(
            interrupted_marker_path(&path).is_some(),
            "{stage:?}: marcador ausente"
        );
        let startup = Database::open(&path).await.unwrap_err();
        assert!(
            startup.to_string().contains("preflight 023 interrompido"),
            "{stage:?}: startup não falhou fechado: {startup}"
        );

        let backup = backup_paths(&dir);
        assert_eq!(backup.len(), 1, "{stage:?}: backup ausente");
        assert_eq!(integrity(&backup[0]).await, "ok", "{stage:?}");

        let recovery = recover_interrupted_preflight(&path, recovery_options()).await;
        let (triggers_supervisor, triggers_assignment) = append_only_triggers(&path).await;
        assert!(
            triggers_supervisor && triggers_assignment,
            "{stage:?}: triggers não restaurados"
        );
        assert_eq!(integrity(&path).await, "ok", "{stage:?}");
        assert!(
            interrupted_marker_path(&path).is_none(),
            "{stage:?}: marcador não consumido"
        );

        let complete = matches!(
            stage,
            PreflightStage::AfterMigrations
                | PreflightStage::BeforeRestoreCommit
                | PreflightStage::AfterAuditCommit
        );
        match recovery {
            Ok(report) => {
                assert!(
                    complete,
                    "{stage:?}: recuperação declarou sucesso com journal parcial"
                );
                assert!(report.upgrade_complete);
                assert_eq!(report.final_versions, (1..=24).collect::<Vec<_>>());
                let db = Database::open(&path).await.unwrap_or_else(|err| {
                    panic!("{stage:?}: startup após recuperação falhou: {err}")
                });
                assert!(
                    sqlx::query(
                        "UPDATE employee_supervisor_history SET reason='x' WHERE id='sup-a'"
                    )
                    .execute(db.pool())
                    .await
                    .is_err(),
                    "{stage:?}: append-only não restaurado"
                );
                drop(db);
            }
            Err(err) => {
                assert!(
                    !complete,
                    "{stage:?}: recuperação falhou com journal completo: {err}"
                );
                assert!(
                    err.to_string().contains("journal está incompleto"),
                    "{stage:?}: erro inesperado: {err}"
                );
                // O aplicativo continua falhando fechado (agora pelo journal).
                assert!(Database::open(&path).await.is_err());
            }
        }

        let audits = audit_count(&path, "tina_upgrade_preflight_audit").await;
        assert_eq!(audits, 1, "{stage:?}: auditoria deve ser única e atômica");
        assert_eq!(
            integrity(&backup[0]).await,
            "ok",
            "{stage:?}: backup alterado"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test]
async fn recovery_rejects_backup_that_does_not_match_marker() {
    let dir = tmp("bad-backup");
    let path = dir.join("tina.db");
    setup_history(&path).await;
    let hooks = stopping_hooks(PreflightStage::AfterDropCommit);
    assert!(
        upgrade_with_history_preflight_hooked(&path, preflight_options(), hooks)
            .await
            .is_err()
    );

    let backup = backup_paths(&dir)[0].clone();
    std::fs::write(&backup, b"backup corrompido").unwrap();
    let before_triggers = append_only_triggers(&path).await;
    let err = recover_interrupted_preflight(&path, recovery_options())
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("não corresponde")
            || err.to_string().contains("não pôde ser aberto")
            || err.to_string().contains("file is not a database"),
        "{err}"
    );
    assert_eq!(append_only_triggers(&path).await, before_triggers);
    assert!(interrupted_marker_path(&path).is_some());
    assert_eq!(audit_count(&path, "tina_upgrade_preflight_audit").await, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn recovery_requires_its_own_literal_confirmation() {
    let dir = tmp("recovery-confirm");
    let path = dir.join("tina.db");
    setup_history(&path).await;
    let hooks = stopping_hooks(PreflightStage::AfterMigrations);
    assert!(
        upgrade_with_history_preflight_hooked(&path, preflight_options(), hooks)
            .await
            .is_err()
    );

    let bad = RecoveryOptions {
        operator: "auditor",
        reason: "TINA-EXEC-25",
        confirmation: crate::infra::upgrade_preflight::REQUIRED_CONFIRMATION,
    };
    assert!(matches!(
        recover_interrupted_preflight(&path, bad).await,
        Err(TinaError::Config(_))
    ));
    assert!(interrupted_marker_path(&path).is_some());
    assert!(!append_only_triggers(&path).await.0);
    assert!(Database::open(&path).await.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migration_022_journal_schema_divergence_fails_closed() {
    let dir = tmp("022-divergence");
    let path = dir.join("tina.db");
    seed(&path, 21).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (22,'plan_proposal_link',1,?,0)")
            .bind(embedded_checksum(22))
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    let err = Database::open(&path).await.unwrap_err();
    assert!(
        err.to_string().contains("journal/schema divergentes"),
        "{err}"
    );
    assert!(err.to_string().contains("plan_id"), "{err}");
    assert!(!dir.join("backups").exists());
    assert_eq!(versions(&path).await, (1..=22).collect::<Vec<_>>());
    assert_eq!(integrity(&path).await, "ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migration_022_existing_plan_id_column_fails_closed() {
    let dir = tmp("022-column");
    let path = dir.join("tina.db");
    seed(&path, 21).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query("ALTER TABLE chat_department_proposals ADD COLUMN plan_id TEXT")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    let err = Database::open(&path).await.unwrap_err();
    assert!(
        err.to_string().to_lowercase().contains("duplicate column"),
        "{err}"
    );
    assert_eq!(versions(&path).await, (1..=21).collect::<Vec<_>>());
    assert!(!dir.join("backups").exists());
    assert_eq!(integrity(&path).await, "ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migration_022_partial_indexes_are_idempotent_but_wrong_definition_fails_closed() {
    // (a) `CREATE INDEX IF NOT EXISTS` torna a reaplicação dos índices segura.
    let dir = tmp("022-index-idempotent");
    let path = dir.join("tina.db");
    seed(&path, 21).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::raw_sql(&embedded_sql(22))
            .execute(&pool)
            .await
            .unwrap();
        for statement in embedded_sql(22)
            .lines()
            .filter(|line| line.starts_with("CREATE INDEX"))
        {
            sqlx::raw_sql(statement).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (22,'plan_proposal_link',1,?,0)")
            .bind(embedded_checksum(22))
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, (1..=24).collect::<Vec<_>>());
    drop(db);
    assert_eq!(integrity(&path).await, "ok");
    let _ = std::fs::remove_dir_all(&dir);

    // (b) índice parcialmente existente com definição errada: falha fechada
    // antes mesmo de aplicar as migrations 23 e 24.
    let dir = tmp("022-index-wrong");
    let path = dir.join("tina.db");
    seed(&path, 21).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query(
            "CREATE INDEX idx_chat_contract_drafts_plan ON chat_contract_drafts(company_id)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::raw_sql(&embedded_sql(22))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (22,'plan_proposal_link',1,?,0)")
            .bind(embedded_checksum(22))
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let err = Database::open(&path).await.unwrap_err();
    assert!(
        err.to_string().contains("journal/schema divergentes"),
        "{err}"
    );
    assert!(
        err.to_string()
            .contains("esperado ['installation_id', 'plan_id']"),
        "{err}"
    );
    assert_eq!(versions(&path).await, (1..=22).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migration_022_manual_attestation_path_is_verified() {
    // Recuperação manual segura: aplicar exatamente o SQL da 022 e atestar o
    // journal com o checksum incorporado. Nenhum dado é apagado.
    let dir = tmp("022-manual");
    let path = dir.join("tina.db");
    seed(&path, 21).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::raw_sql(&embedded_sql(22))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (22,'plan_proposal_link',1,?,0)")
            .bind(embedded_checksum(22))
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let db = Database::open(&path).await.unwrap();
    assert_eq!(versions(&path).await, (1..=24).collect::<Vec<_>>());
    drop(db);
    assert_eq!(integrity(&path).await, "ok");
    let _ = std::fs::remove_dir_all(&dir);
}

fn legacy_checksum() -> Vec<u8> {
    let template = sqlx::migrate!("./migration")
        .iter()
        .find(|m| m.version == 1)
        .unwrap()
        .clone();
    Migration::new(
        template.version,
        template.description.clone(),
        template.migration_type,
        Cow::Owned(LEGACY_001_SQL.to_owned()),
        template.no_tx,
    )
    .checksum
    .into_owned()
}

async fn seed_true_legacy(path: &Path) {
    let pool = raw_pool(path).await;
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS _sqlx_migrations (\
         version BIGINT PRIMARY KEY, description TEXT NOT NULL, \
         installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, \
         success BOOLEAN NOT NULL, checksum BLOB NOT NULL, execution_time BIGINT NOT NULL);",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (1,'initial',1,?,0)")
        .bind(legacy_checksum())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(LEGACY_001_SQL).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO installations(id,name,root_path,version,owner_uuid) VALUES ('inst-legacy','Legado','/tmp/legacy','0.1.0','owner-legacy')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO companies(id,installation_id,name,status) VALUES ('comp-legacy','inst-legacy','Empresa','active')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO departments(id,company_id,name,code) VALUES ('dept-legacy','comp-legacy','Finanças','FIN')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO positions(id,department_id,name,level,authority_level) VALUES ('pos-legacy','dept-legacy','Analista',1,0)")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO employees(id,position_id,name,model_config,is_active) VALUES ('emp-legacy','pos-legacy','Ana','{}',0)")
        .execute(&pool).await.unwrap();
    pool.close().await;
}

#[tokio::test]
async fn compat_001_interruptions_are_atomic() {
    for stage in [
        CompatibilityStage::AfterBackup,
        CompatibilityStage::BeforeCommit,
        CompatibilityStage::AfterCommit,
    ] {
        let dir = tmp(&format!("001-{stage:?}"));
        let path = dir.join("tina.db");
        seed_true_legacy(&path).await;

        let hooks = CompatibilityHooks {
            on_stage: Some(Box::new(move |observed| {
                if observed == stage {
                    Err(TinaError::Other(format!(
                        "encerramento simulado em {stage:?}"
                    )))
                } else {
                    Ok(())
                }
            })),
        };
        let options = CompatibilityOptions {
            operator: "auditor-operacional",
            reason: "TINA-EXEC-25",
            confirmation: CONFIRM_001,
        };
        let error = apply_compatibility_hooked(&path, options, hooks)
            .await
            .expect_err("interrupção simulada precisa ser reportada como falha");
        assert!(
            error.to_string().contains("encerramento simulado"),
            "{error}"
        );

        let diagnostic = diagnose_001(&path).await.unwrap();
        let committed = stage == CompatibilityStage::AfterCommit;
        assert_eq!(
            diagnostic.status == Legacy001Status::Current,
            committed,
            "{stage:?}: estado inesperado {:?}",
            diagnostic.status
        );
        let backup = backup_paths(&dir);
        assert_eq!(backup.len(), 1, "{stage:?}: backup ausente");
        assert_eq!(integrity(&backup[0]).await, "ok");
        assert_eq!(integrity(&path).await, "ok");
        assert_eq!(
            audit_count(&path, "tina_legacy_001_compatibility_audit").await,
            if committed { 1 } else { 0 },
            "{stage:?}: auditoria não atômica"
        );
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(SqliteConnectOptions::new().filename(&path).read_only(true))
            .await
            .unwrap();
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type='index' AND name='idx_departments_status'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        pool.close().await;
        assert_eq!(names.len(), if committed { 1 } else { 0 });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn collect_rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rust_files(&path, into);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            into.push(path);
        }
    }
}

#[test]
fn tauri_commands_use_only_installation_scoped_repository_helpers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_rust_files(&root.join("src-tauri/src/commands"), &mut files);
    assert!(!files.is_empty());

    // Helpers sem filtro são permitidos apenas em repositórios/internos.
    let forbidden = [
        "find_by_id(",
        "update_name_unrestricted",
        "archive_unrestricted",
        "can_archive(",
        "belongs_to_company(",
    ];
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap();
        for token in forbidden {
            assert!(
                !source.contains(token),
                "{} usa helper sem escopo: {token}",
                file.display()
            );
        }
        if source.contains("find_by_id_in_installation(") {
            assert!(
                source.contains("installation_id"),
                "{} usa busca escopada sem installation_id",
                file.display()
            );
        }
    }

    // Helper órfão detectado na auditoria: não pode virar ponto de entrada.
    let mut all_files = Vec::new();
    collect_rust_files(&root.join("src-tauri/src"), &mut all_files);
    let references = all_files
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .map(|source| source.matches("get_position_company_and_validate").count())
        .sum::<usize>();
    assert_eq!(
        references, 1,
        "helper não escopado não deve ganhar chamadores de produção"
    );
}

#[tokio::test]
async fn startup_rejects_dirty_journal_without_touching_database() {
    let dir = tmp("dirty-journal");
    let path = dir.join("tina.db");
    setup_history(&path).await;
    {
        let pool = raw_pool(&path).await;
        sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (23,'installation_scope',0,?,0)")
            .bind(embedded_checksum(23))
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let err = Database::open(&path).await.unwrap_err();
    assert!(
        err.to_string().contains("marcada como falha")
            || matches!(err, TinaError::Migration(MigrateError::Dirty(23))),
        "{err}"
    );
    assert_eq!(versions(&path).await.len(), 23);
    assert_eq!(append_only_triggers(&path).await, (true, true));
    assert!(backup_paths(&dir).is_empty());
    assert_eq!(integrity(&path).await, "ok");
    let _ = std::fs::remove_dir_all(&dir);
}
