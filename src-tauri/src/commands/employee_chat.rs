//! Commands Tauri para sessões persistentes de chat por funcionário (#76/#77).

use tauri::State;
use tina::{employee_chat::EmployeeChatSession, infra::chat::ChatMessage, TinaApp};

/// Cria a primeira sessão de chat para um funcionário ativo.
#[tauri::command]
pub async fn create_employee_chat(
    state: State<'_, TinaApp>,
    employee_id: String,
    title: String,
) -> Result<EmployeeChatSession, String> {
    state
        .owner_create_employee_chat(&employee_id, &title)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Arquiva a sessão ativa e cria uma nova sessão na mesma identidade.
#[tauri::command]
pub async fn start_employee_chat(
    state: State<'_, TinaApp>,
    employee_id: String,
    current_session_id: Option<String>,
) -> Result<EmployeeChatSession, String> {
    state
        .owner_start_employee_chat(&employee_id, current_session_id.as_deref())
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Cria uma nova sessão com vínculo explícito à sessão de origem.
#[tauri::command]
pub async fn continue_employee_chat(
    state: State<'_, TinaApp>,
    employee_id: String,
    source_session_id: String,
) -> Result<EmployeeChatSession, String> {
    state
        .owner_continue_employee_chat(&employee_id, &source_session_id)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Reabre uma sessão arquivada e arquiva a sessão ativa anterior.
#[tauri::command]
pub async fn reopen_employee_chat(
    state: State<'_, TinaApp>,
    employee_id: String,
    session_id: String,
) -> Result<EmployeeChatSession, String> {
    state
        .owner_reopen_employee_chat(&employee_id, &session_id)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Arquiva uma sessão sem apagar mensagens ou referências.
#[tauri::command]
pub async fn archive_employee_chat(
    state: State<'_, TinaApp>,
    employee_id: String,
    session_id: String,
) -> Result<EmployeeChatSession, String> {
    state
        .owner_archive_employee_chat(&employee_id, &session_id)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Lista sessões individuais vinculadas à identidade do funcionário.
#[tauri::command]
pub async fn list_employee_chats(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<EmployeeChatSession>, String> {
    state
        .owner_list_employee_chats(&employee_id)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Renomeia uma sessão sem alterar seu funcionário proprietário.
#[tauri::command]
pub async fn rename_employee_chat(
    state: State<'_, TinaApp>,
    employee_id: String,
    session_id: String,
    title: String,
) -> Result<EmployeeChatSession, String> {
    state
        .owner_rename_employee_chat(&employee_id, &session_id, &title)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Consulta mensagens apenas da sessão pertencente ao funcionário informado.
#[tauri::command]
pub async fn employee_chat_history(
    state: State<'_, TinaApp>,
    employee_id: String,
    session_id: String,
) -> Result<Vec<ChatMessage>, String> {
    state
        .owner_employee_chat_messages(&employee_id, &session_id)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Persiste mensagem do proprietário com chave idempotente fornecida pelo frontend.
#[tauri::command]
pub async fn employee_chat_append(
    state: State<'_, TinaApp>,
    employee_id: String,
    session_id: String,
    message_id: String,
    content: String,
) -> Result<ChatMessage, String> {
    state
        .owner_append_employee_chat_message(&employee_id, &session_id, &message_id, &content)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}

/// Persiste a resposta final do funcionário na sessão individual.
#[tauri::command]
pub async fn employee_chat_append_reply(
    state: State<'_, TinaApp>,
    employee_id: String,
    session_id: String,
    message_id: String,
    content: String,
) -> Result<ChatMessage, String> {
    state
        .owner_append_employee_chat_reply(&employee_id, &session_id, &message_id, &content)
        .await
        .map_err(|error| error.ipc_message("chat do funcionário"))
}
