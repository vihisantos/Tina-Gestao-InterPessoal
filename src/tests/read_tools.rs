//! Testes das ferramentas de leitura segura do executor
//! experimental: concessão por ferramenta no escopo empresa +
//! departamento, SQL preso à instalação/empresa (e ao
//! departamento quando departamental), visibilidade F2 (#57),
//! revogação desligando a execução, auditoria `executed`/`denied`
//! do gateway e erro sanitizado indistinguível fora do escopo.
//!
//! Bancos descartáveis e inferência roteirizada; o restante do
//! caminho (perfil aprovado, gateway auditado, concessões) é o de
//! produção. Nenhuma escrita, arquivo, web ou mensagem externa.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use crate::core::DelegationOrigin;
use crate::error::{Result, TinaError};
use crate::infra::agent_audit_chain::{
    record_event, AnchorStore, AuditEventInput, MemoryAnchorStore, SignedAuditEvent,
};
use crate::infra::agent_credentials::register_credential;
use crate::infra::agent_execution::AuditEventRecorder;

const ACTOR: &str = "owner-read-tools-test";
const INSTALLATION: &str = "read-tools-install";
const MODEL: &str = "nvidia/nemotron-3.5-bolt-e4b";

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
    payloads: Mutex<Vec<Value>>,
}

impl FakeComplete {
    fn new(responses: Vec<Result<(Value, u64)>>) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(responses.into()),
            payloads: Mutex::new(Vec::new()),
        })
    }

    async fn next(&self, payload: Value) -> Result<(Value, u64)> {
        self.payloads.lock().unwrap().push(payload);
        self.queue
            .lock()
            .unwrap()
            .pop_front()
            .expect("resposta roteirizada esgotada")
    }

    fn payload_text(&self, index: usize) -> String {
        self.payloads.lock().unwrap()[index].to_string()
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
        7,
    ))
}

fn tool_call_response(tool: &str) -> Result<(Value, u64)> {
    tool_call_with_args(tool, "{}")
}

fn tool_call_with_args(tool: &str, arguments: &str) -> Result<(Value, u64)> {
    Ok((
        json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{"id":"call-1","function":{"name":tool,"arguments":arguments}}]}}]}),
        5,
    ))
}

/// Empresa Alfa com dois departamentos e empresa Beta separada:
/// nomes sentinela provam que nada de outro departamento/empresa
/// aparece no resultado nem no erro.
struct Fixture {
    app: crate::TinaApp,
    path: PathBuf,
    employee: String,
    supervisor: String,
    company: String,
    recorder: TestRecorder,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("tina-read-tools-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app.owner_create_company("Empresa Alfa").await.unwrap();
        let dept = app
            .owner_create_department(&company.id, "OPS", "Operações Alfa", None)
            .await
            .unwrap();
        let other_dept = app
            .owner_create_department(&company.id, "FIN", "Financeiro Alfa", None)
            .await
            .unwrap();
        let position = app
            .owner_create_position(&dept.id, "Analista Alfa", 2, 100, None)
            .await
            .unwrap();
        let supervisor = app
            .owner_create_employee(&position.id, "Supervisora Alfa", None, None)
            .await
            .unwrap();
        let employee = app
            .owner_create_employee(&position.id, "Funcionária Leitora", None, None)
            .await
            .unwrap();
        app.owner_create_employee(&position.id, "Colega Mesmo Departamento", None, None)
            .await
            .unwrap();
        app.owner_update_employee_supervisor(&employee.id, Some(&supervisor.id))
            .await
            .unwrap();
        let other_position = app
            .owner_create_position(&other_dept.id, "Cargo Financeiro Secreto", 2, 100, None)
            .await
            .unwrap();
        app.owner_create_employee(&other_position.id, "Colega Outro Departamento", None, None)
            .await
            .unwrap();

        let beta = app
            .owner_create_company("Empresa Beta Secreta")
            .await
            .unwrap();
        let beta_dept = app
            .owner_create_department(&beta.id, "BETA", "Departamento Beta Secreto", None)
            .await
            .unwrap();
        let beta_position = app
            .owner_create_position(&beta_dept.id, "Cargo Beta Secreto", 2, 100, None)
            .await
            .unwrap();
        app.owner_create_employee(&beta_position.id, "Funcionária Beta Secreta", None, None)
            .await
            .unwrap();

        app.owner_approve_agent_model(
            &employee.id,
            &company.id,
            &dept.id,
            &position.id,
            MODEL,
            "aprovação em teste isolado",
        )
        .await
        .unwrap();
        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        register_credential(
            app.database().pool(),
            &employee.id,
            &key.verifying_key().to_bytes(),
        )
        .await
        .unwrap();

        Self {
            app,
            path,
            employee: employee.id,
            supervisor: supervisor.id,
            company: company.id,
            recorder: TestRecorder {
                key,
                anchors: Arc::new(MemoryAnchorStore::default()),
            },
        }
    }

    async fn grant_reading(&self) {
        self.app
            .owner_change_tool_access(&self.employee, "assign_app", "leitura")
            .await
            .expect("conceder aplicativo de leitura");
    }

    async fn run_tool(
        &self,
        tool: &str,
    ) -> (
        Result<crate::infra::employee_runtime::EmployeeRun>,
        Arc<FakeComplete>,
    ) {
        let fake = FakeComplete::new(vec![
            tool_call_response(tool),
            stop_response("Consulta concluída."),
        ]);
        let run = self
            .app
            .run_employee_with(
                &self.employee,
                "Consulte no seu escopo.",
                &self.recorder,
                complete_closure(fake.clone()),
            )
            .await;
        (run, fake)
    }

    async fn audit_outcomes(&self) -> Vec<String> {
        self.app
            .owner_list_agent_audit_events(&self.employee, None, None, None, 50)
            .await
            .expect("list audit events")
            .into_iter()
            .map(|event| event.outcome)
            .collect()
    }

    async fn tool_audit_actions(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action FROM organizational_audit_events \
             WHERE entity_type = 'tool' AND entity_id = ? AND outcome = 'success' \
             AND actor_type = 'employee' \
             ORDER BY rowid",
        )
        .bind(&self.employee)
        .fetch_all(self.app.database().pool())
        .await
        .expect("tool audit actions")
    }

    async fn cleanup(self) {
        self.app.database().pool().close().await;
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

fn assert_no_foreign_data(text: &str) {
    for sentinel in [
        "Empresa Beta Secreta",
        "Departamento Beta Secreto",
        "Cargo Beta Secreto",
        "Funcionária Beta Secreta",
    ] {
        assert!(!text.contains(sentinel), "vazou {sentinel}: {text}");
    }
}

/// Cada ferramenta de leitura executa de verdade com concessão e
/// só enxerga o próprio escopo: outra empresa nunca aparece, e
/// colegas/cargos são só do próprio departamento.
#[tokio::test]
async fn leitura_concedida_executa_no_proprio_escopo() {
    let fixture = Fixture::new("escopo").await;
    fixture.grant_reading().await;
    fixture
        .app
        .owner_change_tool_access(&fixture.employee, "assign_tool", "list_positions")
        .await
        .unwrap();
    fixture
        .app
        .owner_create_delegation(
            &fixture.company,
            &fixture.supervisor,
            &fixture.employee,
            None,
            "Revisar a fila Alfa",
            DelegationOrigin::Supervisor,
            false,
            "read-tools-task-1",
        )
        .await
        .expect("delegação controlada aberta");

    let expectations: [(&str, &[&str], &[&str]); 5] = [
        ("get_company", &["Empresa Alfa"], &[]),
        (
            "list_departments",
            &["Operações Alfa", "Financeiro Alfa"],
            &[],
        ),
        (
            "list_colleagues",
            &["Colega Mesmo Departamento", "Supervisora Alfa"],
            &["Colega Outro Departamento", "Funcionária Leitora"],
        ),
        (
            "list_positions",
            &["Analista Alfa"],
            &["Cargo Financeiro Secreto"],
        ),
        ("list_tasks", &["Revisar a fila Alfa"], &[]),
    ];
    for (tool, present, absent) in expectations {
        let (run, fake) = fixture.run_tool(tool).await;
        let run = run.unwrap_or_else(|error| panic!("{tool} deveria executar: {error}"));
        assert_eq!(run.tool.as_deref(), Some(tool));
        // O resultado real alimenta a segunda inferência.
        let fed_back = fake.payload_text(1);
        for expected in present {
            assert!(
                fed_back.contains(expected),
                "{tool} sem {expected}: {fed_back}"
            );
        }
        for forbidden in absent {
            // O nome da própria funcionária aparece no prompt da
            // tarefa; o que não pode é constar como colega.
            if *forbidden == "Funcionária Leitora" {
                assert!(
                    !fed_back.contains("\\\"name\\\":\\\"Funcionária Leitora\\\""),
                    "{tool} listou a si mesma como colega: {fed_back}"
                );
            } else {
                assert!(
                    !fed_back.contains(forbidden),
                    "{tool} vazou {forbidden}: {fed_back}"
                );
            }
        }
        assert_no_foreign_data(&fed_back);
        // Só ferramentas concedidas são oferecidas ao modelo.
        let offered = fake.payload_text(0);
        assert!(offered.contains(tool), "{tool} não oferecida: {offered}");
        assert!(
            !offered.contains("list_inbox"),
            "caixa não é ferramenta: {offered}"
        );
        assert!(
            !offered.contains("create_position"),
            "escrita proposta não é oferecida: {offered}"
        );
    }

    let outcomes = fixture.audit_outcomes().await;
    assert_eq!(outcomes.iter().filter(|o| *o == "executed").count(), 5);
    assert_eq!(
        fixture.tool_audit_actions().await,
        vec![
            "get_company",
            "list_departments",
            "list_colleagues",
            "list_positions",
            "list_tasks"
        ]
    );
    fixture.cleanup().await;
}

/// Sem concessão, concessão revogada e ferramenta inexistente
/// recebem a mesma recusa sanitizada, com `denied` no gateway e
/// nenhum dado de outra empresa/departamento no erro.
#[tokio::test]
async fn sem_concessao_revogada_e_inexistente_negam_igual() {
    let fixture = Fixture::new("negacao").await;

    let mut messages = Vec::new();
    // Sem concessão alguma.
    let (run, _) = fixture.run_tool("get_company").await;
    messages.push(run.expect_err("sem concessão não executa").to_string());
    // Ferramenta que não existe no catálogo (caixa de entrada).
    let (run, _) = fixture.run_tool("list_inbox").await;
    messages.push(run.expect_err("caixa não executa").to_string());
    // Concede, executa, revoga e tenta de novo.
    fixture.grant_reading().await;
    let (run, _) = fixture.run_tool("list_colleagues").await;
    run.expect("com concessão executa");
    fixture
        .app
        .owner_change_tool_access(&fixture.employee, "revoke_tool", "list_colleagues")
        .await
        .unwrap();
    let (run, fake) = fixture.run_tool("list_colleagues").await;
    messages.push(run.expect_err("revogada não executa").to_string());
    assert!(
        !fake.payload_text(0).contains("list_colleagues"),
        "revogada não pode ser oferecida ao modelo"
    );

    assert!(
        messages.iter().all(|message| message == &messages[0]),
        "recusas devem ser indistinguíveis: {messages:?}"
    );
    for message in &messages {
        assert_no_foreign_data(message);
        assert!(
            !message.contains("Financeiro"),
            "erro vazou escopo: {message}"
        );
        assert!(!message.contains("Alfa"), "erro vazou escopo: {message}");
    }
    let outcomes = fixture.audit_outcomes().await;
    assert_eq!(outcomes.iter().filter(|o| *o == "denied").count(), 3);
    assert_eq!(outcomes.iter().filter(|o| *o == "executed").count(), 1);

    // M3 da auditoria da PR #223: revogação no meio da execução,
    // depois de a ferramenta já ter sido oferecida ao modelo,
    // recebe exatamente a mesma recusa da inexistente. A
    // inferência roteirizada revoga a concessão de get_company
    // ao responder, antes de o runtime executar a chamada.
    let pool = fixture.app.database().pool().clone();
    let employee = fixture.employee.clone();
    let revoking = move |_payload: Value| {
        let pool = pool.clone();
        let employee = employee.clone();
        Box::pin(async move {
            sqlx::query(
                "DELETE FROM employee_tool_grants \
                 WHERE employee_id = ? AND tool_key = 'get_company'",
            )
            .bind(&employee)
            .execute(&pool)
            .await
            .expect("revogar no meio da execução");
            tool_call_response("get_company")
        }) as Pin<Box<dyn Future<Output = Result<(Value, u64)>> + Send>>
    };
    let error = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Consulte a empresa.",
            &fixture.recorder,
            revoking,
        )
        .await
        .expect_err("revogada no meio da execução não executa");
    assert_eq!(
        error.to_string(),
        messages[0],
        "revogação no meio da execução deve negar igual à inexistente"
    );
    assert_no_foreign_data(&error.to_string());
    fixture.cleanup().await;
}

/// Parâmetro tentando apontar para outra empresa é recusado sem
/// executar e sem revelar dado algum: o escopo nunca vem do modelo.
#[tokio::test]
async fn parametro_de_outro_escopo_nao_executa_nem_vaza() {
    let fixture = Fixture::new("parametro").await;
    fixture.grant_reading().await;
    let fake = FakeComplete::new(vec![tool_call_with_args(
        "get_company",
        "{\"company_name\":\"Empresa Beta Secreta\"}",
    )]);
    let error = fixture
        .app
        .run_employee_with(
            &fixture.employee,
            "Consulte a outra empresa.",
            &fixture.recorder,
            complete_closure(fake),
        )
        .await
        .expect_err("parâmetro de escopo não executa");
    assert!(matches!(error, TinaError::ToolError(_)));
    assert_no_foreign_data(&error.to_string());
    // M3: o erro de parâmetro não nomeia a ferramenta.
    assert!(
        !error.to_string().contains("get_company"),
        "erro de parâmetro nomeou a ferramenta: {error}"
    );
    // Argumento inválido do modelo é falha de execução no
    // gateway, nunca execução entregue nem leitura realizada.
    let outcomes = fixture.audit_outcomes().await;
    assert_eq!(outcomes.iter().filter(|o| *o == "failed").count(), 1);
    assert_eq!(outcomes.iter().filter(|o| *o == "executed").count(), 0);
    assert!(fixture.tool_audit_actions().await.is_empty());
    fixture.cleanup().await;
}
