//! Testes ponta a ponta do reporte de incapacidade (issues #31 e
//! #22, migration 039): escalonamento ao supervisor hierárquico
//! real, classificação transitório × incapacidade, preservação da
//! tarefa, isolamento entre empresas/instalações, auditoria na
//! trilha organizacional, resolução e guardas do banco.
//!
//! Todos os testes usam bancos descartáveis; nenhum cofre real é
//! tocado.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::capacity_report::{
    validate_capacity_report, CapacityReason, ReportHandling, ReportState, ResolutionCode,
};
use crate::core::operational_state::OperationalState;
use crate::infra::capacity_report;

const ACTOR: &str = "owner-capacity-test";
const INSTALLATION: &str = "capacity-install";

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
    grand_supervisor: String,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("tina-capacity-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app
            .owner_create_company("Empresa Capacidade")
            .await
            .expect("create company");
        let department = app
            .owner_create_department(&company.id, "DEPT-CAP", "Departamento Capacidade", None)
            .await
            .expect("create department");
        let position = app
            .owner_create_position(&department.id, "Cargo Capacidade", 2, 500, None)
            .await
            .expect("create position");
        let grand_supervisor = app
            .owner_create_employee(&position.id, "Diretora", None, None)
            .await
            .expect("create grand supervisor");
        let supervisor = app
            .owner_create_employee(&position.id, "Supervisora", None, None)
            .await
            .expect("create supervisor");
        let employee = app
            .owner_create_employee(&position.id, "Funcionária", None, None)
            .await
            .expect("create employee");
        app.owner_update_employee_supervisor(&supervisor.id, Some(&grand_supervisor.id))
            .await
            .expect("assign grand supervisor");
        app.owner_update_employee_supervisor(&employee.id, Some(&supervisor.id))
            .await
            .expect("assign supervisor");

        Self {
            app,
            path,
            company: company.id,
            employee: employee.id,
            supervisor: supervisor.id,
            grand_supervisor: grand_supervisor.id,
        }
    }

    async fn file(&self, reason_code: &str, task_id: &str) -> crate::core::CapacityReport {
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

    async fn operational_event_count(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM employee_operational_events WHERE employee_id = ?")
            .bind(&self.employee)
            .fetch_one(self.app.database().pool())
            .await
            .expect("contar eventos operacionais")
    }

    async fn audit_actions(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action FROM organizational_audit_events \
             WHERE entity_id = ? AND action LIKE 'capacity_report%' ORDER BY rowid",
        )
        .bind(&self.employee)
        .fetch_all(self.app.database().pool())
        .await
        .expect("listar auditoria do reporte")
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        cleanup_test_db(&self.path);
    }
}

#[tokio::test]
async fn reporte_escala_ao_supervisor_direto_e_preserva_a_tarefa() {
    let fixture = Fixture::new("escala").await;
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.employee,
            OperationalState::Working,
            "iniciou a tarefa do teste",
            None,
        )
        .await
        .expect("funcionária trabalhando");
    let events_before = fixture.operational_event_count().await;

    let report = fixture.file("missing_skill", "tarefa-1").await;

    assert_eq!(
        report.supervisor_id.as_deref(),
        Some(fixture.supervisor.as_str())
    );
    assert_eq!(report.reason, CapacityReason::MissingSkill);
    assert_eq!(report.handling, ReportHandling::EscalatedToSupervisor);
    assert_eq!(report.state, ReportState::Open);
    assert_eq!(report.company_id, fixture.company);

    // A tarefa é preservada: nenhum evento operacional novo e o
    // estado segue `working`.
    assert_eq!(fixture.operational_event_count().await, events_before);
    let snapshot = fixture
        .app
        .owner_employee_operational_state(&fixture.employee)
        .await
        .expect("estado operacional");
    assert_eq!(snapshot.state, OperationalState::Working);

    // A fila do supervisor enxerga o reporte; a fila de outra
    // pessoa, não.
    let queue = capacity_report::list_capacity_reports_for_supervisor(
        fixture.app.database().pool(),
        INSTALLATION,
        &fixture.supervisor,
        true,
    )
    .await
    .expect("fila do supervisor");
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].employee_name, "Funcionária");
    assert_eq!(queue[0].supervisor_name.as_deref(), Some("Supervisora"));
    let other_queue = capacity_report::list_capacity_reports_for_supervisor(
        fixture.app.database().pool(),
        INSTALLATION,
        &fixture.grand_supervisor,
        true,
    )
    .await
    .expect("fila de outro supervisor");
    assert!(other_queue.is_empty());

    // Auditoria: o registro gera evento na trilha organizacional.
    assert_eq!(fixture.audit_actions().await, vec!["capacity_report_filed"]);

    fixture.cleanup().await;
}

#[tokio::test]
async fn supervisor_suspenso_e_pulado_para_o_proximo_elo() {
    let fixture = Fixture::new("pula-suspenso").await;
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.supervisor,
            OperationalState::Suspended,
            "suspensão do teste",
            None,
        )
        .await
        .expect("suspender supervisora");

    let report = fixture.file("missing_tool", "tarefa-2").await;

    assert_eq!(
        report.supervisor_id.as_deref(),
        Some(fixture.grand_supervisor.as_str()),
        "supervisor suspenso é pulado; responde o próximo elo apto"
    );

    fixture.cleanup().await;
}

#[tokio::test]
async fn sem_supervisor_elegivel_responsabilidade_e_do_proprietario() {
    let fixture = Fixture::new("sem-supervisor").await;
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.supervisor,
            OperationalState::Suspended,
            "suspensão do teste",
            None,
        )
        .await
        .expect("suspender supervisora");
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.grand_supervisor,
            OperationalState::Suspended,
            "suspensão do teste",
            None,
        )
        .await
        .expect("suspender diretora");

    let report = fixture.file("capacity", "tarefa-3").await;

    assert_eq!(report.supervisor_id, None);
    let queue = fixture
        .app
        .owner_company_capacity_reports(&fixture.company, true)
        .await
        .expect("fila da empresa");
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].supervisor_name, None);

    fixture.cleanup().await;
}

#[tokio::test]
async fn falha_transitoria_nao_gera_contratacao_e_resolve_por_retry() {
    let fixture = Fixture::new("transitorio").await;
    let report = fixture.file("technical_failure", "tarefa-4").await;

    assert_eq!(report.handling, ReportHandling::TransientRetry);
    assert!(report.reason.is_transient());

    // Transitório não escala: mesmo com supervisor resolvido no
    // registro, ele não entra na fila do supervisor.
    let supervisor_queue = capacity_report::list_capacity_reports_for_supervisor(
        fixture.app.database().pool(),
        INSTALLATION,
        &fixture.supervisor,
        true,
    )
    .await
    .expect("fila do supervisor");
    assert!(supervisor_queue.is_empty());

    // Contratação sobre transitório é rejeitada no caminho do
    // proprietário e não altera o reporte.
    let hiring = fixture
        .app
        .owner_resolve_capacity_report(&report.id, "hiring_requested", None)
        .await;
    assert!(hiring.is_err(), "transitório não fundamenta contratação");
    let still_open = capacity_report::get_capacity_report(
        fixture.app.database().pool(),
        INSTALLATION,
        &report.id,
    )
    .await
    .expect("ler reporte")
    .expect("reporte existe");
    assert_eq!(still_open.state, ReportState::Open);

    // Medida de incapacidade também não resolve transitório.
    assert!(fixture
        .app
        .owner_resolve_capacity_report(&report.id, "trained", None)
        .await
        .is_err());

    // A nova tentativa bem-sucedida resolve.
    let resolved = fixture
        .app
        .owner_resolve_capacity_report(&report.id, "retry_succeeded", Some("provedor voltou"))
        .await
        .expect("resolver por retry");
    assert_eq!(resolved.state, ReportState::Resolved);
    assert_eq!(
        resolved.resolution_code,
        Some(ResolutionCode::RetrySucceeded)
    );
    assert_eq!(resolved.resolved_by.as_deref(), Some("owner"));

    // Resolver de novo falha.
    assert!(fixture
        .app
        .owner_resolve_capacity_report(&report.id, "dismissed", None)
        .await
        .is_err());

    assert_eq!(
        fixture.audit_actions().await,
        vec!["capacity_report_filed", "capacity_report_resolved"]
    );

    fixture.cleanup().await;
}

#[tokio::test]
async fn incapacidade_resolve_com_medida_e_duplicado_aberto_e_rejeitado() {
    let fixture = Fixture::new("resolucao").await;
    let report = fixture.file("missing_skill", "tarefa-5").await;

    // Segundo reporte aberto para a mesma tarefa é rejeitado.
    let validated = validate_capacity_report(
        "capacity",
        "tarefa-5",
        "Outro reporte para a mesma tarefa preservada.",
        &[],
    )
    .expect("validação pura");
    assert!(fixture
        .app
        .owner_file_capacity_report(&fixture.employee, &validated)
        .await
        .is_err());

    // Incapacidade não se encerra como nova tentativa.
    assert!(fixture
        .app
        .owner_resolve_capacity_report(&report.id, "retry_succeeded", None)
        .await
        .is_err());

    let resolved = fixture
        .app
        .owner_resolve_capacity_report(&report.id, "trained", Some("habilidade atribuída"))
        .await
        .expect("resolver com treinamento");
    assert_eq!(resolved.resolution_code, Some(ResolutionCode::Trained));

    // Resolvido o anterior, um novo reporte para a tarefa pode nascer.
    let second = fixture.file("capacity", "tarefa-5").await;
    assert_eq!(second.state, ReportState::Open);
    assert_ne!(second.id, report.id);

    fixture.cleanup().await;
}

#[tokio::test]
async fn empresa_cruzada_e_outra_instalacao_nao_vazam() {
    let fixture = Fixture::new("isolamento").await;
    let report = fixture.file("policy_denied", "tarefa-6").await;

    // Outra empresa da mesma instalação não enxerga o reporte.
    let other_company = fixture
        .app
        .owner_create_company("Empresa Vizinha")
        .await
        .expect("criar outra empresa");
    let queue = fixture
        .app
        .owner_company_capacity_reports(&other_company.id, false)
        .await
        .expect("fila da outra empresa");
    assert!(queue.is_empty());

    // Outra instalação não lê o reporte pelo ID.
    let foreign = capacity_report::get_capacity_report(
        fixture.app.database().pool(),
        "outra-instalacao",
        &report.id,
    )
    .await
    .expect("leitura escopada");
    assert!(foreign.is_none());

    // Resolver a partir de outra instalação falha sem alterar.
    assert!(capacity_report::resolve_capacity_report(
        fixture.app.database().pool(),
        "outra-instalacao",
        ACTOR,
        &report.id,
        "dismissed",
        None,
    )
    .await
    .is_err());
    let still_open = capacity_report::get_capacity_report(
        fixture.app.database().pool(),
        INSTALLATION,
        &report.id,
    )
    .await
    .expect("ler reporte")
    .expect("reporte existe");
    assert_eq!(still_open.state, ReportState::Open);

    fixture.cleanup().await;
}

#[tokio::test]
async fn funcionario_suspenso_ou_inativo_nao_reporta() {
    let fixture = Fixture::new("bloqueado").await;
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.employee,
            OperationalState::Suspended,
            "suspensão do teste",
            None,
        )
        .await
        .expect("suspender funcionária");

    let validated = validate_capacity_report(
        "missing_skill",
        "tarefa-7",
        "Reporte de funcionária suspensa no teste.",
        &[],
    )
    .expect("validação pura");
    assert!(fixture
        .app
        .owner_file_capacity_report(&fixture.employee, &validated)
        .await
        .is_err());

    // E o banco rejeita a inserção direta mesmo sem o backend.
    let raw = sqlx::query(
        "INSERT INTO agent_capacity_reports \
           (id, installation_id, company_id, employee_id, supervisor_id, task_id, \
            reason_code, handling, context_summary, evidence_json, state) \
         VALUES ('raw-suspenso', ?, ?, ?, NULL, 'tarefa-7', \
                 'missing_skill', 'escalated_to_supervisor', 'contexto cru', '[]', 'open')",
    )
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .bind(&fixture.employee)
    .execute(fixture.app.database().pool())
    .await;
    assert!(raw.is_err(), "trigger rejeita reporte de suspenso");

    fixture.cleanup().await;
}

#[tokio::test]
async fn guardas_do_banco_rejeitam_classe_forjada_e_mutacao() {
    let fixture = Fixture::new("guardas").await;
    let pool = fixture.app.database().pool();

    // Classe forjada: transitório classificado como incapacidade.
    let forged = sqlx::query(
        "INSERT INTO agent_capacity_reports \
           (id, installation_id, company_id, employee_id, supervisor_id, task_id, \
            reason_code, handling, context_summary, evidence_json, state) \
         VALUES ('raw-forjado', ?, ?, ?, NULL, 'tarefa-8', \
                 'technical_failure', 'escalated_to_supervisor', 'contexto cru', '[]', 'open')",
    )
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .bind(&fixture.employee)
    .execute(pool)
    .await;
    assert!(forged.is_err(), "CHECK rejeita classe divergente do motivo");

    // Supervisor de outra empresa via SQL cru.
    let other_company = fixture
        .app
        .owner_create_company("Empresa Estrangeira")
        .await
        .expect("criar empresa estrangeira");
    let other_department = fixture
        .app
        .owner_create_department(
            &other_company.id,
            "DEPT-EXT",
            "Departamento Estrangeiro",
            None,
        )
        .await
        .expect("criar departamento estrangeiro");
    let other_position = fixture
        .app
        .owner_create_position(&other_department.id, "Cargo Estrangeiro", 1, 100, None)
        .await
        .expect("criar cargo estrangeiro");
    let foreigner = fixture
        .app
        .owner_create_employee(&other_position.id, "Estrangeiro", None, None)
        .await
        .expect("criar estrangeiro");
    let cross = sqlx::query(
        "INSERT INTO agent_capacity_reports \
           (id, installation_id, company_id, employee_id, supervisor_id, task_id, \
            reason_code, handling, context_summary, evidence_json, state) \
         VALUES ('raw-cruzado', ?, ?, ?, ?, 'tarefa-9', \
                 'capacity', 'escalated_to_supervisor', 'contexto cru', '[]', 'open')",
    )
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .bind(&fixture.employee)
    .bind(&foreigner.id)
    .execute(pool)
    .await;
    assert!(
        cross.is_err(),
        "trigger rejeita supervisor de outra empresa"
    );

    // Mutação de campo imutável e DELETE são rejeitados.
    let report = fixture.file("capacity", "tarefa-10").await;
    let mutate =
        sqlx::query("UPDATE agent_capacity_reports SET context_summary = 'reescrito' WHERE id = ?")
            .bind(&report.id)
            .execute(pool)
            .await;
    assert!(mutate.is_err(), "trigger rejeita mutação do contexto");
    let delete = sqlx::query("DELETE FROM agent_capacity_reports WHERE id = ?")
        .bind(&report.id)
        .execute(pool)
        .await;
    assert!(delete.is_err(), "DELETE é rejeitado");

    // Resolução de contratação sobre transitório via SQL cru.
    let transient = fixture.file("technical_failure", "tarefa-11").await;
    let hire = sqlx::query(
        "UPDATE agent_capacity_reports \
         SET state = 'resolved', resolution_code = 'hiring_requested', \
             resolved_by = 'owner', resolved_at = datetime('now') \
         WHERE id = ?",
    )
    .bind(&transient.id)
    .execute(pool)
    .await;
    assert!(hire.is_err(), "CHECK rejeita contratação sobre transitório");

    fixture.cleanup().await;
}

#[tokio::test]
async fn sessao_bloqueada_nao_registra_lista_nem_resolve_e_nega_com_auditoria() {
    let fixture = Fixture::new("sessao-bloqueada").await;
    let report = fixture.file("missing_skill", "tarefa-12").await;

    fixture.app.lock_owner().expect("bloquear sessão");

    // Escrita pelo caminho IPC: a porta de sessão nega antes da
    // validação e a negação fica auditada.
    let denied = fixture
        .app
        .ensure_owner_capacity_write(&fixture.employee, "capacity_report_file")
        .await;
    assert!(denied.is_err(), "sessão bloqueada não registra reporte");
    let denied_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'capacity_report' AND entity_id = ? \
           AND action = 'capacity_report_file' AND outcome = 'denied'",
    )
    .bind(&fixture.employee)
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("contar negações auditadas");
    assert_eq!(denied_count, 1);

    // Os métodos do proprietário também negam registrar, listar e
    // resolver com a sessão bloqueada, sem alterar o reporte.
    let validated = validate_capacity_report(
        "capacity",
        "tarefa-13",
        "Reporte tentado com a sessão bloqueada.",
        &[],
    )
    .expect("validação pura");
    assert!(fixture
        .app
        .owner_file_capacity_report(&fixture.employee, &validated)
        .await
        .is_err());
    assert!(fixture
        .app
        .owner_company_capacity_reports(&fixture.company, true)
        .await
        .is_err());
    assert!(fixture
        .app
        .owner_resolve_capacity_report(&report.id, "dismissed", None)
        .await
        .is_err());

    fixture
        .app
        .unlock_owner_for_test()
        .expect("reabrir sessão de teste");
    let still_open = capacity_report::get_capacity_report(
        fixture.app.database().pool(),
        INSTALLATION,
        &report.id,
    )
    .await
    .expect("ler reporte")
    .expect("reporte existe");
    assert_eq!(still_open.state, ReportState::Open);

    fixture.cleanup().await;
}

#[tokio::test]
async fn auditoria_do_reporte_nao_copia_contexto_nem_evidencias() {
    let fixture = Fixture::new("auditoria-minimizada").await;
    let report = fixture.file("missing_tool", "tarefa-14").await;
    fixture
        .app
        .owner_resolve_capacity_report(&report.id, "tool_granted", Some("acesso concedido"))
        .await
        .expect("resolver reporte");

    let metadata: Vec<String> = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_id = ? AND action LIKE 'capacity_report%' ORDER BY rowid",
    )
    .bind(&fixture.employee)
    .fetch_all(fixture.app.database().pool())
    .await
    .expect("ler metadados da auditoria");
    assert_eq!(metadata.len(), 2);
    for entry in &metadata {
        assert!(
            !entry.contains("competência que não tenho"),
            "contexto não vaza para a auditoria: {entry}"
        );
        assert!(
            !entry.contains("evidência registrada"),
            "evidência não vaza para a auditoria: {entry}"
        );
        assert!(entry.contains("tarefa-14"), "tarefa preservada na trilha");
    }

    fixture.cleanup().await;
}
