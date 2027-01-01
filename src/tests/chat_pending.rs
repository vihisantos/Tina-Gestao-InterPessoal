//! Resumo de pendências reais da abertura do chat (issue #21):
//! contagens das filas de decisão da instalação, sem conteúdo
//! retido, com escopo por instalação e sessão do proprietário
//! exigida. Bancos descartáveis; nenhuma credencial real.

use std::path::PathBuf;

use serde_json::json;

use crate::core::memory::{MemoryCategory, MemorySourceKind, NewMemoryCandidate};
use crate::core::operational_state::OperationalState;
use crate::core::performance::review_draft_from_persisted;
use crate::infra::agent_execution::ExecutionRequest;
use crate::infra::{chat, chat_tools, execution_review};
use crate::orchestration::{calls::ToolCall, plan, store};

const INSTALLATION: &str = "chat-pending-installation";
const OWNER: &str = "chat-pending-owner";

fn cleanup(path: &PathBuf) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

async fn new_app(label: &str) -> (crate::TinaApp, PathBuf) {
    let path = std::env::temp_dir().join(format!(
        "tina-chat-pending-{label}-{}.db",
        uuid::Uuid::new_v4()
    ));
    let app = crate::TinaApp::initialize_at(&path, INSTALLATION, OWNER)
        .await
        .unwrap();
    (app, path)
}

async fn create_employee(
    app: &crate::TinaApp,
    company_id: &str,
    label: &str,
    name: &str,
) -> crate::core::employee::Employee {
    let department = app
        .owner_create_department(
            company_id,
            &format!("DEPT-{label}"),
            &format!("Departamento {label}"),
            None,
        )
        .await
        .unwrap();
    let position = app
        .owner_create_position(&department.id, &format!("Cargo {label}"), 2, 500, None)
        .await
        .unwrap();
    app.owner_create_employee(&position.id, name, None, None)
        .await
        .unwrap()
}

#[tokio::test]
async fn pending_summary_is_empty_without_real_records() {
    let (app, path) = new_app("empty").await;
    app.unlock_owner_for_test().unwrap();

    let summary = app.owner_chat_pending_summary().await.unwrap();
    assert_eq!(summary, chat::ChatPendingSummary::default());
    assert_eq!(summary.total, 0);

    drop(app);
    cleanup(&path);
}

#[tokio::test]
async fn pending_summary_requires_unlocked_owner_session() {
    let (app, path) = new_app("locked").await;

    // Nunca desbloqueada: nenhuma contagem é entregue.
    assert!(app.owner_chat_pending_summary().await.is_err());

    app.unlock_owner_for_test().unwrap();
    let company = app
        .owner_create_company("Empresa Pendências")
        .await
        .unwrap();
    let employee = create_employee(&app, &company.id, "LOCK", "Funcionária Bloqueio").await;
    app.owner_transition_employee_state(
        &employee.id,
        OperationalState::Suspended,
        "Suspensão para a sonda de sessão bloqueada",
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        app.owner_chat_pending_summary()
            .await
            .unwrap()
            .employees_suspended,
        1
    );

    // Após bloquear, o resumo volta a ser negado: a tela inicial não
    // mostra pendências sem sessão válida.
    app.lock_owner().unwrap();
    assert!(!app.owner_unlocked().unwrap());
    assert!(app.owner_chat_pending_summary().await.is_err());

    drop(app);
    cleanup(&path);
}

#[tokio::test]
async fn pending_summary_counts_real_queues_once_without_leaking_content() {
    let (app, path) = new_app("counts").await;
    app.unlock_owner_for_test().unwrap();
    let pool = app.database().pool().clone();

    let company = app
        .owner_create_company("Empresa Pendências")
        .await
        .unwrap();

    // Revisão de execução retida: funcionário trabalhando retém o
    // resultado e entra em awaiting_approval com revisão ativa.
    let reviewed = create_employee(&app, &company.id, "REV", "Funcionária Revisão").await;
    app.owner_transition_employee_state(
        &reviewed.id,
        OperationalState::Working,
        "Início do trabalho para a sonda de revisão",
        None,
    )
    .await
    .unwrap();
    let request = ExecutionRequest {
        task_id: "task-pending-001".into(),
        delegation_id: None,
        requester_id: app.config().owner_uuid.clone(),
        delegator_id: None,
        action: "experimental_run".into(),
        resource_type: "employee".into(),
        resource_id: reviewed.id.clone(),
        model_id: "nvidia/nemotron-3.5-bolt-e4b".into(),
        model_version: "test".into(),
        payload_before: None,
        require_review: true,
    };
    execution_review::retain_for_review(
        &pool,
        INSTALLATION,
        &company.id,
        &reviewed.id,
        &request,
        &json!({ "answer": "conteúdo retido que não pode vazar no resumo" }),
        None,
    )
    .await
    .unwrap();

    // Aguardando aprovação sem revisão ativa: decisão operacional.
    let waiting = create_employee(&app, &company.id, "WAIT", "Funcionária Espera").await;
    app.owner_transition_employee_state(
        &waiting.id,
        OperationalState::Working,
        "Início do trabalho para a sonda de espera",
        None,
    )
    .await
    .unwrap();
    app.owner_transition_employee_state(
        &waiting.id,
        OperationalState::AwaitingApproval,
        "Aprovação operacional pedida na sonda",
        None,
    )
    .await
    .unwrap();

    // Suspenso aguardando decisão do proprietário.
    let suspended = create_employee(&app, &company.id, "SUSP", "Funcionária Suspensa").await;
    app.owner_transition_employee_state(
        &suspended.id,
        OperationalState::Suspended,
        "Suspensão para a sonda de pendências",
        None,
    )
    .await
    .unwrap();

    // Rascunho de avaliação e candidata de memória do mesmo
    // funcionário: filas distintas, sem dupla contagem entre si.
    let evaluated = create_employee(&app, &company.id, "EVAL", "Funcionária Avaliada").await;
    let draft = review_draft_from_persisted(
        "2026-11-01",
        "2026-11-30",
        "success",
        "Síntese da sonda de pendências do chat.",
    )
    .unwrap();
    app.owner_create_performance_review(&evaluated.id, draft)
        .await
        .unwrap();
    app.owner_propose_employee_memory(
        &evaluated.id,
        NewMemoryCandidate::new(
            MemoryCategory::Procedure,
            "Prefere registrar o resumo da entrega antes de encerrar a tarefa.",
            MemorySourceKind::Owner,
            "observacao:sonda-pendencias-chat",
        ),
    )
    .await
    .unwrap();

    // Proposta do chat aguardando decisão (família departamento).
    let session = app.owner_create_chat("Pendências").await.unwrap();
    let user = app
        .owner_append_chat_message(&session.id, "Crie o departamento Financeiro")
        .await
        .unwrap();
    chat_tools::propose(
        &pool,
        INSTALLATION,
        &session.id,
        &user.id,
        "create_department",
        r#"{"organization_kind":"business","company_name":"Empresa Pendências","name":"Financeiro","code":"FIN"}"#,
    )
    .await
    .unwrap();

    // Plano de ferramentas aguardando autorização em outra conversa.
    let plan_session = app.owner_create_chat("Plano pendente").await.unwrap();
    let plan_user = app
        .owner_append_chat_message(&plan_session.id, "Organize a empresa e o departamento")
        .await
        .unwrap();
    let calls = vec![
        ToolCall {
            index: 0,
            id: "call-pending-org".into(),
            name: "create_organization".into(),
            arguments: json!({
                "organization_kind": "business",
                "name": "Empresa do Plano",
                "reason": "Separar as operações da empresa"
            })
            .to_string(),
        },
        ToolCall {
            index: 1,
            id: "call-pending-dept".into(),
            name: "create_department".into(),
            arguments: json!({
                "organization_kind": "business",
                "company_name": "@call-pending-org.name",
                "name": "Finanças",
                "code": "FIN",
                "description": "Controlar finanças",
                "reason": "Organizar as finanças da empresa"
            })
            .to_string(),
        },
    ];
    let prepared = plan::prepare(&pool, INSTALLATION, &calls, plan::PlanLimits::default())
        .await
        .unwrap();
    store::create_plan(
        &pool,
        INSTALLATION,
        &plan_session.id,
        &plan_user.id,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();

    let summary = app.owner_chat_pending_summary().await.unwrap();
    assert_eq!(summary.execution_reviews_pending, 1);
    // A funcionária com revisão ativa não conta de novo aqui.
    assert_eq!(summary.employees_awaiting_approval, 1);
    assert_eq!(summary.employees_suspended, 1);
    assert_eq!(summary.chat_proposals_pending, 1);
    assert_eq!(summary.chat_plans_awaiting_authorization, 1);
    assert_eq!(summary.performance_drafts_pending, 1);
    assert_eq!(summary.memory_candidates_pending, 1);
    assert_eq!(summary.total, 7);

    // O resumo é só contagens: o conteúdo retido da revisão não
    // atravessa o IPC do resumo.
    let payload = serde_json::to_string(&summary).unwrap();
    assert!(!payload.contains("conteúdo retido"));
    assert!(!payload.contains("task-pending-001"));

    // Escopo por instalação: outra instalação no mesmo banco não
    // enxerga nenhuma destas pendências.
    let other = chat::pending_summary(&pool, "outra-instalacao")
        .await
        .unwrap();
    assert_eq!(other, chat::ChatPendingSummary::default());

    // Decidir a proposta esvazia a sua fila sem tocar nas demais.
    let proposal = app
        .owner_pending_department(&session.id)
        .await
        .unwrap()
        .unwrap();
    app.owner_cancel_proposal(&session.id, &proposal.id)
        .await
        .unwrap();
    let after = app.owner_chat_pending_summary().await.unwrap();
    assert_eq!(after.chat_proposals_pending, 0);
    assert_eq!(after.total, 6);
    assert_eq!(after.execution_reviews_pending, 1);

    drop(app);
    cleanup(&path);
}

#[tokio::test]
async fn decisoes_manuais_com_geracao_ativa_retornam_erro_tipado() {
    // Follow-up M1 da auditoria da PR #243: os quatro caminhos
    // manuais que seguram o mesmo cadeado de geração (decidir e
    // cancelar proposta, decidir e retomar plano) recusam com a
    // variante tipada `GenerationBusy`, como o chat e o disparo
    // programado, e não mais com `Other` de texto solto. A recusa
    // acontece antes de tocar proposta/plano, então ids fictícios
    // bastam e nada é criado nem decidido.
    let (app, path) = new_app("geracao-ocupada-manual").await;
    app.unlock_owner_for_test().unwrap();

    // Outra geração em andamento segura o cadeado do chat.
    let guard = app.chat_generation.lock().await;
    let errors = [
        app.owner_decide_department("sessao", "proposta", true)
            .await
            .unwrap_err(),
        app.owner_cancel_proposal("sessao", "proposta")
            .await
            .unwrap_err(),
        app.owner_decide_plan("sessao", "plano", "impressao", true)
            .await
            .unwrap_err(),
        app.owner_resume_plan("sessao", "plano").await.unwrap_err(),
    ];
    for error in errors {
        assert!(
            matches!(error, crate::error::TinaError::GenerationBusy),
            "ocupado manual precisa ser reconhecido pelo tipo: {error}"
        );
        assert_eq!(error.to_string(), "já existe uma geração ativa");
        assert_eq!(
            error.ipc_message("chat"),
            "já existe uma geração ativa",
            "a mensagem exibida é a mesma do chat e do disparo"
        );
    }
    drop(guard);

    drop(app);
    cleanup(&path);
}
