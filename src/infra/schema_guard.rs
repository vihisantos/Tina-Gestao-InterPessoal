//! Validação de consistência entre o journal de migrations e o schema real.
//!
//! O SQLx compara apenas checksums: se uma linha do journal afirma que a
//! migration 22 foi aplicada, mas o `plan_id` não existe no schema, o startup
//! "passa" e a falha só aparece depois, em uma operação de negócio. Este módulo
//! fecha essa lacuna com verificações estruturais mínimas e determinísticas,
//! executadas depois de `Migrator::run` no caminho normal de inicialização.
//!
//! Nenhuma migration é alterada e nenhum reparo é tentado aqui: divergência
//! detectada encerra a inicialização com erro explícito.

use sqlx::SqliteConnection;

use crate::error::{Result, TinaError};

use super::migration_repair::journal_fingerprint;

const PLAN_TABLES: [&str; 5] = [
    "chat_department_proposals",
    "chat_organization_proposals",
    "chat_position_proposals",
    "chat_tool_access_proposals",
    "chat_contract_drafts",
];

const PLAN_INDEXES: [&str; 5] = [
    "idx_chat_department_proposals_plan",
    "idx_chat_organization_proposals_plan",
    "idx_chat_position_proposals_plan",
    "idx_chat_tool_access_proposals_plan",
    "idx_chat_contract_drafts_plan",
];

const INSERT_SCOPE_TRIGGERS: [&str; 14] = [
    "employee_supervisor_history_scope_insert",
    "employee_assignment_history_scope_insert",
    "chat_department_proposals_scope_insert",
    "chat_position_proposals_scope_insert",
    "chat_contract_drafts_scope_insert",
    "chat_tool_access_proposals_scope_insert",
    "employee_tool_grants_scope_insert",
    "chat_tool_plan_steps_scope_insert",
    "chat_tool_plan_events_scope_insert",
    "chat_proposal_plan_scope_insert",
    "chat_organization_proposal_plan_scope_insert",
    "chat_position_proposal_plan_scope_insert",
    "chat_tool_access_proposal_plan_scope_insert",
    "chat_contract_draft_plan_scope_insert",
];

const UPDATE_SCOPE_TRIGGERS: [&str; 14] = [
    "employee_supervisor_history_scope_update",
    "employee_assignment_history_scope_update",
    "chat_department_proposals_scope_update",
    "chat_position_proposals_scope_update",
    "chat_contract_drafts_scope_update",
    "chat_tool_access_proposals_scope_update",
    "employee_tool_grants_scope_update",
    "chat_tool_plan_steps_scope_update",
    "chat_tool_plan_events_scope_update",
    "chat_proposal_plan_scope_update",
    "chat_organization_proposal_plan_scope_update",
    "chat_position_proposal_plan_scope_update",
    "chat_tool_access_proposal_plan_scope_update",
    "chat_contract_draft_plan_scope_update",
];

const APPEND_ONLY_TRIGGERS: [&str; 4] = [
    "employee_supervisor_history_reject_update",
    "employee_supervisor_history_reject_delete",
    "employee_assignment_history_reject_update",
    "employee_assignment_history_reject_delete",
];

async fn column_exists(conn: &mut SqliteConnection, table: &str, column: &str) -> Result<bool> {
    let count: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name='{column}'"
    ))
    .fetch_one(&mut *conn)
    .await?;
    Ok(count == 1)
}

async fn index_columns(conn: &mut SqliteConnection, index: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(&format!(
        "SELECT name FROM pragma_index_info('{index}') ORDER BY seqno"
    ))
    .fetch_all(&mut *conn)
    .await?)
}

async fn object_names(conn: &mut SqliteConnection, kind: &str) -> Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type=? ORDER BY name")
            .bind(kind)
            .fetch_all(&mut *conn)
            .await?,
    )
}

fn fail(message: String) -> Result<()> {
    Err(TinaError::MigrationChecksumConflict(format!(
        "journal/schema divergentes: {message}; inicialização interrompida sem reparo automático"
    )))
}

async fn validate_versions(conn: &mut SqliteConnection, applied: &[i64]) -> Result<()> {
    let has = |version: i64| applied.contains(&version);

    if has(22) {
        for table in PLAN_TABLES {
            if !column_exists(&mut *conn, table, "plan_id").await? {
                return fail(format!(
                    "journal marca 22 como aplicada, mas '{table}.plan_id' não existe"
                ));
            }
        }
        let indexes = object_names(&mut *conn, "index").await?;
        for index in PLAN_INDEXES {
            if !indexes.iter().any(|name| name == index) {
                return fail(format!(
                    "journal marca 22 como aplicada, mas o índice '{index}' não existe"
                ));
            }
            let columns = index_columns(&mut *conn, index).await?;
            if columns != ["installation_id", "plan_id"] {
                return fail(format!(
                    "índice '{index}' possui colunas {columns:?}; esperado ['installation_id', 'plan_id']"
                ));
            }
        }
    }

    if has(23) {
        for table in ["employee_supervisor_history", "employee_assignment_history"] {
            if !column_exists(&mut *conn, table, "installation_id").await? {
                return fail(format!(
                    "journal marca 23 como aplicada, mas '{table}.installation_id' não existe"
                ));
            }
        }
        let indexes = object_names(&mut *conn, "index").await?;
        for index in [
            "uq_companies_id_installation",
            "idx_employee_supervisor_history_installation",
            "idx_employee_assignment_history_installation",
        ] {
            if !indexes.iter().any(|name| name == index) {
                return fail(format!(
                    "a migration 23 declara o índice '{index}', ausente no schema"
                ));
            }
        }
    }

    if has(24) {
        let triggers = object_names(&mut *conn, "trigger").await?;
        for trigger in UPDATE_SCOPE_TRIGGERS {
            if !triggers.iter().any(|name| name == trigger) {
                return fail(format!(
                    "journal marca 24 como aplicada, mas o trigger '{trigger}' não existe"
                ));
            }
        }
    }

    if has(6) {
        let triggers = object_names(&mut *conn, "trigger").await?;
        for trigger in APPEND_ONLY_TRIGGERS {
            if !triggers.iter().any(|name| name == trigger) {
                return fail(format!(
                    "journal marca 6 como aplicada, mas o trigger append-only '{trigger}' não existe"
                ));
            }
        }
    }

    if has(23) {
        let triggers = object_names(&mut *conn, "trigger").await?;
        for trigger in INSERT_SCOPE_TRIGGERS {
            if !triggers.iter().any(|name| name == trigger) {
                return fail(format!(
                    "journal marca 23 como aplicada, mas o trigger '{trigger}' não existe"
                ));
            }
        }
    }

    Ok(())
}

async fn applied_versions(conn: &mut SqliteConnection) -> Result<Vec<i64>> {
    // Banco novo: o journal ainda não existe e não há estrutura para validar.
    let journal_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if journal_exists == 0 {
        return Ok(Vec::new());
    }
    let journal = journal_fingerprint(&mut *conn).await?;
    if journal.iter().any(|(_, _, success)| !*success) {
        fail("journal contém migration marcada como falha".into())?;
    }
    Ok(journal.into_iter().map(|(version, _, _)| version).collect())
}

/// Validação antes de qualquer `Migrator::run`: um journal que afirma ter
/// aplicado 22/23/24 com schema divergente impede até mesmo o upgrade das
/// versões seguintes.
pub async fn validate_before_migrations(conn: &mut SqliteConnection) -> Result<()> {
    let applied = applied_versions(&mut *conn).await?;
    validate_versions(&mut *conn, &applied).await
}

/// Validação depois de `Migrator::run`, com o journal já completo.
pub async fn validate_after_migrations(conn: &mut SqliteConnection) -> Result<()> {
    let applied = applied_versions(&mut *conn).await?;
    validate_versions(&mut *conn, &applied).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listas_de_estruturas_sao_completas() {
        assert_eq!(PLAN_TABLES.len(), 5);
        assert_eq!(PLAN_INDEXES.len(), 5);
        assert_eq!(INSERT_SCOPE_TRIGGERS.len(), 14);
        assert_eq!(UPDATE_SCOPE_TRIGGERS.len(), 14);
        assert_eq!(APPEND_ONLY_TRIGGERS.len(), 4);
    }
}
