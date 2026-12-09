//! Testes de escopo e invalidação dos perfis aprovados de modelo NVIDIA.

use crate::infra::{
    CompanyRepository, DepartmentRepository, EmployeeRepository, InstallationRepository,
    PositionRepository,
};
use crate::Database;
use std::path::Path;

async fn setup(name: &str, owner: &str) -> (Database, String) {
    let path = std::env::temp_dir().join(format!(
        "tina-agent-profile-{name}-{}.db",
        uuid::Uuid::new_v4()
    ));
    let path_string = path.to_string_lossy().to_string();
    let db = Database::open(Path::new(&path)).await.unwrap();
    let installations = InstallationRepository::new(db.pool());
    installations
        .create_with_id(name, name, owner)
        .await
        .unwrap();
    (db, path_string)
}

async fn seed_employee(
    db: &Database,
    installation_id: &str,
    company_name: &str,
    department_name: &str,
    position_name: &str,
    employee_name: &str,
) -> (String, String, String, String) {
    let company = CompanyRepository::new(db.pool())
        .create(installation_id, company_name)
        .await
        .unwrap();
    let department = DepartmentRepository::new(db.pool())
        .create(&company.id, "D-1", department_name, None)
        .await
        .unwrap();
    let position = PositionRepository::new(db.pool())
        .create(&department.id, position_name, 1, 1, None)
        .await
        .unwrap();
    let employee = EmployeeRepository::new(db.pool())
        .create(&position.id, employee_name, None, None)
        .await
        .unwrap();
    (company.id, department.id, position.id, employee.id)
}

#[tokio::test]
async fn approved_profile_is_visible_only_for_matching_installation_context() {
    let (db_a, path_a) = setup("install-a", "owner-a").await;
    let (db_b, path_b) = setup("install-b", "owner-b").await;

    let (_, _, position_a, employee_a) = seed_employee(
        &db_a,
        "install-a",
        "Empresa A",
        "Depto A",
        "Cargo A",
        "Agente A",
    )
    .await;
    let (company_b, department_b, position_b, employee_b) = seed_employee(
        &db_b,
        "install-b",
        "Empresa B",
        "Depto B",
        "Cargo B",
        "Agente B",
    )
    .await;

    sqlx::query(
        "INSERT INTO agent_model_profiles          (employee_id, installation_id, company_id_at_approval, department_id_at_approval,           position_id_at_approval, nvidia_model_id, approved_by, owner_uuid, justification)          VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee_a)
    .bind("install-a")
    .bind("unused-company")
    .bind("unused-dept")
    .bind(&position_a)
    .bind("nvidia/test-model")
    .bind("owner")
    .bind("owner-a")
    .bind("approved for test")
    .execute(db_a.pool())
    .await
    .expect_err("foreign keys must reject unrelated company context");

    sqlx::query(
        "INSERT INTO agent_model_profiles          (employee_id, installation_id, company_id_at_approval, department_id_at_approval,           position_id_at_approval, nvidia_model_id, approved_by, owner_uuid, justification)          VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee_b)
    .bind("install-b")
    .bind(&company_b)
    .bind(&department_b)
    .bind(&position_b)
    .bind("nvidia/test-model")
    .bind("owner")
    .bind("owner-b")
    .bind("approved for test")
    .execute(db_b.pool())
    .await
    .unwrap();

    let visible: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM approved_active_agent_models WHERE employee_id = ?",
    )
    .bind(&employee_b)
    .fetch_one(db_b.pool())
    .await
    .unwrap();
    assert_eq!(visible, 1);

    let _ = std::fs::remove_file(path_a);
    let _ = std::fs::remove_file(path_b);
}

#[tokio::test]
async fn profile_is_invalidated_when_position_or_organization_becomes_inactive() {
    let (db, path) = setup("install-status", "owner-status").await;
    let (company, department, position, employee) = seed_employee(
        &db,
        "install-status",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;

    sqlx::query(
        "INSERT INTO agent_model_profiles          (employee_id, installation_id, company_id_at_approval, department_id_at_approval,           position_id_at_approval, nvidia_model_id, approved_by, owner_uuid, justification)          VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee)
    .bind("install-status")
    .bind(&company)
    .bind(&department)
    .bind(&position)
    .bind("nvidia/test-model")
    .bind("owner")
    .bind("owner-status")
    .bind("approved for status test")
    .execute(db.pool())
    .await
    .unwrap();

    let before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM approved_active_agent_models WHERE employee_id = ?",
    )
    .bind(&employee)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(before, 1);

    sqlx::query("UPDATE positions SET status = 'inactive' WHERE id = ?")
        .bind(&position)
        .execute(db.pool())
        .await
        .unwrap();

    let after: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM approved_active_agent_models WHERE employee_id = ?",
    )
    .bind(&employee)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(after, 0);

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn owner_and_approval_constraints_are_enforced() {
    let (db, path) = setup("install-constraints", "owner-constraints").await;
    let (company, department, position, employee) = seed_employee(
        &db,
        "install-constraints",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;

    let bad_owner = sqlx::query(
        "INSERT INTO agent_model_profiles          (employee_id, installation_id, company_id_at_approval, department_id_at_approval,           position_id_at_approval, nvidia_model_id, approved_by, owner_uuid, justification)          VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee)
    .bind("install-constraints")
    .bind(&company)
    .bind(&department)
    .bind(&position)
    .bind("nvidia/test-model")
    .bind("agent")
    .bind("owner-constraints")
    .bind("must fail")
    .execute(db.pool())
    .await;
    assert!(bad_owner.is_err());

    let bad_model = sqlx::query(
        "INSERT INTO agent_model_profiles          (employee_id, installation_id, company_id_at_approval, department_id_at_approval,           position_id_at_approval, nvidia_model_id, approved_by, owner_uuid, justification)          VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee)
    .bind("install-constraints")
    .bind(&company)
    .bind(&department)
    .bind(&position)
    .bind("  ")
    .bind("owner")
    .bind("owner-constraints")
    .bind("must fail")
    .execute(db.pool())
    .await;
    assert!(bad_model.is_err());

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn executable_lookup_denies_wrong_owner_or_installation() {
    let (db, path) = setup("install-lookup", "owner-lookup").await;
    let (company, department, position, employee) = seed_employee(
        &db,
        "install-lookup",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;

    sqlx::query(
        "INSERT INTO agent_model_profiles          (employee_id, installation_id, company_id_at_approval, department_id_at_approval,          position_id_at_approval, nvidia_model_id, approved_by, owner_uuid, justification)         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee)
    .bind("install-lookup")
    .bind(&company)
    .bind(&department)
    .bind(&position)
    .bind("nvidia/test-model")
    .bind("owner")
    .bind("owner-lookup")
    .bind("approved")
    .execute(db.pool())
    .await
    .unwrap();

    let repository = crate::infra::AgentModelProfileRepository::new(db.pool());
    let allowed = repository
        .find_executable_for_employee("install-lookup", "owner-lookup", &employee)
        .await
        .unwrap();
    assert!(allowed.is_some());

    let wrong_owner = repository
        .find_executable_for_employee("install-lookup", "other-owner", &employee)
        .await
        .unwrap();
    assert!(wrong_owner.is_none());

    let wrong_installation = repository
        .find_executable_for_employee("other-installation", "owner-lookup", &employee)
        .await
        .unwrap();
    assert!(wrong_installation.is_none());

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn missing_approved_profile_is_fail_closed() {
    let (db, path) = setup("install-missing-profile", "owner-missing-profile").await;
    let (_, _, _, employee) = seed_employee(
        &db,
        "install-missing-profile",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;

    let repository = crate::infra::AgentModelProfileRepository::new(db.pool());
    let result = repository
        .find_executable_for_employee(
            "install-missing-profile",
            "owner-missing-profile",
            &employee,
        )
        .await
        .unwrap();

    assert!(
        result.is_none(),
        "o dispatcher deve negar por padrão quando não há perfil aprovado"
    );

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn approval_rejects_forged_hierarchy_even_when_ids_exist() {
    let (db, path) = setup("install-hierarchy", "owner-hierarchy").await;
    let (_, _, position_a, employee_a) = seed_employee(
        &db,
        "install-hierarchy",
        "Empresa A",
        "Departamento A",
        "Cargo A",
        "Agente A",
    )
    .await;
    let (company_b, department_b, position_b, _) = seed_employee(
        &db,
        "install-hierarchy",
        "Empresa B",
        "Departamento B",
        "Cargo B",
        "Agente B",
    )
    .await;

    let result = sqlx::query(
        "INSERT INTO agent_model_profiles (employee_id, installation_id, company_id_at_approval, department_id_at_approval, position_id_at_approval, nvidia_model_id, approved_by, owner_uuid, justification) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee_a)
    .bind("install-hierarchy")
    .bind(&company_b)
    .bind(&department_b)
    .bind(&position_b)
    .bind("nvidia/test-model")
    .bind("owner")
    .bind("owner-hierarchy")
    .bind("must reject forged chain")
    .execute(db.pool())
    .await;

    assert!(result.is_err());
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_model_profiles")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    let _ = position_a;
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn updating_approved_profile_cannot_cross_hierarchy() {
    let (db, path) = setup("install-update-hierarchy", "owner-update-hierarchy").await;
    let (company_a, department_a, position_a, employee_a) = seed_employee(
        &db,
        "install-update-hierarchy",
        "Empresa A",
        "Departamento A",
        "Cargo A",
        "Agente A",
    )
    .await;
    let (company_b, department_b, position_b, _) = seed_employee(
        &db,
        "install-update-hierarchy",
        "Empresa B",
        "Departamento B",
        "Cargo B",
        "Agente B",
    )
    .await;

    sqlx::query(
        "INSERT INTO agent_model_profiles (employee_id, installation_id, company_id_at_approval, department_id_at_approval, position_id_at_approval, nvidia_model_id, approved_by, owner_uuid, justification) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&employee_a)
    .bind("install-update-hierarchy")
    .bind(&company_a)
    .bind(&department_a)
    .bind(&position_a)
    .bind("nvidia/test-model")
    .bind("owner")
    .bind("owner-update-hierarchy")
    .bind("initial approval")
    .execute(db.pool())
    .await
    .unwrap();

    let result = sqlx::query(
        "UPDATE agent_model_profiles SET company_id_at_approval = ?, department_id_at_approval = ?, position_id_at_approval = ? WHERE employee_id = ?",
    )
    .bind(&company_b)
    .bind(&department_b)
    .bind(&position_b)
    .bind(&employee_a)
    .execute(db.pool())
    .await;

    assert!(result.is_err());

    let stored: (String, String, String) = sqlx::query_as(
        "SELECT company_id_at_approval, department_id_at_approval, position_id_at_approval FROM agent_model_profiles WHERE employee_id = ?",
    )
    .bind(&employee_a)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(stored, (company_a, department_a, position_a));

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn owner_approval_repository_persists_only_validated_context() {
    let (db, path) = setup("install-owner-approval", "owner-owner-approval").await;
    let (company, department, position, employee) = seed_employee(
        &db,
        "install-owner-approval",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;

    let repository = crate::infra::AgentModelProfileRepository::new(db.pool());
    let approved = repository
        .approve_for_employee(
            &employee,
            "install-owner-approval",
            "owner-owner-approval",
            &company,
            &department,
            &position,
            "nvidia/test-model",
            "modelo aprovado para o cargo",
        )
        .await
        .unwrap();

    assert_eq!(approved.employee_id, employee);
    assert_eq!(approved.nvidia_model_id, "nvidia/test-model");
    assert_eq!(approved.owner_uuid, "owner-owner-approval");

    // A aprovação explícita cria uma nova revisão (modelo do #96): a
    // substituição não é implícita — só acontece por nova aprovação do
    // proprietário, e a leitura fail-closed expõe apenas a revisão corrente.
    let reapproved = repository
        .approve_for_employee(
            &approved.employee_id,
            "install-owner-approval",
            "owner-owner-approval",
            &company,
            &department,
            &position,
            "nvidia/other-model",
            "nova aprovação explícita do proprietário",
        )
        .await
        .expect("nova aprovação explícita deve criar revisão");
    assert_eq!(reapproved.revision, 2);
    assert_eq!(reapproved.nvidia_model_id, "nvidia/other-model");

    let invalid = repository
        .approve_for_employee(
            &employee,
            "install-owner-approval",
            "owner-owner-approval",
            &company,
            &department,
            &position,
            " nvidia/invalid ",
            "modelo com espaços externos",
        )
        .await;
    assert!(invalid.is_err());

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn transfer_invalidates_profile_until_explicit_reapproval() {
    let (db, path) = setup("install-transfer", "owner-transfer").await;
    let (company_a, department_a, position_a, employee) = seed_employee(
        &db,
        "install-transfer",
        "Empresa Origem",
        "Departamento Origem",
        "Cargo Origem",
        "Agente Transferido",
    )
    .await;

    let repository = crate::infra::AgentModelProfileRepository::new(db.pool());
    repository
        .approve_for_employee(
            &employee,
            "install-transfer",
            "owner-transfer",
            &company_a,
            &department_a,
            &position_a,
            "nvidia/model-origem",
            "aprovação no cargo de origem",
        )
        .await
        .unwrap();

    let before = repository
        .find_executable_for_employee("install-transfer", "owner-transfer", &employee)
        .await
        .unwrap();
    assert!(before.is_some());

    // Transferência de cargo: o perfil antigo deixa de ser executável.
    let company_b = CompanyRepository::new(db.pool())
        .create("install-transfer", "Empresa Destino")
        .await
        .unwrap();
    let department_b = DepartmentRepository::new(db.pool())
        .create(&company_b.id, "D-2", "Departamento Destino", None)
        .await
        .unwrap();
    let position_b = PositionRepository::new(db.pool())
        .create(&department_b.id, "Cargo Destino", 1, 1, None)
        .await
        .unwrap();
    sqlx::query("UPDATE employees SET position_id = ? WHERE id = ?")
        .bind(&position_b.id)
        .bind(&employee)
        .execute(db.pool())
        .await
        .unwrap();

    let after_transfer = repository
        .find_executable_for_employee("install-transfer", "owner-transfer", &employee)
        .await
        .unwrap();
    assert!(
        after_transfer.is_none(),
        "perfil antigo não pode executar após transferência"
    );

    // Caminho de re-aprovação explícito restaura a execução no novo cargo.
    repository
        .approve_for_employee(
            &employee,
            "install-transfer",
            "owner-transfer",
            &company_b.id,
            &department_b.id,
            &position_b.id,
            "nvidia/model-destino",
            "re-aprovação após transferência",
        )
        .await
        .unwrap();
    let reapproved = repository
        .find_executable_for_employee("install-transfer", "owner-transfer", &employee)
        .await
        .unwrap()
        .expect("re-aprovação deve restaurar a execução");
    assert_eq!(reapproved.position_id_at_approval, position_b.id);
    assert_eq!(reapproved.nvidia_model_id, "nvidia/model-destino");

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn cross_installation_transfer_starts_revision_context_independently() {
    let (db, path) = setup("install-cross", "owner-cross").await;
    let (company_a, department_a, position_a, employee) = seed_employee(
        &db,
        "install-cross",
        "Empresa Origem",
        "Departamento Origem",
        "Cargo Origem",
        "Agente Migrante",
    )
    .await;

    let repository = crate::infra::AgentModelProfileRepository::new(db.pool());
    repository
        .approve_for_employee(
            &employee,
            "install-cross",
            "owner-cross",
            &company_a,
            &department_a,
            &position_a,
            "nvidia/model-origem",
            "aprovação na instalação de origem",
        )
        .await
        .unwrap();

    // Transferência para OUTRA instalação (nova empresa/departamento/cargo):
    // a nova aprovação começa na revisão 1 deste contexto e não pode colidir
    // com o histórico da instalação anterior (findings ALTA do Auditor nos
    // PRs #96/#98/#99: UNIQUE precisava incluir installation_id/owner_uuid).
    InstallationRepository::new(db.pool())
        .create_with_id("install-cross-2", "install-cross-2", "owner-cross")
        .await
        .unwrap();
    let company_b = CompanyRepository::new(db.pool())
        .create("install-cross-2", "Empresa Destino")
        .await
        .unwrap();
    let department_b = DepartmentRepository::new(db.pool())
        .create(&company_b.id, "D-9", "Departamento Destino", None)
        .await
        .unwrap();
    let position_b = PositionRepository::new(db.pool())
        .create(&department_b.id, "Cargo Destino", 1, 1, None)
        .await
        .unwrap();
    sqlx::query("UPDATE employees SET position_id = ? WHERE id = ?")
        .bind(&position_b.id)
        .bind(&employee)
        .execute(db.pool())
        .await
        .unwrap();

    let migrated = repository
        .approve_for_employee(
            &employee,
            "install-cross-2",
            "owner-cross",
            &company_b.id,
            &department_b.id,
            &position_b.id,
            "nvidia/model-destino",
            "aprovação na instalação de destino",
        )
        .await
        .expect("aprovação em outra instalação não pode colidir com o histórico anterior");
    assert_eq!(migrated.revision, 1);
    assert_eq!(migrated.installation_id, "install-cross-2");

    // A leitura fail-closed do novo contexto retorna o perfil novo...
    let executable = repository
        .find_executable_for_employee("install-cross-2", "owner-cross", &employee)
        .await
        .unwrap()
        .expect("perfil da nova instalação deve ser executável");
    assert_eq!(executable.nvidia_model_id, "nvidia/model-destino");

    // ...e o contexto antigo fica negado (a view exige a cadeia atual).
    let old_context = repository
        .find_executable_for_employee("install-cross", "owner-cross", &employee)
        .await
        .unwrap();
    assert!(
        old_context.is_none(),
        "perfil da instalação de origem não pode executar após transferência"
    );

    let _ = std::fs::remove_file(path);
}

/// Regressão de upgrade: a migration 023 precisa aplicar sobre um banco legado
/// (001–012, sem `agent_model_profiles`) sem perder dados, criar a tabela, os
/// gatilhos e a view, e permanecer idempotente se rodar de novo. Isso cobre o
/// requisito de não distribuir apenas com banco novo e de não quebrar bancos
/// anteriores (AGENTS.md, seção "Migrations e dados locais").
#[tokio::test]
async fn migration_023_upgrades_legacy_database_and_is_idempotent() {
    let path = std::env::temp_dir().join(format!(
        "tina-agent-profile-upgrade-{}.db",
        uuid::Uuid::new_v4()
    ));
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();

    // Schema legado: todas as migrations publicadas antes da 023 (001–012).
    for migration in [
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
        sqlx::raw_sql(migration)
            .execute(&pool)
            .await
            .expect("migration legada deve aplicar");
    }

    for statement in [
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES ('inst-legacy-023', 'Legacy 023', '/tmp/legacy-023', '0.1.0', 'owner-legacy-023')",
        "INSERT INTO companies (id, installation_id, name) \
         VALUES ('comp-legacy-023', 'inst-legacy-023', 'Empresa Legacy')",
        "INSERT INTO departments (id, company_id, name, code) \
         VALUES ('dept-legacy-023', 'comp-legacy-023', 'Depto Legacy', 'DEPT-LEGACY-023')",
        "INSERT INTO positions (id, department_id, name) \
         VALUES ('pos-legacy-023', 'dept-legacy-023', 'Cargo Legacy')",
        "INSERT INTO employees (id, position_id, name, model_config) \
         VALUES ('emp-legacy-023', 'pos-legacy-023', 'Agente Legacy', 'nvidia/nemotron-legacy')",
    ] {
        sqlx::query(statement)
            .execute(&pool)
            .await
            .expect("dados legados devem ser preservados");
    }

    let migration = include_str!("../../migration/023_agent_model_profiles.sql");
    sqlx::raw_sql(migration)
        .execute(&pool)
        .await
        .expect("migration 023 deve aplicar sobre banco legado");
    // `IF NOT EXISTS` em tabela, gatilhos, índices e view torna a reaplicação segura.
    sqlx::raw_sql(migration)
        .execute(&pool)
        .await
        .expect("migration 023 deve ser idempotente");

    // A aprovação funciona sobre o schema migrado e a leitura fail-closed a expõe.
    let repository = crate::infra::AgentModelProfileRepository::new(&pool);
    let approved = repository
        .approve_for_employee(
            "emp-legacy-023",
            "inst-legacy-023",
            "owner-legacy-023",
            "comp-legacy-023",
            "dept-legacy-023",
            "pos-legacy-023",
            "nvidia/model-legacy",
            "aprovação sobre banco migrado",
        )
        .await
        .expect("aprovação deve persistir após upgrade");
    assert_eq!(approved.revision, 1);

    let executable = repository
        .find_executable_for_employee("inst-legacy-023", "owner-legacy-023", "emp-legacy-023")
        .await
        .unwrap()
        .expect("perfil aprovado deve ser executável após upgrade");
    assert_eq!(executable.nvidia_model_id, "nvidia/model-legacy");

    // O dado legado do funcionário continua intacto.
    let model: String = sqlx::query_scalar("SELECT model_config FROM employees WHERE id = ?")
        .bind("emp-legacy-023")
        .fetch_one(&pool)
        .await
        .expect("funcionário legado deve continuar existindo");
    assert_eq!(model, "nvidia/nemotron-legacy");

    pool.close().await;
    let _ = std::fs::remove_file(path);
}
