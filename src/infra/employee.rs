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

impl<'a> EmployeeRepository<'a> {
    /// Cria um novo repositório de funcionários
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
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
    /// O superior, quando informado, precisa estar ativo, com cargo,
    /// departamento e empresa ativos, na mesma empresa do cargo do
    /// novo funcionário (C1 da #169, mesma regra da criação pelo
    /// proprietário e da troca de superior); caso contrário a criação
    /// é rejeitada sem gravar nada. O cargo do próprio funcionário
    /// não é validado aqui, como já era neste nível do repositório;
    /// cargo de destino inexistente continua falhando no INSERT
    /// (integridade referencial), mesmo com superior informado, em
    /// vez de ser mascarado como superior indisponível (M1 da
    /// auditoria da PR #209).
    ///
    /// # Retorno
    /// O funcionário criado com ID gerado automaticamente
    pub async fn create(
        &self,
        position_id: &str,
        name: &str,
        responsibilities: Option<&str>,
        supervisor_id: Option<&str>,
    ) -> Result<Employee> {
        let id = Uuid::new_v4().to_string();

        // A criação e o eventual evento inicial de hierarquia são atômicos.
        let mut tx = self.pool.begin().await?;

        // Cargo de destino inexistente não é erro de superior: sem
        // ele, a validação abaixo contaria zero e mascararia a falha
        // referencial do INSERT como SupervisorUnavailable. Nesse
        // caso pula a validação e deixa o INSERT falhar como já
        // falhava sem superior informado.
        let position_exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM positions WHERE id = ?")
                .bind(position_id)
                .fetch_one(&mut *tx)
                .await?;

        if let Some(supervisor_id) = supervisor_id.filter(|_| position_exists > 0) {
            let supervisor_ok: i64 = sqlx::query_scalar(
                r#"
                SELECT COUNT(*)
                FROM employees e
                JOIN positions p ON e.position_id = p.id
                JOIN departments d ON p.department_id = d.id
                JOIN companies c ON c.id = d.company_id
                JOIN positions np ON np.id = ?
                JOIN departments nd ON nd.id = np.department_id
                WHERE e.id = ? AND e.status = 'active'
                  AND d.company_id = nd.company_id
                  AND p.status = 'active' AND d.status = 'active' AND c.status = 'active'
                "#,
            )
            .bind(position_id)
            .bind(supervisor_id)
            .fetch_one(&mut *tx)
            .await?;
            if supervisor_ok == 0 {
                return Err(super::hierarchy::HierarchyError::SupervisorUnavailable.into());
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

    /// Busca funcionário pelo ID
    pub async fn find_by_id(&self, id: &str) -> Result<Employee> {
        let row: EmployeeRow = sqlx::query_as(
            "SELECT id, position_id, name, responsibilities, supervisor_id, status, created_at, updated_at, deactivated_at FROM employees WHERE id = ?",
        )
        .bind(id)
        .fetch_one(self.pool)
        .await?;

        Ok(row.into())
    }

    /// Busca funcionário pelo ID (opcional)
    pub async fn find_by_id_optional(&self, id: &str) -> Result<Option<Employee>> {
        let row: Option<EmployeeRow> = sqlx::query_as(
            "SELECT id, position_id, name, responsibilities, supervisor_id, status, created_at, updated_at, deactivated_at FROM employees WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.pool)
        .await?;

        Ok(row.map(|r| r.into()))
    }

    /// Lista todos os funcionários de uma empresa (via cadeia posição → departamento → empresa)
    ///
    /// # Argumentos
    /// * `company_id` - ID da empresa
    /// * `include_inactive` - se deve incluir funcionários inativos
    pub async fn list_by_company(
        &self,
        company_id: &str,
        include_inactive: bool,
    ) -> Result<Vec<Employee>> {
        let query = if include_inactive {
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id, e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            WHERE d.company_id = ?
            ORDER BY e.name
            "#
        } else {
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id, e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            WHERE d.company_id = ? AND e.status = 'active' AND p.status = 'active' AND d.status = 'active'
            ORDER BY e.name
            "#
        };

        let rows: Vec<EmployeeRow> = sqlx::query_as(query)
            .bind(company_id)
            .fetch_all(self.pool)
            .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Lista todos os funcionários de um departamento (via cargo → departamento)
    ///
    /// # Argumentos
    /// * `department_id` - ID do departamento
    /// * `include_inactive` - se deve incluir funcionários inativos
    pub async fn list_by_department(
        &self,
        department_id: &str,
        include_inactive: bool,
    ) -> Result<Vec<Employee>> {
        let query = if include_inactive {
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id, e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            WHERE p.department_id = ?
            ORDER BY e.name
            "#
        } else {
            r#"
            SELECT e.id, e.position_id, e.name, e.responsibilities, e.supervisor_id, e.status, e.created_at, e.updated_at, e.deactivated_at
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            WHERE p.department_id = ? AND e.status = 'active' AND p.status = 'active'
            ORDER BY e.name
            "#
        };

        let rows: Vec<EmployeeRow> = sqlx::query_as(query)
            .bind(department_id)
            .fetch_all(self.pool)
            .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Verifica se o funcionário está ativo e pertence à empresa informada.
    ///
    /// Regra única para validar um superior (C1 da #169): funcionário,
    /// cargo, departamento e empresa precisam estar ativos, a mesma
    /// cadeia exigida na criação e na troca de superior; `is_active`
    /// só é mantida por compatibilidade.
    pub async fn is_active_in_company(&self, employee_id: &str, company_id: &str) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM employees e
            JOIN positions p ON e.position_id = p.id
            JOIN departments d ON p.department_id = d.id
            JOIN companies c ON c.id = d.company_id
            WHERE e.id = ? AND e.status = 'active' AND d.company_id = ?
              AND p.status = 'active' AND d.status = 'active' AND c.status = 'active'
            "#,
        )
        .bind(employee_id)
        .bind(company_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }

    /// Verifica se o funcionário pertence à empresa informada (via cadeia completa)
    pub async fn belongs_to_company(&self, employee_id: &str, company_id: &str) -> Result<bool> {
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
    pub async fn position_exists_and_active(&self, position_id: &str) -> Result<bool> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM positions WHERE id = ? AND status = 'active'")
                .bind(position_id)
                .fetch_one(self.pool)
                .await?;

        Ok(count > 0)
    }

    /// Verifica se o departamento existe e está ativo
    pub async fn department_exists_and_active(&self, department_id: &str) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM departments WHERE id = ? AND status = 'active'",
        )
        .bind(department_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }

    /// Verifica se o funcionário existe (qualquer status)
    pub async fn exists(&self, employee_id: &str) -> Result<bool> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM employees WHERE id = ?")
            .bind(employee_id)
            .fetch_one(self.pool)
            .await?;

        Ok(count > 0)
    }

    /// Empresa ativa é pré-condição das escritas de funcionário
    /// neste nível do repositório (C2 da #169, mesma semântica dos
    /// caminhos do proprietário): empresa inativa congela tanto a
    /// edição quanto a reativação. Para escrever de novo, a empresa
    /// precisa voltar a ficar ativa antes.
    async fn company_is_active(&self, company_id: &str) -> Result<bool> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM companies WHERE id = ? AND status = 'active'")
                .bind(company_id)
                .fetch_one(self.pool)
                .await?;

        Ok(count > 0)
    }

    /// Atualiza nome e responsabilidades do funcionário (apenas se
    /// pertencer à empresa e a empresa estiver ativa, C2 da #169;
    /// empresa inativa devolve o mesmo erro de não pertencimento,
    /// sem revelar o estado da empresa)
    pub async fn update_info(
        &self,
        employee_id: &str,
        company_id: &str,
        name: &str,
        responsibilities: Option<&str>,
    ) -> Result<()> {
        // Verificar pertencimento à empresa ativa antes de atualizar
        if !self.belongs_to_company(employee_id, company_id).await?
            || !self.company_is_active(company_id).await?
        {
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
    pub async fn change_position(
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
    pub async fn change_position_with_reason(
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
        self.ensure_employee_in_scope(employee_id, company_id, installation_id)
            .await?;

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
    pub async fn assign_supervisor(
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
    pub async fn deactivate(&self, employee_id: &str, company_id: &str) -> Result<()> {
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

    /// Reativar funcionário previamente desativado (empresa inativa
    /// congela a reativação igual à edição, C2 da #169, com o mesmo
    /// erro de não pertencimento, sem revelar o estado da empresa)
    pub async fn reactivate(&self, employee_id: &str, company_id: &str) -> Result<()> {
        // Verificar pertencimento à empresa ativa
        if !self.belongs_to_company(employee_id, company_id).await?
            || !self.company_is_active(company_id).await?
        {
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
    pub async fn count_subordinates(&self, supervisor_id: &str) -> Result<i64> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM employees WHERE supervisor_id = ?")
                .bind(supervisor_id)
                .fetch_one(self.pool)
                .await?;

        Ok(count)
    }

    /// Busca funcionários que reportam diretamente a um supervisor
    pub async fn list_subordinates(&self, supervisor_id: &str) -> Result<Vec<Employee>> {
        let rows: Vec<EmployeeRow> = sqlx::query_as(
            "SELECT id, position_id, name, responsibilities, supervisor_id, status, created_at, updated_at, deactivated_at FROM employees WHERE supervisor_id = ? ORDER BY name",
        )
        .bind(supervisor_id)
        .fetch_all(self.pool)
        .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Atualiza apenas as responsabilidades do funcionário
    pub async fn update_responsibilities(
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

    /// Exige que o funcionário pertença à empresa informada **e** à
    /// instalação autenticada. Funcionário inexistente, de outra
    /// empresa ou de outra instalação devolvem o mesmo erro, sem
    /// revelar existência entre instalações (issue #9).
    async fn ensure_employee_in_scope(
        &self,
        employee_id: &str,
        company_id: &str,
        installation_id: &str,
    ) -> Result<()> {
        let in_scope = self.belongs_to_company(employee_id, company_id).await?
            && self
                .belongs_to_installation(employee_id, installation_id)
                .await?;
        if !in_scope {
            return Err(TinaError::Other("Funcionário não encontrado".to_string()));
        }
        Ok(())
    }

    /// Criação com autoria verificada pelo serviço de aplicação.
    ///
    /// O cargo precisa pertencer à cadeia ativa da instalação
    /// autenticada e o superior, quando informado, precisa ser um
    /// funcionário ativo, com cargo e departamento ativos, da mesma
    /// empresa do cargo (C1 da #169, mesma regra da troca de superior).
    /// Cargo ou superior
    /// inexistente, inativo ou de outra instalação/empresa convergem
    /// para o mesmo erro, no padrão dos demais creates
    /// organizacionais (issue #9).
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

        // Empresa do cargo, escopada à instalação: cargo de outra
        // instalação não resolve empresa aqui.
        let company_id: Option<String> = sqlx::query_scalar(
            r#"
            SELECT c.id
            FROM positions p
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE p.id = ? AND c.installation_id = ?
              AND p.status = 'active' AND d.status = 'active' AND c.status = 'active'
            "#,
        )
        .bind(position_id)
        .bind(installation_id)
        .fetch_optional(&mut *tx)
        .await?;
        let company_id = company_id.ok_or_else(|| {
            TinaError::Unauthorized("cargo indisponível ou fora da instalação".into())
        })?;

        if let Some(supervisor_id) = supervisor_id {
            let supervisor_ok: i64 = sqlx::query_scalar(
                r#"
                SELECT COUNT(*)
                FROM employees e
                JOIN positions p ON e.position_id = p.id
                JOIN departments d ON p.department_id = d.id
                JOIN companies c ON c.id = d.company_id
                WHERE e.id = ? AND e.status = 'active' AND d.company_id = ?
                  AND p.status = 'active' AND d.status = 'active' AND c.status = 'active'
                "#,
            )
            .bind(supervisor_id)
            .bind(&company_id)
            .fetch_one(&mut *tx)
            .await?;
            if supervisor_ok == 0 {
                return Err(super::hierarchy::HierarchyError::SupervisorUnavailable.into());
            }
        }

        let result = sqlx::query(
            r#"
            INSERT INTO employees (id, position_id, name, responsibilities, supervisor_id, model_config, status, is_active, created_at, updated_at)
            SELECT ?, p.id, ?, ?, ?, ?, 'active', 1, datetime('now'), datetime('now')
            FROM positions p
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE p.id = ? AND c.installation_id = ?
              AND p.status = 'active' AND d.status = 'active' AND c.status = 'active'
            "#,
        )
        .bind(&id)
        .bind(name)
        .bind(responsibilities)
        .bind(supervisor_id)
        .bind(PROVISIONAL_MODEL_CONFIG)
        .bind(position_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() != 1 {
            return Err(TinaError::Unauthorized(
                "cargo indisponível ou fora da instalação".into(),
            ));
        }

        if let Some(supervisor_id) = supervisor_id {
            super::hierarchy::HierarchyRepository::insert_history(
                &mut tx,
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
        self.ensure_employee_in_scope(employee_id, company_id, installation_id)
            .await?;

        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;

        let result = sqlx::query(
            "UPDATE employees SET responsibilities = ?, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(responsibilities)
        .bind(employee_id)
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
        self.ensure_employee_in_scope(employee_id, company_id, installation_id)
            .await?;

        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;

        let result = sqlx::query(
            "UPDATE employees SET status = 'inactive', is_active = 0, deactivated_at = datetime('now'), updated_at = datetime('now') WHERE id = ? AND status = 'active'",
        )
        .bind(employee_id)
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "funcionário não encontrado ou já inativo".into(),
            ));
        }

        commit_owner_write(tx, installation_id).await
    }

    /// Reativa funcionário com autoria transacional.
    ///
    /// Semântica única (C2 da #169): empresa inativa congela as
    /// escritas de funcionário, inclusive a reativação, igual ao
    /// `update_info` do proprietário. Para reativar alguém de uma
    /// empresa arquivada, a empresa precisa voltar a ficar ativa
    /// antes; o erro é o mesmo de funcionário não encontrado, sem
    /// revelar o estado da empresa.
    pub(crate) async fn reactivate_as_owner(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
    ) -> Result<()> {
        self.ensure_employee_in_scope(employee_id, company_id, installation_id)
            .await?;

        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;

        let company_active: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM companies WHERE id = ? AND status = 'active'")
                .bind(company_id)
                .fetch_one(&mut *tx)
                .await?;
        if company_active == 0 {
            return Err(TinaError::Other("Funcionário não encontrado".into()));
        }

        let result = sqlx::query(
            "UPDATE employees SET status = 'active', is_active = 1, deactivated_at = NULL, updated_at = datetime('now') WHERE id = ? AND status = 'inactive'",
        )
        .bind(employee_id)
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
        self.ensure_employee_in_scope(employee_id, company_id, installation_id)
            .await?;

        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;

        let result = sqlx::query(
            "UPDATE employees SET name = ?, responsibilities = ?, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(name)
        .bind(responsibilities)
        .bind(employee_id)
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
        self.ensure_employee_in_scope(employee_id, company_id, installation_id)
            .await?;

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
