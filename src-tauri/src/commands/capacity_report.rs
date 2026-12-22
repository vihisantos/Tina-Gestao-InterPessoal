//! Commands Tauri do reporte de incapacidade (issues #31 e #22).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão
//! desbloqueada, escopo (instalação + empresa + funcionário),
//! resolução do supervisor pela cadeia real e a classificação
//! transitório × incapacidade acontecem no backend. O frontend
//! envia apenas seletores, motivo, contexto e evidências — nenhum
//! pedido carrega supervisor, empresa ou classe de tratamento:
//! o supervisor é resolvido pela cadeia de supervisão e a classe
//! deriva do motivo no domínio.
//!
//! **Sessão antes da validação:** nos commands de escrita, a
//! sessão do proprietário é conferida (com negação auditada) antes
//! de validar os valores recebidos, no padrão M4 das avaliações. O
//! método `owner_*` reconfere a sessão ao executar.
//!
//! Os DTOs são enxutos: carregam só o que a fila de supervisão
//! usa. IDs internos de escopo (instalação) não cruzam o IPC.
//!
//! Erros devolvidos à UI são mensagens em pt-BR sem detalhes
//! internos: falhas técnicas (banco, I/O, migração) viram uma
//! mensagem genérica.

use serde::{Deserialize, Serialize};
use tauri::State;
use tina::core::capacity_report::{validate_capacity_report, CapacityQueueEntry, CapacityReport};
use tina::{TinaApp, TinaError};

/// Converte um erro do backend em mensagem segura para a UI.
///
/// Mensagens de domínio (validação, acesso negado) já são escritas
/// para o proprietário e passam como estão. Falhas técnicas
/// carregam detalhes internos (SQL, caminhos, checksums) e são
/// substituídas por uma mensagem genérica.
fn user_facing_error(error: TinaError) -> String {
    match error {
        TinaError::Database(_)
        | TinaError::Migration(_)
        | TinaError::MigrationChecksumConflict(_)
        | TinaError::Io(_)
        | TinaError::Config(_)
        | TinaError::TomlParse(_)
        | TinaError::TomlWrite(_)
        | TinaError::Other(_) => {
            "Não foi possível concluir a operação de reporte de incapacidade. Tente novamente."
                .to_string()
        }
        domain => domain.to_string(),
    }
}

/// Reporte de incapacidade para a fila de supervisão.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityReportDto {
    /// ID do reporte.
    pub report_id: String,
    /// Matrícula permanente do funcionário que reportou.
    pub employee_id: String,
    /// Nome cadastrado do funcionário que reportou.
    pub employee_name: String,
    /// Matrícula do supervisor resolvido; `null` significa que a
    /// responsabilidade recai sobre o proprietário.
    pub supervisor_id: Option<String>,
    /// Nome cadastrado do supervisor, quando houver.
    pub supervisor_name: Option<String>,
    /// Tarefa preservada.
    pub task_id: String,
    /// Motivo (`missing_skill`, `missing_tool`, `policy_denied`,
    /// `technical_failure` ou `capacity`).
    pub reason_code: String,
    /// Rótulo do motivo em português.
    pub reason_label: String,
    /// Classe de tratamento (`escalated_to_supervisor` ou
    /// `transient_retry`).
    pub handling: String,
    /// Resumo de contexto minimizado.
    pub context_summary: String,
    /// Evidências curtas apresentadas.
    pub evidence: Vec<String>,
    /// Estado (`open` ou `resolved`).
    pub state: String,
    /// Código de resolução, quando resolvido.
    pub resolution_code: Option<String>,
    /// Nota de resolução, quando informada.
    pub resolution_note: Option<String>,
    /// Instante do registro.
    pub created_at: String,
    /// Instante da resolução, quando resolvido.
    pub resolved_at: Option<String>,
}

impl From<CapacityQueueEntry> for CapacityReportDto {
    fn from(entry: CapacityQueueEntry) -> Self {
        Self::from_report(entry.report, entry.employee_name, entry.supervisor_name)
    }
}

impl CapacityReportDto {
    fn from_report(
        report: CapacityReport,
        employee_name: String,
        supervisor_name: Option<String>,
    ) -> Self {
        Self {
            report_id: report.id,
            employee_id: report.employee_id,
            employee_name,
            supervisor_id: report.supervisor_id,
            supervisor_name,
            task_id: report.task_id,
            reason_code: report.reason.as_str().to_string(),
            reason_label: report.reason.label_pt().to_string(),
            handling: report.handling.as_str().to_string(),
            context_summary: report.context_summary,
            evidence: report.evidence,
            state: report.state.as_str().to_string(),
            resolution_code: report.resolution_code.map(|code| code.as_str().to_string()),
            resolution_note: report.resolution_note,
            created_at: report.created_at,
            resolved_at: report.resolved_at,
        }
    }
}

/// Pedido de registro de um reporte de incapacidade. Nenhum campo
/// declara supervisor, empresa ou classe: o backend resolve.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCapacityReportRequest {
    pub task_id: String,
    pub reason_code: String,
    pub context_summary: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

/// Registra um reporte de incapacidade para um funcionário. A
/// sessão é conferida antes da validação dos valores (padrão M4);
/// o supervisor gravado é o resolvido pela cadeia real.
#[tauri::command]
pub async fn file_capacity_report(
    state: State<'_, TinaApp>,
    employee_id: String,
    request: FileCapacityReportRequest,
) -> Result<CapacityReportDto, String> {
    state
        .ensure_owner_capacity_write(&employee_id, "capacity_report_file")
        .await
        .map_err(user_facing_error)?;
    let validated = validate_capacity_report(
        &request.reason_code,
        &request.task_id,
        &request.context_summary,
        &request.evidence,
    )
    .map_err(user_facing_error)?;
    let filed = state
        .owner_file_capacity_report(&employee_id, &validated)
        .await
        .map_err(user_facing_error)?;
    // Nomes para o DTO vêm da fila da empresa recém-registrada,
    // sem uma segunda fonte de verdade.
    let entries = state
        .owner_company_capacity_reports(&filed.company_id, false)
        .await
        .map_err(user_facing_error)?;
    entries
        .into_iter()
        .find(|entry| entry.report.id == filed.id)
        .map(CapacityReportDto::from)
        .ok_or_else(|| {
            "Não foi possível concluir a operação de reporte de incapacidade. Tente novamente."
                .to_string()
        })
}

/// Fila de reportes de incapacidade da empresa, do mais antigo ao
/// mais novo. Com `only_open`, só os aguardando resolução.
#[tauri::command]
pub async fn list_company_capacity_reports(
    state: State<'_, TinaApp>,
    company_id: String,
    only_open: bool,
) -> Result<Vec<CapacityReportDto>, String> {
    state
        .owner_company_capacity_reports(&company_id, only_open)
        .await
        .map(|entries| entries.into_iter().map(CapacityReportDto::from).collect())
        .map_err(user_facing_error)
}

/// Pedido de resolução de um reporte. A compatibilidade do código
/// com a classe do reporte é validada no backend (transitório não
/// fundamenta contratação).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveCapacityReportRequest {
    pub resolution_code: String,
    pub resolution_note: Option<String>,
}

/// Resolve um reporte aberto. A sessão é conferida antes da
/// validação dos valores (padrão M4).
#[tauri::command]
pub async fn resolve_capacity_report(
    state: State<'_, TinaApp>,
    report_id: String,
    request: ResolveCapacityReportRequest,
) -> Result<CapacityReportDto, String> {
    state
        .ensure_owner_capacity_write(&report_id, "capacity_report_resolve")
        .await
        .map_err(user_facing_error)?;
    let resolved = state
        .owner_resolve_capacity_report(
            &report_id,
            &request.resolution_code,
            request.resolution_note.as_deref(),
        )
        .await
        .map_err(user_facing_error)?;
    let entries = state
        .owner_company_capacity_reports(&resolved.company_id, false)
        .await
        .map_err(user_facing_error)?;
    entries
        .into_iter()
        .find(|entry| entry.report.id == resolved.id)
        .map(CapacityReportDto::from)
        .ok_or_else(|| {
            "Não foi possível concluir a operação de reporte de incapacidade. Tente novamente."
                .to_string()
        })
}
