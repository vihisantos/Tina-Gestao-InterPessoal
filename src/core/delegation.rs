//! Domínio puro da delegação controlada (issue #24, migration 041).
//!
//! A Tina coordenadora (ou o supervisor) delega uma tarefa a um
//! funcionário especialista ativo da mesma empresa. A delegação é
//! registrada e acompanhável: máquina de estados guardada, limites
//! de profundidade e de autoridade, idempotência de criação e de
//! conclusão e trilha legível. O contexto do funcionário delegado é
//! sempre de funcionário da própria empresa — nunca
//! [`Actor::Owner`]. Persistência, escopo e transação vivem no
//! repositório (`src/infra/delegation.rs`); as guardas de banco da
//! migration 041 repetem as invariantes para SQL cru.

use crate::core::authorization::{Actor, ActorContext};
use crate::core::memory::has_visible_content;
use crate::error::{Result as TinaResult, TinaError};

/// Profundidade máxima da cadeia de delegação (raiz = 1).
pub const MAX_DELEGATION_DEPTH: i64 = 3;
/// Teto de caracteres da descrição da tarefa delegada.
pub const MAX_TASK_CHARS: usize = 2000;
/// Teto de caracteres do resumo de resultado da conclusão.
pub const MAX_RESULT_CHARS: usize = 4000;
/// Teto de caracteres do motivo de falha ou cancelamento.
pub const MAX_REASON_CHARS: usize = 1000;
/// Teto de caracteres da nota de um evento da trilha.
pub const MAX_EVENT_NOTE_CHARS: usize = 500;
/// Teto de caracteres de uma chave de idempotência.
pub const MAX_IDEMPOTENCY_KEY_CHARS: usize = 200;

/// Estado da delegação controlada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DelegationState {
    /// Proposta registrada, ainda não enviada nem iniciada.
    Proposed,
    /// Aguardando aprovação para começar.
    AwaitingApproval,
    /// Em execução pelo funcionário delegado.
    Executing,
    /// Pausada aguardando algo (retomável).
    Awaiting,
    /// Concluída com resumo de resultado.
    Completed,
    /// Falhou com motivo registrado.
    Failed,
    /// Cancelada antes da conclusão.
    Cancelled,
}

impl DelegationState {
    /// Representação persistida.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Executing => "executing",
            Self::Awaiting => "awaiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Lê a representação persistida; desconhecido é rejeitado.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "proposed" => Some(Self::Proposed),
            "awaiting_approval" => Some(Self::AwaitingApproval),
            "executing" => Some(Self::Executing),
            "awaiting" => Some(Self::Awaiting),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Rótulo em pt-BR para a tela e para a trilha legível.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Proposed => "proposta",
            Self::AwaitingApproval => "aguardando aprovação",
            Self::Executing => "executando",
            Self::Awaiting => "aguardando",
            Self::Completed => "concluída",
            Self::Failed => "falha",
            Self::Cancelled => "cancelada",
        }
    }

    /// `status` legado da tabela `delegations` correspondente, para
    /// os consumidores existentes (estado operacional, revisão de
    /// execução, avaliações).
    pub fn legacy_status(self) -> &'static str {
        match self {
            Self::Proposed | Self::AwaitingApproval => "pending",
            Self::Executing => "in_progress",
            Self::Awaiting => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Estado final: não transiciona mais.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// Origem da delegação: a Tina coordenadora ou o supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DelegationOrigin {
    /// Delegada pela Tina coordenadora.
    Tina,
    /// Delegada pelo supervisor do funcionário.
    Supervisor,
}

impl DelegationOrigin {
    /// Representação persistida.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tina => "tina",
            Self::Supervisor => "supervisor",
        }
    }

    /// Lê a origem vinda do IPC sem ecoar a entrada desconhecida.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value.trim() {
            "tina" => Ok(Self::Tina),
            "supervisor" => Ok(Self::Supervisor),
            _ => Err(TinaError::Validation(
                "origem de delegação desconhecida".into(),
            )),
        }
    }

    /// Rótulo em pt-BR.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Tina => "Tina coordenadora",
            Self::Supervisor => "supervisor",
        }
    }
}

/// Ação de transição pedida sobre uma delegação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DelegationAction {
    /// Enviar a proposta para aprovação.
    Submit,
    /// Aprovar e iniciar a execução.
    Approve,
    /// Pausar aguardando algo.
    Await,
    /// Retomar a execução.
    Resume,
    /// Concluir com resumo de resultado.
    Complete,
    /// Registrar falha com motivo.
    Fail,
    /// Cancelar a delegação.
    Cancel,
}

impl DelegationAction {
    /// Lê a ação vinda do IPC sem ecoar a entrada desconhecida.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value.trim() {
            "submit" => Ok(Self::Submit),
            "approve" => Ok(Self::Approve),
            "await" => Ok(Self::Await),
            "resume" => Ok(Self::Resume),
            "complete" => Ok(Self::Complete),
            "fail" => Ok(Self::Fail),
            "cancel" => Ok(Self::Cancel),
            _ => Err(TinaError::Validation(
                "ação de delegação desconhecida".into(),
            )),
        }
    }

    /// Estado de destino quando a ação é válida a partir de `from`.
    ///
    /// Proposta que exige aprovação só executa depois de enviada e
    /// aprovada; proposta sem aprovação exigida aprova direto.
    /// Concluir ou falhar exige execução (ou pausa aguardando);
    /// cancelar vale de qualquer estado não final.
    pub fn target_state(
        self,
        from: DelegationState,
        requires_approval: bool,
    ) -> Option<DelegationState> {
        use DelegationState as S;
        match (self, from) {
            (Self::Submit, S::Proposed) if requires_approval => Some(S::AwaitingApproval),
            (Self::Approve, S::Proposed) if !requires_approval => Some(S::Executing),
            (Self::Approve, S::AwaitingApproval) => Some(S::Executing),
            (Self::Await, S::Executing) => Some(S::Awaiting),
            (Self::Resume, S::Awaiting) => Some(S::Executing),
            (Self::Complete, S::Executing | S::Awaiting) => Some(S::Completed),
            (Self::Fail, S::Executing | S::Awaiting) => Some(S::Failed),
            (Self::Cancel, S::Proposed | S::AwaitingApproval | S::Executing | S::Awaiting) => {
                Some(S::Cancelled)
            }
            _ => None,
        }
    }
}

/// Delegação controlada registrada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlledDelegation {
    /// Identificador da delegação (mesma linha de `delegations`).
    pub id: String,
    /// Instalação proprietária.
    pub installation_id: String,
    /// Empresa da delegação.
    pub company_id: String,
    /// Funcionário que delega (supervisor na cadeia).
    pub delegator_id: String,
    /// Funcionário especialista que executa.
    pub assignee_id: String,
    /// Delegação pai, quando é subdelegação.
    pub parent_delegation_id: Option<String>,
    /// Descrição da tarefa delegada.
    pub task_description: String,
    /// Origem: Tina coordenadora ou supervisor.
    pub origin: DelegationOrigin,
    /// Se a execução exige aprovação antes de começar.
    pub requires_approval: bool,
    /// Profundidade na cadeia (raiz = 1, máxima 3).
    pub depth: i64,
    /// Teto de autoridade da delegação: nunca acima do delegante
    /// nem do pai. O contexto do delegado não eleva privilégio.
    pub authority_ceiling: i64,
    /// Estado atual da máquina de estados.
    pub state: DelegationState,
    /// Resumo do resultado, quando concluída.
    pub result_summary: Option<String>,
    /// Motivo, quando falhou.
    pub failure_reason: Option<String>,
    /// Criação.
    pub created_at: String,
    /// Última transição de estado.
    pub state_changed_at: Option<String>,
    /// Encerramento (concluída, falha ou cancelada).
    pub completed_at: Option<String>,
}

/// Evento da trilha legível de uma delegação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationEvent {
    /// Identificador do evento.
    pub id: String,
    /// Delegação do evento.
    pub delegation_id: String,
    /// Estado anterior (`None` na proposta).
    pub from_state: Option<DelegationState>,
    /// Estado registrado pelo evento.
    pub to_state: DelegationState,
    /// Quem registrou: `owner`, `supervisor`, `tina` ou `system`.
    pub actor_kind: String,
    /// Nota curta opcional, sem conteúdo sensível da tarefa.
    pub note: Option<String>,
    /// Instante do evento.
    pub created_at: String,
}

/// Delegação com nomes para a tela de supervisão e sua trilha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationQueueEntry {
    /// A delegação.
    pub delegation: ControlledDelegation,
    /// Nome da empresa.
    pub company_name: String,
    /// Nome de quem delega.
    pub delegator_name: String,
    /// Nome do funcionário delegado.
    pub assignee_name: String,
    /// Trilha legível, do evento mais antigo ao mais novo.
    pub events: Vec<DelegationEvent>,
}

fn validate_text(
    value: &str,
    max_chars: usize,
    empty_message: &str,
    long_message: &str,
) -> TinaResult<String> {
    let trimmed = value.trim();
    if !has_visible_content(trimmed) {
        return Err(TinaError::Validation(empty_message.into()));
    }
    if trimmed.chars().count() > max_chars {
        return Err(TinaError::Validation(long_message.into()));
    }
    Ok(trimmed.to_string())
}

/// Valida a descrição da tarefa delegada.
pub fn validate_task_description(value: &str) -> TinaResult<String> {
    validate_text(
        value,
        MAX_TASK_CHARS,
        "descreva a tarefa delegada",
        "descrição da tarefa delegada longa demais",
    )
}

/// Valida o resumo de resultado da conclusão.
pub fn validate_result_summary(value: &str) -> TinaResult<String> {
    validate_text(
        value,
        MAX_RESULT_CHARS,
        "informe o resumo do resultado para concluir a delegação",
        "resumo do resultado longo demais",
    )
}

/// Valida o motivo de falha ou cancelamento.
pub fn validate_reason(value: &str) -> TinaResult<String> {
    validate_text(
        value,
        MAX_REASON_CHARS,
        "informe o motivo",
        "motivo longo demais",
    )
}

/// Valida uma nota opcional da trilha.
pub fn validate_event_note(value: Option<&str>) -> TinaResult<Option<String>> {
    match value {
        None => Ok(None),
        Some(raw) if raw.trim().is_empty() => Ok(None),
        Some(raw) => Ok(Some(validate_text(
            raw,
            MAX_EVENT_NOTE_CHARS,
            "nota da trilha vazia",
            "nota da trilha longa demais",
        )?)),
    }
}

/// Valida uma chave de idempotência (criação ou conclusão).
pub fn validate_idempotency_key(value: &str) -> TinaResult<String> {
    validate_text(
        value,
        MAX_IDEMPOTENCY_KEY_CHARS,
        "chave de idempotência vazia",
        "chave de idempotência longa demais",
    )
}

/// Contexto de autorização do funcionário delegado: sempre
/// funcionário da própria empresa, nunca proprietário, mesmo quando
/// a delegação parte da Tina coordenadora ou do proprietário.
///
/// Limite honesto: ainda não há consumidor de produção — a
/// execução real pelo executor depende do chat por funcionário
/// (#76–#82). Até lá isto é regra de domínio testada, não
/// enforcement ligado; quem ligar o executor deve construir o
/// contexto do delegado por aqui.
pub fn assignee_actor_context(
    installation_id: &str,
    assignee_id: &str,
    company_id: &str,
) -> ActorContext {
    ActorContext::verified(
        installation_id.to_string(),
        Actor::Employee {
            employee_id: assignee_id.to_string(),
            company_id: company_id.to_string(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maquina_de_estados_guardada() {
        use DelegationAction as A;
        use DelegationState as S;
        // Com aprovação exigida: proposta → aprovação → executando.
        assert_eq!(A::Approve.target_state(S::Proposed, true), None);
        assert_eq!(
            A::Submit.target_state(S::Proposed, true),
            Some(S::AwaitingApproval)
        );
        assert_eq!(
            A::Approve.target_state(S::AwaitingApproval, true),
            Some(S::Executing)
        );
        // Sem aprovação exigida: aprova direto da proposta.
        assert_eq!(A::Submit.target_state(S::Proposed, false), None);
        assert_eq!(
            A::Approve.target_state(S::Proposed, false),
            Some(S::Executing)
        );
        assert_eq!(A::Await.target_state(S::Executing, true), Some(S::Awaiting));
        assert_eq!(
            A::Resume.target_state(S::Awaiting, true),
            Some(S::Executing)
        );
        assert_eq!(
            A::Complete.target_state(S::Awaiting, true),
            Some(S::Completed)
        );
        assert_eq!(A::Fail.target_state(S::Executing, true), Some(S::Failed));
        // Não conclui antes de executar nem transiciona de final.
        assert_eq!(A::Complete.target_state(S::Proposed, false), None);
        for terminal in [S::Completed, S::Failed, S::Cancelled] {
            for action in [
                A::Submit,
                A::Approve,
                A::Await,
                A::Resume,
                A::Complete,
                A::Fail,
                A::Cancel,
            ] {
                assert_eq!(action.target_state(terminal, true), None);
            }
        }
    }

    #[test]
    fn contexto_do_delegado_nunca_e_proprietario() {
        let context = assignee_actor_context("inst", "func-1", "empresa-1");
        assert_eq!(
            context.actor(),
            &Actor::Employee {
                employee_id: "func-1".into(),
                company_id: "empresa-1".into(),
            }
        );
    }
}
