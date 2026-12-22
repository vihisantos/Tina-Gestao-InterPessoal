//! Testes ponta a ponta da ligação automática do runtime ao
//! reporte de incapacidade (issues #22 e #31, resíduo da PR #178).
//!
//! Cobrem: ferramenta requerida por habilidade vigente sem
//! concessão gera reporte automático ao supervisor hierárquico com
//! a tarefa preservada e sem inferência; retry da mesma tarefa não
//! duplica a ocorrência, nem quando a nova tentativa falha por
//! motivo diferente (um reporte aberto por tarefa); falha transitória de
//! inferência não gera reporte; `finish_reason` estruturado
//! `length`/`content_filter` gera reporte de capacidade/política;
//! sucesso não gera reporte; isolamento entre empresas e
//! instalações; auditoria sem contexto/evidências; registro
//! automático direto idempotente e transitório sem linha.
//!
//! Bancos descartáveis, chave de teste e âncora em memória; a
//! inferência é roteirizada. O restante do caminho (perfil
//! aprovado, gateway auditado, habilidades, concessões, cadeia de
//! supervisão) é o de produção.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use crate::core::capacity_report::{
    CapacityReason, DetectedExecutionFailure, ExecutionFailureKind, ReportHandling, ReportState,
};
use crate::error::{Result, TinaError};
use crate::infra::agent_audit_chain::{
    record_event, AuditEventInput, MemoryAnchorStore, SignedAuditEvent,
};
use crate::infra::agent_credentials::register_credential;
use crate::infra::agent_execution::AuditEventRecorder;
use crate::infra::capacity_report;

const ACTOR: &str = "owner-capacity-runtime-test";
const INSTALLATION: &str = "capacity-runtime-install";
const MODEL: &str = "nvidia/nemotron-3.5-bolt-e4b";

fn cleanup_test_db(path: &PathBuf) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

struct TestRecorder {
    key: SigningKey,
    anchors: Arc<MemoryAnchorStore>,
}

impl AuditEventRecorder for TestRecorder {
    fn record<'a>(
        &'a self,
        pool: &'a sqlx::SqlitePool,
        installation_id: &'a str,
        credential_id: &'a str,
        input: AuditEventInput,
    ) -> Pin<Box<dyn Future<Output = Result<SignedAuditEvent>> + Send + 'a>> {
        Box::pin(async move {
            record_event(
                pool,
                installation_id,
                credential_id,
                &self.key,
                input,
                self.anchors.as_ref(),
            )
            .await
        })
    }
}

struct FakeComplete {
    queue: Mutex<VecDeque<Result<(Value, u64)>>>,
    calls: AtomicUsize,
}

impl FakeComplete {
    fn new(responses: Vec<Result<(Value, u64)>>) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(responses.into()),
            calls: AtomicUsize::new(0),
        })
    }

    async fn next(&self, _payload: Value) -> Result<(Value, u64)> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.queue
            .lock()
            .unwrap()
            .pop_front()
            .expect("resposta roteirizada esgotada")
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

fn complete_closure(
    fake: Arc<FakeComplete>,
) -> impl FnMut(Value) -> Pin<Box<dyn Future<Output = Result<(Value, u64)>> + Send>> {
    move |payload| {
        let fake = fake.clone();
        Box::pin(async move { fake.next(payload).await })
    }
}

fn finish_response(finish_reason: &str) -> Result<(Value, u64)> {
    Ok((
        json!({"choices":[{"finish_reason":finish_reason,"message":{"content":"parcial"}}]}),
        9,
    ))
}

fn stop_response(answer: &str) -> Result<(Value, u64)> {
    Ok((
        json!({"choices":[{"finish_reason":"stop","message":{"content":answer}}]}),
        12,
    ))
}

struct Fixture {
    app: crate::TinaApp,
    path: PathBuf,
    company: String,
    employee: String,
    supervisor: String,
    recorder: TestRecorder,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("tina-capacity-runtime-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app
            .owner_create_company("Empresa Runtime")
            .await
            .expect("create company");
        let department = app
            .owner_create_department(&company.id, "DEPT-RT", "Departamento Runtime", None)
            .await
            .expect("create department");
        let position = app
            .owner_create_position(&department.id, "Cargo Runtime", 2, 500, None)
            .await
            .expect("create position");
        let supervisor = app
            .owner_create_employee(&position.id, "Supervisora Runtime", None, None)
            .await
            .expect("create supervisor");
        let employee = app
            .owner_create_employee(&position.id, "Funcionária Runtime", None, None)
            .await
            .expect("create employee");
        app.owner_update_employee_supervisor(&employee.id, Some(&supervisor.id))
            .await
            .expect("assign supervisor");
        app.owner_approve_agent_model(
            &employee.id,
            &company.id,
            &department.id,
            &position.id,
            MODEL,
            "aprovação em teste isolado",
        )
        .await
        .expect("approve model profile");

        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        register_credential(
            app.database().pool(),
            &employee.id,
            &key.verifying_key().to_bytes(),
        )
        .await
        .expect("register credential");

        Self {
            app,
            path,
            company: company.id,
            employee: employee.id,
            supervisor: supervisor.id,
            recorder: TestRecorder {
                key,
                anchors: Arc::new(MemoryAnchorStore::default()),
            },
        }
    }

    /// Publica e vincula habilidade que requer `list_positions`
    /// (sem conceder a ferramenta): o requisito declarado sem
    /// concessão é o sinal estruturado de falta de ferramenta.
    async fn assign_skill_requiring_tool(&self) {
        let skill_id = self
            .app
            .owner_create_skill(&self.company, "Consultar cargos", "Objetivo de teste")
            .await
            .expect("create skill");
        let version = self
            .app
            .owner_create_skill_version(
                &skill_id,
                r#"{"steps":["consultar cargos"],"required_tools":["list_positions"]}"#,
            )
            .await
            .expect("create skill version");
        let run = self
            .app
            .owner_validate_skill_version(&skill_id, version)
            .await
            .expect("validate skill version");
        assert_eq!(run.result, "pass", "validação do fixture: {:?}", run.checks);
        self.app
            .owner_transition_skill_version(&skill_id, version, "published")
            .await
            .expect("publish skill version");
        self.app
            .owner_assign_employee_skill(&self.employee, &skill_id, version, "treinamento em teste")
            .await
            .expect("assign skill");
    }

    async fn reports(&self) -> Vec<crate::core::CapacityQueueEntry> {
        self.app
            .owner_company_capacity_reports(&self.company, false)
            .await
            .expect("listar reportes da empresa")
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        cleanup_test_db(&self.path);
    }
}

/// Incapacidade real detectada pelo runtime (habilidade vigente
/// requer ferramenta sem concessão) gera reporte automático ao
/// supervisor hierárquico, preservando a tarefa, sem inferência e
/// sem duplicar em retry da mesma tarefa.
#[tokio::test]
async fn falta_de_ferramenta_gera_reporte_automatico_sem_duplicar_no_retry() {
    let fixture = Fixture::new("missing-tool").await;
    fixture.assign_skill_requiring_tool().await;

    let task = "Consulte os cargos do departamento com a chave nvapi-SEGREDO-PLANTADO-7.";
    for attempt in 0..2 {
        let fake = FakeComplete::new(vec![]);
        let error = fixture
            .app
            .run_employee_with(
                &fixture.employee,
                task,
                &fixture.recorder,
                complete_closure(fake.clone()),
            )
            .await
            .expect_err("sem concessão, a execução é recusada");
        assert!(
            matches!(error, TinaError::PermissionDenied(_)),
            "tentativa {attempt}: {error}"
        );
        assert_eq!(fake.calls(), 0, "nenhuma inferência sem a ferramenta");
    }

    let reports = fixture.reports().await;
    assert_eq!(reports.len(), 1, "retry não duplica a ocorrência aberta");
    let report = &reports[0].report;
    assert_eq!(report.reason, CapacityReason::MissingTool);
    assert_eq!(report.handling, ReportHandling::EscalatedToSupervisor);
    assert_eq!(report.state, ReportState::Open);
    assert_eq!(report.employee_id, fixture.employee);
    assert_eq!(
        report.supervisor_id.as_deref(),
        Some(fixture.supervisor.as_str()),
        "escala ao supervisor hierárquico real"
    );
    assert_eq!(report.company_id, fixture.company);
    assert!(
        report.context_summary.contains("Tarefa preservada:"),
        "contexto preserva a tarefa: {}",
        report.context_summary
    );
    assert!(
        !report.context_summary.contains("SEGREDO-PLANTADO"),
        "segredo da tarefa é redigido do contexto: {}",
        report.context_summary
    );
    assert!(
        report
            .evidence
            .iter()
            .any(|item| item.contains("list_positions")),
        "evidência estruturada nomeia a ferramenta: {:?}",
        report.evidence
    );

    // Fila do supervisor contém a ocorrência; a de outro
    // funcionário da mesma empresa, não.
    let supervisor_queue = capacity_report::list_capacity_reports_for_supervisor(
        fixture.app.database().pool(),
        INSTALLATION,
        &fixture.supervisor,
        true,
    )
    .await
    .expect("fila do supervisor");
    assert_eq!(supervisor_queue.len(), 1);
    let other_queue = capacity_report::list_capacity_reports_for_supervisor(
        fixture.app.database().pool(),
        INSTALLATION,
        &fixture.employee,
        true,
    )
    .await
    .expect("fila de outro funcionário");
    assert!(other_queue.is_empty());

    // Auditoria do registro sem contexto nem evidências, e um só
    // evento apesar dos dois retries.
    let metadata: Vec<String> = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_id = ? AND action = 'capacity_report_filed' ORDER BY rowid",
    )
    .bind(&fixture.employee)
    .fetch_all(fixture.app.database().pool())
    .await
    .expect("auditoria do reporte automático");
    assert_eq!(metadata.len(), 1, "um evento de registro: {metadata:?}");
    assert!(!metadata[0].contains("SEGREDO-PLANTADO"), "{}", metadata[0]);
    assert!(
        !metadata[0].contains("Tarefa preservada"),
        "{}",
        metadata[0]
    );
    assert!(!metadata[0].contains("list_positions"), "{}", metadata[0]);

    fixture.cleanup().await;
}

/// Falha transitória/técnica de inferência não gera reporte (nem
/// fundamenta contratação) e o sucesso seguinte também não.
#[tokio::test]
async fn falha_transitoria_de_inferencia_nao_gera_reporte() {
    let fixture = Fixture::new("transient").await;

    let fake = FakeComplete::new(vec![Err(TinaError::Inference(
        "falha de conexão NVIDIA".into(),
    ))]);
    let error = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Resuma o departamento.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect_err("inferência indisponível falha a execução");
    assert!(matches!(error, TinaError::Inference(_)), "{error}");
    assert!(
        fixture.reports().await.is_empty(),
        "transitório não gera reporte automático"
    );

    let fake = FakeComplete::new(vec![stop_response("Resumo pronto.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Resuma o departamento.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("nova tentativa conclui");
    assert_eq!(run.answer, "Resumo pronto.");
    assert!(
        fixture.reports().await.is_empty(),
        "sucesso não gera reporte"
    );

    fixture.cleanup().await;
}

/// `finish_reason` estruturado do provedor: `length` é limite de
/// capacidade e `content_filter` é negação de política — ambos
/// escalam ao supervisor sem ler o conteúdo da resposta.
#[tokio::test]
async fn finish_reason_estruturado_gera_reporte_de_capacidade_e_politica() {
    for (label, finish_reason, reason) in [
        ("length", "length", CapacityReason::Capacity),
        (
            "content-filter",
            "content_filter",
            CapacityReason::PolicyDenied,
        ),
    ] {
        let fixture = Fixture::new(label).await;
        let fake = FakeComplete::new(vec![finish_response(finish_reason)]);
        fixture
            .app
            .run_employee_with(
                &fixture.employee,
                "Produza o relatório completo do trimestre.",
                &fixture.recorder,
                complete_closure(fake),
            )
            .await
            .expect_err("resposta incompleta falha a execução");

        let reports = fixture.reports().await;
        assert_eq!(reports.len(), 1, "{finish_reason} gera um reporte");
        let report = &reports[0].report;
        assert_eq!(report.reason, reason, "{finish_reason}");
        assert_eq!(report.handling, ReportHandling::EscalatedToSupervisor);
        assert_eq!(
            report.supervisor_id.as_deref(),
            Some(fixture.supervisor.as_str())
        );
        assert!(
            report
                .evidence
                .iter()
                .any(|item| item.contains(finish_reason)),
            "evidência é só o código estruturado: {:?}",
            report.evidence
        );
        assert!(
            !report.context_summary.contains("parcial"),
            "conteúdo da resposta não entra no reporte: {}",
            report.context_summary
        );
        fixture.cleanup().await;
    }
}

/// Registro automático direto: transitório não grava linha,
/// incapacidade é idempotente na mesma tarefa (inclusive com
/// motivo diferente na nova tentativa, que devolve a ocorrência
/// aberta) e outra instalação não registra nem enxerga o reporte.
#[tokio::test]
async fn registro_automatico_idempotente_e_isolado() {
    let fixture = Fixture::new("direct").await;
    let pool = fixture.app.database().pool();

    let transient = DetectedExecutionFailure {
        kind: ExecutionFailureKind::ProviderTransient,
        context_summary: "Provedor indisponível durante a execução da tarefa.".into(),
        evidence: vec!["timeout do provedor".into()],
    };
    let none = capacity_report::file_automatic_capacity_report(
        pool,
        INSTALLATION,
        &fixture.employee,
        "tarefa-direta-1",
        &transient,
    )
    .await
    .expect("transitório não é erro");
    assert!(none.is_none(), "transitório não gera reporte");
    assert!(fixture.reports().await.is_empty());

    let missing_tool = DetectedExecutionFailure {
        kind: ExecutionFailureKind::MissingTool,
        context_summary: "Ferramenta requerida sem concessão vigente para a tarefa.".into(),
        evidence: vec!["ferramenta sem concessão vigente: list_positions".into()],
    };
    let first = capacity_report::file_automatic_capacity_report(
        pool,
        INSTALLATION,
        &fixture.employee,
        "tarefa-direta-1",
        &missing_tool,
    )
    .await
    .expect("primeiro registro automático")
    .expect("incapacidade gera reporte");
    let retry = capacity_report::file_automatic_capacity_report(
        pool,
        INSTALLATION,
        &fixture.employee,
        "tarefa-direta-1",
        &missing_tool,
    )
    .await
    .expect("retry idempotente")
    .expect("retry devolve a ocorrência aberta");
    assert_eq!(retry.id, first.id, "mesma ocorrência, sem duplicar");
    assert_eq!(fixture.reports().await.len(), 1);

    // Mesma tarefa, motivo diferente: um reporte aberto por
    // tarefa — devolve a ocorrência existente (primeira detecção
    // vence), sem nova linha.
    let other_reason = DetectedExecutionFailure {
        kind: ExecutionFailureKind::CapacityLimit,
        context_summary: "Limite de capacidade atingido durante a tarefa.".into(),
        evidence: vec!["finish_reason do provedor: length".into()],
    };
    let second_reason = capacity_report::file_automatic_capacity_report(
        pool,
        INSTALLATION,
        &fixture.employee,
        "tarefa-direta-1",
        &other_reason,
    )
    .await
    .expect("segundo motivo não é erro")
    .expect("devolve a ocorrência aberta");
    assert_eq!(second_reason.id, first.id, "mesma ocorrência aberta");
    assert_eq!(
        second_reason.reason,
        CapacityReason::MissingTool,
        "primeira detecção vence"
    );
    assert_eq!(fixture.reports().await.len(), 1, "sem nova linha");

    // Outra instalação: não registra para este funcionário nem
    // enxerga o reporte existente.
    assert!(
        capacity_report::file_automatic_capacity_report(
            pool,
            "outra-instalacao",
            &fixture.employee,
            "tarefa-direta-2",
            &missing_tool,
        )
        .await
        .is_err(),
        "funcionário fora da instalação não reporta"
    );
    let foreign = capacity_report::get_capacity_report(pool, "outra-instalacao", &first.id)
        .await
        .expect("leitura escopada");
    assert!(foreign.is_none(), "outra instalação não enxerga o reporte");
    let foreign_queue = capacity_report::list_capacity_reports_by_company(
        pool,
        "outra-instalacao",
        &fixture.company,
        false,
    )
    .await
    .expect("fila escopada");
    assert!(foreign_queue.is_empty());
    assert_eq!(fixture.reports().await.len(), 1, "nada vazou nem duplicou");

    fixture.cleanup().await;
}

/// Mesma tarefa pelo runtime falhando por motivos diferentes em
/// tentativas distintas mantém um único reporte aberto: a
/// identidade da tarefa não inclui o motivo, a primeira detecção
/// vence e a segunda tentativa não cria linha nem evento novo.
#[tokio::test]
async fn mesma_tarefa_motivos_diferentes_um_unico_reporte_aberto() {
    let fixture = Fixture::new("same-task-other-reason").await;
    let task = "Produza o relatório completo do trimestre.";

    // Primeira tentativa: limite de capacidade (`length`).
    let fake = FakeComplete::new(vec![finish_response("length")]);
    fixture
        .app
        .run_employee_with(
            &fixture.employee,
            task,
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect_err("resposta incompleta falha a execução");
    let reports = fixture.reports().await;
    assert_eq!(reports.len(), 1, "primeira detecção gera o reporte");
    assert_eq!(reports[0].report.reason, CapacityReason::Capacity);
    let first_id = reports[0].report.id.clone();

    // Segunda tentativa da mesma tarefa, agora falhando por falta
    // de ferramenta (habilidade vigente sem concessão, antes de
    // qualquer inferência): nenhum reporte novo nasce.
    fixture.assign_skill_requiring_tool().await;
    let fake = FakeComplete::new(vec![]);
    let error = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            task,
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("sem concessão, a execução é recusada");
    assert!(
        matches!(error, TinaError::PermissionDenied(_)),
        "segundo motivo é falta de ferramenta: {error}"
    );
    assert_eq!(fake.calls(), 0, "nenhuma inferência sem a ferramenta");

    let reports = fixture.reports().await;
    assert_eq!(
        reports.len(),
        1,
        "mesma tarefa com motivo diferente não abre segundo reporte"
    );
    assert_eq!(reports[0].report.id, first_id, "mesma ocorrência aberta");
    assert_eq!(
        reports[0].report.reason,
        CapacityReason::Capacity,
        "primeira detecção vence"
    );
    assert_eq!(reports[0].report.state, ReportState::Open);

    // Um único evento de registro: a segunda tentativa não gravou
    // linha nem evento.
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_id = ? AND action = 'capacity_report_filed' ORDER BY rowid",
    )
    .bind(&fixture.employee)
    .fetch_all(fixture.app.database().pool())
    .await
    .expect("auditoria do reporte automático");
    assert_eq!(events.len(), 1, "um evento de registro: {events:?}");

    fixture.cleanup().await;
}

impl Fixture {
    /// Publica habilidade simples (sem ferramentas requeridas) na
    /// empresa indicada, sem vincular a ninguém.
    async fn publish_skill(&self, company: &str, name: &str) -> (String, i64) {
        let skill_id = self
            .app
            .owner_create_skill(company, name, "Objetivo de teste")
            .await
            .expect("create skill");
        let version = self
            .app
            .owner_create_skill_version(&skill_id, r#"{"steps":["executar o procedimento"]}"#)
            .await
            .expect("create skill version");
        let run = self
            .app
            .owner_validate_skill_version(&skill_id, version)
            .await
            .expect("validate skill version");
        assert_eq!(run.result, "pass", "validação do fixture: {:?}", run.checks);
        self.app
            .owner_transition_skill_version(&skill_id, version, "published")
            .await
            .expect("publish skill version");
        (skill_id, version)
    }

    async fn run_declared(
        &self,
        task: &str,
        required: &[String],
        fake: Arc<FakeComplete>,
    ) -> Result<crate::infra::employee_runtime::EmployeeRun> {
        match self
            .app
            .run_employee_declared(
                &self.employee,
                task,
                required,
                false,
                &self.recorder,
                complete_closure(fake),
            )
            .await?
        {
            crate::infra::employee_runtime::EmployeeRunOutcome::Delivered(run) => Ok(run),
            crate::infra::employee_runtime::EmployeeRunOutcome::AwaitingReview { .. } => {
                panic!("execução sem revisão não aguarda revisão")
            }
        }
    }
}

/// Competência declarada (#22): habilidade requerida publicada na
/// empresa mas sem vínculo vigente recusa a execução antes da
/// inferência e gera um único reporte `missing_skill` ao
/// supervisor, sem duplicar no retry nem quando a mesma tarefa
/// depois falha por outro motivo; vinculado o funcionário, a
/// mesma tarefa executa.
#[tokio::test]
async fn competencia_declarada_ausente_gera_reporte_missing_skill_unico() {
    let fixture = Fixture::new("missing-skill").await;
    let (skill_id, version) = fixture
        .publish_skill(&fixture.company, "Revisar contratos")
        .await;
    let required = vec![skill_id.clone()];
    let task = "Revise o contrato com a chave nvapi-SEGREDO-PLANTADO-9.";

    for attempt in 0..2 {
        let fake = FakeComplete::new(vec![]);
        let error = fixture
            .run_declared(task, &required, fake.clone())
            .await
            .expect_err("sem vínculo vigente, a execução é recusada");
        assert!(
            matches!(error, TinaError::PermissionDenied(_)),
            "tentativa {attempt}: {error}"
        );
        assert_eq!(fake.calls(), 0, "nenhuma inferência sem a competência");
    }

    let reports = fixture.reports().await;
    assert_eq!(reports.len(), 1, "retry não duplica a ocorrência aberta");
    let report = &reports[0].report;
    assert_eq!(report.reason, CapacityReason::MissingSkill);
    assert_eq!(report.handling, ReportHandling::EscalatedToSupervisor);
    assert_eq!(report.state, ReportState::Open);
    assert_eq!(
        report.supervisor_id.as_deref(),
        Some(fixture.supervisor.as_str()),
        "escala ao supervisor hierárquico real"
    );
    assert!(
        report.context_summary.contains("Tarefa preservada:"),
        "contexto preserva a tarefa: {}",
        report.context_summary
    );
    assert!(
        !report.context_summary.contains("SEGREDO-PLANTADO"),
        "segredo da tarefa é redigido do contexto: {}",
        report.context_summary
    );
    assert!(
        report
            .evidence
            .iter()
            .any(|item| item.contains("Revisar contratos") && item.contains(&skill_id)),
        "evidência estruturada nomeia a habilidade declarada: {:?}",
        report.evidence
    );
    let first_id = report.id.clone();

    // Vinculada a competência, a mesma tarefa que agora falha por
    // limite de capacidade não abre segundo reporte: um reporte
    // aberto por tarefa, primeira detecção vence.
    fixture
        .app
        .owner_assign_employee_skill(&fixture.employee, &skill_id, version, "treinamento")
        .await
        .expect("assign skill");
    let fake = FakeComplete::new(vec![finish_response("length")]);
    fixture
        .run_declared(task, &required, fake)
        .await
        .expect_err("resposta incompleta falha a execução");
    let reports = fixture.reports().await;
    assert_eq!(reports.len(), 1, "outro motivo não duplica a ocorrência");
    assert_eq!(reports[0].report.id, first_id);
    assert_eq!(reports[0].report.reason, CapacityReason::MissingSkill);

    // Com a competência vigente, a tarefa declarada executa.
    let fake = FakeComplete::new(vec![stop_response("Contrato revisado.")]);
    let run = fixture
        .run_declared(task, &required, fake.clone())
        .await
        .expect("competência presente executa");
    assert_eq!(run.answer, "Contrato revisado.");
    assert_eq!(fake.calls(), 1);
    assert_eq!(fixture.reports().await.len(), 1, "sucesso não gera reporte");

    fixture.cleanup().await;
}

/// Competência declarada presente executa e, sem declaração, o
/// comportamento atual fica intacto: nenhum reporte novo nasce,
/// mesmo existindo habilidade publicada não vinculada.
#[tokio::test]
async fn competencia_presente_e_sem_declaracao_nao_geram_reporte() {
    let fixture = Fixture::new("declared-ok").await;
    let (skill_id, version) = fixture
        .publish_skill(&fixture.company, "Atender clientes")
        .await;
    fixture
        .app
        .owner_assign_employee_skill(&fixture.employee, &skill_id, version, "contratação")
        .await
        .expect("assign skill");
    // Outra habilidade publicada e não vinculada não interfere sem
    // declaração.
    fixture
        .publish_skill(&fixture.company, "Fechar caixa")
        .await;

    let fake = FakeComplete::new(vec![stop_response("Atendimento feito.")]);
    let run = fixture
        .run_declared("Atenda o cliente.", &[skill_id], fake)
        .await
        .expect("competência declarada presente executa");
    assert_eq!(run.answer, "Atendimento feito.");

    let fake = FakeComplete::new(vec![stop_response("Resumo feito.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Resuma o dia.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("sem declaração executa como sempre");
    assert_eq!(run.answer, "Resumo feito.");
    assert!(
        fixture.reports().await.is_empty(),
        "nenhum reporte sem falta declarada"
    );

    fixture.cleanup().await;
}

/// Declaração fora do escopo ou sem versão publicada recusa de
/// forma fail-closed com erro sanitizado idêntico e sem reporte:
/// habilidade de outra empresa, id inexistente e habilidade só em
/// rascunho são indistinguíveis e não inventam competência.
#[tokio::test]
async fn declaracao_fora_de_escopo_ou_sem_publicacao_recusa_sem_reporte() {
    let fixture = Fixture::new("declared-out-of-scope").await;
    let other_company = fixture
        .app
        .owner_create_company("Outra Empresa")
        .await
        .expect("create other company");
    let (foreign_skill, _) = fixture
        .publish_skill(&other_company.id, "Habilidade Alheia Secreta")
        .await;
    let draft_skill = fixture
        .app
        .owner_create_skill(&fixture.company, "Habilidade Em Rascunho", "Objetivo")
        .await
        .expect("create draft skill");
    fixture
        .app
        .owner_create_skill_version(&draft_skill, r#"{"steps":["rascunho"]}"#)
        .await
        .expect("create draft version");

    let mut messages = Vec::new();
    for declared in [foreign_skill, "id-inexistente".to_owned(), draft_skill] {
        let fake = FakeComplete::new(vec![]);
        let error = fixture
            .run_declared("Execute a tarefa declarada.", &[declared], fake.clone())
            .await
            .expect_err("declaração indisponível recusa a execução");
        assert!(matches!(error, TinaError::PermissionDenied(_)), "{error}");
        assert_eq!(fake.calls(), 0, "nenhuma inferência na recusa");
        messages.push(error.to_string());
    }
    assert!(
        messages.windows(2).all(|pair| pair[0] == pair[1]),
        "erro sanitizado idêntico, sem vazar existência nem escopo: {messages:?}"
    );
    assert!(
        !messages[0].contains("Alheia") && !messages[0].contains("Rascunho"),
        "nome fora do escopo não vaza: {}",
        messages[0]
    );
    assert!(
        fixture.reports().await.is_empty(),
        "sem competência atribuível não nasce reporte"
    );

    fixture.cleanup().await;
}

/// Competência declarada retirada durante a execução (vínculo
/// removido enquanto a inferência roda) recusa a entrega com o
/// mesmo sinal `missing_skill` da falta prévia, sem duplicar o
/// reporte no retry da mesma tarefa.
#[tokio::test]
async fn competencia_retirada_durante_execucao_recusa_entrega_sem_duplicar() {
    let fixture = Fixture::new("declared-withdrawn").await;
    let (skill_id, version) = fixture
        .publish_skill(&fixture.company, "Auditar folha")
        .await;
    fixture
        .app
        .owner_assign_employee_skill(&fixture.employee, &skill_id, version, "contratação")
        .await
        .expect("assign skill");
    let required = vec![skill_id.clone()];
    let task = "Audite a folha do mês.";

    // A retirada acontece dentro da inferência roteirizada: a
    // revalidação anterior à entrega precisa recusar o resultado
    // produzido sem a competência declarada.
    let pool = fixture.app.database().pool().clone();
    let employee = fixture.employee.clone();
    let withdrawn_skill = skill_id.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_in_complete = calls.clone();
    let complete = move |_payload: Value| {
        let pool = pool.clone();
        let employee = employee.clone();
        let withdrawn_skill = withdrawn_skill.clone();
        let calls = calls_in_complete.clone();
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            sqlx::query("DELETE FROM skill_assignments WHERE employee_id = ? AND skill_id = ?")
                .bind(&employee)
                .bind(&withdrawn_skill)
                .execute(&pool)
                .await
                .expect("retirar vínculo durante a execução");
            stop_response("Folha auditada.")
        }) as Pin<Box<dyn Future<Output = Result<(Value, u64)>> + Send>>
    };
    let error = fixture
        .app
        .run_employee_declared(
            &fixture.employee,
            task,
            &required,
            false,
            &fixture.recorder,
            complete,
        )
        .await
        .expect_err("entrega sem a competência declarada é recusada");
    assert!(matches!(error, TinaError::PermissionDenied(_)), "{error}");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "inferência já tinha rodado"
    );

    let reports = fixture.reports().await;
    assert_eq!(reports.len(), 1, "retirada gera um único reporte");
    assert_eq!(reports[0].report.reason, CapacityReason::MissingSkill);
    assert_eq!(
        reports[0].report.supervisor_id.as_deref(),
        Some(fixture.supervisor.as_str())
    );

    // Retry da mesma tarefa, agora sem vínculo desde o início:
    // recusa antes da inferência e não duplica a ocorrência.
    let fake = FakeComplete::new(vec![]);
    fixture
        .run_declared(task, &required, fake.clone())
        .await
        .expect_err("sem vínculo, o retry também é recusado");
    assert_eq!(fake.calls(), 0, "retry recusa antes da inferência");
    assert_eq!(fixture.reports().await.len(), 1, "retry não duplica");

    fixture.cleanup().await;
}

/// Normalização da declaração: duplicados e espaços são
/// aparados/deduplicados e a tarefa executa; declaração malformada
/// (vazia, extensa ou longa demais, inclusive 21 cópias do mesmo
/// id, pois o teto vale antes do dedupe) é erro de validação do
/// chamador, sem inferência e sem reporte.
#[tokio::test]
async fn declaracao_normaliza_duplicados_e_recusa_malformada() {
    let fixture = Fixture::new("declared-normalize").await;
    let (skill_id, version) = fixture
        .publish_skill(&fixture.company, "Emitir relatório")
        .await;
    fixture
        .app
        .owner_assign_employee_skill(&fixture.employee, &skill_id, version, "contratação")
        .await
        .expect("assign skill");

    let duplicated = vec![
        format!("  {skill_id}  "),
        skill_id.clone(),
        format!("{skill_id} "),
    ];
    let fake = FakeComplete::new(vec![stop_response("Relatório emitido.")]);
    let run = fixture
        .run_declared("Emita o relatório.", &duplicated, fake.clone())
        .await
        .expect("duplicados normalizados executam");
    assert_eq!(run.answer, "Relatório emitido.");
    assert_eq!(fake.calls(), 1);

    let malformed: Vec<Vec<String>> = vec![
        vec![String::new()],
        vec!["   ".to_owned()],
        vec!["x".repeat(129)],
        (0..21).map(|index| format!("habilidade-{index}")).collect(),
        vec![skill_id.clone(); 21],
    ];
    for declared in malformed {
        let fake = FakeComplete::new(vec![]);
        let error = fixture
            .run_declared("Emita o relatório.", &declared, fake.clone())
            .await
            .expect_err("declaração malformada é recusada");
        assert!(
            matches!(error, TinaError::Validation(_)),
            "declaração {declared:?}: {error}"
        );
        assert_eq!(fake.calls(), 0, "nenhuma inferência na validação");
    }
    assert!(
        fixture.reports().await.is_empty(),
        "erro do chamador não gera reporte"
    );

    fixture.cleanup().await;
}
