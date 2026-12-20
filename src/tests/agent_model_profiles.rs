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
    .bind("nvidia/nemotron-3.5-bolt-e4b")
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
    .bind("nvidia/nemotron-3.5-bolt-e4b")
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
    .bind("nvidia/nemotron-3.5-bolt-e4b")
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
    .bind("nvidia/nemotron-3.5-bolt-e4b")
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
    .bind("nvidia/nemotron-3.5-bolt-e4b")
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
    .bind("nvidia/nemotron-3.5-bolt-e4b")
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
    .bind("nvidia/nemotron-3.5-bolt-e4b")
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
            "nvidia/nemotron-3.5-bolt-e4b",
            "modelo aprovado para o cargo",
        )
        .await
        .unwrap();

    assert_eq!(approved.employee_id, employee);
    assert_eq!(approved.nvidia_model_id, "nvidia/nemotron-3.5-bolt-e4b");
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
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "nova aprovação explícita do proprietário",
        )
        .await
        .expect("nova aprovação explícita deve criar revisão");
    assert_eq!(reapproved.revision, 2);
    assert_eq!(
        reapproved.nvidia_model_id,
        "nvidia/nemotron-3.5-lightning-30b-a3b"
    );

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
            "nvidia/nemotron-3.5-bolt-e4b",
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
            "nvidia/nemotron-3.5-lightning-30b-a3b",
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
    assert_eq!(
        reapproved.nvidia_model_id,
        "nvidia/nemotron-3.5-lightning-30b-a3b"
    );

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
            "nvidia/nemotron-3.5-bolt-e4b",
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
            "nvidia/nemotron-3.5-lightning-30b-a3b",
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
    assert_eq!(
        executable.nvidia_model_id,
        "nvidia/nemotron-3.5-lightning-30b-a3b"
    );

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
///
/// O caminho exercitado é o real de inicialização: um migrator sqlx com
/// somente as migrations legadas registra versões e checksums em
/// `_sqlx_migrations`, dados legados são inseridos e o migrator completo da
/// aplicação (`sqlx::migrate!`) aplica a 023 por cima.
#[tokio::test]
async fn migration_023_upgrades_legacy_database_and_is_idempotent() {
    let path = std::env::temp_dir().join(format!(
        "tina-agent-profile-upgrade-{}.db",
        uuid::Uuid::new_v4()
    ));
    // Diretório temporário só com as migrations publicadas antes da 023,
    // copiadas dos arquivos reais para que os checksums registrados sejam os
    // mesmos que o migrator completo espera.
    let legacy_dir =
        std::env::temp_dir().join(format!("tina-legacy-migrations-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&legacy_dir).unwrap();
    let source_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migration");
    for file in [
        "001_initial.sql",
        "002_employee_deactivated_at.sql",
        "003_employee_status_column.sql",
        "004_employee_status_sync.sql",
        "005_employee_supervisor_history.sql",
        "006_employee_assignment_history.sql",
        "007_owner_account.sql",
        "008_owner_key_recovery.sql",
        "009_organizational_audit_events.sql",
        "010_chat_sessions.sql",
        "011_audit_owner_context.sql",
        "012_audit_extended_owner_context.sql",
    ] {
        std::fs::copy(source_dir.join(file), legacy_dir.join(file)).unwrap();
    }

    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();

    let legacy_migrator = sqlx::migrate::Migrator::new(legacy_dir.clone())
        .await
        .unwrap();
    legacy_migrator
        .run(&pool)
        .await
        .expect("migrator legado (001–012) deve aplicar");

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

    // Upgrade real: o migrator da aplicação reconhece 001–012 já aplicadas e
    // aplica somente a 023, registrando versão e checksum.
    let migrator = sqlx::migrate!("./migration");
    migrator
        .run(&pool)
        .await
        .expect("migrator deve aplicar a 023 sobre banco legado");
    let applied_023: Option<i64> =
        sqlx::query_scalar("SELECT success FROM _sqlx_migrations WHERE version = 23")
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert_eq!(applied_023, Some(1), "versão 23 deve constar como aplicada");
    migrator
        .run(&pool)
        .await
        .expect("reexecutar o migrator deve ser idempotente");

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
            "nvidia/nemotron-3.5-bolt-e4b",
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
    assert_eq!(executable.nvidia_model_id, "nvidia/nemotron-3.5-bolt-e4b");

    // O gatilho da 023 registrou o sucesso na trilha organizacional com o
    // ator verificado do contexto transacional.
    let audit: (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT outcome, actor_type, actor_id FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'agent_model_profile' AND action = 'approved'",
    )
    .bind("inst-legacy-023")
    .fetch_one(&pool)
    .await
    .expect("aprovação migrada deve gerar evento de auditoria");
    assert_eq!(audit.0, "success");
    assert_eq!(audit.1.as_deref(), Some("owner"));
    assert_eq!(audit.2.as_deref(), Some("owner-legacy-023"));

    // O dado legado do funcionário continua intacto.
    let model: String = sqlx::query_scalar("SELECT model_config FROM employees WHERE id = ?")
        .bind("emp-legacy-023")
        .fetch_one(&pool)
        .await
        .expect("funcionário legado deve continuar existindo");
    assert_eq!(model, "nvidia/nemotron-legacy");

    pool.close().await;
    let _ = std::fs::remove_dir_all(legacy_dir);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn approval_rejects_unknown_or_malformed_nvidia_models() {
    let (db, path) = setup("install-model-validation", "owner-model-validation").await;
    let (company, department, position, employee) = seed_employee(
        &db,
        "install-model-validation",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;
    let repository = crate::infra::AgentModelProfileRepository::new(db.pool());

    // Malformados e bem-formados mas fora do catálogo conhecido (modelo
    // inexistente/incompatível) são rejeitados sem persistir revisão.
    for invalid in [
        "",
        "nvidia",
        "nvidia/",
        "/nemotron-3.5-bolt-e4b",
        "NVIDIA/nemotron-3.5-bolt-e4b",
        "nvidia/nemotron 3.5",
        "nvidia/nemotron-3.5-bolt-e4b ",
        "nvidia/modelo-inexistente",
        "meta/llama-3.1-8b-instruct",
    ] {
        let result = repository
            .approve_for_employee(
                &employee,
                "install-model-validation",
                "owner-model-validation",
                &company,
                &department,
                &position,
                invalid,
                "tentativa com modelo inválido",
            )
            .await;
        assert!(result.is_err(), "modelo deveria ser rejeitado: {invalid:?}");
    }
    let persisted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_model_profiles")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(persisted, 0, "modelo inválido não pode persistir perfil");

    // Todos os modelos do catálogo local são aceitos, cada um como nova revisão.
    for (index, model) in [
        "nvidia/nemotron-3.5-bolt-e4b",
        "nvidia/nemotron-3.5-lightning-30b-a3b",
        "nvidia/nemotron-3.5-super-vl-120b-a12b",
        "nvidia/nemotron-3-ultra-550b-a55b",
    ]
    .into_iter()
    .enumerate()
    {
        let approved = repository
            .approve_for_employee(
                &employee,
                "install-model-validation",
                "owner-model-validation",
                &company,
                &department,
                &position,
                model,
                "modelo do catálogo conhecido",
            )
            .await
            .expect("modelo do catálogo deve ser aceito");
        assert_eq!(approved.revision, index as i64 + 1);
        assert_eq!(approved.nvidia_model_id, model);
    }
    let executable = repository
        .find_executable_for_employee(
            "install-model-validation",
            "owner-model-validation",
            &employee,
        )
        .await
        .unwrap()
        .expect("última revisão aprovada deve ser executável");
    assert_eq!(
        executable.nvidia_model_id,
        "nvidia/nemotron-3-ultra-550b-a55b"
    );

    // Cada aprovação gerou evento de sucesso com autoria do proprietário.
    let successes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'agent_model_profile' \
           AND action = 'approved' AND outcome = 'success' \
           AND actor_type = 'owner' AND actor_id = ?",
    )
    .bind("install-model-validation")
    .bind("owner-model-validation")
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(successes, 4);

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn concurrent_approvals_serialize_revisions_without_collision() {
    let (db, path) = setup("install-concurrent", "owner-concurrent").await;
    let (company, department, position, employee) = seed_employee(
        &db,
        "install-concurrent",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;

    // Duas aprovações simultâneas em conexões distintas: a transação
    // `BEGIN IMMEDIATE` serializa o cálculo da revisão, então ambas
    // persistem com revisões distintas em vez de colidirem na UNIQUE.
    let spawn_approval = |model: &'static str| {
        let pool = db.pool().clone();
        let employee = employee.clone();
        let company = company.clone();
        let department = department.clone();
        let position = position.clone();
        tokio::spawn(async move {
            crate::infra::AgentModelProfileRepository::new(&pool)
                .approve_for_employee(
                    &employee,
                    "install-concurrent",
                    "owner-concurrent",
                    &company,
                    &department,
                    &position,
                    model,
                    "aprovação concorrente",
                )
                .await
        })
    };
    let first = spawn_approval("nvidia/nemotron-3.5-bolt-e4b");
    let second = spawn_approval("nvidia/nemotron-3.5-lightning-30b-a3b");
    let first = first
        .await
        .unwrap()
        .expect("primeira aprovação concorrente");
    let second = second
        .await
        .unwrap()
        .expect("segunda aprovação concorrente");

    let mut revisions = [first.revision, second.revision];
    revisions.sort_unstable();
    assert_eq!(revisions, [1, 2]);

    let repository = crate::infra::AgentModelProfileRepository::new(db.pool());
    let executable = repository
        .find_executable_for_employee("install-concurrent", "owner-concurrent", &employee)
        .await
        .unwrap()
        .expect("revisão corrente deve ser executável");
    assert_eq!(executable.revision, 2);

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn tina_app_approval_requires_unlocked_owner_session_and_audits_outcome() {
    let path = std::env::temp_dir().join(format!(
        "tina-agent-profile-app-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = crate::TinaApp::initialize_at(&path, "app-approval-install", "app-approval-owner")
        .await
        .unwrap();
    let pool = app.database().pool();
    let (company, department, position, employee) = seed_employee(
        app.database(),
        "app-approval-install",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;

    // Sessão bloqueada (sem proprietário autenticado): aprovação e leitura
    // são negadas na camada da aplicação, nada persiste e a negação é
    // registrada na trilha organizacional sem atribuir autor.
    assert!(app
        .owner_approve_agent_model(
            &employee,
            &company,
            &department,
            &position,
            "nvidia/nemotron-3.5-bolt-e4b",
            "tentativa sem sessão",
        )
        .await
        .is_err());
    assert!(app
        .approved_agent_model_for_employee(&employee)
        .await
        .is_err());
    let persisted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_model_profiles")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(persisted, 0);
    let denied: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT outcome, actor_type, actor_id FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'agent_model_profile' AND action = 'approved'",
    )
    .bind("app-approval-install")
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(denied.len(), 1);
    assert_eq!(denied[0].0, "denied");
    assert!(denied[0].1.is_none() && denied[0].2.is_none());

    // Sessão desbloqueada: sem perfil aprovado, a leitura é fail-closed.
    app.unlock_owner_for_test().unwrap();
    assert!(app
        .approved_agent_model_for_employee(&employee)
        .await
        .unwrap()
        .is_none());

    // Modelo fora do catálogo conhecido é rejeitado também nesta camada.
    assert!(app
        .owner_approve_agent_model(
            &employee,
            &company,
            &department,
            &position,
            "nvidia/modelo-inexistente",
            "modelo fora do catálogo",
        )
        .await
        .is_err());

    // Aprovação válida persiste, fica legível e gera evento de sucesso com
    // autoria verificada do proprietário.
    let approved = app
        .owner_approve_agent_model(
            &employee,
            &company,
            &department,
            &position,
            "nvidia/nemotron-3.5-bolt-e4b",
            "aprovação do proprietário",
        )
        .await
        .unwrap();
    assert_eq!(approved.revision, 1);
    let executable = app
        .approved_agent_model_for_employee(&employee)
        .await
        .unwrap()
        .expect("perfil aprovado deve ser legível pela aplicação");
    assert_eq!(executable.nvidia_model_id, "nvidia/nemotron-3.5-bolt-e4b");
    let success: (String, Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT outcome, actor_type, actor_id, company_id FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'agent_model_profile' \
           AND action = 'approved' AND outcome = 'success'",
    )
    .bind("app-approval-install")
    .fetch_one(pool)
    .await
    .expect("aprovação deve gerar evento de sucesso");
    assert_eq!(success.0, "success");
    assert_eq!(success.1.as_deref(), Some("owner"));
    assert_eq!(success.2.as_deref(), Some("app-approval-owner"));
    assert_eq!(success.3.as_deref(), Some(company.as_str()));

    // Bloquear a sessão volta a negar leitura e nova aprovação.
    app.lock_owner().unwrap();
    assert!(app
        .approved_agent_model_for_employee(&employee)
        .await
        .is_err());
    assert!(app
        .owner_approve_agent_model(
            &employee,
            &company,
            &department,
            &position,
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "tentativa após bloqueio",
        )
        .await
        .is_err());
    let persisted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_model_profiles")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(persisted, 1, "aprovação negada não pode criar revisão");
    let denied_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'agent_model_profile' \
           AND action = 'approved' AND outcome = 'denied'",
    )
    .bind("app-approval-install")
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(denied_count, 2);

    // Com a sessão desbloqueada, inativar o funcionário torna a leitura
    // fail-closed de novo, mesmo com perfil aprovado no histórico.
    app.unlock_owner_for_test().unwrap();
    sqlx::query("UPDATE employees SET status = 'inactive', is_active = 0 WHERE id = ?")
        .bind(&employee)
        .execute(pool)
        .await
        .unwrap();
    assert!(app
        .approved_agent_model_for_employee(&employee)
        .await
        .unwrap()
        .is_none());

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn tina_app_recommendation_is_suggestion_only_and_scoped_to_installation() {
    let path = std::env::temp_dir().join(format!(
        "tina-agent-profile-recommend-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = crate::TinaApp::initialize_at(
        &path,
        "app-recommend-install",
        "app-recommend-owner",
    )
    .await
    .unwrap();
    let pool = app.database().pool();

    // Funcionário sem sinais cadastrados (cargo padrão, sem descrição,
    // sem responsabilidades, sem ferramentas).
    let (company, department, position, employee) = seed_employee(
        app.database(),
        "app-recommend-install",
        "Empresa",
        "Departamento",
        "Cargo",
        "Agente",
    )
    .await;

    // Sessão bloqueada nega a recomendação.
    assert!(app.owner_recommend_agent_model(&employee).await.is_err());

    app.unlock_owner_for_test().unwrap();

    // Sem sinais suficientes: tier padrão conservador com incerteza
    // declarada, escopo resolvido pelo backend e nenhuma aprovação gravada.
    let uncertain = app.owner_recommend_agent_model(&employee).await.unwrap();
    assert_eq!(
        uncertain.recommended_model_id,
        "nvidia/nemotron-3.5-lightning-30b-a3b"
    );
    assert!(uncertain.uncertain);
    assert_eq!(uncertain.company_id, company);
    assert_eq!(uncertain.department_id, department);
    assert_eq!(uncertain.position_id, position);
    assert_eq!(uncertain.employee_id, employee);
    assert!(!uncertain.signals_used.is_empty());
    assert_eq!(uncertain.alternatives.len(), 3);
    let persisted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_model_profiles")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(persisted, 0, "recomendação não pode gravar aprovação");
    assert!(app
        .approved_agent_model_for_employee(&employee)
        .await
        .unwrap()
        .is_none());

    // Com responsabilidades visuais cadastradas, a recomendação passa a
    // ser a variante VL, ainda sem gravar aprovação.
    sqlx::query("UPDATE employees SET responsibilities = ? WHERE id = ?")
        .bind("Analisar imagens e fotos de documentos dos clientes")
        .bind(&employee)
        .execute(pool)
        .await
        .unwrap();
    let visual = app.owner_recommend_agent_model(&employee).await.unwrap();
    assert_eq!(
        visual.recommended_model_id,
        "nvidia/nemotron-3.5-super-vl-120b-a12b"
    );
    assert_eq!(visual.tier, "visao");
    assert!(!visual.uncertain);
    let persisted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_model_profiles")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(persisted, 0);

    // O proprietário aprova junto usando o escopo e o modelo
    // recomendados: só então a aprovação persiste.
    let approved = app
        .owner_approve_agent_model(
            &visual.employee_id,
            &visual.company_id,
            &visual.department_id,
            &visual.position_id,
            &visual.recommended_model_id,
            "recomendação aceita pelo proprietário",
        )
        .await
        .unwrap();
    assert_eq!(approved.revision, 1);
    assert_eq!(
        approved.nvidia_model_id,
        "nvidia/nemotron-3.5-super-vl-120b-a12b"
    );

    // Funcionário de outra instalação no mesmo banco não vaza: a
    // recomendação nega sem revelar o escopo alheio.
    InstallationRepository::new(pool)
        .create_with_id("app-recommend-other", "app-recommend-other", "other-owner")
        .await
        .unwrap();
    let (_, _, _, other_employee) = seed_employee(
        app.database(),
        "app-recommend-other",
        "Empresa Alheia",
        "Departamento Alheio",
        "Cargo Alheio",
        "Agente Alheio",
    )
    .await;
    assert!(app
        .owner_recommend_agent_model(&other_employee)
        .await
        .is_err());
    assert!(app
        .owner_recommend_agent_model("funcionario-inexistente")
        .await
        .is_err());

    // Funcionário inativo também não recebe recomendação.
    sqlx::query("UPDATE employees SET status = 'inactive', is_active = 0 WHERE id = ?")
        .bind(&employee)
        .execute(pool)
        .await
        .unwrap();
    assert!(app.owner_recommend_agent_model(&employee).await.is_err());

    // Bloquear a sessão volta a negar.
    sqlx::query("UPDATE employees SET status = 'active', is_active = 1 WHERE id = ?")
        .bind(&employee)
        .execute(pool)
        .await
        .unwrap();
    app.lock_owner().unwrap();
    assert!(app.owner_recommend_agent_model(&employee).await.is_err());

    drop(app);
    let _ = std::fs::remove_file(path);
}
