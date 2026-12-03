//! Acesso fail-closed aos perfis de modelo NVIDIA aprovados.
//!
//! Este módulo é deliberadamente pequeno: a decisão de qual modelo pode ser
//! executado não é derivada do valor legado em `employees.model_config`, nem
//! de entradas recebidas pelo IPC. O chamador precisa fornecer o escopo de
//! instalação resolvido pelo backend; a consulta retorna somente um perfil
//! aprovado e ainda compatível com o contexto organizacional atual.

use sqlx::SqlitePool;

use crate::error::Result;

/// Perfil de modelo fixado para um funcionário.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, sqlx::FromRow)]
pub struct ApprovedAgentModelProfile {
    /// Funcionário ao qual o perfil pertence.
    pub employee_id: String,
    /// Identificador estável do modelo NVIDIA NIM aprovado.
    pub nvidia_model_id: String,
    /// Revisão monotônica do perfil.
    pub revision: i64,
    /// Instalação autenticada do proprietário.
    pub installation_id: String,
    /// Empresa capturada no momento da aprovação.
    pub company_id_at_approval: String,
    /// Departamento capturado no momento da aprovação.
    pub department_id_at_approval: String,
    /// Cargo capturado no momento da aprovação.
    pub position_id_at_approval: String,
    /// Proprietário que aprovou o perfil.
    pub owner_uuid: String,
    /// Instante da aprovação.
    pub approved_at: String,
}

/// Repositório de leitura para o ponto de execução do agente.
pub struct AgentModelProfileRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> AgentModelProfileRepository<'a> {
    /// Cria um repositório vinculado ao banco local já migrado.
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Persiste uma aprovação realizada pelo proprietário.
    ///
    /// A instalação e o proprietário são recebidos do contexto autenticado pelo
    /// chamador; os gatilhos SQLite ainda revalidam toda a cadeia organizacional.
    pub async fn approve_for_employee(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_uuid: &str,
        company_id_at_approval: &str,
        department_id_at_approval: &str,
        position_id_at_approval: &str,
        nvidia_model_id: &str,
        justification: &str,
    ) -> Result<ApprovedAgentModelProfile> {
        if employee_id.trim().is_empty()
            || installation_id.trim().is_empty()
            || owner_uuid.trim().is_empty()
            || company_id_at_approval.trim().is_empty()
            || department_id_at_approval.trim().is_empty()
            || position_id_at_approval.trim().is_empty()
            || nvidia_model_id.trim().is_empty()
            || justification.trim().is_empty()
            || nvidia_model_id != nvidia_model_id.trim()
        {
            return Err(crate::error::TinaError::Validation(
                "perfil NVIDIA inválido".into(),
            ));
        }

        // Uma nova aprovação cria uma revisão: transferências de cargo,
        // departamento ou empresa invalidam a revisão anterior, mas não podem
        // impedir uma aprovação posterior (a PK antiga por employee_id impedia
        // exatamente isso).
        let revision: i64 = sqlx::query_scalar(
            r#"
            SELECT COALESCE(MAX(revision), 0) + 1
            FROM agent_model_profiles
            WHERE employee_id = ? AND installation_id = ? AND owner_uuid = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(owner_uuid)
        .fetch_one(self.pool)
        .await?;

        let id = sqlx::query(
            r#"
            INSERT INTO agent_model_profiles (
                employee_id,
                installation_id,
                company_id_at_approval,
                department_id_at_approval,
                position_id_at_approval,
                nvidia_model_id,
                approved_by,
                owner_uuid,
                justification,
                revision
            ) VALUES (?, ?, ?, ?, ?, ?, 'owner', ?, ?, ?)
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(company_id_at_approval)
        .bind(department_id_at_approval)
        .bind(position_id_at_approval)
        .bind(nvidia_model_id)
        .bind(owner_uuid)
        .bind(justification.trim())
        .bind(revision)
        .execute(self.pool)
        .await?;

        if id.rows_affected() != 1 {
            return Err(crate::error::TinaError::Other(
                "aprovação NVIDIA não persistida".into(),
            ));
        }

        sqlx::query_as::<_, ApprovedAgentModelProfile>(
            r#"
            SELECT employee_id, nvidia_model_id, revision, installation_id,
                   company_id_at_approval, department_id_at_approval,
                   position_id_at_approval, owner_uuid, approved_at
            FROM agent_model_profiles
            WHERE employee_id = ? AND installation_id = ? AND owner_uuid = ?
            ORDER BY revision DESC
            LIMIT 1
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(owner_uuid)
        .fetch_one(self.pool)
        .await
        .map_err(Into::into)
    }

    /// Obtém o perfil executável para o funcionário no escopo autenticado.
    ///
    /// A consulta nega por padrão: perfil ausente, instalação divergente,
    /// proprietário divergente, funcionário/cargo/departamento/empresa
    /// inativos ou qualquer mudança de contexto retornam `None`.
    pub async fn find_executable_for_employee(
        &self,
        installation_id: &str,
        owner_uuid: &str,
        employee_id: &str,
    ) -> Result<Option<ApprovedAgentModelProfile>> {
        let row = sqlx::query_as::<_, ApprovedAgentModelProfile>(
            r#"
            SELECT
                a.employee_id,
                a.nvidia_model_id,
                a.revision,
                a.installation_id,
                a.company_id_at_approval,
                a.department_id_at_approval,
                a.position_id_at_approval,
                a.owner_uuid,
                a.approved_at
            FROM approved_active_agent_models a
            WHERE a.employee_id = ?
              AND a.installation_id = ?
              AND a.owner_uuid = ?
            LIMIT 1
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(owner_uuid)
        .fetch_optional(self.pool)
        .await?;

        Ok(row)
    }

    /// Indica se o funcionário já possui algum perfil aprovado no contexto
    /// autenticado, mesmo que a view fail-closed o exclua hoje. Usado apenas
    /// para diagnosticar a negação: `true` significa que uma aprovação
    /// anterior existe, mas deixou de ser compatível com o cargo ou a
    /// organização atual; `false` significa que nunca houve aprovação.
    pub async fn has_any_profile_for_employee(
        &self,
        installation_id: &str,
        owner_uuid: &str,
        employee_id: &str,
    ) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM agent_model_profiles
            WHERE employee_id = ? AND installation_id = ? AND owner_uuid = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(owner_uuid)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }
}
