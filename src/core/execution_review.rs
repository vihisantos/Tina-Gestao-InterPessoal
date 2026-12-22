//! Revisão do responsável na execução (issue #158).
//!
//! Quando uma execução exige revisão, o trabalho bem-sucedido não é
//! entregue de imediato: o funcionário transiciona para
//! `awaiting_approval` e o resultado fica retido de forma durável
//! (`employee_execution_reviews`, migration 037) até a decisão do
//! responsável. Aprovação entrega o conteúdo retido e grava o evento
//! assinado `executed` na decisão; recusa encerra sem entregar, com
//! motivo registrado e evento `denied`.
//!
//! O ciclo de decisão é `pending` → `deciding` → `approved` |
//! `rejected`. `deciding` existe para a decisão gravar o evento
//! assinado antes das transições de aprovação/recusa sem que a fila
//! genérica de estados fure a revisão (o banco rejeita sair de
//! `awaiting_approval` com revisão `pending`). `deciding` → `pending`
//! é a reversão de uma decisão abortada antes do evento assinado.
//! `pending` → `rejected` com autor `system` é o encerramento
//! fail-closed quando o funcionário é suspenso, desligado ou tem a
//! aprovação tentada já bloqueado: nunca há entrega nesses casos.

use serde_json::Value;

/// Estado de uma revisão de execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewState {
    /// Aguardando a decisão do responsável.
    Pending,
    /// Decisão em andamento (evento assinado sendo gravado).
    Deciding,
    /// Aprovada: conteúdo retido entregável.
    Approved,
    /// Recusada (pelo responsável ou encerrada pelo sistema).
    Rejected,
}

impl ReviewState {
    /// Representação textual persistida no banco.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Deciding => "deciding",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    /// Converte o valor persistido para o tipo de domínio.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "deciding" => Some(Self::Deciding),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }

    /// Rótulo em português para interface e mensagens.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Pending => "aguardando revisão",
            Self::Deciding => "decisão em andamento",
            Self::Approved => "aprovada",
            Self::Rejected => "recusada",
        }
    }

    /// `true` quando a revisão ainda aguarda decisão (inclui a
    /// decisão em andamento, que a recuperação resolve).
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Deciding)
    }
}

impl std::fmt::Display for ReviewState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Revisão de execução persistida (migration 037).
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionReview {
    /// ID da revisão.
    pub id: String,
    /// Instalação no instante da retenção.
    pub installation_id: String,
    /// Empresa no instante da retenção.
    pub company_id: String,
    /// Matrícula permanente do funcionário executor.
    pub employee_id: String,
    /// Tarefa da execução retida.
    pub task_id: String,
    /// Delegação vinculada, quando houver.
    pub delegation_id: Option<String>,
    /// Quem solicitou o trabalho.
    pub requester_id: String,
    /// Quem delegou o trabalho, quando houver.
    pub delegator_id: Option<String>,
    /// Ação executada (ex.: `experimental_run`).
    pub action: String,
    /// Tipo do recurso afetado.
    pub resource_type: String,
    /// Identificador do recurso afetado.
    pub resource_id: String,
    /// Modelo aprovado que executou o trabalho.
    pub model_id: String,
    /// Versão/revisão do modelo aprovado.
    pub model_version: String,
    /// Conteúdo retido entregável (JSON do resultado). Quando
    /// `integrity_blocked` é `true`, o conteúdo persistido não
    /// confere com o digest registrado e este campo carrega
    /// `Value::Null`: o conteúdo adulterado nunca é exposto nem
    /// entregue.
    pub retained_content: Value,
    /// `true` quando o conteúdo retido persistido diverge do
    /// digest registrado (ou está ilegível). A revisão bloqueada
    /// aparece isolada na fila da empresa (issue #160, item m5),
    /// sem derrubar as demais; a entrega continua fail-closed e
    /// qualquer tentativa de decisão a encerra pelo sistema, sem
    /// entrega.
    pub integrity_blocked: bool,
    /// SHA-256 hex do JSON retido, conferido a cada entrega.
    pub retained_digest: String,
    /// Digest minimizado antes/depois (hex), o mesmo do evento
    /// assinado gravado na decisão.
    pub payload_digest: String,
    /// Estado atual da revisão.
    pub state: ReviewState,
    /// Motivo da decisão, quando decidida.
    pub decision_reason: Option<String>,
    /// Autor da decisão: `owner` (responsável/proprietário) ou
    /// `system` (encerramento fail-closed).
    pub decided_by: Option<String>,
    /// Evento assinado gravado na decisão, quando houver.
    pub audit_event_id: Option<String>,
    /// Instante da retenção (UTC, formato SQLite).
    pub created_at: String,
    /// Instante da decisão, quando decidida.
    pub decided_at: Option<String>,
}

/// Resultado de uma decisão de revisão.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewDecision {
    /// Revisão já decidida.
    pub review: ExecutionReview,
    /// Conteúdo entregue: presente apenas na aprovação. Recusa nunca
    /// devolve o conteúdo retido.
    pub delivered_content: Option<Value>,
}

/// Linha da fila de aprovação do Comando Central.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisionQueueEntry {
    /// Matrícula do funcionário aguardando aprovação.
    pub employee_id: String,
    /// Nome cadastrado do funcionário.
    pub employee_name: String,
    /// Empresa do funcionário.
    pub company_name: String,
    /// Instante em que entrou em `awaiting_approval`.
    pub state_since: String,
    /// Revisão pendente vinculada, quando houver resultado retido.
    pub review_id: Option<String>,
    /// Ação da revisão pendente, quando houver.
    pub review_action: Option<String>,
}

/// Quadro de supervisão do Comando Central (issue #158): presença
/// por estado operacional em toda a instalação e a fila aguardando
/// aprovação, derivados dos registros reais.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SupervisionCentralMetrics {
    /// Funcionários disponíveis.
    pub available: i64,
    /// Funcionários trabalhando.
    pub working: i64,
    /// Funcionários aguardando aprovação.
    pub awaiting_approval: i64,
    /// Funcionários suspensos.
    pub suspended: i64,
    /// Funcionários desligados.
    pub terminated: i64,
    /// Total de funcionários com estado operacional registrado.
    pub total_employees: i64,
    /// Revisões de execução aguardando decisão (com resultado retido).
    pub pending_reviews: i64,
    /// Fila aguardando aprovação, da espera mais antiga à mais nova.
    pub queue: Vec<SupervisionQueueEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_state_round_trips_and_labels() {
        for state in [
            ReviewState::Pending,
            ReviewState::Deciding,
            ReviewState::Approved,
            ReviewState::Rejected,
        ] {
            assert_eq!(ReviewState::from_db(state.as_str()), Some(state));
            assert!(!state.label_pt().is_empty());
        }
        assert_eq!(ReviewState::from_db("desconhecido"), None);
        assert!(ReviewState::Pending.is_active());
        assert!(ReviewState::Deciding.is_active());
        assert!(!ReviewState::Approved.is_active());
        assert!(!ReviewState::Rejected.is_active());
    }
}
