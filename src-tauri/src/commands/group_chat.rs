//! Commands Tauri da conversa de grupo por setor.

use tauri::State;
use tina::{
    group_chat::{GroupChatMessage, GroupChatSession},
    TinaApp,
};

/// Abre (criando se preciso) o grupo ativo do setor.
#[tauri::command]
pub async fn group_chat_open(
    state: State<'_, TinaApp>,
    department_id: String,
) -> Result<GroupChatSession, String> {
    state
        .owner_open_group_chat(&department_id)
        .await
        .map_err(|error| error.ipc_message("grupo do setor"))
}

/// Histórico do grupo com autoria real.
#[tauri::command]
pub async fn group_chat_history(
    state: State<'_, TinaApp>,
    department_id: String,
) -> Result<Vec<GroupChatMessage>, String> {
    state
        .owner_group_chat_messages(&department_id)
        .await
        .map_err(|error| error.ipc_message("grupo do setor"))
}

/// Mensagem do proprietário no grupo, idempotente por tentativa.
#[tauri::command]
pub async fn group_chat_append(
    state: State<'_, TinaApp>,
    department_id: String,
    message_id: String,
    content: String,
) -> Result<GroupChatMessage, String> {
    state
        .owner_append_group_chat_message(&department_id, &message_id, &content)
        .await
        .map_err(|error| error.ipc_message("grupo do setor"))
}

/// Resposta entregue de funcionário do setor, com autoria real.
#[tauri::command]
pub async fn group_chat_append_reply(
    state: State<'_, TinaApp>,
    department_id: String,
    employee_id: String,
    message_id: String,
    content: String,
) -> Result<GroupChatMessage, String> {
    state
        .owner_append_group_chat_reply(&department_id, &employee_id, &message_id, &content)
        .await
        .map_err(|error| error.ipc_message("grupo do setor"))
}
