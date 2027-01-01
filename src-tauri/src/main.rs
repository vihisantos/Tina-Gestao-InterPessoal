//! Ponto de entrada definitivo da Tina: aplicação desktop Tauri 2.
//!
//! Todo o backend reside neste binário mais o crate `tina` (`src/`).
//! Não existe servidor HTTP/WebSocket: a comunicação usa comandos e eventos
//! nativos do Tauri.

mod commands;

use serde::Serialize;
use tauri::{Emitter, Manager, State};
use tina::TinaApp;

/// Informações reais do bootstrap, lidas do estado local da aplicação.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BootstrapInfo {
    version: String,
    database_path: String,
    database_ready: bool,
    message: String,
    installation_id: String,
}

/// Retorna o estado real da instalação Tina.
#[tauri::command]
fn bootstrap(app: State<'_, TinaApp>) -> Result<BootstrapInfo, String> {
    let authenticated = app
        .owner_unlocked()
        .map_err(|e| e.ipc_message("inicialização"))?;
    Ok(BootstrapInfo {
        version: tina::VERSION.to_string(),
        database_path: if authenticated {
            app.config().database_path.to_string_lossy().into_owned()
        } else {
            "Protegido até o login".into()
        },
        database_ready: true,
        message: "Tina inicializada localmente".to_string(),
        installation_id: if authenticated {
            app.config().installation_id.clone()
        } else {
            String::new()
        },
    })
}

/// Comando mínimo para verificar a ponte frontend ↔ Rust.
#[tauri::command]
fn ping() -> String {
    "pong".to_string()
}

#[cfg(test)]
mod ping_tests {
    use super::ping;

    #[test]
    fn ping_responde_pong() {
        assert_eq!(ping(), "pong");
    }
}

#[tauri::command]
async fn chat_create(
    app: State<'_, TinaApp>,
    title: String,
    request_id: String,
) -> Result<tina::infra::chat::ChatSession, String> {
    app.owner_create_chat_with_id(&request_id, &title)
        .await
        .map_err(|e| e.ipc_message("chat"))
}

#[tauri::command]
async fn chat_list(app: State<'_, TinaApp>) -> Result<Vec<tina::infra::chat::ChatSession>, String> {
    app.owner_list_chats()
        .await
        .map_err(|e| e.ipc_message("chat"))
}

/// Estado da sessão única de 24h da Tina: ativa, arquivadas e
/// abertura proativa quando há pendência real e nenhuma sessão ativa.
#[tauri::command]
async fn tina_session_state(
    app: State<'_, TinaApp>,
) -> Result<tina::infra::chat::TinaSessionState, String> {
    app.owner_tina_session_state()
        .await
        .map_err(|e| e.ipc_message("chat"))
}

/// Continua uma sessão arquivada da Tina numa sessão nova vinculada.
#[tauri::command]
async fn tina_continue_session(
    app: State<'_, TinaApp>,
    session_id: String,
) -> Result<tina::infra::chat::ChatSession, String> {
    app.owner_continue_tina_session(&session_id)
        .await
        .map_err(|e| e.ipc_message("chat"))
}

#[tauri::command]
async fn chat_rename(
    app: State<'_, TinaApp>,
    session_id: String,
    title: String,
) -> Result<tina::infra::chat::ChatSession, String> {
    app.owner_rename_chat(&session_id, &title)
        .await
        .map_err(|e| e.ipc_message("chat"))
}

#[tauri::command]
async fn chat_history(
    app: State<'_, TinaApp>,
    session_id: String,
) -> Result<Vec<tina::infra::chat::ChatMessage>, String> {
    app.owner_chat_messages(&session_id)
        .await
        .map_err(|e| e.ipc_message("chat"))
}

#[tauri::command]
async fn chat_append(
    app: State<'_, TinaApp>,
    session_id: String,
    content: String,
    request_id: String,
) -> Result<tina::infra::chat::ChatMessage, String> {
    app.owner_append_chat_with_id(&session_id, &request_id, &content)
        .await
        .map_err(|e| e.ipc_message("chat"))
}

#[tauri::command]
fn chat_set_key(app: State<'_, TinaApp>, key: String) -> Result<(), String> {
    app.owner_set_nvidia_key(&key)
        .map_err(|e| e.ipc_message("chave NVIDIA"))
}

#[tauri::command]
async fn run_employee(
    app: State<'_, TinaApp>,
    employee_id: String,
    task: String,
    require_review: Option<bool>,
    required_skill_ids: Option<Vec<String>>,
) -> Result<serde_json::Value, String> {
    use tina::infra::employee_runtime::EmployeeRunOutcome;
    // Competência declarada (#22): ids de habilidade requeridos
    // declarados pelo proprietário na tela; o backend confere o
    // vínculo vigente antes da inferência e registra o reporte
    // `missing_skill` ao supervisor quando falta.
    let outcome = app
        .owner_run_employee_declared(
            &employee_id,
            &task,
            &required_skill_ids.unwrap_or_default(),
            require_review.unwrap_or(false),
        )
        .await
        .map_err(|e| e.ipc_message("execução do funcionário"))?;
    Ok(match outcome {
        EmployeeRunOutcome::Delivered(run) => serde_json::json!({
            "status": "delivered",
            "run": run,
        }),
        EmployeeRunOutcome::AwaitingReview { review_id } => serde_json::json!({
            "status": "awaitingReview",
            "reviewId": review_id,
        }),
    })
}

#[tauri::command]
async fn nvidia_models(app: State<'_, TinaApp>) -> Result<Vec<String>, String> {
    app.owner_nvidia_models()
        .await
        .map_err(|e| e.ipc_message("modelos NVIDIA"))
}

#[tauri::command]
async fn nvidia_evaluate_model(
    app: State<'_, TinaApp>,
    model: String,
) -> Result<tina::infra::nvidia_evaluation::ModelEvaluation, String> {
    app.owner_evaluate_nvidia_model(&model)
        .await
        .map_err(|e| e.ipc_message("avaliação de modelo NVIDIA"))
}

#[tauri::command]
fn chat_has_key(app: State<'_, TinaApp>) -> Result<bool, String> {
    app.owner_has_nvidia_key()
        .map_err(|e| e.ipc_message("chave NVIDIA"))
}

#[tauri::command]
fn chat_delete_key(app: State<'_, TinaApp>) -> Result<(), String> {
    app.owner_delete_nvidia_key()
        .map_err(|e| e.ipc_message("chave NVIDIA"))
}

/// Resumo de pendências reais da abertura do chat (issue #21):
/// contagens das filas aguardando o proprietário, com sessão e
/// instalação resolvidas no backend. Nenhum conteúdo retido de
/// revisão atravessa este IPC.
#[tauri::command]
async fn chat_pending_summary(
    app: State<'_, TinaApp>,
) -> Result<tina::infra::chat::ChatPendingSummary, String> {
    // N3 (#169): o resumo conta sete filas de pendências, não só
    // propostas; a área nomeada no erro é "pendências".
    app.owner_chat_pending_summary()
        .await
        .map_err(|e| e.ipc_message("pendências"))
}

#[tauri::command]
fn chat_limits(app: State<'_, TinaApp>) -> Result<tina::infra::chat::ChatLimits, String> {
    app.require_owner(tina::core::authorization::Operation::Read)
        .map_err(|e| e.ipc_message("chat"))?;
    Ok(app.chat_limits())
}

/// Aprova o modelo executável de um funcionário. Instalação, sessão e
/// proprietário são resolvidos no backend; o IPC envia apenas seletores.
#[tauri::command]
async fn chat_approve_agent_model(
    app: State<'_, TinaApp>,
    employee_id: String,
    company_id: String,
    department_id: String,
    position_id: String,
    nvidia_model_id: String,
    justification: String,
) -> Result<tina::infra::ApprovedAgentModelProfile, String> {
    app.owner_approve_agent_model(
        &employee_id,
        &company_id,
        &department_id,
        &position_id,
        &nvidia_model_id,
        &justification,
    )
    .await
    .map_err(|e| e.ipc_message("modelo do funcionário"))
}

/// Modelo executável já aprovado, fail-closed, para o funcionário informado.
#[tauri::command]
async fn chat_employee_approved_model(
    app: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Option<tina::infra::ApprovedAgentModelProfile>, String> {
    app.approved_agent_model_for_employee(&employee_id)
        .await
        .map_err(|e| e.ipc_message("modelo do funcionário"))
}

/// Recomendação de modelo NVIDIA para o funcionário (#22). Somente
/// sugestão: escopo e sinais são resolvidos no backend a partir do
/// funcionário, e nada é aprovado por este comando.
#[tauri::command]
async fn chat_recommend_agent_model(
    app: State<'_, TinaApp>,
    employee_id: String,
) -> Result<tina::infra::AgentModelRecommendation, String> {
    app.owner_recommend_agent_model(&employee_id)
        .await
        .map_err(|e| e.ipc_message("modelo do funcionário"))
}

/// Apenas URLs web explícitas, sem credenciais ou caracteres de controle.
fn validate_external_url(input: &str) -> Result<tauri::Url, String> {
    let invalid = || "Link externo inválido ou não permitido.".to_string();
    if input.len() > 8192
        || input.chars().any(|c| c.is_control() || c.is_whitespace())
        || input.contains('\\')
        || !(input.starts_with("https://") || input.starts_with("http://"))
    {
        return Err(invalid());
    }
    let url = tauri::Url::parse(input).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    Ok(url)
}

#[cfg(target_os = "windows")]
fn open_external_url(url: &tauri::Url) -> Result<(), String> {
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
    let target: Vec<u16> = url.as_str().encode_utf16().chain(Some(0)).collect();
    // SAFETY: strings UTF-16 terminadas em NUL permanecem válidas na chamada.
    // A URL foi validada e é entregue diretamente ao Windows, sem cmd/PowerShell.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    if result <= 32 {
        return Err("Não foi possível abrir o navegador padrão.".into());
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn open_external_url(_url: &tauri::Url) -> Result<(), String> {
    Err("Abertura de links disponível apenas no Windows.".into())
}

/// Abre somente links web, após clique do proprietário autenticado.
#[tauri::command]
fn chat_open_link(app: State<'_, TinaApp>, url: String) -> Result<(), String> {
    app.require_owner(tina::core::authorization::Operation::Read)
        .map_err(|e| e.ipc_message("chat"))?;
    let url = validate_external_url(&url)?;
    open_external_url(&url)
}

#[cfg(test)]
mod external_link_tests {
    use super::validate_external_url;

    #[test]
    fn only_explicit_web_urls_are_accepted() {
        for value in [
            "https://github.com/",
            "http://example.com/path?a=1&b=2",
            "https://example.com/arquivo%20com%20espaco",
        ] {
            assert!(validate_external_url(value).is_ok(), "{value}");
        }
        for value in [
            "file:///C:/Windows",
            "javascript:alert(1)",
            "data:text/html,hello",
            "ms-settings:",
            "//example.com",
            "https://",
            "https://user:password@example.com",
            "https://example.com\\path",
            "https://example.com/\n",
            " https://example.com",
        ] {
            assert!(validate_external_url(value).is_err(), "{value}");
        }
    }
}

struct ActiveRun {
    id: String,
    cancel: tokio::sync::watch::Sender<bool>,
    receiver: Option<tokio::sync::watch::Receiver<bool>>,
}

#[derive(Default)]
struct ChatRun(std::sync::Mutex<Option<ActiveRun>>);

impl ChatRun {
    fn prepare(&self, id: String) -> Result<(), String> {
        let mut active = self.0.lock().map_err(|_| "estado de chat indisponível")?;
        if active.is_some() {
            return Err("já existe uma geração ativa".into());
        }
        let (cancel, receiver) = tokio::sync::watch::channel(false);
        *active = Some(ActiveRun {
            id,
            cancel,
            receiver: Some(receiver),
        });
        Ok(())
    }

    fn claim(&self, id: &str) -> Result<tokio::sync::watch::Receiver<bool>, String> {
        let mut active = self.0.lock().map_err(|_| "estado de chat indisponível")?;
        active
            .as_mut()
            .filter(|entry| entry.id == id)
            .and_then(|entry| entry.receiver.take())
            .ok_or_else(|| "geração inexistente ou já iniciada".into())
    }

    fn cancel(&self, id: Option<&str>) -> Result<(), String> {
        let mut active = self.0.lock().map_err(|_| "estado de chat indisponível")?;
        if let Some(entry) = active.as_ref() {
            if id.is_none_or(|id| entry.id == id) {
                let _ = entry.cancel.send(true);
                if entry.receiver.is_some() {
                    *active = None;
                }
            }
        }
        Ok(())
    }
}

struct ChatRunGuard<'a>(&'a ChatRun, &'a str);
impl Drop for ChatRunGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0 .0.lock() {
            if active.as_ref().is_some_and(|entry| entry.id == self.1) {
                *active = None;
            }
        }
    }
}

#[tauri::command]
fn chat_prepare(
    app: State<'_, TinaApp>,
    run: State<'_, ChatRun>,
    run_id: String,
) -> Result<(), String> {
    app.require_owner(tina::core::authorization::Operation::Write)
        .map_err(|e| e.ipc_message("chat"))?;
    run.prepare(run_id)
}

#[tauri::command]
async fn chat_generate(
    app: State<'_, TinaApp>,
    run: State<'_, ChatRun>,
    session_id: String,
    run_id: String,
    on_delta: tauri::ipc::Channel<String>,
) -> Result<tina::infra::chat::ChatMessage, String> {
    let rx = run.claim(&run_id)?;
    let _guard = ChatRunGuard(run.inner(), &run_id);
    app.require_owner(tina::core::authorization::Operation::Write)
        .map_err(|e| e.ipc_message("chat"))?;
    app.owner_generate_chat(&session_id, rx, |delta| {
        on_delta
            .send(delta.to_owned())
            .map_err(|_| tina::TinaError::Other("canal de chat encerrado".into()))
    })
    .await
    .map_err(|e| e.ipc_message("chat"))
}

#[tauri::command]
async fn chat_pending_department(
    app: State<'_, TinaApp>,
    session_id: String,
) -> Result<Option<tina::infra::chat_tools::DepartmentProposal>, String> {
    app.owner_pending_department(&session_id)
        .await
        .map_err(|e| e.ipc_message("departamentos"))
}

#[tauri::command]
async fn chat_decide_department(
    app: State<'_, TinaApp>,
    session_id: String,
    proposal_id: String,
    approved: bool,
) -> Result<tina::infra::chat::ChatMessage, String> {
    app.owner_decide_department(&session_id, &proposal_id, approved)
        .await
        .map_err(|e| e.ipc_message("departamentos"))
}

#[tauri::command]
fn list_tool_catalog(
    app: State<'_, TinaApp>,
) -> Result<Vec<tina::infra::tool_access::ToolEntry>, String> {
    app.owner_tool_catalog()
        .map_err(|e| e.ipc_message("ferramentas"))
}

#[tauri::command]
async fn list_tool_grants(
    app: State<'_, TinaApp>,
) -> Result<Vec<tina::infra::tool_access::ToolGrant>, String> {
    app.owner_tool_grants()
        .await
        .map_err(|e| e.ipc_message("ferramentas"))
}

#[tauri::command]
async fn change_tool_access(
    app: State<'_, TinaApp>,
    employee_id: String,
    action: String,
    key: String,
) -> Result<(), String> {
    app.owner_change_tool_access(&employee_id, &action, &key)
        .await
        .map_err(|e| e.ipc_message("ferramentas"))
}

#[tauri::command]
async fn chat_cancel_proposal(
    app: State<'_, TinaApp>,
    session_id: String,
    proposal_id: String,
) -> Result<tina::infra::chat::ChatMessage, String> {
    app.owner_cancel_proposal(&session_id, &proposal_id)
        .await
        .map_err(|e| e.ipc_message("propostas"))
}

#[tauri::command]
async fn chat_pending_plan(
    app: State<'_, TinaApp>,
    session_id: String,
) -> Result<Option<tina::orchestration::plan::PlanCard>, String> {
    app.owner_pending_plan(&session_id)
        .await
        .map_err(|e| e.ipc_message("planos"))
}

#[tauri::command]
async fn chat_decide_plan(
    app: State<'_, TinaApp>,
    session_id: String,
    plan_id: String,
    fingerprint: String,
    approved: bool,
) -> Result<tina::PlanDecision, String> {
    app.owner_decide_plan(&session_id, &plan_id, &fingerprint, approved)
        .await
        .map_err(|e| e.ipc_message("planos"))
}

#[tauri::command]
async fn chat_resume_plan(
    app: State<'_, TinaApp>,
    session_id: String,
    plan_id: String,
) -> Result<tina::PlanDecision, String> {
    app.owner_resume_plan(&session_id, &plan_id)
        .await
        .map_err(|e| e.ipc_message("planos"))
}

#[tauri::command]
async fn chat_cancel_plan(
    app: State<'_, TinaApp>,
    session_id: String,
    plan_id: String,
    reason: String,
) -> Result<tina::PlanDecision, String> {
    app.owner_cancel_plan(&session_id, &plan_id, &reason)
        .await
        .map_err(|e| e.ipc_message("planos"))
}

#[tauri::command]
async fn chat_supersede_plan(
    app: State<'_, TinaApp>,
    session_id: String,
    plan_id: String,
    reason: String,
) -> Result<tina::PlanDecision, String> {
    app.owner_supersede_plan(&session_id, &plan_id, &reason)
        .await
        .map_err(|e| e.ipc_message("planos"))
}

#[tauri::command]
fn chat_cancel(
    app: State<'_, TinaApp>,
    run: State<'_, ChatRun>,
    run_id: String,
) -> Result<(), String> {
    app.require_owner(tina::core::authorization::Operation::Write)
        .map_err(|e| e.ipc_message("chat"))?;
    run.cancel(Some(&run_id))
}

#[cfg(test)]
mod chat_run_tests {
    use super::*;

    #[test]
    fn cancellation_before_claim_and_stale_cancellation_are_safe() {
        let run = ChatRun::default();
        run.prepare("first".into()).unwrap();
        run.cancel(Some("first")).unwrap();
        assert!(run.claim("first").is_err());
        run.prepare("second".into()).unwrap();
        run.cancel(Some("first")).unwrap();
        let receiver = run.claim("second").unwrap();
        assert!(!*receiver.borrow());
        assert!(run.claim("second").is_err());
        run.cancel(None).unwrap();
        assert!(*receiver.borrow());
        drop(ChatRunGuard(&run, "second"));
        assert!(run.prepare("third".into()).is_ok());
    }

    #[test]
    fn cancel_after_claim_signals_generation_and_next_run_can_start() {
        // Cancelar com a geração já reivindicada sinaliza o receptor
        // da geração ativa; ao fim dela, nenhuma geração fantasma
        // fica registrada e a próxima pode começar.
        let run = ChatRun::default();
        run.prepare("active".into()).unwrap();
        let receiver = run.claim("active").unwrap();
        assert!(!*receiver.borrow());
        run.cancel(Some("active")).unwrap();
        assert!(*receiver.borrow());
        // A mesma geração não pode ser reivindicada de novo.
        assert!(run.claim("active").is_err());
        drop(ChatRunGuard(&run, "active"));
        run.prepare("next".into()).unwrap();
        let next_receiver = run.claim("next").unwrap();
        assert!(!*next_receiver.borrow());
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let tina_app = tauri::async_runtime::block_on(TinaApp::initialize())
                .map_err(|error| error.to_string())?;

            app.manage(tina_app);
            app.manage(ChatRun::default());

            if let Some(window) = app.get_webview_window("main") {
                window.emit("tina://ready", ())?;
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            ping,
            chat_create,
            commands::create_employee_chat,
            commands::start_employee_chat,
            commands::continue_employee_chat,
            commands::reopen_employee_chat,
            commands::archive_employee_chat,
            commands::list_employee_chats,
            commands::rename_employee_chat,
            commands::employee_chat_history,
            commands::employee_chat_append,
            commands::employee_chat_append_reply,
            chat_list,
            tina_session_state,
            tina_continue_session,
            commands::group_chat_open,
            commands::group_chat_history,
            commands::group_chat_append,
            commands::group_chat_append_reply,
            chat_history,
            chat_rename,
            chat_append,
            chat_prepare,
            chat_generate,
            chat_pending_department,
            chat_decide_department,
            chat_pending_plan,
            chat_decide_plan,
            chat_resume_plan,
            chat_cancel_plan,
            chat_supersede_plan,
            list_tool_catalog,
            list_tool_grants,
            change_tool_access,
            chat_cancel_proposal,
            chat_cancel,
            chat_limits,
            chat_pending_summary,
            chat_approve_agent_model,
            chat_employee_approved_model,
            chat_recommend_agent_model,
            chat_open_link,
            chat_set_key,
            chat_has_key,
            nvidia_models,
            run_employee,
            nvidia_evaluate_model,
            chat_delete_key,
            commands::owner_status,
            commands::create_owner_account,
            commands::sign_in_owner,
            commands::recover_owner_access,
            commands::change_owner_password,
            commands::regenerate_owner_recovery_key,
            commands::reset_owner_access,
            commands::lock_owner,
            commands::list_companies,
            commands::get_company,
            commands::create_company,
            commands::update_company,
            commands::archive_company,
            commands::list_departments,
            commands::get_department,
            commands::create_department,
            commands::update_department,
            commands::archive_department,
            commands::list_positions,
            commands::get_position,
            commands::create_position,
            commands::update_position,
            commands::archive_position,
            commands::create_employee,
            commands::get_employee,
            commands::list_employee_directory,
            commands::list_employees_by_company,
            commands::list_employees_by_department,
            commands::update_employee,
            commands::update_employee_responsibilities,
            commands::change_employee_position,
            commands::assign_employee_supervisor,
            commands::deactivate_employee,
            commands::reactivate_employee,
            commands::list_employee_memories,
            commands::list_pending_employee_memories,
            commands::employee_memory_history,
            commands::propose_employee_memory,
            commands::extract_employee_memory_from_chat,
            commands::approve_employee_memory,
            commands::reject_employee_memory,
            commands::revoke_employee_memory,
            commands::list_performance_reviews,
            commands::performance_review_detail,
            commands::performance_outcome_counts,
            commands::create_performance_review,
            commands::add_performance_evidence,
            commands::add_performance_criterion,
            commands::complete_performance_review,
            commands::supersede_performance_review,
            commands::generate_performance_draft,
            commands::performance_central_metrics,
            commands::list_employee_record_history,
            commands::list_employee_current_records,
            commands::append_employee_record,
            commands::transfer_employee_company,
            commands::list_employee_company_transfers,
            commands::list_transfer_targets,
            commands::list_skill_library,
            commands::list_employee_skills,
            commands::create_skill,
            commands::create_skill_version,
            commands::transition_skill_version,
            commands::validate_skill_version,
            commands::assign_employee_skill,
            commands::unassign_employee_skill,
            commands::list_position_skills,
            commands::add_position_skill,
            commands::remove_position_skill,
            commands::list_agent_audit_events,
            commands::list_agent_refusals,
            commands::verify_agent_audit_history,
            commands::employee_credential_status,
            commands::provision_employee_credential,
            commands::revoke_employee_credential,
            commands::list_company_operational_states,
            commands::employee_operational_state,
            commands::transition_employee_state,
            commands::employee_operational_history,
            commands::employee_responsibility,
            commands::employee_execution_review,
            commands::list_company_execution_reviews,
            commands::decide_execution_review,
            commands::delivered_review_content,
            commands::execution_review_state,
            commands::file_capacity_report,
            commands::list_company_capacity_reports,
            commands::resolve_capacity_report,
            commands::create_hiring_request,
            commands::list_company_hiring_requests,
            commands::decide_hiring_request,
            commands::create_delegation,
            commands::list_company_delegations,
            commands::transition_delegation,
            commands::route_demand,
            commands::supervision_central_metrics,
            commands::backup_pick_export_path,
            commands::backup_pick_import_path,
            commands::backup_export,
            commands::backup_validate,
            commands::backup_import,
            commands::backup_restart_app,
            commands::create_scheduled_task,
            commands::list_scheduled_tasks,
            commands::pause_scheduled_task,
            commands::resume_scheduled_task,
            commands::remove_scheduled_task,
            commands::scheduled_task_runs,
            commands::claim_due_scheduled_tasks,
            commands::dispatch_due_scheduled_tasks,
            commands::cancel_scheduled_task_run
        ])
        .run(tauri::generate_context!())
        .expect("erro ao iniciar a aplicação desktop Tina");
}
