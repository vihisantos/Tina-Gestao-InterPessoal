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
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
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
}
