//! Isolamento entre instalações independentes e entre empresas da mesma instalação.
//!
//! Cenário A/B: um único arquivo SQLite contém duas instalações com proprietários
//! diferentes. O proprietário A conhece os IDs da instalação B e tenta usá-los em
//! todos os caminhos de RH. Nenhuma operação deve ler ou alterar dados de B.

use crate::infra::{
    AssignmentService, CompanyRepository, DepartmentRepository, EmployeeRepository,
    HierarchyService, InstallationRepository, PositionRepository,
};
use crate::TinaApp;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

struct Org {
    company_id: String,
    department_id: String,
    position_id: String,
    employee1_id: String,
    employee2_id: String,
}

struct Fixture {
    app_a: TinaApp,
    app_b: TinaApp,
    a: Org,
    b: Org,
    _path: PathBuf,
}

fn temp_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "tina-isolation-{}-{}-{}.db",
        label,
        nanos,
        Uuid::new_v4()
    ))
}

async fn build_org(app: &TinaApp, prefix: &str, company_name: &str) -> Org {
    let pool = app.database().pool();
    let installation_id = app.config().installation_id.clone();

    let company = CompanyRepository::new(pool)
        .create(&installation_id, company_name)
        .await
        .unwrap();
    let department = DepartmentRepository::new(pool)
        .create(
            &company.id,
            &format!("{prefix}-DEPT"),
            &format!("Departamento {prefix}"),
            None,
        )
        .await
        .unwrap();
    let position = PositionRepository::new(pool)
        .create(&department.id, &format!("Cargo {prefix}"), 1, 100, None)
        .await
        .unwrap();

    let employee1 = app
        .owner_create_employee(&position.id, &format!("{prefix}1"), None, None)
        .await
        .unwrap();
    let employee2 = app
        .owner_create_employee(&position.id, &format!("{prefix}2"), None, None)
        .await
        .unwrap();

    Org {
        company_id: company.id,
        department_id: department.id,
        position_id: position.id,
        employee1_id: employee1.id,
        employee2_id: employee2.id,
    }
}

async fn fixture() -> Fixture {
    let path = temp_path("ab");
    let app_a = TinaApp::initialize_at(&path, "installation-a", "owner-a")
        .await
        .unwrap();

    // A instalação B é criada no MESMO arquivo: é assim que um ID conhecido
    // de outra instalação pode realmente chegar ao proprietário A.
    InstallationRepository::new(app_a.database().pool())
        .create_with_id("Tina B", "installation-b", "owner-b")
        .await
        .unwrap();

    let app_b = TinaApp::initialize_at(&path, "installation-b", "owner-b")
        .await
        .unwrap();
    app_a.unlock_owner_for_test().unwrap();
    app_b.unlock_owner_for_test().unwrap();

    let a = build_org(&app_a, "A", "Empresa A").await;
    let b = build_org(&app_b, "B", "Empresa B").await;

    Fixture {
        app_a,
        app_b,
        a,
        b,
        _path: path,
    }
}

async fn employee_name(app: &TinaApp, employee_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT name FROM employees WHERE id = ?")
        .bind(employee_id)
        .fetch_optional(app.database().pool())
        .await
        .unwrap()
}

async fn employee_position(app: &TinaApp, employee_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT position_id FROM employees WHERE id = ?")
        .bind(employee_id)
        .fetch_optional(app.database().pool())
        .await
        .unwrap()
}

async fn employee_status(app: &TinaApp, employee_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT status FROM employees WHERE id = ?")
        .bind(employee_id)
        .fetch_optional(app.database().pool())
        .await
        .unwrap()
}

async fn employee_supervisor(app: &TinaApp, employee_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT supervisor_id FROM employees WHERE id = ?")
        .bind(employee_id)
        .fetch_optional(app.database().pool())
        .await
        .unwrap()
        .flatten()
}

#[tokio::test]
async fn installation_a_cannot_read_or_mutate_installation_b() {
    let f = fixture().await;
    let inst_a = f.app_a.config().installation_id.clone();
    let inst_b = f.app_b.config().installation_id.clone();
    let repo_a = EmployeeRepository::new(f.app_a.database().pool());
    let repo_b = EmployeeRepository::new(f.app_b.database().pool());

    // A lista somente os próprios funcionários.
    let listed_company = repo_a
        .list_by_company_in_installation(&f.a.company_id, &inst_a, false)
        .await
        .unwrap();
    assert_eq!(listed_company.len(), 2);
    assert!(listed_company
        .iter()
        .all(|e| e.id == f.a.employee1_id || e.id == f.a.employee2_id));

    let listed_department = repo_a
        .list_by_department_in_installation(&f.a.department_id, &f.a.company_id, &inst_a, false)
        .await
        .unwrap();
    assert_eq!(listed_department.len(), 2);

    // Nenhuma leitura direta de B por ID conhecido.
    assert!(repo_a
        .find_by_id_in_installation(&f.b.employee1_id, &inst_a)
        .await
        .is_err());
    assert!(repo_a
        .find_by_id_optional_in_installation(&f.b.employee1_id, &inst_a)
        .await
        .unwrap()
        .is_none());
    assert!(repo_a
        .list_subordinates_in_installation(&f.b.employee1_id, &inst_a)
        .await
        .unwrap()
        .is_empty());

    // Todas as escritas de A sobre B são negadas.
    assert!(f
        .app_a
        .owner_update_employee_info(&f.b.employee1_id, "INVASOR", None)
        .await
        .is_err());
    assert!(f
        .app_a
        .owner_update_employee_responsibilities(&f.b.employee1_id, Some("invasão"))
        .await
        .is_err());
    assert!(f
        .app_a
        .owner_deactivate_employee(&f.b.employee1_id)
        .await
        .is_err());
    assert!(f
        .app_a
        .owner_reactivate_employee(&f.b.employee1_id)
        .await
        .is_err());
    assert!(f
        .app_a
        .owner_change_employee_position(&f.b.employee1_id, &f.a.position_id, None)
        .await
        .is_err());
    assert!(f
        .app_a
        .owner_update_employee_supervisor(&f.b.employee1_id, Some(&f.a.employee1_id))
        .await
        .is_err());

    // Criação com cargo de B ou supervisor de B também é negada.
    let before_a: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM employees e JOIN positions p ON e.position_id = p.id \
         JOIN departments d ON p.department_id = d.id JOIN companies c ON d.company_id = c.id \
         WHERE c.installation_id = ?",
    )
    .bind(&inst_a)
    .fetch_one(f.app_a.database().pool())
    .await
    .unwrap();
    assert!(f
        .app_a
        .owner_create_employee(&f.b.position_id, "Invasor Cargo B", None, None)
        .await
        .is_err());
    assert!(f
        .app_a
        .owner_create_employee(
            &f.a.position_id,
            "Invasor Supervisor B",
            None,
            Some(&f.b.employee1_id)
        )
        .await
        .is_err());
    let after_a: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM employees e JOIN positions p ON e.position_id = p.id \
         JOIN departments d ON p.department_id = d.id JOIN companies c ON d.company_id = c.id \
         WHERE c.installation_id = ?",
    )
    .bind(&inst_a)
    .fetch_one(f.app_a.database().pool())
    .await
    .unwrap();
    assert_eq!(before_a, after_a, "nenhuma criação parcial em A");

    // B permanece integralmente intacto.
    assert_eq!(
        employee_name(&f.app_b, &f.b.employee1_id).await.as_deref(),
        Some("B1")
    );
    assert_eq!(
        employee_status(&f.app_b, &f.b.employee1_id)
            .await
            .as_deref(),
        Some("active")
    );
    assert_eq!(
        employee_position(&f.app_b, &f.b.employee1_id)
            .await
            .as_deref(),
        Some(f.b.position_id.as_str())
    );
    assert_eq!(employee_supervisor(&f.app_b, &f.b.employee1_id).await, None);

    // Leituras/históricos escopados não devolvem registros de B.
    let history = AssignmentService::new(f.app_a.database().pool())
        .history_in_installation(&f.b.employee1_id, &f.b.company_id, &inst_a)
        .await
        .unwrap();
    assert!(history.is_empty());
    let hierarchy_history = HierarchyService::new(f.app_a.database().pool())
        .history_in_installation(&f.b.employee1_id, &f.b.company_id, &inst_a)
        .await
        .unwrap();
    assert!(hierarchy_history.is_empty());
    assert!(HierarchyService::new(f.app_a.database().pool())
        .company_tree_in_installation(&f.b.company_id, &inst_a, true)
        .await
        .unwrap()
        .is_empty());
    assert!(HierarchyService::new(f.app_a.database().pool())
        .descendants_in_installation(&f.b.employee1_id, &f.b.company_id, &inst_a, true)
        .await
        .unwrap()
        .is_empty());

    // O proprietário B continua operando normalmente.
    let listed_b = repo_b
        .list_by_company_in_installation(&f.b.company_id, &inst_b, false)
        .await
        .unwrap();
    assert_eq!(listed_b.len(), 2);
    f.app_b
        .owner_update_employee_info(&f.b.employee1_id, "B1-ATUALIZADO", None)
        .await
        .unwrap();
    assert_eq!(
        employee_name(&f.app_b, &f.b.employee1_id).await.as_deref(),
        Some("B1-ATUALIZADO")
    );
}

#[tokio::test]
async fn two_companies_in_same_installation_keep_existing_authorization_rules() {
    let path = temp_path("two-companies");
    let app = TinaApp::initialize_at(&path, "installation-multi", "owner-multi")
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();

    let first = build_org(&app, "A", "Empresa A").await;
    let second = build_org(&app, "C", "Empresa C").await;
    let inst = app.config().installation_id.clone();
    let repo = EmployeeRepository::new(app.database().pool());

    // Mesma instalação: o proprietário vê as duas empresas.
    let first_list = repo
        .list_by_company_in_installation(&first.company_id, &inst, false)
        .await
        .unwrap();
    let second_list = repo
        .list_by_company_in_installation(&second.company_id, &inst, false)
        .await
        .unwrap();
    assert_eq!(first_list.len(), 2);
    assert_eq!(second_list.len(), 2);

    // Operação válida na segunda empresa continua funcionando.
    app.owner_update_employee_info(&second.employee1_id, "C1-OK", None)
        .await
        .unwrap();
    assert_eq!(
        employee_name(&app, &second.employee1_id).await.as_deref(),
        Some("C1-OK")
    );

    // A regra existente de mesma empresa continua valendo dentro da instalação.
    assert!(app
        .owner_update_employee_supervisor(&second.employee1_id, Some(&first.employee1_id))
        .await
        .is_err());
    assert_eq!(employee_supervisor(&app, &second.employee1_id).await, None);

    assert!(app
        .owner_change_employee_position(&second.employee1_id, &first.position_id, None)
        .await
        .is_err());
    assert_eq!(
        employee_position(&app, &second.employee1_id)
            .await
            .as_deref(),
        Some(second.position_id.as_str())
    );

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn migration_triggers_reject_cross_installation_scope() {
    let f = fixture().await;
    let inst_a = f.app_a.config().installation_id.clone();
    let pool_a = f.app_a.database().pool();

    // Gravação direta com instalação A sobre funcionário de B deve falhar.
    let cross_history = sqlx::query(
        "INSERT INTO employee_supervisor_history \
         (id, installation_id, employee_id, previous_supervisor_id, new_supervisor_id, operation) \
         VALUES (?, ?, ?, NULL, NULL, 'assigned')",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&inst_a)
    .bind(&f.b.employee1_id)
    .execute(pool_a)
    .await;
    assert!(cross_history.is_err(), "trigger de escopo deve bloquear");

    // A mesma gravação na instalação correta é permitida.
    sqlx::query(
        "INSERT INTO employee_supervisor_history \
         (id, installation_id, employee_id, previous_supervisor_id, new_supervisor_id, operation) \
         VALUES (?, ?, ?, NULL, NULL, 'assigned')",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(f.app_b.config().installation_id.as_str())
    .bind(&f.b.employee1_id)
    .execute(f.app_b.database().pool())
    .await
    .unwrap();

    // company_id de A não pode ser associado a uma proposta da instalação B.
    let cross_proposal = sqlx::query(
        "INSERT INTO chat_tool_access_proposals \
         (id, installation_id, session_id, user_message_id, proposal_message_id, \
          employee_id, employee_name, company_id, company_name, organization_kind, \
          department_id, department_name, action, tool_keys, reason) \
         VALUES (?, ?, 'sess', 'msg-user', 'msg-proposal', ?, 'B1', ?, 'Empresa B', \
                 'business', ?, 'Dept B', 'assign_tool', '[]', 'teste')",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(f.app_b.config().installation_id.as_str())
    .bind(&f.b.employee1_id)
    .bind(&f.a.company_id)
    .bind(&f.b.department_id)
    .execute(f.app_b.database().pool())
    .await;
    assert!(
        cross_proposal.is_err(),
        "proposta não pode misturar empresa de outra instalação"
    );
}

#[tokio::test]
async fn update_triggers_from_024_reject_cross_installation_scope() {
    let f = fixture().await;
    let inst_a = f.app_a.config().installation_id.clone();
    let inst_b = f.app_b.config().installation_id.clone();
    let pool_a = f.app_a.database().pool();

    sqlx::query(
        "INSERT INTO employee_tool_grants \
         (installation_id,employee_id,company_id,department_id,tool_key) \
         VALUES (?,?,?,?,'create_position')",
    )
    .bind(&inst_a)
    .bind(&f.a.employee1_id)
    .bind(&f.a.company_id)
    .bind(&f.a.department_id)
    .execute(pool_a)
    .await
    .unwrap();

    // UPDATE normal da coluna de estado continua funcionando.
    sqlx::query(
        "UPDATE employee_tool_grants SET tool_key='rename_employee' WHERE installation_id=?",
    )
    .bind(&inst_a)
    .execute(pool_a)
    .await
    .unwrap();

    // UPDATE incoerente (funcionário de B com empresa/departamento de A) é
    // abortado pela 024.
    let inconsistent_update = sqlx::query(
        "UPDATE employee_tool_grants SET employee_id=? \
         WHERE installation_id=? AND tool_key='rename_employee'",
    )
    .bind(&f.b.employee1_id)
    .bind(&inst_a)
    .execute(pool_a)
    .await;
    assert!(
        inconsistent_update.is_err(),
        "trigger BEFORE UPDATE deve bloquear escopo incoerente"
    );

    let (still_a, still_employee, tool): (String, String, String) = sqlx::query_as(
        "SELECT installation_id,employee_id,tool_key FROM employee_tool_grants \
         WHERE installation_id=? AND tool_key='rename_employee'",
    )
    .bind(&inst_a)
    .fetch_one(pool_a)
    .await
    .unwrap();
    assert_eq!(still_a, inst_a);
    assert_eq!(still_employee, f.a.employee1_id);
    assert_eq!(tool, "rename_employee");

    // LIMITAÇÃO DOCUMENTADA: um chamador com acesso direto ao arquivo SQLite e
    // que conhece todos os IDs pode gravar uma tupla íntegra de B. O trigger
    // valida consistência, não identidade do chamador; o filtro da aplicação
    // continua sendo a autoridade de isolamento. Este teste registra o fato
    // para não sugerir proteção que o banco não oferece.
    let coherent_cross_update = sqlx::query(
        "UPDATE employee_tool_grants SET installation_id=?, employee_id=?, company_id=?, \
         department_id=? WHERE installation_id=? AND tool_key='rename_employee'",
    )
    .bind(&inst_b)
    .bind(&f.b.employee1_id)
    .bind(&f.b.company_id)
    .bind(&f.b.department_id)
    .bind(&inst_a)
    .execute(pool_a)
    .await;
    assert!(
        coherent_cross_update.is_ok(),
        "trigger não autentica o chamador; isolamento depende da aplicação"
    );
    let moved: String = sqlx::query_scalar(
        "SELECT installation_id FROM employee_tool_grants \
         WHERE employee_id=? AND tool_key='rename_employee'",
    )
    .bind(&f.b.employee1_id)
    .fetch_one(pool_a)
    .await
    .unwrap();
    assert_eq!(moved, inst_b);
}
