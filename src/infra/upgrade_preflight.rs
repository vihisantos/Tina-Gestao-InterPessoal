//! Preparação explícita para o upgrade 022 → 023 em bancos com histórico.
//!
//! A migration 006 (`publicada`) cria triggers `BEFORE UPDATE` append-only em
//! `employee_supervisor_history` e `employee_assignment_history`. A migration
//! 023 (`publicada`) precisa fazer `UPDATE` nessas tabelas para preencher
//! `installation_id`. Quando existem linhas históricas, o SQLite aborta a 023.
//!
//! Não é possível corrigir isso editando 006 ou 023: migrations publicadas são
//! imutáveis. Este módulo oferece uma ferramenta **explícita** (nunca chamada
//! pelo startup) que, com backup verificado e confirmação literal:
//!
//! 1. grava um marcador de interrupção no sistema de arquivos;
//! 2. remove somente os dois triggers `reject_update`;
//! 3. aplica as migrations pendentes com o `Migrator` embutido;
//! 4. recria os triggers exatamente como a 006 os define;
//! 5. grava auditoria append-only na mesma transação da recriação;
//! 6. remove o marcador somente após validar journal, integridade e triggers.
//!
//! Se o processo morrer entre os passos 2 e 6, o marcador permanece. O startup
//! normal **falha fechado** ao detectá-lo e exige a recuperação explícita, que
//! restaura a proteção append-only sem reaplicar migrations automaticamente.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use crate::error::{Result, TinaError};

use super::migration_repair::{
    create_verified_backup_named, data_version, hex, journal_fingerprint, table_counts,
};

/// Confirmação literal exigida para a preparação do histórico.
pub const REQUIRED_CONFIRMATION: &str = "PREPARAR-HISTORICO-023-COM-BACKUP-VERIFICADO";
/// Confirmação literal exigida para recuperar um preflight interrompido.
pub const RECOVERY_CONFIRMATION: &str = "RECUPERAR-PREFLIGHT-023-COM-BACKUP-VERIFICADO";

const SUPERVISOR_REJECT_UPDATE: &str = "employee_supervisor_history_reject_update";
const ASSIGNMENT_REJECT_UPDATE: &str = "employee_assignment_history_reject_update";

const RESTORE_SUPERVISOR_DDL: &str = r#"
CREATE TRIGGER IF NOT EXISTS employee_supervisor_history_reject_update
BEFORE UPDATE ON employee_supervisor_history
BEGIN
    SELECT RAISE(ABORT, 'employee_supervisor_history is append-only: UPDATE rejected');
END;
"#;

const RESTORE_ASSIGNMENT_DDL: &str = r#"
CREATE TRIGGER IF NOT EXISTS employee_assignment_history_reject_update
BEFORE UPDATE ON employee_assignment_history
BEGIN
    SELECT RAISE(ABORT, 'employee_assignment_history is append-only: UPDATE rejected');
END;
"#;

const PREFLIGHT_AUDIT_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS tina_upgrade_preflight_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    occurred_at TEXT NOT NULL DEFAULT (datetime('now')),
    kind TEXT NOT NULL,
    token TEXT NOT NULL DEFAULT '',
    supervisor_rows_before INTEGER NOT NULL,
    assignment_rows_before INTEGER NOT NULL,
    backup_path TEXT NOT NULL,
    backup_integrity TEXT NOT NULL,
    db_integrity TEXT NOT NULL,
    table_counts_before TEXT NOT NULL,
    journal_before TEXT NOT NULL,
    operator TEXT NOT NULL,
    reason TEXT NOT NULL,
    confirmation TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS tina_upgrade_preflight_audit_no_update
BEFORE UPDATE ON tina_upgrade_preflight_audit
BEGIN
    SELECT RAISE(ABORT, 'auditoria de preflight é append-only');
END;
CREATE TRIGGER IF NOT EXISTS tina_upgrade_preflight_audit_no_delete
BEFORE DELETE ON tina_upgrade_preflight_audit
BEGIN
    SELECT RAISE(ABORT, 'auditoria de preflight é append-only');
END;
"#;

/// Etapas instrumentadas para simulação de encerramento inesperado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreflightStage {
    /// Backup verificado criado; marcador ainda não gravado.
    AfterBackup,
    /// Marcador gravado; triggers ainda presentes.
    AfterMarker,
    /// Triggers removidos em transação confirmada; migrations não iniciadas.
    AfterDropCommit,
    /// `Migrator` concluído (com sucesso ou erro); triggers ainda ausentes.
    AfterMigrations,
    /// Auditoria inserida, mas antes do `COMMIT` da restauração.
    BeforeRestoreCommit,
    /// Restauração e auditoria confirmadas; marcador ainda presente.
    AfterAuditCommit,
}

/// Ganchos de teste para interromper o preflight em ponto determinístico.
///
/// O callback recebe a etapa e pode retornar erro para simular morte do
/// processo antes daquela etapa. Não é usado pelo caminho operacional normal.
#[derive(Default)]
pub struct PreflightHooks {
    /// Chamado em cada etapa instrumentada.
    pub on_stage: Option<Box<dyn Fn(PreflightStage) -> Result<()> + Send + Sync>>,
}

impl PreflightHooks {
    /// Cria ganchos vazios.
    pub fn new() -> Self {
        Self::default()
    }

    fn fire(&self, stage: PreflightStage) -> Result<()> {
        if let Some(callback) = &self.on_stage {
            callback(stage)?;
        }
        Ok(())
    }
}

/// Entrada do journal preservada no marcador para comparação com o backup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JournalEntry {
    /// Versão da migration.
    pub version: i64,
    /// Checksum em hexadecimal.
    pub checksum: String,
    /// Se a migration foi concluída com sucesso.
    pub success: bool,
}

/// Marcador persistente de preflight interrompido.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightMarker {
    /// Identificador único da tentativa, também gravado na auditoria.
    pub token: String,
    /// Nanossegundos de criação (sem dependência de biblioteca de data/hora).
    pub created_at_nanos: String,
    /// Caminho do backup verificado criado antes de qualquer escrita.
    pub backup_path: String,
    /// Versão máxima do journal antes do preflight.
    pub latest_version: i64,
    /// Journal completo antes do preflight.
    pub journal: Vec<JournalEntry>,
    /// Contadores de todas as tabelas antes do preflight.
    pub counts: BTreeMap<String, i64>,
    /// `PRAGMA data_version` observado antes do preflight.
    pub data_version: i64,
}

/// Parâmetros de autorização da preparação.
#[derive(Debug, Clone, Copy)]
pub struct PreflightOptions<'a> {
    /// Identificador de quem autorizou a operação.
    pub operator: &'a str,
    /// Motivo ou ticket registrado.
    pub reason: &'a str,
    /// Confirmação literal `REQUIRED_CONFIRMATION`.
    pub confirmation: &'a str,
}

/// Parâmetros de autorização da recuperação.
#[derive(Debug, Clone, Copy)]
pub struct RecoveryOptions<'a> {
    /// Identificador de quem autorizou a recuperação.
    pub operator: &'a str,
    /// Motivo ou ticket registrado.
    pub reason: &'a str,
    /// Confirmação literal `RECOVERY_CONFIRMATION`.
    pub confirmation: &'a str,
}

/// Estado observado antes da preparação.
#[derive(Debug)]
pub struct PreflightDiagnostic {
    /// Versão máxima aplicada no journal.
    pub latest_version: i64,
    /// Linhas em `employee_supervisor_history`.
    pub supervisor_rows: i64,
    /// Linhas em `employee_assignment_history`.
    pub assignment_rows: i64,
    /// Trigger append-only da 006 presente no supervisor.
    pub supervisor_trigger: bool,
    /// Trigger append-only da 006 presente nas movimentações.
    pub assignment_trigger: bool,
    /// Resultado de `PRAGMA integrity_check`.
    pub integrity: String,
    /// Contadores de todas as tabelas.
    pub table_counts: BTreeMap<String, i64>,
}

/// Resultado da preparação concluída.
#[derive(Debug)]
pub struct PreflightReport {
    /// Estado lido antes de qualquer escrita.
    pub diagnostic: PreflightDiagnostic,
    /// Backup verificado criado antes de qualquer escrita.
    pub backup_path: PathBuf,
    /// Versões presentes no journal depois da preparação.
    pub final_versions: Vec<i64>,
    /// Identificador da auditoria append-only.
    pub attestation_id: i64,
}

/// Resultado da recuperação explícita de um preflight interrompido.
#[derive(Debug)]
pub struct RecoveryReport {
    /// Marcador consumido.
    pub marker: PreflightMarker,
    /// Versões presentes no journal depois da recuperação.
    pub final_versions: Vec<i64>,
    /// Indica se o upgrade até a versão mais recente ficou completo.
    pub upgrade_complete: bool,
    /// Identificador da auditoria de recuperação.
    pub attestation_id: i64,
    /// Backup verificado usado como evidência.
    pub backup_path: PathBuf,
}

fn validate_operator(options: (&str, &str, &str), confirmation: &str) -> Result<()> {
    let (operator, reason, provided) = options;
    if operator.trim().is_empty() {
        return Err(TinaError::Config(
            "operação exige identificador do operador".into(),
        ));
    }
    if reason.trim().is_empty() {
        return Err(TinaError::Config(
            "operação exige motivo/ticket registrado".into(),
        ));
    }
    if provided != confirmation {
        return Err(TinaError::Config(format!(
            "confirmação explícita ausente: informe exatamente '{confirmation}'"
        )));
    }
    Ok(())
}

fn validate_options(options: &PreflightOptions<'_>) -> Result<()> {
    validate_operator(
        (options.operator, options.reason, options.confirmation),
        REQUIRED_CONFIRMATION,
    )
}

fn validate_recovery(options: &RecoveryOptions<'_>) -> Result<()> {
    validate_operator(
        (options.operator, options.reason, options.confirmation),
        RECOVERY_CONFIRMATION,
    )
}

async fn pool_for(path: &Path) -> Result<SqlitePool> {
    Ok(SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(false)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_secs(5))
                .foreign_keys(true),
        )
        .await?)
}

async fn trigger_exists(conn: &mut SqliteConnection, name: &str) -> Result<bool> {
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name=?")
            .bind(name)
            .fetch_one(&mut *conn)
            .await?;
    Ok(count == 1)
}

async fn diagnose_conn_inner(
    conn: &mut SqliteConnection,
    allow_dirty: bool,
) -> Result<PreflightDiagnostic> {
    let journal_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if journal_exists == 0 {
        return Err(TinaError::MigrationChecksumConflict(
            "banco sem journal de migrations; execute a inicialização normal".into(),
        ));
    }
    let journal = journal_fingerprint(&mut *conn).await?;
    if !allow_dirty && journal.iter().any(|(_, _, success)| !*success) {
        return Err(TinaError::MigrationChecksumConflict(
            "journal sujo exige decisão manual antes do preflight".into(),
        ));
    }
    let latest_version = journal
        .iter()
        .map(|(version, _, _)| *version)
        .max()
        .unwrap_or(0);
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut *conn)
        .await?;
    let counts = table_counts(&mut *conn).await?;
    if latest_version < 6 {
        return Ok(PreflightDiagnostic {
            latest_version,
            supervisor_rows: 0,
            assignment_rows: 0,
            supervisor_trigger: false,
            assignment_trigger: false,
            integrity,
            table_counts: counts,
        });
    }
    let supervisor_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM employee_supervisor_history")
            .fetch_one(&mut *conn)
            .await?;
    let assignment_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM employee_assignment_history")
            .fetch_one(&mut *conn)
            .await?;
    Ok(PreflightDiagnostic {
        latest_version,
        supervisor_rows,
        assignment_rows,
        supervisor_trigger: trigger_exists(&mut *conn, SUPERVISOR_REJECT_UPDATE).await?,
        assignment_trigger: trigger_exists(&mut *conn, ASSIGNMENT_REJECT_UPDATE).await?,
        integrity,
        table_counts: counts,
    })
}

async fn diagnose_conn(conn: &mut SqliteConnection) -> Result<PreflightDiagnostic> {
    diagnose_conn_inner(conn, false).await
}

/// Diagnóstico somente leitura.
pub async fn diagnose(path: &Path) -> Result<PreflightDiagnostic> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await?;
    let mut conn = pool.acquire().await?;
    diagnose_conn(&mut *conn).await
}

fn marker_path(db_path: &Path) -> PathBuf {
    let parent = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = db_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "tina.db".to_string());
    parent.join(format!(".{name}.preflight-023.inprogress.json"))
}

/// Caminho do marcador de interrupção, quando presente.
pub fn interrupted_marker_path(db_path: &Path) -> Option<PathBuf> {
    let path = marker_path(db_path);
    path.is_file().then_some(path)
}

/// Verificação usada pelo startup: nunca recupera, apenas falha fechado.
pub fn assert_no_interrupted_preflight(db_path: &Path) -> Result<()> {
    if let Some(path) = interrupted_marker_path(db_path) {
        return Err(TinaError::Other(format!(
            "preflight 023 interrompido detectado em {}; startup bloqueado. \
             Execute a recuperação explícita (cargo run --example recover_history_preflight -- \
             <caminho-do-tina.db>) com confirmação literal antes de abrir o aplicativo. \
             Nenhum dado foi apagado automaticamente.",
            path.display()
        )));
    }
    Ok(())
}

fn write_marker(db_path: &Path, marker: &PreflightMarker) -> Result<()> {
    let path = marker_path(db_path);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    serde_json::to_writer(&mut file, marker)
        .map_err(|err| TinaError::Other(format!("falha ao serializar marcador: {err}")))?;
    file.flush()?;
    file.sync_all()?;
    Ok(())
}

fn read_marker(db_path: &Path) -> Result<PreflightMarker> {
    let path = marker_path(db_path);
    let bytes = std::fs::read(&path).map_err(|err| {
        TinaError::Other(format!(
            "marcador de preflight interrompido não pôde ser lido ({}): {err}",
            path.display()
        ))
    })?;
    serde_json::from_slice(&bytes)
        .map_err(|err| TinaError::Other(format!("marcador de preflight inválido: {err}")))
}

fn delete_marker(db_path: &Path) -> Result<()> {
    let path = marker_path(db_path);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

async fn drop_reject_triggers(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("DROP TRIGGER IF EXISTS employee_supervisor_history_reject_update")
        .execute(&mut *conn)
        .await?;
    sqlx::query("DROP TRIGGER IF EXISTS employee_assignment_history_reject_update")
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn restore_reject_triggers(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::raw_sql(RESTORE_SUPERVISOR_DDL)
        .execute(&mut *conn)
        .await?;
    sqlx::raw_sql(RESTORE_ASSIGNMENT_DDL)
        .execute(&mut *conn)
        .await?;
    if !trigger_exists(&mut *conn, SUPERVISOR_REJECT_UPDATE).await?
        || !trigger_exists(&mut *conn, ASSIGNMENT_REJECT_UPDATE).await?
    {
        return Err(TinaError::Other(
            "não foi possível restaurar os triggers append-only da migration 006".into(),
        ));
    }
    Ok(())
}

fn journal_text(journal: &[(i64, Vec<u8>, bool)]) -> String {
    journal
        .iter()
        .map(|(version, checksum, success)| format!("{version}:{}={success}", hex(checksum)))
        .collect::<Vec<_>>()
        .join("; ")
}

fn journal_entries(journal: &[(i64, Vec<u8>, bool)]) -> Vec<JournalEntry> {
    journal
        .iter()
        .map(|(version, checksum, success)| JournalEntry {
            version: *version,
            checksum: hex(checksum),
            success: *success,
        })
        .collect()
}

async fn ensure_audit_token_column(conn: &mut SqliteConnection) -> Result<()> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('tina_upgrade_preflight_audit') WHERE name='token'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if count == 0 {
        sqlx::query(
            "ALTER TABLE tina_upgrade_preflight_audit ADD COLUMN token TEXT NOT NULL DEFAULT ''",
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn insert_audit(
    conn: &mut SqliteConnection,
    kind: &str,
    token: &str,
    diagnostic: &PreflightDiagnostic,
    backup_path: &Path,
    integrity: &str,
    counts_before: &BTreeMap<String, i64>,
    journal_before: &[(i64, Vec<u8>, bool)],
    operator: &str,
    reason: &str,
    confirmation: &str,
) -> Result<i64> {
    sqlx::raw_sql(PREFLIGHT_AUDIT_DDL)
        .execute(&mut *conn)
        .await?;
    ensure_audit_token_column(&mut *conn).await?;
    // Uma tentativa (token) produz no máximo uma linha de auditoria, mesmo
    // quando a recuperação acontece depois de um commit parcial.
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM tina_upgrade_preflight_audit WHERE token=? ORDER BY id LIMIT 1",
    )
    .bind(token)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let result = sqlx::query(
        "INSERT INTO tina_upgrade_preflight_audit \
         (kind, token, supervisor_rows_before, assignment_rows_before, backup_path, \
          backup_integrity, db_integrity, table_counts_before, journal_before, \
          operator, reason, confirmation) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(kind)
    .bind(token)
    .bind(diagnostic.supervisor_rows)
    .bind(diagnostic.assignment_rows)
    .bind(backup_path.to_string_lossy().to_string())
    .bind("ok")
    .bind(integrity)
    .bind(format!("{counts_before:?}"))
    .bind(journal_text(journal_before))
    .bind(operator)
    .bind(reason)
    .bind(confirmation)
    .execute(&mut *conn)
    .await?;
    Ok(result.last_insert_rowid())
}

/// Executa a preparação explícita e o upgrade até a versão mais recente.
pub async fn upgrade_with_history_preflight(
    path: &Path,
    options: PreflightOptions<'_>,
) -> Result<PreflightReport> {
    upgrade_with_history_preflight_hooked(path, options, PreflightHooks::new()).await
}

/// Variante instrumentada usada pelos testes de interrupção.
pub async fn upgrade_with_history_preflight_hooked(
    path: &Path,
    options: PreflightOptions<'_>,
    hooks: PreflightHooks,
) -> Result<PreflightReport> {
    validate_options(&options)?;
    assert_no_interrupted_preflight(path)?;

    let pool = pool_for(path).await?;
    let mut conn = pool.acquire().await?;
    let diagnostic = diagnose_conn(&mut *conn).await?;
    if diagnostic.integrity != "ok" {
        return Err(TinaError::Other(format!(
            "PRAGMA integrity_check falhou: {}",
            diagnostic.integrity
        )));
    }
    if diagnostic.latest_version >= 23 {
        return Err(TinaError::MigrationChecksumConflict(
            "migration 023 já aplicada; preflight desnecessário".into(),
        ));
    }
    if diagnostic.latest_version < 6 {
        return Err(TinaError::MigrationChecksumConflict(
            "banco anterior à migration 006; execute a inicialização normal".into(),
        ));
    }
    if !diagnostic.supervisor_trigger || !diagnostic.assignment_trigger {
        return Err(TinaError::MigrationChecksumConflict(
            "triggers append-only da 006 ausentes; não é seguro preparar o histórico".into(),
        ));
    }
    if diagnostic.supervisor_rows == 0 && diagnostic.assignment_rows == 0 {
        return Err(TinaError::MigrationChecksumConflict(
            "sem linhas históricas; a inicialização normal já é suficiente".into(),
        ));
    }

    let data_version_before = data_version(&mut *conn).await?;
    let counts_before = table_counts(&mut *conn).await?;
    let journal_before = journal_fingerprint(&mut *conn).await?;
    let backup_path =
        create_verified_backup_named(&mut *conn, path, "migration-023-preflight").await?;
    hooks.fire(PreflightStage::AfterBackup)?;

    let token = Uuid::new_v4().to_string();
    let marker = PreflightMarker {
        token: token.clone(),
        created_at_nanos: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|err| TinaError::Other(format!("relógio inválido: {err}")))?
            .as_nanos()
            .to_string(),
        backup_path: backup_path.to_string_lossy().into_owned(),
        latest_version: diagnostic.latest_version,
        journal: journal_entries(&journal_before),
        counts: counts_before.clone(),
        data_version: data_version_before,
    };
    write_marker(path, &marker)?;
    hooks.fire(PreflightStage::AfterMarker)?;

    // Remove os triggers em transação confirmada: as migrations seguem em
    // conexões distintas (o SQLxSQLite abre transação por migration).
    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
    let drop_outcome: Result<()> = async {
        let dv = data_version(&mut *conn).await?;
        if dv != data_version_before {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "banco alterado por outro processo antes do preflight; backup em {}",
                backup_path.display()
            )));
        }
        drop_reject_triggers(&mut *conn).await
    }
    .await;
    match drop_outcome {
        Ok(()) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
        }
        Err(err) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            return Err(err);
        }
    }
    hooks.fire(PreflightStage::AfterDropCommit)?;

    let migrator = sqlx::migrate!("./migration");
    let migration_result = migrator.run(&pool).await;
    hooks.fire(PreflightStage::AfterMigrations)?;

    // Recria os triggers mesmo se as migrations falharem, para não deixar o
    // banco desprotegido. Auditoria e restauração compartilham a transação.
    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
    let restore_outcome: Result<(i64, String)> = async {
        restore_reject_triggers(&mut *conn).await?;
        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&mut *conn)
            .await?;
        let kind = if migration_result.is_ok() {
            "restore_append_only_triggers_after_023"
        } else {
            "migration_failed_triggers_restored"
        };
        let id = insert_audit(
            &mut *conn,
            kind,
            &token,
            &diagnostic,
            &backup_path,
            &integrity,
            &counts_before,
            &journal_before,
            options.operator,
            options.reason,
            options.confirmation,
        )
        .await?;
        hooks.fire(PreflightStage::BeforeRestoreCommit)?;
        Ok((id, integrity))
    }
    .await;

    let (attestation_id, integrity_after) = match restore_outcome {
        Ok(value) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            value
        }
        Err(err) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            return Err(err);
        }
    };

    hooks.fire(PreflightStage::AfterAuditCommit)?;

    if integrity_after != "ok" {
        return Err(TinaError::Other(format!(
            "integrity_check falhou após o upgrade: {integrity_after}; backup em {}",
            backup_path.display()
        )));
    }
    if let Err(err) = migration_result {
        return Err(TinaError::Other(format!(
            "migrations falharam; triggers restaurados e auditoria gravada; \
             backup em {}: {err}",
            backup_path.display()
        )));
    }

    let final_versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *conn)
            .await?;
    let expected = migrator.iter().map(|m| m.version).collect::<Vec<_>>();
    if final_versions != expected {
        return Err(TinaError::MigrationChecksumConflict(format!(
            "upgrade incompleto: {:?} != {:?}; backup em {}",
            final_versions,
            expected,
            backup_path.display()
        )));
    }
    let final_diagnostic = diagnose_conn(&mut *conn).await?;
    if !final_diagnostic.supervisor_trigger || !final_diagnostic.assignment_trigger {
        return Err(TinaError::Other(
            "triggers append-only não restaurados após o upgrade".into(),
        ));
    }
    super::schema_guard::validate_after_migrations(&mut *conn).await?;

    delete_marker(path)?;

    Ok(PreflightReport {
        diagnostic,
        backup_path,
        final_versions,
        attestation_id,
    })
}

/// Recupera explicitamente um preflight interrompido.
///
/// Restaura somente a proteção append-only e consome o marcador. Não reaplica
/// migrations, não apaga journal sujo e nunca é chamada pelo startup.
pub async fn recover_interrupted_preflight(
    path: &Path,
    options: RecoveryOptions<'_>,
) -> Result<RecoveryReport> {
    validate_recovery(&options)?;
    let marker = read_marker(path)?;
    let backup_path = PathBuf::from(&marker.backup_path);
    if !backup_path.is_file() {
        return Err(TinaError::Other(format!(
            "backup registrado no marcador não existe: {}",
            backup_path.display()
        )));
    }

    // Backup íntegro e idêntico ao estado registrado antes da interrupção.
    let backup_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&backup_path)
                .read_only(true),
        )
        .await
        .map_err(|err| {
            TinaError::Other(format!(
                "backup de {} não pôde ser aberto para verificação: {err}",
                backup_path.display()
            ))
        })?;
    let mut backup_conn = backup_pool.acquire().await?;
    let backup_integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut *backup_conn)
        .await?;
    let backup_counts = table_counts(&mut *backup_conn).await?;
    let backup_journal = journal_entries(&journal_fingerprint(&mut *backup_conn).await?);
    drop(backup_conn);
    backup_pool.close().await;
    if backup_integrity != "ok"
        || backup_counts != marker.counts
        || backup_journal != marker.journal
    {
        return Err(TinaError::Other(format!(
            "backup de {} não corresponde ao estado registrado no marcador; recuperação abortada",
            backup_path.display()
        )));
    }

    let pool = pool_for(path).await?;
    let mut conn = pool.acquire().await?;
    let diagnostic = diagnose_conn_inner(&mut *conn, true).await?;
    if diagnostic.integrity != "ok" {
        return Err(TinaError::Other(format!(
            "PRAGMA integrity_check do banco falhou: {}",
            diagnostic.integrity
        )));
    }

    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
    let outcome: Result<i64> = async {
        restore_reject_triggers(&mut *conn).await?;
        let current_journal = journal_fingerprint(&mut *conn).await?;
        insert_audit(
            &mut *conn,
            "recover_interrupted_preflight",
            &marker.token,
            &diagnostic,
            &backup_path,
            &diagnostic.integrity,
            &marker.counts,
            &current_journal,
            options.operator,
            options.reason,
            options.confirmation,
        )
        .await
    }
    .await;
    let attestation_id = match outcome {
        Ok(id) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            id
        }
        Err(err) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            return Err(err);
        }
    };

    let final_versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *conn)
            .await?;
    let expected = sqlx::migrate!("./migration")
        .iter()
        .map(|m| m.version)
        .collect::<Vec<_>>();
    let upgrade_complete = final_versions == expected;
    let final_diagnostic = diagnose_conn_inner(&mut *conn, true).await?;
    if !final_diagnostic.supervisor_trigger || !final_diagnostic.assignment_trigger {
        return Err(TinaError::Other(
            "recuperação não conseguiu restaurar os triggers append-only da 006".into(),
        ));
    }
    delete_marker(path)?;

    if !upgrade_complete {
        return Err(TinaError::Other(format!(
            "proteção restaurada e auditoria gravada, mas o journal está incompleto ({:?}); \
             a aplicação continuará falhando fechado até decisão manual. Backup em {}",
            final_versions,
            backup_path.display()
        )));
    }

    Ok(RecoveryReport {
        marker,
        final_versions,
        upgrade_complete,
        attestation_id,
        backup_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_literals_are_explicit() {
        assert!(REQUIRED_CONFIRMATION.contains("BACKUP-VERIFICADO"));
        assert!(RECOVERY_CONFIRMATION.contains("BACKUP-VERIFICADO"));
        assert!(RESTORE_SUPERVISOR_DDL.contains("append-only"));
        assert!(RESTORE_ASSIGNMENT_DDL.contains("append-only"));
    }

    #[test]
    fn marker_path_is_derived_from_database_path() {
        let dir = std::env::temp_dir().join(format!("tina-marker-{}", Uuid::new_v4()));
        let db = dir.join("tina.db");
        assert_eq!(
            marker_path(&db),
            dir.join(".tina.db.preflight-023.inprogress.json")
        );
    }
}
