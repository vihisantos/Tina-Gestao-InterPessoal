//! Command Tauri do roteamento de demanda (issue #34).
//!
//! Camada fina sobre `owner_route_demand` do `TinaApp`: sessão do
//! proprietário, escopo de instalação/empresa, aptidão (habilidade
//! publicada vinculada, cadeia ativa, estado operacional) e
//! ordenação por carga acontecem no backend. O frontend envia só
//! seletores. Somente leitura: consultar a rota não cria delegação
//! nem muda estado — delegar continua pelo command de delegação
//! controlada (#24), com autorização própria.
//!
//! Erros atravessam sanitizados por `ipc_message`, sem detalhe
//! interno de banco ou SQL.

use serde::{Deserialize, Serialize};
use tauri::State;
use tina::core::routing::RouteOutcome;
use tina::TinaApp;

/// Habilidade requerida que o candidato tem publicada e vinculada.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchedSkillDto {
    pub skill_id: String,
    pub name: String,
    pub version: i64,
}

/// Funcionário apto a receber a demanda, com os sinais da rota.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteCandidateDto {
    pub employee_id: String,
    pub employee_name: String,
    pub position_id: String,
    pub position_name: String,
    pub department_id: String,
    pub department_name: String,
    pub supervisor_id: Option<String>,
    pub supervisor_name: Option<String>,
    /// `available` ou `working` (impeditivos não são candidatos).
    pub operational_state: String,
    pub operational_state_label: String,
    pub matched_skills: Vec<MatchedSkillDto>,
    /// Delegações controladas abertas (carga de desempate).
    pub open_delegations: i64,
}

/// Resultado da consulta de rota para a tela de supervisão.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteOutcomeDto {
    pub company_id: String,
    pub department_id: Option<String>,
    pub required_skill_ids: Vec<String>,
    pub candidates: Vec<RouteCandidateDto>,
    /// Primeiro apto, para pré-seleção no formulário de delegação.
    pub recommended_employee_id: Option<String>,
    /// Motivo explícito de não haver candidato, quando for o caso.
    pub no_candidate_reason: Option<String>,
}

impl From<RouteOutcome> for RouteOutcomeDto {
    fn from(outcome: RouteOutcome) -> Self {
        Self {
            company_id: outcome.company_id,
            department_id: outcome.department_id,
            required_skill_ids: outcome.required_skill_ids,
            candidates: outcome
                .candidates
                .into_iter()
                .map(|candidate| RouteCandidateDto {
                    employee_id: candidate.employee_id,
                    employee_name: candidate.employee_name,
                    position_id: candidate.position_id,
                    position_name: candidate.position_name,
                    department_id: candidate.department_id,
                    department_name: candidate.department_name,
                    supervisor_id: candidate.supervisor_id,
                    supervisor_name: candidate.supervisor_name,
                    operational_state: candidate.operational_state.as_str().to_string(),
                    operational_state_label: candidate.operational_state.label_pt().to_string(),
                    matched_skills: candidate
                        .matched_skills
                        .into_iter()
                        .map(|skill| MatchedSkillDto {
                            skill_id: skill.skill_id,
                            name: skill.name,
                            version: skill.version,
                        })
                        .collect(),
                    open_delegations: candidate.open_delegations,
                })
                .collect(),
            recommended_employee_id: outcome.recommended_employee_id,
            no_candidate_reason: outcome.no_candidate_reason,
        }
    }
}

/// Pedido de consulta de rota: empresa, departamento opcional e
/// habilidades requeridas da demanda.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteDemandRequest {
    pub company_id: String,
    pub department_id: Option<String>,
    pub required_skill_ids: Vec<String>,
}

/// Consulta quem pode receber a demanda, sem criar delegação.
#[tauri::command]
pub async fn route_demand(
    state: State<'_, TinaApp>,
    request: RouteDemandRequest,
) -> Result<RouteOutcomeDto, String> {
    state
        .owner_route_demand(
            &request.company_id,
            request.department_id.as_deref(),
            &request.required_skill_ids,
        )
        .await
        .map(RouteOutcomeDto::from)
        .map_err(|error| error.ipc_message("roteamento de demanda"))
}
