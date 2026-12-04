//! Repositório de departamentos

use sqlx::SqlitePool;
use uuid::Uuid;

use crate::core::department::{Department, DepartmentStatus};
use crate::error::{Result, TinaError};
use crate::infra::audit::{begin_owner_write, commit_owner_write};

/// Representa uma linha de departamento do banco
#[derive(sqlx::FromRow, Debug)]
struct DepartmentRow {
    id: String,
    company_id: String,
    code: String,
    name: String,
    description: Option<String>,
    status: String,
    created_at: String,
}

impl From<DepartmentRow> for Department {
    fn from(row: DepartmentRow) -> Self {
        let status = match row.status.as_str() {
            "active" => DepartmentStatus::Active,
            "inactive" => DepartmentStatus::Inactive,
            "suspended" => DepartmentStatus::Suspended,
            _ => DepartmentStatus::Inactive,
        };

        Self {
            id: row.id,
            company_id: row.company_id,
            code: row.code,
            name: row.name,
            description: row.description,
            status,
            created_at: row.created_at,
        }
    }
}

/// Repositório para operações de departamento
pub struct DepartmentRepository<'a> {
    pool: &'a SqlitePool,
}

// Helpers sem escopo são internos ao crate e ficam disponíveis apenas para
// testes/rotas já autorizadas; não fazem parte da API pública.
#[allow(dead_code)]
impl<'a> DepartmentRepository<'a> {
    /// Cria um novo repositório de departamentos
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Cria um novo departamento
    ///
    /// # Argumentos
    /// * `company_id` - ID da empresa (validado pelo caller)
    /// * `code` - Código único do departamento
    /// * `name` - Nome do departamento
    /// * `description` - Descrição opcional
    pub(crate) async fn create(
        &self,
        company_id: &str,
        code: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<Department> {
        let id = Uuid::new_v4().to_string();

        sqlx::query(
            r#"
            INSERT INTO departments (id, company_id, code, name, description, status, created_at)
            VALUES (?, ?, ?, ?, ?, 'active', datetime('now'))
            "#,
        )
        .bind(&id)
        .bind(company_id)
        .bind(code)
        .bind(name)
        .bind(description)
        .execute(self.pool)
        .await?;

        self.find_by_id(&id).await
    }

    /// Busca departamento pelo ID
    pub(crate) async fn find_by_id(&self, id: &str) -> Result<Department> {
        let row: DepartmentRow = sqlx::query_as(
            "SELECT id, company_id, code, name, description, status, created_at FROM departments WHERE id = ?"
        )
        .bind(id)
        .fetch_one(self.pool)
        .await?;

        Ok(row.into())
    }

    /// Busca departamento pelo ID restrito à instalação autenticada.
    pub async fn find_by_id_in_installation(
        &self,
        id: &str,
        installation_id: &str,
    ) -> Result<Department> {
        let row: DepartmentRow = sqlx::query_as(
            "SELECT d.id, d.company_id, d.code, d.name, d.description, d.status, d.created_at \
             FROM departments d JOIN companies c ON d.company_id = c.id \
             WHERE d.id = ? AND c.installation_id = ? AND d.status = 'active' AND c.status = 'active'",
        )
        .bind(id)
        .bind(installation_id)
        .fetch_optional(self.pool)
        .await?
        .ok_or_else(|| TinaError::Unauthorized("departamento não pertence à instalação".into()))?;

        Ok(row.into())
    }

    /// Busca departamento pelo ID (opcional)
    pub(crate) async fn find_by_id_optional(&self, id: &str) -> Result<Option<Department>> {
        let row: Option<DepartmentRow> = sqlx::query_as(
            "SELECT id, company_id, code, name, description, status, created_at FROM departments WHERE id = ?"
        )
        .bind(id)
        .fetch_optional(self.pool)
        .await?;

        Ok(row.map(|r| r.into()))
    }

    /// Lista departamentos de uma empresa
    pub(crate) async fn list_by_company(&self, company_id: &str) -> Result<Vec<Department>> {
        let rows: Vec<DepartmentRow> = sqlx::query_as(
            "SELECT id, company_id, code, name, description, status, created_at FROM departments WHERE company_id = ? AND status = 'active' ORDER BY code, name"
        )
        .bind(company_id)
        .fetch_all(self.pool)
        .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Lista departamentos de uma empresa restrita à instalação autenticada.
    pub async fn list_by_company_in_installation(
        &self,
        company_id: &str,
        installation_id: &str,
    ) -> Result<Vec<Department>> {
        let rows: Vec<DepartmentRow> = sqlx::query_as(
            "SELECT d.id, d.company_id, d.code, d.name, d.description, d.status, d.created_at \
             FROM departments d JOIN companies c ON d.company_id = c.id \
             WHERE d.company_id = ? AND c.installation_id = ? \
               AND d.status = 'active' AND c.status = 'active' \
             ORDER BY d.code, d.name",
        )
        .bind(company_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Verifica se departamento pertence à empresa
    pub(crate) async fn belongs_to_company(
        &self,
        department_id: &str,
        company_id: &str,
    ) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM departments WHERE id = ? AND company_id = ? AND status = 'active'"
        )
        .bind(department_id)
        .bind(company_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }

    /// Verifica se departamento existe
    pub(crate) async fn exists(&self, department_id: &str) -> Result<bool> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM departments WHERE id = ?")
            .bind(department_id)
            .fetch_one(self.pool)
            .await?;

        Ok(count > 0)
    }

    /// Atualiza o nome do departamento
    pub(crate) async fn update_name(&self, department_id: &str, new_name: &str) -> Result<()> {
        sqlx::query("UPDATE departments SET name = ? WHERE id = ?")
            .bind(new_name)
            .bind(department_id)
            .execute(self.pool)
            .await?;

        Ok(())
    }

    /// Atualiza a descrição do departamento
    pub(crate) async fn update_description(
        &self,
        department_id: &str,
        new_description: Option<&str>,
    ) -> Result<()> {
        sqlx::query("UPDATE departments SET description = ? WHERE id = ?")
            .bind(new_description)
            .bind(department_id)
            .execute(self.pool)
            .await?;

        Ok(())
    }

    /// Arquiva um departamento
    pub(crate) async fn archive(&self, department_id: &str) -> Result<()> {
        sqlx::query("UPDATE departments SET status = 'inactive' WHERE id = ?")
            .bind(department_id)
            .execute(self.pool)
            .await?;

        Ok(())
    }

    /// Verifica se departamento pode ser arquivado (sem cargos ativos)
    pub(crate) async fn can_archive(&self, department_id: &str) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM positions WHERE department_id = ? AND status = 'active'",
        )
        .bind(department_id)
        .fetch_one(self.pool)
        .await?;

        Ok(count == 0)
    }

    /// Atualiza o nome do departamento com escopo aplicado atomicamente no SQL.
    pub(crate) async fn update_name_with_scope(
        &self,
        department_id: &str,
        installation_id: &str,
        new_name: &str,
    ) -> Result<()> {
        let result = sqlx::query(
            r#"
            UPDATE departments
            SET name = ?
            WHERE id = ?
              AND status = 'active'
              AND EXISTS (
                  SELECT 1
                  FROM companies c
                  WHERE c.id = departments.company_id
                    AND c.installation_id = ?
                    AND c.status = 'active'
              )
            "#,
        )
        .bind(new_name)
        .bind(department_id)
        .bind(installation_id)
        .execute(self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "Department not found or doesn't belong to installation".to_string(),
            )
            .into());
        }
        Ok(())
    }

    /// Atualiza a descrição do departamento com escopo aplicado atomicamente no SQL.
    pub(crate) async fn update_description_with_scope(
        &self,
        department_id: &str,
        installation_id: &str,
        new_description: Option<&str>,
    ) -> Result<()> {
        let result = sqlx::query(
            r#"
            UPDATE departments
            SET description = ?
            WHERE id = ?
              AND status = 'active'
              AND EXISTS (
                  SELECT 1
                  FROM companies c
                  WHERE c.id = departments.company_id
                    AND c.installation_id = ?
                    AND c.status = 'active'
              )
            "#,
        )
        .bind(new_description)
        .bind(department_id)
        .bind(installation_id)
        .execute(self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "Department not found or doesn't belong to installation".to_string(),
            )
            .into());
        }
        Ok(())
    }

    /// Arquiva um departamento com escopo aplicado atomicamente no SQL.
    pub(crate) async fn archive_with_scope(
        &self,
        department_id: &str,
        installation_id: &str,
    ) -> Result<()> {
        let result = sqlx::query(
            r#"
            UPDATE departments
            SET status = 'inactive'
            WHERE id = ?
              AND status = 'active'
              AND NOT EXISTS (
                  SELECT 1
                  FROM positions p
                  WHERE p.department_id = departments.id
                    AND p.status = 'active'
              )
              AND EXISTS (
                  SELECT 1
                  FROM companies c
                  WHERE c.id = departments.company_id
                    AND c.installation_id = ?
                    AND c.status = 'active'
              )
            "#,
        )
        .bind(department_id)
        .bind(installation_id)
        .execute(self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "Department not found or doesn't belong to installation".to_string(),
            )
            .into());
        }
        Ok(())
    }

    /// Cria departamento com autoria verificada pelo serviço de aplicação.
    pub(crate) async fn create_as_owner(
        &self,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        code: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<Department> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        let id = Uuid::new_v4().to_string();

        let result = sqlx::query(
            r#"
            INSERT INTO departments (id, company_id, code, name, description, status, created_at)
            SELECT ?, c.id, ?, ?, ?, 'active', datetime('now')
            FROM companies c
            WHERE c.id = ? AND c.installation_id = ? AND c.status = 'active'
            "#,
        )
        .bind(&id)
        .bind(code)
        .bind(name)
        .bind(description)
        .bind(company_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() != 1 {
            return Err(TinaError::Unauthorized(
                "empresa indisponível ou fora da instalação".into(),
            ));
        }

        let row: DepartmentRow = sqlx::query_as(
            "SELECT id, company_id, code, name, description, status, created_at FROM departments WHERE id = ?",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        commit_owner_write(tx, installation_id).await?;
        Ok(row.into())
    }

    /// Atualiza o nome do departamento com autoria no mesmo commit.
    pub(crate) async fn update_name_as_owner(
        &self,
        department_id: &str,
        installation_id: &str,
        owner_id: &str,
        new_name: &str,
    ) -> Result<()> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        let result = sqlx::query(
            r#"
            UPDATE departments
            SET name = ?
            WHERE id = ?
              AND status = 'active'
              AND EXISTS (
                  SELECT 1
                  FROM companies c
                  WHERE c.id = departments.company_id
                    AND c.installation_id = ?
                    AND c.status = 'active'
              )
            "#,
        )
        .bind(new_name)
        .bind(department_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            return Err(TinaError::Unauthorized(
                "departamento fora da instalação".into(),
            ));
        }
        commit_owner_write(tx, installation_id).await
    }

    /// Atualiza nome e descrição do departamento em uma única transação atômica.
    pub(crate) async fn update_details_as_owner(
        &self,
        department_id: &str,
        installation_id: &str,
        owner_id: &str,
        new_name: &str,
        new_description: Option<&str>,
    ) -> Result<()> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        let result = sqlx::query(
            r#"
            UPDATE departments
            SET name = ?, description = ?
            WHERE id = ?
              AND status = 'active'
              AND EXISTS (
                  SELECT 1
                  FROM companies c
                  WHERE c.id = departments.company_id
                    AND c.installation_id = ?
                    AND c.status = 'active'
              )
            "#,
        )
        .bind(new_name)
        .bind(new_description)
        .bind(department_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            return Err(TinaError::Unauthorized(
                "departamento fora da instalação".into(),
            ));
        }
        commit_owner_write(tx, installation_id).await
    }

    /// Arquiva um departamento com autoria e verificação de restrições.
    pub(crate) async fn archive_as_owner(
        &self,
        department_id: &str,
        installation_id: &str,
        owner_id: &str,
    ) -> Result<()> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        let result = sqlx::query(
            r#"
            UPDATE departments
            SET status = 'inactive'
            WHERE id = ?
              AND status = 'active'
              AND NOT EXISTS (
                  SELECT 1
                  FROM positions p
                  WHERE p.department_id = departments.id
                    AND p.status = 'active'
              )
              AND EXISTS (
                  SELECT 1
                  FROM companies c
                  WHERE c.id = departments.company_id
                    AND c.installation_id = ?
                    AND c.status = 'active'
              )
            "#,
        )
        .bind(department_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            return Err(TinaError::Other(
                "departamento indisponível ou com cargos ativos".into(),
            ));
        }
        commit_owner_write(tx, installation_id).await
    }

    /// Atualiza a descrição do departamento com autoria transacional
    pub(crate) async fn update_description_as_owner(
        &self,
        department_id: &str,
        installation_id: &str,
        owner_id: &str,
        new_description: Option<&str>,
    ) -> Result<()> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        let result = sqlx::query(
            r#"
            UPDATE departments
            SET description = ?
            WHERE id = ?
              AND status = 'active'
              AND EXISTS (
                  SELECT 1
                  FROM companies c
                  WHERE c.id = departments.company_id
                    AND c.installation_id = ?
                    AND c.status = 'active'
              )
            "#,
        )
        .bind(new_description)
        .bind(department_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            return Err(TinaError::Unauthorized(
                "departamento fora da instalação".into(),
            ));
        }
        commit_owner_write(tx, installation_id).await
    }
}
