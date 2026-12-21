//! Testes ponta a ponta da revisão do responsável na execução
//! (issue #158): gate `awaiting_approval` no executor, retenção
//! durável do resultado, decisão que entrega ou descarta,
//! recuperação pós-reinício, bloqueio durante a espera, escopo,
//! sessão e o quadro de supervisão do Comando Central.
//!
//! Todos os testes usam bancos descartáveis, chave de teste e
//! âncora em memória — nenhum cofre real é tocado.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use crate::core::execution_review::ReviewState;
use crate::core::operational_state::{OperationalState, TransitionOrigin};
use crate::error::{Result, TinaError};
use crate::infra::agent_audit_chain::{
    record_event, verify_stored_history, AnchorStore, AuditEventInput, MemoryAnchorStore,
    SignedAuditEvent,
};
use crate::infra::agent_credentials::register_credential;
use crate::infra::agent_execution::{
    digest_from_hex, execute_employee_work, minimized_digest, record_outcome_with_digest,
    AuditEventRecorder, ExecutionOutcome, ExecutionRequest, WorkOutput,
};
use crate::infra::employee_runtime::EmployeeRunOutcome;
use crate::infra::execution_review;
use crate::infra::OperationalStateService;

const ACTOR: &str = "owner-review-test";
const INSTALLATION: &str = "review-install";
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
}

impl FakeComplete {
    fn new(responses: Vec<Result<(Value, u64)>>) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(responses.into()),
        })
    }
}

fn complete_closure(
    fake: Arc<FakeComplete>,
) -> impl FnMut(Value) -> Pin<Box<dyn Future<Output = Result<(Value, u64)>> + Send>> {
    move |_payload| {
        let fake = fake.clone();
        Box::pin(async move {
            fake.queue
                .lock()
                .unwrap()
                .pop_front()
                .expect("resposta roteirizada esgotada")
        })
    }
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
    credential_id: String,
    recorder: TestRecorder,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        Self::new_at(label, INSTALLATION, ACTOR).await
    }

    async fn new_at(label: &str, installation: &str, actor: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("tina-review-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, installation, actor)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app
            .owner_create_company("Empresa Revisão")
            .await
            .expect("create company");
        let department = app
            .owner_create_department(&company.id, "DEPT-REV", "Departamento Revisão", None)
            .await
            .expect("create department");
        let position = app
            .owner_create_position(&department.id, "Cargo Revisão", 2, 500, None)
            .await
            .expect("create position");
        let supervisor = app
            .owner_create_employee(&position.id, "Supervisora", None, None)
            .await
            .expect("create supervisor");
        let employee = app
            .owner_create_employee(&position.id, "Funcionária Revisada", None, None)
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
        let credential_id = register_credential(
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
            credential_id,
            recorder: TestRecorder {
                key,
                anchors: Arc::new(MemoryAnchorStore::default()),
            },
        }
    }

    async fn run_with_review(&self, answer: &str) -> String {
        let fake = FakeComplete::new(vec![stop_response(answer)]);
        let outcome = self
            .app
            .run_employee_with_review(
                &self.employee,
                "Prepare o relatório revisado.",
                true,
                &self.recorder,
                complete_closure(fake),
            )
            .await
            .expect("execução com revisão deve reter o resultado");
        match outcome {
            EmployeeRunOutcome::AwaitingReview { review_id } => review_id,
            EmployeeRunOutcome::Delivered(_) => {
                panic!("execução com revisão não pode entregar direto")
            }
        }
    }

    async fn events(&self) -> Vec<crate::infra::agent_audit_chain::AuditEventRecord> {
        self.app
            .owner_list_agent_audit_events(&self.employee, None, None, None, 50)
            .await
            .expect("list audit events")
    }

    async fn state(&self) -> OperationalState {
        self.app
            .owner_employee_operational_state(&self.employee)
            .await
            .expect("operational state")
            .state
    }

    async fn assert_chain_valid(&self, expected_events: i64) {
        let verification = self
            .app
            .verify_agent_audit_history_with(&self.employee, self.recorder.anchors.as_ref())
            .await
            .expect("verify history");
        assert!(
            verification.valid,
            "cadeia deve verificar: {verification:?}"
        );
        assert_eq!(verification.events, expected_events);
        let anchor = self
            .recorder
            .anchors
            .load(&self.credential_id)
            .expect("load anchor");
        assert!(
            verify_stored_history(
                self.app.database().pool(),
                INSTALLATION,
                &self.credential_id,
                anchor,
            )
            .await
            .expect("verify stored history"),
            "verify_stored_history deve ser verde sobre os eventos reais"
        );
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        cleanup_test_db(&self.path);
    }
}

/// Execução delegada com revisão retida: delegação da supervisora
/// para a funcionária, trabalho bem-sucedido retido aguardando a
/// decisão.
async fn delegated_review(fixture: &Fixture, delegation_id: &str) -> String {
    delegated_review_from(fixture, delegation_id, &fixture.supervisor.clone()).await
}

/// Execução delegada com revisão retida a partir de um delegante
/// qualquer (ex.: delegante sem subordinados, para o vetor de
/// transferência do delegante).
async fn delegated_review_from(
    fixture: &Fixture,
    delegation_id: &str,
    delegator_id: &str,
) -> String {
    let pool = fixture.app.database().pool();
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description) \
         VALUES (?, ?, ?, 'Tarefa delegada com revisão')",
    )
    .bind(delegation_id)
    .bind(delegator_id)
    .bind(&fixture.employee)
    .execute(pool)
    .await
    .expect("insert delegation");

    let request = ExecutionRequest {
        task_id: delegation_id.into(),
        delegation_id: Some(delegation_id.into()),
        requester_id: delegator_id.to_string(),
        delegator_id: Some(delegator_id.to_string()),
        action: "delegated_task".into(),
        resource_type: "delegation".into(),
        resource_id: delegation_id.into(),
        model_id: MODEL.into(),
        model_version: "1".into(),
        payload_before: Some(json!({"task_description": "Tarefa delegada com revisão"})),
        require_review: true,
    };
    let outcome = execute_employee_work(
        pool,
        INSTALLATION,
        ACTOR,
        &fixture.employee,
        request,
        &fixture.recorder,
        async {
            Ok(WorkOutput {
                value: 42,
                payload_after: Some(json!({"result": "feito"})),
                retained_content: Some(json!({"result": "feito"})),
            })
        },
    )
    .await
    .expect("delegated work retained");
    let ExecutionOutcome::AwaitingReview { review_id, .. } = outcome else {
        panic!("trabalho delegado com revisão deve aguardar");
    };
    review_id
}

/// Encerra a delegação por escrita direta, como um executor de
/// delegações faria durante a espera da revisão.
async fn set_delegation_status(fixture: &Fixture, delegation_id: &str, status: &str) {
    sqlx::query("UPDATE delegations SET status = ? WHERE id = ?")
        .bind(status)
        .bind(delegation_id)
        .execute(fixture.app.database().pool())
        .await
        .expect("update delegation status");
}

/// Grava o evento assinado da decisão desta revisão (tarefa,
/// credencial e digest da própria revisão) e o vincula, simulando
/// a decisão interrompida depois de gravar o evento.
async fn link_recorded_decision_event(fixture: &Fixture, review_id: &str, outcome: &str) -> String {
    let pool = fixture.app.database().pool();
    let review = execution_review::get_review(pool, INSTALLATION, review_id)
        .await
        .expect("get review")
        .expect("revisão existe");
    let request = ExecutionRequest {
        task_id: review.task_id.clone(),
        delegation_id: review.delegation_id.clone(),
        requester_id: review.requester_id.clone(),
        delegator_id: review.delegator_id.clone(),
        action: review.action.clone(),
        resource_type: review.resource_type.clone(),
        resource_id: review.resource_id.clone(),
        model_id: review.model_id.clone(),
        model_version: review.model_version.clone(),
        payload_before: None,
        require_review: true,
    };
    let digest = digest_from_hex(&review.payload_digest).expect("digest da revisão");
    let reason = if outcome == "executed" {
        None
    } else {
        Some("Decisão registrada em teste")
    };
    let event = record_outcome_with_digest(
        pool,
        INSTALLATION,
        &fixture.employee,
        &fixture.credential_id,
        &request,
        &fixture.supervisor,
        outcome,
        reason,
        digest,
        &fixture.recorder,
    )
    .await
    .expect("record decision event");
    sqlx::query(
        "UPDATE employee_execution_reviews SET state = 'deciding' \
         WHERE id = ? AND state = 'pending'",
    )
    .bind(review_id)
    .execute(pool)
    .await
    .expect("open deciding");
    sqlx::query("UPDATE employee_execution_reviews SET audit_event_id = ? WHERE id = ?")
        .bind(&event.id)
        .bind(review_id)
        .execute(pool)
        .await
        .expect("link recorded event");
    event.id
}

/// (a) Execução com revisão termina em `awaiting_approval`, sem
/// evento `executed` e sem entregar o resultado.
#[tokio::test]
async fn execucao_com_revisao_retem_resultado_sem_evento_executed() {
    let fixture = Fixture::new("retem").await;
    let review_id = fixture.run_with_review("Relatório retido.").await;

    assert_eq!(fixture.state().await, OperationalState::AwaitingApproval);
    assert!(
        fixture.events().await.is_empty(),
        "nenhum evento assinado antes da decisão"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "conteúdo retido não é entregue antes da aprovação"
    );

    let review = fixture
        .app
        .owner_employee_execution_review(&fixture.employee)
        .await
        .expect("pending review")
        .expect("revisão pendente existe");
    assert_eq!(review.id, review_id);
    assert_eq!(review.state, ReviewState::Pending);
    assert_eq!(review.retained_content["answer"], "Relatório retido.");

    let history = fixture
        .app
        .owner_employee_operational_history(&fixture.employee)
        .await
        .expect("operational history");
    let last = history.last().expect("transição de revisão");
    assert_eq!(last.new_state, OperationalState::AwaitingApproval);
    assert_eq!(last.origin, TransitionOrigin::Executor);

    // A fila genérica não fura a revisão: aprovar pela transição
    // direta do serviço é rejeitado enquanto a revisão está pendente.
    let bypass = OperationalStateService::new(fixture.app.database().pool())
        .transition(
            &fixture.employee,
            &fixture.company,
            OperationalState::Working,
            TransitionOrigin::Owner,
            "Tentativa de furar a revisão",
            Some(ACTOR),
            None,
        )
        .await;
    assert!(
        bypass.is_err(),
        "transição genérica não pode furar a revisão"
    );
    assert_eq!(fixture.state().await, OperationalState::AwaitingApproval);

    fixture.cleanup().await;
}

/// (b) Aprovação entrega o conteúdo, grava `executed` na decisão e
/// fecha a trilha da delegação.
#[tokio::test]
async fn aprovacao_entrega_grava_executed_e_fecha_trilha() {
    let fixture = Fixture::new("aprova").await;
    let review_id = fixture.run_with_review("Relatório aprovado.").await;

    let decision = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Revisei o relatório e está de acordo com o pedido",
            &fixture.recorder,
        )
        .await
        .expect("aprovação deve concluir");
    assert_eq!(decision.review.state, ReviewState::Approved);
    let delivered = decision
        .delivered_content
        .expect("aprovação entrega o conteúdo");
    assert_eq!(delivered["answer"], "Relatório aprovado.");
    assert_eq!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .expect("conteúdo entregue legível")["answer"],
        "Relatório aprovado."
    );

    assert_eq!(fixture.state().await, OperationalState::Available);
    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "executed");
    assert_eq!(events[0].action, "experimental_run");
    assert_eq!(
        events[0].reviewer_id.as_deref(),
        Some(fixture.supervisor.as_str()),
        "revisor é o responsável resolvido na decisão"
    );
    assert_eq!(
        decision.review.audit_event_id.as_deref(),
        Some(events[0].id.as_str())
    );

    let history = fixture
        .app
        .owner_employee_operational_history(&fixture.employee)
        .await
        .expect("operational history");
    let states: Vec<OperationalState> = history
        .iter()
        .map(|transition| transition.new_state)
        .collect();
    assert_eq!(
        states,
        vec![
            OperationalState::Available,
            OperationalState::Working,
            OperationalState::AwaitingApproval,
            OperationalState::Working,
            OperationalState::Available,
        ],
        "trilha completa da revisão: {history:?}"
    );
    assert_eq!(history[3].origin, TransitionOrigin::Owner);
    assert_eq!(history[4].origin, TransitionOrigin::Executor);

    // Decidir de novo não altera a decisão registrada.
    assert!(fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            false,
            "Tentativa de mudar a decisão",
            &fixture.recorder,
        )
        .await
        .is_err());

    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// (c) Recusa não entrega, registra motivo e evento `denied`, e o
/// conteúdo retido não vaza para a entrega.
#[tokio::test]
async fn recusa_nao_entrega_e_registra_motivo_e_evento() {
    let fixture = Fixture::new("recusa").await;
    let review_id = fixture.run_with_review("Relatório recusado.").await;

    let decision = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            false,
            "Faltou a fonte dos números do relatório",
            &fixture.recorder,
        )
        .await
        .expect("recusa deve concluir");
    assert_eq!(decision.review.state, ReviewState::Rejected);
    assert_eq!(decision.delivered_content, None);
    assert_eq!(
        decision.review.decision_reason.as_deref(),
        Some("Faltou a fonte dos números do relatório")
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "recusa nunca entrega o conteúdo retido"
    );

    assert_eq!(fixture.state().await, OperationalState::Available);
    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "denied");
    assert_eq!(
        events[0].reason.as_deref(),
        Some("Faltou a fonte dos números do relatório")
    );

    // Motivo sem conteúdo visível é rejeitado antes de decidir.
    let review_id = fixture.run_with_review("Segundo relatório.").await;
    assert!(fixture
        .app
        .decide_execution_review_with_recorder(&review_id, true, "   ", &fixture.recorder)
        .await
        .is_err());
    assert_eq!(fixture.state().await, OperationalState::AwaitingApproval);

    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// Decidir pela fila de estados resolve a revisão pendente (a fila
/// e a revisão são a mesma fonte de verdade).
#[tokio::test]
async fn fila_de_aprovacao_resolve_a_revisao_pendente() {
    let fixture = Fixture::new("fila").await;
    let review_id = fixture.run_with_review("Relatório da fila.").await;

    fixture
        .app
        .transition_employee_state_with_recorder(
            &fixture.employee,
            OperationalState::Working,
            "Aprovado na fila de supervisão",
            None,
            &fixture.recorder,
        )
        .await
        .expect("aprovar pela fila resolve a revisão");

    assert_eq!(fixture.state().await, OperationalState::Available);
    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "executed");
    assert_eq!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .expect("conteúdo entregue pela fila")["answer"],
        "Relatório da fila."
    );
    assert!(fixture
        .app
        .owner_employee_execution_review(&fixture.employee)
        .await
        .expect("sem revisão ativa")
        .is_none());

    fixture.cleanup().await;
}

/// (d) Reinício com revisão pendente preserva a decidibilidade e
/// nenhum caminho entrega sem decisão.
#[tokio::test]
async fn reinicio_preserva_revisao_pendente_sem_entregar() {
    let fixture = Fixture::new("reinicio").await;
    let review_id = fixture.run_with_review("Relatório pós-reinício.").await;
    let pool = fixture.app.database().pool();

    // Decisão interrompida antes do evento: `deciding` sem evento
    // volta a `pending` na recuperação.
    sqlx::query("UPDATE employee_execution_reviews SET state = 'deciding' WHERE id = ?")
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("simulate interrupted decision");

    let report = OperationalStateService::new(pool)
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recovery");
    assert_eq!(
        report.preserved_review_employee_ids,
        vec![fixture.employee.clone()],
        "revisão pendente é preservada, não encerrada"
    );
    assert!(!report.recovered_employee_ids.contains(&fixture.employee));
    assert_eq!(fixture.state().await, OperationalState::AwaitingApproval);
    assert!(
        fixture.events().await.is_empty(),
        "recuperação não grava evento de entrega"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "recuperação não entrega o resultado"
    );

    // E a revisão continua decidível após o reinício.
    let decision = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovado após o reinício",
            &fixture.recorder,
        )
        .await
        .expect("decisão pós-reinício");
    assert_eq!(
        decision.delivered_content.expect("entrega")["answer"],
        "Relatório pós-reinício."
    );

    fixture.cleanup().await;
}

/// (e) Suspensão durante a espera encerra a revisão sem entrega;
/// aprovação tardia não ressuscita o resultado.
#[tokio::test]
async fn suspensao_durante_a_espera_encerra_sem_entrega() {
    let fixture = Fixture::new("suspensa").await;
    let review_id = fixture.run_with_review("Relatório da suspensa.").await;

    fixture
        .app
        .transition_employee_state_with_recorder(
            &fixture.employee,
            OperationalState::Suspended,
            "Suspensão durante a espera",
            None,
            &fixture.recorder,
        )
        .await
        .expect("suspend with pending review");
    assert_eq!(fixture.state().await, OperationalState::Suspended);

    let review =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    assert_eq!(review.state, ReviewState::Rejected);
    assert_eq!(review.decided_by.as_deref(), Some("system"));
    assert!(fixture
        .app
        .owner_delivered_review_content(&review_id)
        .await
        .is_err());

    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "denied", "encerramento registra denied");

    // Reintegração não ressuscita a revisão encerrada.
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.employee,
            OperationalState::Available,
            "Reintegração após suspensão",
            None,
        )
        .await
        .expect("reinstate");
    assert!(fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação tardia",
            &fixture.recorder,
        )
        .await
        .is_err());
    assert!(fixture
        .app
        .owner_delivered_review_content(&review_id)
        .await
        .is_err());

    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// (e) Desativação cadastral durante a espera: aprovação tardia é
/// fail-closed e encerra a revisão sem entrega.
#[tokio::test]
async fn aprovacao_tardia_com_cadastro_inativo_e_fail_closed() {
    let fixture = Fixture::new("inativa").await;
    let review_id = fixture.run_with_review("Relatório da inativa.").await;

    fixture
        .app
        .owner_deactivate_employee(&fixture.employee)
        .await
        .expect("deactivate employee");

    let denied = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação tardia",
            &fixture.recorder,
        )
        .await;
    assert!(denied.is_err(), "aprovação tardia bloqueada é recusada");
    assert!(fixture
        .app
        .owner_delivered_review_content(&review_id)
        .await
        .is_err());
    let review =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    assert_eq!(review.state, ReviewState::Rejected);
    assert_eq!(review.decided_by.as_deref(), Some("system"));

    fixture.cleanup().await;
}

/// (g) Revisão de outra instalação não é decidível nem legível; a
/// lista de outra empresa não a enxerga.
#[tokio::test]
async fn revisao_de_outra_instalacao_nao_e_decidivel_nem_legivel() {
    let fixture = Fixture::new("escopo").await;
    let review_id = fixture.run_with_review("Relatório com escopo.").await;

    let other = Fixture::new_at("escopo-outra", "review-install-b", "owner-review-test-b").await;
    assert!(other
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Tentativa de outra instalação",
            &other.recorder,
        )
        .await
        .is_err());
    assert!(other
        .app
        .owner_delivered_review_content(&review_id)
        .await
        .is_err());
    assert!(execution_review::get_review(
        other.app.database().pool(),
        "review-install-b",
        &review_id
    )
    .await
    .expect("get other")
    .is_none());

    // Outra empresa da mesma instalação também não lista a revisão.
    let other_company = fixture
        .app
        .owner_create_company("Empresa Sem Revisão")
        .await
        .expect("other company");
    assert!(fixture
        .app
        .owner_company_execution_reviews(&other_company.id)
        .await
        .expect("list other company")
        .is_empty());

    // A revisão original segue pendente e decidível.
    assert_eq!(fixture.state().await, OperationalState::AwaitingApproval);
    other.cleanup().await;
    fixture.cleanup().await;
}

/// (h) Sessão bloqueada não decide revisão.
#[tokio::test]
async fn sessao_bloqueada_nao_decide_revisao() {
    let fixture = Fixture::new("sessao").await;
    let review_id = fixture.run_with_review("Relatório da sessão.").await;

    fixture.app.lock_owner().expect("lock owner");
    let denied = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Tentativa com sessão bloqueada",
            &fixture.recorder,
        )
        .await;
    assert!(matches!(
        denied.expect_err("sessão bloqueada nega a decisão"),
        TinaError::Unauthorized(_)
    ));
    assert!(fixture
        .app
        .ensure_owner_review_write(&review_id, "execution_review_decide")
        .await
        .is_err());
    let denials: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'execution_review' AND outcome = 'denied' AND entity_id = ?",
    )
    .bind(&review_id)
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("count review denials");
    assert_eq!(denials, 1);

    fixture.app.unlock_owner_for_test().expect("unlock");
    assert_eq!(fixture.state().await, OperationalState::AwaitingApproval);
    fixture.cleanup().await;
}

/// Delegação: a trilha delegação → execução → revisão → aprovação
/// fica reconstruível por `history_for_delegation`.
#[tokio::test]
async fn delegacao_fecha_trilha_com_revisao() {
    let fixture = Fixture::new("delegacao").await;
    let pool = fixture.app.database().pool();
    let review_id = delegated_review(&fixture, "deleg-rev-1").await;

    fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Entrega delegada conferida",
            &fixture.recorder,
        )
        .await
        .expect("approve delegated review");

    let trail = OperationalStateService::new(pool)
        .history_for_delegation("deleg-rev-1", &fixture.company)
        .await
        .expect("delegation trail");
    let states: Vec<OperationalState> = trail
        .iter()
        .map(|transition| transition.new_state)
        .collect();
    assert_eq!(
        states,
        vec![
            OperationalState::Working,
            OperationalState::AwaitingApproval,
            OperationalState::Working,
            OperationalState::Available,
        ],
        "trilha da delegação fecha na aprovação: {trail:?}"
    );
    assert_eq!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .expect("delegated content")["result"],
        "feito"
    );

    fixture.cleanup().await;
}

/// Comando Central: presença por estado, fila e revisões pendentes
/// com dados reais do backend.
#[tokio::test]
async fn comando_central_mostra_presenca_e_fila() {
    let fixture = Fixture::new("central").await;
    let review_id = fixture.run_with_review("Relatório do central.").await;

    let metrics = fixture
        .app
        .owner_supervision_central_metrics()
        .await
        .expect("central metrics");
    assert_eq!(metrics.awaiting_approval, 1);
    assert_eq!(metrics.available, 1, "supervisora disponível");
    assert_eq!(metrics.total_employees, 2);
    assert_eq!(metrics.pending_reviews, 1);
    assert_eq!(metrics.queue.len(), 1);
    assert_eq!(metrics.queue[0].employee_id, fixture.employee);
    assert_eq!(
        metrics.queue[0].review_id.as_deref(),
        Some(review_id.as_str())
    );
    assert_eq!(
        metrics.queue[0].review_action.as_deref(),
        Some("experimental_run")
    );

    fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovado no central",
            &fixture.recorder,
        )
        .await
        .expect("approve");
    let metrics = fixture
        .app
        .owner_supervision_central_metrics()
        .await
        .expect("central metrics after decision");
    assert_eq!(metrics.awaiting_approval, 0);
    assert_eq!(metrics.pending_reviews, 0);
    assert!(metrics.queue.is_empty());

    fixture.cleanup().await;
}

/// O evento assinado é o registro da decisão: com um `executed` já
/// gravado numa decisão interrompida, recusar depois é rejeitado —
/// a decisão retomada conclui o desfecho registrado.
#[tokio::test]
async fn decisao_registrada_nao_troca_de_desfecho() {
    let fixture = Fixture::new("desfecho").await;
    let review_id = fixture.run_with_review("Relatório do desfecho.").await;
    // Simula a decisão interrompida após gravar o evento: revisão
    // `deciding` com o evento `executed` desta revisão já vinculado
    // (tarefa, credencial e digest conferidos).
    link_recorded_decision_event(&fixture, &review_id, "executed").await;

    let switched = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            false,
            "Troca de desfecho após o evento",
            &fixture.recorder,
        )
        .await;
    assert!(
        switched.is_err(),
        "trocar o desfecho registrado é rejeitado"
    );
    assert_eq!(fixture.state().await, OperationalState::AwaitingApproval);

    // Concluir o desfecho registrado funciona e entrega.
    let decision = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Concluir a aprovação registrada",
            &fixture.recorder,
        )
        .await
        .expect("conclude recorded approval");
    assert_eq!(decision.review.state, ReviewState::Approved);
    assert_eq!(
        decision.delivered_content.expect("entrega")["answer"],
        "Relatório do desfecho."
    );
    assert_eq!(fixture.state().await, OperationalState::Available);
    fixture.assert_chain_valid(1).await;

    fixture.cleanup().await;
}

/// Suspensão com decisão interrompida (`deciding` com evento já
/// gravado) encerra a revisão sem entrega e sem travar a suspensão.
#[tokio::test]
async fn suspensao_com_decisao_interrompida_encerra_sem_entrega() {
    let fixture = Fixture::new("interrompida").await;
    let review_id = fixture.run_with_review("Relatório interrompido.").await;
    let pool = fixture.app.database().pool();
    // Decisão interrompida com o evento `executed` desta revisão já
    // gravado e vinculado.
    link_recorded_decision_event(&fixture, &review_id, "executed").await;

    fixture
        .app
        .transition_employee_state_with_recorder(
            &fixture.employee,
            OperationalState::Suspended,
            "Suspensão com decisão interrompida",
            None,
            &fixture.recorder,
        )
        .await
        .expect("suspend closes interrupted decision");
    assert_eq!(fixture.state().await, OperationalState::Suspended);
    let review = execution_review::get_review(pool, INSTALLATION, &review_id)
        .await
        .expect("get review")
        .expect("revisão existe");
    assert_eq!(review.state, ReviewState::Rejected);
    assert_eq!(review.decided_by.as_deref(), Some("system"));
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "decisão interrompida não entrega após suspensão"
    );

    fixture.cleanup().await;
}

/// Integridade: escrita direta não adultera o conteúdo retido nem
/// apaga a revisão (guards da migration 037).
#[tokio::test]
async fn escrita_direta_nao_adultera_nem_apaga_a_revisao() {
    let fixture = Fixture::new("integridade").await;
    let review_id = fixture.run_with_review("Relatório íntegro.").await;
    let pool = fixture.app.database().pool();

    let tamper =
        sqlx::query("UPDATE employee_execution_reviews SET retained_content_json = ? WHERE id = ?")
            .bind(json!({"answer": "adulterado"}).to_string())
            .bind(&review_id)
            .execute(pool)
            .await;
    assert!(tamper.is_err(), "conteúdo retido é imutável");

    let delete = sqlx::query("DELETE FROM employee_execution_reviews WHERE id = ?")
        .bind(&review_id)
        .execute(pool)
        .await;
    assert!(delete.is_err(), "revisão não é apagável");

    let approve_direct = sqlx::query(
        "UPDATE employee_execution_reviews \
         SET state = 'approved', decision_reason = 'forjado', decided_by = 'owner', \
             decided_at = datetime('now') WHERE id = ?",
    )
    .bind(&review_id)
    .execute(pool)
    .await;
    assert!(
        approve_direct.is_err(),
        "aprovação direta sem passar por deciding é rejeitada"
    );

    fixture.cleanup().await;
}

/// M1: delegação concluída durante a espera não prende a revisão em
/// `deciding` — a aprovação encerra a revisão pelo sistema
/// (fail-closed, motivo registrado, funcionário liberado), sem
/// gravar `executed` e sem entregar.
#[tokio::test]
async fn delegacao_concluida_durante_a_espera_encerra_sem_entrega() {
    let fixture = Fixture::new("deleg-concluida").await;
    let review_id = delegated_review(&fixture, "deleg-m1-concluida").await;
    set_delegation_status(&fixture, "deleg-m1-concluida", "completed").await;

    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar com delegação concluída",
            &fixture.recorder,
        )
        .await;
    assert!(
        approve.is_err(),
        "aprovação não conclui com delegação encerrada"
    );

    let review =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    assert_eq!(
        review.state,
        ReviewState::Rejected,
        "revisão não fica em deciding"
    );
    assert_eq!(review.decided_by.as_deref(), Some("system"));
    assert!(
        review
            .decision_reason
            .as_deref()
            .unwrap_or_default()
            .contains("delegação concluída"),
        "motivo do encerramento registrado: {:?}",
        review.decision_reason
    );
    assert_eq!(
        fixture.state().await,
        OperationalState::Available,
        "funcionário liberado pelo encerramento"
    );
    assert!(
        fixture
            .events()
            .await
            .iter()
            .all(|event| event.outcome != "executed"),
        "nenhum executed gravado no encerramento"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "encerramento não entrega"
    );

    // A revisão encerrada não é decidível de novo (sem saída presa:
    // ela já saiu de `deciding`).
    let again = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            false,
            "Recusar depois do encerramento",
            &fixture.recorder,
        )
        .await;
    assert!(again.is_err(), "revisão encerrada não decide de novo");

    // E a recuperação nesse estado não aborta.
    OperationalStateService::new(fixture.app.database().pool())
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recuperação não aborta após encerramento");
    fixture.assert_chain_valid(1).await;

    fixture.cleanup().await;
}

/// M1: delegação cancelada durante a espera também encerra a
/// aprovação pelo sistema, sem entrega.
#[tokio::test]
async fn delegacao_cancelada_aprovacao_encerra_sem_entrega() {
    let fixture = Fixture::new("deleg-cancelada-aprova").await;
    let review_id = delegated_review(&fixture, "deleg-m1-cancelada").await;
    set_delegation_status(&fixture, "deleg-m1-cancelada", "cancelled").await;

    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar com delegação cancelada",
            &fixture.recorder,
        )
        .await;
    assert!(
        approve.is_err(),
        "aprovação não conclui com delegação cancelada"
    );

    let review =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    assert_eq!(review.state, ReviewState::Rejected);
    assert_eq!(review.decided_by.as_deref(), Some("system"));
    assert!(
        review
            .decision_reason
            .as_deref()
            .unwrap_or_default()
            .contains("delegação cancelada"),
        "motivo do encerramento registrado: {:?}",
        review.decision_reason
    );
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "encerramento não entrega"
    );
    fixture.assert_chain_valid(1).await;

    fixture.cleanup().await;
}

/// M1: com a delegação cancelada, a recusa do responsável conclui
/// normalmente (liberar fechando o elo é sustentável) e não
/// entrega.
#[tokio::test]
async fn delegacao_cancelada_recusa_conclui_sem_entrega() {
    let fixture = Fixture::new("deleg-cancelada-recusa").await;
    let review_id = delegated_review(&fixture, "deleg-m1-recusa").await;
    set_delegation_status(&fixture, "deleg-m1-recusa", "cancelled").await;

    let decision = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            false,
            "Delegação cancelada; entrega recusada",
            &fixture.recorder,
        )
        .await
        .expect("recusa conclui com delegação cancelada");
    assert_eq!(decision.review.state, ReviewState::Rejected);
    assert_eq!(decision.review.decided_by.as_deref(), Some("owner"));
    assert!(decision.delivered_content.is_none(), "recusa não entrega");
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "recusa não entrega"
    );
    fixture.assert_chain_valid(1).await;

    fixture.cleanup().await;
}

/// M1 (recuperação): revisão `deciding` com `executed` já gravado e
/// delegação concluída durante a espera não aborta a inicialização —
/// a recuperação encerra a revisão pelo sistema, sem entrega.
#[tokio::test]
async fn recuperacao_com_deciding_e_delegacao_encerrada_nao_aborta() {
    let fixture = Fixture::new("recup-deleg-encerrada").await;
    let review_id = delegated_review(&fixture, "deleg-m1-recup").await;
    link_recorded_decision_event(&fixture, &review_id, "executed").await;
    set_delegation_status(&fixture, "deleg-m1-recup", "completed").await;

    OperationalStateService::new(fixture.app.database().pool())
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recuperação não aborta com delegação encerrada");

    let review =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    assert_eq!(
        review.state,
        ReviewState::Rejected,
        "revisão não fica em deciding"
    );
    assert_eq!(review.decided_by.as_deref(), Some("system"));
    assert!(
        review
            .decision_reason
            .as_deref()
            .unwrap_or_default()
            .contains("delegação concluída"),
        "motivo do encerramento registrado: {:?}",
        review.decision_reason
    );
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "recuperação não entrega"
    );

    fixture.cleanup().await;
}

/// Recuperação com decisão registrada e vínculo válido conclui a
/// aprovação e o conteúdo fica entregável (caminho legítimo).
#[tokio::test]
async fn recuperacao_conclui_decisao_registrada_com_vinculo_valido() {
    let fixture = Fixture::new("recup-vinculo-valido").await;
    let review_id = fixture.run_with_review("Relatório da recuperação.").await;
    link_recorded_decision_event(&fixture, &review_id, "executed").await;

    OperationalStateService::new(fixture.app.database().pool())
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recovery");

    let review =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    assert_eq!(review.state, ReviewState::Approved);
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert_eq!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .expect("entrega após recuperação")["answer"],
        "Relatório da recuperação."
    );
    fixture.assert_chain_valid(1).await;

    fixture.cleanup().await;
}

/// M2: evento `executed` de outra tarefa vinculado por SQL direto
/// não entrega — a decisão encerra a revisão pelo sistema ao
/// conferir o vínculo.
#[tokio::test]
async fn evento_de_outra_tarefa_vinculado_nao_entrega() {
    let fixture = Fixture::new("vinculo-outra-tarefa").await;
    // Uma execução comum grava um `executed` real de outra tarefa.
    let fake = FakeComplete::new(vec![stop_response("Execução comum.")]);
    fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa comum.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("common run");
    let foreign_event = fixture.events().await[0].clone();

    let review_id = fixture.run_with_review("Relatório do vínculo.").await;
    let pool = fixture.app.database().pool();
    let review = execution_review::get_review(pool, INSTALLATION, &review_id)
        .await
        .expect("get review")
        .expect("revisão existe");
    assert_ne!(
        foreign_event.task_id, review.task_id,
        "evento é de outra tarefa"
    );
    sqlx::query("UPDATE employee_execution_reviews SET state = 'deciding' WHERE id = ?")
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("open deciding");
    sqlx::query("UPDATE employee_execution_reviews SET audit_event_id = ? WHERE id = ?")
        .bind(&foreign_event.id)
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("link foreign event");

    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar com evento de outra tarefa",
            &fixture.recorder,
        )
        .await;
    assert!(approve.is_err(), "evento de outra tarefa não aprova");

    let review = execution_review::get_review(pool, INSTALLATION, &review_id)
        .await
        .expect("get review")
        .expect("revisão existe");
    assert_eq!(
        review.state,
        ReviewState::Rejected,
        "revisão não fica em deciding"
    );
    assert_eq!(review.decided_by.as_deref(), Some("system"));
    assert!(
        review
            .decision_reason
            .as_deref()
            .unwrap_or_default()
            .contains("não confere"),
        "motivo do encerramento registrado: {:?}",
        review.decision_reason
    );
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "evento de outra tarefa não entrega"
    );
    assert!(
        fixture
            .events()
            .await
            .iter()
            .all(|event| event.outcome != "executed" || event.task_id != review.task_id),
        "zero executed da própria tarefa"
    );

    fixture.cleanup().await;
}

/// M2: evento da própria tarefa mas com digest de payload
/// divergente não entrega.
#[tokio::test]
async fn evento_com_digest_divergente_nao_entrega() {
    let fixture = Fixture::new("vinculo-digest").await;
    let review_id = fixture.run_with_review("Relatório do digest.").await;
    let pool = fixture.app.database().pool();
    let review = execution_review::get_review(pool, INSTALLATION, &review_id)
        .await
        .expect("get review")
        .expect("revisão existe");

    // Evento `executed` da mesma tarefa e credencial, mas com digest
    // de outro payload.
    let request = ExecutionRequest {
        task_id: review.task_id.clone(),
        delegation_id: review.delegation_id.clone(),
        requester_id: review.requester_id.clone(),
        delegator_id: review.delegator_id.clone(),
        action: review.action.clone(),
        resource_type: review.resource_type.clone(),
        resource_id: review.resource_id.clone(),
        model_id: review.model_id.clone(),
        model_version: review.model_version.clone(),
        payload_before: None,
        require_review: true,
    };
    let divergent = record_outcome_with_digest(
        pool,
        INSTALLATION,
        &fixture.employee,
        &fixture.credential_id,
        &request,
        &fixture.supervisor,
        "executed",
        None,
        minimized_digest(Some(&json!({"outro_payload": true})), None),
        &fixture.recorder,
    )
    .await
    .expect("record divergent event");
    sqlx::query("UPDATE employee_execution_reviews SET state = 'deciding' WHERE id = ?")
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("open deciding");
    sqlx::query("UPDATE employee_execution_reviews SET audit_event_id = ? WHERE id = ?")
        .bind(&divergent.id)
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("link divergent event");

    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar com digest divergente",
            &fixture.recorder,
        )
        .await;
    assert!(approve.is_err(), "digest divergente não aprova");

    let review = execution_review::get_review(pool, INSTALLATION, &review_id)
        .await
        .expect("get review")
        .expect("revisão existe");
    assert_eq!(review.state, ReviewState::Rejected);
    assert_eq!(review.decided_by.as_deref(), Some("system"));
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "digest divergente não entrega"
    );

    fixture.cleanup().await;
}

/// M2 (banco): `approved` sem `audit_event_id` — ou com evento de
/// outra tarefa — é rejeitado pelo trigger da migration 037; com o
/// vínculo válido, a aprovação direta passa e entrega.
#[tokio::test]
async fn aprovacao_direta_sem_vinculo_valido_rejeitada_pelo_banco() {
    let fixture = Fixture::new("banco-vinculo").await;
    let pool = fixture.app.database().pool();

    let fake = FakeComplete::new(vec![stop_response("Execução comum.")]);
    fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa comum.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("common run");
    let foreign_event_id = fixture.events().await[0].id.clone();

    let review_id = fixture.run_with_review("Relatório do banco.").await;
    sqlx::query("UPDATE employee_execution_reviews SET state = 'deciding' WHERE id = ?")
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("open deciding");

    let approve_sem_evento = sqlx::query(
        "UPDATE employee_execution_reviews \
         SET state = 'approved', decision_reason = 'forjado', decided_by = 'owner', \
             decided_at = datetime('now') WHERE id = ?",
    )
    .bind(&review_id)
    .execute(pool)
    .await;
    assert!(
        approve_sem_evento.is_err(),
        "approved sem audit_event_id é rejeitado pelo banco"
    );

    sqlx::query("UPDATE employee_execution_reviews SET audit_event_id = ? WHERE id = ?")
        .bind(&foreign_event_id)
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("link foreign event");
    let approve_outra_tarefa = sqlx::query(
        "UPDATE employee_execution_reviews \
         SET state = 'approved', decision_reason = 'forjado', decided_by = 'owner', \
             decided_at = datetime('now') WHERE id = ?",
    )
    .bind(&review_id)
    .execute(pool)
    .await;
    assert!(
        approve_outra_tarefa.is_err(),
        "approved com evento de outra tarefa é rejeitado pelo banco"
    );

    // O backend também não entrega com esse vínculo: encerra pelo
    // sistema.
    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar após forja no banco",
            &fixture.recorder,
        )
        .await;
    assert!(approve.is_err());
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "forja no banco não entrega"
    );

    // Caminho legítimo continua entregando.
    let legit_id = fixture.run_with_review("Relatório legítimo.").await;
    let decision = fixture
        .app
        .decide_execution_review_with_recorder(
            &legit_id,
            true,
            "Aprovação legítima",
            &fixture.recorder,
        )
        .await
        .expect("legit approval");
    assert_eq!(decision.review.state, ReviewState::Approved);
    assert_eq!(
        fixture
            .app
            .owner_delivered_review_content(&legit_id)
            .await
            .expect("entrega legítima")["answer"],
        "Relatório legítimo."
    );

    fixture.cleanup().await;
}

/// M2 (recuperação): revisão `deciding` com evento de outra tarefa
/// vinculado não aborta a inicialização nem entrega — a recuperação
/// encerra pelo sistema.
#[tokio::test]
async fn recuperacao_com_vinculo_divergente_encerra_sem_abortar() {
    let fixture = Fixture::new("recup-vinculo").await;
    let fake = FakeComplete::new(vec![stop_response("Execução comum.")]);
    fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa comum.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("common run");
    let foreign_event_id = fixture.events().await[0].id.clone();

    let review_id = fixture.run_with_review("Relatório da recuperação.").await;
    let pool = fixture.app.database().pool();
    sqlx::query("UPDATE employee_execution_reviews SET state = 'deciding' WHERE id = ?")
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("open deciding");
    sqlx::query("UPDATE employee_execution_reviews SET audit_event_id = ? WHERE id = ?")
        .bind(&foreign_event_id)
        .bind(&review_id)
        .execute(pool)
        .await
        .expect("link foreign event");

    OperationalStateService::new(pool)
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recuperação não aborta com vínculo divergente");

    let review = execution_review::get_review(pool, INSTALLATION, &review_id)
        .await
        .expect("get review")
        .expect("revisão existe");
    assert_eq!(review.state, ReviewState::Rejected);
    assert_eq!(review.decided_by.as_deref(), Some("system"));
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "recuperação com vínculo divergente não entrega"
    );

    fixture.cleanup().await;
}

/// Cria outra empresa com departamento e cargo pelo caminho do
/// proprietário; devolve (company_id, position_id) destino de
/// transferência.
async fn create_other_company_position(fixture: &Fixture, label: &str) -> (String, String) {
    let company = fixture
        .app
        .owner_create_company(&format!("Empresa Destino {label}"))
        .await
        .expect("create other company");
    let department = fixture
        .app
        .owner_create_department(
            &company.id,
            &format!("DEPT-DST-{label}"),
            &format!("Departamento Destino {label}"),
            None,
        )
        .await
        .expect("create other department");
    let position = fixture
        .app
        .owner_create_position(
            &department.id,
            &format!("Cargo Destino {label}"),
            2,
            500,
            None,
        )
        .await
        .expect("create other position");
    (company.id, position.id)
}

/// Cargo atual da funcionária revisada (para criar colegas na
/// mesma empresa).
async fn fixture_position_id(fixture: &Fixture) -> String {
    sqlx::query_scalar("SELECT position_id FROM employees WHERE id = ?")
        .bind(&fixture.employee)
        .fetch_one(fixture.app.database().pool())
        .await
        .expect("fixture position")
}

/// (estado, decided_by, decision_reason) da revisão por SQL
/// direto: após a transferência entre empresas, `get_review`
/// escopado por empresa não enxerga a revisão da empresa de
/// origem — o encerramento é conferido no registro persistido.
async fn review_row(
    fixture: &Fixture,
    review_id: &str,
) -> (String, Option<String>, Option<String>) {
    sqlx::query_as(
        "SELECT state, decided_by, decision_reason FROM employee_execution_reviews WHERE id = ?",
    )
    .bind(review_id)
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("review row")
}

/// Move o funcionário para um cargo de outra empresa por SQL
/// direto, sem o encerramento da transferência de produção:
/// simula o estado fora de escopo preexistente (ex.: revisão
/// retida antes da correção) que a decisão e a recuperação
/// precisam curar.
async fn move_employee_via_sql(fixture: &Fixture, employee_id: &str, position_id: &str) {
    sqlx::query("UPDATE employees SET position_id = ?, supervisor_id = NULL WHERE id = ?")
        .bind(position_id)
        .bind(employee_id)
        .execute(fixture.app.database().pool())
        .await
        .expect("move employee via sql");
}

/// M1b (Q14): funcionária com revisão delegada pendente é
/// transferida entre empresas pelo caminho de produção. A
/// transferência não é bloqueada; a revisão é encerrada pelo
/// sistema com o motivo registrado, a funcionária é liberada na
/// nova empresa e nenhuma aprovação posterior entrega o conteúdo
/// da empresa de origem.
#[tokio::test]
async fn transferencia_da_revisada_durante_a_espera_encerra_sem_entrega() {
    let fixture = Fixture::new("m1b-q14").await;
    let review_id = delegated_review(&fixture, "deleg-m1b-q14").await;
    let (_company, position) = create_other_company_position(&fixture, "q14").await;

    fixture
        .app
        .owner_transfer_employee_company(
            &fixture.employee,
            &position,
            "Reorganização entre empresas",
        )
        .await
        .expect("transferência não é bloqueada pela revisão pendente");

    let (state, decided_by, reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected", "revisão não fica pendente sem saída");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert!(
        reason
            .as_deref()
            .unwrap_or_default()
            .contains("transferido para outra empresa"),
        "motivo do encerramento registrado: {reason:?}"
    );
    assert_eq!(
        fixture.state().await,
        OperationalState::Available,
        "funcionária liberada na nova empresa"
    );

    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar na nova empresa",
            &fixture.recorder,
        )
        .await;
    assert!(approve.is_err(), "aprovação na nova empresa não conclui");
    assert!(
        fixture
            .events()
            .await
            .iter()
            .all(|event| event.outcome != "executed"),
        "nenhum executed gravado"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "conteúdo da empresa de origem não é entregue"
    );

    for _ in 0..2 {
        OperationalStateService::new(fixture.app.database().pool())
            .recover_after_restart(INSTALLATION)
            .await
            .expect("recuperação não aborta após transferência");
    }
    assert_eq!(fixture.state().await, OperationalState::Available);

    fixture.cleanup().await;
}

/// M1b (Q14b): transferência com a revisão em `deciding` (evento
/// `executed` já gravado). O encerramento não entrega, a
/// funcionária é liberada e recuperações repetidas não abortam —
/// a segunda recuperação abortava antes da correção.
#[tokio::test]
async fn transferencia_com_deciding_e_recuperacao_repetida_nao_aborta() {
    let fixture = Fixture::new("m1b-q14b").await;
    let review_id = delegated_review(&fixture, "deleg-m1b-q14b").await;
    link_recorded_decision_event(&fixture, &review_id, "executed").await;
    let (_company, position) = create_other_company_position(&fixture, "q14b").await;

    fixture
        .app
        .owner_transfer_employee_company(
            &fixture.employee,
            &position,
            "Reorganização entre empresas",
        )
        .await
        .expect("transferência com deciding não é bloqueada");

    let (state, decided_by, reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected", "revisão não fica em deciding");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert!(
        reason
            .as_deref()
            .unwrap_or_default()
            .contains("transferido para outra empresa"),
        "motivo do encerramento registrado: {reason:?}"
    );
    assert_eq!(fixture.state().await, OperationalState::Available);

    for _ in 0..2 {
        OperationalStateService::new(fixture.app.database().pool())
            .recover_after_restart(INSTALLATION)
            .await
            .expect("recuperação repetida não aborta");
    }
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert_eq!(
        fixture
            .events()
            .await
            .iter()
            .filter(|event| event.outcome == "executed")
            .count(),
        1,
        "o executed já gravado permanece na cadeia"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "executed gravado não entrega após o encerramento"
    );
    fixture.assert_chain_valid(1).await;

    fixture.cleanup().await;
}

/// M1b (Q16): delegante sem subordinados é transferido durante a
/// espera; a delegação sai do escopo da revisão. A revisão é
/// encerrada pelo sistema com o motivo da saída de escopo (nunca
/// "estado não reconhecido" para delegação viva), a funcionária é
/// liberada e a recuperação não aborta.
#[tokio::test]
async fn transferencia_do_delegante_durante_a_espera_encerra_sem_entrega() {
    let fixture = Fixture::new("m1b-q16").await;
    let position = fixture_position_id(&fixture).await;
    let delegator = fixture
        .app
        .owner_create_employee(&position, "Delegante Sem Subordinados", None, None)
        .await
        .expect("create delegator");
    let review_id = delegated_review_from(&fixture, "deleg-m1b-q16", &delegator.id).await;
    let (_company, target_position) = create_other_company_position(&fixture, "q16").await;

    fixture
        .app
        .owner_transfer_employee_company(
            &delegator.id,
            &target_position,
            "Reorganização entre empresas",
        )
        .await
        .expect("transferência do delegante não é bloqueada");

    let (state, decided_by, reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected", "revisão não fica pendente sem saída");
    assert_eq!(decided_by.as_deref(), Some("system"));
    let reason = reason.unwrap_or_default();
    assert!(
        reason.contains("delegante foi transferido"),
        "motivo nomeia a transferência do delegante: {reason:?}"
    );
    assert!(
        !reason.contains("não reconhecido"),
        "delegação viva fora de escopo não é estado desconhecido: {reason:?}"
    );
    assert_eq!(
        fixture.state().await,
        OperationalState::Available,
        "funcionária revisada liberada"
    );

    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar após transferência do delegante",
            &fixture.recorder,
        )
        .await;
    assert!(approve.is_err(), "aprovação não conclui sem o delegante");
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "encerramento não entrega"
    );
    OperationalStateService::new(fixture.app.database().pool())
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recuperação não aborta após transferência do delegante");
    assert_eq!(fixture.state().await, OperationalState::Available);

    fixture.cleanup().await;
}

/// M1b: transferência durante a espera seguida de aprovação na
/// nova empresa nunca entrega o conteúdo retido da empresa de
/// origem (fail-closed registrado), também sem delegação.
#[tokio::test]
async fn aprovacao_na_nova_empresa_nao_entrega_conteudo_da_empresa_antiga() {
    let fixture = Fixture::new("m1b-sem-entrega").await;
    let review_id = fixture.run_with_review("Segredo da empresa antiga.").await;
    let (_company, position) = create_other_company_position(&fixture, "sem-entrega").await;

    fixture
        .app
        .owner_transfer_employee_company(
            &fixture.employee,
            &position,
            "Reorganização entre empresas",
        )
        .await
        .expect("transferência não é bloqueada");

    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar na nova empresa",
            &fixture.recorder,
        )
        .await;
    assert!(approve.is_err(), "aprovação na nova empresa não entrega");
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "conteúdo da empresa antiga não é entregue"
    );
    let (state, decided_by, _reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert_eq!(fixture.state().await, OperationalState::Available);
    let leaked: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE metadata_json LIKE '%Segredo da empresa antiga%'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("count leaked");
    assert_eq!(leaked, 0, "conteúdo retido não vaza para a trilha");

    fixture.cleanup().await;
}

/// M1b (estado preexistente): revisão pendente fora de escopo por
/// movimentação direta (sem o encerramento da transferência) é
/// encerrada pela recuperação, com a funcionária liberada na
/// empresa atual, e recuperações repetidas não abortam.
#[tokio::test]
async fn revisao_fora_de_escopo_preexistente_recuperacao_encerra_sem_abortar() {
    let fixture = Fixture::new("m1b-legado-recup").await;
    let review_id = delegated_review(&fixture, "deleg-m1b-legado-recup").await;
    let (_company, position) = create_other_company_position(&fixture, "legado-recup").await;
    move_employee_via_sql(&fixture, &fixture.employee, &position).await;
    assert_eq!(
        fixture.state().await,
        OperationalState::AwaitingApproval,
        "estado fora de escopo montado"
    );

    for _ in 0..2 {
        OperationalStateService::new(fixture.app.database().pool())
            .recover_after_restart(INSTALLATION)
            .await
            .expect("recuperação não aborta com revisão fora de escopo");
    }

    let (state, decided_by, reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected", "revisão fora de escopo tem saída");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert!(
        reason
            .as_deref()
            .unwrap_or_default()
            .contains("transferido para outra empresa"),
        "motivo do encerramento registrado: {reason:?}"
    );
    assert_eq!(
        fixture.state().await,
        OperationalState::Available,
        "funcionária liberada na empresa atual"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "recuperação não entrega"
    );

    fixture.cleanup().await;
}

/// M1b (estado preexistente, m8): delegação fora de escopo por
/// movimentação direta do delegante é encerrada na decisão com o
/// motivo da saída de escopo, liberando a funcionária — sem o
/// motivo enganoso de estado não reconhecido.
#[tokio::test]
async fn delegacao_fora_de_escopo_preexistente_decisao_encerra_sem_entrega() {
    let fixture = Fixture::new("m1b-legado-decisao").await;
    let position = fixture_position_id(&fixture).await;
    let delegator = fixture
        .app
        .owner_create_employee(&position, "Delegante Movido", None, None)
        .await
        .expect("create delegator");
    let review_id = delegated_review_from(&fixture, "deleg-m1b-legado", &delegator.id).await;
    let (_company, target_position) =
        create_other_company_position(&fixture, "legado-decisao").await;
    move_employee_via_sql(&fixture, &delegator.id, &target_position).await;

    let approve = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovar com delegação fora de escopo",
            &fixture.recorder,
        )
        .await;
    assert!(approve.is_err(), "aprovação não conclui fora de escopo");

    let (state, decided_by, reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected");
    assert_eq!(decided_by.as_deref(), Some("system"));
    let reason = reason.unwrap_or_default();
    assert!(
        reason.contains("saiu do escopo"),
        "motivo nomeia a saída de escopo: {reason:?}"
    );
    assert!(
        !reason.contains("não reconhecido"),
        "delegação viva fora de escopo não é estado desconhecido: {reason:?}"
    );
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert!(
        fixture
            .events()
            .await
            .iter()
            .all(|event| event.outcome != "executed"),
        "nenhum executed gravado"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "encerramento não entrega"
    );
    OperationalStateService::new(fixture.app.database().pool())
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recuperação não aborta após o encerramento");
    fixture.assert_chain_valid(1).await;

    fixture.cleanup().await;
}

/// M1b: a fila genérica de estados também resolve uma revisão
/// fora de escopo preexistente — aprovar pela fila encerra a
/// revisão pelo sistema, sem entrega, em vez de bloquear a saída
/// da funcionária sem caminho de resolução.
#[tokio::test]
async fn fila_generica_resolve_revisao_fora_de_escopo() {
    let fixture = Fixture::new("m1b-fila").await;
    let review_id = delegated_review(&fixture, "deleg-m1b-fila").await;
    let (_company, position) = create_other_company_position(&fixture, "fila").await;
    move_employee_via_sql(&fixture, &fixture.employee, &position).await;

    let approve = fixture
        .app
        .transition_employee_state_with_recorder(
            &fixture.employee,
            OperationalState::Working,
            "Aprovar pela fila",
            None,
            &fixture.recorder,
        )
        .await;
    assert!(approve.is_err(), "fila não aprova revisão fora de escopo");

    let (state, decided_by, _reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected", "fila encerrou a revisão sem saída presa");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert_eq!(
        fixture.state().await,
        OperationalState::Available,
        "funcionária liberada pela fila"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "fila não entrega conteúdo fora de escopo"
    );

    fixture.cleanup().await;
}

// ------------------------------------------------------------------
// Follow-ups menores da revisão de execução (issue #160): m2, m3,
// m4, m5, m6, n1, n2 e o retorno da resposta aprovada (UX é coberto
// pelos testes de frontend; aqui fica o caminho de entrega que a
// tela de origem consome).
// ------------------------------------------------------------------

/// Registrador que força a interleaving de duas decisões
/// concorrentes: a primeira gravação espera a segunda chegar (com
/// teto de tempo). Sem a serialização das decisões, as duas
/// gravam eventos contraditórios; com ela, a segunda decisão só
/// começa depois da primeira pousar e a espera expira sem par.
struct PairingRecorder {
    key: SigningKey,
    anchors: Arc<MemoryAnchorStore>,
    arrivals: Arc<std::sync::atomic::AtomicUsize>,
    release: Arc<tokio::sync::Notify>,
}

impl AuditEventRecorder for PairingRecorder {
    fn record<'a>(
        &'a self,
        pool: &'a sqlx::SqlitePool,
        installation_id: &'a str,
        credential_id: &'a str,
        input: AuditEventInput,
    ) -> Pin<Box<dyn Future<Output = Result<SignedAuditEvent>> + Send + 'a>> {
        Box::pin(async move {
            let arrival = self
                .arrivals
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if arrival == 0 {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_millis(400),
                    self.release.notified(),
                )
                .await;
            } else {
                self.release.notify_waiters();
            }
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

/// Registrador com gancho executado logo após gravar o evento
/// assinado: simula o mundo mudando entre a gravação do evento e
/// a conclusão da decisão (suspensão do funcionário, item m3).
struct HookRecorder {
    key: SigningKey,
    anchors: Arc<MemoryAnchorStore>,
    hook: Arc<
        Mutex<
            Option<
                Box<
                    dyn FnOnce(sqlx::SqlitePool) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send,
                >,
            >,
        >,
    >,
}

impl AuditEventRecorder for HookRecorder {
    fn record<'a>(
        &'a self,
        pool: &'a sqlx::SqlitePool,
        installation_id: &'a str,
        credential_id: &'a str,
        input: AuditEventInput,
    ) -> Pin<Box<dyn Future<Output = Result<SignedAuditEvent>> + Send + 'a>> {
        Box::pin(async move {
            let event = record_event(
                pool,
                installation_id,
                credential_id,
                &self.key,
                input,
                self.anchors.as_ref(),
            )
            .await?;
            let hook = self.hook.lock().unwrap().take();
            if let Some(hook) = hook {
                hook(pool.clone()).await;
            }
            Ok(event)
        })
    }
}

/// Registrador que sinaliza a gravação e espera liberação: o
/// teste bloqueia a sessão do proprietário no meio da decisão
/// (item m6).
struct NotifyRecorder {
    key: SigningKey,
    anchors: Arc<MemoryAnchorStore>,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl AuditEventRecorder for NotifyRecorder {
    fn record<'a>(
        &'a self,
        pool: &'a sqlx::SqlitePool,
        installation_id: &'a str,
        credential_id: &'a str,
        input: AuditEventInput,
    ) -> Pin<Box<dyn Future<Output = Result<SignedAuditEvent>> + Send + 'a>> {
        Box::pin(async move {
            let event = record_event(
                pool,
                installation_id,
                credential_id,
                &self.key,
                input,
                self.anchors.as_ref(),
            )
            .await?;
            self.entered.notify_one();
            self.release.notified().await;
            Ok(event)
        })
    }
}

/// Segunda funcionária com revisão retida na mesma empresa, para
/// a fila ter mais de um registro (item m5). Devolve também o
/// registrador da credencial dela: cada credencial tem a sua
/// chave de assinatura (a chave pública é única no banco).
async fn second_reviewed_employee(
    fixture: &Fixture,
    answer: &str,
) -> (String, String, TestRecorder) {
    let pool = fixture.app.database().pool();
    let (position_id, department_id): (String, String) = sqlx::query_as(
        "SELECT p.id, d.id FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id WHERE e.id = ?",
    )
    .bind(&fixture.employee)
    .fetch_one(pool)
    .await
    .expect("fixture chain");
    let employee = fixture
        .app
        .owner_create_employee(&position_id, "Segunda Revisada", None, None)
        .await
        .expect("create second employee");
    fixture
        .app
        .owner_update_employee_supervisor(&employee.id, Some(&fixture.supervisor))
        .await
        .expect("assign supervisor");
    fixture
        .app
        .owner_approve_agent_model(
            &employee.id,
            &fixture.company,
            &department_id,
            &position_id,
            MODEL,
            "aprovação em teste isolado",
        )
        .await
        .expect("approve model profile");
    let key = SigningKey::generate(&mut rand::rngs::OsRng);
    register_credential(pool, &employee.id, &key.verifying_key().to_bytes())
        .await
        .expect("register second credential");
    let recorder = TestRecorder {
        key,
        anchors: Arc::new(MemoryAnchorStore::default()),
    };
    let fake = FakeComplete::new(vec![stop_response(answer)]);
    let outcome = fixture
        .app
        .run_employee_with_review(
            &employee.id,
            "Prepare o segundo relatório revisado.",
            true,
            &recorder,
            complete_closure(fake),
        )
        .await
        .expect("second reviewed run");
    let EmployeeRunOutcome::AwaitingReview { review_id } = outcome else {
        panic!("segunda execução com revisão deve aguardar");
    };
    (employee.id, review_id, recorder)
}

async fn org_event_count(fixture: &Fixture, action: &str, outcome: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE installation_id = ? AND action = ? AND outcome = ?",
    )
    .bind(INSTALLATION)
    .bind(action)
    .bind(outcome)
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("count org events")
}

/// m5: um registro com digest divergente aparece isolado e
/// bloqueado na fila da empresa, sem derrubar as demais revisões;
/// a entrega continua fail-closed e a tentativa de decisão
/// encerra a revisão adulterada pelo sistema, liberando a
/// funcionária. A adulteração é simulada fora do backend
/// (removendo o trigger de imutabilidade no banco descartável),
/// como uma alteração direta do arquivo do banco faria.
#[tokio::test]
async fn digest_divergente_isola_registro_sem_derrubar_fila() {
    let fixture = Fixture::new("m5").await;
    let tampered_review = fixture.run_with_review("Relatório íntegro.").await;
    let (_second_employee, intact_review, second_recorder) =
        second_reviewed_employee(&fixture, "Segundo relatório íntegro.").await;

    let pool = fixture.app.database().pool();
    sqlx::query("DROP TRIGGER execution_reviews_guard_update")
        .execute(pool)
        .await
        .expect("drop guard trigger");
    sqlx::query(
        "UPDATE employee_execution_reviews \
         SET retained_content_json = '{\"answer\":\"conteúdo adulterado\"}' WHERE id = ?",
    )
    .bind(&tampered_review)
    .execute(pool)
    .await
    .expect("tamper retained content");

    // A fila da empresa lista as duas revisões: a adulterada
    // isolada e bloqueada, a íntegra legível.
    let queue =
        execution_review::list_active_reviews_by_company(pool, INSTALLATION, &fixture.company)
            .await
            .expect("fila não pode cair por um registro adulterado");
    assert_eq!(queue.len(), 2, "fila: {queue:?}");
    let blocked = queue
        .iter()
        .find(|review| review.id == tampered_review)
        .expect("revisão adulterada na fila");
    assert!(blocked.integrity_blocked);
    assert_eq!(blocked.retained_content, Value::Null);
    let intact = queue
        .iter()
        .find(|review| review.id == intact_review)
        .expect("revisão íntegra na fila");
    assert!(!intact.integrity_blocked);
    assert_eq!(
        intact.retained_content["answer"],
        "Segundo relatório íntegro."
    );

    // Leituras de um único registro continuam fail-closed.
    assert!(
        execution_review::get_review(pool, INSTALLATION, &tampered_review)
            .await
            .is_err(),
        "leitura individual da revisão adulterada reprova"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&tampered_review)
            .await
            .is_err(),
        "conteúdo adulterado nunca é entregue"
    );

    // A tentativa de decisão encerra a revisão adulterada pelo
    // sistema, sem entrega, e libera a funcionária.
    let denied = fixture
        .app
        .decide_execution_review_with_recorder(
            &tampered_review,
            true,
            "Tentativa de aprovar conteúdo adulterado",
            &fixture.recorder,
        )
        .await
        .expect_err("aprovação de conteúdo adulterado é negada");
    assert!(
        matches!(denied, TinaError::PermissionDenied(_)),
        "erro: {denied:?}"
    );
    let (state, decided_by, _reason) = review_row(&fixture, &tampered_review).await;
    assert_eq!(state, "rejected");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert!(fixture
        .app
        .owner_delivered_review_content(&tampered_review)
        .await
        .is_err());

    // A revisão íntegra segue decidível e entrega normalmente.
    let decision = fixture
        .app
        .decide_execution_review_with_recorder(
            &intact_review,
            true,
            "Revisão íntegra aprovada",
            &second_recorder,
        )
        .await
        .expect("revisão íntegra aprova");
    assert_eq!(
        decision.delivered_content.expect("entrega")["answer"],
        "Segundo relatório íntegro."
    );

    fixture.cleanup().await;
}

/// m2: decisão dupla concorrente (aprovar × recusar) tem um único
/// vencedor, um único evento assinado e o perdedor recebe "revisão
/// já decidida" — nunca erro de banco bloqueado nem evento
/// contraditório.
#[tokio::test]
async fn decisoes_concorrentes_uma_vence_sem_erro_de_banco() {
    let fixture = Fixture::new("m2").await;
    let review_id = fixture.run_with_review("Relatório da corrida.").await;

    let recorder = PairingRecorder {
        key: fixture.recorder.key.clone(),
        anchors: fixture.recorder.anchors.clone(),
        arrivals: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        release: Arc::new(tokio::sync::Notify::new()),
    };
    let (approve, reject) = tokio::join!(
        fixture.app.decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação concorrente",
            &recorder,
        ),
        fixture.app.decide_execution_review_with_recorder(
            &review_id,
            false,
            "Recusa concorrente",
            &recorder,
        ),
    );

    let (winner, loser) = match (approve, reject) {
        (Ok(winner), Err(loser)) => (winner, loser),
        (Err(loser), Ok(winner)) => (winner, loser),
        (approve, reject) => panic!("exatamente uma decisão vence: {approve:?} / {reject:?}"),
    };
    assert!(
        matches!(loser, TinaError::Validation(_)),
        "perdedor recebe decisão já registrada, não erro de banco: {loser:?}"
    );

    let events = fixture.events().await;
    assert_eq!(events.len(), 1, "um único evento de decisão: {events:?}");
    match winner.review.state {
        ReviewState::Approved => {
            assert_eq!(events[0].outcome, "executed");
            assert_eq!(
                winner.delivered_content.expect("aprovação entrega")["answer"],
                "Relatório da corrida."
            );
        }
        ReviewState::Rejected => {
            assert_eq!(events[0].outcome, "denied");
            assert!(winner.delivered_content.is_none());
            assert!(fixture
                .app
                .owner_delivered_review_content(&review_id)
                .await
                .is_err());
        }
        other => panic!("estado final inesperado: {other:?}"),
    }
    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// m2 (resíduo da recusa): duas recusas concorrentes — a
/// vencedora grava o `denied` assinado, sem cair no fallback
/// organizacional.
#[tokio::test]
async fn recusa_concorrente_vencedora_grava_denied_assinado() {
    let fixture = Fixture::new("m2recusa").await;
    let review_id = fixture
        .run_with_review("Relatório recusado na corrida.")
        .await;

    let recorder = PairingRecorder {
        key: fixture.recorder.key.clone(),
        anchors: fixture.recorder.anchors.clone(),
        arrivals: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        release: Arc::new(tokio::sync::Notify::new()),
    };
    let (first, second) = tokio::join!(
        fixture.app.decide_execution_review_with_recorder(
            &review_id,
            false,
            "Primeira recusa concorrente",
            &recorder,
        ),
        fixture.app.decide_execution_review_with_recorder(
            &review_id,
            false,
            "Segunda recusa concorrente",
            &recorder,
        ),
    );
    assert!(
        matches!(
            (&first, &second),
            (Ok(_), Err(TinaError::Validation(_))) | (Err(TinaError::Validation(_)), Ok(_))
        ),
        "uma recusa vence, a outra recebe já decidida: {first:?} / {second:?}"
    );

    let events = fixture.events().await;
    assert_eq!(events.len(), 1, "um único denied assinado: {events:?}");
    assert_eq!(events[0].outcome, "denied");
    let fallback: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'agent_execution' AND action = 'experimental_run' \
           AND outcome = 'denied'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("count fallback");
    assert_eq!(
        fallback, 0,
        "recusa vencedora não cai no fallback organizacional"
    );
    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// m3 (limite aceito, comportamento fixado): suspensão entre a
/// gravação do evento assinado e a conclusão encerra a revisão
/// pelo sistema sem entrega. O `executed` já gravado permanece na
/// cadeia como registro do trabalho; a entrega continua
/// fail-closed e o erro nomeia o encerramento.
#[tokio::test]
async fn suspensao_durante_gravacao_do_evento_nao_entrega() {
    let fixture = Fixture::new("m3").await;
    let review_id = fixture
        .run_with_review("Relatório da corrida extrema.")
        .await;

    let employee = fixture.employee.clone();
    let company = fixture.company.clone();
    let recorder = HookRecorder {
        key: fixture.recorder.key.clone(),
        anchors: fixture.recorder.anchors.clone(),
        hook: Arc::new(Mutex::new(Some(Box::new(move |pool: sqlx::SqlitePool| {
            Box::pin(async move {
                OperationalStateService::new(&pool)
                    .transition(
                        &employee,
                        &company,
                        OperationalState::Suspended,
                        TransitionOrigin::Owner,
                        "Suspensão durante a decisão",
                        Some(ACTOR),
                        None,
                    )
                    .await
                    .expect("suspend during decision");
            }) as Pin<Box<dyn Future<Output = ()> + Send>>
        })))),
    };

    let denied = fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação interrompida pela suspensão",
            &recorder,
        )
        .await
        .expect_err("suspensão durante a decisão não entrega");
    assert!(
        matches!(denied, TinaError::PermissionDenied(_)),
        "erro nomeia o encerramento: {denied:?}"
    );
    let (state, decided_by, _reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert_eq!(fixture.state().await, OperationalState::Suspended);
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "executed gravado não entrega após o encerramento"
    );

    // O evento do trabalho permanece na cadeia íntegra (limite m3
    // documentado): ele registra a execução, não a entrega.
    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "executed");
    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// n2: o evento de encerramento pelo sistema é gravado uma única
/// vez e nunca sobre uma revisão aprovada — a gravação reconfere
/// o estado vigente em vez de confiar no snapshot do chamador.
#[tokio::test]
async fn evento_de_encerramento_nao_duplica_nem_grava_apos_aprovacao() {
    // (a) Snapshot anterior à aprovação não gera denied depois dela.
    let fixture = Fixture::new("n2aprovada").await;
    let review_id = fixture.run_with_review("Relatório aprovado.").await;
    let stale =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação antes do snapshot velho",
            &fixture.recorder,
        )
        .await
        .expect("approve");
    execution_review::record_system_close_event(
        fixture.app.database().pool(),
        INSTALLATION,
        ACTOR,
        &stale,
        "revisão encerrada pelo sistema: resultado retido não entregue",
        &fixture.recorder,
    )
    .await;
    let events = fixture.events().await;
    assert_eq!(
        events.len(),
        1,
        "nenhum denied após a aprovação: {events:?}"
    );
    assert_eq!(events[0].outcome, "executed");
    fixture.cleanup().await;

    // (b) Encerramento pelo sistema grava um único denied, mesmo
    // com a gravação repetida a partir do snapshot.
    let fixture = Fixture::new("n2duplicado").await;
    let review_id = fixture.run_with_review("Relatório encerrado.").await;
    let stale =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    fixture
        .app
        .transition_employee_state_with_recorder(
            &fixture.employee,
            OperationalState::Suspended,
            "Suspensão com revisão pendente",
            None,
            &fixture.recorder,
        )
        .await
        .expect("suspend closes review");
    execution_review::record_system_close_event(
        fixture.app.database().pool(),
        INSTALLATION,
        ACTOR,
        &stale,
        "revisão encerrada pelo sistema: funcionário suspenso ou desligado com revisão pendente; resultado retido não entregue",
        &fixture.recorder,
    )
    .await;
    execution_review::record_system_close_event(
        fixture.app.database().pool(),
        INSTALLATION,
        ACTOR,
        &stale,
        "revisão encerrada pelo sistema: resultado retido não entregue",
        &fixture.recorder,
    )
    .await;
    let events = fixture.events().await;
    assert_eq!(
        events.len(),
        1,
        "um único denied de encerramento: {events:?}"
    );
    assert_eq!(events[0].outcome, "denied");
    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// Conta os `denied` de encerramento pelo sistema de uma tarefa
/// nas duas trilhas (assinado e organizacional), pelo marcador de
/// motivo — a soma é o que o item n2 promete manter em no máximo
/// um por encerramento.
async fn system_close_denied_total(fixture: &Fixture, task_id: &str) -> i64 {
    let signed = fixture
        .events()
        .await
        .iter()
        .filter(|event| {
            event.task_id == task_id
                && event.outcome == "denied"
                && event
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("revisão encerrada pelo sistema:"))
        })
        .count() as i64;
    let organizational: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE installation_id = ? AND entity_type = 'agent_execution' \
           AND outcome = 'denied' \
           AND json_extract(metadata_json, '$.task_id') = ? \
           AND instr(json_extract(metadata_json, '$.reason'), \
               'revisão encerrada pelo sistema:') > 0",
    )
    .bind(INSTALLATION)
    .bind(task_id)
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("count org system-close denied");
    signed + organizational
}

/// n2 sob concorrência (F1 da auditoria da PR #175): duas
/// gravações simultâneas do `denied` do mesmo encerramento, com o
/// registrador forçando a interleaving, gravam exatamente um
/// evento — a reconferência, a deduplicação e a gravação são
/// serializadas no ponto único de gravação.
#[tokio::test]
async fn encerramento_concorrente_grava_um_unico_denied() {
    let fixture = Fixture::new("n2concorrente").await;
    let review_id = fixture.run_with_review("Relatório da corrida n2.").await;
    let stale =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    // Encerra pelo sistema sem gravar o evento: a suspensão pela
    // transição direta fecha a revisão na transação, e o `denied`
    // correspondente ainda não existe.
    OperationalStateService::new(fixture.app.database().pool())
        .transition(
            &fixture.employee,
            &fixture.company,
            OperationalState::Suspended,
            TransitionOrigin::Owner,
            "Suspensão que encerra a revisão",
            Some(ACTOR),
            None,
        )
        .await
        .expect("suspend closes review");
    let (state, decided_by, _reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert_eq!(system_close_denied_total(&fixture, &stale.task_id).await, 0);

    let recorder = PairingRecorder {
        key: fixture.recorder.key.clone(),
        anchors: fixture.recorder.anchors.clone(),
        arrivals: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        release: Arc::new(tokio::sync::Notify::new()),
    };
    let pool = fixture.app.database().pool();
    tokio::join!(
        execution_review::record_system_close_event(
            pool,
            INSTALLATION,
            ACTOR,
            &stale,
            "revisão encerrada pelo sistema: resultado retido não entregue",
            &recorder,
        ),
        execution_review::record_system_close_event(
            pool,
            INSTALLATION,
            ACTOR,
            &stale,
            "revisão encerrada pelo sistema: funcionário suspenso ou desligado com revisão pendente; resultado retido não entregue",
            &recorder,
        )
    );

    assert_eq!(
        system_close_denied_total(&fixture, &stale.task_id).await,
        1,
        "duas gravações concorrentes, um único denied de encerramento"
    );
    let events = fixture.events().await;
    assert_eq!(events.len(), 1, "um único evento assinado: {events:?}");
    assert_eq!(events[0].outcome, "denied");
    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// n2 no caminho de produção (F1): decisão que pode encerrar pelo
/// sistema concorrente com a suspensão pela fila genérica tem
/// desfecho único — aprovada entrega sem `denied` de encerramento,
/// ou encerrada pelo sistema sem entrega e com exatamente um
/// `denied` — nunca duplicação nem erro de banco bloqueado.
#[tokio::test]
async fn decisao_e_suspensao_concorrentes_nao_duplicam_denied() {
    let fixture = Fixture::new("n2decisao-suspensao").await;
    let review_id = fixture
        .run_with_review("Relatório da corrida decisão × suspensão.")
        .await;
    let stale =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");

    let recorder = PairingRecorder {
        key: fixture.recorder.key.clone(),
        anchors: fixture.recorder.anchors.clone(),
        arrivals: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        release: Arc::new(tokio::sync::Notify::new()),
    };
    let (decision, suspension) = tokio::join!(
        fixture.app.decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação concorrente com a suspensão",
            &recorder,
        ),
        fixture.app.transition_employee_state_with_recorder(
            &fixture.employee,
            OperationalState::Suspended,
            "Suspensão concorrente com a decisão",
            None,
            &recorder,
        )
    );
    suspension.expect("suspensão pela fila genérica conclui");
    if let Err(error) = &decision {
        assert!(
            !matches!(error, TinaError::Database(_)),
            "perdedor da corrida nunca recebe erro de banco: {error:?}"
        );
    }

    let denied_total = system_close_denied_total(&fixture, &stale.task_id).await;
    let (state, decided_by, _reason) = review_row(&fixture, &review_id).await;
    if state == "approved" {
        assert_eq!(
            denied_total, 0,
            "aprovação não ganha denied de encerramento"
        );
        assert!(
            fixture
                .app
                .owner_delivered_review_content(&review_id)
                .await
                .is_ok(),
            "aprovação vencedora entrega"
        );
    } else {
        assert_eq!(state, "rejected", "desfecho único: {state}");
        assert_eq!(decided_by.as_deref(), Some("system"));
        assert_eq!(
            denied_total,
            1,
            "encerramento grava um único denied; eventos: {:?}",
            fixture.events().await
        );
        assert!(
            fixture
                .app
                .owner_delivered_review_content(&review_id)
                .await
                .is_err(),
            "encerramento pelo sistema nunca entrega"
        );
    }
    assert_eq!(fixture.state().await, OperationalState::Suspended);
    let events = fixture.events().await;
    fixture.assert_chain_valid(events.len() as i64).await;
    fixture.cleanup().await;
}

/// Deduplicação endurecida (F4): um `denied` posterior com outro
/// motivo para a mesma tarefa e digest não esconde o `denied` de
/// encerramento já gravado — a consulta procura qualquer evento
/// com o marcador, não só o mais recente.
#[tokio::test]
async fn denied_posterior_com_outro_motivo_nao_esconde_encerramento() {
    let fixture = Fixture::new("n2f4").await;
    let review_id = fixture.run_with_review("Relatório do F4.").await;
    let stale =
        execution_review::get_review(fixture.app.database().pool(), INSTALLATION, &review_id)
            .await
            .expect("get review")
            .expect("revisão existe");
    fixture
        .app
        .transition_employee_state_with_recorder(
            &fixture.employee,
            OperationalState::Suspended,
            "Suspensão com revisão pendente",
            None,
            &fixture.recorder,
        )
        .await
        .expect("suspend closes review");
    assert_eq!(system_close_denied_total(&fixture, &stale.task_id).await, 1);

    // Um denied posterior, com motivo sem o marcador, para a mesma
    // tarefa e digest (ex.: outra decisão registrada depois).
    let request = ExecutionRequest {
        task_id: stale.task_id.clone(),
        delegation_id: stale.delegation_id.clone(),
        requester_id: stale.requester_id.clone(),
        delegator_id: stale.delegator_id.clone(),
        action: stale.action.clone(),
        resource_type: stale.resource_type.clone(),
        resource_id: stale.resource_id.clone(),
        model_id: stale.model_id.clone(),
        model_version: stale.model_version.clone(),
        payload_before: None,
        require_review: true,
    };
    let digest = digest_from_hex(&stale.payload_digest).expect("digest da revisão");
    record_outcome_with_digest(
        fixture.app.database().pool(),
        INSTALLATION,
        &fixture.employee,
        &fixture.credential_id,
        &request,
        &fixture.supervisor,
        "denied",
        Some("recusa registrada depois do encerramento, sem o marcador"),
        digest,
        &fixture.recorder,
    )
    .await
    .expect("record later denied");

    execution_review::record_system_close_event(
        fixture.app.database().pool(),
        INSTALLATION,
        ACTOR,
        &stale,
        "revisão encerrada pelo sistema: resultado retido não entregue",
        &fixture.recorder,
    )
    .await;

    let events = fixture.events().await;
    assert_eq!(
        events.len(),
        2,
        "nenhum denied novo de encerramento: {events:?}"
    );
    assert_eq!(system_close_denied_total(&fixture, &stale.task_id).await, 1);
    fixture.assert_chain_valid(2).await;
    fixture.cleanup().await;
}

/// Recuperação com conteúdo adulterado (F3): a decisão registrada
/// não é concluída nem vira `success` organizacional — a revisão
/// é encerrada pelo sistema pelo caminho de integridade, sem
/// entrega, liberando a funcionária.
#[tokio::test]
async fn recuperacao_com_conteudo_adulterado_nao_grava_sucesso() {
    let fixture = Fixture::new("f3recuperacao").await;
    let review_id = fixture.run_with_review("Relatório adulterado.").await;
    link_recorded_decision_event(&fixture, &review_id, "executed").await;

    let pool = fixture.app.database().pool();
    sqlx::query("DROP TRIGGER execution_reviews_guard_update")
        .execute(pool)
        .await
        .expect("drop guard trigger");
    sqlx::query(
        "UPDATE employee_execution_reviews \
         SET retained_content_json = '{\"answer\":\"conteúdo adulterado\"}' WHERE id = ?",
    )
    .bind(&review_id)
    .execute(pool)
    .await
    .expect("tamper retained content");

    OperationalStateService::new(pool)
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recovery");

    let (state, decided_by, _reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "rejected", "aprovação adulterada não conclui");
    assert_eq!(decided_by.as_deref(), Some("system"));
    assert_eq!(fixture.state().await, OperationalState::Available);
    assert_eq!(
        org_event_count(&fixture, "experimental_run", "success").await,
        0,
        "nenhum success organizacional para conteúdo adulterado"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "conteúdo adulterado nunca é entregue"
    );
    fixture.cleanup().await;
}

/// Estado da revisão para a tela de origem (F2): o backend
/// distingue pendente, aprovada e recusada sem expor conteúdo, e
/// revisão inexistente reprova — a tela só afirma encerramento
/// sem entrega com `rejected` confirmado.
#[tokio::test]
async fn estado_da_revisao_distingue_desfechos() {
    let fixture = Fixture::new("f2estado").await;
    let review_id = fixture.run_with_review("Relatório do estado.").await;
    assert_eq!(
        fixture
            .app
            .owner_execution_review_state(&review_id)
            .await
            .expect("state pending"),
        ReviewState::Pending
    );
    fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação do estado",
            &fixture.recorder,
        )
        .await
        .expect("approve");
    assert_eq!(
        fixture
            .app
            .owner_execution_review_state(&review_id)
            .await
            .expect("state approved"),
        ReviewState::Approved
    );

    let rejected_review = fixture.run_with_review("Relatório recusado.").await;
    fixture
        .app
        .decide_execution_review_with_recorder(
            &rejected_review,
            false,
            "Recusa do estado",
            &fixture.recorder,
        )
        .await
        .expect("reject");
    assert_eq!(
        fixture
            .app
            .owner_execution_review_state(&rejected_review)
            .await
            .expect("state rejected"),
        ReviewState::Rejected
    );
    assert!(
        fixture
            .app
            .owner_execution_review_state("revisao-inexistente")
            .await
            .is_err(),
        "revisão inexistente reprova"
    );
    fixture.cleanup().await;
}

/// m4: a trilha organizacional não diz "success" antes da
/// decisão. O evento `experimental_run` nasce na decisão —
/// sucesso na aprovação (inclusive concluída na recuperação),
/// negado na recusa — e a execução sem revisão mantém o sucesso
/// no ato do trabalho.
#[tokio::test]
async fn trilha_organizacional_nao_diz_sucesso_antes_da_decisao() {
    let fixture = Fixture::new("m4").await;
    let review_id = fixture.run_with_review("Relatório da trilha.").await;
    assert_eq!(
        org_event_count(&fixture, "experimental_run", "success").await,
        0
    );
    assert_eq!(
        org_event_count(&fixture, "experimental_run", "denied").await,
        0
    );
    assert_eq!(
        org_event_count(&fixture, "execution_review_requested", "success").await,
        1,
        "a retenção deixa o seu rastro pelo trigger"
    );

    fixture
        .app
        .decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação da trilha",
            &fixture.recorder,
        )
        .await
        .expect("approve");
    assert_eq!(
        org_event_count(&fixture, "experimental_run", "success").await,
        1
    );
    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE action = 'experimental_run' AND outcome = 'success' \
         ORDER BY rowid DESC LIMIT 1",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("decision metadata");
    let metadata: Value = serde_json::from_str(&metadata).expect("metadata json");
    assert_eq!(metadata["model"], MODEL);
    assert_eq!(metadata["decision"], "approved");
    assert!(
        metadata.get("answer").is_none(),
        "resposta não entra na trilha: {metadata}"
    );

    // Recusa: nenhum sucesso novo, um negado da decisão.
    let rejected_review = fixture
        .run_with_review("Relatório recusado da trilha.")
        .await;
    fixture
        .app
        .decide_execution_review_with_recorder(
            &rejected_review,
            false,
            "Recusa da trilha",
            &fixture.recorder,
        )
        .await
        .expect("reject");
    assert_eq!(
        org_event_count(&fixture, "experimental_run", "success").await,
        1
    );
    assert_eq!(
        org_event_count(&fixture, "experimental_run", "denied").await,
        1
    );

    // Sem revisão, o sucesso continua nascendo no trabalho.
    let fake = FakeComplete::new(vec![stop_response("Relatório direto.")]);
    let outcome = fixture
        .app
        .run_employee_with_review(
            &fixture.employee,
            "Prepare o relatório direto.",
            false,
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("direct run");
    assert!(matches!(outcome, EmployeeRunOutcome::Delivered(_)));
    assert_eq!(
        org_event_count(&fixture, "experimental_run", "success").await,
        2
    );
    fixture.cleanup().await;

    // Aprovação concluída na recuperação também grava o sucesso
    // na conclusão da decisão registrada.
    let fixture = Fixture::new("m4recuperacao").await;
    let review_id = fixture.run_with_review("Relatório recuperado.").await;
    link_recorded_decision_event(&fixture, &review_id, "executed").await;
    OperationalStateService::new(fixture.app.database().pool())
        .recover_after_restart(INSTALLATION)
        .await
        .expect("recovery concludes approval");
    let (state, _decided_by, _reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "approved");
    assert_eq!(
        org_event_count(&fixture, "experimental_run", "success").await,
        1
    );
    fixture.cleanup().await;
}

/// m6 (limite aceito, comportamento fixado): sessão bloqueada
/// durante a decisão não desfaz a aprovação registrada — o
/// chamador recebe o erro de sessão sem o conteúdo, e após
/// desbloquear o conteúdo aprovado continua entregável.
#[tokio::test]
async fn sessao_bloqueada_durante_decisao_nao_desfaz_aprovacao() {
    let fixture = Fixture::new("m6").await;
    let review_id = fixture.run_with_review("Relatório da sessão tardia.").await;

    let recorder = NotifyRecorder {
        key: fixture.recorder.key.clone(),
        anchors: fixture.recorder.anchors.clone(),
        entered: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
    };
    let entered = recorder.entered.clone();
    let release = recorder.release.clone();
    let app = &fixture.app;
    let (decision, ()) = tokio::join!(
        app.decide_execution_review_with_recorder(
            &review_id,
            true,
            "Aprovação com bloqueio de sessão no meio",
            &recorder,
        ),
        async move {
            entered.notified().await;
            app.lock_owner().expect("lock during decision");
            release.notify_one();
        },
    );
    let error = decision.expect_err("sessão bloqueada não devolve o conteúdo");
    assert!(
        matches!(error, TinaError::Unauthorized(_)),
        "erro de sessão: {error:?}"
    );

    // A decisão pousou: aprovação registrada, conteúdo não
    // devolvido à sessão bloqueada.
    let (state, decided_by, _reason) = review_row(&fixture, &review_id).await;
    assert_eq!(state, "approved");
    assert_eq!(decided_by.as_deref(), Some("owner"));
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "sessão bloqueada não lê o conteúdo entregue"
    );

    fixture.app.unlock_owner_for_test().expect("unlock");
    assert_eq!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .expect("conteúdo entregável após desbloquear")["answer"],
        "Relatório da sessão tardia."
    );
    fixture.cleanup().await;
}

/// n1 (limite aceito, comportamento fixado): falha de transição
/// na recuperação com revisão encerrada pelo sistema em rodada
/// anterior é tolerada (a inicialização não aborta, a funcionária
/// permanece no estado atual e nada é entregue); sem relação com
/// revisão, a mesma falha propaga. A falha é injetada por um
/// trigger no banco descartável que aborta transições de origem
/// `recovery`, simulando uma falha de armazenamento na liberação.
#[tokio::test]
async fn recuperacao_tolera_falha_com_revisao_encerrada_pelo_sistema() {
    let fixture = Fixture::new("n1tolerada").await;
    let review_id = fixture
        .run_with_review("Relatório da rodada anterior.")
        .await;
    let pool = fixture.app.database().pool();
    // Rodada anterior simulada: revisão encerrada pelo sistema,
    // funcionária ainda aguardando (a liberação falhou então).
    sqlx::query(
        "UPDATE employee_execution_reviews \
         SET state = 'rejected', \
             decision_reason = 'Encerrada pelo sistema em rodada anterior simulada', \
             decided_by = 'system', decided_at = datetime('now') \
         WHERE id = ?",
    )
    .bind(&review_id)
    .execute(pool)
    .await
    .expect("close review in previous round");
    sqlx::query(
        "CREATE TRIGGER tina_test_fail_recovery \
         BEFORE INSERT ON employee_operational_events \
         WHEN NEW.origin = 'recovery' \
         BEGIN SELECT RAISE(ABORT, 'falha de transição injetada em teste'); END",
    )
    .execute(pool)
    .await
    .expect("inject recovery failure");

    let report = OperationalStateService::new(pool)
        .recover_after_restart(INSTALLATION)
        .await
        .expect("falha ligada a revisão não aborta a recuperação");
    assert!(
        !report.recovered_employee_ids.contains(&fixture.employee),
        "funcionária não consta como recuperada: {report:?}"
    );
    assert_eq!(
        fixture.state().await,
        OperationalState::AwaitingApproval,
        "funcionária permanece no estado atual para a próxima recuperação"
    );
    assert!(
        fixture
            .app
            .owner_delivered_review_content(&review_id)
            .await
            .is_err(),
        "tolerância nunca entrega o resultado retido"
    );
    fixture.cleanup().await;
}

/// n1 (controle negativo): a mesma falha injetada, sem nenhuma
/// revisão na história da funcionária, propaga e aborta a
/// recuperação.
#[tokio::test]
async fn recuperacao_propaga_falha_sem_revisao() {
    let fixture = Fixture::new("n1propaga").await;
    assert_eq!(fixture.state().await, OperationalState::Available);
    let pool = fixture.app.database().pool();
    // Execução interrompida simulada: evento de entrada em
    // `working` com o escopo real da cadeia.
    let (position_id, department_id): (String, String) = sqlx::query_as(
        "SELECT p.id, d.id FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id WHERE e.id = ?",
    )
    .bind(&fixture.employee)
    .fetch_one(pool)
    .await
    .expect("fixture chain");
    sqlx::query(
        "INSERT INTO employee_operational_events \
         (id, employee_id, installation_id, company_id, previous_state, new_state, \
          origin, reason, actor_id, delegation_id, responsible_id, position_id, \
          department_id, occurred_at) \
         VALUES (lower(hex(randomblob(16))), ?, ?, ?, 'available', 'working', \
                 'executor', 'Execução iniciada (teste)', ?, NULL, ?, ?, ?, datetime('now'))",
    )
    .bind(&fixture.employee)
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .bind(&fixture.employee)
    .bind(&fixture.supervisor)
    .bind(&position_id)
    .bind(&department_id)
    .execute(pool)
    .await
    .expect("forge working event");
    sqlx::query(
        "CREATE TRIGGER tina_test_fail_recovery \
         BEFORE INSERT ON employee_operational_events \
         WHEN NEW.origin = 'recovery' \
         BEGIN SELECT RAISE(ABORT, 'falha de transição injetada em teste'); END",
    )
    .execute(pool)
    .await
    .expect("inject recovery failure");

    let error = OperationalStateService::new(pool)
        .recover_after_restart(INSTALLATION)
        .await
        .expect_err("falha sem relação com revisão propaga");
    assert!(
        matches!(error, TinaError::Database(_)),
        "falha injetada propaga como erro de banco: {error:?}"
    );
    assert_eq!(fixture.state().await, OperationalState::Working);
    fixture.cleanup().await;
}
