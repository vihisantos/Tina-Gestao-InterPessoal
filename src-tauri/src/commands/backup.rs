//! Backup completo pela tela (issue #44): comandos IPC sobre o núcleo
//! `tina::infra::backup`, com diálogo nativo de arquivo pelo lado Rust
//! (`tauri-plugin-dialog`, sem dependência JS nem capability nova).
//!
//! Todo comando exige sessão do proprietário (checada no núcleo) e os
//! erros atravessam humanizados via `ipc_message`, sem detalhe interno.
//! Nenhum DTO expõe identidade da instalação ou do proprietário.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tina::infra::backup::{BackupEntry, BackupManifest};
use tina::TinaApp;

/// Item do manifesto resumido para a tela.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupEntryInfo {
    name: String,
    size_bytes: u64,
}

/// Manifesto resumido: o que seria importado, sem identidades.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupManifestInfo {
    created_at: String,
    app_version: String,
    schema_version: i64,
    entries: Vec<BackupEntryInfo>,
    secrets_excluded: Vec<String>,
}

impl From<&BackupManifest> for BackupManifestInfo {
    fn from(manifest: &BackupManifest) -> Self {
        Self {
            created_at: manifest.created_at.clone(),
            app_version: manifest.app_version.clone(),
            schema_version: manifest.schema_version,
            entries: manifest.entries.iter().map(BackupEntryInfo::from).collect(),
            secrets_excluded: manifest.secrets_excluded.clone(),
        }
    }
}

impl From<&BackupEntry> for BackupEntryInfo {
    fn from(entry: &BackupEntry) -> Self {
        Self {
            name: entry.name.clone(),
            size_bytes: entry.size_bytes,
        }
    }
}

/// Resultado da exportação para a tela conferir onde o arquivo ficou.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupExportInfo {
    path: String,
    file_size_bytes: u64,
    file_sha256: String,
    manifest: BackupManifestInfo,
}

/// Relatório da importação. `needs_restart` avisa que o banco foi
/// fechado para a troca e a Tina precisa reiniciar, tenha concluído
/// ou não; erro antes do fechamento volta como `Err` e o app segue.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupImportInfo {
    imported: bool,
    needs_restart: bool,
    message: String,
    manifest: Option<BackupManifestInfo>,
    pre_backup_db: Option<String>,
}

fn require_owner_write(app: &TinaApp) -> Result<(), String> {
    app.require_owner(tina::core::authorization::Operation::Write)
        .map_err(|e| e.ipc_message("backup"))
}

/// Diálogo nativo de salvar para escolher onde o backup vai ficar.
/// `None` quando o proprietário cancela.
#[tauri::command]
pub async fn backup_pick_export_path(
    app: State<'_, TinaApp>,
    handle: AppHandle,
) -> Result<Option<String>, String> {
    require_owner_write(&app)?;
    let today = chrono_today();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        handle
            .dialog()
            .file()
            .set_title("Salvar backup completo da Tina")
            .add_filter("Backup da Tina", &["tina-backup"])
            .set_file_name(format!("tina-backup-{today}.tina-backup"))
            .blocking_save_file()
    })
    .await
    .map_err(|_| "Não foi possível abrir a janela de salvar.".to_string())?;
    Ok(picked
        .and_then(|path| path.into_path().ok())
        .map(|path| path.to_string_lossy().into_owned()))
}

/// Diálogo nativo de abrir para escolher o arquivo de backup.
/// `None` quando o proprietário cancela.
#[tauri::command]
pub async fn backup_pick_import_path(
    app: State<'_, TinaApp>,
    handle: AppHandle,
) -> Result<Option<String>, String> {
    require_owner_write(&app)?;
    let picked = tauri::async_runtime::spawn_blocking(move || {
        handle
            .dialog()
            .file()
            .set_title("Escolher arquivo de backup da Tina")
            .add_filter("Backup da Tina", &["tina-backup"])
            .blocking_pick_file()
    })
    .await
    .map_err(|_| "Não foi possível abrir a janela de escolher arquivo.".to_string())?;
    Ok(picked
        .and_then(|path| path.into_path().ok())
        .map(|path| path.to_string_lossy().into_owned()))
}

/// Data de hoje (UTC) para o nome sugerido do arquivo, sem depender de
/// relógio local: é só um nome inicial editável no diálogo.
fn chrono_today() -> String {
    // Dias desde a época Unix -> data civil (algoritmo de Howard
    // Hinnant), evitando dependência nova só para o nome do arquivo.
    let days = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() / 86_400)
        .unwrap_or(0)) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Exporta o backup completo cifrado para o destino escolhido.
#[tauri::command]
pub async fn backup_export(
    app: State<'_, TinaApp>,
    destination: String,
    password: String,
) -> Result<BackupExportInfo, String> {
    let outcome = app
        .owner_export_backup(&PathBuf::from(destination), &password)
        .await
        .map_err(|e| e.ipc_message("backup"))?;
    Ok(BackupExportInfo {
        path: outcome.path.to_string_lossy().into_owned(),
        file_size_bytes: outcome.file_size_bytes,
        file_sha256: outcome.file_sha256,
        manifest: BackupManifestInfo::from(&outcome.manifest),
    })
}

/// Valida o arquivo escolhido sem importar nada e devolve o manifesto
/// resumido para a tela mostrar o que seria importado.
#[tauri::command]
pub async fn backup_validate(
    app: State<'_, TinaApp>,
    path: String,
    password: String,
) -> Result<BackupManifestInfo, String> {
    let manifest = app
        .owner_validate_backup(&PathBuf::from(path), &password)
        .await
        .map_err(|e| e.ipc_message("backup"))?;
    Ok(BackupManifestInfo::from(&manifest))
}

/// Importa o backup substituindo a instalação atual. Exige a
/// confirmação digitada; ver `TinaApp::owner_import_backup` para o
/// fechamento do banco e a necessidade de reiniciar.
#[tauri::command]
pub async fn backup_import(
    app: State<'_, TinaApp>,
    path: String,
    password: String,
    confirmation: String,
) -> Result<BackupImportInfo, String> {
    let report = app
        .owner_import_backup(&PathBuf::from(path), &password, &confirmation)
        .await
        .map_err(|e| e.ipc_message("backup"))?;
    Ok(BackupImportInfo {
        imported: report.imported,
        needs_restart: report.needs_restart,
        message: report.message,
        manifest: report.manifest.as_ref().map(BackupManifestInfo::from),
        pre_backup_db: report
            .pre_backup_db
            .map(|path| path.to_string_lossy().into_owned()),
    })
}

/// Reinicia a Tina após a importação fechar o banco. A sessão em
/// memória continua válida mesmo com o banco fechado; sem sessão,
/// nada reinicia.
#[tauri::command]
pub fn backup_restart_app(app: State<'_, TinaApp>, handle: AppHandle) -> Result<(), String> {
    require_owner_write(&app)?;
    handle.restart();
}

#[cfg(test)]
mod tests {
    use super::chrono_today;

    #[test]
    fn today_has_iso_shape() {
        let today = chrono_today();
        assert_eq!(today.len(), 10, "{today}");
        assert_eq!(&today[4..5], "-");
        assert_eq!(&today[7..8], "-");
        assert!(today[..4].parse::<i64>().unwrap() >= 2026, "{today}");
    }
}
