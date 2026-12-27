//! IPC da tela de portão: conta local, kit de recuperação e reset.
//! Nenhum comando expõe a chave do cofre; a chave de recuperação só volta
//! uma única vez, na criação, na recuperação e na regeneração.

use serde::Serialize;
use tauri::State;
use tina::core::owner_auth::OwnerAuthError;
use tina::TinaApp;

/// Estado público da conta local e da sessão, sem segredos.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerStatusDto {
    configured: bool,
    unlocked: bool,
    display_name: Option<String>,
    locked_until: Option<i64>,
    attempts_remaining: Option<u32>,
    recovery_configured: bool,
    recovery_locked_until: Option<i64>,
    recovery_attempts_remaining: Option<u32>,
}

/// Resultado do reset de acesso: onde ficou o backup verificado.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerResetDto {
    backup_path: String,
}

/// Consulta estado da conta, bloqueio, tentativas e kit.
#[tauri::command]
pub async fn owner_status(state: State<'_, TinaApp>) -> Result<OwnerStatusDto, String> {
    let status = state
        .owner_status()
        .await
        .map_err(|e| e.ipc_message("autenticação"))?;
    Ok(OwnerStatusDto {
        configured: status.configured,
        unlocked: status.unlocked,
        display_name: status.display_name,
        locked_until: status.locked_until,
        attempts_remaining: status.attempts_remaining,
        recovery_configured: status.recovery_configured,
        recovery_locked_until: status.recovery_locked_until,
        recovery_attempts_remaining: status.recovery_attempts_remaining,
    })
}

/// Primeiro acesso: cadastra nome e senha, gera a chave do cofre e o kit.
/// Devolve a chave de recuperação uma única vez para a pessoa guardar.
#[tauri::command]
pub async fn create_owner_account(
    state: State<'_, TinaApp>,
    display_name: String,
    password: String,
) -> Result<String, String> {
    state
        .create_owner_account(&display_name, &password)
        .await
        .map_err(|e| e.ipc_message("autenticação"))
}

/// Autentica a senha. Erro estruturado e humanizado para o portão.
#[tauri::command]
pub async fn sign_in_owner(
    state: State<'_, TinaApp>,
    password: String,
) -> Result<(), OwnerAuthError> {
    state.sign_in_owner(&password).await
}

/// Recupera o acesso com a chave do kit e define senha nova.
/// Devolve a chave de recuperação nova, uma única vez.
#[tauri::command]
pub async fn recover_owner_access(
    state: State<'_, TinaApp>,
    recovery_key: String,
    new_password: String,
) -> Result<String, OwnerAuthError> {
    state
        .recover_owner_access(&recovery_key, &new_password)
        .await
}

/// Troca a senha com a senha atual (sessão desbloqueada).
#[tauri::command]
pub async fn change_owner_password(
    state: State<'_, TinaApp>,
    current_password: String,
    new_password: String,
) -> Result<(), OwnerAuthError> {
    state
        .change_owner_password(&current_password, &new_password)
        .await
}

/// Gera chave de recuperação nova com a senha atual (sessão desbloqueada).
/// Devolve a chave nova uma única vez; a anterior deixa de valer.
#[tauri::command]
pub async fn regenerate_owner_recovery_key(
    state: State<'_, TinaApp>,
    current_password: String,
) -> Result<String, OwnerAuthError> {
    state.regenerate_owner_recovery_key(&current_password).await
}

/// Redefine o acesso sem senha e sem chave, com backup verificado antes.
/// Exige a confirmação digitada `REDEFINIR`, conferida também no backend.
#[tauri::command]
pub async fn reset_owner_access(
    state: State<'_, TinaApp>,
    confirmation: String,
) -> Result<OwnerResetDto, String> {
    let outcome = state
        .reset_owner_access(&confirmation)
        .await
        .map_err(|e| e.ipc_message("autenticação"))?;
    Ok(OwnerResetDto {
        backup_path: outcome.backup_path.to_string_lossy().into_owned(),
    })
}

/// Bloqueia a sessão sem eliminar a conta ou a chave.
#[tauri::command]
pub fn lock_owner(state: State<'_, TinaApp>, run: State<'_, crate::ChatRun>) -> Result<(), String> {
    state
        .lock_owner()
        .map_err(|e| e.ipc_message("autenticação"))?;
    run.cancel(None)
}
