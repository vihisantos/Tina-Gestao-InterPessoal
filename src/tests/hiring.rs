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
    position: String,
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
            position: position.id,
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

#[tokio::test]
async fn aprovacao_revalida_reporte_resolvido_manualmente() {
    // B1: reporte resolvido com requisição pendente não
    // fundamenta mais contratação.
    let fixture = Fixture::new("b1-reporte-resolvido").await;
    let report = fixture.file_report("missing_skill", "tarefa-b1").await;
    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    let employees_before = fixture.count("SELECT COUNT(*) FROM employees").await;

    fixture
        .app
        .owner_resolve_capacity_report(&report.id, "dismissed", Some("resolvido manualmente"))
        .await
        .expect("resolver reporte manualmente");

    // Aprovar falha de forma sanitizada, sem criar funcionário.
    let error = fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Approve, None, None)
        .await
        .expect_err("aprovação sem fundamento vigente deve falhar");
    assert!(
        error
            .to_string()
            .contains("não está mais aberto e escalado"),
        "erro sanitizado e claro: {error}"
    );
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before
    );
    assert_eq!(
        fixture
            .count("SELECT COUNT(*) FROM employee_hiring_profiles")
            .await,
        0
    );

    // Gerar de novo também não devolve a pendente como vigente.
    assert!(fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .is_err());

    // Encerrar recusando continua permitido.
    let rejected = fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Reject, None, None)
        .await
        .expect("recusar encerra a requisição órfã");
    assert_eq!(rejected.status, HiringStatus::Rejected);

    fixture.cleanup().await;
}

#[tokio::test]
async fn aprovacao_revalida_supervisor_e_cadeia_ativos() {
    // B2: supervisor desativado entre proposta e decisão bloqueia.
    let fixture = Fixture::new("b2-supervisor").await;
    let report = fixture.file_report("capacity", "tarefa-b2").await;
    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    let employees_before = fixture.count("SELECT COUNT(*) FROM employees").await;

    fixture
        .app
        .owner_deactivate_employee(&fixture.supervisor)
        .await
        .expect("desativar supervisor");
    let error = fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Approve, None, None)
        .await
        .expect_err("aprovação sob supervisor inativo deve falhar");
    assert!(
        error.to_string().contains("supervisor"),
        "erro claro: {error}"
    );
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before
    );

    // Reativado o supervisor, a mesma requisição aprova.
    fixture
        .app
        .owner_reactivate_employee(&fixture.supervisor)
        .await
        .expect("reativar supervisor");
    let hired = fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Approve, None, None)
        .await
        .expect("aprovar após reativação");
    assert_eq!(hired.status, HiringStatus::Hired);
    fixture.cleanup().await;

    // B2: cargo inativado no intervalo também bloqueia (SQL cru
    // simula a inativação fora do fluxo de arquivamento).
    let fixture = Fixture::new("b2-cargo").await;
    let report = fixture.file_report("missing_tool", "tarefa-b2-cargo").await;
    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    let employees_before = fixture.count("SELECT COUNT(*) FROM employees").await;
    sqlx::query("UPDATE positions SET status = 'inactive' WHERE id = ?")
        .bind(&fixture.position)
        .execute(fixture.app.database().pool())
        .await
        .expect("inativar cargo");
    assert!(fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Approve, None, None)
        .await
        .is_err());
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before
    );
    fixture.cleanup().await;

    // B2: empresa inativada no intervalo também bloqueia.
    let fixture = Fixture::new("b2-empresa").await;
    let report = fixture
        .file_report("policy_denied", "tarefa-b2-empresa")
        .await;
    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    let employees_before = fixture.count("SELECT COUNT(*) FROM employees").await;
    sqlx::query("UPDATE companies SET status = 'inactive' WHERE id = ?")
        .bind(&fixture.company)
        .execute(fixture.app.database().pool())
        .await
        .expect("inativar empresa");
    assert!(fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Approve, None, None)
        .await
        .is_err());
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before
    );
    fixture.cleanup().await;
}

#[tokio::test]
async fn guards_de_banco_isolamento_hired_e_perfil() {
    // B3 + M1: SQL cru não contrata funcionário de outra empresa,
    // não anexa currículo a pendente/funcionário qualquer/empresa
    // divergente, não troca nome em rejeição nem aceita instante
    // de decisão inválido.
    let fixture = Fixture::new("b3-guards").await;
    let report = fixture.file_report("missing_skill", "tarefa-b3").await;
    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    let pool = fixture.app.database().pool();

    // Outra empresa com funcionário próprio.
    let other_company = fixture
        .app
        .owner_create_company("Outra Empresa")
        .await
        .expect("outra empresa");
    let other_department = fixture
        .app
        .owner_create_department(&other_company.id, "DEPT-OUTRA", "Outro Departamento", None)
        .await
        .expect("outro departamento");
    let other_position = fixture
        .app
        .owner_create_position(&other_department.id, "Analista de Operações", 2, 500, None)
        .await
        .expect("outro cargo");
    let outsider = fixture
        .app
        .owner_create_employee(&other_position.id, "Funcionário Externo", None, None)
        .await
        .expect("funcionário de outra empresa");

    // hired com funcionário de outra empresa: barrado.
    assert!(sqlx::query(
        "UPDATE hiring_requests SET status = 'hired', \
         owner_decision_at = datetime('now'), hired_employee_id = ? \
         WHERE id = ?",
    )
    .bind(&outsider.id)
    .bind(&request.id)
    .execute(pool)
    .await
    .is_err());
    // hired com funcionário da mesma empresa mas já existente
    // (nome/supervisor divergentes da requisição): barrado.
    assert!(sqlx::query(
        "UPDATE hiring_requests SET status = 'hired', \
         owner_decision_at = datetime('now'), hired_employee_id = ? \
         WHERE id = ?",
    )
    .bind(&fixture.employee)
    .bind(&request.id)
    .execute(pool)
    .await
    .is_err());

    // Perfil para requisição pendente: barrado, também com
    // empresa divergente e funcionário qualquer.
    for (employee_id, company_id) in [
        (fixture.employee.as_str(), fixture.company.as_str()),
        (outsider.id.as_str(), other_company.id.as_str()),
        (fixture.employee.as_str(), other_company.id.as_str()),
    ] {
        assert!(sqlx::query(
            "INSERT INTO employee_hiring_profiles \
               (employee_id, hiring_request_id, installation_id, company_id, \
                candidate_name, candidate_cv_json) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(employee_id)
        .bind(&request.id)
        .bind(INSTALLATION)
        .bind(company_id)
        .bind(&request.candidate_name)
        .bind(request.candidate_cv.to_string())
        .execute(pool)
        .await
        .is_err());
    }

    // M1: trocar o nome em rejeição e instante inválido: barrados.
    assert!(sqlx::query(
        "UPDATE hiring_requests SET status = 'rejected', \
         candidate_name = 'Nome Trocado', \
         owner_decision_at = datetime('now') WHERE id = ?",
    )
    .bind(&request.id)
    .execute(pool)
    .await
    .is_err());
    assert!(sqlx::query(
        "UPDATE hiring_requests SET status = 'rejected', \
         owner_decision_at = 'qualquer texto' WHERE id = ?",
    )
    .bind(&request.id)
    .execute(pool)
    .await
    .is_err());

    // Transição legítima por SQL cru (funcionário novo do cargo,
    // supervisor e nome da requisição, reporte aberto escalado)
    // passa; o perfil então exige vínculo exato.
    let manual_id = "funcionario-manual-b3";
    sqlx::query(
        "INSERT INTO employees \
           (id, position_id, name, supervisor_id, model_config, status, is_active) \
         VALUES (?, ?, ?, ?, ?, 'active', 1)",
    )
    .bind(manual_id)
    .bind(&fixture.position)
    .bind(&request.candidate_name)
    .bind(&fixture.supervisor)
    .bind(&request.proposed_model_id)
    .execute(pool)
    .await
    .expect("funcionário manual legítimo");
    // R1: hired com model_config divergente do modelo proposto
    // na requisição: barrado.
    sqlx::query("UPDATE employees SET model_config = 'modelo-divergente' WHERE id = ?")
        .bind(manual_id)
        .execute(pool)
        .await
        .expect("divergir model_config");
    assert!(sqlx::query(
        "UPDATE hiring_requests SET status = 'hired', \
         owner_decision_at = datetime('now'), hired_employee_id = ? \
         WHERE id = ?",
    )
    .bind(manual_id)
    .bind(&request.id)
    .execute(pool)
    .await
    .is_err());
    sqlx::query("UPDATE employees SET model_config = ? WHERE id = ?")
        .bind(&request.proposed_model_id)
        .bind(manual_id)
        .execute(pool)
        .await
        .expect("restaurar model_config");
    sqlx::query(
        "UPDATE hiring_requests SET status = 'hired', \
         owner_decision_at = datetime('now'), hired_employee_id = ? \
         WHERE id = ?",
    )
    .bind(manual_id)
    .bind(&request.id)
    .execute(pool)
    .await
    .expect("transição hired legítima");

    // Perfil com empresa divergente ou funcionário qualquer:
    // barrado mesmo com a requisição hired.
    for (employee_id, company_id) in [
        (manual_id, other_company.id.as_str()),
        (outsider.id.as_str(), fixture.company.as_str()),
        (fixture.employee.as_str(), fixture.company.as_str()),
    ] {
        assert!(sqlx::query(
            "INSERT INTO employee_hiring_profiles \
               (employee_id, hiring_request_id, installation_id, company_id, \
                candidate_name, candidate_cv_json) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(employee_id)
        .bind(&request.id)
        .bind(INSTALLATION)
        .bind(company_id)
        .bind(&request.candidate_name)
        .bind(request.candidate_cv.to_string())
        .execute(pool)
        .await
        .is_err());
    }
    // R1: perfil com CV divergente do aprovado (mesmo nome e
    // fictitious, conteúdo diverso): barrado.
    let mut divergent_cv = request.candidate_cv.clone();
    divergent_cv["position"] = serde_json::Value::String("Cargo Inventado".into());
    assert!(sqlx::query(
        "INSERT INTO employee_hiring_profiles \
           (employee_id, hiring_request_id, installation_id, company_id, \
            candidate_name, candidate_cv_json) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(manual_id)
    .bind(&request.id)
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .bind(&request.candidate_name)
    .bind(divergent_cv.to_string())
    .execute(pool)
    .await
    .is_err());
    // Perfil exato passa.
    sqlx::query(
        "INSERT INTO employee_hiring_profiles \
           (employee_id, hiring_request_id, installation_id, company_id, \
            candidate_name, candidate_cv_json) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(manual_id)
    .bind(&request.id)
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .bind(&request.candidate_name)
    .bind(request.candidate_cv.to_string())
    .execute(pool)
    .await
    .expect("perfil legítimo");

    fixture.cleanup().await;
}

#[tokio::test]
async fn nome_editado_invalido_ou_colidente_e_aprovacao_apos_ajustes() {
    // M5: nome editado inválido/colidente não contrata; nova
    // proposta após ajustes pode ser aprovada.
    let fixture = Fixture::new("m5-nome").await;
    let report = fixture.file_report("capacity", "tarefa-m5").await;
    let request = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("gerar requisição");
    fixture
        .app
        .owner_create_employee(&fixture.position, "Helena Duarte", None, None)
        .await
        .expect("funcionária com nome colidente");
    let employees_before = fixture.count("SELECT COUNT(*) FROM employees").await;

    assert!(fixture
        .app
        .owner_decide_hiring_request(&request.id, HiringDecision::Approve, None, Some("Helena"),)
        .await
        .is_err());
    assert!(fixture
        .app
        .owner_decide_hiring_request(
            &request.id,
            HiringDecision::Approve,
            None,
            Some("Helena Duarte"),
        )
        .await
        .is_err());
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM employees").await,
        employees_before
    );

    // Ajustes encerram; nova proposta do mesmo reporte aprova.
    fixture
        .app
        .owner_decide_hiring_request(
            &request.id,
            HiringDecision::RequestAdjustments,
            Some("outro nome, por favor"),
            None,
        )
        .await
        .expect("solicitar ajustes");
    let second = fixture
        .app
        .owner_create_hiring_request(&report.id)
        .await
        .expect("nova proposta após ajustes");
    let hired = fixture
        .app
        .owner_decide_hiring_request(&second.id, HiringDecision::Approve, None, None)
        .await
        .expect("aprovar após ajustes");
    assert_eq!(hired.status, HiringStatus::Hired);

    fixture.cleanup().await;
}

#[tokio::test]
async fn upgrade_039_para_040_preserva_dados() {
    // M5: banco até a 039 com dados, depois a 040 por cima.
    use std::borrow::Cow;
    use std::time::Duration;

    use sqlx::migrate::{Migration, Migrator};
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tina-hiring-upgrade-{timestamp}.db"));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_secs(5))
                .foreign_keys(true),
        )
        .await
        .expect("pool descartável");

    let through_039 = Migrator {
        migrations: Cow::Owned(
            sqlx::migrate!("./migration")
                .iter()
                .filter(|m: &&Migration| m.version <= 39 && !m.migration_type.is_down_migration())
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    through_039.run(&pool).await.expect("migrations até a 039");

    for sql in [
        "INSERT INTO installations(id, name, root_path, version, owner_uuid) \
         VALUES ('hiring-install', 'Instalação Upgrade', '/tmp/tina-hiring-upgrade', \
                 '0.0.0-test', 'owner-hiring-test')",
        "INSERT INTO companies(id, installation_id, name, status, kind) \
         VALUES ('C-UP', 'hiring-install', 'Empresa Upgrade', 'active', 'business')",
        "INSERT INTO departments(id, company_id, name, code, status) \
         VALUES ('D-UP', 'C-UP', 'Departamento Upgrade', 'DUP', 'active')",
        "INSERT INTO positions(id, department_id, name, level, authority_level, status) \
         VALUES ('P-UP', 'D-UP', 'Analista Upgrade', 2, 500, 'active')",
        "INSERT INTO employees(id, position_id, name, model_config, is_active, status) \
         VALUES ('E-UP-1', 'P-UP', 'Supervisora Upgrade', 'nvidia/test', 1, 'active')",
        "INSERT INTO employees(id, position_id, name, supervisor_id, model_config, is_active, status) \
         VALUES ('E-UP-2', 'P-UP', 'Funcionária Upgrade', 'E-UP-1', 'nvidia/test', 1, 'active')",
        "INSERT INTO agent_capacity_reports \
           (id, installation_id, company_id, employee_id, supervisor_id, task_id, \
            reason_code, handling, context_summary, evidence_json, state) \
         VALUES ('R-UP', 'hiring-install', 'C-UP', 'E-UP-2', 'E-UP-1', 'tarefa-upgrade', \
            'missing_skill', 'escalated_to_supervisor', 'contexto preservado', '[]', 'open')",
    ] {
        sqlx::query(sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|error| panic!("semear dado pré-040 ({sql}): {error}"));
    }

    sqlx::migrate!("./migration")
        .run(&pool)
        .await
        .expect("migration 040 sobre banco 039 com dados");

    let preserved: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM employees), \
                (SELECT COUNT(*) FROM agent_capacity_reports \
                  WHERE id = 'R-UP' AND state = 'open'), \
                (SELECT COUNT(*) FROM _sqlx_migrations \
                  WHERE version = 40 AND success = 1)",
    )
    .fetch_one(&pool)
    .await
    .expect("conferir upgrade");
    assert_eq!(preserved, (2, 1, 1));
    let tables: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' \
         AND name IN ('hiring_requests', 'employee_hiring_profiles')",
    )
    .fetch_one(&pool)
    .await
    .expect("tabelas da 040");
    assert_eq!(tables, 2);

    pool.close().await;
    cleanup_test_db(&path);
}
