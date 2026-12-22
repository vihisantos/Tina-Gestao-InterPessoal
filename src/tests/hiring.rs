//! Testes ponta a ponta da contratação por aprovação do
//! proprietário (issue #31, migration 040): requisição a partir de
//! reporte aberto escalado, candidato fictício, cartão de decisão,
//! aprovação transacional idempotente, rejeição/ajustes sem criar
//! agente, isolamento e auditoria.
//!
//! Todos os testes usam bancos descartáveis; nenhum cofre real é
//! tocado.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::capacity_report::validate_capacity_report;
use crate::core::hiring::{HiringDecision, HiringStatus};
use crate::infra::hiring;

const ACTOR: &str = "owner-hiring-test";
const INSTALLATION: &str = "hiring-install";

fn cleanup_test_db(path: &PathBuf) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

struct Fixture {
    app: crate::TinaApp,
    path: PathBuf,
    company: String,
    employee: String,
    supervisor: String,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("tina-hiring-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app
            .owner_create_company("Empresa Contratação")
            .await
            .expect("create company");
        let department = app
            .owner_create_department(&company.id, "DEPT-HIRE", "Departamento Contratação", None)
            .await
            .expect("create department");
        let position = app
            .owner_create_position(
                &department.id,
                "Analista de Operações",
                2,
                500,
                Some("análise operacional e relatórios"),
            )
            .await
            .expect("create position");
        let supervisor = app
            .owner_create_employee(&position.id, "Supervisora", None, None)
            .await
            .expect("create supervisor");
        let employee = app
            .owner_create_employee(&position.id, "Funcionária", None, None)
            .await
            .expect("create employee");
        app.owner_update_employee_supervisor(&employee.id, Some(&supervisor.id))
            .await
            .expect("assign supervisor");

        Self {
            app,
            path,
            company: company.id,
            employee: employee.id,
            supervisor: supervisor.id,
        }
    }

    async fn file_report(&self, reason_code: &str, task_id: &str) -> crate::core::CapacityReport {
        let validated = validate_capacity_report(
            reason_code,
            task_id,
            "A tarefa exige uma competência que não tenho hoje.",
            &["evidência registrada no teste".to_string()],
        )
        .expect("reporte válido");
        self.app
            .owner_file_capacity_report(&self.employee, &validated)
            .await
            .expect("registrar reporte")
    }

    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.app.database().pool())
            .await
            .expect("contar linhas")
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        cleanup_test_db(&self.path);
    }
}

#[tokio::test]
async fn ponta_a_ponta_aprovacao_cria_funcionario_modelo_e_curriculo() {
    let fixture = Fixture::new("ponta-a-ponta").await;
    let report = fixture
        .file_report("missing_skill", "tarefa-contrata")
        .await;
    let employees_before = fixture.count("SELECT COUNT(*) FROM employees").await;

    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    assert_eq!(request.status, HiringStatus::PendingOwner);
    assert_eq!(request.originating_report_id, report.id);
    assert_eq!(request.originating_task_id, "tarefa-contrata");
    assert_eq!(request.company_id, fixture.company);
    assert_eq!(
        request.supervisor_id.as_deref(),
        Some(fixture.supervisor.as_str())
    );
    assert!(
        request.candidate_name.contains(' '),
        "nome completo brasileiro"
    );
    assert_eq!(request.candidate_cv["fictitious"], serde_json::json!(true));
    assert!(!request.proposed_competencies.is_empty());
    assert!(
        request.proposed_model_id.contains('/'),
        "modelo NIM do catálogo"
    );
    assert!(!request.business_justification.is_empty());

    // Antes da aprovação: nenhum agente operacional novo.
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before
    );
    assert_eq!(
        fixture
            .count("SELECT COUNT(*) FROM agent_model_profiles")
            .await,
        0
    );

    // Gerar de novo devolve a mesma pendente, sem duplicar.
    let again = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar de novo");
    assert_eq!(again.id, request.id);
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM hiring_requests").await,
        1
    );

    // Cartão na fila da empresa com nomes resolvidos.
    let queue = fixture
        .app
        .owner_company_hiring_requests(&fixture.company)
        .await
        .expect("fila de contratação");
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].position_name, "Analista de Operações");
    assert_eq!(queue[0].supervisor_name.as_deref(), Some("Supervisora"));
    assert_eq!(queue[0].reporter_name, "Funcionária");

    let hired = fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Approve, None, None)
        .await
        .expect("aprovar contratação");
    assert_eq!(hired.status, HiringStatus::Hired);
    let hired_id = hired.hired_employee_id.clone().expect("funcionário criado");
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before + 1
    );
    // Perfil de modelo aprovado e currículo persistido.
    assert_eq!(
        fixture
            .count("SELECT COUNT(*) FROM agent_model_profiles")
            .await,
        1
    );
    assert_eq!(
        fixture
            .count("SELECT COUNT(*) FROM employee_hiring_profiles")
            .await,
        1
    );
    let profile_model: String = sqlx::query_scalar(
        "SELECT nvidia_model_id FROM agent_model_profiles WHERE employee_id = ?",
    )
    .bind(&hired_id)
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("modelo do contratado");
    assert_eq!(profile_model, request.proposed_model_id);
    let supervisor_of_hired: Option<String> =
        sqlx::query_scalar("SELECT supervisor_id FROM employees WHERE id = ?")
            .bind(&hired_id)
            .fetch_one(fixture.app.database().pool())
            .await
            .expect("supervisor do contratado");
    assert_eq!(
        supervisor_of_hired.as_deref(),
        Some(fixture.supervisor.as_str())
    );

    // Reporte original preservado, ligado e resolvido como fundamento.
    let reports = fixture
        .app
        .owner_company_capacity_reports(&fixture.company, false)
        .await
        .expect("reportes");
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].report.state.as_str(), "resolved");
    assert_eq!(
        reports[0].report.resolution_code.map(|code| code.as_str()),
        Some("hiring_requested")
    );

    // Aprovar de novo não duplica nada.
    let rehired = fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Approve, None, None)
        .await
        .expect("aprovar de novo");
    assert_eq!(
        rehired.hired_employee_id.as_deref(),
        Some(hired_id.as_str())
    );
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before + 1
    );
    assert_eq!(
        fixture
            .count("SELECT COUNT(*) FROM employee_hiring_profiles")
            .await,
        1
    );

    // Auditoria da proposta e da aprovação, sem currículo.
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM organizational_audit_events \
         WHERE entity_type = 'hiring_request' ORDER BY rowid",
    )
    .fetch_all(fixture.app.database().pool())
    .await
    .expect("auditoria da contratação");
    assert_eq!(actions, vec!["hiring_request_created", "hiring_approved"]);

    fixture.cleanup().await;
}

#[tokio::test]
async fn rejeitar_e_ajustes_nao_criam_agente_e_preservam_reporte() {
    let fixture = Fixture::new("rejeita").await;
    let report = fixture.file_report("capacity", "tarefa-rejeita").await;
    let employees_before = fixture.count("SELECT COUNT(*) FROM employees").await;

    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    let adjusted = fixture
        .app
        .owner_decide_hiring_request(
            &request.id,
            HiringDecision::RequestAdjustments,
            Some("cargo precisa de outro recorte"),
            None,
        )
        .await
        .expect("solicitar ajustes");
    assert_eq!(adjusted.status, HiringStatus::AdjustmentsRequested);
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before
    );

    // Nova proposta do mesmo reporte ainda aberto, agora recusada.
    let second = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("nova proposta");
    assert_ne!(second.id, request.id);
    let rejected = fixture
        .app
        .owner_decide_hiring_request(
            &second.id,
            HiringDecision::Reject,
            Some("sem demanda para contratar agora"),
            None,
        )
        .await
        .expect("não contratar");
    assert_eq!(rejected.status, HiringStatus::Rejected);
    assert!(rejected.hired_employee_id.is_none());
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before
    );
    assert_eq!(
        fixture
            .count("SELECT COUNT(*) FROM agent_model_profiles")
            .await,
        0
    );

    // Reporte segue aberto e preservado; decidir de novo é erro.
    let open = fixture
        .app
        .owner_company_capacity_reports(&fixture.company, true)
        .await
        .expect("reportes abertos");
    assert_eq!(open.len(), 1);
    assert!(fixture
        .app
        .owner_decide_hiring_request(&second.id, HiringDecision::Approve, None, None)
        .await
        .is_err());

    fixture.cleanup().await;
}

#[tokio::test]
async fn transitorio_nao_fundamenta_e_isolamento_entre_empresas() {
    let fixture = Fixture::new("transitorio").await;
    let transient = fixture
        .file_report("technical_failure", "tarefa-transitoria")
        .await;
    assert!(fixture
        .app
        .owner_create_hiring_request(&transient.id)
        .await
        .is_err());
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM hiring_requests").await,
        0
    );

    // Outra instalação não enxerga nem decide a requisição.
    let report = fixture.file_report("missing_tool", "tarefa-isolada").await;
    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    let other = hiring::list_hiring_requests_by_company(
        fixture.app.database().pool(),
        "outra-instalacao",
        &fixture.company,
    )
    .await
    .expect("fila de outra instalação");
    assert!(other.is_empty());
    assert!(hiring::decide_hiring_request(
        fixture.app.database().pool(),
        "outra-instalacao",
        ACTOR,
        &request.id,
        HiringDecision::Approve,
        None,
        None,
    )
    .await
    .is_err());

    // SQL cru não cria requisição de reporte transitório nem
    // apaga requisição existente.
    let forged = sqlx::query(
        "INSERT INTO hiring_requests \
           (id, installation_id, company_id, department_id, position_id, \
            originating_report_id, originating_task_id, candidate_name, \
            candidate_cv_json, business_justification, proposed_competencies_json, \
            proposed_model_id, model_justification, proposed_permissions_json, \
            status, idempotency_key) \
         SELECT 'forjado', installation_id, company_id, department_id, position_id, \
            ?, 'tarefa-transitoria', 'Nome Forjado', '{}', 'justificativa', '[]', \
            'nvidia/nemotron-3.5-bolt-e4b', 'justificativa', '[]', \
            'pending_owner', 'chave-forjada' FROM hiring_requests WHERE id = ?",
    )
    .bind(&transient.id)
    .bind(&request.id)
    .execute(fixture.app.database().pool())
    .await;
    assert!(forged.is_err(), "trigger barra reporte transitório");
    assert!(sqlx::query("DELETE FROM hiring_requests WHERE id = ?")
        .bind(&request.id)
        .execute(fixture.app.database().pool())
        .await
        .is_err());

    fixture.cleanup().await;
}

#[tokio::test]
async fn nome_editado_na_aprovacao_e_journal_040() {
    let fixture = Fixture::new("nome-editado").await;
    let report = fixture.file_report("policy_denied", "tarefa-nome").await;
    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    let hired = fixture
        .app
        .owner_decide_hiring_request(
            &request.id,
            HiringDecision::Approve,
            None,
            Some("Helena Duarte"),
        )
        .await
        .expect("aprovar com nome editado");
    assert_eq!(hired.candidate_name, "Helena Duarte");
    let employee_name: String = sqlx::query_scalar("SELECT name FROM employees WHERE id = ?")
        .bind(hired.hired_employee_id.as_deref().unwrap())
        .fetch_one(fixture.app.database().pool())
        .await
        .expect("nome do contratado");
    assert_eq!(employee_name, "Helena Duarte");

    let journal: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 40 AND success = 1",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("journal da migration 040");
    assert_eq!(journal, 1);

    fixture.cleanup().await;
}
