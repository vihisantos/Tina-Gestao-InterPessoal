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

/// Insere um evento operacional por SQL direto, sem passar pelo
/// serviço — reproduz a escrita crua das sondas de auditoria. Os
/// snapshots de escopo são explícitos para permitir forjar cada um.
#[allow(clippy::too_many_arguments)]
async fn raw_insert_event(
    db: &Database,
    employee_id: &str,
    installation_id: &str,
    company_id: &str,
    position_id: &str,
    department_id: &str,
    previous_state: Option<&str>,
    new_state: &str,
    responsible_id: Option<&str>,
    delegation_id: Option<&str>,
) -> Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error> {
    sqlx::query(
        "INSERT INTO employee_operational_events \
         (id, employee_id, installation_id, company_id, previous_state, new_state, \
          origin, reason, delegation_id, responsible_id, position_id, department_id) \
         VALUES (?, ?, ?, ?, ?, ?, 'owner', 'escrita direta de teste', ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(employee_id)
    .bind(installation_id)
    .bind(company_id)
    .bind(previous_state)
    .bind(new_state)
    .bind(delegation_id)
    .bind(responsible_id)
    .bind(position_id)
    .bind(department_id)
    .execute(db.pool())
    .await
}

/// Atalho de [`raw_insert_event`] com o escopo correto da organização.
async fn raw_insert_event_in_org(
    db: &Database,
    org: &Org,
    employee_id: &str,
    previous_state: Option<&str>,
    new_state: &str,
    responsible_id: Option<&str>,
    delegation_id: Option<&str>,
) -> Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error> {
    raw_insert_event(
        db,
        employee_id,
        &org.installation_id,
        &org.company_id,
        &org.position_id,
        &org.department_id,
        previous_state,
        new_state,
        responsible_id,
        delegation_id,
    )
    .await
}

/// Insere uma delegação executada por `delegado_id` no estado dado.
async fn insert_delegation(
    db: &Database,
    delegante_id: &str,
    delegado_id: &str,
    status: &str,
) -> String {
    let delegation_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description, status) \
         VALUES (?, ?, ?, 'tarefa de teste', ?)",
    )
    .bind(&delegation_id)
    .bind(delegante_id)
    .bind(delegado_id)
    .bind(status)
    .execute(db.pool())
    .await
    .expect("delegation insert should work");
    delegation_id
}

async fn set_delegation_status(db: &Database, delegation_id: &str, status: &str) {
    sqlx::query("UPDATE delegations SET status = ? WHERE id = ?")
        .bind(status)
        .bind(delegation_id)
        .execute(db.pool())
        .await
        .expect("delegation status update should work");
}

async fn event_count(db: &Database, employee_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM employee_operational_events WHERE employee_id = ?")
        .bind(employee_id)
        .fetch_one(db.pool())
        .await
        .expect("event count should load")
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
async fn test_approval_without_delegation_inherits_link() {
    let (db, path) = setup_test_db("approval-inherits").await;
    let org = setup_organization(&db, "approval-inherits").await;
    let supervisor = create_employee(&db, &org.position_id, "Delegante").await;
    let employee = create_supervised(&db, &org, "Delegado", &supervisor.id).await;
    let delegation_id = insert_delegation(&db, &supervisor.id, &employee.id, "in_progress").await;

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

    // Aprovar sem informar a delegação herda o elo da entrada: a
    // decisão não some do histórico da delegação.
    let approved = svc
        .transition(
            &employee.id,
            &org.company_id,
            OperationalState::Working,
            TransitionOrigin::Owner,
            "aprovado após revisão",
            None,
            None,
        )
        .await
        .expect("approval without delegation should inherit the link");
    assert_eq!(
        approved.delegation_id.as_deref(),
        Some(delegation_id.as_str())
    );

    // Encerrar o trabalho sem informar a delegação também herda o
    // elo da execução vigente.
    let finished = svc
        .transition(
            &employee.id,
            &org.company_id,
            OperationalState::Available,
            TransitionOrigin::Owner,
            "trabalho encerrado",
            None,
            None,
        )
        .await
        .expect("finish without delegation should inherit the link");
    assert_eq!(
        finished.delegation_id.as_deref(),
        Some(delegation_id.as_str())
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
            OperationalState::Available,
        ],
        "history_for_delegation must show entry and decision"
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_rejection_without_delegation_inherits_link() {
    let (db, path) = setup_test_db("rejection-inherits").await;
    let org = setup_organization(&db, "rejection-inherits").await;
    let supervisor = create_employee(&db, &org.position_id, "Delegante").await;
    let employee = create_supervised(&db, &org, "Delegado", &supervisor.id).await;
    let delegation_id = insert_delegation(&db, &supervisor.id, &employee.id, "in_progress").await;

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

    let rejected = svc
        .transition(
            &employee.id,
            &org.company_id,
            OperationalState::Available,
            TransitionOrigin::Owner,
            "recusado: entrega fora do pedido",
            None,
            None,
        )
        .await
        .expect("rejection without delegation should inherit the link");
    assert_eq!(
        rejected.delegation_id.as_deref(),
        Some(delegation_id.as_str())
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
            OperationalState::Available,
        ]
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_different_delegation_on_decision_rejected() {
    let (db, path) = setup_test_db("decision-mismatch").await;
    let org = setup_organization(&db, "decision-mismatch").await;
    let supervisor = create_employee(&db, &org.position_id, "Delegante").await;
    let employee = create_supervised(&db, &org, "Delegado", &supervisor.id).await;
    let delegation_id = insert_delegation(&db, &supervisor.id, &employee.id, "in_progress").await;
    let other_delegation =
        insert_delegation(&db, &supervisor.id, &employee.id, "in_progress").await;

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

    // Trocar o elo na decisão é rejeitado sem gravar evento: o elo é
    // o mesmo da entrada.
    let before = event_count(&db, &employee.id).await;
    assert_validation_error(
        svc.transition(
            &employee.id,
            &org.company_id,
            OperationalState::Working,
            TransitionOrigin::Owner,
            "aprovado com outra delegação",
            None,
            Some(&other_delegation),
        )
        .await,
    );
    assert_eq!(event_count(&db, &employee.id).await, before);
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::AwaitingApproval
    );

    // A delegação da entrada continua aceita.
    let approved = svc
        .transition(
            &employee.id,
            &org.company_id,
            OperationalState::Working,
            TransitionOrigin::Owner,
            "aprovado após revisão",
            None,
            Some(&delegation_id),
        )
        .await
        .expect("approval with the entry delegation should be accepted");
    assert_eq!(
        approved.delegation_id.as_deref(),
        Some(delegation_id.as_str())
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_terminal_delegations_cannot_sustain_execution_or_approval() {
    let (db, path) = setup_test_db("terminal-delegation").await;
    let org = setup_organization(&db, "terminal-delegation").await;
    let supervisor = create_employee(&db, &org.position_id, "Delegante").await;
    let employee = create_supervised(&db, &org, "Delegado", &supervisor.id).await;

    let svc = service(&db);
    // Cancelada, falhada e concluída não iniciam execução, e a
    // rejeição não grava evento.
    for status in ["cancelled", "failed", "completed"] {
        let delegation_id = insert_delegation(&db, &supervisor.id, &employee.id, status).await;
        let before = event_count(&db, &employee.id).await;
        assert_validation_error(
            svc.transition(
                &employee.id,
                &org.company_id,
                OperationalState::Working,
                TransitionOrigin::Executor,
                "execução com delegação final",
                None,
                Some(&delegation_id),
            )
            .await,
        );
        assert_eq!(
            event_count(&db, &employee.id).await,
            before,
            "status {status} must not record an event"
        );
    }
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Available
    );

    // Delegação concluída durante a execução: pedir aprovação é
    // rejeitado, mas a conclusão registra o fim com o mesmo elo.
    let delegation_id = insert_delegation(&db, &supervisor.id, &employee.id, "in_progress").await;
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
    set_delegation_status(&db, &delegation_id, "completed").await;
    assert_validation_error(
        svc.transition(
            &employee.id,
            &org.company_id,
            OperationalState::AwaitingApproval,
            TransitionOrigin::Employee,
            "revisão de delegação concluída",
            Some(&employee.id),
            None,
        )
        .await,
    );
    let finished = svc
        .transition(
            &employee.id,
            &org.company_id,
            OperationalState::Available,
            TransitionOrigin::Executor,
            "execução concluída",
            None,
            Some(&delegation_id),
        )
        .await
        .expect("conclusion may link the completed delegation");
    assert_eq!(
        finished.delegation_id.as_deref(),
        Some(delegation_id.as_str())
    );

    // Delegação cancelada enquanto aguardava aprovação: aprovar é
    // rejeitado, mas recusar encerra a execução com o elo — ninguém
    // fica preso em `awaiting_approval`.
    let cancelled_id = insert_delegation(&db, &supervisor.id, &employee.id, "in_progress").await;
    svc.transition(
        &employee.id,
        &org.company_id,
        OperationalState::Working,
        TransitionOrigin::Executor,
        "execução iniciada",
        None,
        Some(&cancelled_id),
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
        Some(&cancelled_id),
    )
    .await
    .expect("review request should be accepted");
    set_delegation_status(&db, &cancelled_id, "cancelled").await;
    assert_validation_error(
        svc.transition(
            &employee.id,
            &org.company_id,
            OperationalState::Working,
            TransitionOrigin::Owner,
            "aprovado",
            None,
            None,
        )
        .await,
    );
    let rejected = svc
        .transition(
            &employee.id,
            &org.company_id,
            OperationalState::Available,
            TransitionOrigin::Owner,
            "delegação cancelada: execução encerrada",
            None,
            None,
        )
        .await
        .expect("rejection must close the cancelled execution");
    assert_eq!(
        rejected.delegation_id.as_deref(),
        Some(cancelled_id.as_str())
    );
    let linked = svc
        .history_for_delegation(&cancelled_id, &org.company_id)
        .await
        .expect("delegation history should load");
    let states: Vec<OperationalState> = linked.iter().map(|t| t.new_state).collect();
    assert_eq!(
        states,
        vec![
            OperationalState::Working,
            OperationalState::AwaitingApproval,
            OperationalState::Available,
        ]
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

// -- Regressões da auditoria independente da PR #126 (F1–F6) ----------
//
// Cada teste abaixo reproduz, por SQL direto ou pelo serviço, um
// cenário das sondas da auditoria que furava uma invariante declarada
// e prova a rejeição/resolução correta após a correção.

#[tokio::test]
async fn test_sql_direct_forbidden_jumps_rejected_by_database() {
    // F1: a matriz de transições vale no banco, não só no Rust.
    let (db, path) = setup_test_db("sql-matrix").await;
    let org = setup_organization(&db, "sql-matrix").await;
    let employee = create_employee(&db, &org.position_id, "Matriz").await;

    // Salto proibido disponível → aguardando aprovação via SQL direto.
    let jump = raw_insert_event_in_org(
        &db,
        &org,
        &employee.id,
        Some("available"),
        "awaiting_approval",
        None,
        None,
    )
    .await;
    assert!(
        jump.is_err(),
        "available -> awaiting_approval must be rejected"
    );
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Available
    );
    assert_eq!(event_count(&db, &employee.id).await, 1);

    // Par permitido via SQL direto continua aceito (guard não bloqueia
    // o fluxo legítimo).
    raw_insert_event_in_org(
        &db,
        &org,
        &employee.id,
        Some("available"),
        "working",
        None,
        None,
    )
    .await
    .expect("available -> working is allowed");
    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::AwaitingApproval,
        "revisão",
    )
    .await
    .expect("awaiting should be accepted");
    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Suspended,
        "suspensão",
    )
    .await
    .expect("suspend should be accepted");

    // O salto central do bloqueio de suspensos: suspenso → trabalhando
    // sem passar por disponível, via SQL direto.
    let bypass = raw_insert_event_in_org(
        &db,
        &org,
        &employee.id,
        Some("suspended"),
        "working",
        None,
        None,
    )
    .await;
    assert!(bypass.is_err(), "suspended -> working must be rejected");
    let bypass2 = raw_insert_event_in_org(
        &db,
        &org,
        &employee.id,
        Some("suspended"),
        "awaiting_approval",
        None,
        None,
    )
    .await;
    assert!(
        bypass2.is_err(),
        "suspended -> awaiting_approval must be rejected"
    );
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Suspended
    );
    service(&db)
        .ensure_can_work(&employee.id, &org.company_id)
        .await
        .expect_err("suspended employee stays blocked");

    // Reintegração pelo caminho permitido.
    raw_insert_event_in_org(
        &db,
        &org,
        &employee.id,
        Some("suspended"),
        "available",
        None,
        None,
    )
    .await
    .expect("suspended -> available is allowed");

    // De desligado só se sai para disponível, também via SQL direto.
    transition(
        &db,
        &org,
        &employee.id,
        OperationalState::Terminated,
        "desligamento",
    )
    .await
    .expect("terminate should be accepted");
    for target in ["working", "suspended", "awaiting_approval"] {
        let jump = raw_insert_event_in_org(
            &db,
            &org,
            &employee.id,
            Some("terminated"),
            target,
            None,
            None,
        )
        .await;
        assert!(jump.is_err(), "terminated -> {target} must be rejected");
    }
    raw_insert_event_in_org(
        &db,
        &org,
        &employee.id,
        Some("terminated"),
        "available",
        None,
        None,
    )
    .await
    .expect("terminated -> available is allowed");

    // Só os eventos aceitos existem: inicial, trabalho cru, revisão,
    // suspensão, reintegração crua, desligamento e readmissão crua.
    assert_eq!(event_count(&db, &employee.id).await, 7);
    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_sql_direct_forged_scope_rejected_and_recovery_works() {
    // F2: snapshots de escopo forjados são rejeitados no banco e a
    // recuperação após reinício não é envenenada.
    let (db, path) = setup_test_db("sql-scope").await;
    let org_a = setup_organization(&db, "scope-a").await;
    let org_b = setup_organization(&db, "scope-b").await;
    let boss = create_employee(&db, &org_a.position_id, "Chefe").await;
    let employee = create_supervised(&db, &org_a, "Escopo", &boss.id).await;

    // Empresa de outra organização.
    let forged_company = raw_insert_event(
        &db,
        &employee.id,
        &org_a.installation_id,
        &org_b.company_id,
        &org_a.position_id,
        &org_a.department_id,
        Some("available"),
        "working",
        Some(&boss.id),
        None,
    )
    .await;
    assert!(
        forged_company.is_err(),
        "forged company_id must be rejected"
    );

    // Instalação forjada.
    let forged_installation = raw_insert_event(
        &db,
        &employee.id,
        &org_b.installation_id,
        &org_a.company_id,
        &org_a.position_id,
        &org_a.department_id,
        Some("available"),
        "working",
        Some(&boss.id),
        None,
    )
    .await;
    assert!(
        forged_installation.is_err(),
        "forged installation_id must be rejected"
    );

    // Cargo e departamento forjados.
    let forged_position = raw_insert_event(
        &db,
        &employee.id,
        &org_a.installation_id,
        &org_a.company_id,
        &org_b.position_id,
        &org_a.department_id,
        Some("available"),
        "working",
        Some(&boss.id),
        None,
    )
    .await;
    assert!(
        forged_position.is_err(),
        "forged position_id must be rejected"
    );
    let forged_department = raw_insert_event(
        &db,
        &employee.id,
        &org_a.installation_id,
        &org_a.company_id,
        &org_a.position_id,
        &org_b.department_id,
        Some("available"),
        "working",
        Some(&boss.id),
        None,
    )
    .await;
    assert!(
        forged_department.is_err(),
        "forged department_id must be rejected"
    );

    // Responsável forjado: o próprio funcionário, ou NULL havendo
    // responsável elegível, também não nasce.
    let forged_responsible = raw_insert_event_in_org(
        &db,
        &org_a,
        &employee.id,
        Some("available"),
        "working",
        Some(&employee.id),
        None,
    )
    .await;
    assert!(
        forged_responsible.is_err(),
        "self as responsible must be rejected"
    );
    let missing_responsible = raw_insert_event_in_org(
        &db,
        &org_a,
        &employee.id,
        Some("available"),
        "working",
        None,
        None,
    )
    .await;
    assert!(
        missing_responsible.is_err(),
        "NULL responsible with an eligible supervisor must be rejected"
    );

    // Nada foi gravado e a view segue reportando o escopo real.
    assert_eq!(event_count(&db, &employee.id).await, 1);
    let snapshot = service(&db)
        .current_state(&employee.id, &org_a.company_id)
        .await
        .expect("current state should load");
    assert_eq!(snapshot.last_transition.company_id, org_a.company_id);
    assert_eq!(
        snapshot.last_transition.installation_id,
        org_a.installation_id
    );

    // Com o escopo íntegro, a recuperação após reinício funciona:
    // execução interrompida volta a disponível sem abortar.
    transition(
        &db,
        &org_a,
        &employee.id,
        OperationalState::Working,
        "início",
    )
    .await
    .expect("start should be accepted");
    let report = service(&db)
        .recover_after_restart(&org_a.installation_id)
        .await
        .expect("recovery must not abort");
    assert!(report.recovered_employee_ids.contains(&employee.id));
    assert_eq!(
        current(&db, &org_a, &employee.id).await,
        OperationalState::Available
    );

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_responsibility_chain_with_supervision_cycle() {
    // F3: ciclo de supervisão forjado por SQL direto não gera cadeia
    // infinita nem auto-aprovação.
    let (db, path) = setup_test_db("cycle").await;
    let org = setup_organization(&db, "cycle").await;

    // Ciclo A1 ↔ A2 (a hierarquia previne no caminho normal; o SQL
    // direto contorna a prevenção, como na sonda da auditoria).
    let a1 = create_employee(&db, &org.position_id, "A1").await;
    let a2 = create_supervised(&db, &org, "A2", &a1.id).await;
    sqlx::query("UPDATE employees SET supervisor_id = ? WHERE id = ?")
        .bind(&a2.id)
        .bind(&a1.id)
        .execute(db.pool())
        .await
        .expect("forged cycle update should apply");

    let resolution = service(&db)
        .resolve_responsibility(&a1.id, &org.company_id)
        .await
        .expect("resolution should load");
    assert_eq!(
        resolution.chain.len(),
        1,
        "cycle must stop at the first repeat"
    );
    assert_eq!(resolution.chain[0].employee_id, a2.id);
    assert!(
        resolution
            .chain
            .iter()
            .all(|link| link.employee_id != a1.id),
        "employee must never appear in their own chain"
    );
    assert_eq!(
        resolution.responsible_employee_id.as_deref(),
        Some(a2.id.as_str())
    );

    // Com A2 suspenso, o responsável NÃO é o próprio A1: recai sobre
    // o proprietário.
    transition(&db, &org, &a2.id, OperationalState::Suspended, "suspensão")
        .await
        .expect("suspend should be accepted");
    let resolution = service(&db)
        .resolve_responsibility(&a1.id, &org.company_id)
        .await
        .expect("resolution should load");
    assert!(resolution.falls_back_to_owner());
    assert_eq!(resolution.chain.len(), 1);
    assert!(!resolution.chain[0].eligible);

    // O snapshot da transição de A1 registra o fallback, não A1.
    let started = transition(&db, &org, &a1.id, OperationalState::Working, "início")
        .await
        .expect("start should be accepted");
    assert_eq!(started.responsible_id, None);

    // Ciclo mais longo resolve para o próximo responsável válido
    // antes do elo repetido: B1 → B3 (suspenso) → B2 (válido) → B1.
    let b1 = create_employee(&db, &org.position_id, "B1").await;
    let b2 = create_supervised(&db, &org, "B2", &b1.id).await;
    let b3 = create_supervised(&db, &org, "B3", &b2.id).await;
    sqlx::query("UPDATE employees SET supervisor_id = ? WHERE id = ?")
        .bind(&b3.id)
        .bind(&b1.id)
        .execute(db.pool())
        .await
        .expect("forged cycle update should apply");
    transition(&db, &org, &b3.id, OperationalState::Suspended, "suspensão")
        .await
        .expect("suspend should be accepted");
    let resolution = service(&db)
        .resolve_responsibility(&b1.id, &org.company_id)
        .await
        .expect("resolution should load");
    let chain_ids: Vec<&str> = resolution
        .chain
        .iter()
        .map(|link| link.employee_id.as_str())
        .collect();
    assert_eq!(chain_ids, vec![b3.id.as_str(), b2.id.as_str()]);
    assert_eq!(
        resolution.responsible_employee_id.as_deref(),
        Some(b2.id.as_str())
    );

    // Auto-supervisão: cadeia vazia, responsabilidade do proprietário.
    let solo = create_employee(&db, &org.position_id, "Solo").await;
    sqlx::query("UPDATE employees SET supervisor_id = ? WHERE id = ?")
        .bind(&solo.id)
        .bind(&solo.id)
        .execute(db.pool())
        .await
        .expect("forged self-supervision should apply");
    let resolution = service(&db)
        .resolve_responsibility(&solo.id, &org.company_id)
        .await
        .expect("resolution should load");
    assert!(resolution.chain.is_empty());
    assert!(resolution.falls_back_to_owner());

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_sql_direct_forged_initial_state_rejected() {
    // F4: sem eventos prévios, o estado inicial precisa ser o
    // derivado do cadastro.
    let (db, path) = setup_test_db("sql-initial").await;
    let org = setup_organization(&db, "sql-initial").await;

    // Remove o trigger de registro inicial para simular um funcionário
    // sem eventos (no fluxo normal ele nasce com o inicial).
    sqlx::query("DROP TRIGGER employee_operational_events_initial")
        .execute(db.pool())
        .await
        .expect("drop initial trigger");

    let employee = create_employee(&db, &org.position_id, "SemInicial").await;
    assert_eq!(event_count(&db, &employee.id).await, 0);

    for forged in ["suspended", "working", "terminated", "awaiting_approval"] {
        let insert =
            raw_insert_event_in_org(&db, &org, &employee.id, None, forged, None, None).await;
        assert!(
            insert.is_err(),
            "forged initial state {forged} must be rejected for an active employee"
        );
    }
    raw_insert_event_in_org(&db, &org, &employee.id, None, "available", None, None)
        .await
        .expect("derived initial state should be accepted");
    assert_eq!(
        current(&db, &org, &employee.id).await,
        OperationalState::Available
    );

    // Inativo: o único inicial aceito é 'terminated'.
    let inactive = create_employee(&db, &org.position_id, "SemInicialInativo").await;
    EmployeeRepository::new(db.pool())
        .deactivate(&inactive.id, &org.company_id)
        .await
        .expect("deactivate should be accepted");
    assert_eq!(event_count(&db, &inactive.id).await, 0);
    let insert =
        raw_insert_event_in_org(&db, &org, &inactive.id, None, "available", None, None).await;
    assert!(
        insert.is_err(),
        "available initial must be rejected for an inactive employee"
    );
    raw_insert_event_in_org(&db, &org, &inactive.id, None, "terminated", None, None)
        .await
        .expect("terminated initial should be accepted for an inactive employee");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_delegation_from_other_company_rejected() {
    // F5: o vínculo com a delegação confere a empresa da delegação,
    // no serviço e no banco.
    let (db, path) = setup_test_db("delegation-scope").await;
    let org_a = setup_organization(&db, "dlg-a").await;

    // Segunda empresa na mesma instalação, com delegante próprio.
    let company_b = CompanyRepository::new(db.pool())
        .create(&org_a.installation_id, "Empresa dlg-b")
        .await
        .expect("company B should be created");
    let department_b = DepartmentRepository::new(db.pool())
        .create(&company_b.id, "DEPT-dlg-b", "Departamento dlg-b", None)
        .await
        .expect("department B should be created");
    let position_b = PositionRepository::new(db.pool())
        .create(&department_b.id, "Cargo dlg-b", 1, 100, None)
        .await
        .expect("position B should be created");
    let delegante_b = create_employee(&db, &position_b.id, "DeleganteB").await;

    let boss_a = create_employee(&db, &org_a.position_id, "ChefeA").await;
    let employee = create_supervised(&db, &org_a, "DelegadoA", &boss_a.id).await;

    // Delegação cross-company: a FK permite criá-la; o vínculo não.
    let cross_delegation = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description, status) \
         VALUES (?, ?, ?, 'tarefa cross-company', 'in_progress')",
    )
    .bind(&cross_delegation)
    .bind(&delegante_b.id)
    .bind(&employee.id)
    .execute(db.pool())
    .await
    .expect("cross-company delegation insert should work (FK allows it)");

    assert_validation_error(
        service(&db)
            .transition(
                &employee.id,
                &org_a.company_id,
                OperationalState::Working,
                TransitionOrigin::Executor,
                "execução cross-company",
                None,
                Some(&cross_delegation),
            )
            .await,
    );
    assert_eq!(
        current(&db, &org_a, &employee.id).await,
        OperationalState::Available
    );

    // SQL direto com a mesma delegação também é rejeitado no banco.
    let raw = raw_insert_event_in_org(
        &db,
        &org_a,
        &employee.id,
        Some("available"),
        "working",
        Some(&boss_a.id),
        Some(&cross_delegation),
    )
    .await;
    assert!(
        raw.is_err(),
        "event with cross-company delegation must be rejected"
    );

    // Delegação da mesma empresa segue vinculável.
    let own_delegation = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description, status) \
         VALUES (?, ?, ?, 'tarefa própria', 'in_progress')",
    )
    .bind(&own_delegation)
    .bind(&boss_a.id)
    .bind(&employee.id)
    .execute(db.pool())
    .await
    .expect("own delegation insert should work");
    service(&db)
        .transition(
            &employee.id,
            &org_a.company_id,
            OperationalState::Working,
            TransitionOrigin::Executor,
            "execução própria",
            None,
            Some(&own_delegation),
        )
        .await
        .expect("own-company delegation should link");

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_initial_responsible_snapshot_resolves_chain() {
    // F6: o snapshot de responsável do registro inicial é a cadeia
    // resolvida, não o supervisor bruto.
    let (db, path) = setup_test_db("initial-responsible").await;
    let org = setup_organization(&db, "initial-responsible").await;
    let root = create_employee(&db, &org.position_id, "Raiz").await;
    let middle = create_supervised(&db, &org, "Meio", &root.id).await;

    // Supervisor direto suspenso: o inicial do subordinado resolve
    // para a raiz.
    transition(
        &db,
        &org,
        &middle.id,
        OperationalState::Suspended,
        "suspensão",
    )
    .await
    .expect("suspend should be accepted");
    let leaf = EmployeeRepository::new(db.pool())
        .create(&org.position_id, "Folha", None, Some(&middle.id))
        .await
        .expect("leaf should be created");
    let snapshot = service(&db)
        .current_state(&leaf.id, &org.company_id)
        .await
        .expect("current state should load");
    assert_eq!(snapshot.last_transition.previous_state, None);
    assert_eq!(
        snapshot.last_transition.responsible_id.as_deref(),
        Some(root.id.as_str()),
        "initial snapshot must skip the suspended supervisor"
    );

    // Sem nenhum superior apto, o inicial registra o fallback ao
    // proprietário (NULL), não o supervisor suspenso.
    transition(
        &db,
        &org,
        &root.id,
        OperationalState::Suspended,
        "suspensão",
    )
    .await
    .expect("suspend should be accepted");
    let orphan = EmployeeRepository::new(db.pool())
        .create(&org.position_id, "Órfão", None, Some(&middle.id))
        .await
        .expect("orphan should be created");
    let snapshot = service(&db)
        .current_state(&orphan.id, &org.company_id)
        .await
        .expect("current state should load");
    assert_eq!(snapshot.last_transition.responsible_id, None);

    cleanup_test_db(&path);
}

#[tokio::test]
async fn test_backfill_responsible_snapshot_resolves_chain() {
    // F6 (backfill): no upgrade, o responsável gravado é a cadeia
    // resolvida — superior inativo é pulado.
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-operational-backfill-{timestamp}.db"));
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

    sqlx::query(
        "INSERT INTO installations (id, name, root_path, version, owner_uuid) \
         VALUES ('inst-bf', 'Legada', '/tmp/backfill', '0.1.0', 'owner-bf')",
    )
    .execute(&pool)
    .await
    .expect("installation insert");
    sqlx::query(
        "INSERT INTO companies (id, installation_id, name) VALUES ('comp-bf', 'inst-bf', 'Empresa BF')",
    )
    .execute(&pool)
    .await
    .expect("company insert");
    sqlx::query(
        "INSERT INTO departments (id, company_id, name, code) VALUES ('dept-bf', 'comp-bf', 'Dept', 'D1')",
    )
    .execute(&pool)
    .await
    .expect("department insert");
    sqlx::query(
        "INSERT INTO positions (id, department_id, name) VALUES ('pos-bf', 'dept-bf', 'Cargo')",
    )
    .execute(&pool)
    .await
    .expect("position insert");
    // Raiz ativa ← meio inativo ← folha ativa; mais um inativo solto.
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('emp-root', 'pos-bf', 'Raiz', 'nvidia/test', 'active', 1)",
    )
    .execute(&pool)
    .await
    .expect("root insert");
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active, supervisor_id) \
         VALUES ('emp-mid', 'pos-bf', 'Meio', 'nvidia/test', 'inactive', 0, 'emp-root')",
    )
    .execute(&pool)
    .await
    .expect("mid insert");
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active, supervisor_id) \
         VALUES ('emp-leaf', 'pos-bf', 'Folha', 'nvidia/test', 'active', 1, 'emp-mid')",
    )
    .execute(&pool)
    .await
    .expect("leaf insert");
    sqlx::query(
        "INSERT INTO employees (id, position_id, name, model_config, status, is_active) \
         VALUES ('emp-lone', 'pos-bf', 'Solto', 'nvidia/test', 'inactive', 0)",
    )
    .execute(&pool)
    .await
    .expect("lone insert");

    sqlx::raw_sql(include_str!(
        "../../migration/031_employee_operational_state.sql"
    ))
    .execute(&pool)
    .await
    .expect("migration 031 should apply on legacy schema");

    let leaf_responsible: Option<String> = sqlx::query_scalar(
        "SELECT responsible_id FROM employee_current_operational_state WHERE employee_id = 'emp-leaf'",
    )
    .fetch_one(&pool)
    .await
    .expect("leaf state should exist");
    assert_eq!(
        leaf_responsible.as_deref(),
        Some("emp-root"),
        "backfill must skip the inactive supervisor"
    );
    let mid_responsible: Option<String> = sqlx::query_scalar(
        "SELECT responsible_id FROM employee_current_operational_state WHERE employee_id = 'emp-mid'",
    )
    .fetch_one(&pool)
    .await
    .expect("mid state should exist");
    assert_eq!(mid_responsible.as_deref(), Some("emp-root"));
    let root_responsible: Option<String> = sqlx::query_scalar(
        "SELECT responsible_id FROM employee_current_operational_state WHERE employee_id = 'emp-root'",
    )
    .fetch_one(&pool)
    .await
    .expect("root state should exist");
    assert_eq!(root_responsible, None);

    // Reaplicação continua idempotente com os novos guards.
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
    assert_eq!(events, 4);

    pool.close().await;
    cleanup_test_db(&path_str);
}
