//! Testes ponta a ponta da ligação entre a biblioteca de
//! habilidades (#39), os perfis de modelo aprovados (#22) e o
//! executor real (`run_employee_with` via gateway auditado).
//!
//! Cobrem os critérios da #39 aplicáveis à execução: reutilização
//! da mesma habilidade publicada por dois funcionários; versão
//! candidata (draft/validated) fora da execução; versão retirada
//! bloqueia o uso; ferramenta revogada impede a execução mesmo com
//! habilidade aprovada; escopo cruzado (outra empresa) não vaza;
//! revalidação detecta retirada, desvinculo e revogação durante a
//! execução; a auditoria registra ids+versões sem o conteúdo do
//! procedimento. E o critério da #22: sem perfil NVIDIA aprovado a
//! execução é recusada com registro, e o modelo executado é sempre
//! o do perfil aprovado (o agente não troca modelo por conta
//! própria).
//!
//! Bancos descartáveis, chave de teste e âncora em memória; a
//! inferência é roteirizada e pode mutar o banco no meio da
//! execução para provar a revalidação. O restante do caminho
//! (perfil, gateway, ferramentas, escopos, cadeia) é o de produção.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use crate::error::{Result, TinaError};
use crate::infra::agent_audit_chain::{
    record_event, verify_stored_history, AnchorStore, AuditEventInput, MemoryAnchorStore,
    SignedAuditEvent,
};
use crate::infra::agent_credentials::register_credential;
use crate::infra::agent_execution::AuditEventRecorder;

const ACTOR: &str = "owner-skills-test";
const INSTALLATION: &str = "skills-install";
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
/// revalidação de habilidades e ferramentas).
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
        let path = std::env::temp_dir().join(format!("tina-skills-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app
            .owner_create_company("Empresa Habilidades")
            .await
            .unwrap();
        let department = app
            .owner_create_department(&company.id, "DEPT-SK", "Departamento Habilidades", None)
            .await
            .unwrap();
        let position = app
            .owner_create_position(&department.id, "Cargo Habilidades", 2, 500, None)
            .await
            .unwrap();
        let employee = app
            .owner_create_employee(&position.id, "Funcionária Habilidosa", None, None)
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

    /// Cria funcionário adicional executável (perfil + credencial)
    /// no mesmo cargo, para o teste de reutilização.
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

    /// Registra credencial de assinatura com chave própria (a chave
    /// pública é única por credencial) e a torna conhecida do
    /// registrador de teste.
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

    /// Cria habilidade com uma versão e a publica pelo caminho do
    /// proprietário (draft → validação aprovada → published, gate
    /// da migration 038).
    async fn publish_skill(&self, company: &str, name: &str, manifest: &str) -> (String, i64) {
        let skill_id = self
            .app
            .owner_create_skill(company, name, "Objetivo de teste")
            .await
            .unwrap();
        let version = self
            .app
            .owner_create_skill_version(&skill_id, manifest)
            .await
            .unwrap();
        let run = self
            .app
            .owner_validate_skill_version(&skill_id, version)
            .await
            .unwrap();
        assert_eq!(run.result, "pass", "validação do fixture: {:?}", run.checks);
        self.app
            .owner_transition_skill_version(&skill_id, version, "published")
            .await
            .unwrap();
        (skill_id, version)
    }

    /// Publica habilidade com manifesto bruto via SQL direto,
    /// simulando manifesto legado que a validação de escrita de
    /// hoje recusaria (a leitura de execução precisa ser
    /// fail-closed mesmo assim).
    async fn publish_raw_skill(&self, name: &str, manifest: &str) -> (String, i64) {
        let skill_id = self
            .app
            .owner_create_skill(&self.company, name, "Objetivo de teste")
            .await
            .unwrap();
        let pool = self.app.database().pool();
        sqlx::query(
            "INSERT INTO skill_versions (skill_id, version, manifest, status) \
             VALUES (?, 1, ?, 'draft')",
        )
        .bind(&skill_id)
        .bind(manifest)
        .execute(pool)
        .await
        .unwrap();
        // Evidência legada: desde a 038 o banco exige rodada `pass`
        // vigente para validar/publicar por SQL. A rodada semeada
        // simula a publicação anterior à validação atual — o que
        // este fixture exercita é a leitura de execução
        // fail-closed sobre o manifesto bruto, não o gate.
        sqlx::query(
            "INSERT INTO skill_validation_runs \
             (id, installation_id, company_id, skill_id, version, content_digest, result, checks_json, validator_id) \
             VALUES (?, ?, ?, ?, 1, ?, 'pass', '[]', 'teste-legado')",
        )
        .bind(format!("rodada-legada-{skill_id}"))
        .bind(INSTALLATION)
        .bind(&self.company)
        .bind(&skill_id)
        .bind("a".repeat(64))
        .execute(pool)
        .await
        .unwrap();
        for status in ["validated", "published"] {
            sqlx::query("UPDATE skill_versions SET status = ? WHERE skill_id = ? AND version = 1")
                .bind(status)
                .bind(&skill_id)
                .execute(pool)
                .await
                .unwrap();
        }
        (skill_id, 1)
    }

    async fn assign(&self, employee: &str, skill_id: &str, version: i64) {
        self.app
            .owner_assign_employee_skill(employee, skill_id, version, "treinamento em teste")
            .await
            .expect("assign skill");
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

/// Habilidade publicada orienta a execução, entra no prompt como
/// orientação (não autorização) e a auditoria registra id+versão
/// sem o conteúdo do procedimento.
#[tokio::test]
async fn habilidade_publicada_orienta_e_e_registrada_na_auditoria() {
    let fixture = Fixture::new("orienta").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Atendimento padronizado",
            r#"{"steps":["cumprimentar o cliente","registrar o pedido"]}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;

    let fake = FakeComplete::new(vec![stop_response("Atendimento concluído.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Atenda o cliente.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução com habilidade deve concluir");
    assert_eq!(run.answer, "Atendimento concluído.");
    assert_eq!(run.model, MODEL);
    assert_eq!(run.skills.len(), 1);
    assert_eq!(run.skills[0].skill_id, skill_id);
    assert_eq!(run.skills[0].version, version);

    let system = fake.system_prompt();
    assert!(system.contains("Atendimento padronizado"), "{system}");
    assert!(system.contains("1. cumprimentar o cliente"), "{system}");
    assert!(
        system.contains("NÃO concedem"),
        "orientação deve declarar que não concede permissões: {system}"
    );
    // O modelo executado é o do perfil aprovado (#22): o payload
    // carrega o modelo aprovado, nunca um escolhido pelo agente.
    assert_eq!(fake.payloads.lock().unwrap()[0]["model"], MODEL);

    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "executed");

    // Trilha organizacional: ids+versões, sem o texto do procedimento.
    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee' AND action = 'experimental_run' AND outcome = 'success'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(metadata.contains(&skill_id), "{metadata}");
    assert!(
        !metadata.contains("cumprimentar o cliente"),
        "procedimento não pode vazar para a auditoria: {metadata}"
    );

    fixture
        .assert_chain_valid(&fixture.employee, &fixture.credential_id, 1)
        .await;
    fixture.cleanup().await;
}

/// Versão candidata (draft/validated) não entra na execução e não
/// pode ser vinculada.
#[tokio::test]
async fn versao_candidata_nao_entra_na_execucao() {
    let fixture = Fixture::new("candidata").await;
    let (skill_id, v1) = fixture
        .publish_skill(
            &fixture.company,
            "Procedimento versionado",
            r#"{"steps":["passo da versão um"]}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, v1).await;

    // v2 nasce draft e avança só até validated (candidata).
    let v2 = fixture
        .app
        .owner_create_skill_version(&skill_id, r#"{"steps":["passo candidato secreto"]}"#)
        .await
        .unwrap();
    let run = fixture
        .app
        .owner_validate_skill_version(&skill_id, v2)
        .await
        .unwrap();
    assert_eq!(run.result, "pass");
    assert_eq!(run.status_after, "validated");

    // Vincular candidata é recusado na camada de uso.
    let assign_candidate = fixture
        .app
        .owner_assign_employee_skill(&fixture.employee, &skill_id, v2, "tentativa candidata")
        .await;
    assert!(
        assign_candidate.is_err(),
        "candidata não pode ser vinculada"
    );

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
        .expect("execução deve concluir com a v1");
    assert_eq!(run.skills.len(), 1);
    assert_eq!(run.skills[0].version, v1);
    let system = fake.system_prompt();
    assert!(system.contains("passo da versão um"), "{system}");
    assert!(
        !system.contains("passo candidato secreto"),
        "candidata não pode orientar a execução: {system}"
    );
    fixture.cleanup().await;
}

/// Versão retirada antes da execução bloqueia o uso da habilidade:
/// a execução segue sem aquela orientação.
#[tokio::test]
async fn versao_retirada_bloqueia_o_uso() {
    let fixture = Fixture::new("retirada").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Procedimento antigo",
            r#"{"steps":["passo descontinuado"]}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;
    fixture
        .app
        .owner_transition_skill_version(&skill_id, version, "retired")
        .await
        .unwrap();

    let fake = FakeComplete::new(vec![stop_response("Sem habilidade.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Tarefa qualquer.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("execução sem a habilidade retirada deve concluir");
    assert!(run.skills.is_empty());
    assert!(
        !fake.system_prompt().contains("passo descontinuado"),
        "versão retirada não pode orientar"
    );
    fixture.cleanup().await;
}

/// Retirada da versão durante a execução é detectada na
/// revalidação: o resultado é descartado e a recusa registrada.
#[tokio::test]
async fn retirada_durante_execucao_recusa_a_entrega() {
    let fixture = Fixture::new("retirada-meio").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Procedimento instável",
            r#"{"steps":["passo instável"]}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;

    let pool = fixture.app.database().pool().clone();
    let hook_skill = skill_id.clone();
    let fake = FakeComplete::with_hook(
        vec![stop_response("não deve ser entregue")],
        Box::pin(async move {
            sqlx::query(
                "UPDATE skill_versions SET status = 'retired' WHERE skill_id = ? AND version = ?",
            )
            .bind(&hook_skill)
            .bind(version)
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
        .expect_err("retirada durante a execução deve recusar a entrega");
    match denied {
        TinaError::Unauthorized(message) => {
            assert!(message.contains("habilidades"), "{message}");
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

/// Desvínculo durante a execução também é detectado na revalidação.
#[tokio::test]
async fn desvinculo_durante_execucao_recusa_a_entrega() {
    let fixture = Fixture::new("desvinculo-meio").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Procedimento removível",
            r#"{"steps":["passo removível"]}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;

    let pool = fixture.app.database().pool().clone();
    let hook_employee = fixture.employee.clone();
    let hook_skill = skill_id.clone();
    let fake = FakeComplete::with_hook(
        vec![stop_response("não deve ser entregue")],
        Box::pin(async move {
            sqlx::query("DELETE FROM skill_assignments WHERE employee_id = ? AND skill_id = ?")
                .bind(&hook_employee)
                .bind(&hook_skill)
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
        .expect_err("desvínculo durante a execução deve recusar a entrega");
    assert!(matches!(denied, TinaError::Unauthorized(_)), "{denied:?}");
    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events[0].outcome, "denied");
    fixture.cleanup().await;
}

/// Ferramenta requerida sem concessão impede a execução mesmo com
/// habilidade aprovada: o modelo nem é chamado e a recusa é
/// registrada pelo gateway.
#[tokio::test]
async fn ferramenta_requerida_sem_concessao_impede_execucao() {
    let fixture = Fixture::new("ferramenta-negada").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Consulta de cargos",
            r#"{"steps":["consultar cargos"],"required_tools":["list_positions"]}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;

    let fake = FakeComplete::new(vec![stop_response("não deveria executar")]);
    let denied = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Consulte os cargos.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("sem concessão da ferramenta requerida a execução deve ser recusada");
    match denied {
        TinaError::PermissionDenied(message) => {
            assert!(message.contains("list_positions"), "{message}");
            assert!(message.contains("Consulta de cargos"), "{message}");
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

/// Com a concessão vigente a habilidade executa; revogar a
/// ferramenta durante a execução bloqueia a entrega.
#[tokio::test]
async fn ferramenta_concedida_executa_e_revogacao_bloqueia() {
    let fixture = Fixture::new("ferramenta-revogada").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Consulta de cargos",
            r#"{"steps":["consultar cargos"],"required_tools":["list_positions"]}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;
    fixture
        .app
        .owner_change_tool_access(&fixture.employee, "assign_tool", "list_positions")
        .await
        .unwrap();

    let fake = FakeComplete::new(vec![stop_response("Cargos consultados.")]);
    let run = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Consulte os cargos.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect("com concessão a execução deve concluir");
    assert_eq!(run.skills.len(), 1);

    // Revogação no meio da execução: a revalidação recusa a entrega.
    let pool = fixture.app.database().pool().clone();
    let hook_employee = fixture.employee.clone();
    let fake = FakeComplete::with_hook(
        vec![stop_response("não deve ser entregue")],
        Box::pin(async move {
            sqlx::query(
                "DELETE FROM employee_tool_grants WHERE employee_id = ? AND tool_key = 'list_positions'",
            )
            .bind(&hook_employee)
            .execute(&pool)
            .await
            .unwrap();
        }),
    );
    let denied = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Consulte de novo.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("revogação durante a execução deve bloquear a entrega");
    assert!(
        matches!(denied, TinaError::PermissionDenied(_)),
        "{denied:?}"
    );
    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events.len(), 2);
    assert!(events.iter().any(|event| event.outcome == "denied"));
    fixture
        .assert_chain_valid(&fixture.employee, &fixture.credential_id, 2)
        .await;
    fixture.cleanup().await;
}

/// A mesma habilidade publicada é reutilizada por dois funcionários
/// em tarefas diferentes, sem copiar conteúdo.
#[tokio::test]
async fn mesma_habilidade_reutilizada_por_dois_funcionarios() {
    let fixture = Fixture::new("reutilizacao").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Atendimento padronizado",
            r#"{"steps":["cumprimentar","registrar"]}"#,
        )
        .await;
    let (second, second_credential) = fixture.add_employee("Segundo Funcionário").await;
    fixture.assign(&fixture.employee, &skill_id, version).await;
    fixture.assign(&second, &skill_id, version).await;

    for (employee, task) in [
        (fixture.employee.as_str(), "Atenda o cliente A."),
        (second.as_str(), "Atenda o cliente B."),
    ] {
        let fake = FakeComplete::new(vec![stop_response("Atendido.")]);
        let run = fixture
            .app
            .run_employee_with(
                employee,
                task,
                &fixture.recorder,
                complete_closure(fake.clone()),
            )
            .await
            .expect("ambos reutilizam a habilidade");
        assert_eq!(run.skills.len(), 1);
        assert_eq!(run.skills[0].skill_id, skill_id);
        assert_eq!(run.skills[0].version, version);
        assert!(fake.system_prompt().contains("1. cumprimentar"));
    }
    fixture
        .assert_chain_valid(&fixture.employee, &fixture.credential_id, 1)
        .await;
    fixture
        .assert_chain_valid(&second, &second_credential, 1)
        .await;
    fixture.cleanup().await;
}

/// Escopo cruzado não vaza: habilidade de outra empresa não pode
/// ser vinculada nem lida pela execução do funcionário.
#[tokio::test]
async fn escopo_cruzado_nao_vaza() {
    let fixture = Fixture::new("escopo-cruzado").await;
    let other_company = fixture
        .app
        .owner_create_company("Outra Empresa")
        .await
        .unwrap();
    let (foreign_skill, foreign_version) = fixture
        .publish_skill(
            &other_company.id,
            "Procedimento alheio",
            r#"{"steps":["passo alheio"]}"#,
        )
        .await;

    // A camada de uso recusa o vínculo cross-company.
    let cross = fixture
        .app
        .owner_assign_employee_skill(
            &fixture.employee,
            &foreign_skill,
            foreign_version,
            "tentativa cross-company",
        )
        .await;
    assert!(cross.is_err(), "vínculo cross-company deve ser recusado");

    // E o guard do banco recusa a escrita direta.
    let direct = sqlx::query(
        "INSERT INTO skill_assignments (employee_id, skill_id, version, origin, justification) \
         VALUES (?,?,?,'training','direto')",
    )
    .bind(&fixture.employee)
    .bind(&foreign_skill)
    .bind(foreign_version)
    .execute(fixture.app.database().pool())
    .await;
    assert!(direct.is_err(), "guard do banco deve recusar cross-company");

    // A execução não enxerga a habilidade alheia.
    let active = crate::infra::skills::active_skills_for_employee(
        fixture.app.database().pool(),
        INSTALLATION,
        &fixture.employee,
    )
    .await
    .unwrap();
    assert!(active.is_empty());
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
        .unwrap();
    assert!(run.skills.is_empty());
    assert!(!fake.system_prompt().contains("passo alheio"));
    fixture.cleanup().await;
}

/// Critério da #22: sem perfil NVIDIA aprovado a execução é
/// recusada antes do trabalho, com a recusa registrada (evento
/// assinado quando há credencial), e nenhum modelo legado é usado.
#[tokio::test]
async fn sem_perfil_aprovado_execucao_e_recusada_com_registro() {
    let fixture = Fixture::new("sem-perfil").await;
    let employee = fixture
        .app
        .owner_create_employee(&fixture.position, "Sem Perfil", None, None)
        .await
        .unwrap();
    let credential_id = fixture.register_test_credential(&employee.id).await;

    let fake = FakeComplete::new(vec![stop_response("não deveria executar")]);
    let denied = fixture
        .app
        .run_employee_with(
            &employee.id,
            "Tarefa sem perfil.",
            &fixture.recorder,
            complete_closure(fake.clone()),
        )
        .await
        .expect_err("sem perfil aprovado não executa");
    match denied {
        TinaError::Unauthorized(message) => {
            assert!(message.contains("perfil NVIDIA"), "{message}");
        }
        other => panic!("esperado Unauthorized, obtido: {other:?}"),
    }
    assert_eq!(fake.calls(), 0);
    let events = fixture.events(&employee.id).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "denied");
    fixture
        .assert_chain_valid(&employee.id, &credential_id, 1)
        .await;
    fixture.cleanup().await;
}

/// Camada de uso: sessão bloqueada não escreve (com registro da
/// tentativa), manifesto com ferramenta fora do catálogo é
/// recusado, e listar/vincular/desvincular refletem o estado real.
#[tokio::test]
async fn camada_de_uso_respeita_sessao_e_validacoes() {
    let fixture = Fixture::new("camada-uso").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Procedimento da camada",
            r#"{"steps":["passo"]}"#,
        )
        .await;

    // Manifesto com ferramenta fora do catálogo delegável: recusado.
    let bad_manifest = fixture
        .app
        .owner_create_skill_version(&skill_id, r#"{"required_tools":["shell"]}"#)
        .await;
    assert!(bad_manifest.is_err());

    // Sessão bloqueada: escrita recusada e tentativa registrada.
    fixture.app.lock_owner().unwrap();
    let locked = fixture
        .app
        .owner_assign_employee_skill(&fixture.employee, &skill_id, version, "bloqueado")
        .await;
    assert!(locked.is_err());
    let denied_records: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organizational_audit_events \
         WHERE entity_type = 'employee' AND entity_id = ? AND outcome = 'denied'",
    )
    .bind(&fixture.employee)
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(
        denied_records >= 1,
        "tentativa bloqueada deve ser registrada"
    );
    fixture.app.unlock_owner_for_test().unwrap();

    // Vincular, listar e desvincular pelo caminho do proprietário.
    fixture.assign(&fixture.employee, &skill_id, version).await;
    let listed = fixture
        .app
        .owner_list_employee_skills(&fixture.employee)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].active);
    assert_eq!(listed[0].status, "published");

    let library = fixture.app.owner_list_skill_library().await.unwrap();
    assert!(library
        .iter()
        .any(|entry| entry.skill_id == skill_id && entry.status == "published"));

    fixture
        .app
        .owner_unassign_employee_skill(&fixture.employee, &skill_id)
        .await
        .unwrap();
    assert!(fixture
        .app
        .owner_list_employee_skills(&fixture.employee)
        .await
        .unwrap()
        .is_empty());

    // Funcionário inexistente: erro genérico, sem vazar escopo.
    assert!(fixture
        .app
        .owner_list_employee_skills("funcionario-inexistente")
        .await
        .is_err());
    fixture.cleanup().await;
}

/// Correção F1: o teto de exibição não pode esconder a 21ª
/// habilidade vigente da cobrança — ferramenta requerida sem
/// concessão na última habilidade (fora do texto exibido) recusa a
/// execução antes da inferência, com `denied` verificável.
#[tokio::test]
async fn vigesima_primeira_habilidade_sem_concessao_impede_execucao() {
    let fixture = Fixture::new("teto-cobranca").await;
    for index in 1..=20 {
        let (skill_id, version) = fixture
            .publish_skill(
                &fixture.company,
                &format!("Habilidade {index:02}"),
                r#"{"steps":["passo simples"]}"#,
            )
            .await;
        fixture.assign(&fixture.employee, &skill_id, version).await;
    }
    // A 21ª (última na ordem determinística) exige ferramenta sem
    // concessão: ela consta vigente, então a cobrança a alcança.
    let (last_id, last_version) = fixture
        .publish_skill(
            &fixture.company,
            "Habilidade 21",
            r#"{"steps":["consultar cargos"],"required_tools":["list_positions"]}"#,
        )
        .await;
    fixture
        .assign(&fixture.employee, &last_id, last_version)
        .await;
    let listed = fixture
        .app
        .owner_list_employee_skills(&fixture.employee)
        .await
        .unwrap();
    assert_eq!(listed.iter().filter(|item| item.active).count(), 21);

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
        .expect_err("a 21ª vigente sem concessão deve recusar a execução");
    match denied {
        TinaError::PermissionDenied(message) => {
            assert!(message.contains("Habilidade 21"), "{message}");
            assert!(message.contains("list_positions"), "{message}");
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

/// Correções F1/F2: com 21 habilidades vigentes válidas a execução
/// conclui, mas a orientação exibe 20 e o resultado/auditoria
/// registram só as exibidas, com truncamento sinalizado.
#[tokio::test]
async fn teto_de_exibicao_trunca_so_a_orientacao() {
    let fixture = Fixture::new("teto-exibicao").await;
    let mut ids = Vec::new();
    for index in 1..=21 {
        let (skill_id, version) = fixture
            .publish_skill(
                &fixture.company,
                &format!("Habilidade {index:02}"),
                &format!(r#"{{"steps":["passo marcador {index:02}"]}}"#),
            )
            .await;
        fixture.assign(&fixture.employee, &skill_id, version).await;
        ids.push(skill_id);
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
        .expect("execução com 21 vigentes válidas deve concluir");
    assert_eq!(run.skills_total, 21);
    assert!(run.skills_truncated, "truncamento deve ser sinalizado");
    assert_eq!(run.skills.len(), 20, "só as exibidas são registradas");
    assert!(run.skills.iter().all(|skill| skill.skill_id != ids[20]));
    let system = fake.system_prompt();
    assert!(system.contains("passo marcador 20"), "{system}");
    assert!(!system.contains("passo marcador 21"), "{system}");
    assert!(system.contains("truncada"), "{system}");

    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee' AND action = 'experimental_run' AND outcome = 'success'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(metadata.contains("\"skills_truncated\":true"), "{metadata}");
    assert!(metadata.contains("\"skills_total\":21"), "{metadata}");
    assert!(
        !metadata.contains(&ids[20]),
        "auditoria não pode afirmar aplicada a habilidade não exibida: {metadata}"
    );
    fixture.cleanup().await;
}

/// Correção F2: truncamento por caracteres registra só as
/// habilidades cuja seção entrou no prompt.
#[tokio::test]
async fn truncamento_por_caracteres_registra_so_exibidas() {
    let fixture = Fixture::new("truncamento-caracteres").await;
    let mut ids = Vec::new();
    for index in 1..=5 {
        let step = format!("marcador{index} {}", "x".repeat(1_780));
        let manifest = serde_json::json!({"steps": [step]}).to_string();
        let (skill_id, version) = fixture
            .publish_skill(&fixture.company, &format!("Longa {index}"), &manifest)
            .await;
        fixture.assign(&fixture.employee, &skill_id, version).await;
        ids.push(skill_id);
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
        .expect("execução deve concluir com orientação truncada");
    assert_eq!(run.skills_total, 5);
    assert!(run.skills_truncated);
    assert_eq!(run.skills.len(), 4, "a 5ª seção não coube no prompt");
    let system = fake.system_prompt();
    assert!(system.contains("marcador4"), "{system}");
    assert!(!system.contains("marcador5"), "{system}");
    assert!(
        system.contains("[orientação adicional truncada]"),
        "{system}"
    );
    let metadata: String = sqlx::query_scalar(
        "SELECT metadata_json FROM organizational_audit_events \
         WHERE entity_type = 'employee' AND action = 'experimental_run' AND outcome = 'success'",
    )
    .fetch_one(fixture.app.database().pool())
    .await
    .unwrap();
    assert!(!metadata.contains(&ids[4]), "{metadata}");
    assert!(metadata.contains(&ids[0]), "{metadata}");
    fixture.cleanup().await;
}

/// Correção F1: manifesto vigente com `required_tools` malformado
/// recusa a execução de forma fail-closed (denied assinado), em vez
/// de excluir a habilidade em silêncio.
#[tokio::test]
async fn manifesto_malformado_recusa_execucao() {
    let fixture = Fixture::new("manifesto-malformado").await;
    let (skill_id, version) = fixture
        .publish_raw_skill(
            "Legada malformada",
            r#"{"steps":["consultar"],"required_tools":"list_positions"}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;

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
        .expect_err("manifesto malformado deve recusar a execução");
    match denied {
        TinaError::PermissionDenied(message) => {
            assert!(message.contains("Legada malformada"), "{message}");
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

/// Correção F5: `steps` com item não-texto é manifesto ilegível na
/// leitura (mesma regra da escrita) e recusa a execução.
#[tokio::test]
async fn steps_nao_texto_recusa_execucao() {
    let fixture = Fixture::new("steps-nao-texto").await;
    let (skill_id, version) = fixture
        .publish_raw_skill("Legada com passo inválido", r#"{"steps":["ok",42]}"#)
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;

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
        .expect_err("steps não-texto deve recusar a execução");
    assert!(
        matches!(denied, TinaError::PermissionDenied(_)),
        "{denied:?}"
    );
    assert_eq!(fake.calls(), 0, "o modelo não pode ser chamado");
    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events[0].outcome, "denied");
    fixture.cleanup().await;
}

/// Correção F3: mudança de objetivo (ou nome) durante a execução é
/// detectada na revalidação e recusa a entrega.
#[tokio::test]
async fn mudanca_de_objetivo_durante_execucao_recusa_a_entrega() {
    let fixture = Fixture::new("objetivo-meio").await;
    let (skill_id, version) = fixture
        .publish_skill(
            &fixture.company,
            "Procedimento com objetivo",
            r#"{"steps":["passo"]}"#,
        )
        .await;
    fixture.assign(&fixture.employee, &skill_id, version).await;

    let pool = fixture.app.database().pool().clone();
    let hook_skill = skill_id.clone();
    let fake = FakeComplete::with_hook(
        vec![stop_response("não deve ser entregue")],
        Box::pin(async move {
            sqlx::query("UPDATE skills SET objective = 'Objetivo trocado' WHERE id = ?")
                .bind(&hook_skill)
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
        .expect_err("mudança de objetivo deve recusar a entrega");
    match denied {
        TinaError::Unauthorized(message) => {
            assert!(message.contains("habilidades"), "{message}");
        }
        other => panic!("esperado Unauthorized, obtido: {other:?}"),
    }
    let events = fixture.events(&fixture.employee).await;
    assert_eq!(events[0].outcome, "denied");
    fixture
        .assert_chain_valid(&fixture.employee, &fixture.credential_id, 1)
        .await;
    fixture.cleanup().await;
}
