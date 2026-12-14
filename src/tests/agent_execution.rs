//! Testes ponta a ponta da ligação entre auditoria assinada (#56),
//! estado operacional (#61) e o caminho real de execução de
//! funcionários (`owner_run_employee` via gateway auditado).
//!
//! Cobrem: execução permitida gera evento `executed` verificável
//! com transições do executor; funcionário suspenso gera `denied`
//! assinado e não executa; falha gera `failed`; ferramenta sem
//! concessão gera `denied` e com concessão executa; segredo plantado
//! é redigido do digest e do motivo; sem credencial não executa;
//! delegação vincula transições e o responsável pula superior
//! suspenso; consulta filtra por resultado, período e funcionário.
//!
//! Todos os testes usam bancos descartáveis, chave de teste e
//! âncora em memória — nenhum cofre real é tocado. A inferência é
//! substituída por respostas roteirizadas; o restante do caminho
//! (perfil aprovado, gateway, ferramenta, escopos, cadeia) é o de
//! produção.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use crate::core::operational_state::{OperationalState, TransitionOrigin};
use crate::error::{Result, TinaError};
use crate::infra::agent_audit_chain::{
    record_event, verify_stored_history, AnchorStore, AuditEventInput, MemoryAnchorStore,
    SignedAuditEvent,
};
use crate::infra::agent_credentials::register_credential;
use crate::infra::agent_execution::{
    execute_employee_work, minimized_digest, AuditEventRecorder, ExecutionRequest, WorkOutput,
};

const ACTOR: &str = "owner-exec-test";
const INSTALLATION: &str = "exec-install";
const MODEL: &str = "nvidia/nemotron-3.5-bolt-e4b";
const SECRET: &str = "nvapi-SEGREDO-PLANTADO-42";

fn cleanup_test_db(path: &PathBuf) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

/// Registrador de teste: chave em memória + âncora em memória,
/// sobre o mesmo `record_event` ancorado da produção.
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

/// Inferência roteirizada: devolve as respostas na ordem e guarda
/// os payloads recebidos para asserção.
struct FakeComplete {
    queue: Mutex<VecDeque<Result<(Value, u64)>>>,
    payloads: Mutex<Vec<Value>>,
    calls: AtomicUsize,
}

impl FakeComplete {
    fn new(responses: Vec<Result<(Value, u64)>>) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(responses.into()),
            payloads: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        })
    }

    async fn next(&self, payload: Value) -> Result<(Value, u64)> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.payloads.lock().unwrap().push(payload);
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

fn stop_response(answer: &str) -> Result<(Value, u64)> {
    Ok((
        json!({"choices":[{"finish_reason":"stop","message":{"content":answer}}]}),
        12,
    ))
}

fn tool_call_response() -> Result<(Value, u64)> {
    Ok((
        json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{"id":"call-1","function":{"name":"list_positions","arguments":"{}"}}]}}]}),
        9,
    ))
}

struct Fixture {
    app: crate::TinaApp,
    path: PathBuf,
    employee: String,
    supervisor: String,
    credential_id: String,
    recorder: TestRecorder,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("tina-exec-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app
            .owner_create_company("Empresa Execução")
            .await
            .expect("create company");
        let department = app
            .owner_create_department(&company.id, "DEPT-EXEC", "Departamento Execução", None)
            .await
            .expect("create department");
        let position = app
            .owner_create_position(&department.id, "Cargo Execução", 2, 500, None)
            .await
            .expect("create position");
        let supervisor = app
            .owner_create_employee(&position.id, "Supervisora", None, None)
            .await
            .expect("create supervisor");
        let employee = app
            .owner_create_employee(&position.id, "Funcionária Executora", None, None)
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
            employee: employee.id,
            supervisor: supervisor.id,
            credential_id,
            recorder: TestRecorder {
                key,
                anchors: Arc::new(MemoryAnchorStore::default()),
            },
        }
    }

    async fn events(&self) -> Vec<crate::infra::agent_audit_chain::AuditEventRecord> {
        self.app
            .owner_list_agent_audit_events(&self.employee, None, None, None, 50)
            .await
            .expect("list audit events")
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

    async fn state(&self) -> OperationalState {
        self.app
            .owner_employee_operational_state(&self.employee)
            .await
            .expect("operational state")
            .state
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        cleanup_test_db(&self.path);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Execução permitida: evento `executed` assinado e verificável,
/// transições do executor registradas e estado de volta a
/// disponível.
#[tokio::test]
async fn execucao_permitida_gera_evento_assinado_e_verificavel() {
    let fixture = Fixture::new("permitida").await;
    let fake = FakeComplete::new(vec![stop_response("Resposta da funcionária.")]);

    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Resuma o departamento.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução permitida deve concluir");
    assert_eq!(run.answer, "Resposta da funcionária.");
    assert_eq!(run.model, MODEL);
    assert_eq!(run.tool, None);
    assert_eq!(fake.calls(), 1);

    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(event.outcome, "executed");
    assert_eq!(event.action, "experimental_run");
    assert_eq!(event.requester_id, ACTOR);
    assert_eq!(event.delegator_id.as_deref(), Some(ACTOR));
    assert_eq!(
        event.reviewer_id.as_deref(),
        Some(fixture.supervisor.as_str()),
        "revisor é o responsável resolvido pela cadeia"
    );
    assert_eq!(event.model_id, MODEL);
    let profile = fixture
        .app
        .approved_agent_model_for_employee(&fixture.employee)
        .await
        .expect("profile lookup")
        .expect("approved profile");
    assert_eq!(event.model_version, profile.revision.to_string());
    assert_eq!(event.reason, None);
    assert_eq!(event.previous_digest, None);
    assert!(!event.task_id.is_empty());

    let refusals = fixture
        .app
        .owner_list_agent_refusals(&fixture.employee, None, None, 50)
        .await
        .expect("list refusals");
    assert!(refusals.is_empty());

    assert_eq!(fixture.state().await, OperationalState::Available);
    let history = fixture
        .app
        .owner_employee_operational_history(&fixture.employee)
        .await
        .expect("operational history");
    assert!(
        history.iter().any(|transition| {
            transition.new_state == OperationalState::Working
                && transition.origin == TransitionOrigin::Executor
        }),
        "execução entra em working com origem executor: {history:?}"
    );
    assert_eq!(
        history.last().map(|transition| transition.new_state),
        Some(OperationalState::Available)
    );

    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// Funcionário suspenso: nada executa, a recusa vira evento
/// `denied` assinado com motivo, e após a reintegração a cadeia
/// continua encadeada.
#[tokio::test]
async fn funcionario_suspenso_e_bloqueado_com_recusa_assinada() {
    let fixture = Fixture::new("suspensa").await;
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.employee,
            OperationalState::Suspended,
            "Suspensão em teste",
            None,
        )
        .await
        .expect("suspend employee");

    let fake = FakeComplete::new(vec![stop_response("não deveria executar")]);
    let denied = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa durante suspensão.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await;
    let error = denied.expect_err("suspenso não executa");
    assert!(error.to_string().contains("bloqueado"), "{error}");
    assert_eq!(fake.calls(), 0, "inferência não pode ser chamada");
    assert_eq!(fixture.state().await, OperationalState::Suspended);

    let refusals = fixture
        .app
        .owner_list_agent_refusals(&fixture.employee, None, None, 50)
        .await
        .expect("list refusals");
    assert_eq!(refusals.len(), 1);
    assert_eq!(refusals[0].outcome, "denied");
    let reason = refusals[0].reason.as_deref().expect("recusa tem motivo");
    assert!(reason.contains("bloqueado"), "{reason}");
    assert!(reason.contains("suspended"), "{reason}");

    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert!(events.iter().all(|event| event.outcome == "denied"));

    // Reintegração: a próxima execução encadeia após a recusa.
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.employee,
            OperationalState::Available,
            "Reintegração em teste",
            None,
        )
        .await
        .expect("reinstate employee");
    let fake = FakeComplete::new(vec![stop_response("Voltei.")]);
    fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa após reintegração.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("reintegrado executa");

    let events = fixture.events().await;
    assert_eq!(events.len(), 2);
    let executed = events
        .iter()
        .find(|event| event.outcome == "executed")
        .expect("executed event");
    assert_eq!(
        executed.previous_digest.as_deref(),
        Some(refusals[0].event_digest.as_str()),
        "executed encadeia após o denied"
    );
    fixture.assert_chain_valid(2).await;
    fixture.cleanup().await;
}

/// Falha de execução: evento `failed` com motivo e retorno a
/// disponível.
#[tokio::test]
async fn falha_de_execucao_gera_evento_failed_e_retorna_a_disponivel() {
    let fixture = Fixture::new("falha").await;
    let fake = FakeComplete::new(vec![Err(TinaError::Inference(
        "provedor indisponível em teste".into(),
    ))]);

    let failed = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa que falha.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await;
    assert!(failed
        .expect_err("falha deve propagar")
        .to_string()
        .contains("provedor indisponível"));

    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "failed");
    assert!(events[0]
        .reason
        .as_deref()
        .expect("falha tem motivo")
        .contains("provedor indisponível"));
    assert_eq!(fixture.state().await, OperationalState::Available);
    fixture.assert_chain_valid(1).await;
    fixture.cleanup().await;
}

/// Ferramenta sem concessão: o pedido do modelo vira `denied`
/// assinado. Com concessão, a ferramenta executa de verdade e o
/// resultado alimenta a resposta final.
#[tokio::test]
async fn ferramenta_sem_concessao_gera_recusa_e_com_concessao_executa() {
    let fixture = Fixture::new("ferramenta").await;

    let fake = FakeComplete::new(vec![tool_call_response()]);
    let denied = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Liste os cargos.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await;
    assert!(matches!(
        denied.expect_err("sem concessão não executa ferramenta"),
        TinaError::PermissionDenied(_)
    ));
    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "denied");
    assert!(events[0]
        .reason
        .as_deref()
        .expect("recusa tem motivo")
        .contains("ferramenta não habilitada"));

    fixture
        .app
        .owner_change_tool_access(&fixture.employee, "assign_tool", "list_positions")
        .await
        .expect("grant tool");
    let fake = FakeComplete::new(vec![tool_call_response(), stop_response("Há 1 cargo.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Liste os cargos.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("com concessão executa");
    assert_eq!(run.tool.as_deref(), Some("list_positions"));
    assert_eq!(fake.calls(), 2);
    let payloads = fake.payloads.lock().unwrap();
    assert!(
        payloads[1].to_string().contains("Cargo Execução"),
        "resultado real da ferramenta alimenta a segunda inferência"
    );
    drop(payloads);

    let events = fixture.events().await;
    assert_eq!(events.len(), 2);
    assert_eq!(
        events
            .iter()
            .filter(|event| event.outcome == "executed")
            .count(),
        1
    );
    fixture.assert_chain_valid(2).await;
    fixture.cleanup().await;
}

/// Redação ponta a ponta: segredo plantado na tarefa e na mensagem
/// de erro não aparece em nenhum campo persistido, e o digest
/// gravado é o do payload minimizado.
#[tokio::test]
async fn redacao_remove_segredo_do_payload_e_do_motivo() {
    let fixture = Fixture::new("redacao").await;
    let task = format!("Use a chave {SECRET} para resumir.");
    let fake = FakeComplete::new(vec![stop_response("Resumo pronto.")]);
    fixture
        .app
        .run_employee_with(
            &fixture.employee,
            &task,
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("execução com segredo na tarefa conclui");

    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    let serialized = serde_json::to_string(&events).expect("serialize events");
    assert!(
        !serialized.contains(SECRET),
        "segredo não pode aparecer nos eventos: {serialized}"
    );
    let expected = minimized_digest(
        Some(&json!({"task": task})),
        Some(&json!({"answer": "Resumo pronto.", "tool": null, "inference_ms": 12})),
    );
    assert_eq!(
        events[0].payload_digest,
        hex(&expected),
        "digest gravado é o do payload minimizado e redigido"
    );

    let fake = FakeComplete::new(vec![Err(TinaError::Inference(format!(
        "falha com a chave {SECRET} no cabeçalho"
    )))]);
    let _ = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Outra tarefa.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await;
    let events = fixture.events().await;
    let failed = events
        .iter()
        .find(|event| event.outcome == "failed")
        .expect("failed event");
    let reason = failed.reason.as_deref().expect("motivo");
    assert!(!reason.contains(SECRET), "{reason}");
    assert!(reason.contains("[redigido]"), "{reason}");
    fixture.assert_chain_valid(2).await;
    fixture.cleanup().await;
}

/// Sem credencial ativa: nada executa, a recusa fica na trilha
/// organizacional (não há quem assine) e a escrita de credencial
/// com sessão bloqueada é negada e registrada.
#[tokio::test]
async fn sem_credencial_nao_executa_e_recusa_fica_na_trilha() {
    let fixture = Fixture::new("sem-credencial").await;
    fixture
        .app
        .owner_revoke_employee_credential(&fixture.employee)
        .await
        .expect("revoke credential");
    let status = fixture
        .app
        .owner_employee_credential_status(&fixture.employee)
        .await
        .expect("credential status")
        .expect("credential exists");
    assert!(!status.active);
    assert_eq!(status.credential_id, fixture.credential_id);

    let fake = FakeComplete::new(vec![stop_response("não deveria executar")]);
    let denied = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa sem credencial.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await;
    assert!(denied
        .expect_err("sem credencial não executa")
        .to_string()
        .contains("credencial"));
    assert_eq!(fake.calls(), 0);
    assert!(fixture.events().await.is_empty(), "sem eventos assinados");

    let organizational: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'agent_execution' AND outcome = 'denied' AND entity_id = ?",
    )
    .bind(&fixture.employee)
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("count organizational denials");
    assert_eq!(organizational, 1);

    // Escrita de credencial com sessão bloqueada: negada e registrada.
    fixture.app.lock_owner().expect("lock owner");
    let locked = fixture
        .app
        .owner_provision_employee_credential(&fixture.employee)
        .await;
    assert!(matches!(
        locked.expect_err("sessão bloqueada nega provisionamento"),
        TinaError::Unauthorized(_)
    ));
    let credential_denials: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'agent_credential' AND outcome = 'denied' AND entity_id = ?",
    )
    .bind(&fixture.employee)
    .fetch_one(fixture.app.database().pool())
    .await
    .expect("count credential denials");
    assert_eq!(credential_denials, 1);
    fixture.cleanup().await;
}

/// Delegação: transições vinculadas à delegação, responsável pula
/// superior suspenso (fallback ao proprietário) e trabalho de
/// funcionário suspenso não é sequer iniciado pelo gateway.
#[tokio::test]
async fn delegacao_vincula_transicoes_e_responsavel_pula_suspenso() {
    let fixture = Fixture::new("delegacao").await;
    let pool = fixture.app.database().pool();
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description) \
         VALUES ('deleg-exec-1', ?, ?, 'Tarefa delegada em teste')",
    )
    .bind(&fixture.supervisor)
    .bind(&fixture.employee)
    .execute(pool)
    .await
    .expect("insert delegation");
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.supervisor,
            OperationalState::Suspended,
            "Superior suspenso em teste",
            None,
        )
        .await
        .expect("suspend supervisor");

    let request = ExecutionRequest {
        task_id: "deleg-exec-1".into(),
        delegation_id: Some("deleg-exec-1".into()),
        requester_id: fixture.supervisor.clone(),
        delegator_id: Some(fixture.supervisor.clone()),
        action: "delegated_task".into(),
        resource_type: "delegation".into(),
        resource_id: "deleg-exec-1".into(),
        model_id: MODEL.into(),
        model_version: "1".into(),
        payload_before: Some(json!({"task_description": "Tarefa delegada em teste"})),
    };
    let (value, receipt) = execute_employee_work(
        pool,
        INSTALLATION,
        ACTOR,
        &fixture.employee,
        request.clone(),
        &fixture.recorder,
        async {
            Ok(WorkOutput {
                value: 42,
                payload_after: Some(json!({"result": "feito"})),
            })
        },
    )
    .await
    .expect("delegated work executes");
    assert_eq!(value, 42);
    assert_eq!(receipt.outcome, "executed");
    assert_eq!(
        receipt.responsible_employee_id, None,
        "superior suspenso é pulado e a responsabilidade recai sobre o proprietário"
    );

    let events = fixture.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].task_id, "deleg-exec-1");
    assert_eq!(
        events[0].delegator_id.as_deref(),
        Some(fixture.supervisor.as_str())
    );
    assert_eq!(events[0].reviewer_id.as_deref(), Some(ACTOR));

    let history = fixture
        .app
        .owner_employee_operational_history(&fixture.employee)
        .await
        .expect("operational history");
    let linked: Vec<_> = history
        .iter()
        .filter(|transition| transition.delegation_id.as_deref() == Some("deleg-exec-1"))
        .collect();
    assert_eq!(
        linked.len(),
        2,
        "working e available vinculados: {history:?}"
    );
    assert_eq!(linked[0].new_state, OperationalState::Working);
    assert_eq!(linked[1].new_state, OperationalState::Available);
    assert!(linked
        .iter()
        .all(|transition| transition.origin == TransitionOrigin::Executor));

    // Suspenso: o futuro do trabalho nem é executado.
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.employee,
            OperationalState::Suspended,
            "Suspensão em teste",
            None,
        )
        .await
        .expect("suspend employee");
    let started = Arc::new(AtomicBool::new(false));
    let started_flag = started.clone();
    let denied = execute_employee_work(
        pool,
        INSTALLATION,
        ACTOR,
        &fixture.employee,
        request,
        &fixture.recorder,
        async move {
            started_flag.store(true, Ordering::SeqCst);
            Ok(WorkOutput {
                value: (),
                payload_after: None,
            })
        },
    )
    .await;
    assert!(denied.is_err());
    assert!(
        !started.load(Ordering::SeqCst),
        "trabalho de suspenso não pode iniciar"
    );
    let refusals = fixture
        .app
        .owner_list_agent_refusals(&fixture.employee, None, None, 50)
        .await
        .expect("list refusals");
    assert_eq!(refusals.len(), 1);
    assert_eq!(refusals[0].task_id, "deleg-exec-1");
    fixture.assert_chain_valid(2).await;
    fixture.cleanup().await;
}

/// Consulta: filtros por resultado, período e funcionário, com
/// isolamento entre funcionários e validação de entrada.
#[tokio::test]
async fn consulta_filtra_por_resultado_periodo_e_funcionario() {
    let fixture = Fixture::new("consulta").await;

    let fake = FakeComplete::new(vec![stop_response("Ok.")]);
    fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Primeira tarefa.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect("executed run");
    let fake = FakeComplete::new(vec![Err(TinaError::Inference("falha em teste".into()))]);
    let _ = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Segunda tarefa.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await;
    fixture
        .app
        .owner_transition_employee_state(
            &fixture.employee,
            OperationalState::Suspended,
            "Suspensão em teste",
            None,
        )
        .await
        .expect("suspend");
    let fake = FakeComplete::new(vec![stop_response("não executa")]);
    let _ = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Terceira tarefa.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await;

    let app = &fixture.app;
    let all = fixture.events().await;
    assert_eq!(all.len(), 3);

    let failed = app
        .owner_list_agent_audit_events(&fixture.employee, Some("failed"), None, None, 50)
        .await
        .expect("filter failed");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].outcome, "failed");

    let in_period = app
        .owner_list_agent_audit_events(
            &fixture.employee,
            None,
            Some("2020-01-01"),
            Some("2999-01-01"),
            50,
        )
        .await
        .expect("period query");
    assert_eq!(in_period.len(), 3);
    let future = app
        .owner_list_agent_audit_events(&fixture.employee, None, Some("2999-01-01"), None, 50)
        .await
        .expect("future period");
    assert!(future.is_empty());
    let past = app
        .owner_list_agent_audit_events(&fixture.employee, None, None, Some("2000-01-01"), 50)
        .await
        .expect("past period");
    assert!(past.is_empty());

    // Isolamento: a supervisora não tem eventos e não enxerga os da funcionária.
    let supervisor_events = app
        .owner_list_agent_audit_events(&fixture.supervisor, None, None, None, 50)
        .await
        .expect("supervisor events");
    assert!(supervisor_events.is_empty());

    // Entradas inválidas são rejeitadas na consulta.
    assert!(app
        .owner_list_agent_audit_events(&fixture.employee, Some("desconhecido"), None, None, 50)
        .await
        .is_err());
    assert!(app
        .owner_list_agent_audit_events(&fixture.employee, None, Some("ontem"), None, 50)
        .await
        .is_err());
    assert!(app
        .owner_list_agent_audit_events(
            &fixture.employee,
            None,
            Some("2999-01-01"),
            Some("2020-01-01"),
            50,
        )
        .await
        .is_err());

    fixture.assert_chain_valid(3).await;
    fixture.cleanup().await;
}
