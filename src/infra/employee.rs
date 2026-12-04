//! Repositório de funcionários (employees)

use sqlx::SqlitePool;
use uuid::Uuid;

use crate::core::employee::{Employee, EmployeeStatus};
use crate::core::hierarchy::HierarchyOperation;
use crate::error::{Result, TinaError};
use crate::infra::audit::{begin_owner_write, commit_owner_write};

/// Valor provisório de `model_config` para funcionários criados nesta fase.
///
/// O roteamento e a seleção definitivos de modelos (NVIDIA NIM) pertencem a
/// uma missão posterior. Este valor apenas satisfaz o `NOT NULL` do schema e
/// NÃO representa uma política definitiva de modelos.
const PROVISIONAL_MODEL_CONFIG: &str = "nvidia/nemotron-3.5-bolt-e4b";

/// Representa uma linha de funcionário do banco
#[derive(sqlx::FromRow, Debug)]
struct EmployeeRow {
    id: String,
    position_id: String,
    name: String,
    responsibilities: Option<String>,
    supervisor_id: Option<String>,
    status: String,
    created_at: String,
    updated_at: String,
    deactivated_at: Option<String>,
}

impl From<EmployeeRow> for Employee {
    fn from(row: EmployeeRow) -> Self {
        let status = match row.status.as_str() {
            "active" => EmployeeStatus::Active,
            "inactive" => EmployeeStatus::Inactive,
            _ => EmployeeStatus::Inactive,
        };

        Self {
            id: row.id,
            name: row.name,
            position_id: row.position_id,
            responsibilities: row.responsibilities,
            supervisor_id: row.supervisor_id,
            status,
            created_at: row.created_at,
            updated_at: row.updated_at,
            deactivated_at: row.deactivated_at,
        }
    }
}

/// Registro de leitura do diretório de pessoal, sem credenciais ou configuração de modelo.
#[derive(Debug, sqlx::FromRow, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeDirectoryEntry {
    /// Identidade estável do funcionário.
    pub id: String,
    /// Nome cadastrado.
    pub name: String,
    /// Identidade do cargo.
    pub position_id: String,
    /// Nome do cargo.
    pub position: String,
    /// Identidade do departamento.
    pub department_id: String,
    /// Nome do departamento.
    pub department: String,
    /// Identidade da empresa.
    pub company_id: String,
    /// Nome da empresa.
    pub company: String,
    /// Estado cadastral do funcionário.
    pub active: bool,
    /// Nome do superior direto na mesma empresa, se existente.
    pub supervisor: Option<String>,
    /// Responsabilidades cadastradas.
    pub responsibilities: Option<String>,
}

/// Repositório para operações de funcionário
pub struct EmployeeRepository<'a> {
    pool: &'a SqlitePool,
}

// Helpers sem escopo são internos ao crate e ficam disponíveis apenas para
// testes/rotas já autorizadas; não fazem parte da API pública.
#[allow(dead_code)]
impl<'a> EmployeeRepository<'a> {
    /// Cria um novo repositório de funcionários
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Deriva a instalação persistida de uma empresa.
    ///
    /// Reservado a chamadores internos sem sessão autenticada. Nunca aceita um
    /// `installation_id` enviado pelo cliente como autoridade.
    async fn installation_for_company(&self, company_id: &str) -> Result<String> {
        sqlx::query_scalar("SELECT installation_id FROM companies WHERE id = ?")
            .bind(company_id)
            .fetch_optional(self.pool)
            .await?
            .ok_or_else(|| TinaError::Unauthorized("empresa não encontrada".into()))
    }

    /// Deriva a instalação persistida de um funcionário pela cadeia de escopo.
    async fn installation_for_employee(&self, employee_id: &str) -> Result<String> {
        sqlx::query_scalar(
            r#"
            SELECT c.installation_id
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ?
            "#,
        )
        .bind(employee_id)
        .fetch_optional(self.pool)
        .await?
        .ok_or_else(|| TinaError::Unauthorized("funcionário fora da instalação".into()))
    }

    /// Lista funcionários ativos e inativos exclusivamente na instalação informada.
    pub(crate) async fn list_directory(
        &self,
        installation_id: &str,
    ) -> Result<Vec<EmployeeDirectoryEntry>> {
        let entries = sqlx::query_as::<_, EmployeeDirectoryEntry>(
            r#"
            SELECT e.id, e.name, p.id AS position_id, p.name AS position,
                   d.id AS department_id, d.name AS department,
                   c.id AS company_id, c.name AS company,
                   e.status = 'active' AS active, e.responsibilities,
                   CASE WHEN sd.company_id = c.id THEN s.name END AS supervisor
            FROM employees e
            JOIN positions p ON p.id = e.position_id
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            LEFT JOIN employees s ON s.id = e.supervisor_id
            LEFT JOIN positions sp ON sp.id = s.position_id
            LEFT JOIN departments sd ON sd.id = sp.department_id
            WHERE c.installation_id = ?
            ORDER BY c.name, c.id, d.name, d.id, e.name, e.id
            "#,
        )
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;
        Ok(entries)
    }

    /// Cria um novo funcionário associado a um cargo existente.
    ///
    /// # Argumentos
    /// * `position_id` - ID do cargo (deve existir e estar ativo)
    /// * `name` - Nome do funcionário
    /// * `responsibilities` - Responsabilidades opcionais
    /// * `supervisor_id` - ID do superior direto (opcional, deve ser funcionário da mesma empresa)
    ///
    /// # Retorno
    /// O funcionário criado com ID gerado automaticamente
    pub(crate) async fn create(
        &self,
        position_id: &str,
        name: &str,
        responsibilities: Option<&str>,
        supervisor_id: Option<&str>,
    ) -> Result<Employee> {
        let id = Uuid::new_v4().to_string();

        // A criação e o eventual evento inicial de hierarquia são atômicos.
        let mut tx = self.pool.begin().await?;

        let scope: Option<(String, String)> = sqlx::query_as(
            r#"
            SELECT c.id, c.installation_id
            FROM positions p
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE p.id = ?
            "#,
        )
        .bind(position_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((company_id, installation_id)) = scope else {
            let _ = tx.rollback().await;
            return Err(TinaError::Unauthorized(
                "cargo não associado a uma instalação".into(),
            ));
        };

        if let Some(supervisor_id) = supervisor_id {
            let valid: i64 = sqlx::query_scalar(
                r#"
                SELECT COUNT(*)
                FROM employees s
                JOIN positions sp ON s.position_id = sp.id
                JOIN departments sd ON sp.department_id = sd.id
                JOIN companies sc ON sd.company_id = sc.id
                WHERE s.id = ? AND s.status = 'active'
                  AND sc.id = ? AND sc.installation_id = ?
                "#,
            )
            .bind(supervisor_id)
            .bind(&company_id)
            .bind(&installation_id)
            .fetch_one(&mut *tx)
            .await?;
            if valid != 1 {
                let _ = tx.rollback().await;
                return Err(TinaError::Unauthorized(
                    "supervisor fora da empresa ou da instalação".into(),
                ));
            }
        }

        sqlx::query(
            r#"
            INSERT INTO employees (id, position_id, name, responsibilities, supervisor_id, model_config, status, is_active, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, 'active', 1, datetime('now'), datetime('now'))
            "#,
        )
        .bind(&id)
        .bind(position_id)
        .bind(name)
        .bind(responsibilities)
        .bind(supervisor_id)
        .bind(PROVISIONAL_MODEL_CONFIG)
        .execute(&mut *tx)
        .await?;

        if let Some(supervisor_id) = supervisor_id {
            super::hierarchy::HierarchyRepository::insert_history(
                &mut tx,
                &installation_id,
                &id,
                None,
                Some(supervisor_id),
                HierarchyOperation::Assigned,
                None,
                None,
            )
            .await?;
        }

        tx.commit().await?;

        self.find_by_id(&id).await
    }

    /// Busca funcionário pelo ID, derivando a instalação do registro persistido.
    pub(crate) async fn find_by_id(&self, id: &str) -> Result<Employee> {
        let installation_id = self.installation_for_employee(id).await?;
        self.find_by_id_in_installation(id, &installation_id).await
    }

    /// Variante explícita: o funcionário precisa pertencer à instalação autenticada.
    pub async fn find_by_id_in_installation(
        &self,
        id: &str,
        installation_id: &str,
    ) -> Result<Employee> {
        let row: EmployeeRow = sqlx::query_as(
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id,
                   e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.installation_id = ?
            "#,
        )
        .bind(id)
        .bind(installation_id)
        .fetch_optional(self.pool)
        .await?
        .ok_or_else(|| TinaError::Unauthorized("funcionário fora da instalação".into()))?;

        Ok(row.into())
    }

    /// Busca funcionário pelo ID (opcional), restrito à instalação autenticada.
    pub async fn find_by_id_optional_in_installation(
        &self,
        id: &str,
        installation_id: &str,
    ) -> Result<Option<Employee>> {
        let row: Option<EmployeeRow> = sqlx::query_as(
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id,
                   e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.installation_id = ?
            "#,
        )
        .bind(id)
        .bind(installation_id)
        .fetch_optional(self.pool)
        .await?;

        Ok(row.map(|r| r.into()))
    }

    /// Lista todos os funcionários de uma empresa (via cadeia posição → departamento → empresa)
    ///
    /// # Argumentos
    /// * `company_id` - ID da empresa
    /// * `include_inactive` - se deve incluir funcionários inativos
    pub(crate) async fn list_by_company(
        &self,
        company_id: &str,
        include_inactive: bool,
    ) -> Result<Vec<Employee>> {
        let installation_id = self.installation_for_company(company_id).await?;
        self.list_by_company_in_installation(company_id, &installation_id, include_inactive)
            .await
    }

    /// Variante explícita para chamadores com sessão autenticada.
    pub async fn list_by_company_in_installation(
        &self,
        company_id: &str,
        installation_id: &str,
        include_inactive: bool,
    ) -> Result<Vec<Employee>> {
        let query = if include_inactive {
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id, e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE d.company_id = ? AND c.installation_id = ?
            ORDER BY e.name
            "#
        } else {
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id, e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE d.company_id = ? AND c.installation_id = ?
              AND e.status = 'active' AND p.status = 'active' AND d.status = 'active'
            ORDER BY e.name
            "#
        };

        let rows: Vec<EmployeeRow> = sqlx::query_as(query)
            .bind(company_id)
            .bind(installation_id)
            .fetch_all(self.pool)
            .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Lista todos os funcionários de um departamento (via cargo → departamento)
    ///
    /// # Argumentos
    /// * `department_id` - ID do departamento
    /// * `include_inactive` - se deve incluir funcionários inativos
    pub(crate) async fn list_by_department(
        &self,
        department_id: &str,
        include_inactive: bool,
    ) -> Result<Vec<Employee>> {
        let company_id: Option<String> =
            sqlx::query_scalar("SELECT company_id FROM departments WHERE id = ?")
                .bind(department_id)
                .fetch_optional(self.pool)
                .await?;
        let company_id = company_id.ok_or_else(|| {
            TinaError::Unauthorized("departamento não encontrado ou fora da instalação".into())
        })?;
        let installation_id = self.installation_for_company(&company_id).await?;
        self.list_by_department_in_installation(
            department_id,
            &company_id,
            &installation_id,
            include_inactive,
        )
        .await
    }

    /// Variante explícita para chamadores com sessão autenticada.
    pub async fn list_by_department_in_installation(
        &self,
        department_id: &str,
        company_id: &str,
        installation_id: &str,
        include_inactive: bool,
    ) -> Result<Vec<Employee>> {
        let query = if include_inactive {
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id, e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE p.department_id = ? AND d.company_id = ? AND c.installation_id = ?
            ORDER BY e.name
            "#
        } else {
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id, e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE p.department_id = ? AND d.company_id = ? AND c.installation_id = ?
              AND e.status = 'active' AND p.status = 'active'
            ORDER BY e.name
            "#
        };

        let rows: Vec<EmployeeRow> = sqlx::query_as(query)
            .bind(department_id)
            .bind(company_id)
            .bind(installation_id)
            .fetch_all(self.pool)
            .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Verifica se o funcionário está ativo e pertence à empresa informada.
    ///
    /// Regra única para validar um superior: `status = 'active'` é o critério
    /// de atividade; `is_active` só é mantida por compatibilidade.
    pub(crate) async fn is_active_in_company(
        &self,
        employee_id: &str,
        company_id: &str,
    ) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            WHERE e.id = ? AND e.status = 'active' AND d.company_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(company_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }

    /// Verifica se o funcionário pertence à empresa informada (via cadeia completa)
    pub(crate) async fn belongs_to_company(
        &self,
        employee_id: &str,
        company_id: &str,
    ) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            WHERE e.id = ? AND d.company_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(company_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }

    /// Verifica simultaneamente instalação **e** empresa do funcionário.
    ///
    /// `company_id` sozinho não é autorização: ele pode ter sido lido de um
    /// funcionário de outra instalação. Esta consulta exige que a cadeia
    /// completa termine na instalação autenticada e na empresa esperada.
    async fn belongs_to_installation_and_company(
        &self,
        employee_id: &str,
        installation_id: &str,
        company_id: &str,
    ) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.installation_id = ? AND c.id = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(company_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }

    /// Verifica se o funcionário pertence à instalação informada (via cadeia completa)
    pub async fn belongs_to_installation(
        &self,
        employee_id: &str,
        installation_id: &str,
    ) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.id = ? AND c.installation_id = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }

    /// Verifica se o cargo existe e está ativo
    pub(crate) async fn position_exists_and_active(&self, position_id: &str) -> Result<bool> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM positions WHERE id = ? AND status = 'active'")
                .bind(position_id)
                .fetch_one(self.pool)
                .await?;

        Ok(count > 0)
    }

    /// Verifica se o departamento existe e está ativo
    pub(crate) async fn department_exists_and_active(&self, department_id: &str) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM departments WHERE id = ? AND status = 'active'",
        )
        .bind(department_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }

    /// Verifica se o funcionário existe (qualquer status)
    pub(crate) async fn exists(&self, employee_id: &str) -> Result<bool> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM employees WHERE id = ?")
            .bind(employee_id)
            .fetch_one(self.pool)
            .await?;

        Ok(count > 0)
    }

    /// Atualiza nome e responsabilidades do funcionário (apenas se ativo e pertencer à empresa)
    pub(crate) async fn update_info(
        &self,
        employee_id: &str,
        company_id: &str,
        name: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        // Verificar pertencimento à empresa antes de atualizar
        if !self.belongs_to_company(employee_id, company_id).await? {
            return Err(TinaError::Other(
                "Employee not found or doesn't belong to company".to_string(),
            )
            .into());
        }

        let result = sqlx::query(
            "UPDATE employees SET name = ?, responsibilities = ?, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(name)
        .bind(responsibilities)
        .bind(employee_id)
        .execute(self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other("Employee not found".to_string()).into());
        }

        Ok(())
    }

    /// Alterar cargo do funcionário, respeitando consistência organizacional.
    ///
    /// O novo cargo deve pertencer a um departamento ativo da mesma empresa.
    /// Delega ao [`crate::infra::AssignmentService`], que atualiza o cargo e
    /// grava o histórico de movimentação na mesma transação. Mantido por
    /// compatibilidade; para informar motivo, use
    /// [`Self::change_position_with_reason`].
    pub(crate) async fn change_position(
        &self,
        employee_id: &str,
        company_id: &str,
        new_position_id: &str,
    ) -> Result<()> {
        self.change_position_with_reason(employee_id, company_id, new_position_id, None)
            .await?;

        Ok(())
    }

    /// Alterar cargo com motivo opcional, registrando cargo e departamentos
    /// anteriores e novos no histórico organizacional.
    pub(crate) async fn change_position_with_reason(
        &self,
        employee_id: &str,
        company_id: &str,
        new_position_id: &str,
        reason: Option<&str>,
    ) -> Result<crate::core::assignment::PositionChange> {
        crate::infra::AssignmentService::new(self.pool)
            .change_position(employee_id, company_id, new_position_id, reason, None)
            .await
    }

    /// Alterar cargo com autoria transacional.
    /// Usado pelo TinaApp quando a sessão está desbloqueada.
    pub(crate) async fn change_position_with_owner_as_owner(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        new_position_id: &str,
        reason: Option<&str>,
    ) -> Result<crate::core::assignment::PositionChange> {
        // Primeiro obter o company_id se não for fornecido
        let _company_id = company_id; // Já fornecido

        crate::infra::AssignmentService::new(self.pool)
            .change_position_with_owner(
                employee_id,
                company_id,
                installation_id,
                owner_id,
                new_position_id,
                reason,
            )
            .await
    }

    /// Associar superior direto (relacionamento próprio).
    ///
    /// Delega ao [`crate::infra::HierarchyService`]: valida empresa, estado
    /// ativo, auto-supervisão e ciclos, e registra histórico na mesma
    /// transação. Mantido por compatibilidade com chamadores existentes.
    pub(crate) async fn assign_supervisor(
        &self,
        employee_id: &str,
        company_id: &str,
        supervisor_id: Option<&str>,
    ) -> Result<()> {
        crate::infra::HierarchyService::new(self.pool)
            .set_supervisor(employee_id, company_id, supervisor_id, None, None)
            .await?;

        Ok(())
    }

    /// Desativar funcionário (não exclui fisicamente, preservando histórico)
    pub(crate) async fn deactivate(&self, employee_id: &str, company_id: &str) -> Result<()> {
        // Verificar pertencimento à empresa
        if !self.belongs_to_company(employee_id, company_id).await? {
            return Err(TinaError::Other(
                "Employee not found or doesn't belong to company".to_string(),
            )
            .into());
        }

        // Desativação mantém status e is_active sincronizados (fonte única de verdade)
        let result = sqlx::query(
            "UPDATE employees SET status = 'inactive', is_active = 0, deactivated_at = datetime('now'), updated_at = datetime('now') WHERE id = ? AND status = 'active'",
        )
        .bind(employee_id)
        .execute(self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "Employee not found, already inactive, or doesn't belong to company".to_string(),
            )
            .into());
        }

        Ok(())
    }

    /// Reativar funcionário previamente desativado
    pub(crate) async fn reactivate(&self, employee_id: &str, company_id: &str) -> Result<()> {
        // Verificar pertencimento à empresa
        if !self.belongs_to_company(employee_id, company_id).await? {
            return Err(TinaError::Other(
                "Employee not found or doesn't belong to company".to_string(),
            )
            .into());
        }

        // Reativação mantém status e is_active sincronizados (fonte única de verdade)
        let result = sqlx::query(
            "UPDATE employees SET status = 'active', is_active = 1, deactivated_at = NULL, updated_at = datetime('now') WHERE id = ? AND status = 'inactive'",
        )
        .bind(employee_id)
        .execute(self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "Employee not found, already active, or doesn't belong to company".to_string(),
            )
            .into());
        }

        Ok(())
    }

    /// Verifica se o funcionário pode ser desativado (não é o proprietário da instalação)
    /// O proprietário não é um funcionário, então esta verificação é no nível de comando.
    pub(crate) async fn count_subordinates(&self, supervisor_id: &str) -> Result<i64> {
        let installation_id = self.installation_for_employee(supervisor_id).await?;
        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.supervisor_id = ? AND c.installation_id = ?
            "#,
        )
        .bind(supervisor_id)
        .bind(installation_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count)
    }

    /// Busca funcionários que reportam diretamente a um supervisor.
    pub(crate) async fn list_subordinates(&self, supervisor_id: &str) -> Result<Vec<Employee>> {
        let installation_id = self.installation_for_employee(supervisor_id).await?;
        self.list_subordinates_in_installation(supervisor_id, &installation_id)
            .await
    }

    /// Busca funcionários que reportam diretamente a um supervisor, na instalação autenticada.
    pub async fn list_subordinates_in_installation(
        &self,
        supervisor_id: &str,
        installation_id: &str,
    ) -> Result<Vec<Employee>> {
        let rows: Vec<EmployeeRow> = sqlx::query_as(
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id,
                   e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE e.supervisor_id = ? AND c.installation_id = ?
            ORDER BY e.name
            "#,
        )
        .bind(supervisor_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Atualiza apenas as responsabilidades do funcionário
    pub(crate) async fn update_responsibilities(
        &self,
        employee_id: &str,
        company_id: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        if !self.belongs_to_company(employee_id, company_id).await? {
            return Err(TinaError::Other(
                "Employee not found or doesn't belong to company".to_string(),
            )
            .into());
        }

        let result = sqlx::query(
            "UPDATE employees SET responsibilities = ?, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(responsibilities)
        .bind(employee_id)
        .execute(self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other("Employee not found".to_string()).into());
        }

        Ok(())
    }

    /// Criação com autoria verificada pelo serviço de aplicação.
    pub(crate) async fn create_as_owner(
        &self,
        installation_id: &str,
        owner_id: &str,
        position_id: &str,
        name: &str,
        responsibilities: Option<&str>,
        supervisor_id: Option<&str>,
    ) -> Result<Employee> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        let id = Uuid::new_v4().to_string();

        // O cargo é a âncora de escopo do novo funcionário: ele precisa estar
        // ativo e pertencer à instalação autenticada. A FK sozinha garante a
        // existência do cargo, não o pertencimento.
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM positions p
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON d.company_id = c.id
            WHERE p.id = ? AND p.status = 'active' AND d.status = 'active'
              AND c.status = 'active' AND c.installation_id = ?
            "#,
        )
        .bind(position_id)
        .bind(installation_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(company_id) = company_id else {
            let _ = tx.rollback().await;
            return Err(TinaError::Unauthorized(
                "cargo fora da instalação ou indisponível".into(),
            ));
        };

        // O superior precisa estar ativo, na mesma empresa e na mesma
        // instalação; caso contrário a hierarquia cruzaria instalações.
        if let Some(supervisor_id) = supervisor_id {
            let valid: i64 = sqlx::query_scalar(
                r#"
                SELECT COUNT(*)
                FROM employees s
                JOIN positions sp ON s.position_id = sp.id
                JOIN departments sd ON sp.department_id = sd.id
                JOIN companies sc ON sd.company_id = sc.id
                WHERE s.id = ? AND s.status = 'active'
                  AND sc.id = ? AND sc.installation_id = ?
                "#,
            )
            .bind(supervisor_id)
            .bind(&company_id)
            .bind(installation_id)
            .fetch_one(&mut *tx)
            .await?;
            if valid != 1 {
                let _ = tx.rollback().await;
                return Err(TinaError::Unauthorized(
                    "supervisor fora da empresa ou da instalação".into(),
                ));
            }
        }

        sqlx::query(
            r#"
            INSERT INTO employees (id, position_id, name, responsibilities, supervisor_id, model_config, status, is_active, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, 'active', 1, datetime('now'), datetime('now'))
            "#,
        )
        .bind(&id)
        .bind(position_id)
        .bind(name)
        .bind(responsibilities)
        .bind(supervisor_id)
        .bind(PROVISIONAL_MODEL_CONFIG)
        .execute(&mut *tx)
        .await?;

        if let Some(supervisor_id) = supervisor_id {
            super::hierarchy::HierarchyRepository::insert_history(
                &mut tx,
                &installation_id,
                &id,
                None,
                Some(supervisor_id),
                HierarchyOperation::Assigned,
                None,
                None,
            )
            .await?;
        }

        let row: EmployeeRow = sqlx::query_as(
            "SELECT id, position_id, name, responsibilities, supervisor_id, status, created_at, updated_at, deactivated_at FROM employees WHERE id = ?",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        commit_owner_write(tx, installation_id).await?;
        Ok(row.into())
    }

    /// Atualiza apenas as responsabilidades com autoria transacional
    pub(crate) async fn update_responsibilities_as_owner(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        if !self
            .belongs_to_installation_and_company(employee_id, installation_id, company_id)
            .await?
        {
            return Err(TinaError::Unauthorized(
                "funcionário fora da empresa ou da instalação".into(),
            ));
        }

        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;

        let result = sqlx::query(
            r#"
            UPDATE employees
            SET responsibilities = ?, updated_at = datetime('now')
            WHERE id = ?
              AND EXISTS (
                  SELECT 1
                  FROM employees e
                  JOIN positions p ON e.position_id = p.id
                  JOIN departments d ON p.department_id = d.id
                  JOIN companies c ON d.company_id = c.id
                  WHERE e.id = employees.id
                    AND c.installation_id = ?
                    AND c.id = ?
              )
            "#,
        )
        .bind(responsibilities)
        .bind(employee_id)
        .bind(installation_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other("Employee not found".to_string()).into());
        }

        commit_owner_write(tx, installation_id).await
    }

    /// Desativa funcionário com autoria transacional
    pub(crate) async fn deactivate_as_owner(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
    ) -> Result<()> {
        if !self
            .belongs_to_installation_and_company(employee_id, installation_id, company_id)
            .await?
        {
            return Err(TinaError::Unauthorized(
                "funcionário fora da empresa ou da instalação".into(),
            ));
        }

        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;

        let result = sqlx::query(
            r#"
            UPDATE employees
            SET status = 'inactive', is_active = 0,
                deactivated_at = datetime('now'), updated_at = datetime('now')
            WHERE id = ? AND status = 'active'
              AND EXISTS (
                  SELECT 1
                  FROM employees e
                  JOIN positions p ON e.position_id = p.id
                  JOIN departments d ON p.department_id = d.id
                  JOIN companies c ON d.company_id = c.id
                  WHERE e.id = employees.id
                    AND c.installation_id = ?
                    AND c.id = ?
              )
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "funcionário não encontrado ou já inativo".into(),
            ));
        }

        commit_owner_write(tx, installation_id).await
    }

    /// Reativa funcionário com autoria transacional
    pub(crate) async fn reactivate_as_owner(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
    ) -> Result<()> {
        if !self
            .belongs_to_installation_and_company(employee_id, installation_id, company_id)
            .await?
        {
            return Err(TinaError::Unauthorized(
                "funcionário fora da empresa ou da instalação".into(),
            ));
        }

        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;

        let result = sqlx::query(
            r#"
            UPDATE employees
            SET status = 'active', is_active = 1,
                deactivated_at = NULL, updated_at = datetime('now')
            WHERE id = ? AND status = 'inactive'
              AND EXISTS (
                  SELECT 1
                  FROM employees e
                  JOIN positions p ON e.position_id = p.id
                  JOIN departments d ON p.department_id = d.id
                  JOIN companies c ON d.company_id = c.id
                  WHERE e.id = employees.id
                    AND c.installation_id = ?
                    AND c.id = ?
              )
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "funcionário não encontrado ou já ativo".into(),
            ));
        }

        commit_owner_write(tx, installation_id).await
    }

    /// Atualiza nome e responsabilidades com autoria transacional
    pub(crate) async fn update_info_as_owner(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        name: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        if !self
            .belongs_to_installation_and_company(employee_id, installation_id, company_id)
            .await?
        {
            return Err(TinaError::Unauthorized(
                "funcionário fora da empresa ou da instalação".into(),
            ));
        }

        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;

        let result = sqlx::query(
            r#"
            UPDATE employees
            SET name = ?, responsibilities = ?, updated_at = datetime('now')
            WHERE id = ?
              AND EXISTS (
                  SELECT 1
                  FROM employees e
                  JOIN positions p ON e.position_id = p.id
                  JOIN departments d ON p.department_id = d.id
                  JOIN companies c ON d.company_id = c.id
                  WHERE e.id = employees.id
                    AND c.installation_id = ?
                    AND c.id = ?
              )
            "#,
        )
        .bind(name)
        .bind(responsibilities)
        .bind(employee_id)
        .bind(installation_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other("Employee not found".to_string()).into());
        }

        commit_owner_write(tx, installation_id).await
    }

    /// Atualiza supervisor com autoria transacional
    pub(crate) async fn update_supervisor_as_owner(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        supervisor_id: Option<&str>,
    ) -> Result<()> {
        if !self
            .belongs_to_installation_and_company(employee_id, installation_id, company_id)
            .await?
        {
            return Err(TinaError::Unauthorized(
                "funcionário fora da empresa ou da instalação".into(),
            ));
        }

        crate::infra::HierarchyService::new(self.pool)
            .set_supervisor_with_owner(
                employee_id,
                company_id,
                installation_id,
                owner_id,
                supervisor_id,
                None,
            )
            .await?;

        Ok(())
    }
}
