//! Commands Tauri da supervisão de estados operacionais (issue #61).
//!
//! Camada fina sobre os métodos `owner_*` do `TinaApp`: sessão
//! desbloqueada, escopo (instalação + empresa + funcionário), matriz
//! de transições e vínculo com a delegação acontecem no backend. O
//! frontend envia apenas seletores, o estado destino e o motivo — IDs
//! recebidos nunca são tratados como prova de autorização, e nenhum
//! pedido carrega origem, ator ou responsável: a origem gravada é
//! sempre a do proprietário e o responsável é resolvido pela cadeia
//! de supervisão na transação.
//!
//! **Sessão antes da validação:** no command de escrita, a sessão do
//! proprietário é conferida (com negação auditada) antes de validar
//! os valores recebidos, no mesmo padrão M4 das avaliações. O método
//! `owner_*` reconfere a sessão ao executar.
//!
//! Os DTOs são enxutos: carregam só o que a tela de supervisão usa.
//! IDs internos de escopo (instalação, empresa, cargo e departamento
//! do snapshot) e a identidade do evento não cruzam o IPC.
//!
//! Erros devolvidos à UI são mensagens em pt-BR sem detalhes internos:
//! falhas técnicas (banco, I/O, migração) viram uma mensagem genérica.

use serde::{Deserialize, Serialize};
use tauri::State;
use tina::core::operational_state::{
    normalize_transition_delegation, operational_state_from_persisted, validate_transition_reason,
    OperationalSnapshot, OperationalTransition, ResponsibilityResolution,
};
use tina::{TinaApp, TinaError};

/// Converte um erro do backend em mensagem segura para a UI.
///
/// Mensagens de domínio (validação, acesso negado) já são escritas
/// para o proprietário e passam como estão. Falhas técnicas carregam
/// detalhes internos (SQL, caminhos, checksums) e são substituídas
/// por uma mensagem genérica.
fn user_facing_error(error: TinaError) -> String {
    match error {
        TinaError::Database(_)
        | TinaError::Migration(_)
        | TinaError::MigrationChecksumConflict(_)
        | TinaError::Io(_)
        | TinaError::Config(_)
        | TinaError::TomlParse(_)
        | TinaError::TomlWrite(_) => {
            "Não foi possível concluir a operação de supervisão. Tente novamente.".to_string()
        }
        domain => domain.to_string(),
    }
}

/// Estado operacional atual de um funcionário, para a lista de
/// presença da supervisão. O nome é resolvido pela tela a partir do
/// diretório de funcionários já existente.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationalSnapshotDto {
    /// Matrícula permanente do funcionário.
    pub employee_id: String,
    /// Estado atual (`available`, `working`, `awaiting_approval`,
    /// `suspended` ou `terminated`).
    pub state: String,
    /// `true` quando o cadastro está ativo.
    pub cadastral_active: bool,
    /// Instante da transição que produziu o estado atual.
    pub state_since: String,
    /// Delegação vinculada à transição atual, quando houver: a
    /// aprovação/recusa da fila reaproveita o vínculo.
    pub delegation_id: Option<String>,
}

impl From<OperationalSnapshot> for OperationalSnapshotDto {
    fn from(snapshot: OperationalSnapshot) -> Self {
        Self {
            employee_id: snapshot.employee_id,
            state: snapshot.state.as_str().to_string(),
            cadastral_active: snapshot.cadastral_active,
            state_since: snapshot.last_transition.occurred_at,
            delegation_id: snapshot.last_transition.delegation_id,
        }
    }
}

/// Transição registrada do histórico operacional.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationalTransitionDto {
    /// Estado anterior; `null` apenas no registro inicial.
    pub previous_state: Option<String>,
    /// Estado resultante da transição.
    pub new_state: String,
    /// Origem (`system`, `owner`, `supervisor`, `employee`,
    /// `executor` ou `recovery`).
    pub origin: String,
    /// Motivo registrado da transição.
    pub reason: String,
    /// Ator da transição, quando houver identidade confiável. A tela
    /// resolve o nome pelo diretório; a origem `owner` é apresentada
    /// como o proprietário.
    pub actor_id: Option<String>,
    /// Delegação vinculada à transição, quando houver.
    pub delegation_id: Option<String>,
    /// Responsável resolvido no instante da transição; `null`
    /// significa que a responsabilidade recaía sobre o proprietário.
    pub responsible_id: Option<String>,
    /// Instante da transição.
    pub occurred_at: String,
}

impl From<OperationalTransition> for OperationalTransitionDto {
    fn from(transition: OperationalTransition) -> Self {
        Self {
            previous_state: transition
                .previous_state
                .map(|state| state.as_str().to_string()),
            new_state: transition.new_state.as_str().to_string(),
            origin: transition.origin.as_str().to_string(),
            reason: transition.reason,
            actor_id: transition.actor_id,
            delegation_id: transition.delegation_id,
            responsible_id: transition.responsible_id,
            occurred_at: transition.occurred_at,
        }
    }
}

/// Elo da cadeia de responsabilidade de um funcionário.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponsibilityLinkDto {
    /// Matrícula do superior neste elo.
    pub employee_id: String,
    /// Nome cadastrado do superior.
    pub name: String,
    /// Profundidade na cadeia: 1 é o superior direto.
    pub depth: i64,
    /// `true` quando o cadastro do superior está ativo.
    pub cadastral_active: bool,
    /// Estado operacional atual do superior.
    pub state: String,
    /// `true` quando este elo pode responder agora.
    pub eligible: bool,
}

/// Resolução da cadeia de responsabilidade de um funcionário.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponsibilityDto {
    /// Funcionário cuja responsabilidade foi resolvida.
    pub employee_id: String,
    /// Responsável atual (primeiro elo elegível); `null` quando a
    /// responsabilidade recai sobre o proprietário.
    pub responsible_employee_id: Option<String>,
    /// Cadeia completa de superiores, do direto à raiz.
    pub chain: Vec<ResponsibilityLinkDto>,
}

impl From<ResponsibilityResolution> for ResponsibilityDto {
    fn from(resolution: ResponsibilityResolution) -> Self {
        Self {
            employee_id: resolution.employee_id,
            responsible_employee_id: resolution.responsible_employee_id,
            chain: resolution
                .chain
                .into_iter()
                .map(|link| ResponsibilityLinkDto {
                    employee_id: link.employee_id,
                    name: link.name,
                    depth: link.depth,
                    cadastral_active: link.cadastral_active,
                    state: link.state.as_str().to_string(),
                    eligible: link.eligible,
                })
                .collect(),
        }
    }
}

/// Lista os estados operacionais atuais dos funcionários de uma
/// empresa da instalação.
#[tauri::command]
pub async fn list_company_operational_states(
    state: State<'_, TinaApp>,
    company_id: String,
) -> Result<Vec<OperationalSnapshotDto>, String> {
    state
        .owner_company_operational_states(&company_id)
        .await
        .map(|snapshots| {
            snapshots
                .into_iter()
                .map(OperationalSnapshotDto::from)
                .collect()
        })
        .map_err(user_facing_error)
}

/// Estado operacional atual de um funcionário. Funcionários legados
/// sem evento registrado recebem o estado inicial derivado do
/// cadastro pelo backend (nunca um estado inventado pela tela).
#[tauri::command]
pub async fn employee_operational_state(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<OperationalSnapshotDto, String> {
    state
        .owner_employee_operational_state(&employee_id)
        .await
        .map(OperationalSnapshotDto::from)
        .map_err(user_facing_error)
}

/// Pedido de transição de estado operacional.
///
/// `newState` chega como o valor persistido (`available`, `working`,
/// `awaiting_approval`, `suspended`, `terminated`) e `reason` é
/// obrigatório com texto visível. `delegationId` é opcional e vincula
/// a transição à delegação em revisão. Não há campo de origem, ator
/// ou responsável: a origem é a do proprietário e o responsável é
/// resolvido pela cadeia de supervisão no backend.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionEmployeeStateRequest {
    pub new_state: String,
    pub reason: String,
    pub delegation_id: Option<String>,
}

/// Transiciona o estado operacional do funcionário com a ação do
/// proprietário (aprovar, recusar, suspender, reintegrar, desligar,
/// readmitir). A matriz de transições, o gate cadastral e o vínculo
/// com a delegação são validados no backend na mesma transação do
/// registro; transições rejeitadas não gravam evento. Devolve a
/// transição registrada.
#[tauri::command]
pub async fn transition_employee_state(
    state: State<'_, TinaApp>,
    employee_id: String,
    request: TransitionEmployeeStateRequest,
) -> Result<OperationalTransitionDto, String> {
    state
        .ensure_owner_operational_write(&employee_id, "operational_transition")
        .await
        .map_err(user_facing_error)?;
    let new_state = operational_state_from_persisted(&request.new_state)?;
    let reason = validate_transition_reason(&request.reason)?.to_string();
    let delegation_id = normalize_transition_delegation(request.delegation_id.as_deref())?
        .map(|value| value.to_string());
    state
        .owner_transition_employee_state(&employee_id, new_state, &reason, delegation_id.as_deref())
        .await
        .map(OperationalTransitionDto::from)
        .map_err(user_facing_error)
}

/// Histórico completo de transições operacionais do funcionário, em
/// ordem cronológica.
#[tauri::command]
pub async fn employee_operational_history(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<Vec<OperationalTransitionDto>, String> {
    state
        .owner_employee_operational_history(&employee_id)
        .await
        .map(|transitions| {
            transitions
                .into_iter()
                .map(OperationalTransitionDto::from)
                .collect()
        })
        .map_err(user_facing_error)
}

/// Cadeia de responsabilidade atual do funcionário: quem responde por
/// ele agora e por que cada elo foi ou não elegível. Sem elo apto, o
/// responsável é o proprietário (`responsibleEmployeeId` nulo).
#[tauri::command]
pub async fn employee_responsibility(
    state: State<'_, TinaApp>,
    employee_id: String,
) -> Result<ResponsibilityDto, String> {
    state
        .owner_employee_responsibility(&employee_id)
        .await
        .map(ResponsibilityDto::from)
        .map_err(user_facing_error)
}
