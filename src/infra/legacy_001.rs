//! Compatibilidade explícita e auditável com a `001_initial.sql` publicada em
//! `d42d7e1`.
//!
//! A versão histórica não contém `departments.status` nem `positions.status`;
//! a versão atual (`e5c070c`) contém. Isso **não** é drift de quebra de linha:
//! o SQLx rejeita o checksum antigo com razão, e o reparo LF/CRLF existente não
//! se aplica.
//!
//! Este módulo não é chamado pelo startup. Ele oferece:
//!
//! - diagnóstico somente leitura e classificação do checksum;
//! - aplicação explícita (com confirmação literal) de um DDL fixo e revisado;
//! - backup verificado antes de qualquer escrita;
//! - auditoria append-only gravada na mesma transação da normalização do
//!   checksum.
//!
//! Nenhuma migration publicada é editada e nenhum SQL fornecido pelo operador é
//! aceito.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::migrate::Migration;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqliteConnection;

use crate::error::{Result, TinaError};

use super::migration_repair::{
    checksum_for_sql, create_verified_backup_named, data_version, hex, journal_fingerprint,
    table_counts, AppliedMigration,
};

/// Bytes exatos do blob `d42d7e1:migration/001_initial.sql`.
pub const LEGACY_001_SQL: &str = include_str!("../tests/fixtures/001_initial_d42d7e1.sql");

/// SHA-384 publicado da versão legada em LF (confirmado nos bytes da fixture).
pub const EXPECTED_LEGACY_SHA384_LF: &str =
    "131f65b5c370e596b42c3e6d3a2ce14ae3b611dce158a2591f56a5aaac14df7efb8d52303839a686b0b8b214d32bc93d";

/// SHA-384 da versão legada em CRLF.
pub const EXPECTED_LEGACY_SHA384_CRLF: &str =
    "f8629ed15f252dad17be2e14ff87dceda767bfa5cb3598abeb47ce070f76e9359b3de2dba88253c4e368bfd3df1ed860";

/// Confirmação literal exigida para autorizar a compatibilidade.
pub const REQUIRED_CONFIRMATION: &str = "APLICAR-COMPATIBILIDADE-001-COM-BACKUP-VERIFICADO";

/// Identificador registrado na auditoria para o DDL fixo aplicado.
pub const COMPATIBILITY_SQL_ID: &str = "compat-001-status-columns-v1";

/// DDL fixo, equivalente ao delta semântico `d42d7e1 → e5c070c`.
pub fn compatibility_ddl() -> Vec<&'static str> {
    vec![
        "ALTER TABLE departments ADD COLUMN status TEXT NOT NULL DEFAULT 'active' \
         CHECK (status IN ('active', 'inactive', 'suspended'))",
        "CREATE INDEX IF NOT EXISTS idx_departments_status ON departments(status)",
        "ALTER TABLE positions ADD COLUMN status TEXT NOT NULL DEFAULT 'active' \
         CHECK (status IN ('active', 'inactive', 'suspended'))",
        "CREATE INDEX IF NOT EXISTS idx_positions_status ON positions(status)",
    ]
}

const COMPAT_AUDIT_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS tina_legacy_001_compatibility_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    occurred_at TEXT NOT NULL DEFAULT (datetime('now')),
    kind TEXT NOT NULL,
    old_checksum TEXT NOT NULL,
    new_checksum TEXT NOT NULL,
    compatibility_sql_id TEXT NOT NULL,
    applied_ddl TEXT NOT NULL,
    backup_path TEXT NOT NULL,
    backup_integrity TEXT NOT NULL,
    db_integrity_before TEXT NOT NULL,
    table_counts_before TEXT NOT NULL,
    journal_before TEXT NOT NULL,
    schema_before TEXT NOT NULL,
    operator TEXT NOT NULL,
    reason TEXT NOT NULL,
    confirmation TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS tina_legacy_001_audit_no_update
BEFORE UPDATE ON tina_legacy_001_compatibility_audit
BEGIN
    SELECT RAISE(ABORT, 'auditoria de compatibilidade 001 é append-only');
END;
CREATE TRIGGER IF NOT EXISTS tina_legacy_001_audit_no_delete
BEFORE DELETE ON tina_legacy_001_compatibility_audit
BEGIN
    SELECT RAISE(ABORT, 'auditoria de compatibilidade 001 é append-only');
END;
"#;

/// Classificação do checksum e do schema da migration 001.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Legacy001Status {
    /// Checksum já corresponde ao SQL incorporado (em LF ou CRLF).
    Current,
    /// Checksum legado conhecido e schema ainda sem as colunas/índices.
    SemanticDivergenceEligible,
    /// Checksum legado, mas o schema já foi tornado compatível manualmente.
    SchemaAlreadyCompatible,
    /// Checksum atual, porém o schema está incompleto: intervenção manual.
    SchemaInconsistent,
    /// Checksum fora da allowlist: nunca reparar.
    UnknownChecksum,
    /// `_sqlx_migrations` ausente.
    MissingJournal,
    /// `_sqlx_migrations` presente, mas sem a versão 1.
    MissingVersion1,
}

impl Legacy001Status {
    /// Indica se o caso pode seguir para o fluxo explícito de compatibilidade.
    pub fn is_eligible(self) -> bool {
        matches!(
            self,
            Self::SemanticDivergenceEligible | Self::SchemaAlreadyCompatible
        )
    }
}

/// Resultado do diagnóstico somente leitura.
#[derive(Debug)]
pub struct Legacy001Diagnostic {
    /// Classificação do checksum e do schema da versão 1.
    pub status: Legacy001Status,
    /// Checksum SHA-384 registrado no `_sqlx_migrations` em hexadecimal.
    pub stored_checksum: Option<String>,
    /// Checksum SHA-384 incorporado no binário em hexadecimal.
    pub embedded_checksum: String,
    /// Indica se `departments.status` existe no schema.
    pub departments_status_column: bool,
    /// Indica se `positions.status` existe no schema.
    pub positions_status_column: bool,
    /// Indica se `idx_departments_status` existe no schema.
    pub departments_status_index: bool,
    /// Indica se `idx_positions_status` existe no schema.
    pub positions_status_index: bool,
    /// Resultado de `PRAGMA integrity_check`.
    pub integrity: String,
    /// Contadores de todas as tabelas antes de qualquer alteração.
    pub table_counts: BTreeMap<String, i64>,
}

/// Parâmetros obrigatórios de autorização da compatibilidade.
#[derive(Debug, Clone, Copy)]
pub struct CompatibilityOptions<'a> {
    /// Identificador de quem autorizou a operação.
    pub operator: &'a str,
    /// Motivo ou ticket que justifica a compatibilidade.
    pub reason: &'a str,
    /// Confirmação literal `REQUIRED_CONFIRMATION`.
    pub confirmation: &'a str,
}

/// Etapas instrumentadas para simulação de encerramento inesperado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatibilityStage {
    /// Backup verificado criado; nenhuma escrita feita no banco original.
    AfterBackup,
    /// DDL, auditoria e normalização prontos, antes do `COMMIT`.
    BeforeCommit,
    /// Transação confirmada, antes da validação final.
    AfterCommit,
}

/// Ganchos de teste para interromper a compatibilidade em ponto determinístico.
#[derive(Default)]
pub struct CompatibilityHooks {
    /// Chamado em cada etapa instrumentada.
    pub on_stage: Option<Box<dyn Fn(CompatibilityStage) -> Result<()> + Send + Sync>>,
}

impl CompatibilityHooks {
    /// Cria ganchos vazios.
    pub fn new() -> Self {
        Self::default()
    }

    fn fire(&self, stage: CompatibilityStage) -> Result<()> {
        if let Some(callback) = &self.on_stage {
            callback(stage)?;
        }
        Ok(())
    }
}

/// Resultado da compatibilidade aplicada com sucesso.
#[derive(Debug)]
pub struct CompatibilityReport {
    /// Estado final validado depois da compatibilidade.
    pub diagnostic: Legacy001Diagnostic,
    /// Indica se algum DDL foi aplicado (falso quando o schema já era compatível).
    pub applied_ddl: bool,
    /// Caminho do backup verificado criado antes de qualquer escrita.
    pub backup_path: PathBuf,
    /// Identificador da linha de auditoria append-only gravada na transação.
    pub attestation_id: i64,
}

fn embedded_v1() -> Migration {
    sqlx::migrate!("./migration")
        .iter()
        .find(|migration| migration.version == 1 && !migration.migration_type.is_down_migration())
        .expect("migration 1 existe no binário")
        .clone()
}

fn checksum_hex_of(sql: &str, template: &Migration) -> String {
    hex(checksum_for_sql(
        template.version,
        template.description.clone(),
        template.migration_type,
        template.no_tx,
        sql,
    )
    .as_slice())
}

/// Checksums legados conhecidos (LF e CRLF), derivados da fixture real.
pub fn known_legacy_checksums() -> Vec<String> {
    let template = embedded_v1();
    let lf = LEGACY_001_SQL.replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    vec![
        checksum_hex_of(&lf, &template),
        checksum_hex_of(&crlf, &template),
    ]
}

/// Checksums aceitos como "versão atual" (LF e CRLF do SQL atual).
pub fn known_current_checksums() -> Vec<String> {
    let template = embedded_v1();
    let lf = template.sql.replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    vec![
        checksum_hex_of(&lf, &template),
        checksum_hex_of(&crlf, &template),
    ]
}

async fn schema_state(conn: &mut SqliteConnection) -> Result<(bool, bool, bool, bool)> {
    let dep_column: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('departments') WHERE name='status'",
    )
    .fetch_one(&mut *conn)
    .await?;
    let pos_column: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('positions') WHERE name='status'",
    )
    .fetch_one(&mut *conn)
    .await?;
    let dep_index: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master \
         WHERE type='index' AND name='idx_departments_status'",
    )
    .fetch_one(&mut *conn)
    .await?;
    let pos_index: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master \
         WHERE type='index' AND name='idx_positions_status'",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok((
        dep_column == 1,
        pos_column == 1,
        dep_index == 1,
        pos_index == 1,
    ))
}

fn classify(
    stored: Option<&[u8]>,
    schema_complete: bool,
    embedded_checksum: &str,
) -> Legacy001Status {
    let Some(stored) = stored else {
        return Legacy001Status::MissingVersion1;
    };
    let stored_hex = hex(stored);
    if known_current_checksums()
        .iter()
        .any(|candidate| candidate == &stored_hex)
    {
        return if schema_complete {
            Legacy001Status::Current
        } else {
            Legacy001Status::SchemaInconsistent
        };
    }
    if known_legacy_checksums()
        .iter()
        .any(|candidate| candidate == &stored_hex)
    {
        return if schema_complete {
            Legacy001Status::SchemaAlreadyCompatible
        } else {
            Legacy001Status::SemanticDivergenceEligible
        };
    }
    let _ = embedded_checksum;
    Legacy001Status::UnknownChecksum
}

async fn diagnose_conn(conn: &mut SqliteConnection) -> Result<Legacy001Diagnostic> {
    let journal_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if journal_exists == 0 {
        return Ok(Legacy001Diagnostic {
            status: Legacy001Status::MissingJournal,
            stored_checksum: None,
            embedded_checksum: hex(embedded_v1().checksum.as_ref()),
            departments_status_column: false,
            positions_status_column: false,
            departments_status_index: false,
            positions_status_index: false,
            integrity: String::new(),
            table_counts: BTreeMap::new(),
        });
    }

    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version=1 AND success=1")
            .fetch_optional(&mut *conn)
            .await?;
    let (dep_column, pos_column, dep_index, pos_index) = schema_state(&mut *conn).await?;
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut *conn)
        .await?;
    let counts = table_counts(&mut *conn).await?;
    let embedded_checksum = hex(embedded_v1().checksum.as_ref());
    let status = classify(
        stored.as_deref(),
        dep_column && pos_column && dep_index && pos_index,
        &embedded_checksum,
    );

    Ok(Legacy001Diagnostic {
        status,
        stored_checksum: stored.as_deref().map(hex),
        embedded_checksum,
        departments_status_column: dep_column,
        positions_status_column: pos_column,
        departments_status_index: dep_index,
        positions_status_index: pos_index,
        integrity,
        table_counts: counts,
    })
}

/// Diagnóstico somente leitura de um banco legado.
pub async fn diagnose(path: &Path) -> Result<Legacy001Diagnostic> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await?;
    let mut conn = pool.acquire().await?;
    diagnose_conn(&mut *conn).await
}

fn validate_options(options: &CompatibilityOptions<'_>) -> Result<()> {
    if options.operator.trim().is_empty() {
        return Err(TinaError::Config(
            "compatibilidade 001 exige identificador do operador".into(),
        ));
    }
    if options.reason.trim().is_empty() {
        return Err(TinaError::Config(
            "compatibilidade 001 exige motivo/ticket registrado".into(),
        ));
    }
    if options.confirmation != REQUIRED_CONFIRMATION {
        return Err(TinaError::Config(format!(
            "confirmação explícita ausente: informe exatamente '{REQUIRED_CONFIRMATION}'"
        )));
    }
    Ok(())
}

fn journal_text(journal: &[AppliedMigration]) -> String {
    journal
        .iter()
        .map(|(version, checksum, success)| format!("{version}:{}={success}", hex(checksum)))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Aplica a compatibilidade histórica de forma explícita e auditável.
///
/// Não há efeito quando o checksum já é o atual. Qualquer checksum fora da
/// allowlist é rejeitado antes da criação do backup e sem qualquer escrita.
pub async fn apply_compatibility(
    path: &Path,
    options: CompatibilityOptions<'_>,
) -> Result<CompatibilityReport> {
    apply_compatibility_hooked(path, options, CompatibilityHooks::new()).await
}

/// Variante instrumentada usada pelos testes de interrupção.
pub async fn apply_compatibility_hooked(
    path: &Path,
    options: CompatibilityOptions<'_>,
    hooks: CompatibilityHooks,
) -> Result<CompatibilityReport> {
    validate_options(&options)?;

    let diagnostic = diagnose(path).await?;
    if diagnostic.status == Legacy001Status::Current {
        return Err(TinaError::MigrationChecksumConflict(
            "checksum 001 já corresponde ao SQL atual; nada a compatibilizar".into(),
        ));
    }
    if !diagnostic.status.is_eligible() {
        return Err(TinaError::MigrationChecksumConflict(format!(
            "checksum 001 não está na allowlist de compatibilidade ({:?}); \
             nenhuma alteração foi feita",
            diagnostic.status
        )));
    }
    if diagnostic.integrity != "ok" {
        return Err(TinaError::Other(format!(
            "PRAGMA integrity_check falhou antes da compatibilidade: {}",
            diagnostic.integrity
        )));
    }

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(false)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_secs(5))
                .foreign_keys(true),
        )
        .await?;
    let mut conn = pool.acquire().await?;

    let locked_diagnostic = diagnose_conn(&mut *conn).await?;
    if locked_diagnostic.status != diagnostic.status {
        return Err(TinaError::MigrationChecksumConflict(format!(
            "classificação mudou antes da compatibilidade ({:?} -> {:?}); \
             nenhuma alteração foi feita",
            diagnostic.status, locked_diagnostic.status
        )));
    }

    let data_version_before = data_version(&mut *conn).await?;
    let counts_before = table_counts(&mut *conn).await?;
    let journal_before = journal_fingerprint(&mut *conn).await?;
    let old_checksum = diagnostic
        .stored_checksum
        .clone()
        .ok_or_else(|| TinaError::MigrationChecksumConflict("checksum 001 ausente".into()))?;
    let new_checksum = diagnostic.embedded_checksum.clone();

    let backup_path =
        create_verified_backup_named(&mut *conn, path, "migration-001-compat").await?;
    hooks.fire(CompatibilityStage::AfterBackup)?;

    sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;

    let outcome: Result<(bool, i64)> = async {
        let data_version_locked = data_version(&mut *conn).await?;
        if data_version_locked != data_version_before {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "banco alterado por outro processo durante a compatibilidade \
                 (data_version {} -> {}); backup em {}",
                data_version_before,
                data_version_locked,
                backup_path.display()
            )));
        }
        let journal_locked = journal_fingerprint(&mut *conn).await?;
        if journal_locked != journal_before {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "journal alterado durante a compatibilidade; backup em {}",
                backup_path.display()
            )));
        }
        let counts_locked = table_counts(&mut *conn).await?;
        if counts_locked != counts_before {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "contadores alterados durante a compatibilidade; backup em {}",
                backup_path.display()
            )));
        }
        let diagnostic_locked = diagnose_conn(&mut *conn).await?;
        if diagnostic_locked.status != diagnostic.status {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "classificação mudou durante a compatibilidade ({:?} -> {:?}); backup em {}",
                diagnostic.status,
                diagnostic_locked.status,
                backup_path.display()
            )));
        }

        sqlx::raw_sql(COMPAT_AUDIT_DDL).execute(&mut *conn).await?;

        let mut applied = Vec::new();
        if !diagnostic_locked.departments_status_column {
            sqlx::query(compatibility_ddl()[0])
                .execute(&mut *conn)
                .await?;
            applied.push("departments.status");
        }
        if !diagnostic_locked.departments_status_index {
            sqlx::query(compatibility_ddl()[1])
                .execute(&mut *conn)
                .await?;
            applied.push("idx_departments_status");
        }
        if !diagnostic_locked.positions_status_column {
            sqlx::query(compatibility_ddl()[2])
                .execute(&mut *conn)
                .await?;
            applied.push("positions.status");
        }
        if !diagnostic_locked.positions_status_index {
            sqlx::query(compatibility_ddl()[3])
                .execute(&mut *conn)
                .await?;
            applied.push("idx_positions_status");
        }

        let (dep_column, pos_column, dep_index, pos_index) = schema_state(&mut *conn).await?;
        if !(dep_column && pos_column && dep_index && pos_index) {
            return Err(TinaError::Other(
                "DDL de compatibilidade não produziu o schema esperado".into(),
            ));
        }

        let schema_before = format!(
            "departments.status={}, positions.status={}, idx_departments_status={}, idx_positions_status={}",
            diagnostic_locked.departments_status_column,
            diagnostic_locked.positions_status_column,
            diagnostic_locked.departments_status_index,
            diagnostic_locked.positions_status_index
        );
        let applied_ddl = if applied.is_empty() {
            "none (schema already compatible)".to_string()
        } else {
            applied.join(", ")
        };
        let db_integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&mut *conn)
            .await?;

        let result = sqlx::query(
            "INSERT INTO tina_legacy_001_compatibility_audit \
             (kind, old_checksum, new_checksum, compatibility_sql_id, applied_ddl, \
              backup_path, backup_integrity, db_integrity_before, table_counts_before, \
              journal_before, schema_before, operator, reason, confirmation) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind("semantic_001_compatibility")
        .bind(&old_checksum)
        .bind(&new_checksum)
        .bind(COMPATIBILITY_SQL_ID)
        .bind(&applied_ddl)
        .bind(backup_path.to_string_lossy().to_string())
        .bind("ok")
        .bind(db_integrity)
        .bind(format!("{counts_before:?}"))
        .bind(journal_text(&journal_before))
        .bind(schema_before)
        .bind(options.operator)
        .bind(options.reason)
        .bind(options.confirmation)
        .execute(&mut *conn)
        .await?;
        let attestation_id = result.last_insert_rowid();

        let updated = sqlx::query(
            "UPDATE _sqlx_migrations SET checksum=? WHERE version=1 AND success=1",
        )
        .bind(embedded_v1().checksum.as_ref())
        .execute(&mut *conn)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(TinaError::MigrationChecksumConflict(format!(
                "não foi possível normalizar o checksum 001 ({} linhas afetadas); backup em {}",
                updated.rows_affected(),
                backup_path.display()
            )));
        }

        hooks.fire(CompatibilityStage::BeforeCommit)?;
        Ok((!applied.is_empty(), attestation_id))
    }
    .await;

    match outcome {
        Ok((applied_ddl, attestation_id)) => {
            sqlx::query("COMMIT").execute(&mut *conn).await?;
            hooks.fire(CompatibilityStage::AfterCommit)?;
            let final_diagnostic = diagnose_conn(&mut *conn).await?;
            if final_diagnostic.status != Legacy001Status::Current {
                return Err(TinaError::MigrationChecksumConflict(format!(
                    "validação pós-compatibilidade falhou ({:?}); backup em {}",
                    final_diagnostic.status,
                    backup_path.display()
                )));
            }
            let attestations: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM tina_legacy_001_compatibility_audit")
                    .fetch_one(&mut *conn)
                    .await?;
            if attestations != 1 {
                return Err(TinaError::Other(format!(
                    "auditoria de compatibilidade incompleta ({attestations} linhas); backup em {}",
                    backup_path.display()
                )));
            }
            Ok(CompatibilityReport {
                diagnostic: final_diagnostic,
                applied_ddl,
                backup_path,
                attestation_id,
            })
        }
        Err(err) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_tem_os_checksums_publicados_conhecidos() {
        let legacy = known_legacy_checksums();
        assert!(legacy.iter().any(|c| c == EXPECTED_LEGACY_SHA384_LF));
        assert!(legacy.iter().any(|c| c == EXPECTED_LEGACY_SHA384_CRLF));
        assert_ne!(legacy[0], legacy[1]);
        assert!(!known_current_checksums().iter().any(|c| legacy.contains(c)));
    }

    #[test]
    fn ddl_de_compatibilidade_e_fixo_e_contem_quatro_operacoes() {
        let ddl = compatibility_ddl();
        assert_eq!(ddl.len(), 4);
        assert!(ddl[0].contains("ALTER TABLE departments ADD COLUMN status"));
        assert!(ddl[1].contains("idx_departments_status"));
        assert!(ddl[2].contains("ALTER TABLE positions ADD COLUMN status"));
        assert!(ddl[3].contains("idx_positions_status"));
    }
}
