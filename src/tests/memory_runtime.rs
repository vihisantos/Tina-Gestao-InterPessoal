//! Testes ponta a ponta do consumo da memória profissional (#59)
//! pelo runtime dos funcionários e da extração supervisionada de
//! aprendizados via chat.
//!
//! Cobrem: memória aprovada entra no prompt como aprendizado
//! aprovado (orientação, não autorização) e a auditoria registra
//! id+versão+categoria sem o conteúdo; candidata, rejeitada,
//! revogada e substituída nunca entram; memória de outro
//! funcionário ou empresa não vaza; revogação e nova aprovação
//! durante a execução descartam o resultado; truncamento é
//! sinalizado com o total correto; memória ilegível recusa a
//! execução antes da inferência; sem memória vigente o prompt não
//! muda. Na extração: JSON válido cria candidatas com proveniência
//! `chat` aguardando revisão; duplicada é ignorada; JSON inválido
//! não grava nada; teto de 5 respeitado; sessão de outra
//! instalação recusa sem gravar; sessão bloqueada registra a
//! negação; funcionário inativo não recebe extração. E os menores
//! da auditoria da PR #141: F4 (correção não troca a categoria) e
//! F5 (funcionário inativo sem proposta nova nem aprovação, com
//! rejeição e revogação permitidas).
//!
//! Bancos descartáveis, chave de teste e âncora em memória; a
//! inferência é roteirizada e pode mutar o banco no meio da
//! execução para provar a revalidação. O restante do caminho
//! (perfil, gateway, escopos, cadeia, revisão) é o de produção.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use crate::core::memory::{MemoryCategory, MemorySourceKind, NewMemoryCandidate};
use crate::error::{Result, TinaError};
use crate::infra::agent_audit_chain::{
    record_event, verify_stored_history, AnchorStore, AuditEventInput, MemoryAnchorStore,
    SignedAuditEvent,
};
use crate::infra::agent_credentials::register_credential;
use crate::infra::agent_execution::AuditEventRecorder;

const ACTOR: &str = "owner-memory-test";
const INSTALLATION: &str = "memory-install";
const MODEL: &str = "nvidia/nemotron-3.5-bolt-e4b";

fn cleanup_test_db(path: &PathBuf) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

struct TestRecorder {
    keys: Mutex<std::collections::HashMap<String, SigningKey>>,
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
            let key = {
                let keys = self.keys.lock().unwrap();
                SigningKey::from_bytes(
                    &keys
                        .get(credential_id)
                        .expect("chave de teste da credencial")
                        .to_bytes(),
                )
            };
            record_event(
                pool,
                installation_id,
                credential_id,
                &key,
                input,
                self.anchors.as_ref(),
            )
            .await
        })
    }
}

/// Inferência roteirizada com gancho opcional executado na primeira
/// chamada (muta o banco no meio da execução para provar a
/// revalidação da memória).
struct FakeComplete {
    queue: Mutex<VecDeque<Result<(Value, u64)>>>,
    payloads: Mutex<Vec<Value>>,
    calls: AtomicUsize,
    on_first_call: Mutex<Option<Pin<Box<dyn Future<Output = ()> + Send>>>>,
}

impl FakeComplete {
    fn new(responses: Vec<Result<(Value, u64)>>) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(responses.into()),
            payloads: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            on_first_call: Mutex::new(None),
        })
    }

    fn with_hook(
        responses: Vec<Result<(Value, u64)>>,
        hook: Pin<Box<dyn Future<Output = ()> + Send>>,
    ) -> Arc<Self> {
        let fake = Self::new(responses);
        *fake.on_first_call.lock().unwrap() = Some(hook);
        fake
    }

    async fn next(&self, payload: Value) -> Result<(Value, u64)> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        self.payloads.lock().unwrap().push(payload);
        if call == 0 {
            let hook = self.on_first_call.lock().unwrap().take();
            if let Some(hook) = hook {
                hook.await;
            }
        }
        self.queue
            .lock()
            .unwrap()
            .pop_front()
            .expect("resposta roteirizada esgotada")
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn system_prompt(&self) -> String {
        self.payloads.lock().unwrap()[0]["messages"][0]["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn user_prompt(&self) -> String {
        self.payloads.lock().unwrap()[0]["messages"][1]["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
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

struct Fixture {
    app: crate::TinaApp,
    path: PathBuf,
    company: String,
    department: String,
    position: String,
    employee: String,
    credential_id: String,
    recorder: TestRecorder,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("tina-memory-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app.owner_create_company("Empresa Memória").await.unwrap();
        let department = app
            .owner_create_department(&company.id, "DEPT-MEM", "Departamento Memória", None)
            .await
            .unwrap();
        let position = app
            .owner_create_position(&department.id, "Cargo Memória", 2, 500, None)
            .await
            .unwrap();
        let employee = app
            .owner_create_employee(&position.id, "Funcionária com Memória", None, None)
            .await
            .unwrap();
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

        let recorder = TestRecorder {
            keys: Mutex::new(std::collections::HashMap::new()),
            anchors: Arc::new(MemoryAnchorStore::default()),
        };
        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        let credential_id = register_credential(
            app.database().pool(),
            &employee.id,
            &key.verifying_key().to_bytes(),
        )
        .await
        .expect("register credential");
        recorder
            .keys
            .lock()
            .unwrap()
            .insert(credential_id.clone(), key);

        Self {
            app,
            path,
            company: company.id,
            department: department.id,
            position: position.id,
            employee: employee.id,
            credential_id,
            recorder,
        }
    }

    async fn register_test_credential(&self, employee: &str) -> String {
        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        let credential_id = register_credential(
            self.app.database().pool(),
            employee,
            &key.verifying_key().to_bytes(),
        )
        .await
        .unwrap();
        self.recorder
            .keys
            .lock()
            .unwrap()
            .insert(credential_id.clone(), key);
        credential_id
    }

    /// Funcionário adicional executável no mesmo cargo.
    async fn add_employee(&self, name: &str) -> (String, String) {
        let employee = self
            .app
            .owner_create_employee(&self.position, name, None, None)
            .await
            .unwrap();
        self.app
            .owner_approve_agent_model(
                &employee.id,
                &self.company,
                &self.department,
                &self.position,
                MODEL,
                "aprovação em teste isolado",
            )
            .await
            .unwrap();
        let credential_id = self.register_test_credential(&employee.id).await;
        (employee.id, credential_id)
    }

    async fn propose(&self, employee: &str, category: MemoryCategory, content: &str) -> String {
        self.app
            .owner_propose_employee_memory(
                employee,
                NewMemoryCandidate::new(
                    category,
                    content,
                    MemorySourceKind::Owner,
                    "observacao:teste-memoria",
                ),
            )
            .await
            .expect("propor candidata")
    }

    async fn approve(&self, employee: &str, memory_id: &str) {
        self.app
            .owner_approve_employee_memory(employee, memory_id, None)
            .await
            .expect("aprovar candidata");
    }

    async fn approved_memory(
        &self,
        employee: &str,
        category: MemoryCategory,
        content: &str,
    ) -> String {
        let id = self.propose(employee, category, content).await;
        self.approve(employee, &id).await;
        id
    }

    /// Conversa do proprietário com uma mensagem de usuário e uma
    /// da assistente; devolve (sessão, id da mensagem do usuário).
    async fn chat_with_messages(&self) -> (String, String) {
        let session = self
            .app
            .owner_create_chat("Conversa de extração")
            .await
            .unwrap();
        let user_message = self
            .app
            .owner_append_chat_message(
                &session.id,
                "A funcionária prefere receber o relatório às segundas de manhã.",
            )
            .await
            .unwrap();
        crate::infra::chat::append_message(
            self.app.database().pool(),
            INSTALLATION,
            &session.id,
            "assistant",
            "Anotado: relatório às segundas de manhã.",
        )
        .await
        .unwrap();
        (session.id, user_message.id)
    }

    async fn events(
        &self,
        employee: &str,
    ) -> Vec<crate::infra::agent_audit_chain::AuditEventRecord> {
        self.app
            .owner_list_agent_audit_events(employee, None, None, None, 50)
            .await
            .expect("list audit events")
    }

    async fn assert_chain_valid(&self, employee: &str, credential_id: &str, expected: i64) {
        let verification = self
            .app
            .verify_agent_audit_history_with(employee, self.recorder.anchors.as_ref())
            .await
            .expect("verify history");
        assert!(
            verification.valid,
            "cadeia deve verificar: {verification:?}"
        );
        assert_eq!(verification.events, expected);
        let anchor = self.recorder.anchors.load(credential_id).expect("anchor");
        assert!(
            verify_stored_history(
                self.app.database().pool(),
                INSTALLATION,
                credential_id,
                anchor
            )
            .await
            .expect("verify stored history"),
            "verify_stored_history deve ser verde"
        );
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        cleanup_test_db(&self.path);
    }
}

/// Memória aprovada orienta a execução, entra no prompt como
/// aprendizado aprovado (não autorização) e a auditoria registra
/// id+versão+categoria sem o conteúdo aprendido.
#[tokio::test]
async fn memoria_aprovada_entra_no_prompt_e_na_auditoria_sem_conteudo() {
    let fixture = Fixture::new("aprovada-prompt").await;
    let memory_id = fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Preference,
            "O cliente prefere receber o relatório às segundas",
        )
        .await;

    let fake = FakeComplete::new(vec![stop_response("Relatório enviado.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Envie o relatório.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução com memória deve concluir");
    assert_eq!(run.answer, "Relatório enviado.");
    assert_eq!(run.memories.len(), 1);
    assert_eq!(run.memories[0].memory_id, memory_id);
    assert_eq!(run.memories[0].version, 1);
    assert_eq!(run.memories[0].category, "preference");
    assert!(!run.memories_truncated);
    assert_eq!(run.memories_total, 1);

    let system = fake.system_prompt();
    assert!(system.contains("aprendizados aprovados"), "{system}");
    assert!(system.contains("NÃO concedem"), "{system}");
    assert!(
        system.contains("O cliente prefere receber o relatório às segundas"),
        "{system}"
    );

    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "executed");

    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee' AND action = 'experimental_run' AND outcome = 'success'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(metadata.contains(&memory_id), "{metadata}");
    assert!(
        !metadata.contains("relatório às segundas"),
        "conteúdo da memória não pode vazar para a auditoria: {metadata}"
    );

    fixture
        .assert_chain_valid(&fixture.employee, &fixture.credential_id, 1)
        .await;
    fixture.cleanup().await;
}

/// Candidata, rejeitada, revogada e substituída nunca orientam a
/// execução: só a versão vigente aprovada entra no prompt.
#[tokio::test]
async fn candidata_rejeitada_revogada_e_substituida_nao_entram() {
    let fixture = Fixture::new("estados").await;
    // Candidata aguardando revisão.
    fixture
        .propose(
            &fixture.employee,
            MemoryCategory::Context,
            "aprendizado candidato secreto",
        )
        .await;
    // Rejeitada na revisão.
    let rejected = fixture
        .propose(
            &fixture.employee,
            MemoryCategory::Context,
            "aprendizado rejeitado secreto",
        )
        .await;
    fixture
        .app
        .owner_reject_employee_memory(&fixture.employee, &rejected, None)
        .await
        .unwrap();
    // Aprovada e depois revogada.
    let revoked = fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Context,
            "aprendizado revogado secreto",
        )
        .await;
    fixture
        .app
        .owner_revoke_employee_memory(&fixture.employee, &revoked, "procedimento mudou")
        .await
        .unwrap();
    // Vigente v1 corrigida pela v2 aprovada (v1 substituída).
    let v1 = fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Procedure,
            "procedimento antigo substituído",
        )
        .await;
    let v2 = fixture
        .app
        .owner_propose_employee_memory(
            &fixture.employee,
            NewMemoryCandidate::new(
                MemoryCategory::Procedure,
                "procedimento vigente corrigido",
                MemorySourceKind::Owner,
                "observacao:correcao",
            )
            .superseding(&v1),
        )
        .await
        .unwrap();
    fixture.approve(&fixture.employee, &v2).await;

    let fake = FakeComplete::new(vec![stop_response("Feito.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Execute o procedimento.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução deve concluir com a v2 vigente");
    assert_eq!(run.memories.len(), 1);
    assert_eq!(run.memories[0].memory_id, v2);
    assert_eq!(run.memories[0].version, 2);
    let system = fake.system_prompt();
    assert!(
        system.contains("procedimento vigente corrigido"),
        "{system}"
    );
    for forbidden in [
        "aprendizado candidato secreto",
        "aprendizado rejeitado secreto",
        "aprendizado revogado secreto",
        "procedimento antigo substituído",
    ] {
        assert!(
            !system.contains(forbidden),
            "memória não vigente não pode orientar: {forbidden}"
        );
    }
    fixture.cleanup().await;
}

/// Memória de outro funcionário e de outra empresa não vaza para
/// a execução.
#[tokio::test]
async fn memoria_de_outro_funcionario_e_empresa_nao_entra() {
    let fixture = Fixture::new("escopo").await;
    let (other_employee, _) = fixture.add_employee("Outro Funcionário").await;
    fixture
        .approved_memory(
            &other_employee,
            MemoryCategory::Client,
            "segredo do outro funcionário",
        )
        .await;

    let other_company = fixture
        .app
        .owner_create_company("Outra Empresa")
        .await
        .unwrap();
    let other_department = fixture
        .app
        .owner_create_department(&other_company.id, "DEPT-OUTRA", "Departamento Outra", None)
        .await
        .unwrap();
    let other_position = fixture
        .app
        .owner_create_position(&other_department.id, "Cargo Outra", 1, 500, None)
        .await
        .unwrap();
    let foreign = fixture
        .app
        .owner_create_employee(&other_position.id, "Funcionária Alheia", None, None)
        .await
        .unwrap();
    fixture
        .approved_memory(
            &foreign.id,
            MemoryCategory::Client,
            "segredo da outra empresa",
        )
        .await;

    let fake = FakeComplete::new(vec![stop_response("Ok.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa qualquer.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução sem memória própria deve concluir");
    assert!(run.memories.is_empty());
    assert_eq!(run.memories_total, 0);
    let system = fake.system_prompt();
    assert!(!system.contains("segredo do outro funcionário"), "{system}");
    assert!(!system.contains("segredo da outra empresa"), "{system}");
    assert!(
        !system.contains("Memória profissional aprovada"),
        "{system}"
    );
    fixture.cleanup().await;
}

/// Revogação durante a execução é detectada na revalidação: o
/// resultado é descartado e a recusa registrada.
#[tokio::test]
async fn revogacao_durante_execucao_descarta_o_resultado() {
    let fixture = Fixture::new("revogacao-meio").await;
    let memory_id = fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Context,
            "aprendizado instável",
        )
        .await;

    let pool = fixture.app.database().pool().clone();
    let hook_memory = memory_id.clone();
    let fake = FakeComplete::with_hook(
        vec![stop_response("não deve ser entregue")],
        Box::pin(async move {
            sqlx::query(
                "UPDATE employee_memory_entries \
                 SET status = 'revoked', revoked_by = ?, \
                     revoked_at = datetime('now'), revocation_reason = 'revogada em teste' \
                 WHERE id = ? AND status = 'approved'",
            )
            .bind(ACTOR)
            .bind(&hook_memory)
            .execute(&pool)
            .await
            .unwrap();
        }),
    );
    let denied = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Execute.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("revogação durante a execução deve descartar o resultado");
    match denied {
        TinaError::Unauthorized(message) => {
            assert!(message.contains("memória profissional"), "{message}");
        }
        other => panic!("esperado Unauthorized, obtido: {other:?}"),
    }
    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "denied");
    fixture
        .assert_chain_valid(&fixture.employee, &fixture.credential_id, 1)
        .await;
    fixture.cleanup().await;
}

/// Nova aprovação durante a execução também muda o conjunto
/// vigente e descarta o resultado.
#[tokio::test]
async fn aprovacao_durante_execucao_descarta_o_resultado() {
    let fixture = Fixture::new("aprovacao-meio").await;
    fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Context,
            "aprendizado inicial",
        )
        .await;
    let candidate = fixture
        .propose(
            &fixture.employee,
            MemoryCategory::Skill,
            "aprendizado aprovado no meio",
        )
        .await;

    let pool = fixture.app.database().pool().clone();
    let hook_candidate = candidate.clone();
    let fake = FakeComplete::with_hook(
        vec![stop_response("não deve ser entregue")],
        Box::pin(async move {
            sqlx::query(
                "UPDATE employee_memory_entries \
                 SET status = 'approved', reviewed_by = ?, reviewed_at = datetime('now') \
                 WHERE id = ? AND status = 'candidate'",
            )
            .bind(ACTOR)
            .bind(&hook_candidate)
            .execute(&pool)
            .await
            .unwrap();
        }),
    );
    let denied = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Execute.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("nova aprovação durante a execução deve descartar o resultado");
    assert!(matches!(denied, TinaError::Unauthorized(_)), "{denied:?}");
    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events[0].outcome, "denied");
    fixture.cleanup().await;
}

/// Truncamento por quantidade: 21 memórias vigentes exibem 20, o
/// resultado e a auditoria registram só as exibidas, com o total
/// correto.
#[tokio::test]
async fn truncamento_sinalizado_com_total_correto() {
    let fixture = Fixture::new("truncamento").await;
    let mut ids = Vec::new();
    for index in 1..=21 {
        let id = fixture
            .approved_memory(
                &fixture.employee,
                MemoryCategory::Context,
                &format!("aprendizado marcador {index:02}"),
            )
            .await;
        ids.push(id);
    }

    let fake = FakeComplete::new(vec![stop_response("Feito.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Execute.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução com 21 vigentes deve concluir");
    assert_eq!(run.memories_total, 21);
    assert!(run.memories_truncated, "truncamento deve ser sinalizado");
    assert_eq!(run.memories.len(), 20, "só as exibidas são registradas");
    // Ordem determinística: mais recentes primeiro; a primeira
    // registrada (marcador 01) é a cortada pelo teto.
    assert!(run.memories.iter().all(|memory| memory.memory_id != ids[0]));
    let system = fake.system_prompt();
    assert!(system.contains("marcador 21"), "{system}");
    assert!(!system.contains("marcador 01"), "{system}");
    assert!(system.contains("truncada"), "{system}");

    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee' AND action = 'experimental_run' AND outcome = 'success'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(
        metadata.contains("\"memories_truncated\":true"),
        "{metadata}"
    );
    assert!(metadata.contains("\"memories_total\":21"), "{metadata}");
    assert!(
        !metadata.contains(&ids[0]),
        "auditoria não pode afirmar aplicada a memória não exibida: {metadata}"
    );
    fixture.cleanup().await;
}

/// F-A (auditoria da PR #149): memória vigente única acima do
/// teto de caracteres por memória entra cortada no prompt e o
/// truncamento é sinalizado no resultado e na auditoria, mesmo
/// com total 1 e a única memória exibida.
#[tokio::test]
async fn truncamento_por_caracteres_sinalizado() {
    let fixture = Fixture::new("truncamento-caracteres").await;
    let memory_id = fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Procedure,
            &format!("aprendizado extenso {}", "x".repeat(1_500)),
        )
        .await;

    let fake = FakeComplete::new(vec![stop_response("Feito.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Execute.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução com memória longa deve concluir");
    assert_eq!(run.memories_total, 1);
    assert_eq!(run.memories.len(), 1);
    assert_eq!(run.memories[0].memory_id, memory_id);
    assert!(
        run.memories_truncated,
        "corte por caracteres deve ser sinalizado"
    );
    let system = fake.system_prompt();
    assert!(system.contains('…'), "{system}");
    assert!(system.contains("[memória truncada]"), "{system}");

    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee' AND action = 'experimental_run' AND outcome = 'success'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(
        metadata.contains("\"memories_truncated\":true"),
        "{metadata}"
    );
    assert!(metadata.contains("\"memories_total\":1"), "{metadata}");
    fixture.cleanup().await;
}

/// F-C (auditoria da PR #149): duplicata com ZWSP colado na
/// candidata extraída é ignorada contra a vigente limpa, e o
/// conteúdo gravado de um aprendizado novo sai sem invisíveis
/// (F-D).
#[tokio::test]
async fn extracao_duplicada_com_invisivel_colado_e_ignorada() {
    let fixture = Fixture::new("extracao-invisivel").await;
    fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Preference,
            "O cliente prefere segundas",
        )
        .await;
    let (session_id, _) = fixture.chat_with_messages().await;
    let response = json!({
        "learnings": [
            {"category": "preference", "content": "O cliente prefere segundas\u{200B}"},
            {"category": "context", "content": format!("Trabalha{} no turno da manhã", "\u{200B}".repeat(100))},
        ]
    })
    .to_string();
    let fake = FakeComplete::new(vec![stop_response(&response)]);
    let summary = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect("extração com invisíveis deve concluir");
    assert_eq!(summary.created, 1);
    assert_eq!(
        summary.skipped_duplicates, 1,
        "duplicata com ZWSP colado deve ser ignorada"
    );
    let pending = fixture
        .app
        .owner_list_pending_employee_memories(&fixture.employee)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        pending[0].content, "Trabalha no turno da manhã",
        "conteúdo gravado não pode carregar invisíveis"
    );
    fixture.cleanup().await;
}

/// F-C, lado existente: vigente registrada com invisível colado
/// (caminho manual do proprietário, sem limpeza) continua
/// deduplicando a candidata limpa da extração, porque a
/// normalização remove invisíveis dos dois lados.
#[tokio::test]
async fn extracao_duplicada_contra_vigente_com_invisivel() {
    let fixture = Fixture::new("extracao-vigente-invisivel").await;
    fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Preference,
            "O cliente prefere segun\u{200B}das",
        )
        .await;
    let (session_id, _) = fixture.chat_with_messages().await;
    let response = json!({
        "learnings": [
            {"category": "preference", "content": "O cliente prefere segundas"},
        ]
    })
    .to_string();
    let fake = FakeComplete::new(vec![stop_response(&response)]);
    let summary = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect("extração deve concluir");
    assert_eq!(summary.created, 0);
    assert_eq!(summary.skipped_duplicates, 1);
    assert!(fixture
        .app
        .owner_list_pending_employee_memories(&fixture.employee)
        .await
        .unwrap()
        .is_empty());
    fixture.cleanup().await;
}

/// R-1 (#150), sonda R6 ponta a ponta: duplicata com seletores
/// de variação colados (U+FE0F repetido, U+E0100) é ignorada
/// contra a vigente limpa, o aprendizado novo é gravado sem os
/// seletores colados e o VS16 legítimo após emoji sobrevive à
/// limpeza da extração.
#[tokio::test]
async fn extracao_duplicada_com_seletor_de_variacao_e_ignorada() {
    let fixture = Fixture::new("extracao-seletor-variacao").await;
    fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Preference,
            "O cliente prefere segundas",
        )
        .await;
    let (session_id, _) = fixture.chat_with_messages().await;
    let response = json!({
        "learnings": [
            {"category": "preference", "content": "O cliente prefere segundas\u{FE0F}\u{FE0F}\u{E0100}"},
            {"category": "context", "content": "Trabalha no turno da manhã\u{FE0F}"},
            {"category": "context", "content": "Reunião \u{2764}\u{FE0F} às segundas"},
        ]
    })
    .to_string();
    let fake = FakeComplete::new(vec![stop_response(&response)]);
    let summary = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect("extração com seletores deve concluir");
    assert_eq!(summary.created, 2);
    assert_eq!(
        summary.skipped_duplicates, 1,
        "duplicata com seletor colado deve ser ignorada"
    );
    let pending = fixture
        .app
        .owner_list_pending_employee_memories(&fixture.employee)
        .await
        .unwrap();
    assert_eq!(pending.len(), 2);
    assert!(
        pending
            .iter()
            .any(|entry| entry.content == "Trabalha no turno da manhã"),
        "seletor colado não pode chegar à fila de revisão: {pending:?}"
    );
    assert!(
        pending
            .iter()
            .any(|entry| entry.content == "Reunião \u{2764}\u{FE0F} às segundas"),
        "VS16 legítimo após emoji deve sobreviver à limpeza: {pending:?}"
    );
    fixture.cleanup().await;
}

/// R-1 (#150), lado existente: vigente manual com VS16 legítimo
/// (gravada como digitada, sem limpeza) deduplica a candidata
/// extraída sem o seletor — na chave de dedupe, "❤️" e "❤" são
/// o mesmo aprendizado.
#[tokio::test]
async fn extracao_duplicada_contra_vigente_com_vs16() {
    let fixture = Fixture::new("extracao-vigente-vs16").await;
    fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Context,
            "Reunião \u{2764}\u{FE0F} às segundas",
        )
        .await;
    let (session_id, _) = fixture.chat_with_messages().await;
    let response = json!({
        "learnings": [
            {"category": "context", "content": "Reunião \u{2764} às segundas"},
        ]
    })
    .to_string();
    let fake = FakeComplete::new(vec![stop_response(&response)]);
    let summary = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect("extração deve concluir");
    assert_eq!(summary.created, 0);
    assert_eq!(summary.skipped_duplicates, 1);
    fixture.cleanup().await;
}

/// Sem memória vigente, nenhum bloco é injetado e o comportamento
/// atual não muda.
#[tokio::test]
async fn sem_memoria_vigente_prompt_nao_muda() {
    let fixture = Fixture::new("sem-memoria").await;
    let fake = FakeComplete::new(vec![stop_response("Ok.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução sem memória deve concluir");
    assert!(run.memories.is_empty());
    assert!(!run.memories_truncated);
    assert_eq!(run.memories_total, 0);
    let system = fake.system_prompt();
    assert!(
        !system.contains("Memória profissional aprovada"),
        "{system}"
    );
    fixture.cleanup().await;
}

/// Memória persistida ilegível (categoria desconhecida) recusa a
/// execução antes da inferência, de forma fail-closed.
#[tokio::test]
async fn memoria_ilegivel_recusa_antes_da_inferencia() {
    let fixture = Fixture::new("ilegivel").await;
    let memory_id = fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Context,
            "aprendizado que ficará ilegível",
        )
        .await;
    // Simula persistência legada/corrompida anterior às guardas
    // atuais: no banco descartável, remove o trigger de
    // imutabilidade e grava uma categoria fora do CHECK, como um
    // banco antigo ou adulterado poderia conter. A leitura de
    // execução precisa ser fail-closed mesmo assim.
    let pool = fixture.app.database().pool();
    sqlx::query("DROP TRIGGER IF EXISTS employee_memory_immutable_fields")
        .execute(pool)
        .await
        .unwrap();
    // PRAGMA é por conexão: a adulteração roda numa única conexão.
    let mut conn = pool.acquire().await.unwrap();
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("UPDATE employee_memory_entries SET category = 'categoria-ilegivel' WHERE id = ?")
        .bind(&memory_id)
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("PRAGMA ignore_check_constraints = OFF")
        .execute(&mut *conn)
        .await
        .unwrap();
    drop(conn);

    let fake = FakeComplete::new(vec![stop_response("não deveria executar")]);
    let denied = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Execute.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("memória ilegível deve recusar a execução");
    match denied {
        TinaError::PermissionDenied(message) => {
            assert!(message.contains("ilegível"), "{message}");
        }
        other => panic!("esperado PermissionDenied, obtido: {other:?}"),
    }
    assert_eq!(fake.calls(), 0, "o modelo não pode ser chamado");
    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "denied");
    fixture
        .assert_chain_valid(&fixture.employee, &fixture.credential_id, 1)
        .await;
    fixture.cleanup().await;
}

/// Extração com JSON válido cria candidatas com proveniência
/// `chat`, aguardando revisão; a auditoria registra contagens e
/// sessão sem conteúdo.
#[tokio::test]
async fn extracao_cria_candidatas_com_proveniencia_chat() {
    let fixture = Fixture::new("extracao-ok").await;
    let (session_id, user_message_id) = fixture.chat_with_messages().await;
    let response = json!({
        "learnings": [
            {
                "category": "preference",
                "content": "Prefere receber o relatório às segundas de manhã",
                "message_ids": [user_message_id],
            },
            {
                "category": "procedure",
                "content": "Conferir o relatório antes do envio de segunda",
            },
        ]
    })
    .to_string();
    let fake = FakeComplete::new(vec![stop_response(&response)]);
    let summary = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect("extração válida deve concluir");
    assert_eq!(summary.created, 2);
    assert_eq!(summary.skipped_duplicates, 0);
    assert_eq!(summary.created_ids.len(), 2);

    // O payload carrega o modelo do chat e a transcrição com ids.
    assert_eq!(fake.payloads.lock().unwrap()[0]["model"], MODEL);
    assert!(fake.user_prompt().contains("Funcionária com Memória"));
    assert!(fake.user_prompt().contains(&user_message_id));

    let pending = fixture
        .app
        .owner_list_pending_employee_memories(&fixture.employee)
        .await
        .unwrap();
    assert_eq!(pending.len(), 2);
    for entry in &pending {
        assert_eq!(entry.source_kind, MemorySourceKind::Chat);
        assert_eq!(entry.source_ref, format!("chat:{session_id}"));
        assert_eq!(entry.created_by, ACTOR);
    }
    assert!(pending.iter().any(|entry| entry
        .source_context
        .as_deref()
        .is_some_and(|context| context.contains(&user_message_id))));

    // Candidata não é instrução: a memória vigente segue vazia.
    assert!(fixture
        .app
        .owner_list_employee_memories(&fixture.employee)
        .await
        .unwrap()
        .is_empty());

    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee_memory' AND action = 'memory_extract_chat' AND outcome = 'success'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(metadata.contains(&session_id), "{metadata}");
    assert!(metadata.contains("\"created\":2"), "{metadata}");
    assert!(
        !metadata.contains("relatório às segundas"),
        "auditoria da extração não pode conter conteúdo: {metadata}"
    );
    fixture.cleanup().await;
}

/// Aprendizado já existente (candidata ou vigente) é ignorado por
/// duplicidade normalizada, sem abortar o lote.
#[tokio::test]
async fn extracao_duplicada_e_ignorada() {
    let fixture = Fixture::new("extracao-duplicada").await;
    fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Preference,
            "O cliente prefere segundas",
        )
        .await;
    let (session_id, _) = fixture.chat_with_messages().await;
    let response = json!({
        "learnings": [
            {"category": "preference", "content": "  o cliente   prefere SEGUNDAS "},
            {"category": "context", "content": "Trabalha no turno da manhã"},
            {"category": "context", "content": "trabalha no turno da manhã"},
        ]
    })
    .to_string();
    let fake = FakeComplete::new(vec![stop_response(&response)]);
    let summary = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect("extração com duplicadas deve concluir");
    assert_eq!(summary.created, 1);
    assert_eq!(summary.skipped_duplicates, 2);
    let pending = fixture
        .app
        .owner_list_pending_employee_memories(&fixture.employee)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].content, "Trabalha no turno da manhã");
    fixture.cleanup().await;
}

/// JSON inválido ou fora do formato: erro e nenhuma candidata
/// gravada (transacional por extração).
#[tokio::test]
async fn extracao_json_invalido_nao_grava_nada() {
    let fixture = Fixture::new("extracao-invalida").await;
    let (session_id, _) = fixture.chat_with_messages().await;
    for invalid in [
        "Desculpe, não consegui extrair nada.",
        r#"{"learnings":[{"category":"segredo","content":"x"}]}"#,
        r#"{"learnings":[{"category":"context","content":"válido"},{"category":"context","content":"x","message_ids":["mensagem-inventada"]}]}"#,
    ] {
        let fake = FakeComplete::new(vec![stop_response(invalid)]);
        let denied = fixture
            .app
            .extract_employee_memory_from_chat_with(
                &fixture.employee,
                &session_id,
                complete_closure(fake.clone()),
            )
            .await
            .expect_err("resposta fora do formato deve ser recusada");
        assert!(matches!(denied, TinaError::Inference(_)), "{denied:?}");
        assert!(fixture
            .app
            .owner_list_pending_employee_memories(&fixture.employee)
            .await
            .unwrap()
            .is_empty());
    }
    let extract_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'employee_memory' AND action = 'memory_extract_chat'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert_eq!(
        extract_events, 0,
        "extração recusada não grava evento de sucesso"
    );
    fixture.cleanup().await;
}

/// Teto de 5 aprendizados por extração: seis é resposta fora do
/// formato e nada é gravado.
#[tokio::test]
async fn extracao_respeita_teto_de_cinco() {
    let fixture = Fixture::new("extracao-teto").await;
    let (session_id, _) = fixture.chat_with_messages().await;
    let learnings: Vec<Value> = (1..=6)
        .map(|index| json!({"category": "context", "content": format!("aprendizado {index}")}))
        .collect();
    let response = json!({"learnings": learnings}).to_string();
    let fake = FakeComplete::new(vec![stop_response(&response)]);
    let denied = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("seis aprendizados excedem o teto");
    assert!(matches!(denied, TinaError::Inference(_)), "{denied:?}");
    assert!(fixture
        .app
        .owner_list_pending_employee_memories(&fixture.employee)
        .await
        .unwrap()
        .is_empty());
    fixture.cleanup().await;
}

/// Sessão de outra instalação: erro genérico, modelo nem é
/// chamado e nada é gravado.
#[tokio::test]
async fn extracao_sessao_de_outra_instalacao_recusa() {
    let fixture = Fixture::new("extracao-escopo").await;
    let foreign_session = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO installations(id, name, root_path, version, owner_uuid) VALUES ('outra-instalacao', 'Outra Instalação', '/tmp/tina-outra-instalacao', '1', 'owner-outro')")
        .execute(fixture.app.database().pool())
        .await
        .unwrap();
    sqlx::query("INSERT INTO chat_sessions(id, installation_id, title) VALUES (?, 'outra-instalacao', 'Conversa alheia')")
        .bind(&foreign_session)
        .execute(fixture.app.database().pool())
        .await
        .unwrap();

    let fake = FakeComplete::new(vec![stop_response(r#"{"learnings":[]}"#)]);
    let denied = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &foreign_session,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("sessão de outra instalação deve ser recusada");
    assert!(matches!(denied, TinaError::Validation(_)), "{denied:?}");
    assert_eq!(fake.calls(), 0, "o modelo não pode ser chamado");
    assert!(fixture
        .app
        .owner_list_pending_employee_memories(&fixture.employee)
        .await
        .unwrap()
        .is_empty());
    fixture.cleanup().await;
}

/// Sessão bloqueada: a extração é negada e a tentativa fica
/// registrada na trilha de auditoria.
#[tokio::test]
async fn extracao_sessao_bloqueada_registra_negacao() {
    let fixture = Fixture::new("extracao-bloqueada").await;
    let (session_id, _) = fixture.chat_with_messages().await;
    fixture.app.lock_owner().unwrap();

    let fake = FakeComplete::new(vec![stop_response(r#"{"learnings":[]}"#)]);
    let denied = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("sessão bloqueada deve negar a extração");
    assert!(matches!(denied, TinaError::Unauthorized(_)), "{denied:?}");
    assert_eq!(fake.calls(), 0, "o modelo não pode ser chamado");

    let denied_records: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'employee_memory' AND action = 'memory_extract_chat' \
           AND outcome = 'denied'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(
        denied_records >= 1,
        "tentativa bloqueada deve ser registrada"
    );
    fixture.app.unlock_owner_for_test().unwrap();
    fixture.cleanup().await;
}

/// Funcionário inativo não recebe extração (F5), antes de qualquer
/// inferência.
#[tokio::test]
async fn extracao_funcionario_inativo_recusa() {
    let fixture = Fixture::new("extracao-inativo").await;
    let (session_id, _) = fixture.chat_with_messages().await;
    fixture
        .app
        .owner_deactivate_employee(&fixture.employee)
        .await
        .unwrap();

    let fake = FakeComplete::new(vec![stop_response(r#"{"learnings":[]}"#)]);
    let denied = fixture
        .app
        .extract_employee_memory_from_chat_with(
            &fixture.employee,
            &session_id,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("funcionário inativo não recebe extração");
    match denied {
        TinaError::Validation(message) => assert!(message.contains("inativo"), "{message}"),
        other => panic!("esperado Validation, obtido: {other:?}"),
    }
    assert_eq!(fake.calls(), 0, "o modelo não pode ser chamado");
    fixture.cleanup().await;
}

/// F4: correção (supersessão) não pode trocar a categoria da
/// memória; correção na mesma categoria continua válida.
#[tokio::test]
async fn correcao_nao_troca_categoria() {
    let fixture = Fixture::new("f4-categoria").await;
    let v1 = fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Context,
            "contexto original",
        )
        .await;

    let denied = fixture
        .app
        .owner_propose_employee_memory(
            &fixture.employee,
            NewMemoryCandidate::new(
                MemoryCategory::Skill,
                "correção trocando a categoria",
                MemorySourceKind::Owner,
                "observacao:correcao",
            )
            .superseding(&v1),
        )
        .await
        .expect_err("correção com outra categoria deve ser recusada");
    match denied {
        TinaError::Validation(message) => {
            assert!(message.contains("categoria"), "{message}");
        }
        other => panic!("esperado Validation, obtido: {other:?}"),
    }

    let v2 = fixture
        .app
        .owner_propose_employee_memory(
            &fixture.employee,
            NewMemoryCandidate::new(
                MemoryCategory::Context,
                "contexto corrigido",
                MemorySourceKind::Owner,
                "observacao:correcao",
            )
            .superseding(&v1),
        )
        .await
        .expect("correção na mesma categoria deve ser aceita");
    fixture.approve(&fixture.employee, &v2).await;
    let current = fixture
        .app
        .owner_list_employee_memories(&fixture.employee)
        .await
        .unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].category, MemoryCategory::Context);
    fixture.cleanup().await;
}

/// F5: funcionário inativo não recebe proposta nova nem aprovação
/// de candidata; rejeição e revogação continuam permitidas.
#[tokio::test]
async fn funcionario_inativo_sem_proposta_nem_aprovacao() {
    let fixture = Fixture::new("f5-inativo").await;
    let approved = fixture
        .approved_memory(
            &fixture.employee,
            MemoryCategory::Context,
            "memória vigente antes da inativação",
        )
        .await;
    let candidate = fixture
        .propose(
            &fixture.employee,
            MemoryCategory::Context,
            "candidata antes da inativação",
        )
        .await;

    fixture
        .app
        .owner_deactivate_employee(&fixture.employee)
        .await
        .unwrap();

    let propose_denied = fixture
        .app
        .owner_propose_employee_memory(
            &fixture.employee,
            NewMemoryCandidate::new(
                MemoryCategory::Context,
                "proposta para inativo",
                MemorySourceKind::Owner,
                "observacao:teste",
            ),
        )
        .await
        .expect_err("inativo não recebe proposta nova");
    assert!(
        matches!(propose_denied, TinaError::Validation(_)),
        "{propose_denied:?}"
    );

    let approve_denied = fixture
        .app
        .owner_approve_employee_memory(&fixture.employee, &candidate, None)
        .await
        .expect_err("inativo não tem candidata aprovada");
    assert!(
        matches!(approve_denied, TinaError::Validation(_)),
        "{approve_denied:?}"
    );
    // A candidata permanece aguardando revisão.
    assert_eq!(
        fixture
            .app
            .owner_list_pending_employee_memories(&fixture.employee)
            .await
            .unwrap()
            .len(),
        1
    );

    // Limpeza e segurança continuam: rejeitar e revogar funcionam.
    fixture
        .app
        .owner_reject_employee_memory(&fixture.employee, &candidate, None)
        .await
        .expect("rejeição continua permitida para inativo");
    fixture
        .app
        .owner_revoke_employee_memory(&fixture.employee, &approved, "funcionário inativado")
        .await
        .expect("revogação continua permitida para inativo");

    // Reativado, o funcionário volta a receber propostas.
    fixture
        .app
        .owner_reactivate_employee(&fixture.employee)
        .await
        .unwrap();
    fixture
        .propose(
            &fixture.employee,
            MemoryCategory::Context,
            "proposta após reativação",
        )
        .await;
    fixture.cleanup().await;
}
