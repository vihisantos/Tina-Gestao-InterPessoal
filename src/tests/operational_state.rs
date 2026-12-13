//! Testes de integração do estado operacional e da cadeia de
//! responsabilidade (issue #61).
//!
//! Usam SQLite real em arquivos temporários — sem mocks — porque as
//! regras dependem de triggers, transações e consultas recursivas.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::core::employee::Employee;
use crate::core::operational_state::{OperationalState, TransitionOrigin};
use crate::error::TinaError;
use crate::infra::{
    CompanyRepository, DepartmentRepository, EmployeeRepository, HierarchyService,
    InstallationRepository, OperationalStateService, PositionRepository,
};
use crate::Database;

/// Organização mínima: instalação → empresa → departamento → cargo.
struct Org {
    installation_id: String,
    company_id: String,
    department_id: String,
    position_id: String,
}

async fn setup_test_db(test_name: &str) -> (Database, String) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "tina-operational-test-{}-{}.db",
        test_name, timestamp
    ));
    let path_str = path.to_string_lossy().to_string();
    let db = Database::open(Path::new(&path))
        .await
        .expect("Failed to create test database");
    (db, path_str)
}

fn cleanup_test_db(path: &str) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{path}{suffix}"));
    }
}

async fn setup_organization(db: &Database, label: &str) -> Org {
    let installation = InstallationRepository::new(db.pool())
        .create(&format!("Instalação {label}"), &format!("owner-{label}"))
        .await
        .expect("Failed to create installation");
    let company = CompanyRepository::new(db.pool())
        .create(&installation.id, &format!("Empresa {label}"))
        .await
        .expect("Failed to create company");
    let department = DepartmentRepository::new(db.pool())
        .create(
            &company.id,
            &format!("DEPT-{label}"),
            &format!("Departamento {label}"),
            None,
        )
        .await
        .expect("Failed to create department");
    let position = PositionRepository::new(db.pool())
        .create(&department.id, &format!("Cargo {label}"), 1, 100, None)
        .await
        .expect("Failed to create position");
    Org {
        installation_id: installation.id,
        company_id: company.id,
        department_id: department.id,
        position_id: position.id,
    }
}

async fn create_employee(db: &Database, position_id: &str, name: &str) -> Employee {
    EmployeeRepository::new(db.pool())
        .create(position_id, name, None, None)
        .await
        .expect("Failed to create employee")
}

async fn create_supervised(db: &Database, org: &Org, name: &str, supervisor_id: &str) -> Employee {
    let employee = create_employee(db, &org.position_id, name).await;
    HierarchyService::new(db.pool())
        .set_supervisor(
            &employee.id,
            &org.company_id,
            Some(supervisor_id),
            Some("estrutura inicial"),
            None,
        )
        .await
        .expect("Failed to set supervisor");
    employee
}

fn service(db: &Database) -> OperationalStateService<'_> {
    OperationalStateService::new(db.pool())
}

async fn transition(
    db: &Database,
    org: &Org,
    employee_id: &str,
    to: OperationalState,
    reason: &str,
) -> crate::error::Result<crate::core::operational_state::OperationalTransition> {
    service(db)
        .transition(
            employee_id,
            &org.company_id,
            to,
            TransitionOrigin::Owner,
            reason,
            None,
            None,
        )
        .await
}

async fn current(db: &Database, org: &Org, employee_id: &str) -> OperationalState {
    service(db)
        .current_state(employee_id, &org.company_id)
        .await
        .expect("Failed to load current state")
        .state
}

fn assert_validation_error<T: std::fmt::Debug>(result: crate::error::Result<T>) {
    match result {
        Err(TinaError::Validation(_)) => {}
        other => panic!("Expected a validation error, got {other:?}"),
    }
}

#[tokio::test]
async fn test_initial_state_registered_on_creation() {
    let (db, path) = setup_test_db("initial").await;
    let org = setup_organization(&db, "initial").await;
    let employee = create_employee(&db, &org.position_id, "Novo").await;

    let snapshot = service(&db)
        .current_state(&employee.id, &org.company_id)
        .await
        .expect("Current state should exist");
    assert_eq!(snapshot.state, OperationalState::Available);
    assert!(snapshot.cadastral_active);
    assert_eq!(snapshot.last_transition.previous_state, None);
    assert_eq!(snapshot.last_transition.origin, TransitionOrigin::System);

    let history = service(&db)
        .history(&employee.id, &org.company_id)
        .await
        .expect("History should load");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].new_state, OperationalState::Available);
    assert_eq!(history[0].installation_id, org.installation_id);
    assert_eq!(history[0].company_id, org.company_id);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_valid_transition_flow_with_history() {
    let (db, path) = setup_test_db("flow").await;
    let org = setup_organization(&db, "flow").await;
    let supervisor = create_employee(&db, &org.position_id, "Chefe").await;
    let employee = create_supervised(&db, &org, "Executor", &supervisor.id).await;

    let started = transition(&db, &org, &employee.id, OperationalState::Working, "início")
        .await
        .expect("available -> working should be accepted");
    assert_eq!(started.previous_state, Some(OperationalState::Available));
    assert_eq!(started.new_state, OperationalState::Working);
    assert_eq!(
        started.responsible_id.as_deref(),
        Some(supervisor.id.as_str())
    );
    assert_eq!(
        started.position_id.as_deref(),
        Some(org.position_id.as_str())
    );
    assert_eq!(
        started.department_id.as_deref(),
        Some(org.department_id.as_str())
    );

    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::AwaitingApproval,
        "revisão pedida",
    )
    .await
    .expect("working -> awaiting_approval should be accepted");
    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Working,
        "aprovado, retomando",
    )
    .await
    .expect("awaiting_approval -> working should be accepted");
    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Available,
        "concluído",
    )
    .await
    .expect("working -> available should be accepted");

    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Available
    );

    let history = service(&db)
        .history(&employee.id, &org.company_id)
        .await
        .expect("History should load");
    let states: Vec<OperationalState> = history.iter().map(|t| t.new_state).collect();
    assert_eq!(
        states,
        vec![
            OperationalState::Available,
            OperationalState::Working,
            OperationalState::AwaitingApproval,
            OperationalState::Working,
            OperationalState::Available,
        ]
    );
    // Continuidade: cada transição parte do estado anterior registrado.
    for pair in history.windows(2) {
        assert_eq!(pair[1].previous_state, Some(pair[0].new_state));
    }

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_forbidden_jumps_rejected_without_recording() {
    let (db, path) = setup_test_db("jumps").await;
    let org = setup_organization(&db, "jumps").await;
    let employee = create_employee(&db, &org.position_id, "Saltador").await;

    // disponível -> aguardando aprovação: salto proibido.
    assert_validation_error(
        transition(
            &db,
            &org,
            &employee.id,
            OperationalState::AwaitingApproval,
            "atalho",
        )
        .await,
    );
    // Mesmo estado também é inválido.
    assert_validation_error(
        transition(&db, &org, &employee.id, OperationalState::Available, "idem").await,
    );
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Available
    );

    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Suspended,
        "pausa",
    )
    .await
    .expect("available -> suspended should be accepted");
    // suspenso -> trabalhando: a reintegração passa por disponível.
    assert_validation_error(
        transition(
            &db,
            &org,
            &employee.id,
            OperationalState::Working,
            "volta direta",
        )
        .await,
    );
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Suspended
    );

    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Terminated,
        "desligamento",
    )
    .await
    .expect("suspended -> terminated should be accepted");
    // desligado -> trabalhando/suspenso: proibidos.
    assert_validation_error(
        transition(
            &db,
            &org,
            &employee.id,
            OperationalState::Working,
            "ressurreição",
        )
        .await,
    );
    assert_validation_error(
        transition(
            &db,
            &org,
            &employee.id,
            OperationalState::Suspended,
            "ressurreição",
        )
        .await,
    );

    // Nenhuma transição rejeitada foi registrada: inicial + suspenso + desligado.
    let history = service(&db)
        .history(&employee.id, &org.company_id)
        .await
        .expect("History should load");
    assert_eq!(history.len(), 3);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_reason_is_required() {
    let (db, path) = setup_test_db("reason").await;
    let org = setup_organization(&db, "reason").await;
    let employee = create_employee(&db, &org.position_id, "SemMotivo").await;

    assert_validation_error(
        transition(&db, &org, &employee.id, OperationalState::Working, "   ").await,
    );
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Available
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_history_is_append_only() {
    let (db, path) = setup_test_db("append").await;
    let org = setup_organization(&db, "append").await;
    let employee = create_employee(&db, &org.position_id, "Imutável").await;
    let started = transition(&db, &org, &employee.id, OperationalState::Working, "início")
        .await
        .expect("transition should be accepted");

    let update =
        sqlx::query("UPDATE employee_operational_events SET new_state = 'available' WHERE id = ?")
            .bind(&started.id)
            .execute(db.pool())
            .await;
    assert!(update.is_err(), "UPDATE must be rejected");

    let delete = sqlx::query("DELETE FROM employee_operational_events WHERE id = ?")
        .bind(&started.id)
        .execute(db.pool())
        .await;
    assert!(delete.is_err(), "DELETE must be rejected");

    // REPLACE sobre a PK apagaria a transição anterior: rejeitado.
    let replace = sqlx::query(
        "INSERT OR REPLACE INTO employee_operational_events \
         (id, employee_id, installation_id, company_id, previous_state, new_state, \
          origin, reason) VALUES (?, ?, ?, ?, 'available', 'suspended', 'owner', 'troca')",
    )
    .bind(&started.id)
    .bind(&employee.id)
    .bind(&org.installation_id)
    .bind(&org.company_id)
    .execute(db.pool())
    .await;
    assert!(replace.is_err(), "REPLACE must be rejected");

    // Escrita direta com previous_state forjado quebra a continuidade.
    let forged = sqlx::query(
        "INSERT INTO employee_operational_events \
         (id, employee_id, installation_id, company_id, previous_state, new_state, \
          origin, reason) VALUES (?, ?, ?, ?, 'available', 'suspended', 'owner', 'forjado')",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&employee.id)
    .bind(&org.installation_id)
    .bind(&org.company_id)
    .execute(db.pool())
    .await;
    assert!(forged.is_err(), "forged previous_state must be rejected");

    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Working
    );
    let history = service(&db)
        .history(&employee.id, &org.company_id)
        .await
        .expect("History should load");
    assert_eq!(history.len(), 2);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_isolation_between_companies_and_installations() {
    let (db, path) = setup_test_db("isolation").await;
    let org_a = setup_organization(&db, "iso-a").await;
    let org_b = setup_organization(&db, "iso-b").await;
    let employee = create_employee(&db, &org_a.position_id, "Isolado").await;

    // Empresa de outra instalação: funcionário é indistinguível de inexistente.
    assert_validation_error(
        service(&db)
            .transition(
                &employee.id,
                &org_b.company_id,
                OperationalState::Working,
                TransitionOrigin::Owner,
                "invasão",
                None,
                None,
            )
            .await,
    );
    assert_validation_error(
        service(&db)
            .current_state(&employee.id, &org_b.company_id)
            .await,
    );
    assert_validation_error(service(&db).history(&employee.id, &org_b.company_id).await);
    assert_validation_error(
        service(&db)
            .resolve_responsibility(&employee.id, &org_b.company_id)
            .await,
    );

    // Segunda empresa na mesma instalação também não alcança o funcionário.
    let company_c = CompanyRepository::new(db.pool())
        .create(&org_a.installation_id, "Empresa iso-c")
        .await
        .expect("Failed to create company");
    assert_validation_error(
        service(&db)
            .current_state(&employee.id, &company_c.id)
            .await,
    );

    // No escopo correto, tudo funciona e nada vazou.
    transition(
        &db,
        &org_a,
        &employee.id,
        OperationalState::Working,
        "legítimo",
    )
    .await
    .expect("transition in own company should be accepted");
    let states_b = service(&db)
        .list_by_company(&org_b.company_id)
        .await
        .expect("list should load");
    assert!(states_b.is_empty());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_inactive_employee_cannot_enter_active_states() {
    let (db, path) = setup_test_db("inactive").await;
    let org = setup_organization(&db, "inactive").await;
    let employee = create_employee(&db, &org.position_id, "Inativo").await;

    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Suspended,
        "suspensão",
    )
    .await
    .expect("suspend should be accepted");
    EmployeeRepository::new(db.pool())
        .deactivate(&employee.id, &org.company_id)
        .await
        .expect("deactivate should be accepted");

    // Inativo: nem reintegração nem trabalho.
    assert_validation_error(
        transition(
            &db,
            &org,
            &employee.id,
            OperationalState::Available,
            "volta",
        )
        .await,
    );
    assert_validation_error(
        transition(
            &db,
            &org,
            &employee.id,
            OperationalState::Working,
            "trabalho",
        )
        .await,
    );
    assert_validation_error(
        service(&db)
            .ensure_can_work(&employee.id, &org.company_id)
            .await,
    );

    // Desligar operacionalmente continua possível.
    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Terminated,
        "desligamento",
    )
    .await
    .expect("suspended -> terminated should be accepted while inactive");
    // Readmissão exige cadastro ativo primeiro.
    assert_validation_error(
        transition(
            &db,
            &org,
            &employee.id,
            OperationalState::Available,
            "readmissão",
        )
        .await,
    );

    EmployeeRepository::new(db.pool())
        .reactivate(&employee.id, &org.company_id)
        .await
        .expect("reactivate should be accepted");
    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Available,
        "readmissão",
    )
    .await
    .expect("terminated -> available should be accepted after reactivation");
    service(&db)
        .ensure_can_work(&employee.id, &org.company_id)
        .await
        .expect("rehired employee can work");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_suspended_and_awaiting_are_blocked() {
    let (db, path) = setup_test_db("blocked").await;
    let org = setup_organization(&db, "blocked").await;
    let employee = create_employee(&db, &org.position_id, "Bloqueado").await;

    service(&db)
        .ensure_can_work(&employee.id, &org.company_id)
        .await
        .expect("available can work");

    transition(&db, &org, &employee.id, OperationalState::Working, "início")
        .await
        .expect("start should be accepted");
    service(&db)
        .ensure_can_work(&employee.id, &org.company_id)
        .await
        .expect("working can work");

    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::AwaitingApproval,
        "revisão",
    )
    .await
    .expect("awaiting should be accepted");
    assert_validation_error(
        service(&db)
            .ensure_can_work(&employee.id, &org.company_id)
            .await,
    );

    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Suspended,
        "suspensão",
    )
    .await
    .expect("suspend should be accepted");
    assert_validation_error(
        service(&db)
            .ensure_can_work(&employee.id, &org.company_id)
            .await,
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_responsibility_chain_skips_unavailable_supervisors() {
    let (db, path) = setup_test_db("chain").await;
    let org = setup_organization(&db, "chain").await;
    let root = create_employee(&db, &org.position_id, "Raiz").await;
    let middle = create_supervised(&db, &org, "Meio", &root.id).await;
    let employee = create_supervised(&db, &org, "Folha", &middle.id).await;

    let resolution = service(&db)
        .resolve_responsibility(&employee.id, &org.company_id)
        .await
        .expect("resolution should load");
    assert_eq!(
        resolution.responsible_employee_id.as_deref(),
        Some(middle.id.as_str())
    );
    assert_eq!(resolution.chain.len(), 2);
    assert!(!resolution.falls_back_to_owner());

    // Superior direto suspenso: a responsabilidade sobe para a raiz.
    transition(
        &db,
        &org,
        &middle.id,
        OperationalState::Suspended,
        "suspensão",
    )
    .await
    .expect("suspend should be accepted");
    let resolution = service(&db)
        .resolve_responsibility(&employee.id, &org.company_id)
        .await
        .expect("resolution should load");
    assert_eq!(
        resolution.responsible_employee_id.as_deref(),
        Some(root.id.as_str())
    );
    assert!(!resolution.chain[0].eligible);
    assert!(resolution.chain[1].eligible);

    // Raiz desligada: ninguém responde, recai sobre o proprietário.
    transition(
        &db,
        &org,
        &root.id,
        OperationalState::Terminated,
        "desligamento",
    )
    .await
    .expect("terminate should be accepted");
    let resolution = service(&db)
        .resolve_responsibility(&employee.id, &org.company_id)
        .await
        .expect("resolution should load");
    assert!(resolution.falls_back_to_owner());

    // Snapshot da transição registra o responsável resolvido no instante.
    let started = transition(&db, &org, &employee.id, OperationalState::Working, "início")
        .await
        .expect("start should be accepted");
    assert_eq!(started.responsible_id, None);

    // Troca de supervisor muda o responsável e fica registrada.
    let new_boss = create_employee(&db, &org.position_id, "NovoChefe").await;
    HierarchyService::new(db.pool())
        .set_supervisor(
            &employee.id,
            &org.company_id,
            Some(&new_boss.id),
            Some("reorganização"),
            None,
        )
        .await
        .expect("supervisor change should be accepted");
    let resolution = service(&db)
        .resolve_responsibility(&employee.id, &org.company_id)
        .await
        .expect("resolution should load");
    assert_eq!(
        resolution.responsible_employee_id.as_deref(),
        Some(new_boss.id.as_str())
    );

    let finished = transition(&db, &org, &employee.id, OperationalState::Available, "fim")
        .await
        .expect("finish should be accepted");
    assert_eq!(
        finished.responsible_id.as_deref(),
        Some(new_boss.id.as_str())
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_department_transfer_preserves_history() {
    let (db, path) = setup_test_db("transfer").await;
    let org = setup_organization(&db, "transfer").await;
    let employee = create_employee(&db, &org.position_id, "Transferido").await;
    transition(&db, &org, &employee.id, OperationalState::Working, "início")
        .await
        .expect("start should be accepted");

    let new_department = DepartmentRepository::new(db.pool())
        .create(
            &org.company_id,
            "DEPT-transfer-2",
            "Departamento Novo",
            None,
        )
        .await
        .expect("Failed to create department");
    let new_position = PositionRepository::new(db.pool())
        .create(&new_department.id, "Cargo Novo", 1, 100, None)
        .await
        .expect("Failed to create position");

    EmployeeRepository::new(db.pool())
        .change_position_with_reason(
            &employee.id,
            &org.company_id,
            &new_position.id,
            Some("transferência"),
        )
        .await
        .expect("position change should be accepted");

    // Mesma matrícula, mesmo estado, histórico intacto.
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Working
    );
    let history = service(&db)
        .history(&employee.id, &org.company_id)
        .await
        .expect("History should load");
    assert_eq!(history.len(), 2);
    assert_eq!(
        history[1].department_id.as_deref(),
        Some(org.department_id.as_str())
    );

    // Nova transição já fotografa o departamento novo.
    let finished = transition(&db, &org, &employee.id, OperationalState::Available, "fim")
        .await
        .expect("finish should be accepted");
    assert_eq!(
        finished.department_id.as_deref(),
        Some(new_department.id.as_str())
    );
    assert_eq!(
        finished.position_id.as_deref(),
        Some(new_position.id.as_str())
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_delegation_link_execution_review_approval() {
    let (db, path) = setup_test_db("delegation").await;
    let org = setup_organization(&db, "delegation").await;
    let supervisor = create_employee(&db, &org.position_id, "Delegante").await;
    let employee = create_supervised(&db, &org, "Delegado", &supervisor.id).await;
    let other = create_employee(&db, &org.position_id, "Terceiro").await;

    let delegation_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description, status) \
         VALUES (?, ?, ?, 'tarefa de teste', 'in_progress')",
    )
    .bind(&delegation_id)
    .bind(&supervisor.id)
    .bind(&employee.id)
    .execute(db.pool())
    .await
    .expect("delegation insert should work");

    let svc = service(&db);
    svc.transition(
        &employee.id,
        &org.company_id,
        OperationalState::Working,
        TransitionOrigin::Executor,
        "execução iniciada",
        None,
        Some(&delegation_id),
    )
    .await
    .expect("execution start should be accepted");
    svc.transition(
        &employee.id,
        &org.company_id,
        OperationalState::AwaitingApproval,
        TransitionOrigin::Employee,
        "revisão pedida",
        Some(&employee.id),
        Some(&delegation_id),
    )
    .await
    .expect("review request should be accepted");
    let approved = svc
        .transition(
            &employee.id,
            &org.company_id,
            OperationalState::Working,
            TransitionOrigin::Supervisor,
            "aprovado pelo responsável",
            Some(&supervisor.id),
            Some(&delegation_id),
        )
        .await
        .expect("approval should be accepted");
    assert_eq!(approved.actor_id.as_deref(), Some(supervisor.id.as_str()));
    assert_eq!(
        approved.responsible_id.as_deref(),
        Some(supervisor.id.as_str())
    );

    let linked = svc
        .history_for_delegation(&delegation_id, &org.company_id)
        .await
        .expect("delegation history should load");
    let states: Vec<OperationalState> = linked.iter().map(|t| t.new_state).collect();
    assert_eq!(
        states,
        vec![
            OperationalState::Working,
            OperationalState::AwaitingApproval,
            OperationalState::Working,
        ]
    );

    // Delegação executada por outro funcionário não pode ser vinculada.
    assert_validation_error(
        svc.transition(
            &other.id,
            &org.company_id,
            OperationalState::Working,
            TransitionOrigin::Executor,
            "execução alheia",
            None,
            Some(&delegation_id),
        )
        .await,
    );
    // Delegação inexistente também é rejeitada.
    assert_validation_error(
        svc.transition(
            &employee.id,
            &org.company_id,
            OperationalState::Available,
            TransitionOrigin::Executor,
            "fim",
            None,
            Some("delegacao-inexistente"),
        )
        .await,
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_recovery_after_restart() {
    let (db, path) = setup_test_db("recovery").await;
    let org = setup_organization(&db, "recovery").await;
    let working = create_employee(&db, &org.position_id, "Trabalhando").await;
    let awaiting = create_employee(&db, &org.position_id, "Aguardando").await;
    let suspended = create_employee(&db, &org.position_id, "Suspenso").await;
    let available = create_employee(&db, &org.position_id, "Disponível").await;

    transition(&db, &org, &working.id, OperationalState::Working, "início")
        .await
        .expect("start should be accepted");
    transition(&db, &org, &awaiting.id, OperationalState::Working, "início")
        .await
        .expect("start should be accepted");
    transition(
        &db,
        &org,
        &awaiting.id,
        OperationalState::AwaitingApproval,
        "revisão",
    )
    .await
    .expect("awaiting should be accepted");
    transition(
        &db,
        &org,
        &suspended.id,
        OperationalState::Suspended,
        "suspensão",
    )
    .await
    .expect("suspend should be accepted");

    // Reinício: fecha e reabre o banco; o estado persiste derivado do histórico.
    db.pool().close().await;
    drop(db);
    let db = Database::open(Path::new(&path))
        .await
        .expect("reopen should work");
    assert_eq!(
        current(&db, &org, &working.id).await,
        OperationalState::Working
    );

    let report = service(&db)
        .recover_after_restart(&org.installation_id)
        .await
        .expect("recovery should work");
    assert_eq!(report.recovered_employee_ids.len(), 2);
    assert!(report.recovered_employee_ids.contains(&working.id));
    assert!(report.recovered_employee_ids.contains(&awaiting.id));
    assert_eq!(report.kept_blocked_employee_ids, vec![suspended.id.clone()]);

    assert_eq!(
        current(&db, &org, &working.id).await,
        OperationalState::Available
    );
    assert_eq!(
        current(&db, &org, &awaiting.id).await,
        OperationalState::Available
    );
    // Suspenso continua bloqueado; disponível não ganha evento novo.
    assert_eq!(
        current(&db, &org, &suspended.id).await,
        OperationalState::Suspended
    );
    let available_history = service(&db)
        .history(&available.id, &org.company_id)
        .await
        .expect("History should load");
    assert_eq!(available_history.len(), 1);

    // A transição de recuperação registra a origem.
    let working_history = service(&db)
        .history(&working.id, &org.company_id)
        .await
        .expect("History should load");
    let last = working_history.last().expect("history not empty");
    assert_eq!(last.origin, TransitionOrigin::Recovery);
    assert_eq!(last.previous_state, Some(OperationalState::Working));

    // Segunda recuperação é no-op.
    let report = service(&db)
        .recover_after_restart(&org.installation_id)
        .await
        .expect("second recovery should work");
    assert!(report.recovered_employee_ids.is_empty());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_transition_writes_audit_trail() {
    let (db, path) = setup_test_db("audit").await;
    let org = setup_organization(&db, "audit").await;
    let employee = create_employee(&db, &org.position_id, "Auditado").await;

    transition(&db, &org, &employee.id, OperationalState::Working, "início")
        .await
        .expect("transition should be accepted");

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'employee' AND entity_id = ? \
           AND action = 'operational_state_changed' AND outcome = 'success' \
           AND installation_id = ? AND company_id = ?",
    )
    .bind(&employee.id)
    .bind(&org.installation_id)
    .bind(&org.company_id)
    .fetch_one(db.pool())
    .await
    .expect("audit query should work");
    // Registro inicial + transição = 2 eventos operacionais auditados.
    assert_eq!(count, 2);

    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_id = ? AND action = 'operational_state_changed' \
         ORDER BY rowid DESC LIMIT 1",
    )
    .bind(&employee.id)
    .fetch_one(db.pool())
    .await
    .expect("metadata query should work");
    assert!(metadata.contains("\"new_state\":\"working\""), "{metadata}");
    assert!(
        metadata.contains("\"previous_state\":\"available\""),
        "{metadata}"
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_migration_031_upgrade_from_legacy_schema() {
    // Banco legado: migrations 001–012 + 024, sem a 031.
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-operational-legacy-{timestamp}.db"));
    let path_str = path.to_string_lossy().to_string();

    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("legacy pool should open");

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
        include_str!("../../migration/024_employee_identity.sql"),
    ] {
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("legacy migration should apply");
    }

    // Organização legada com um funcionário ativo e um inativo.
    sqlx::query(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES ('inst-legacy', 'Legada', '/tmp/legacy', '0.1.0', 'owner-legacy')",
    )
    .execute(&pool)
    .await
    .expect("installation insert");
    sqlx::query(
        "INSERT INTO companies (id, installation_id, name) VALUES ('comp-legacy', 'inst-legacy', 'Empresa Legada')",
    )
    .execute(&pool)
    .await
    .expect("company insert");
    sqlx::query(
        "INSERT INTO departments (id, company_id, name, code) VALUES ('dept-legacy', 'comp-legacy', 'Dept', 'D1')",
    )
    .execute(&pool)
    .await
    .expect("department insert");
    sqlx::query(
        "INSERT INTO positions (id, department_id, name) VALUES ('pos-legacy', 'dept-legacy', 'Cargo')",
    )
    .execute(&pool)
    .await
    .expect("position insert");
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('emp-active', 'pos-legacy', 'Ativo', 'nvidia/test', 'active', 1)",
    )
    .execute(&pool)
    .await
    .expect("active employee insert");
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('emp-inactive', 'pos-legacy', 'Inativo', 'nvidia/test', 'inactive', 0)",
    )
    .execute(&pool)
    .await
    .expect("inactive employee insert");

    // Upgrade: aplica a 031 sobre o banco legado.
    sqlx::raw_sql(include_str!(
        "../../migration/031_employee_operational_state.sql"
    ))
    .execute(&pool)
    .await
    .expect("migration 031 should apply on legacy schema");

    // Backfill: ativo -> disponível; inativo -> desligado.
    let active_state: String = sqlx::query_scalar(
        "SELECT state FROM employee_current_operational_state WHERE employee_id = 'emp-active'",
    )
    .fetch_one(&pool)
    .await
    .expect("active state should exist");
    assert_eq!(active_state, "available");
    let inactive_state: String = sqlx::query_scalar(
        "SELECT state FROM employee_current_operational_state WHERE employee_id = 'emp-inactive'",
    )
    .fetch_one(&pool)
    .await
    .expect("inactive state should exist");
    assert_eq!(inactive_state, "terminated");

    // O serviço opera sobre o banco atualizado, sem perder o legado.
    let svc = OperationalStateService::new(&pool);
    svc.transition(
        "emp-active",
        "comp-legacy",
        OperationalState::Working,
        TransitionOrigin::Owner,
        "primeiro trabalho pós-upgrade",
        None,
        None,
    )
    .await
    .expect("transition after upgrade should work");
    assert_validation_error(
        svc.transition(
            "emp-inactive",
            "comp-legacy",
            OperationalState::Available,
            TransitionOrigin::Owner,
            "volta indevida",
            None,
            None,
        )
        .await,
    );

    // Reaplicação manual da 031 é segura (idempotente, sem duplicar backfill).
    sqlx::raw_sql(include_str!(
        "../../migration/031_employee_operational_state.sql"
    ))
    .execute(&pool)
    .await
    .expect("migration 031 reapply should be safe");
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM employee_operational_events")
        .fetch_one(&pool)
        .await
        .expect("count should work");
    assert_eq!(events, 3);

    pool.close().await;
    cleanup_test_db(&path_str);
}

#[tokio::test]
async fn test_fresh_database_has_migration_031() {
    let (db, path) = setup_test_db("fresh").await;
    let version: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 31 AND success = 1",
    )
    .fetch_one(db.pool())
    .await
    .expect("migrations table should exist");
    assert_eq!(version, 1);
    cleanup_test_db(&path);
}
