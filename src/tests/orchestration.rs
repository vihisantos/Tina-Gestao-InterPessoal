//! Orquestração de ferramentas: plano, autorização, execução e retomada.
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::error::{Result, TinaError};
use crate::infra::{chat, chat_tools};
use crate::orchestration::{calls::ToolCall, executor, history, plan, store};
use crate::TinaApp;

fn tool(index: u64, id: &str, name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        index,
        id: id.to_owned(),
        name: name.to_owned(),
        arguments: arguments.to_string(),
    }
}

async fn setup(name: &str, prompt: &str) -> (TinaApp, PathBuf, String, String) {
    let path = std::env::temp_dir().join(format!(
        "tina-orchestration-{}-{}.db",
        name,
        uuid::Uuid::new_v4()
    ));
    let installation = format!("orch-{name}-installation");
    let owner = format!("orch-{name}-owner");
    let app = TinaApp::initialize_at(&path, &installation, &owner)
        .await
        .unwrap();
    app.unlock_owner_for_test().unwrap();
    let session = app.owner_create_chat("Plano de ferramentas").await.unwrap();
    let user = app
        .owner_append_chat_message(&session.id, prompt)
        .await
        .unwrap();
    (app, path, session.id, user.id)
}

fn ok_session() -> impl Fn() -> Result<()> {
    || Ok(())
}

/// Executa um plano aprovando, como o proprietário, cada proposta que o
/// orquestrador pausa. Nenhuma etapa é autoaprovada: a decisão passa sempre
/// pelo caminho explícito `chat_tools::decide`.
async fn execute_with_owner_approvals(
    app: &TinaApp,
    session: &str,
    plan_id: &str,
    fingerprint: &str,
    final_answer: &str,
) -> executor::ExecutionSummary {
    let pool = app.database().pool();
    let installation = &app.config().installation_id;
    let (_tx, cancelled) = tokio::sync::watch::channel(false);
    let mut summary = executor::execute_authorized(
        pool,
        installation,
        &app.config().owner_uuid,
        session,
        plan_id,
        fingerprint,
        cancelled,
        |_, _| async { Ok(final_answer.to_owned()) },
        ok_session(),
    )
    .await
    .unwrap();

    for _ in 0..4 {
        if !matches!(summary.plan.state.as_str(), "authorized" | "running") {
            break;
        }
        let steps = store::load_steps(pool, installation, session, plan_id)
            .await
            .unwrap();
        let proposal_id = steps.into_iter().find_map(|step| {
            if step.state != "authorized" {
                return None;
            }
            let raw = step.result_json?;
            let value: Value = serde_json::from_str(&raw).ok()?;
            if value["status"].as_str() == Some("pending") {
                value["id"].as_str().map(str::to_owned)
            } else {
                None
            }
        });
        if let Some(proposal_id) = proposal_id {
            chat_tools::decide(
                pool,
                installation,
                &app.config().owner_uuid,
                session,
                &proposal_id,
                true,
            )
            .await
            .unwrap();
        }
        let (_tx, cancelled) = tokio::sync::watch::channel(false);
        summary = executor::execute_authorized(
            pool,
            installation,
            &app.config().owner_uuid,
            session,
            plan_id,
            fingerprint,
            cancelled,
            |_, _| async { Ok(final_answer.to_owned()) },
            ok_session(),
        )
        .await
        .unwrap();
    }
    summary
}

fn two_step_calls() -> Vec<ToolCall> {
    vec![
        tool(
            0,
            "call-org",
            "create_organization",
            json!({
                "organization_kind": "business",
                "name": "Empresa Teste",
                "reason": "Separar as operações da empresa"
            }),
        ),
        tool(
            1,
            "call-dept",
            "create_department",
            json!({
                "organization_kind": "business",
                "company_name": "@call-org.name",
                "name": "Finanças",
                "code": "FIN",
                "description": "Controlar finanças",
                "reason": "Organizar as finanças da empresa"
            }),
        ),
    ]
}

async fn create_authorized(
    app: &TinaApp,
    session: &str,
    user: &str,
    calls: &[ToolCall],
) -> (
    crate::orchestration::plan::ToolPlan,
    crate::orchestration::plan::PreparedPlan,
) {
    let installation = &app.config().installation_id;
    let prepared = plan::prepare(
        app.database().pool(),
        installation,
        calls,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    history::append_tool_call_message(app.database().pool(), installation, session, calls)
        .await
        .unwrap();
    let created = store::create_plan(
        app.database().pool(),
        installation,
        session,
        user,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    let authorized = store::authorize_plan(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        session,
        &created.id,
        &prepared.fingerprint,
        true,
        1,
        ok_session(),
    )
    .await
    .unwrap();
    (authorized, prepared)
}

async fn pending_proposal_id(app: &TinaApp, session: &str, plan_id: &str) -> Option<String> {
    let pool = app.database().pool();
    let installation = &app.config().installation_id;
    let steps = store::load_steps(pool, installation, session, plan_id)
        .await
        .unwrap();
    for step in steps {
        if step.state != "authorized" {
            continue;
        }
        let Some(raw) = step.result_json else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if value["status"].as_str() == Some("pending") {
            if let Some(proposal_id) = value["id"].as_str() {
                return Some(proposal_id.to_owned());
            }
        }
    }
    None
}

/// Decide a primeira proposta pendente do plano pelo caminho explícito do
/// proprietário. Devolve `false` quando não há etapa aguardando decisão.
async fn decide_pending_step(app: &TinaApp, session: &str, plan_id: &str, approved: bool) -> bool {
    let Some(proposal_id) = pending_proposal_id(app, session, plan_id).await else {
        return false;
    };
    chat_tools::decide(
        app.database().pool(),
        &app.config().installation_id,
        &app.config().owner_uuid,
        session,
        &proposal_id,
        approved,
    )
    .await
    .unwrap();
    true
}

async fn approve_pending_step(app: &TinaApp, session: &str, plan_id: &str) -> bool {
    decide_pending_step(app, session, plan_id, true).await
}

async fn cancel_pending_step(app: &TinaApp, session: &str, plan_id: &str) -> bool {
    let Some(proposal_id) = pending_proposal_id(app, session, plan_id).await else {
        return false;
    };
    chat_tools::cancel(
        app.database().pool(),
        &app.config().installation_id,
        &app.config().owner_uuid,
        session,
        &proposal_id,
    )
    .await
    .unwrap();
    true
}

async fn run_plan_once(
    app: &TinaApp,
    session: &str,
    plan_id: &str,
    fingerprint: &str,
    answer: &str,
) -> executor::ExecutionSummary {
    let (_tx, cancelled) = tokio::sync::watch::channel(false);
    executor::execute_authorized(
        app.database().pool(),
        &app.config().installation_id,
        &app.config().owner_uuid,
        session,
        plan_id,
        fingerprint,
        cancelled,
        |_, _| async move { Ok(answer.to_owned()) },
        ok_session(),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn plan_is_immutable_and_only_one_stays_active_per_session() {
    let (app, path, session, user) =
        setup("immutable", "Crie a empresa e o departamento financeiro.").await;
    let installation = &app.config().installation_id;
    let calls = two_step_calls();
    let prepared = plan::prepare(
        app.database().pool(),
        installation,
        &calls,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    let created = store::create_plan(
        app.database().pool(),
        installation,
        &session,
        &user,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    assert_eq!(created.state, "awaiting_authorization");
    assert!(store::create_plan(
        app.database().pool(),
        installation,
        &session,
        &user,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .is_err());

    assert!(store::authorize_plan(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &created.id,
        "fingerprint-forjado",
        true,
        1,
        ok_session(),
    )
    .await
    .is_err());

    let authorized = store::authorize_plan(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &created.id,
        &prepared.fingerprint,
        true,
        1,
        ok_session(),
    )
    .await
    .unwrap();
    assert_eq!(authorized.state, "authorized");
    assert_eq!(
        authorized.authorized_fingerprint.as_deref(),
        Some(prepared.fingerprint.as_str())
    );

    let card = store::load_card(app.database().pool(), installation, &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(card.steps.len(), 2);
    assert_eq!(card.steps[1].depends_on, vec!["call-org".to_owned()]);
    assert!(store::load_plan(
        app.database().pool(),
        "outra-instalacao",
        &session,
        &created.id
    )
    .await
    .unwrap()
    .is_none());

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn authorized_plan_executes_in_order_and_resolves_symbolic_reference() {
    let (app, path, session, user) = setup(
        "sequence",
        "Crie a empresa e depois o departamento financeiro.",
    )
    .await;
    let installation = &app.config().installation_id;
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &two_step_calls()).await;
    let summary = execute_with_owner_approvals(
        &app,
        &session,
        &authorized.id,
        authorized.authorized_fingerprint.as_deref().unwrap(),
        "Plano executado.",
    )
    .await;

    // Cada retomada contabiliza apenas as etapas concluídas naquela chamada:
    // a organização foi concluída na retomada anterior e o departamento nesta.
    assert_eq!(summary.executed, 1);
    assert!(summary.failed.is_empty());
    assert_eq!(summary.plan.state, "completed");
    assert_eq!(summary.final_answer.as_deref(), Some("Plano executado."));

    let companies: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM companies WHERE installation_id=? AND name='Empresa Teste'",
    )
    .bind(installation)
    .fetch_all(app.database().pool())
    .await
    .unwrap();
    assert_eq!(companies.len(), 1);
    let departments: Vec<String> = sqlx::query_scalar(
        "SELECT d.name FROM departments d JOIN companies c ON c.id=d.company_id \
         WHERE c.installation_id=? AND d.name='Finanças'",
    )
    .bind(installation)
    .fetch_all(app.database().pool())
    .await
    .unwrap();
    assert_eq!(departments, vec!["Finanças".to_owned()]);

    let tool_calls: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_messages WHERE installation_id=? AND session_id=? \
         AND tool_calls_json IS NOT NULL",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(tool_calls, 1);
    let tool_results: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_messages WHERE installation_id=? AND session_id=? \
         AND tool_call_id IS NOT NULL",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(tool_results, 2);

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn failed_step_skips_dependents_and_preserves_completed_effects() {
    let (app, path, session, user) =
        setup("partial", "Crie a empresa e tente as etapas seguintes.").await;
    let installation = &app.config().installation_id;
    let calls = vec![
        two_step_calls()[0].clone(),
        tool(
            1,
            "call-dept",
            "create_department",
            json!({
                "organization_kind": "business",
                "company_name": "@call-org.name",
                "name": "Finanças",
                "code": "FIN",
                "bogus": true,
                "reason": "Teste de falha controlada"
            }),
        ),
        tool(
            2,
            "call-position",
            "create_position",
            json!({
                "organization_kind": "business",
                "company_name": "Empresa Teste",
                "department_name": "@call-dept.name",
                "name": "Analista",
                "level": 1,
                "description": "Analisar números",
                "reason": "Depende do departamento"
            }),
        ),
    ];
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &calls).await;
    let summary = execute_with_owner_approvals(
        &app,
        &session,
        &authorized.id,
        authorized.authorized_fingerprint.as_deref().unwrap(),
        "",
    )
    .await;

    assert_eq!(summary.executed, 1);
    assert_eq!(summary.failed, vec!["call-dept".to_owned()]);
    assert!(summary.skipped.contains(&"call-position".to_owned()));
    assert_eq!(summary.plan.state, "failed");
    let companies: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM companies WHERE installation_id=? AND name='Empresa Teste'",
    )
    .bind(installation)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(companies, 1, "efeito concluído não pode ser desfeito");
    let positions: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM positions WHERE name='Analista'")
        .fetch_one(app.database().pool())
        .await
        .unwrap();
    assert_eq!(positions, 0);

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn explicit_cancellation_preserves_completed_steps_and_permits_new_plan() {
    let (app, path, session, user) = setup("cancel", "Crie a empresa e o departamento.").await;
    let installation = &app.config().installation_id;
    let calls = two_step_calls();
    let prepared = plan::prepare(
        app.database().pool(),
        installation,
        &calls,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    let created = store::create_plan(
        app.database().pool(),
        installation,
        &session,
        &user,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    let authorized = store::authorize_plan(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &created.id,
        &prepared.fingerprint,
        true,
        1,
        ok_session(),
    )
    .await
    .unwrap();
    store::start_plan(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
        &prepared.fingerprint,
    )
    .await
    .unwrap();

    let steps = store::load_steps(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
    )
    .await
    .unwrap();
    let result = json!({"id":"company-concluida","name":"Empresa Teste","status":"created"});
    let message = history::append_tool_result_message(
        app.database().pool(),
        installation,
        &session,
        &steps[0].tool_call_id,
        &result,
    )
    .await
    .unwrap();
    store::complete_step(
        app.database().pool(),
        installation,
        &authorized.id,
        &steps[0].id,
        &result,
        &message.id,
    )
    .await
    .unwrap();

    let cancelled = store::cancel_plan(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &authorized.id,
        "Cancelamento explícito",
    )
    .await
    .unwrap();
    assert_eq!(cancelled.state, "cancelled");
    let steps = store::load_steps(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
    )
    .await
    .unwrap();
    assert_eq!(steps[0].state, "executed");
    assert_eq!(steps[1].state, "cancelled");

    let replacement = store::create_plan(
        app.database().pool(),
        installation,
        &session,
        &user,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    assert_ne!(replacement.id, authorized.id);
    assert_eq!(replacement.state, "awaiting_authorization");

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn cancellation_signal_stops_execution_before_any_step() {
    let (app, path, session, user) = setup("signal", "Crie a empresa e o departamento.").await;
    let installation = &app.config().installation_id;
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &two_step_calls()).await;
    let (_tx, cancelled) = tokio::sync::watch::channel(true);
    let summary = executor::execute_authorized(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &authorized.id,
        authorized.authorized_fingerprint.as_deref().unwrap(),
        cancelled,
        |_, _| async { Ok(String::new()) },
        ok_session(),
    )
    .await
    .unwrap();
    assert_eq!(summary.executed, 0);
    assert_eq!(summary.plan.state, "cancelled");
    let steps = store::load_steps(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
    )
    .await
    .unwrap();
    assert!(steps.iter().all(|step| step.state == "cancelled"));

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn cancellation_signal_after_pause_invalidates_linked_proposal() {
    let (app, path, session, user) = setup("signal-pending", "Crie uma empresa.").await;
    let installation = &app.config().installation_id;
    let calls = vec![two_step_calls()[0].clone()];
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &calls).await;
    let fingerprint = authorized.authorized_fingerprint.as_deref().unwrap();

    let paused = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    assert_eq!(paused.plan.state, "authorized");
    let proposal_id = pending_proposal_id(&app, &session, &authorized.id)
        .await
        .expect("proposta pendente vinculada ao plano");

    let (_tx, cancelled) = tokio::sync::watch::channel(true);
    let summary = executor::execute_authorized(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &authorized.id,
        fingerprint,
        cancelled,
        |_, _| async { Ok(String::new()) },
        ok_session(),
    )
    .await
    .unwrap();
    assert_eq!(summary.plan.state, "cancelled");
    assert_eq!(summary.executed, 0);

    let lifecycle: String = sqlx::query_scalar(
        "SELECT lifecycle_status FROM chat_organization_proposals \
         WHERE id=? AND installation_id=?",
    )
    .bind(&proposal_id)
    .bind(installation)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(lifecycle, "cancelled");
    assert!(chat_tools::decide(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &proposal_id,
        true,
    )
    .await
    .is_err());

    let tool_results: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_messages WHERE installation_id=? AND session_id=? \
         AND tool_call_id='call-org'",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(tool_results, 1, "cancelamento não duplica tool result");

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn interrupted_plan_resumes_without_repeating_completed_step() {
    let (app, path, session, user) = setup("resume", "Crie a empresa e o departamento.").await;
    let installation = &app.config().installation_id;
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &two_step_calls()).await;
    let fingerprint = authorized.authorized_fingerprint.as_deref().unwrap();

    // Primeira passagem: a proposta é criada e o plano pausa.
    let summary = run_plan_once(&app, &session, &authorized.id, fingerprint, "Retomado.").await;
    assert_eq!(summary.executed, 0);
    assert_eq!(summary.plan.state, "authorized");
    assert!(approve_pending_step(&app, &session, &authorized.id).await);

    // Segunda passagem: a empresa é efetivada e o departamento pausa.
    let summary = run_plan_once(&app, &session, &authorized.id, fingerprint, "Retomado.").await;
    assert_eq!(summary.executed, 1);
    assert_eq!(summary.plan.state, "authorized");
    assert!(approve_pending_step(&app, &session, &authorized.id).await);

    // Terceira passagem: só a etapa pendente é concluída.
    let summary = run_plan_once(&app, &session, &authorized.id, fingerprint, "Retomado.").await;
    assert_eq!(summary.executed, 1);
    assert_eq!(summary.plan.state, "completed");

    let resumed_steps = store::load_steps(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
    )
    .await
    .unwrap();
    assert_eq!(resumed_steps[0].state, "executed");
    assert_eq!(
        resumed_steps[0].attempts, 2,
        "etapa concluída não é repetida"
    );
    assert_eq!(resumed_steps[1].state, "executed");
    assert_eq!(resumed_steps[1].attempts, 2);

    // Um resultado por chamada, mesmo com várias retomadas.
    let tool_results: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_messages WHERE installation_id=? AND session_id=? \
         AND tool_call_id IS NOT NULL",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(tool_results, 2);

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn tool_history_is_compatible_with_nvidia_protocol() {
    let (app, path, session, _user) = setup("history", "Solicite uma ação.").await;
    let installation = &app.config().installation_id;
    let calls = vec![two_step_calls()[0].clone()];
    let request =
        history::append_tool_call_message(app.database().pool(), installation, &session, &calls)
            .await
            .unwrap();
    assert!(request.tool_calls_json.is_some());
    let result = history::append_tool_result_message(
        app.database().pool(),
        installation,
        &session,
        &calls[0].id,
        &json!({"id":"company-history","name":"Empresa Teste"}),
    )
    .await
    .unwrap();
    assert_eq!(result.tool_call_id.as_deref(), Some("call-org"));

    let messages = chat::list_messages(app.database().pool(), installation, &session)
        .await
        .unwrap();
    let nvidia = chat::build_nvidia_messages(&messages);
    assert!(nvidia.iter().any(|message| {
        message.get("role").and_then(Value::as_str) == Some("tool")
            && message.get("tool_call_id").and_then(Value::as_str) == Some("call-org")
    }));
    assert!(nvidia.iter().any(|message| {
        message.get("role").and_then(Value::as_str) == Some("assistant")
            && message
                .get("tool_calls")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty())
    }));

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn pending_owner_proposal_pauses_plan_without_auto_approval() {
    let (app, path, session, user) = setup("pending", "Crie uma empresa.").await;
    let installation = &app.config().installation_id;
    let calls = vec![two_step_calls()[0].clone()];
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &calls).await;
    let (_tx, cancelled) = tokio::sync::watch::channel(false);
    let summary = executor::execute_authorized(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &authorized.id,
        authorized.authorized_fingerprint.as_deref().unwrap(),
        cancelled,
        |_, _| async { Ok("não deve chamar".to_owned()) },
        ok_session(),
    )
    .await
    .unwrap();

    assert_eq!(summary.plan.state, "authorized");
    assert_eq!(summary.executed, 0);
    assert!(summary.final_answer.is_none());
    let step = store::load_steps(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
    )
    .await
    .unwrap()
    .remove(0);
    assert_eq!(step.state, "authorized");
    let result: Value = serde_json::from_str(step.result_json.as_deref().unwrap()).unwrap();
    assert_eq!(result["status"], "pending");
    assert_eq!(result["requires_owner_approval"], true);

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn rejected_proposal_never_counts_as_executed_or_resolves_reference() {
    let (app, path, session, user) = setup("reject", "Crie a empresa e o departamento.").await;
    let installation = &app.config().installation_id;
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &two_step_calls()).await;
    let fingerprint = authorized.authorized_fingerprint.as_deref().unwrap();

    let paused = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    assert_eq!(paused.plan.state, "authorized");
    let proposal_id = pending_proposal_id(&app, &session, &authorized.id)
        .await
        .expect("proposta pendente vinculada à etapa");
    chat_tools::decide(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &proposal_id,
        false,
    )
    .await
    .unwrap();
    assert!(chat_tools::decide(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &proposal_id,
        true,
    )
    .await
    .is_err());

    let resumed = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    assert_eq!(resumed.failed, vec!["call-org".to_owned()]);
    assert!(resumed.skipped.contains(&"call-dept".to_owned()));
    assert_eq!(resumed.plan.state, "failed");
    assert_eq!(resumed.executed, 0);

    let companies: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM companies WHERE installation_id=? AND name='Empresa Teste'",
    )
    .bind(installation)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    let departments: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM departments WHERE name='Finanças'")
            .fetch_one(app.database().pool())
            .await
            .unwrap();
    assert_eq!(companies, 0);
    assert_eq!(departments, 0);

    let steps = store::load_steps(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
    )
    .await
    .unwrap();
    assert_eq!(steps[0].state, "failed");
    let result: Value = serde_json::from_str(steps[0].result_json.as_deref().unwrap()).unwrap();
    assert_eq!(result["status"], "failed", "recusa não é efeito efetivado");
    assert_eq!(steps[1].state, "skipped");

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn cancelled_proposal_never_counts_as_executed_or_resolves_reference() {
    let (app, path, session, user) =
        setup("reject-cancel", "Crie a empresa e o departamento.").await;
    let installation = &app.config().installation_id;
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &two_step_calls()).await;
    let fingerprint = authorized.authorized_fingerprint.as_deref().unwrap();

    let paused = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    assert_eq!(paused.plan.state, "authorized");
    assert!(cancel_pending_step(&app, &session, &authorized.id).await);
    let proposal_id = sqlx::query_scalar::<_, String>(
        "SELECT id FROM chat_organization_proposals WHERE installation_id=? AND session_id=?",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert!(chat_tools::decide(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &proposal_id,
        true,
    )
    .await
    .is_err());

    let resumed = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    assert_eq!(resumed.failed, vec!["call-org".to_owned()]);
    assert!(resumed.skipped.contains(&"call-dept".to_owned()));
    assert_eq!(resumed.plan.state, "failed");
    let companies: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM companies WHERE installation_id=? AND name='Empresa Teste'",
    )
    .bind(installation)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(companies, 0);

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn cancelling_plan_invalidates_linked_proposals_only_and_is_idempotent() {
    let (app, path, session, user) = setup("cancel-link", "Crie uma empresa.").await;
    let installation = &app.config().installation_id;
    let calls = vec![two_step_calls()[0].clone()];
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &calls).await;
    let fingerprint = authorized.authorized_fingerprint.as_deref().unwrap();
    let paused = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    assert_eq!(paused.plan.state, "authorized");
    let linked_id = pending_proposal_id(&app, &session, &authorized.id)
        .await
        .expect("proposta do plano pausado");
    let linked_plan_id: Option<String> = sqlx::query_scalar(
        "SELECT plan_id FROM chat_organization_proposals WHERE id=? AND installation_id=?",
    )
    .bind(&linked_id)
    .bind(installation)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(linked_plan_id.as_deref(), Some(authorized.id.as_str()));

    // Proposta independente, em outra sessão da mesma instalação.
    let independent = app
        .owner_create_chat("Proposta independente")
        .await
        .unwrap();
    let independent_user = app
        .owner_append_chat_message(&independent.id, "Crie outra organização.")
        .await
        .unwrap();
    chat_tools::propose(
        app.database().pool(),
        installation,
        &independent.id,
        &independent_user.id,
        "create_organization",
        &two_step_calls()[0].arguments.to_string(),
    )
    .await
    .unwrap();
    let independent_id = chat_tools::pending(app.database().pool(), installation, &independent.id)
        .await
        .unwrap()
        .unwrap()
        .id;

    let cancelled = store::cancel_plan(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &authorized.id,
        "Cancelamento com proposta pendente",
    )
    .await
    .unwrap();
    assert_eq!(cancelled.state, "cancelled");

    let linked_lifecycle: String = sqlx::query_scalar(
        "SELECT lifecycle_status FROM chat_organization_proposals WHERE id=? AND installation_id=?",
    )
    .bind(&linked_id)
    .bind(installation)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    let independent_lifecycle: String = sqlx::query_scalar(
        "SELECT lifecycle_status FROM chat_organization_proposals WHERE id=? AND installation_id=?",
    )
    .bind(&independent_id)
    .bind(installation)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(linked_lifecycle, "cancelled");
    assert_eq!(independent_lifecycle, "pending");
    assert!(chat_tools::decide(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &linked_id,
        true,
    )
    .await
    .is_err());
    assert!(
        chat_tools::pending(app.database().pool(), installation, &session)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        chat_tools::pending(app.database().pool(), installation, &independent.id)
            .await
            .unwrap()
            .unwrap()
            .id,
        independent_id
    );

    let messages_after_first: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_messages WHERE installation_id=? AND session_id=?",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    let again = store::cancel_plan(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &authorized.id,
        "Cancelamento repetido",
    )
    .await
    .unwrap();
    assert_eq!(again.state, "cancelled");
    let messages_after_second: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_messages WHERE installation_id=? AND session_id=?",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(
        messages_after_first, messages_after_second,
        "cancelamento idempotente não recria mensagens"
    );

    let (_tx, cancelled) = tokio::sync::watch::channel(false);
    assert!(executor::execute_authorized(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &authorized.id,
        authorized.authorized_fingerprint.as_deref().unwrap(),
        cancelled,
        |_, _| async { Ok(String::new()) },
        ok_session(),
    )
    .await
    .is_err());
    let messages_after_reexecution: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_messages WHERE installation_id=? AND session_id=?",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(
        messages_after_first, messages_after_reexecution,
        "plano cancelado não pode ser reexecutado nem duplicar tool results"
    );

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn authorization_is_not_persisted_when_session_validation_fails() {
    let (app, path, session, user) = setup("session-auth", "Crie uma empresa.").await;
    let installation = &app.config().installation_id;
    let calls = vec![two_step_calls()[0].clone()];
    let prepared = plan::prepare(
        app.database().pool(),
        installation,
        &calls,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    let created = store::create_plan(
        app.database().pool(),
        installation,
        &session,
        &user,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();

    let expired = || -> Result<()> { Err(TinaError::Unauthorized("sessão expirada".into())) };
    assert!(store::authorize_plan(
        app.database().pool(),
        installation,
        &app.config().owner_uuid,
        &session,
        &created.id,
        &prepared.fingerprint,
        true,
        1,
        expired,
    )
    .await
    .is_err());

    let plan = store::load_plan(app.database().pool(), installation, &session, &created.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plan.state, "awaiting_authorization");
    assert!(plan.authorized_fingerprint.is_none());
    assert!(
        store::plan_session_generation(app.database().pool(), installation, &created.id,)
            .await
            .unwrap()
            .is_none()
    );

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn owner_decide_plan_rejects_expired_session_before_authorizing() {
    let (app, path, session, user) = setup("decide-session", "Crie uma empresa.").await;
    let installation = &app.config().installation_id;
    let calls = vec![two_step_calls()[0].clone()];
    let prepared = plan::prepare(
        app.database().pool(),
        installation,
        &calls,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    let created = store::create_plan(
        app.database().pool(),
        installation,
        &session,
        &user,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();

    app.expire_owner_session_for_test().unwrap();
    assert!(app
        .owner_decide_plan(&session, &created.id, &prepared.fingerprint, true)
        .await
        .is_err());

    let stored = store::load_plan(app.database().pool(), installation, &session, &created.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state, "awaiting_authorization");
    assert!(stored.authorized_fingerprint.is_none());
    assert!(
        store::plan_session_generation(app.database().pool(), installation, &created.id,)
            .await
            .unwrap()
            .is_none()
    );

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn resume_rejects_plan_authorized_by_another_session_generation() {
    let (app, path, session, user) = setup("session-resume", "Crie uma empresa.").await;
    let installation = &app.config().installation_id;
    let calls = vec![two_step_calls()[0].clone()];
    let (authorized, _prepared) = create_authorized(&app, &session, &user, &calls).await;
    let generation =
        store::plan_session_generation(app.database().pool(), installation, &authorized.id)
            .await
            .unwrap();
    assert_eq!(generation, Some(1));

    app.expire_owner_session_for_test().unwrap();
    app.unlock_owner_for_test().unwrap();
    assert!(app
        .owner_resume_plan(&session, &authorized.id)
        .await
        .is_err());

    let plan = store::load_plan(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        plan.state, "authorized",
        "retomada inválida não inicia o plano"
    );

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn failed_step_can_be_retried_without_duplicating_tool_result() {
    let (app, path, session, user) = setup("retry", "Crie a empresa e o departamento.").await;
    let installation = &app.config().installation_id;

    let (authorized, _prepared) = create_authorized(&app, &session, &user, &two_step_calls()).await;
    let fingerprint = authorized.authorized_fingerprint.as_deref().unwrap();

    // A empresa é efetivada pelo proprietário; a etapa dependente ainda não.
    let prepared = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    assert_eq!(prepared.plan.state, "authorized");
    assert!(approve_pending_step(&app, &session, &authorized.id).await);

    // A empresa fica temporariamente indisponível: a etapa dependente falha
    // sem criar o departamento nem publicar efeito utilizável.
    sqlx::query(
        "UPDATE companies SET status='inactive' WHERE installation_id=? AND name='Empresa Teste'",
    )
    .bind(installation)
    .execute(app.database().pool())
    .await
    .unwrap();
    let first = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    assert_eq!(first.executed, 1);
    assert_eq!(first.failed, vec!["call-dept".to_owned()]);
    assert_eq!(first.plan.state, "failed");
    let contents: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM chat_messages WHERE installation_id=? AND session_id=? \
         AND tool_call_id='call-dept' ORDER BY rowid",
    )
    .bind(installation)
    .bind(&session)
    .fetch_all(app.database().pool())
    .await
    .unwrap();
    assert_eq!(contents.len(), 1);
    assert!(contents[0].contains("failed"));

    sqlx::query(
        "UPDATE companies SET status='active' WHERE installation_id=? AND name='Empresa Teste'",
    )
    .bind(installation)
    .execute(app.database().pool())
    .await
    .unwrap();

    // A etapa falha é tentada novamente: cria a proposta do departamento e
    // pausa para uma nova decisão explícita.
    let retry_paused = run_plan_once(&app, &session, &authorized.id, fingerprint, "").await;
    let retry_result: String = sqlx::query_scalar(
        "SELECT content FROM chat_messages WHERE installation_id=? AND session_id=? \
         AND tool_call_id='call-dept' ORDER BY rowid DESC LIMIT 1",
    )
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(
        retry_paused.plan.state, "authorized",
        "resultado da tentativa: {retry_result}"
    );
    assert_eq!(retry_paused.executed, 0);
    assert!(approve_pending_step(&app, &session, &authorized.id).await);
    let resumed = run_plan_once(&app, &session, &authorized.id, fingerprint, "Retomado.").await;
    assert_eq!(resumed.executed, 1);
    assert!(resumed.failed.is_empty());
    assert_eq!(resumed.plan.state, "completed");

    let steps = store::load_steps(
        app.database().pool(),
        installation,
        &session,
        &authorized.id,
    )
    .await
    .unwrap();
    assert_eq!(steps[0].state, "executed");
    assert_eq!(steps[0].attempts, 2, "etapa concluída não é repetida");
    assert_eq!(steps[1].state, "executed");
    assert_eq!(steps[1].attempts, 3, "somente a etapa falha é retryada");
    let contents: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM chat_messages WHERE installation_id=? AND session_id=? \
         AND tool_call_id='call-dept' ORDER BY rowid",
    )
    .bind(installation)
    .bind(&session)
    .fetch_all(app.database().pool())
    .await
    .unwrap();
    assert_eq!(contents.len(), 1, "retry atualiza a mensagem existente");
    assert!(
        contents[0].contains("approved"),
        "resultado final é o efetivado"
    );

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn tool_result_updates_are_scoped_to_installation_and_session() {
    let (app, path, session, _user) = setup("scope", "Registre uma ferramenta.").await;
    let installation = &app.config().installation_id;
    let other = app.owner_create_chat("Outra sessão").await.unwrap();
    let pending = json!({"status": "pending", "tool_call_id": "call-isolado"});
    let message = history::append_tool_result_message(
        app.database().pool(),
        installation,
        &session,
        "call-isolado",
        &pending,
    )
    .await
    .unwrap();
    let approved = json!({"status": "approved", "tool_call_id": "call-isolado"});

    assert!(history::update_tool_result_message(
        app.database().pool(),
        installation,
        &other.id,
        &message.id,
        &approved,
    )
    .await
    .is_err());
    assert!(history::update_tool_result_message(
        app.database().pool(),
        "outra-instalacao",
        &session,
        &message.id,
        &approved,
    )
    .await
    .is_err());

    let updated = history::update_tool_result_message(
        app.database().pool(),
        installation,
        &session,
        &message.id,
        &approved,
    )
    .await
    .unwrap();
    assert_eq!(updated.id, message.id);
    assert_eq!(updated.tool_call_id.as_deref(), Some("call-isolado"));
    let stored: String = sqlx::query_scalar(
        "SELECT content FROM chat_messages WHERE id=? AND installation_id=? AND session_id=?",
    )
    .bind(&message.id)
    .bind(installation)
    .bind(&session)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(stored, approved.to_string());

    let other_results: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chat_messages WHERE installation_id=? AND session_id=? \
         AND tool_call_id IS NOT NULL",
    )
    .bind(installation)
    .bind(&other.id)
    .fetch_one(app.database().pool())
    .await
    .unwrap();
    assert_eq!(other_results, 0, "sessão alheia não recebe tool result");

    drop(app);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn plan_event_rejects_plan_from_another_installation() {
    let (app, path, session, user) =
        setup("event-scope", "Quero criar uma empresa e um departamento").await;
    let installation = app.config().installation_id.clone();
    let calls = two_step_calls();
    let prepared = plan::prepare(
        app.database().pool(),
        &installation,
        &calls,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();
    history::append_tool_call_message(app.database().pool(), &installation, &session, &calls)
        .await
        .unwrap();
    let created = store::create_plan(
        app.database().pool(),
        &installation,
        &session,
        &user,
        &prepared,
        plan::PlanLimits::default(),
    )
    .await
    .unwrap();

    let count_events = || async {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM chat_tool_plan_events WHERE plan_id = ?")
            .bind(&created.id)
            .fetch_one(app.database().pool())
            .await
            .unwrap()
    };
    let before = count_events().await;

    let result = store::record_event(
        app.database().pool(),
        &created.id,
        "installation-estranha",
        "evento-injetado",
        &json!({"origem": "cross-installation"}),
    )
    .await;

    assert!(
        result.is_err(),
        "evento de outra instalação deve ser negado"
    );
    assert_eq!(count_events().await, before);

    drop(app);
    let _ = std::fs::remove_file(path);
}
