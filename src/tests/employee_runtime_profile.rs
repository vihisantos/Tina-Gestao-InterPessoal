//! Execução experimental exige perfil NVIDIA aprovado no escopo autenticado.
//!
//! `employees.model_config` é um valor legado/provisório e nunca deve ser
//! usado como modelo executável. Os testes abaixo usam bancos SQLite temporários
//! e reais repositórios, sem tocar em nenhuma instalação do usuário.

use crate::error::TinaError;
use crate::infra::{
    AgentModelProfileRepository, CompanyRepository, DepartmentRepository, EmployeeRepository,
    PositionRepository,
};
use crate::TinaApp;
use std::path::PathBuf;
use uuid::Uuid;

const LEGACY_MODEL: &str = "nvidia/modelo-legado-sem-aprovacao";
const APPROVED_MODEL: &str = "nvidia/modelo-aprovado";

struct Fixture {
    app: TinaApp,
    path: PathBuf,
    installation: String,
    owner: String,
    employee: String,
    company: String,
    department: String,
    position: String,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let installation = format!("inst-{label}");
        let owner = format!("owner-{label}");
        let path =
            std::env::temp_dir().join(format!("tina-f3-profile-{label}-{}.db", Uuid::new_v4()));
        let app = TinaApp::initialize_at(&path, &installation, &owner)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test()
            .expect("sessão de teste deve desbloquear");

        let pool = app.database().pool();
        let company = CompanyRepository::new(pool)
            .create(&installation, "Empresa de teste")
            .await
            .unwrap();
        let department = DepartmentRepository::new(pool)
            .create(&company.id, "D-1", "Departamento de teste", None)
            .await
            .unwrap();
        let position = PositionRepository::new(pool)
            .create(&department.id, "Cargo de teste", 1, 1, None)
            .await
            .unwrap();
        let employee = EmployeeRepository::new(pool)
            .create(&position.id, "Funcionário de teste", None, None)
            .await
            .unwrap();

        // Representa o dado legado que existe em instalações antigas.
        sqlx::query("UPDATE employees SET model_config = ? WHERE id = ?")
            .bind(LEGACY_MODEL)
            .bind(&employee.id)
            .execute(pool)
            .await
            .unwrap();

        Self {
            app,
            path,
            installation,
            owner,
            employee: employee.id,
            company: company.id,
            department: department.id,
            position: position.id,
        }
    }

    async fn approve(&self) {
        AgentModelProfileRepository::new(self.app.database().pool())
            .approve_for_employee(
                &self.employee,
                &self.installation,
                &self.owner,
                &self.company,
                &self.department,
                &self.position,
                APPROVED_MODEL,
                "aprovação explícita em teste isolado",
            )
            .await
            .expect("perfil aprovado deve ser persistido no contexto correto");
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(self.path.with_extension("db-wal"));
        let _ = std::fs::remove_file(self.path.with_extension("db-shm"));
    }
}

#[tokio::test]
async fn lookup_is_fail_closed_without_approved_profile_despite_legacy_model_config() {
    let fixture = Fixture::new("sem-perfil").await;
    let legacy: String = sqlx::query_scalar("SELECT model_config FROM employees WHERE id = ?")
        .bind(&fixture.employee)
        .fetch_one(fixture.app.database().pool())
        .await
        .unwrap();
    assert_eq!(legacy, LEGACY_MODEL);

    let resolved = fixture
        .app
        .approved_agent_model_for_employee(&fixture.employee)
        .await
        .unwrap();
    assert!(
        resolved.is_none(),
        "sem perfil aprovado o modelo não pode ser resolvido"
    );
    fixture.cleanup().await;
}

#[tokio::test]
async fn approved_profile_is_resolved_instead_of_legacy_model_config() {
    let fixture = Fixture::new("com-perfil").await;
    fixture.approve().await;

    let resolved = fixture
        .app
        .approved_agent_model_for_employee(&fixture.employee)
        .await
        .unwrap()
        .expect("perfil aprovado deve ser encontrado");
    assert_eq!(resolved.nvidia_model_id, APPROVED_MODEL);
    assert_ne!(resolved.nvidia_model_id, LEGACY_MODEL);
    fixture.cleanup().await;
}

#[tokio::test]
async fn lookup_denies_divergent_installation_and_owner() {
    let fixture = Fixture::new("escopo-divergente").await;
    fixture.approve().await;

    let repository = AgentModelProfileRepository::new(fixture.app.database().pool());
    let wrong_installation = repository
        .find_executable_for_employee("inst-divergente", &fixture.owner, &fixture.employee)
        .await
        .unwrap();
    assert!(wrong_installation.is_none());

    let wrong_owner = repository
        .find_executable_for_employee(&fixture.installation, "owner-divergente", &fixture.employee)
        .await
        .unwrap();
    assert!(wrong_owner.is_none());

    // Mesmo contexto de owner, mas instalação divergente, através da API
    // usada pelo executor (que aplica require_owner antes da consulta).
    let other_app = TinaApp::initialize_at(&fixture.path, "inst-divergente", &fixture.owner)
        .await
        .unwrap();
    other_app.unlock_owner_for_test().unwrap();
    let from_other_installation = other_app
        .approved_agent_model_for_employee(&fixture.employee)
        .await
        .unwrap();
    assert!(from_other_installation.is_none());

    fixture.cleanup().await;
}

#[cfg(windows)]
#[tokio::test]
async fn executor_denies_when_approved_profile_is_missing() {
    let fixture = Fixture::new("executor-sem-perfil").await;
    let error = fixture
        .app
        .owner_run_employee(&fixture.employee, "tarefa isolada")
        .await
        .expect_err("executor deve negar sem perfil aprovado");

    match error {
        TinaError::Unauthorized(message) => {
            assert!(
                message.contains("perfil NVIDIA aprovado"),
                "negação deve indicar perfil ausente: {message}"
            );
        }
        other => panic!("esperado Unauthorized, obtido: {other:?}"),
    }

    // Nenhum fallback silencioso para o valor legado.
    let legacy: String = sqlx::query_scalar("SELECT model_config FROM employees WHERE id = ?")
        .bind(&fixture.employee)
        .fetch_one(fixture.app.database().pool())
        .await
        .unwrap();
    assert_eq!(legacy, LEGACY_MODEL);
    fixture.cleanup().await;
}

#[cfg(windows)]
#[tokio::test]
async fn executor_denies_when_profile_context_diverges_from_authenticated_context() {
    let fixture = Fixture::new("executor-contexto").await;
    fixture.approve().await;

    // A consulta executável usa a instalação e o owner autenticados da app.
    // Reabrir o mesmo banco com outro owner é barrado pela identidade local,
    // então a divergência é verificada no próprio ponto de resolução.
    let repository = AgentModelProfileRepository::new(fixture.app.database().pool());
    let wrong_owner = repository
        .find_executable_for_employee(&fixture.installation, "owner-divergente", &fixture.employee)
        .await
        .unwrap();
    assert!(wrong_owner.is_none());

    let wrong_installation = repository
        .find_executable_for_employee("inst-divergente", &fixture.owner, &fixture.employee)
        .await
        .unwrap();
    assert!(wrong_installation.is_none());

    // Com o contexto correto, o modelo resolvido é o aprovado, não o legado.
    let resolved = fixture
        .app
        .approved_agent_model_for_employee(&fixture.employee)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.nvidia_model_id, APPROVED_MODEL);
    fixture.cleanup().await;
}
