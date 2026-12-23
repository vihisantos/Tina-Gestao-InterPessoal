//! Testes ponta a ponta da delegação controlada (issue #24,
//! migration 041): criação autorizada e idempotente, máquina de
//! estados guardada, profundidade e teto de autoridade, isolamento
//! entre empresas, cancelamento, conclusão idempotente, trilha
//! legível, auditoria sem conteúdo da tarefa e guardas de banco
//! contra SQL cru.
//!
//! Todos os testes usam bancos descartáveis; nenhum cofre real é
//! tocado.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::delegation::{DelegationAction, DelegationOrigin, DelegationState};

const ACTOR: &str = "owner-delegation-test";
const INSTALLATION: &str = "delegation-install";

fn cleanup_test_db(path: &PathBuf) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

struct Fixture {
    app: crate::TinaApp,
    path: PathBuf,
    company: String,
    other_company: String,
    supervisor: String,
    specialist: String,
    senior: String,
    outsider: String,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("tina-delegation-{label}-{timestamp}.db"));
        let app = crate::TinaApp::initialize_at(&path, INSTALLATION, ACTOR)
            .await
            .expect("banco temporário deve inicializar");
        app.unlock_owner_for_test().expect("sessão de teste");

        let company = app
            .owner_create_company("Empresa Delegação")
            .await
            .expect("create company");
        let department = app
            .owner_create_department(&company.id, "DEPT-DEL", "Departamento Delegação", None)
            .await
            .expect("create department");
        let supervisor_position = app
            .owner_create_position(&department.id, "Supervisão", 3, 10, None)
            .await
            .expect("create supervisor position");
        let specialist_position = app
            .owner_create_position(&department.id, "Especialista", 2, 5, None)
            .await
            .expect("create specialist position");
        let senior_position = app
            .owner_create_position(&department.id, "Especialista Sênior", 4, 20, None)
            .await
            .expect("create senior position");
        let supervisor = app
            .owner_create_employee(&supervisor_position.id, "Supervisora", None, None)
            .await
            .expect("create supervisor");
        let specialist = app
            .owner_create_employee(
                &specialist_position.id,
                "Especialista",
                None,
                Some(&supervisor.id),
            )
            .await
            .expect("create specialist");
        let senior = app
            .owner_create_employee(&senior_position.id, "Sênior", None, Some(&supervisor.id))
            .await
            .expect("create senior");

        let other_company = app
            .owner_create_company("Outra Empresa")
            .await
            .expect("create other company");
        let other_department = app
            .owner_create_department(&other_company.id, "DEPT-OUT", "Departamento Outra", None)
            .await
            .expect("create other department");
        let other_position = app
            .owner_create_position(&other_department.id, "Especialista", 2, 5, None)
            .await
            .expect("create other position");
        let outsider = app
            .owner_create_employee(&other_position.id, "De Fora", None, None)
            .await
            .expect("create outsider");

        Self {
            app,
            path,
            company: company.id,
            other_company: other_company.id,
            supervisor: supervisor.id,
            specialist: specialist.id,
            senior: senior.id,
            outsider: outsider.id,
        }
    }

    async fn create(
        &self,
        assignee: &str,
        key: &str,
        requires_approval: bool,
    ) -> crate::core::ControlledDelegation {
        self.app
            .owner_create_delegation(
                &self.company,
                &self.supervisor,
                assignee,
                None,
                "Revisar o relatório mensal e resumir os desvios",
                DelegationOrigin::Tina,
                requires_approval,
                key,
            )
            .await
            .expect("criar delegação")
    }

    async fn transition(
        &self,
        id: &str,
        action: DelegationAction,
        note: Option<&str>,
        completion_key: Option<&str>,
    ) -> crate::core::ControlledDelegation {
        self.app
            .owner_transition_delegation(id, action, note, completion_key)
            .await
            .expect("transicionar delegação")
    }

    async fn scalar(&self, sql: &str) -> i64 {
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
async fn ponta_a_ponta_aprovacao_execucao_e_conclusao_idempotente() {
    let fixture = Fixture::new("ponta-a-ponta").await;

    let created = fixture.create(&fixture.specialist, "criacao-1", true).await;
    assert_eq!(created.state, DelegationState::Proposed);
    assert_eq!(created.depth, 1);
    assert_eq!(created.authority_ceiling, 10, "teto é o nível do delegante");

    // Criar de novo com a mesma chave devolve a mesma delegação.
    let again = fixture.create(&fixture.specialist, "criacao-1", true).await;
    assert_eq!(again.id, created.id);
    assert_eq!(
        fixture
            .scalar("SELECT COUNT(*) FROM delegations WHERE controlled_state IS NOT NULL")
            .await,
        1
    );

    // Com aprovação exigida, não executa direto da proposta.
    assert!(fixture
        .app
        .owner_transition_delegation(&created.id, DelegationAction::Approve, None, None)
        .await
        .is_err());
    let submitted = fixture
        .transition(&created.id, DelegationAction::Submit, None, None)
        .await;
    assert_eq!(submitted.state, DelegationState::AwaitingApproval);
    let executing = fixture
        .transition(&created.id, DelegationAction::Approve, None, None)
        .await;
    assert_eq!(executing.state, DelegationState::Executing);
    let awaiting = fixture
        .transition(
            &created.id,
            DelegationAction::Await,
            Some("aguardando os dados do mês"),
            None,
        )
        .await;
    assert_eq!(awaiting.state, DelegationState::Awaiting);
    fixture
        .transition(&created.id, DelegationAction::Resume, None, None)
        .await;
    let completed = fixture
        .transition(
            &created.id,
            DelegationAction::Complete,
            Some("Relatório revisado; dois desvios resumidos."),
            Some("conclusao-1"),
        )
        .await;
    assert_eq!(completed.state, DelegationState::Completed);
    assert!(completed.completed_at.is_some());

    // Concluir de novo com a mesma chave não duplica evento.
    let events_before = fixture
        .scalar("SELECT COUNT(*) FROM delegation_events")
        .await;
    let repeated = fixture
        .transition(
            &created.id,
            DelegationAction::Complete,
            Some("Relatório revisado; dois desvios resumidos."),
            Some("conclusao-1"),
        )
        .await;
    assert_eq!(repeated.id, created.id);
    assert_eq!(
        fixture
            .scalar("SELECT COUNT(*) FROM delegation_events")
            .await,
        events_before
    );
    // Mesma chave com resumo diverso também é recusada: repetir a
    // conclusão não troca o resultado registrado em silêncio.
    assert!(fixture
        .app
        .owner_transition_delegation(
            &created.id,
            DelegationAction::Complete,
            Some("resumo diferente do registrado"),
            Some("conclusao-1"),
        )
        .await
        .is_err());
    // Chave diversa sobre delegação concluída é recusada.
    assert!(fixture
        .app
        .owner_transition_delegation(
            &created.id,
            DelegationAction::Complete,
            Some("outro resultado"),
            Some("conclusao-2"),
        )
        .await
        .is_err());

    // Status legado sincronizado para os consumidores existentes.
    let legacy: String = sqlx::query_scalar("SELECT status FROM delegations WHERE id = ?")
        .bind(&created.id)
        .fetch_one(fixture.app.database().pool())
        .await
        .expect("status legado");
    assert_eq!(legacy, "completed");

    // Trilha legível completa e auditoria sem conteúdo da tarefa.
    let queue = fixture
        .app
        .owner_company_delegations(&fixture.company)
        .await
        .expect("fila da empresa");
    assert_eq!(queue.len(), 1);
    let states: Vec<&str> = queue[0]
        .events
        .iter()
        .map(|event| event.to_state.label_pt())
        .collect();
    assert_eq!(
        states,
        [
            "proposta",
            "aguardando aprovação",
            "executando",
            "aguardando",
            "executando",
            "concluída"
        ]
    );
    let audit_leaks = fixture
        .scalar(
            "SELECT COUNT(*) FROM organizational_audit_events \
             WHERE entity_type = 'delegation' \
               AND metadata_json LIKE '%relatório mensal%'",
        )
        .await;
    assert_eq!(audit_leaks, 0, "auditoria não copia o conteúdo da tarefa");
    assert!(
        fixture
            .scalar(
                "SELECT COUNT(*) FROM organizational_audit_events \
                 WHERE entity_type = 'delegation'"
            )
            .await
            >= 6
    );

    fixture.cleanup().await;
}

#[tokio::test]
async fn autorizacao_isolamento_teto_e_profundidade() {
    let fixture = Fixture::new("autorizacao").await;

    // Empresa A não delega para funcionário da empresa B.
    assert!(fixture
        .app
        .owner_create_delegation(
            &fixture.company,
            &fixture.supervisor,
            &fixture.outsider,
            None,
            "Tarefa cruzada",
            DelegationOrigin::Supervisor,
            false,
            "cruzada-1",
        )
        .await
        .is_err());
    // Nem delega para si mesmo.
    assert!(fixture
        .app
        .owner_create_delegation(
            &fixture.company,
            &fixture.supervisor,
            &fixture.supervisor,
            None,
            "Tarefa própria",
            DelegationOrigin::Supervisor,
            false,
            "propria-1",
        )
        .await
        .is_err());

    // Teto nunca eleva privilégio: sênior (20) delegada pela
    // supervisora (10) fica com teto 10.
    let senior = fixture.create(&fixture.senior, "senior-1", false).await;
    assert_eq!(senior.authority_ceiling, 10);

    // Cadeia até a profundidade máxima 3; o quarto nível é recusado.
    let root = fixture.create(&fixture.specialist, "raiz-1", false).await;
    fixture
        .transition(&root.id, DelegationAction::Approve, None, None)
        .await;
    let child = fixture
        .app
        .owner_create_delegation(
            &fixture.company,
            &fixture.specialist,
            &fixture.senior,
            Some(&root.id),
            "Subtarefa do especialista",
            DelegationOrigin::Supervisor,
            false,
            "filha-1",
        )
        .await
        .expect("subdelegação nível 2");
    assert_eq!(child.depth, 2);
    assert_eq!(child.authority_ceiling, 5, "teto herdado do pai");
    fixture
        .transition(&child.id, DelegationAction::Approve, None, None)
        .await;
    let grandchild = fixture
        .app
        .owner_create_delegation(
            &fixture.company,
            &fixture.senior,
            &fixture.specialist,
            Some(&child.id),
            "Subtarefa do sênior",
            DelegationOrigin::Supervisor,
            false,
            "neta-1",
        )
        .await
        .expect("subdelegação nível 3");
    assert_eq!(grandchild.depth, 3);
    fixture
        .transition(&grandchild.id, DelegationAction::Approve, None, None)
        .await;
    assert!(fixture
        .app
        .owner_create_delegation(
            &fixture.company,
            &fixture.specialist,
            &fixture.senior,
            Some(&grandchild.id),
            "Nível quatro",
            DelegationOrigin::Supervisor,
            false,
            "bisneta-1",
        )
        .await
        .is_err());

    // Funcionário inativo não recebe delegação nova.
    sqlx::query("UPDATE employees SET status = 'inactive', is_active = 0 WHERE id = ?")
        .bind(&fixture.specialist)
        .execute(fixture.app.database().pool())
        .await
        .expect("inativar especialista");
    assert!(fixture
        .app
        .owner_create_delegation(
            &fixture.company,
            &fixture.supervisor,
            &fixture.specialist,
            None,
            "Tarefa para inativo",
            DelegationOrigin::Tina,
            false,
            "inativo-1",
        )
        .await
        .is_err());

    // Fila da outra empresa não vaza as delegações desta.
    let other_queue = fixture
        .app
        .owner_company_delegations(&fixture.other_company)
        .await
        .expect("fila da outra empresa");
    assert!(other_queue.is_empty());

    fixture.cleanup().await;
}

#[tokio::test]
async fn cancelamento_falha_e_guardas_de_banco() {
    let fixture = Fixture::new("cancelamento").await;

    let created = fixture
        .create(&fixture.specialist, "cancelar-1", false)
        .await;
    fixture
        .transition(&created.id, DelegationAction::Approve, None, None)
        .await;
    let cancelled = fixture
        .transition(
            &created.id,
            DelegationAction::Cancel,
            Some("prioridade mudou"),
            None,
        )
        .await;
    assert_eq!(cancelled.state, DelegationState::Cancelled);
    // Cancelar de novo é idempotente.
    let again = fixture
        .transition(&created.id, DelegationAction::Cancel, None, None)
        .await;
    assert_eq!(again.state, DelegationState::Cancelled);

    let failing = fixture.create(&fixture.specialist, "falhar-1", false).await;
    fixture
        .transition(&failing.id, DelegationAction::Approve, None, None)
        .await;
    let failed = fixture
        .transition(
            &failing.id,
            DelegationAction::Fail,
            Some("fonte de dados indisponível"),
            None,
        )
        .await;
    assert_eq!(failed.state, DelegationState::Failed);
    assert_eq!(
        failed.failure_reason.as_deref(),
        Some("fonte de dados indisponível")
    );

    // SQL cru não pula a máquina de estados, não apaga delegação
    // controlada nem reescreve a trilha.
    let proposed = fixture.create(&fixture.specialist, "cru-1", true).await;
    let pool = fixture.app.database().pool();
    assert!(sqlx::query(
        "UPDATE delegations SET controlled_state = 'completed', status = 'completed', \
         result = 'x', completion_key = 'k', completed_at = datetime('now') WHERE id = ?"
    )
    .bind(&proposed.id)
    .execute(pool)
    .await
    .is_err());
    assert!(sqlx::query("DELETE FROM delegations WHERE id = ?")
        .bind(&proposed.id)
        .execute(pool)
        .await
        .is_err());
    assert!(
        sqlx::query("UPDATE delegation_events SET note = 'adulterado'")
            .execute(pool)
            .await
            .is_err()
    );
    // SQL cru não delega entre empresas.
    assert!(sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description, \
         status, installation_id, company_id, controlled_state, origin_kind, \
         requires_approval, depth, authority_ceiling, idempotency_key) \
         VALUES ('cru-cruzada', ?, ?, 'cruzada', 'pending', ?, ?, 'proposed', \
                 'supervisor', 0, 1, 1, 'cru-cruzada')"
    )
    .bind(&fixture.supervisor)
    .bind(&fixture.outsider)
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .execute(pool)
    .await
    .is_err());

    // Linha legada cruzando empresas não vira controlada por UPDATE
    // cru — nem já concluída com profundidade, teto e resultado
    // forjados, nem como proposta, nem preparando os campos aos
    // poucos. A linha legada em si continua utilizável como legada.
    sqlx::query(
        "INSERT INTO delegations (id, delegante_id, delegado_id, task_description, status) \
         VALUES ('legada-cruzada', ?, ?, 'tarefa legada', 'pending')",
    )
    .bind(&fixture.supervisor)
    .bind(&fixture.outsider)
    .execute(pool)
    .await
    .expect("linha legada nasce como legada");
    assert!(sqlx::query(
        "UPDATE delegations SET controlled_state = 'completed', status = 'completed', \
         installation_id = ?, company_id = ?, origin_kind = 'supervisor', \
         requires_approval = 0, depth = 3, authority_ceiling = 999, \
         idempotency_key = 'forjada', completion_key = 'forjada-fim', \
         result = 'forged', completed_at = datetime('now') \
         WHERE id = 'legada-cruzada'"
    )
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .execute(pool)
    .await
    .is_err());
    assert!(sqlx::query(
        "UPDATE delegations SET controlled_state = 'proposed', \
         installation_id = ?, company_id = ? WHERE id = 'legada-cruzada'"
    )
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .execute(pool)
    .await
    .is_err());
    assert!(
        sqlx::query("UPDATE delegations SET company_id = ? WHERE id = 'legada-cruzada'")
            .bind(&fixture.company)
            .execute(pool)
            .await
            .is_err()
    );
    sqlx::query("UPDATE delegations SET status = 'in_progress' WHERE id = 'legada-cruzada'")
        .execute(pool)
        .await
        .expect("legada continua legada");
    assert_eq!(
        fixture
            .scalar(
                "SELECT COUNT(*) FROM organizational_audit_events \
                 WHERE entity_type = 'delegation' AND entity_id = 'legada-cruzada'"
            )
            .await,
        0
    );

    // Trilha não aceita evento forjado: duplicado, com origem
    // arbitrária ou repetindo um passo já registrado.
    assert!(sqlx::query(
        "INSERT INTO delegation_events (id, delegation_id, installation_id, \
         company_id, from_state, to_state, actor_kind, note) \
         VALUES ('evento-forjado', ?, ?, ?, 'completed', 'proposed', 'owner', 'nota')",
    )
    .bind(&proposed.id)
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .execute(pool)
    .await
    .is_err());
    assert!(sqlx::query(
        "INSERT INTO delegation_events (id, delegation_id, installation_id, \
         company_id, from_state, to_state, actor_kind) \
         VALUES ('evento-duplicado', ?, ?, ?, NULL, 'proposed', 'owner')",
    )
    .bind(&proposed.id)
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .execute(pool)
    .await
    .is_err());
    fixture
        .transition(&proposed.id, DelegationAction::Submit, None, None)
        .await;
    assert!(sqlx::query(
        "INSERT INTO delegation_events (id, delegation_id, installation_id, \
         company_id, from_state, to_state, actor_kind) \
         VALUES ('evento-repetido', ?, ?, ?, 'proposed', 'awaiting_approval', 'owner')",
    )
    .bind(&proposed.id)
    .bind(INSTALLATION)
    .bind(&fixture.company)
    .execute(pool)
    .await
    .is_err());

    // Cancelar por SQL cru não grava resultado nem motivo, e
    // resultado/motivo não mudam fora de conclusão/falha.
    let executing = fixture.create(&fixture.specialist, "cru-2", false).await;
    fixture
        .transition(&executing.id, DelegationAction::Approve, None, None)
        .await;
    assert!(sqlx::query(
        "UPDATE delegations SET controlled_state = 'cancelled', status = 'cancelled', \
         result = 'polluted result', error_message = 'polluted', \
         completed_at = datetime('now') WHERE id = ?"
    )
    .bind(&executing.id)
    .execute(pool)
    .await
    .is_err());
    assert!(
        sqlx::query("UPDATE delegations SET result = 'cedo demais' WHERE id = ?")
            .bind(&executing.id)
            .execute(pool)
            .await
            .is_err()
    );
    assert!(sqlx::query(
        "UPDATE delegations SET state_changed_at = datetime('now', '+1 hour') WHERE id = ?"
    )
    .bind(&executing.id)
    .execute(pool)
    .await
    .is_err());

    fixture.cleanup().await;
}
