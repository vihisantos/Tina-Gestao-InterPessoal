//! Permissões individuais de agentes: concessões explícitas por ferramenta
//! e escopo de recurso (#58, migration 027).
//!
//! Regras de segurança:
//! - A identidade (instalação e funcionário) deve vir de contexto confiável
//!   do backend, nunca de argumentos do modelo ou de IPC.
//! - A correspondência é exata: ferramenta e escopo precisam coincidir
//!   integralmente com uma concessão ativa. Sem concessão, nega (fail-closed).
//! - Habilidades, cargo e modelo não concedem acesso; apenas concessões
//!   registradas e aprovadas administrativamente.
//! - Revogação e desligamento bloqueiam de imediato: a consulta lê a visão
//!   `active_agent_permissions`, que só expõe concessões ativas de cadeias
//!   organizacionais ativas, isoladas por instalação.
//! - Negações são registradas na trilha organizacional como eventos
//!   `denied`, sem transformar falha de auditoria em permissão.

use sqlx::SqlitePool;

use crate::error::{Result, TinaError};

/// Concessão individual de permissão de ferramenta.
///
/// Os campos fazem parte do contrato de revisão administrativa; nem todos
/// são lidos pelo código atual.
#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AgentPermissionGrant {
    /// Identificador imutável da concessão.
    pub id: String,
    /// Funcionário beneficiário.
    pub employee_id: String,
    /// Ferramenta exata autorizada.
    pub tool: String,
    /// Escopo exato de recurso autorizado.
    pub resource_scope: String,
    /// Responsável administrativo pela aprovação.
    pub approved_by: String,
    /// Data da concessão.
    pub granted_at: String,
    /// Data da revogação, se houver.
    pub revoked_at: Option<String>,
}

/// Valida um identificador exato de concessão: sem espaços nas bordas,
/// sem vazio e sem curinga.
fn validate_exact(value: &str, field: &str) -> Result<()> {
    if value.trim().is_empty() || value != value.trim() || value == "*" {
        return Err(TinaError::Validation(format!(
            "{field} deve ser um valor exato, sem espaços ou curinga"
        )));
    }
    Ok(())
}

/// Concede uma permissão exata a um funcionário com cadeia ativa.
///
/// A migration 027 rejeita concessões para cadeias inativas e duplicidades
/// ativas; a concessão e seu evento de auditoria são atômicos.
pub(crate) async fn grant_tool_permission(
    pool: &SqlitePool,
    employee_id: &str,
    tool: &str,
    resource_scope: &str,
    approved_by: &str,
) -> Result<AgentPermissionGrant> {
    validate_exact(employee_id, "employee_id")?;
    validate_exact(tool, "tool")?;
    validate_exact(resource_scope, "resource_scope")?;
    validate_exact(approved_by, "approved_by")?;

    let id = uuid::Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO agent_permission_grants
            (id, employee_id, tool, resource_scope, approved_by)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(employee_id)
    .bind(tool)
    .bind(resource_scope)
    .bind(approved_by)
    .execute(pool)
    .await;

    match inserted {
        Ok(_) => {}
        Err(sqlx::Error::Database(db)) if db.is_unique_violation() => {
            return Err(TinaError::Validation(
                "já existe concessão ativa para este funcionário, ferramenta e escopo".into(),
            ));
        }
        Err(sqlx::Error::Database(db))
            if db.message().contains("inactive organizational chain") =>
        {
            return Err(TinaError::Validation(
                "cadeia organizacional inativa: concessão recusada".into(),
            ));
        }
        Err(error) => return Err(error.into()),
    }

    let grant = sqlx::query_as::<_, AgentPermissionGrant>(
        "SELECT id, employee_id, tool, resource_scope, approved_by, granted_at, revoked_at
         FROM agent_permission_grants WHERE id = ?",
    )
    .bind(&id)
    .fetch_one(pool)
    .await?;
    Ok(grant)
}

/// Revoga uma concessão ativa. A revogação é permanente e imediata:
/// consultas seguintes deixam de enxergar a concessão.
pub(crate) async fn revoke_tool_permission(pool: &SqlitePool, grant_id: &str) -> Result<()> {
    validate_exact(grant_id, "grant_id")?;

    let updated = sqlx::query(
        "UPDATE agent_permission_grants
         SET revoked_at = datetime('now')
         WHERE id = ? AND revoked_at IS NULL",
    )
    .bind(grant_id)
    .execute(pool)
    .await?;

    if updated.rows_affected() == 1 {
        return Ok(());
    }

    let existing: Option<Option<String>> =
        sqlx::query_scalar("SELECT revoked_at FROM agent_permission_grants WHERE id = ?")
            .bind(grant_id)
            .fetch_optional(pool)
            .await?;
    match existing {
        Some(Some(_)) => Err(TinaError::Validation("concessão já revogada".into())),
        _ => Err(TinaError::Validation("concessão não encontrada".into())),
    }
}

/// Lista as concessões ativas de um funcionário para revisão administrativa,
/// isoladas pela instalação.
pub(crate) async fn list_active_grants(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
) -> Result<Vec<AgentPermissionGrant>> {
    validate_exact(installation_id, "installation_id")?;
    validate_exact(employee_id, "employee_id")?;

    let grants = sqlx::query_as::<_, AgentPermissionGrant>(
        "SELECT id, employee_id, tool, resource_scope, approved_by, granted_at, revoked_at
         FROM active_agent_permissions
         WHERE installation_id = ? AND employee_id = ?
         ORDER BY granted_at, id",
    )
    .bind(installation_id)
    .bind(employee_id)
    .fetch_all(pool)
    .await?;
    Ok(grants)
}

/// Registra uma negação na trilha organizacional, no padrão de
/// `record_denied_owner_audit_write`. A auditoria é complementar: sua
/// falha nunca converte a negação em permissão.
async fn record_denied_tool_authorization(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    tool: &str,
    resource_scope: &str,
) {
    // A empresa é derivada somente quando pertence à instalação do
    // contexto: com instalação inconsistente, nenhum evento é gravado,
    // para a trilha nunca registrar escopo trocado (empresa de outra
    // instalação). A negação em si já foi decidida e não depende disto.
    let _ = sqlx::query(
        "INSERT INTO organizational_audit_events
            (id, installation_id, company_id, entity_type, entity_id, action, outcome, metadata_json)
         SELECT ?, ?, c.id, 'agent_permission', ?, 'tool_authorization', 'denied',
                json_object('tool', ?, 'resource_scope', ?)
         FROM employees e
         JOIN positions p ON p.id = e.position_id
         JOIN departments d ON d.id = p.department_id
         JOIN companies c ON c.id = d.company_id AND c.installation_id = ?
         WHERE e.id = ?",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(installation_id)
    .bind(employee_id)
    .bind(tool)
    .bind(resource_scope)
    .bind(installation_id)
    .bind(employee_id)
    .execute(pool)
    .await;
}

/// Exige uma concessão ativa exata para (instalação, funcionário,
/// ferramenta, escopo). Qualquer ausência ou divergência nega o acesso.
pub(crate) async fn require_tool_permission(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    tool: &str,
    resource_scope: &str,
) -> Result<()> {
    if [installation_id, employee_id, tool, resource_scope]
        .iter()
        .any(|value| value.trim().is_empty())
    {
        return Err(TinaError::PermissionDenied(
            "contexto de permissão inválido".into(),
        ));
    }

    let allowed: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM active_agent_permissions
         WHERE installation_id = ? AND employee_id = ? AND tool = ? AND resource_scope = ?)",
    )
    .bind(installation_id)
    .bind(employee_id)
    .bind(tool)
    .bind(resource_scope)
    .fetch_one(pool)
    .await?;

    if allowed != 1 {
        record_denied_tool_authorization(pool, installation_id, employee_id, tool, resource_scope)
            .await;
        return Err(TinaError::PermissionDenied(
            "permissão de ferramenta negada".into(),
        ));
    }
    Ok(())
}

/// Ponto de entrada interno para adaptadores de ferramentas.
/// O contexto deve ser obtido pelo backend, nunca dos argumentos do modelo.
/// A operação só é construída após autorização bem-sucedida.
pub(crate) async fn execute_authorized<T, F, Fut>(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    tool: &str,
    resource_scope: &str,
    operation: F,
) -> Result<T>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    require_tool_permission(pool, installation_id, employee_id, tool, resource_scope).await?;
    operation().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use std::str::FromStr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Banco descartável em arquivo temporário único, com o migrator real
    /// (001–012 + 027) aplicado.
    async fn migrated_pool(test_name: &str) -> (SqlitePool, String) {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("tina-agent-permissions-{test_name}-{timestamp}.db"));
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

    fn cleanup(path: &str) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(format!("{path}-wal"));
        let _ = std::fs::remove_file(format!("{path}-shm"));
    }

    /// Cria instalação, empresa, departamento, cargo e funcionário ativos
    /// com IDs derivados de `prefix`.
    async fn seed_chain(pool: &SqlitePool, prefix: &str) -> (String, String, String) {
        let installation_id = format!("{prefix}-installation");
        let company_id = format!("{prefix}-company");
        let department_id = format!("{prefix}-department");
        let position_id = format!("{prefix}-position");
        let employee_id = format!("{prefix}-employee");

        sqlx::query(
            "INSERT INTO installations (id, name, root_path, version, owner_uuid)
             VALUES (?, ?, ?, 'test', ?)",
        )
        .bind(&installation_id)
        .bind(format!("Instalação {prefix}"))
        .bind(format!("/tmp/{prefix}"))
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

        (installation_id, company_id, employee_id)
    }

    #[tokio::test]
    async fn exact_scope_and_installation_required() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query("CREATE TABLE active_agent_permissions (installation_id TEXT, employee_id TEXT, tool TEXT, resource_scope TEXT)")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO active_agent_permissions VALUES ('i1','e1','read','r1')")
            .execute(&pool)
            .await
            .unwrap();
        assert!(require_tool_permission(&pool, "i1", "e1", "read", "r1")
            .await
            .is_ok());
        for (i, e, t, r) in [
            ("i2", "e1", "read", "r1"),
            ("i1", "e2", "read", "r1"),
            ("i1", "e1", "write", "r1"),
            ("i1", "e1", "read", "r2"),
            ("i1", "e1", "read", "*"),
        ] {
            assert!(require_tool_permission(&pool, i, e, t, r).await.is_err());
        }
        let value = execute_authorized(&pool, "i1", "e1", "read", "r1", || async { Ok(42) })
            .await
            .unwrap();
        assert_eq!(value, 42);
        sqlx::query("DELETE FROM active_agent_permissions")
            .execute(&pool)
            .await
            .unwrap();
        let executed = AtomicBool::new(false);
        assert!(
            execute_authorized(&pool, "i1", "e1", "read", "r1", || async {
                executed.store(true, Ordering::SeqCst);
                Ok(())
            })
            .await
            .is_err()
        );
        assert!(!executed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn database_failure_never_executes_tool() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let executed = AtomicBool::new(false);
        let result = execute_authorized(
            &pool,
            "installation",
            "employee",
            "tool",
            "resource",
            || async {
                executed.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
        assert!(result.is_err());
        assert!(!executed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn concessao_exata_permite_e_ausencia_nega() {
        let (pool, path) = migrated_pool("concessao_exata").await;
        let (installation_id, _company_id, employee_id) = seed_chain(&pool, "a").await;

        // Fail-closed: sem concessão, nada executa.
        let executed = AtomicBool::new(false);
        let denied = execute_authorized(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:relatorios",
            || async {
                executed.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
        assert!(matches!(denied, Err(TinaError::PermissionDenied(_))));
        assert!(!executed.load(Ordering::SeqCst));

        // Concessão exata permite e executa.
        let grant = grant_tool_permission(
            &pool,
            &employee_id,
            "read_file",
            "docs:relatorios",
            "owner-a",
        )
        .await
        .unwrap();
        assert!(grant.revoked_at.is_none());
        let value = execute_authorized(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:relatorios",
            || async { Ok(7) },
        )
        .await
        .unwrap();
        assert_eq!(value, 7);

        // Revisão administrativa lista somente a concessão ativa.
        let active = list_active_grants(&pool, &installation_id, &employee_id)
            .await
            .unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, grant.id);

        cleanup(&path);
    }

    #[tokio::test]
    async fn escopo_exato_nao_autoriza_outra_ferramenta_ou_escopo() {
        let (pool, path) = migrated_pool("escopo_exato").await;
        let (installation_id, _company_id, employee_id) = seed_chain(&pool, "b").await;
        grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-b")
            .await
            .unwrap();

        for (tool, scope) in [
            ("write_file", "docs:a"),
            ("read_file", "docs:b"),
            ("read_file", "*"),
            ("*", "docs:a"),
            ("Read_file", "docs:a"),
            ("read_file", "docs:a "),
            ("read", "docs:a"),
        ] {
            assert!(
                require_tool_permission(&pool, &installation_id, &employee_id, tool, scope)
                    .await
                    .is_err(),
                "tool={tool} scope={scope} deveria ser negado"
            );
        }
        assert!(require_tool_permission(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:a"
        )
        .await
        .is_ok());

        cleanup(&path);
    }

    #[tokio::test]
    async fn isolamento_entre_instalacoes() {
        let (pool, path) = migrated_pool("isolamento").await;
        let (installation_a, _company_a, employee_a) = seed_chain(&pool, "ia").await;
        let (installation_b, _company_b, employee_b) = seed_chain(&pool, "ib").await;
        grant_tool_permission(&pool, &employee_a, "read_file", "docs:a", "owner-ia")
            .await
            .unwrap();

        assert!(require_tool_permission(
            &pool,
            &installation_a,
            &employee_a,
            "read_file",
            "docs:a"
        )
        .await
        .is_ok());
        // A concessão da instalação A não vale na instalação B...
        assert!(require_tool_permission(
            &pool,
            &installation_b,
            &employee_a,
            "read_file",
            "docs:a"
        )
        .await
        .is_err());
        // ...nem para o funcionário da instalação B.
        assert!(require_tool_permission(
            &pool,
            &installation_b,
            &employee_b,
            "read_file",
            "docs:a"
        )
        .await
        .is_err());
        assert!(list_active_grants(&pool, &installation_b, &employee_a)
            .await
            .unwrap()
            .is_empty());

        cleanup(&path);
    }

    #[tokio::test]
    async fn revogacao_bloqueia_de_imediato_e_preserva_historico() {
        let (pool, path) = migrated_pool("revogacao").await;
        let (installation_id, _company_id, employee_id) = seed_chain(&pool, "c").await;
        let grant = grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-c")
            .await
            .unwrap();
        assert!(require_tool_permission(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:a"
        )
        .await
        .is_ok());

        revoke_tool_permission(&pool, &grant.id).await.unwrap();

        let executed = AtomicBool::new(false);
        assert!(execute_authorized(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:a",
            || async {
                executed.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .is_err());
        assert!(!executed.load(Ordering::SeqCst));

        // Revogar de novo é recusado; o histórico permanece.
        assert!(revoke_tool_permission(&pool, &grant.id).await.is_err());
        let total: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_permission_grants WHERE id = ?")
                .bind(&grant.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(total, 1);

        // Nova concessão após revogação é permitida e distinta.
        let new_grant =
            grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-c")
                .await
                .unwrap();
        assert_ne!(new_grant.id, grant.id);
        assert!(require_tool_permission(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:a"
        )
        .await
        .is_ok());

        cleanup(&path);
    }

    #[tokio::test]
    async fn desligamento_revoga_todas_as_concessoes() {
        let (pool, path) = migrated_pool("desligamento").await;
        let (installation_id, _company_id, employee_id) = seed_chain(&pool, "d").await;
        grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-d")
            .await
            .unwrap();
        grant_tool_permission(&pool, &employee_id, "send_message", "chat:geral", "owner-d")
            .await
            .unwrap();

        sqlx::query("UPDATE employees SET status = 'inactive', is_active = 0 WHERE id = ?")
            .bind(&employee_id)
            .execute(&pool)
            .await
            .unwrap();

        let active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_permission_grants
             WHERE employee_id = ? AND revoked_at IS NULL",
        )
        .bind(&employee_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active, 0);
        for (tool, scope) in [("read_file", "docs:a"), ("send_message", "chat:geral")] {
            assert!(
                require_tool_permission(&pool, &installation_id, &employee_id, tool, scope)
                    .await
                    .is_err()
            );
        }

        // Reativar o funcionário não ressuscita concessões revogadas.
        sqlx::query("UPDATE employees SET status = 'active', is_active = 1 WHERE id = ?")
            .bind(&employee_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(require_tool_permission(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:a"
        )
        .await
        .is_err());

        cleanup(&path);
    }

    #[tokio::test]
    async fn suspensao_da_cadeia_bloqueia_sem_revogar() {
        let (pool, path) = migrated_pool("suspensao").await;
        let (installation_id, company_id, employee_id) = seed_chain(&pool, "e").await;
        grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-e")
            .await
            .unwrap();

        sqlx::query("UPDATE companies SET status = 'suspended' WHERE id = ?")
            .bind(&company_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(require_tool_permission(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:a"
        )
        .await
        .is_err());

        // A concessão continua ativa no histórico; só o uso está bloqueado.
        let revoked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_permission_grants
             WHERE employee_id = ? AND revoked_at IS NOT NULL",
        )
        .bind(&employee_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(revoked, 0);

        sqlx::query("UPDATE companies SET status = 'active' WHERE id = ?")
            .bind(&company_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(require_tool_permission(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:a"
        )
        .await
        .is_ok());

        cleanup(&path);
    }

    #[tokio::test]
    async fn concessao_exige_cadeia_ativa_e_sem_duplicidade() {
        let (pool, path) = migrated_pool("cadeia_ativa").await;
        let (_installation_id, company_id, employee_id) = seed_chain(&pool, "f").await;

        sqlx::query("UPDATE companies SET status = 'suspended' WHERE id = ?")
            .bind(&company_id)
            .execute(&pool)
            .await
            .unwrap();
        let refused =
            grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-f").await;
        assert!(matches!(refused, Err(TinaError::Validation(_))));

        sqlx::query("UPDATE companies SET status = 'active' WHERE id = ?")
            .bind(&company_id)
            .execute(&pool)
            .await
            .unwrap();
        grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-f")
            .await
            .unwrap();
        let duplicated =
            grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-f").await;
        assert!(matches!(duplicated, Err(TinaError::Validation(_))));

        // Curinga nunca é uma concessão válida.
        let wildcard = grant_tool_permission(&pool, &employee_id, "*", "docs:a", "owner-f").await;
        assert!(matches!(wildcard, Err(TinaError::Validation(_))));

        cleanup(&path);
    }

    #[tokio::test]
    async fn historico_e_imutavel_e_auditado() {
        let (pool, path) = migrated_pool("auditoria").await;
        let (installation_id, _company_id, employee_id) = seed_chain(&pool, "g").await;
        let grant = grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-g")
            .await
            .unwrap();

        // Negação também entra na trilha.
        assert!(require_tool_permission(
            &pool,
            &installation_id,
            &employee_id,
            "write_file",
            "docs:a"
        )
        .await
        .is_err());

        revoke_tool_permission(&pool, &grant.id).await.unwrap();

        // Imutabilidade: alterar, reativar ou apagar é rejeitado pelo banco.
        assert!(
            sqlx::query("UPDATE agent_permission_grants SET tool = 'write_file' WHERE id = ?")
                .bind(&grant.id)
                .execute(&pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("UPDATE agent_permission_grants SET revoked_at = NULL WHERE id = ?")
                .bind(&grant.id)
                .execute(&pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("DELETE FROM agent_permission_grants WHERE id = ?")
                .bind(&grant.id)
                .execute(&pool)
                .await
                .is_err()
        );

        let actions: Vec<(String, String)> = sqlx::query_as(
            "SELECT action, outcome FROM organizational_audit_events
             WHERE installation_id = ? AND entity_type IN ('agent_permission_grant', 'agent_permission')
             ORDER BY rowid",
        )
        .bind(&installation_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            actions,
            vec![
                ("granted".to_string(), "success".to_string()),
                ("tool_authorization".to_string(), "denied".to_string()),
                ("revoked".to_string(), "success".to_string()),
            ]
        );

        cleanup(&path);
    }

    #[tokio::test]
    async fn migration_027_registrada_no_migrator() {
        let (pool, path) = migrated_pool("migrator").await;

        let version: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 27 AND success = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(version, 1);

        let objects: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE name IN ('agent_permission_grants', 'active_agent_permissions')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(objects, 2);

        cleanup(&path);
    }

    #[tokio::test]
    async fn upgrade_de_001_012_preserva_dados_e_habilita_permissoes() {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("tina-agent-permissions-upgrade-{timestamp}.db"));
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

        // Banco legado: somente 001–012, com dados organizacionais.
        for sql in [
            include_str!("../../migration/001_initial.sql"),
            include_str!("../../migration/002_employee_deactivated_at.sql"),
            include_str!("../../migration/003_employee_status_column.sql"),
            include_str!("../../migration/004_employee_status_sync.sql"),
            include_str!("../../migration/005_employee_supervisor_history.sql"),
            include_str!("../../migration/006_employee_assignment_history.sql"),
            include_str!("../../migration/007_owner_account.sql"),
            include_str!("../../migration/008_owner_key_recovery.sql"),
            include_str!("../../migration/009_organizational_audit_events.sql"),
            include_str!("../../migration/010_chat_sessions.sql"),
            include_str!("../../migration/011_audit_owner_context.sql"),
            include_str!("../../migration/012_audit_extended_owner_context.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let (installation_id, _company_id, employee_id) = seed_chain(&pool, "up").await;
        let events_before: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_events")
                .fetch_one(&pool)
                .await
                .unwrap();

        // Upgrade: aplica somente a 027 sobre o banco legado.
        sqlx::raw_sql(include_str!("../../migration/027_employee_permissoes.sql"))
            .execute(&pool)
            .await
            .unwrap();

        let employees: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM employees WHERE id = ?")
            .bind(&employee_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(employees, 1);
        let events_after: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM organizational_audit_events")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(events_after, events_before);

        // O fluxo de permissões funciona sobre os dados legados.
        grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "owner-up")
            .await
            .unwrap();
        assert!(require_tool_permission(
            &pool,
            &installation_id,
            &employee_id,
            "read_file",
            "docs:a"
        )
        .await
        .is_ok());

        cleanup(&path_str);
    }

    #[tokio::test]
    async fn banco_rejeita_curinga_e_espacos_via_sql_direto() {
        let (pool, path) = migrated_pool("checks_sql").await;
        let (_installation_id, _company_id, employee_id) = seed_chain(&pool, "chk").await;

        // Para `tool`, `resource_scope` e `approved_by`, a camada de banco
        // espelha `validate_exact` quanto a vazio, whitespace Unicode nas
        // bordas e curinga `'*'`; `employee_id`/`grant_id` seguem validados
        // só no Rust (FK/PK no banco). Curinga com espaços, espaços e demais
        // whitespace Unicode nas bordas e curinga puro são rejeitados mesmo
        // via SQL direto, sem passar pela API Rust.
        for (tool, resource_scope, approved_by) in [
            (" * ", "docs:a", "owner-chk"),
            ("read_file", " * ", "owner-chk"),
            (" read_file", "docs:a", "owner-chk"),
            ("read_file ", "docs:a", "owner-chk"),
            ("read_file", "docs:a ", "owner-chk"),
            ("*", "docs:a", "owner-chk"),
            ("read_file", "*", "owner-chk"),
            ("read_file", "docs:a", "*"),
            ("read_file", "docs:a", " * "),
            ("read_file", "docs:a", ""),
            ("read_file", "docs:a", " "),
            ("read_file", "docs:a", "\towner"),
            ("read_file", "docs:a", "owner\n"),
            ("read_file", "docs:a", "\u{00a0}owner"),
            ("read_file", "docs:a", "owner\u{3000}"),
            ("\tread_file", "docs:a", "owner-chk"),
            ("read_file\n", "docs:a", "owner-chk"),
            ("\u{00a0}read_file", "docs:a", "owner-chk"),
            ("read_file\u{2003}", "docs:a", "owner-chk"),
            ("read_file", "\tdocs:a", "owner-chk"),
            ("read_file", "docs:a\r", "owner-chk"),
            ("read_file", "\u{202f}docs:a", "owner-chk"),
        ] {
            let rejected = sqlx::query(
                "INSERT INTO agent_permission_grants
                    (id, employee_id, tool, resource_scope, approved_by)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&employee_id)
            .bind(tool)
            .bind(resource_scope)
            .bind(approved_by)
            .execute(&pool)
            .await;
            assert!(
                rejected.is_err(),
                "SQL direto deveria rejeitar tool={tool:?} escopo={resource_scope:?} approved_by={approved_by:?}"
            );
        }

        // Controles: valores exatos, espaço interno em `approved_by` e
        // escopo `docs:*` (o Rust só rejeita exatamente `'*'`) são aceitos.
        for (tool, resource_scope, approved_by) in [
            ("read_file", "docs:a", "owner-chk"),
            ("read_file", "docs:b", "Ana Maria"),
            ("send_message", "docs:*", "owner-chk"),
        ] {
            sqlx::query(
                "INSERT INTO agent_permission_grants
                    (id, employee_id, tool, resource_scope, approved_by)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&employee_id)
            .bind(tool)
            .bind(resource_scope)
            .bind(approved_by)
            .execute(&pool)
            .await
            .unwrap();
        }

        cleanup(&path);
    }

    #[tokio::test]
    async fn rust_rejeita_curinga_e_whitespace_unicode_nos_tres_campos() {
        let (pool, path) = migrated_pool("checks_rust").await;
        let (_installation_id, _company_id, employee_id) = seed_chain(&pool, "chkr").await;

        for (tool, resource_scope, approved_by) in [
            ("read_file", "docs:a", "*"),
            ("read_file", "docs:a", " * "),
            ("read_file", "docs:a", ""),
            ("read_file", "docs:a", " "),
            ("read_file", "docs:a", "\towner"),
            ("read_file", "docs:a", "owner\n"),
            ("read_file", "docs:a", "\u{00a0}owner"),
            ("read_file", "docs:a", "owner\u{3000}"),
            ("\tread_file", "docs:a", "owner-chkr"),
            ("read_file\n", "docs:a", "owner-chkr"),
            ("\u{00a0}read_file", "docs:a", "owner-chkr"),
            ("read_file\u{2003}", "docs:a", "owner-chkr"),
            ("read_file", "\tdocs:a", "owner-chkr"),
            ("read_file", "docs:a\r", "owner-chkr"),
            ("read_file", "\u{202f}docs:a", "owner-chkr"),
        ] {
            let rejected =
                grant_tool_permission(&pool, &employee_id, tool, resource_scope, approved_by).await;
            assert!(
                matches!(rejected, Err(TinaError::Validation(_))),
                "Rust deveria rejeitar tool={tool:?} escopo={resource_scope:?} approved_by={approved_by:?}, obteve {rejected:?}"
            );
        }

        // Controles: espaço interno em `approved_by` e escopo `docs:*`
        // continuam aceitos.
        grant_tool_permission(&pool, &employee_id, "read_file", "docs:a", "Ana Maria")
            .await
            .unwrap();
        grant_tool_permission(&pool, &employee_id, "send_message", "docs:*", "owner-chkr")
            .await
            .unwrap();

        cleanup(&path);
    }

    #[tokio::test]
    async fn negacao_cross_installation_nao_grava_evento_com_escopo_trocado() {
        let (pool, path) = migrated_pool("negacao_cross").await;
        let (installation_a, company_a, employee_a) = seed_chain(&pool, "xa").await;
        let (installation_b, _company_b, _employee_b) = seed_chain(&pool, "xb").await;

        // Negação com a instalação trocada: nega, mas não grava evento com
        // a empresa de outra instalação.
        assert!(require_tool_permission(
            &pool,
            &installation_b,
            &employee_a,
            "read_file",
            "docs:a"
        )
        .await
        .is_err());
        let crossed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM organizational_audit_events
             WHERE action = 'tool_authorization' AND outcome = 'denied'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(crossed, 0);

        // Controle: negação com contexto consistente grava o evento com o
        // par instalação/empresa correto.
        assert!(require_tool_permission(
            &pool,
            &installation_a,
            &employee_a,
            "read_file",
            "docs:a"
        )
        .await
        .is_err());
        let (event_installation, event_company): (String, String) = sqlx::query_as(
            "SELECT installation_id, company_id FROM organizational_audit_events
             WHERE action = 'tool_authorization' AND outcome = 'denied'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(event_installation, installation_a);
        assert_eq!(event_company, company_a);

        cleanup(&path);
    }
}
