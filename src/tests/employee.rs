//! Testes de integração para cadastro e ciclo de vida de funcionários IA
//!
//! Executar com: cargo test employee_tests

use crate::infra::{
    CompanyRepository, DepartmentRepository, EmployeeRepository, InstallationRepository,
    PositionRepository,
};
use crate::Database;
use sqlx;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Helper para criar banco de teste único para cada teste
async fn setup_test_db(test_name: &str) -> (Database, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();

    let path =
        std::env::temp_dir().join(format!("tina-employee-test-{}-{}.db", test_name, timestamp));
    let path_str = path.to_string_lossy().to_string();

    let db = Database::open(Path::new(&path))
        .await
        .expect("Failed to create test database");

    (db, path_str)
}

/// Helper para limpar banco de teste
fn cleanup_test_db(path: &String) {
    let _ = std::fs::remove_file(path);
}

/// Aplica o conteúdo de um arquivo de migration em um pool SQLite.
///
/// Usado para simular a atualização de uma instalação existente: o schema
/// antigo é criado primeiro e a migration seguinte é aplicada sobre ele.
async fn apply_migration_sql(pool: &sqlx::SqlitePool, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .expect("Failed to apply migration SQL");
}

/// Cria instalação, empresa, departamento e cargo para uso nos testes.
/// Retorna (installation_id, company_id, department_id, position_id).
async fn setup_organization(db: &crate::Database) -> (String, String, String, String) {
    let repo = InstallationRepository::new(db.pool());
    let installation = repo
        .create("Employee Test Installation", "owner-employee-test")
        .await
        .expect("Failed to create installation");

    let company_repo = CompanyRepository::new(db.pool());
    let company = company_repo
        .create(&installation.id, "Empresa Teste Employee")
        .await
        .expect("Failed to create company");

    let dept_repo = DepartmentRepository::new(db.pool());
    let dept = dept_repo
        .create(&company.id, "DEPT-EMP", "Departamento Employee", None)
        .await
        .expect("Failed to create department");

    let pos_repo = PositionRepository::new(db.pool());
    let position = pos_repo
        .create(&dept.id, "Cargo Employee", 2, 500, None)
        .await
        .expect("Failed to create position");

    (installation.id, company.id, dept.id, position.id)
}

#[tokio::test]
async fn test_employee_create() {
    let test_name = "employee_create";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(
            &position_id,
            "Funcionário Teste",
            Some("Responsável por sistemas"),
            None,
        )
        .await
        .expect("Failed to create employee");

    assert_eq!(employee.name, "Funcionário Teste");
    assert_eq!(employee.position_id, position_id);
    assert!(employee.is_active());
    assert!(employee.deactivated_at().is_none());
    assert!(!employee.id.is_empty());

    // Validar pertencimento à empresa
    assert!(employee_repo
        .belongs_to_company(&employee.id, &company_id)
        .await
        .expect("Failed to check company membership"));

    // Validar que o cargo pertence ao departamento da empresa
    assert!(employee_repo
        .position_exists_and_active(&position_id)
        .await
        .expect("Query failed"));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_get() {
    let test_name = "employee_get";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, _company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Consulta", None, None)
        .await
        .expect("Failed to create employee");

    let found = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find employee");

    assert_eq!(found.id, employee.id);
    assert_eq!(found.name, "Funcionário Consulta");
    assert!(found.is_active());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_list_by_company() {
    let test_name = "employee_list_company";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());

    // Criar dois funcionários na mesma empresa
    employee_repo
        .create(&position_id, "Funcionário A", None, None)
        .await
        .expect("Failed to create employee A");
    employee_repo
        .create(&position_id, "Funcionário B", None, None)
        .await
        .expect("Failed to create employee B");

    let employees = employee_repo
        .list_by_company(&company_id, false)
        .await
        .expect("Failed to list employees by company");

    assert_eq!(employees.len(), 2);
    assert!(employees.iter().all(|e| e.is_active()));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_list_by_department() {
    let test_name = "employee_list_department";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());

    employee_repo
        .create(&position_id, "Funcionário Dept", None, None)
        .await
        .expect("Failed to create employee");

    let employees = employee_repo
        .list_by_department(&dept_id, false)
        .await
        .expect("Failed to list employees by department");

    assert_eq!(employees.len(), 1);
    assert_eq!(employees[0].name, "Funcionário Dept");

    // Validar que a empresa do departamento está correta
    assert!(employee_repo
        .belongs_to_company(&employees[0].id, &company_id)
        .await
        .expect("Failed to check company membership"));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_update_info() {
    let test_name = "employee_update";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Nome Original", Some("Resp original"), None)
        .await
        .expect("Failed to create employee");

    employee_repo
        .update_info(
            &employee.id,
            &company_id,
            "Nome Atualizado",
            Some("Resp atualizada"),
        )
        .await
        .expect("Failed to update employee");

    let updated = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find updated employee");

    assert_eq!(updated.name, "Nome Atualizado");
    assert_eq!(updated.responsibilities(), Some("Resp atualizada"));
    // updated_at deve ter mudado (ou pelo menos não ser vazio)
    assert!(!updated.updated_at.is_empty());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_update_responsibilities() {
    let test_name = "employee_update_resp";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Resp", None, None)
        .await
        .expect("Failed to create employee");

    employee_repo
        .update_responsibilities(&employee.id, &company_id, Some("Novas responsabilidades"))
        .await
        .expect("Failed to update responsibilities");

    let updated = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find updated employee");

    assert_eq!(updated.responsibilities(), Some("Novas responsabilidades"));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_change_position() {
    let test_name = "employee_change_position";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    // Criar um segundo departamento e cargo na mesma empresa
    let dept_repo = DepartmentRepository::new(db.pool());
    let dept2 = dept_repo
        .create(&company_id, "DEPT-EMP-2", "Departamento Employee 2", None)
        .await
        .expect("Failed to create department 2");

    let pos_repo = PositionRepository::new(db.pool());
    let position2 = pos_repo
        .create(&dept2.id, "Cargo Employee 2", 3, 600, None)
        .await
        .expect("Failed to create position 2");

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Mudança", None, None)
        .await
        .expect("Failed to create employee");

    // Alterar para o novo cargo (mesma empresa)
    employee_repo
        .change_position(&employee.id, &company_id, &position2.id)
        .await
        .expect("Failed to change position");

    let updated = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find updated employee");

    assert_eq!(updated.position_id, position2.id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_change_position_rejects_other_company() {
    let test_name = "employee_change_position_reject";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    // Criar uma segunda empresa na mesma instalação
    let repo = InstallationRepository::new(db.pool());
    let installation = repo
        .find_by_id(&_inst_id)
        .await
        .expect("Failed to find installation")
        .expect("Installation not found");

    let company_repo = CompanyRepository::new(db.pool());
    let company_b = company_repo
        .create(&installation.id, "Empresa B")
        .await
        .expect("Failed to create company B");

    let dept_repo = DepartmentRepository::new(db.pool());
    let dept_b = dept_repo
        .create(&company_b.id, "DEPT-B", "Dept B", None)
        .await
        .expect("Failed to create dept B");

    let pos_repo = PositionRepository::new(db.pool());
    let position_b = pos_repo
        .create(&dept_b.id, "Cargo B", 1, 100, None)
        .await
        .expect("Failed to create position B");

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário", None, None)
        .await
        .expect("Failed to create employee");

    // Tentar alterar para cargo de outra empresa - deve falhar
    let result = employee_repo
        .change_position(&employee.id, &company_id, &position_b.id)
        .await;

    assert!(
        result.is_err(),
        "Should reject position from another company"
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_assign_supervisor() {
    let test_name = "employee_supervisor";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());

    // Criar supervisor
    let supervisor = employee_repo
        .create(&position_id, "Supervisor", None, None)
        .await
        .expect("Failed to create supervisor");

    // Criar funcionário subordinado
    let employee = employee_repo
        .create(&position_id, "Subordinado", None, None)
        .await
        .expect("Failed to create employee");

    // Associar superior
    employee_repo
        .assign_supervisor(&employee.id, &company_id, Some(&supervisor.id))
        .await
        .expect("Failed to assign supervisor");

    let updated = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find updated employee");

    assert_eq!(updated.supervisor_id(), Some(supervisor.id.as_str()));

    // Listar subordinados do supervisor
    let subordinates = employee_repo
        .list_subordinates(&supervisor.id)
        .await
        .expect("Failed to list subordinates");

    assert_eq!(subordinates.len(), 1);
    assert_eq!(subordinates[0].id, employee.id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_assign_self_supervisor_rejected() {
    let test_name = "employee_self_supervisor";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário", None, None)
        .await
        .expect("Failed to create employee");

    // Tentar auto-atribuir como supervisor - deve falhar
    let result = employee_repo
        .assign_supervisor(&employee.id, &company_id, Some(&employee.id))
        .await;

    assert!(result.is_err(), "Should reject self as supervisor");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_deactivate_and_reactivate() {
    let test_name = "employee_deactivate";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Desativar", None, None)
        .await
        .expect("Failed to create employee");

    assert!(employee.is_active());
    assert!(employee.deactivated_at().is_none());

    // Desativar
    employee_repo
        .deactivate(&employee.id, &company_id)
        .await
        .expect("Failed to deactivate employee");

    let deactivated = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find deactivated employee");

    assert!(!deactivated.is_active());
    assert!(deactivated.deactivated_at().is_some());
    assert!(!deactivated.deactivated_at().unwrap().is_empty());

    // Reativar
    employee_repo
        .reactivate(&employee.id, &company_id)
        .await
        .expect("Failed to reactivate employee");

    let reactivated = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find reactivated employee");

    assert!(reactivated.is_active());
    assert!(reactivated.deactivated_at().is_none());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_deactivate_already_inactive_rejected() {
    let test_name = "employee_deactivate_twice";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário", None, None)
        .await
        .expect("Failed to create employee");

    employee_repo
        .deactivate(&employee.id, &company_id)
        .await
        .expect("Failed to deactivate employee");

    // Tentar desativar novamente - deve falhar
    let result = employee_repo.deactivate(&employee.id, &company_id).await;
    assert!(
        result.is_err(),
        "Should reject deactivating already inactive employee"
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_reactivate_already_active_rejected() {
    let test_name = "employee_reactivate_twice";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário", None, None)
        .await
        .expect("Failed to create employee");

    // Tentar reativar já ativo - deve falhar
    let result = employee_repo.reactivate(&employee.id, &company_id).await;
    assert!(
        result.is_err(),
        "Should reject reactivating already active employee"
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_persistence_after_restart() {
    let test_name = "employee_persistence";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Persistente", Some("Resp"), None)
        .await
        .expect("Failed to create employee");

    // Simular reinicialização: fechar e reabrir o banco
    drop(db);

    let db2 = Database::open(Path::new(&path))
        .await
        .expect("Failed to reopen database");

    let employee_repo2 = EmployeeRepository::new(db2.pool());
    let found = employee_repo2
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find employee after restart");

    assert_eq!(found.id, employee.id);
    assert_eq!(found.name, "Funcionário Persistente");
    assert_eq!(found.responsibilities(), Some("Resp"));
    assert!(found.is_active());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_valid_association_company_department_position() {
    let test_name = "employee_valid_assoc";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Válido", None, None)
        .await
        .expect("Failed to create employee");

    // Validar cadeia completa: funcionário → cargo → departamento → empresa
    assert!(employee_repo
        .belongs_to_company(&employee.id, &company_id)
        .await
        .expect("Query failed"));

    // Validar que o cargo pertence ao departamento
    assert!(employee_repo
        .department_exists_and_active(&dept_id)
        .await
        .expect("Query failed"));

    // Validar que o cargo está ativo
    assert!(employee_repo
        .position_exists_and_active(&position_id)
        .await
        .expect("Query failed"));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_reject_invalid_position() {
    let test_name = "employee_reject_invalid_position";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, _company_id, _dept_id, _position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());

    // Tentar criar funcionário com position_id inexistente - deve falhar
    let result = employee_repo
        .create("position-inexistente", "Funcionário", None, None)
        .await;
    assert!(result.is_err(), "Should reject invalid position_id");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_isolation_between_companies() {
    let test_name = "employee_isolation_company";
    let (db, path) = setup_test_db(test_name).await;

    let repo = InstallationRepository::new(db.pool());
    let installation = repo
        .create("Isolation Company Installation", "owner-iso-company")
        .await
        .expect("Failed to create installation");

    let company_repo = CompanyRepository::new(db.pool());
    let company_a = company_repo
        .create(&installation.id, "Empresa A")
        .await
        .expect("Failed to create company A");
    let company_b = company_repo
        .create(&installation.id, "Empresa B")
        .await
        .expect("Failed to create company B");

    let dept_repo = DepartmentRepository::new(db.pool());
    let dept_a = dept_repo
        .create(&company_a.id, "DEPT-A", "Dept A", None)
        .await
        .expect("Failed to create dept A");
    let dept_b = dept_repo
        .create(&company_b.id, "DEPT-B", "Dept B", None)
        .await
        .expect("Failed to create dept B");

    let pos_repo = PositionRepository::new(db.pool());
    let position_a = pos_repo
        .create(&dept_a.id, "Cargo A", 1, 100, None)
        .await
        .expect("Failed to create position A");
    let position_b = pos_repo
        .create(&dept_b.id, "Cargo B", 1, 200, None)
        .await
        .expect("Failed to create position B");

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee_a = employee_repo
        .create(&position_a.id, "Funcionário A", None, None)
        .await
        .expect("Failed to create employee A");
    let employee_b = employee_repo
        .create(&position_b.id, "Funcionário B", None, None)
        .await
        .expect("Failed to create employee B");

    // Funcionário A pertence à empresa A, não à B
    assert!(employee_repo
        .belongs_to_company(&employee_a.id, &company_a.id)
        .await
        .expect("Query failed"));
    assert!(!employee_repo
        .belongs_to_company(&employee_a.id, &company_b.id)
        .await
        .expect("Query failed"));

    // Funcionário B pertence à empresa B, não à A
    assert!(employee_repo
        .belongs_to_company(&employee_b.id, &company_b.id)
        .await
        .expect("Query failed"));
    assert!(!employee_repo
        .belongs_to_company(&employee_b.id, &company_a.id)
        .await
        .expect("Query failed"));

    // Listar por empresa - isolamento
    let employees_a = employee_repo
        .list_by_company(&company_a.id, false)
        .await
        .expect("Failed to list employees A");
    assert_eq!(employees_a.len(), 1);
    assert_eq!(employees_a[0].id, employee_a.id);

    let employees_b = employee_repo
        .list_by_company(&company_b.id, false)
        .await
        .expect("Failed to list employees B");
    assert_eq!(employees_b.len(), 1);
    assert_eq!(employees_b[0].id, employee_b.id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_isolation_between_installations() {
    let test_name = "employee_isolation_installation";
    let (db, path) = setup_test_db(test_name).await;

    let repo = InstallationRepository::new(db.pool());
    let inst1 = repo
        .create("Installation 1", "owner-1")
        .await
        .expect("Failed inst 1");
    let inst2 = repo
        .create("Installation 2", "owner-2")
        .await
        .expect("Failed inst 2");

    let company_repo = CompanyRepository::new(db.pool());
    let comp1 = company_repo
        .create(&inst1.id, "Empresa 1")
        .await
        .expect("Failed comp 1");
    let comp2 = company_repo
        .create(&inst2.id, "Empresa 2")
        .await
        .expect("Failed comp 2");

    let dept_repo = DepartmentRepository::new(db.pool());
    let dept1 = dept_repo
        .create(&comp1.id, "DEPT-1", "Dept 1", None)
        .await
        .expect("Failed dept 1");
    let dept2 = dept_repo
        .create(&comp2.id, "DEPT-2", "Dept 2", None)
        .await
        .expect("Failed dept 2");

    let pos_repo = PositionRepository::new(db.pool());
    let pos1 = pos_repo
        .create(&dept1.id, "Cargo 1", 1, 100, None)
        .await
        .expect("Failed pos 1");
    let pos2 = pos_repo
        .create(&dept2.id, "Cargo 2", 1, 200, None)
        .await
        .expect("Failed pos 2");

    let employee_repo = EmployeeRepository::new(db.pool());
    let emp1 = employee_repo
        .create(&pos1.id, "Funcionário 1", None, None)
        .await
        .expect("Failed emp 1");
    let emp2 = employee_repo
        .create(&pos2.id, "Funcionário 2", None, None)
        .await
        .expect("Failed emp 2");

    // Funcionário 1 pertence à instalação 1, não à 2
    assert!(employee_repo
        .belongs_to_installation(&emp1.id, &inst1.id)
        .await
        .expect("Query failed"));
    assert!(!employee_repo
        .belongs_to_installation(&emp1.id, &inst2.id)
        .await
        .expect("Query failed"));

    // Funcionário 2 pertence à instalação 2, não à 1
    assert!(employee_repo
        .belongs_to_installation(&emp2.id, &inst2.id)
        .await
        .expect("Query failed"));
    assert!(!employee_repo
        .belongs_to_installation(&emp2.id, &inst1.id)
        .await
        .expect("Query failed"));

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_referential_integrity_inactive_position() {
    let test_name = "employee_integrity_inactive_pos";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, _position_id) = setup_organization(&db).await;

    let pos_repo = PositionRepository::new(db.pool());

    // Criar um cargo e depois inativá-lo (via update direto no banco para teste de integridade)
    let position = pos_repo
        .create(&dept_id, "Cargo Inativo", 1, 100, None)
        .await
        .expect("Failed to create position");

    // Inativar o cargo diretamente via SQL (simulando archive)
    sqlx::query("UPDATE positions SET status = 'inactive' WHERE id = ?")
        .bind(&position.id)
        .execute(db.pool())
        .await
        .expect("Failed to deactivate position");

    let employee_repo = EmployeeRepository::new(db.pool());

    // Criar funcionário com cargo inativo - deve ser possível no nível do repositório
    // (o comando Tauri fará a validação de cargo ativo)
    let employee = employee_repo
        .create(&position.id, "Funcionário Cargo Inativo", None, None)
        .await
        .expect("Failed to create employee");

    // Mas listar por departamento não deve incluir funcionários com cargo inativo
    let active_employees = employee_repo
        .list_by_department(&dept_id, false)
        .await
        .expect("Failed to list active employees");

    assert!(
        active_employees.iter().all(|e| e.id != employee.id),
        "Employee with inactive position should not appear in active list"
    );

    // Mas deve aparecer quando incluir inativos
    let all_employees = employee_repo
        .list_by_department(&dept_id, true)
        .await
        .expect("Failed to list all employees");

    assert!(
        all_employees.iter().any(|e| e.id == employee.id),
        "Employee should appear when including inactives"
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_deactivated_not_in_active_list() {
    let test_name = "employee_deactivated_list";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Desativo", None, None)
        .await
        .expect("Failed to create employee");

    // Listar ativos - deve conter o funcionário
    let active = employee_repo
        .list_by_company(&company_id, false)
        .await
        .expect("Failed to list active");
    assert_eq!(active.len(), 1);

    // Desativar
    employee_repo
        .deactivate(&employee.id, &company_id)
        .await
        .expect("Failed to deactivate");

    // Listar ativos - não deve conter o funcionário
    let active_after = employee_repo
        .list_by_company(&company_id, false)
        .await
        .expect("Failed to list active after");
    assert_eq!(active_after.len(), 0);

    // Listar todos (incluindo inativos) - deve conter o funcionário
    let all = employee_repo
        .list_by_company(&company_id, true)
        .await
        .expect("Failed to list all");
    assert_eq!(all.len(), 1);
    assert!(!all[0].is_active());

    cleanup_test_db(&path);
}

// ============================================================================
// TESTES DE REGRESSÃO — Sincronização de status e is_active
// ============================================================================

/// Regressão: a migration 004, aplicada sobre um banco que só tinha as
/// migrations 001–003, preserva o estado de funcionários legados — quem
/// tinha `is_active = 0` continua inativo e não aparece em `active_employees`.
#[tokio::test]
async fn test_migration_004_backfills_legacy_inactive_employee() {
    let test_name = "employee_legacy_migration";
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("tina-employee-test-{}-{}.db", test_name, timestamp));
    let path_str = path.to_string_lossy().to_string();

    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("Failed to open test database");

    // Schema anterior à migration 004: 001 + 002 + 003.
    apply_migration_sql(&pool, include_str!("../../migration/001_initial.sql")).await;
    apply_migration_sql(
        &pool,
        include_str!("../../migration/002_employee_deactivated_at.sql"),
    )
    .await;
    apply_migration_sql(
        &pool,
        include_str!("../../migration/003_employee_status_column.sql"),
    )
    .await;

    // Cadeia organizacional mínima.
    for statement in [
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES ('inst-legacy', 'Legacy', '/tmp/legacy', '0.1.0', 'owner-legacy')",
        "INSERT INTO companies (id, installation_id, name) \
         VALUES ('comp-legacy', 'inst-legacy', 'Empresa Legacy')",
        "INSERT INTO departments (id, company_id, name, code) \
         VALUES ('dept-legacy', 'comp-legacy', 'Dept Legacy', 'DEPT-LEGACY')",
        "INSERT INTO positions (id, department_id, name) \
         VALUES ('pos-legacy', 'dept-legacy', 'Cargo Legacy')",
    ] {
        sqlx::query(statement)
            .execute(&pool)
            .await
            .expect("Failed to seed organizational chain");
    }

    // Funcionários legados: a migration 003 deixou status = 'active' em todos,
    // mas um deles já estava desativado via is_active = 0.
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, is_active) \
         VALUES ('legacy-inactive', 'pos-legacy', 'Legado Inativo', 'nvidia/nemotron-3.5-bolt-e4b', 0)",
    )
    .execute(&pool)
    .await
    .expect("Failed to insert inactive legacy employee");
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, is_active) \
         VALUES ('legacy-active', 'pos-legacy', 'Legado Ativo', 'nvidia/nemotron-3.5-bolt-e4b', 1)",
    )
    .execute(&pool)
    .await
    .expect("Failed to insert active legacy employee");

    apply_migration_sql(
        &pool,
        include_str!("../../migration/004_employee_status_sync.sql"),
    )
    .await;

    // As duas colunas permanecem consistentes e o legado inativo continua inativo.
    let legacy_inactive: (String, i64) =
        sqlx::query_as("SELECT status, is_active FROM employees WHERE id = 'legacy-inactive'")
            .fetch_one(&pool)
            .await
            .expect("Failed to fetch legacy inactive employee");
    assert_eq!(
        legacy_inactive,
        ("inactive".to_string(), 0),
        "Legacy employee with is_active=0 must stay inactive after migration 004"
    );

    let legacy_active: (String, i64) =
        sqlx::query_as("SELECT status, is_active FROM employees WHERE id = 'legacy-active'")
            .fetch_one(&pool)
            .await
            .expect("Failed to fetch legacy active employee");
    assert_eq!(
        legacy_active,
        ("active".to_string(), 1),
        "Legacy employee with is_active=1 must stay active after migration 004"
    );

    // A view reflete o estado atual.
    let in_view: Option<String> =
        sqlx::query_scalar("SELECT id FROM active_employees WHERE id = 'legacy-inactive'")
            .fetch_optional(&pool)
            .await
            .expect("Failed to query active_employees view");
    assert!(
        in_view.is_none(),
        "Legacy inactive employee must not appear in active_employees"
    );

    // O repositório também enxerga o legado como inativo.
    let employee_repo = EmployeeRepository::new(&pool);
    let found = employee_repo
        .find_by_id("legacy-inactive")
        .await
        .expect("Failed to find legacy employee");
    assert!(
        !found.is_active(),
        "Repository must expose legacy employee as inactive"
    );

    pool.close().await;
    cleanup_test_db(&path_str);
}

/// Regressão: funcionário desativado não aparece na view active_employees.
#[tokio::test]
async fn test_employee_deactivated_not_in_active_employees_view() {
    let test_name = "employee_deactivated_view";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário View", None, None)
        .await
        .expect("Failed to create employee");

    // Aparece na view antes de desativar
    let before: Option<String> = sqlx::query_scalar("SELECT id FROM active_employees WHERE id = ?")
        .bind(&employee.id)
        .fetch_optional(db.pool())
        .await
        .expect("Failed to query active_employees view");
    assert!(
        before.is_some(),
        "Employee must appear in active_employees before deactivation"
    );

    // Desativar
    employee_repo
        .deactivate(&employee.id, &company_id)
        .await
        .expect("Failed to deactivate employee");

    // Não aparece mais na view após desativar
    let after: Option<String> = sqlx::query_scalar("SELECT id FROM active_employees WHERE id = ?")
        .bind(&employee.id)
        .fetch_optional(db.pool())
        .await
        .expect("Failed to query active_employees view");
    assert!(
        after.is_none(),
        "Deactivated employee must not appear in active_employees view"
    );

    // Verificar consistência das duas colunas no banco
    let row: (String, i64, Option<String>) =
        sqlx::query_as("SELECT status, is_active, deactivated_at FROM employees WHERE id = ?")
            .bind(&employee.id)
            .fetch_one(db.pool())
            .await
            .expect("Failed to fetch employee row");
    assert_eq!(row.0, "inactive", "status must be inactive");
    assert_eq!(row.1, 0, "is_active must be 0");
    assert!(row.2.is_some(), "deactivated_at must be set");

    cleanup_test_db(&path);
}

/// Regressão: funcionário desativado não pode ser atribuído como superior.
#[tokio::test]
async fn test_employee_deactivated_cannot_be_supervisor() {
    let test_name = "employee_deactivated_supervisor";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());

    // Criar supervisor e funcionário subordinado
    let supervisor = employee_repo
        .create(&position_id, "Supervisor", None, None)
        .await
        .expect("Failed to create supervisor");
    let employee = employee_repo
        .create(&position_id, "Subordinado", None, None)
        .await
        .expect("Failed to create employee");

    // Desativar o supervisor
    employee_repo
        .deactivate(&supervisor.id, &company_id)
        .await
        .expect("Failed to deactivate supervisor");

    // Tentar atribuir o supervisor desativado como superior do funcionário
    let result = employee_repo
        .assign_supervisor(&employee.id, &company_id, Some(&supervisor.id))
        .await;

    assert!(
        result.is_err(),
        "Deactivated employee must not be assignable as supervisor"
    );

    // A mesma regra usada pelo comando Tauri rejeita o superior inativo.
    assert!(
        !employee_repo
            .is_active_in_company(&supervisor.id, &company_id)
            .await
            .expect("Failed to check active supervisor"),
        "Inactive employee must not be considered an active supervisor"
    );

    cleanup_test_db(&path);
}

/// Regressão: funcionário reativado volta a aparecer nas listagens de ativos.
#[tokio::test]
async fn test_employee_reactivated_appears_in_active_list() {
    let test_name = "employee_reactivated_active";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Reativar", None, None)
        .await
        .expect("Failed to create employee");

    // Desativar
    employee_repo
        .deactivate(&employee.id, &company_id)
        .await
        .expect("Failed to deactivate employee");

    let inactive = employee_repo
        .list_by_company(&company_id, false)
        .await
        .expect("Failed to list active after deactivate");
    assert_eq!(
        inactive.len(),
        0,
        "Deactivated employee must not be in active list"
    );

    // Reativar
    employee_repo
        .reactivate(&employee.id, &company_id)
        .await
        .expect("Failed to reactivate employee");

    // Volta a aparecer na listagem de ativos
    let active = employee_repo
        .list_by_company(&company_id, false)
        .await
        .expect("Failed to list active after reactivate");
    assert_eq!(
        active.len(),
        1,
        "Reactivated employee must appear in active list"
    );
    assert_eq!(active[0].id, employee.id);

    // Verificar consistência das duas colunas
    let found = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find reactivated employee");
    assert!(found.is_active(), "Reactivated employee must be active");

    cleanup_test_db(&path);
}

/// Regressão: as colunas status e is_active permanecem consistentes
/// após operações de criação, desativação e reativação.
#[tokio::test]
async fn test_employee_status_is_active_consistency() {
    let test_name = "employee_status_consistency";
    let (db, path) = setup_test_db(test_name).await;

    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário Consistência", None, None)
        .await
        .expect("Failed to create employee");

    // Após criação: status = 'active', is_active = 1
    let row: (String, i64) = sqlx::query_as("SELECT status, is_active FROM employees WHERE id = ?")
        .bind(&employee.id)
        .fetch_one(db.pool())
        .await
        .expect("Failed to fetch employee row");
    assert_eq!(row.0, "active", "status must be active after creation");
    assert_eq!(row.1, 1, "is_active must be 1 after creation");

    // Após desativação: status = 'inactive', is_active = 0
    employee_repo
        .deactivate(&employee.id, &company_id)
        .await
        .expect("Failed to deactivate employee");

    let row: (String, i64) = sqlx::query_as("SELECT status, is_active FROM employees WHERE id = ?")
        .bind(&employee.id)
        .fetch_one(db.pool())
        .await
        .expect("Failed to fetch employee row");
    assert_eq!(
        row.0, "inactive",
        "status must be inactive after deactivation"
    );
    assert_eq!(row.1, 0, "is_active must be 0 after deactivation");

    // Após reativação: status = 'active', is_active = 1
    employee_repo
        .reactivate(&employee.id, &company_id)
        .await
        .expect("Failed to reactivate employee");

    let row: (String, i64) = sqlx::query_as("SELECT status, is_active FROM employees WHERE id = ?")
        .bind(&employee.id)
        .fetch_one(db.pool())
        .await
        .expect("Failed to fetch employee row");
    assert_eq!(row.0, "active", "status must be active after reactivation");
    assert_eq!(row.1, 1, "is_active must be 1 after reactivation");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn employee_directory_is_scoped_and_includes_inactive() {
    let (db, path) = setup_test_db("directory").await;
    let (installation, company, department, position) = setup_organization(&db).await;
    let repo = EmployeeRepository::new(db.pool());
    let employee = repo
        .create(&position, "Pessoa local", Some("Responsabilidade"), None)
        .await
        .unwrap();
    sqlx::query("UPDATE employees SET status = 'inactive', is_active = 0, deactivated_at = datetime('now') WHERE id = ?")
        .bind(&employee.id)
        .execute(db.pool())
        .await
        .unwrap();
    let other = InstallationRepository::new(db.pool())
        .create("Outra instalação", "other-directory-owner")
        .await
        .unwrap();
    let other_company = CompanyRepository::new(db.pool())
        .create(&other.id, "Outra empresa")
        .await
        .unwrap();
    let other_department = DepartmentRepository::new(db.pool())
        .create(&other_company.id, "DIR", "Outro departamento", None)
        .await
        .unwrap();
    let other_position = PositionRepository::new(db.pool())
        .create(&other_department.id, "Outro cargo", 1, 1, None)
        .await
        .unwrap();
    repo.create(&other_position.id, "Pessoa externa", None, None)
        .await
        .unwrap();

    let rows = repo.list_directory(&installation).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, employee.id);
    assert_eq!(rows[0].company_id, company);
    assert_eq!(rows[0].department_id, department);
    assert_eq!(rows[0].position_id, position);
    assert!(!rows[0].active);
    assert_eq!(
        rows[0].responsibilities.as_deref(),
        Some("Responsabilidade")
    );
    db.pool().close().await;
    cleanup_test_db(&path);
}

#[tokio::test]
async fn employee_directory_requires_owner_session() {
    let path = std::env::temp_dir().join(format!("tina-directory-{}.db", uuid::Uuid::new_v4()));
    let app = crate::TinaApp::initialize_at(&path, "directory-install", "directory-owner")
        .await
        .unwrap();
    assert!(app.owner_employee_directory().await.is_err());
    drop(app);
    let _ = std::fs::remove_file(path);
}
#[tokio::test]
async fn test_employee_permanent_identity() {
    let (db, path) = setup_test_db("permanent_identity").await;
    let (installation_id, company_id, department_id, position_id) = setup_organization(&db).await;
    let repo = EmployeeRepository::new(db.pool());
    let employee = repo
        .create(&position_id, "Original", None, None)
        .await
        .unwrap();
    let matricula = employee.id.clone();

    // A matrícula é distinta da identidade da Tina Central/instalação e do
    // proprietário: funcionário, instalação e dono são identidades separadas.
    let owner_uuid: String =
        sqlx::query_scalar("SELECT owner_uuid FROM installations WHERE id = ?")
            .bind(&installation_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_ne!(matricula, installation_id);
    assert_ne!(matricula, owner_uuid);

    // Renomeação não troca a matrícula.
    repo.update_info(&employee.id, &company_id, "Novo nome", None)
        .await
        .unwrap();
    let renamed = repo.find_by_id(&matricula).await.unwrap();
    assert_eq!(renamed.id, matricula);
    assert_eq!(renamed.name, "Novo nome");

    // Transferência de cargo dentro do mesmo departamento preserva a matrícula.
    let second = PositionRepository::new(db.pool())
        .create(&department_id, "Novo cargo", 2, 500, None)
        .await
        .unwrap();
    repo.change_position(&employee.id, &company_id, &second.id)
        .await
        .unwrap();
    assert_eq!(repo.find_by_id(&matricula).await.unwrap().id, matricula);

    // Transferência entre departamentos da mesma empresa preserva a matrícula.
    let other_department = DepartmentRepository::new(db.pool())
        .create(&company_id, "DEPT-EMP-2", "Departamento Dois", None)
        .await
        .unwrap();
    let transferred_position = PositionRepository::new(db.pool())
        .create(&other_department.id, "Cargo Transferido", 3, 600, None)
        .await
        .unwrap();
    repo.change_position(&employee.id, &company_id, &transferred_position.id)
        .await
        .unwrap();
    let transferred = repo.find_by_id(&matricula).await.unwrap();
    assert_eq!(transferred.id, matricula);
    assert_eq!(transferred.position_id, transferred_position.id);

    // Troca de supervisor preserva a matrícula.
    let supervisor = repo
        .create(&transferred_position.id, "Supervisora", None, None)
        .await
        .unwrap();
    repo.assign_supervisor(&employee.id, &company_id, Some(&supervisor.id))
        .await
        .unwrap();
    assert_eq!(repo.find_by_id(&matricula).await.unwrap().id, matricula);

    // Desligamento é desativação: a identidade continua existindo e a
    // reativação devolve exatamente a mesma matrícula.
    repo.deactivate(&employee.id, &company_id).await.unwrap();
    let deactivated = repo.find_by_id(&matricula).await.unwrap();
    assert_eq!(deactivated.id, matricula);
    assert!(!deactivated.is_active());
    repo.reactivate(&employee.id, &company_id).await.unwrap();
    let reactivated = repo.find_by_id(&matricula).await.unwrap();
    assert_eq!(reactivated.id, matricula);
    assert!(reactivated.is_active());

    // Isolamento entre empresas: operações com a empresa errada falham e não
    // tocam a identidade; funcionário de outra empresa tem matrícula própria.
    let other_company = CompanyRepository::new(db.pool())
        .create(&installation_id, "Outra Empresa Identidade")
        .await
        .unwrap();
    let other_department_b = DepartmentRepository::new(db.pool())
        .create(&other_company.id, "DEPT-EMP-B", "Departamento B", None)
        .await
        .unwrap();
    let other_position = PositionRepository::new(db.pool())
        .create(&other_department_b.id, "Cargo B", 1, 100, None)
        .await
        .unwrap();
    let outsider = repo
        .create(&other_position.id, "Funcionário B", None, None)
        .await
        .unwrap();
    assert_ne!(outsider.id, matricula);

    assert!(repo
        .update_info(&employee.id, &other_company.id, "Invasão", None)
        .await
        .is_err());
    assert!(repo
        .change_position(&employee.id, &company_id, &other_position.id)
        .await
        .is_err());
    assert!(repo
        .deactivate(&employee.id, &other_company.id)
        .await
        .is_err());
    let untouched = repo.find_by_id(&matricula).await.unwrap();
    assert_eq!(untouched.id, matricula);
    assert_eq!(untouched.name, "Novo nome");
    assert_eq!(untouched.position_id, transferred_position.id);
    assert!(untouched.is_active());

    db.pool().close().await;
    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_employee_identity_sql_guards() {
    let (db, path) = setup_test_db("identity_sql_guards").await;
    let (_, _, _, position_id) = setup_organization(&db).await;
    let repo = EmployeeRepository::new(db.pool());
    let employee = repo
        .create(&position_id, "Identidade Protegida", None, None)
        .await
        .unwrap();
    let matricula = employee.id.clone();

    // UPDATE direto trocando a matrícula é bloqueado, inclusive para NULL.
    for forged in [Some("forged-id"), None] {
        let mutation = sqlx::query("UPDATE employees SET id = ? WHERE id = ?")
            .bind(forged)
            .bind(&matricula)
            .execute(db.pool())
            .await;
        assert!(mutation
            .unwrap_err()
            .to_string()
            .contains("employee identity is immutable"));
    }

    // Reescrever a mesma matrícula e atualizar outros campos continua válido.
    sqlx::query("UPDATE employees SET id = id, name = 'Nome Via SQL' WHERE id = ?")
        .bind(&matricula)
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(repo.find_by_id(&matricula).await.unwrap().id, matricula);

    // INSERT OR REPLACE com outra matrícula sobre o mesmo (cargo, nome) não
    // pode apagar a identidade existente.
    let replace = sqlx::query(
        "INSERT OR REPLACE INTO employees (id, position_id, name, model_config) \
         VALUES ('replace-id', ?, 'Nome Via SQL', 'nvidia/nemotron-3.5-bolt-e4b')",
    )
    .bind(&position_id)
    .execute(db.pool())
    .await;
    assert!(replace
        .unwrap_err()
        .to_string()
        .contains("employee identity conflict"));

    // Upsert tentando trocar a matrícula também é bloqueado.
    let upsert = sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config) \
         VALUES ('upsert-id', ?, 'Nome Via SQL', 'nvidia/nemotron-3.5-bolt-e4b') \
         ON CONFLICT(position_id, name) DO UPDATE SET id = 'upsert-id'",
    )
    .bind(&position_id)
    .execute(db.pool())
    .await;
    assert!(upsert.is_err());

    // Funcionário sem matrícula não pode ser inserido.
    let null_id = sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config) \
         VALUES (NULL, ?, 'Sem Matrícula', 'nvidia/nemotron-3.5-bolt-e4b')",
    )
    .bind(&position_id)
    .execute(db.pool())
    .await;
    assert!(null_id
        .unwrap_err()
        .to_string()
        .contains("employee identity conflict"));

    // DELETE direto é bloqueado: desligar é desativar.
    let deletion = sqlx::query("DELETE FROM employees WHERE id = ?")
        .bind(&matricula)
        .execute(db.pool())
        .await;
    assert!(deletion
        .unwrap_err()
        .to_string()
        .contains("deactivate employee instead of deleting identity"));

    // A cascata de chave estrangeira também não apaga a identidade: excluir o
    // cargo com funcionário vinculado é bloqueado.
    let cascade = sqlx::query("DELETE FROM positions WHERE id = ?")
        .bind(&position_id)
        .execute(db.pool())
        .await;
    assert!(cascade
        .unwrap_err()
        .to_string()
        .contains("deactivate employee instead of deleting identity"));

    // Depois de todas as tentativas, a identidade original está intacta.
    let preserved = repo.find_by_id(&matricula).await.unwrap();
    assert_eq!(preserved.id, matricula);
    assert_eq!(preserved.name, "Nome Via SQL");
    assert_eq!(preserved.position_id, position_id);

    db.pool().close().await;
    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_migration_024_upgrade_preserves_existing_identities() {
    // Banco descartável simulando uma instalação existente: primeiro só as
    // migrations publicadas 001-012, com um funcionário já cadastrado; depois
    // o upgrade aplica a 024 (a faixa 013-023 pertence a outras frentes).
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "tina-employee-test-identity-upgrade-{}.db",
        timestamp
    ));
    let path_str = path.to_string_lossy().to_string();

    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("Failed to open test database");

    // Migrador completo embutido, filtrado para a linha de base publicada
    // (001-012): simula a instalação existente antes do upgrade.
    let migrator = sqlx::migrate!("./migration");
    let baseline = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            migrator
                .iter()
                .filter(|migration| migration.version <= 12)
                .cloned()
                .collect(),
        ),
        ignore_missing: false,
        locking: true,
        no_tx: false,
    };
    baseline
        .run(&pool)
        .await
        .expect("Failed to apply migrations 001-012");

    for statement in [
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES ('inst-identity', 'Identity', '/tmp/identity', '0.1.0', 'owner-identity')",
        "INSERT INTO companies (id, installation_id, name) \
         VALUES ('comp-identity', 'inst-identity', 'Empresa Identity')",
        "INSERT INTO departments (id, company_id, name, code) \
         VALUES ('dept-identity', 'comp-identity', 'Dept Identity', 'DEPT-IDENTITY')",
        "INSERT INTO positions (id, department_id, name) \
         VALUES ('pos-identity', 'dept-identity', 'Cargo Identity')",
        "INSERT INTO employees (id, position_id, name, model_config) \
         VALUES ('matricula-legada', 'pos-identity', 'Legado', 'nvidia/nemotron-3.5-bolt-e4b')",
    ] {
        sqlx::query(statement)
            .execute(&pool)
            .await
            .expect("Failed to seed pre-024 database");
    }

    // Antes do upgrade, os triggers de identidade ainda não existem.
    let triggers_before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'employee_identity%'",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to count identity triggers before upgrade");
    assert_eq!(triggers_before, 0);

    // Upgrade: aplica as migrations restantes (024, 027 e 029) sobre o banco existente.
    migrator
        .run(&pool)
        .await
        .expect("Failed to apply migration 024");

    let applied: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .expect("Failed to read migration journal");
    // A base 1..=12 permanece aplicada e a 024 entrou no upgrade; migrations
    // intermediárias ou posteriores (022, 023, 027...) não devem quebrar esta
    // asserção — com a 022, a 023 e a 031 o journal fica [1..12, 22, 23, 24, 27, 31].
    assert_eq!(&applied[..12], (1..=12).collect::<Vec<i64>>().as_slice());
    assert!(applied.contains(&23));
    assert!(applied.contains(&24));
    assert!(applied.contains(&31));
    // asserção — com a 022, a 023 e a 030 o journal fica [1..12, 22, 23, 24, 27, 30].
    assert!(applied.contains(&25));
    assert!(applied.contains(&26));
    assert!(applied.contains(&28));
    assert!(applied.contains(&29));
    assert!(applied.contains(&30));

    let triggers_after: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'employee_identity%'",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to count identity triggers after upgrade");
    assert_eq!(triggers_after, 3);

    // A matrícula legada sobrevive ao upgrade e passa a ser protegida.
    let preserved: String = sqlx::query_scalar("SELECT id FROM employees WHERE name = 'Legado'")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch legacy employee after upgrade");
    assert_eq!(preserved, "matricula-legada");

    let mutation =
        sqlx::query("UPDATE employees SET id = 'forged-id' WHERE id = 'matricula-legada'")
            .execute(&pool)
            .await;
    assert!(mutation
        .unwrap_err()
        .to_string()
        .contains("employee identity is immutable"));

    let deletion = sqlx::query("DELETE FROM employees WHERE id = 'matricula-legada'")
        .execute(&pool)
        .await;
    assert!(deletion
        .unwrap_err()
        .to_string()
        .contains("deactivate employee instead of deleting identity"));

    // Renomear continua permitido e mantém a matrícula.
    sqlx::query("UPDATE employees SET name = 'Legado Renomeado' WHERE id = 'matricula-legada'")
        .execute(&pool)
        .await
        .expect("Rename after upgrade must stay allowed");
    let renamed: String =
        sqlx::query_scalar("SELECT id FROM employees WHERE name = 'Legado Renomeado'")
            .fetch_one(&pool)
            .await
            .expect("Failed to fetch renamed legacy employee");
    assert_eq!(renamed, "matricula-legada");

    // Reaplicar o SQL da 024 manualmente é idempotente (IF NOT EXISTS).
    apply_migration_sql(
        &pool,
        include_str!("../../migration/024_employee_identity.sql"),
    )
    .await;
    let triggers_reapplied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'employee_identity%'",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to count identity triggers after reapplying 024");
    assert_eq!(triggers_reapplied, 3);

    pool.close().await;
    cleanup_test_db(&path_str);
}

/// C1 da #169: o `create` do repositório rejeita superior com cargo
/// inativo, com a mesma mensagem da troca de superior, sem gravar o
/// novo funcionário; superior ativo continua aceito.
#[tokio::test]
async fn test_employee_create_rejects_supervisor_with_inactive_position() {
    let (db, path) = setup_test_db("employee_create_supervisor_inactive_position").await;
    let (_inst_id, company_id, dept_id, position_id) = setup_organization(&db).await;

    let pos_repo = PositionRepository::new(db.pool());
    let supervisor_position = pos_repo
        .create(&dept_id, "Cargo Superior C1", 3, 900, None)
        .await
        .expect("Failed to create supervisor position");

    let employee_repo = EmployeeRepository::new(db.pool());
    let supervisor = employee_repo
        .create(&supervisor_position.id, "Superior C1", None, None)
        .await
        .expect("Failed to create supervisor");

    // Superior ativo, com cargo ativo: aceito.
    let subordinate = employee_repo
        .create(&position_id, "Subordinado C1", None, Some(&supervisor.id))
        .await
        .expect("Active supervisor must be accepted on create");
    assert_eq!(
        subordinate.supervisor_id.as_deref(),
        Some(supervisor.id.as_str())
    );

    // Cargo do superior inativado direto no banco descartável
    // (arquivamento de cargo com funcionário ativo é guardado).
    sqlx::query("UPDATE positions SET status = 'inactive' WHERE id = ?")
        .bind(&supervisor_position.id)
        .execute(db.pool())
        .await
        .expect("Failed to deactivate supervisor position");

    let error = employee_repo
        .create(&position_id, "Rejeitado C1", None, Some(&supervisor.id))
        .await
        .expect_err("Supervisor with inactive position must be rejected on create");
    assert!(
        error.to_string().contains("superior não encontrado"),
        "{error}"
    );

    // Nada foi gravado pela criação rejeitada.
    let employees = employee_repo
        .list_by_company(&company_id, true)
        .await
        .expect("Failed to list employees");
    assert_eq!(employees.len(), 2);
    assert!(employees.iter().all(|e| e.name != "Rejeitado C1"));

    cleanup_test_db(&path);
}

/// M1 da auditoria da PR #209: cargo de destino inexistente com
/// superior válido informado falha como cargo inválido (integridade
/// referencial), sem ser mascarado como superior indisponível, e
/// nada é gravado.
#[tokio::test]
async fn test_employee_create_invalid_position_with_supervisor_not_masked() {
    let (db, path) = setup_test_db("employee_create_invalid_position_supervisor").await;
    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let supervisor = employee_repo
        .create(&position_id, "Superior M1", None, None)
        .await
        .expect("Failed to create supervisor");

    let error = employee_repo
        .create(
            "cargo-inexistente-m1",
            "Rejeitado M1",
            None,
            Some(&supervisor.id),
        )
        .await
        .expect_err("Nonexistent destination position must be rejected on create");
    assert!(
        !error.to_string().contains("superior não encontrado"),
        "destination position error must not be masked as supervisor error: {error}"
    );

    let employees = employee_repo
        .list_by_company(&company_id, true)
        .await
        .expect("Failed to list employees");
    assert_eq!(employees.len(), 1);
    assert!(employees.iter().all(|e| e.name != "Rejeitado M1"));

    cleanup_test_db(&path);
}

/// C2 da #169 no nível do repositório: empresa inativa congela a
/// reativação e a edição com o mesmo erro, sem alterar nada; com a
/// empresa ativa de novo, as duas voltam a funcionar. Mesma
/// semântica dos caminhos do proprietário (PR #185).
#[tokio::test]
async fn test_employee_reactivate_and_update_info_frozen_in_inactive_company() {
    use crate::core::employee::EmployeeStatus;

    let (db, path) = setup_test_db("employee_c2_inactive_company").await;
    let (_inst_id, company_id, _dept_id, position_id) = setup_organization(&db).await;

    let employee_repo = EmployeeRepository::new(db.pool());
    let employee = employee_repo
        .create(&position_id, "Funcionário C2", None, None)
        .await
        .expect("Failed to create employee");
    employee_repo
        .deactivate(&employee.id, &company_id)
        .await
        .expect("Failed to deactivate employee");

    sqlx::query("UPDATE companies SET status = 'inactive' WHERE id = ?")
        .bind(&company_id)
        .execute(db.pool())
        .await
        .expect("Failed to deactivate company");

    let reactivate_error = employee_repo
        .reactivate(&employee.id, &company_id)
        .await
        .expect_err("Reactivate in inactive company must be rejected");
    let update_error = employee_repo
        .update_info(&employee.id, &company_id, "Editado C2", None)
        .await
        .expect_err("Update info in inactive company must be rejected");
    assert_eq!(reactivate_error.to_string(), update_error.to_string());

    let found = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find employee");
    assert_eq!(found.status, EmployeeStatus::Inactive);
    assert_eq!(found.name, "Funcionário C2");

    sqlx::query("UPDATE companies SET status = 'active' WHERE id = ?")
        .bind(&company_id)
        .execute(db.pool())
        .await
        .expect("Failed to reactivate company");

    employee_repo
        .reactivate(&employee.id, &company_id)
        .await
        .expect("Reactivate must work again in active company");
    employee_repo
        .update_info(&employee.id, &company_id, "Editado C2", None)
        .await
        .expect("Update info must work again in active company");
    let found = employee_repo
        .find_by_id(&employee.id)
        .await
        .expect("Failed to find employee after writes");
    assert_eq!(found.status, EmployeeStatus::Active);
    assert_eq!(found.name, "Editado C2");

    cleanup_test_db(&path);
}
