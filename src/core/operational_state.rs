//! Estado operacional dos funcionários IA e cadeia de responsabilidade
//! (issue #61).
//!
//! # Fonte de verdade
//!
//! O estado operacional atual de um funcionário **não** é uma coluna
//! mutável: ele é derivado da transição mais recente registrada em
//! `employee_operational_events` (migration 031), um log append-only.
//! Cada transição guarda estado anterior e novo, origem, motivo, ator
//! (quando houver identidade confiável), delegação vinculada e o
//! responsável resolvido no instante da transição.
//!
//! O estado cadastral continua em `employees.status`
//! (`active` | `inactive`, migrations 003/004) e é uma camada distinta:
//! funcionário cadastralmente inativo não entra em estados operacionais
//! ativos, e [`OperationalState::Terminated`] é o estado operacional do
//! desligado. A chave de todo o histórico é a matrícula permanente
//! (`employees.id`, migration 024).
//!
//! # Cadeia de responsabilidade
//!
//! O responsável por um funcionário é o superior mais próximo na cadeia
//! de supervisão (`employees.supervisor_id`) que esteja cadastralmente
//! ativo e operacionalmente apto a responder
//! ([`OperationalState::Available`] ou [`OperationalState::Working`]).
//! Superiores suspensos, desligados ou inativos são pulados; sem
//! superior apto, a responsabilidade recai sobre o proprietário da
//! instalação. É esse responsável que aprova o trabalho de quem está em
//! [`OperationalState::AwaitingApproval`].

/// Estado operacional de um funcionário IA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperationalState {
    /// Disponível: apto a receber trabalho.
    Available,
    /// Trabalhando: executando uma tarefa/delegação.
    Working,
    /// Aguardando aprovação do responsável pela cadeia de supervisão.
    AwaitingApproval,
    /// Suspenso: bloqueado para qualquer execução até ser reinstaurado.
    Suspended,
    /// Desligado: fora de operação; só volta via readmissão.
    Terminated,
}

impl OperationalState {
    /// Representação textual persistida no banco.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Working => "working",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Suspended => "suspended",
            Self::Terminated => "terminated",
        }
    }

    /// Rótulo em português para interface e mensagens.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Available => "disponível",
            Self::Working => "trabalhando",
            Self::AwaitingApproval => "aguardando aprovação",
            Self::Suspended => "suspenso",
            Self::Terminated => "desligado",
        }
    }

    /// Converte o valor persistido para o tipo de domínio.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "available" => Some(Self::Available),
            "working" => Some(Self::Working),
            "awaiting_approval" => Some(Self::AwaitingApproval),
            "suspended" => Some(Self::Suspended),
            "terminated" => Some(Self::Terminated),
            _ => None,
        }
    }

    /// Matriz de transições permitidas, validada pelo backend e
    /// imposta no banco pelo guard da migration 031 (os mesmos 14
    /// pares), de modo que escrita direta também não realiza saltos
    /// proibidos.
    ///
    /// ```text
    /// disponível ──► trabalhando ──► aguardando aprovação
    ///     ▲              │  ▲                │  │
    ///     │              │  └────────────────┘  │ (aprovação retoma)
    ///     └──────────────┴─────────────────────┘ (conclusão/rejeição)
    ///     │
    ///     ├──► suspenso ──► disponível (reintegração)
    ///     └──► desligado ──► disponível (readmissão, exige cadastro ativo)
    /// ```
    ///
    /// Saltos proibidos incluem: disponível → aguardando aprovação (é
    /// preciso estar trabalhando para pedir aprovação), suspenso →
    /// trabalhando (a reintegração passa por disponível) e desligado →
    /// qualquer estado que não seja disponível. Transição para o mesmo
    /// estado também é inválida.
    pub fn can_transition_to(self, next: Self) -> bool {
        use OperationalState::*;
        matches!(
            (self, next),
            (Available, Working)
                | (Available, Suspended)
                | (Available, Terminated)
                | (Working, Available)
                | (Working, AwaitingApproval)
                | (Working, Suspended)
                | (Working, Terminated)
                | (AwaitingApproval, Working)
                | (AwaitingApproval, Available)
                | (AwaitingApproval, Suspended)
                | (AwaitingApproval, Terminated)
                | (Suspended, Available)
                | (Suspended, Terminated)
                | (Terminated, Available)
        )
    }

    /// `true` quando o funcionário pode executar trabalho neste estado.
    ///
    /// Suspenso e desligado estão bloqueados; aguardando aprovação não
    /// executa até o responsável decidir.
    pub fn allows_execution(self) -> bool {
        matches!(self, Self::Available | Self::Working)
    }

    /// `true` quando o funcionário pode responder por subordinados.
    ///
    /// Quem aguarda aprovação da própria tarefa não aprova a dos outros;
    /// suspenso, desligado ou inativo também não.
    pub fn can_be_responsible(self) -> bool {
        matches!(self, Self::Available | Self::Working)
    }
}

impl std::fmt::Display for OperationalState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Converte o estado textual recebido da camada de uso (IPC) para o
/// tipo de domínio, aceitando apenas os valores canônicos persistidos.
///
/// Função pura e testável sem Tauri, no mesmo padrão das validações de
/// memória e avaliações: estado desconhecido é rejeitado com mensagem
/// em pt-BR, sem vazar detalhes internos.
pub fn operational_state_from_persisted(value: &str) -> Result<OperationalState, String> {
    OperationalState::from_db(value.trim()).ok_or_else(|| {
        "Estado operacional desconhecido. Use disponível, trabalhando, aguardando aprovação, suspenso ou desligado."
            .to_string()
    })
}

/// Valida o motivo obrigatório de uma transição de estado operacional
/// e devolve o valor aparado.
///
/// Motivo sem conteúdo visível (vazio, só com espaços ou só com
/// caracteres invisíveis) é rejeitado, com a mesma regra de
/// [`crate::core::memory::has_visible_content`] usada nas demais
/// camadas de uso — reutilizada, não duplicada, para as regras nunca
/// divergirem.
pub fn validate_transition_reason(reason: &str) -> Result<&str, String> {
    let reason = reason.trim();
    if !crate::core::memory::has_visible_content(reason) {
        return Err(
            "Informe o motivo da mudança de estado: ele fica registrado no histórico.".to_string(),
        );
    }
    Ok(reason)
}

/// Normaliza a delegação opcional de uma transição vinda da camada de
/// uso: ausente, vazia ou só com espaços vira `None`; texto só com
/// caracteres invisíveis é rejeitado (não é um identificador válido);
/// caso contrário, devolve o identificador aparado. A existência e o
/// escopo da delegação são conferidos pelo serviço na transação.
pub fn normalize_transition_delegation(
    delegation_id: Option<&str>,
) -> Result<Option<&str>, String> {
    match delegation_id {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if !crate::core::memory::has_visible_content(trimmed) {
                return Err("Delegação inválida para vincular à transição.".to_string());
            }
            Ok(Some(trimmed))
        }
    }
}

/// `true` quando uma delegação no estado `status` pode ser vinculada
/// a uma transição para `new_state`.
///
/// Estados da delegação (migration 001): `pending`, `in_progress`,
/// `paused` e `interrupted` são vivos e sustentam qualquer vínculo;
/// `completed`, `cancelled` e `failed` são finais. Delegação final
/// não sustenta execução nem aprovação: transições para
/// [`OperationalState::Working`] ou
/// [`OperationalState::AwaitingApproval`] exigem delegação viva. A
/// conclusão pode vincular a delegação concluída (o executor conclui
/// o trabalho e registra o fim com o mesmo elo). Delegação cancelada
/// ou falhada só pode aparecer no evento que encerra a própria
/// execução vinculada a ela (`closes_current_link`): sem isso, quem
/// aguardava aprovação de uma delegação cancelada ficaria preso no
/// estado, sem saída registrada. Estado desconhecido é rejeitado
/// (fail-closed), mesmo com o `CHECK` da migration 001.
pub fn delegation_link_allowed(
    status: &str,
    new_state: OperationalState,
    closes_current_link: bool,
) -> bool {
    match status {
        "pending" | "in_progress" | "paused" | "interrupted" => true,
        "completed" => !matches!(
            new_state,
            OperationalState::Working | OperationalState::AwaitingApproval
        ),
        "cancelled" | "failed" => {
            closes_current_link
                && matches!(
                    new_state,
                    OperationalState::Available
                        | OperationalState::Suspended
                        | OperationalState::Terminated
                )
        }
        _ => false,
    }
}

/// Rótulo em pt-BR do estado final de uma delegação, para mensagens
/// de rejeição do vínculo.
pub fn delegation_status_label_pt(status: &str) -> &'static str {
    match status {
        "completed" => "concluída",
        "cancelled" => "cancelada",
        "failed" => "falhada",
        "pending" => "pendente",
        "in_progress" => "em andamento",
        "paused" => "pausada",
        "interrupted" => "interrompida",
        _ => "em estado não reconhecido",
    }
}

/// Origem de uma transição de estado operacional.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransitionOrigin {
    /// Registro automático do sistema (ex.: estado inicial do cadastro).
    System,
    /// Ação do proprietário da instalação.
    Owner,
    /// Ação de um superior na cadeia de supervisão (ex.: aprovação).
    Supervisor,
    /// Ação do próprio funcionário (ex.: pedir aprovação).
    Employee,
    /// Executor de tarefas (início/fim de execução de uma delegação).
    Executor,
    /// Recuperação após reinício do aplicativo.
    Recovery,
}

impl TransitionOrigin {
    /// Representação textual persistida no banco.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Owner => "owner",
            Self::Supervisor => "supervisor",
            Self::Employee => "employee",
            Self::Executor => "executor",
            Self::Recovery => "recovery",
        }
    }

    /// Converte o valor persistido para o tipo de domínio.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "system" => Some(Self::System),
            "owner" => Some(Self::Owner),
            "supervisor" => Some(Self::Supervisor),
            "employee" => Some(Self::Employee),
            "executor" => Some(Self::Executor),
            "recovery" => Some(Self::Recovery),
            _ => None,
        }
    }
}

impl std::fmt::Display for TransitionOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Transição imutável de estado operacional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationalTransition {
    /// ID do evento.
    pub id: String,
    /// Matrícula permanente do funcionário (migration 024).
    pub employee_id: String,
    /// Instalação do funcionário no instante da transição.
    pub installation_id: String,
    /// Empresa do funcionário no instante da transição.
    pub company_id: String,
    /// Estado anterior; `None` apenas no registro inicial.
    pub previous_state: Option<OperationalState>,
    /// Estado resultante da transição.
    pub new_state: OperationalState,
    /// Origem da transição.
    pub origin: TransitionOrigin,
    /// Motivo registrado da transição (obrigatório).
    pub reason: String,
    /// Ator da transição, quando houver identidade confiável.
    ///
    /// Sem autenticação por operação, permanece `None`; nunca é
    /// preenchido com o proprietário sem verificação.
    pub actor_id: Option<String>,
    /// Delegação vinculada à transição, quando houver.
    ///
    /// Liga delegação, execução, revisão e aprovação: a execução entra
    /// em `working` com a delegação, o pedido de revisão entra em
    /// `awaiting_approval` com a mesma delegação e a aprovação retoma
    /// `working` também vinculada a ela.
    pub delegation_id: Option<String>,
    /// Responsável resolvido pela cadeia de supervisão no instante da
    /// transição; `None` significa que a responsabilidade recaía sobre
    /// o proprietário da instalação.
    pub responsible_id: Option<String>,
    /// Cargo do funcionário no instante da transição (snapshot).
    pub position_id: Option<String>,
    /// Departamento do funcionário no instante da transição (snapshot).
    pub department_id: Option<String>,
    /// Instante da transição (UTC, formato SQLite).
    pub occurred_at: String,
}

/// Estado operacional atual derivado do histórico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationalSnapshot {
    /// Matrícula permanente do funcionário.
    pub employee_id: String,
    /// Estado atual (transição mais recente).
    pub state: OperationalState,
    /// `true` quando o cadastro está ativo (`employees.status`).
    pub cadastral_active: bool,
    /// Transição que produziu o estado atual.
    pub last_transition: OperationalTransition,
}

/// Elo da cadeia de responsabilidade de um funcionário.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponsibilityLink {
    /// Matrícula do superior neste elo.
    pub employee_id: String,
    /// Nome cadastrado do superior.
    pub name: String,
    /// Profundidade na cadeia: 1 é o superior direto.
    pub depth: i64,
    /// `true` quando o cadastro do superior está ativo.
    pub cadastral_active: bool,
    /// Estado operacional atual do superior.
    pub state: OperationalState,
    /// `true` quando este elo pode responder agora (cadastro ativo e
    /// estado apto); elos inelegíveis são pulados na resolução.
    pub eligible: bool,
}

/// Resolução da cadeia de responsabilidade de um funcionário.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponsibilityResolution {
    /// Funcionário cuja responsabilidade foi resolvida.
    pub employee_id: String,
    /// Responsável atual: primeiro elo elegível da cadeia.
    ///
    /// `None` quando nenhum superior pode responder; nesse caso a
    /// responsabilidade recai sobre o proprietário da instalação.
    pub responsible_employee_id: Option<String>,
    /// Cadeia completa de superiores, do direto à raiz, com a
    /// elegibilidade de cada elo — explica por que elos foram pulados.
    pub chain: Vec<ResponsibilityLink>,
}

impl ResponsibilityResolution {
    /// `true` quando a responsabilidade recai sobre o proprietário.
    pub fn falls_back_to_owner(&self) -> bool {
        self.responsible_employee_id.is_none()
    }
}

/// Resultado da recuperação de estados após o reinício do aplicativo.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OperationalRecoveryReport {
    /// Funcionários cuja execução interrompida voltou a disponível
    /// (ou foi encerrada como desligada, se o cadastro estava inativo).
    pub recovered_employee_ids: Vec<String>,
    /// Funcionários que permaneceram bloqueados (suspensos ou
    /// desligados): a recuperação nunca desbloqueia quem estava
    /// suspenso.
    pub kept_blocked_employee_ids: Vec<String>,
    /// Funcionários mantidos em `awaiting_approval` porque têm uma
    /// revisão de execução pendente (issue #158): a recuperação nunca
    /// entrega nem apaga um resultado retido — a revisão continua
    /// decidível após o reinício.
    pub preserved_review_employee_ids: Vec<String>,
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn state_from_persisted_accepts_canonical_values() {
        for (raw, expected) in [
            ("available", OperationalState::Available),
            ("working", OperationalState::Working),
            ("awaiting_approval", OperationalState::AwaitingApproval),
            ("suspended", OperationalState::Suspended),
            ("terminated", OperationalState::Terminated),
            ("  working  ", OperationalState::Working),
        ] {
            assert_eq!(
                operational_state_from_persisted(raw).expect("valor canônico deve ser aceito"),
                expected,
                "{raw:?}"
            );
        }
    }

    #[test]
    fn state_from_persisted_rejects_unknown_values() {
        for raw in ["", "disponível", "paused", "AVAILABLE", "awaiting-approval"] {
            assert!(
                operational_state_from_persisted(raw).is_err(),
                "valor desconhecido deve ser rejeitado: {raw:?}"
            );
        }
    }

    #[test]
    fn transition_reason_requires_visible_content() {
        assert_eq!(
            validate_transition_reason("  Aprovado após revisão  ")
                .expect("motivo visível deve ser aceito"),
            "Aprovado após revisão"
        );
        // Vazio, só espaços e só invisíveis (zero-width, bidi, hieroglifo
        // desenhado como branco) são rejeitados.
        for invisible in ["", "   ", "\u{200b}\u{200d}", "\u{feff}", "\u{13441}"] {
            assert!(
                validate_transition_reason(invisible).is_err(),
                "motivo sem conteúdo visível deve ser rejeitado: {invisible:?}"
            );
        }
    }

    #[test]
    fn delegation_normalization_trims_and_rejects_invisible() {
        assert_eq!(normalize_transition_delegation(None).unwrap(), None);
        assert_eq!(normalize_transition_delegation(Some("")).unwrap(), None);
        assert_eq!(normalize_transition_delegation(Some("   ")).unwrap(), None);
        assert_eq!(
            normalize_transition_delegation(Some("  del-1  ")).unwrap(),
            Some("del-1")
        );
        assert!(normalize_transition_delegation(Some("\u{200b}")).is_err());
    }

    #[test]
    fn delegation_link_requires_live_delegation_to_work_or_request_approval() {
        use OperationalState::*;
        // Delegações vivas sustentam qualquer vínculo.
        for status in ["pending", "in_progress", "paused", "interrupted"] {
            for target in [Working, AwaitingApproval, Available, Suspended, Terminated] {
                assert!(
                    delegation_link_allowed(status, target, false),
                    "{status} -> {target:?}"
                );
            }
        }
        // Concluída não retoma trabalho nem pede aprovação, mas pode
        // registrar a conclusão.
        assert!(!delegation_link_allowed("completed", Working, false));
        assert!(!delegation_link_allowed(
            "completed",
            AwaitingApproval,
            false
        ));
        assert!(delegation_link_allowed("completed", Available, false));
        assert!(delegation_link_allowed("completed", Available, true));
        // Cancelada/falhada só no encerramento da própria execução
        // vinculada; nunca sustenta aprovação nem vínculo novo.
        for status in ["cancelled", "failed"] {
            assert!(!delegation_link_allowed(status, Working, true), "{status}");
            assert!(
                !delegation_link_allowed(status, AwaitingApproval, true),
                "{status}"
            );
            assert!(
                !delegation_link_allowed(status, Available, false),
                "{status}"
            );
            assert!(delegation_link_allowed(status, Available, true), "{status}");
            assert!(delegation_link_allowed(status, Suspended, true), "{status}");
            assert!(
                delegation_link_allowed(status, Terminated, true),
                "{status}"
            );
        }
        // Estado desconhecido é rejeitado.
        assert!(!delegation_link_allowed("desconhecido", Available, true));
    }

    #[test]
    fn matrix_has_exactly_the_fourteen_allowed_pairs() {
        use OperationalState::*;
        let all = [Available, Working, AwaitingApproval, Suspended, Terminated];
        let allowed: Vec<(OperationalState, OperationalState)> = all
            .iter()
            .flat_map(|from| all.iter().map(move |to| (*from, *to)))
            .filter(|(from, to)| from.can_transition_to(*to))
            .collect();
        assert_eq!(allowed.len(), 14);
        // Aprovação retoma o trabalho; rejeição/conclusão devolve a
        // disponível; nenhum estado transiciona para si mesmo.
        assert!(AwaitingApproval.can_transition_to(Working));
        assert!(AwaitingApproval.can_transition_to(Available));
        for state in all {
            assert!(!state.can_transition_to(state), "{state:?}");
        }
        // Saltos proibidos citados na matriz.
        assert!(!Available.can_transition_to(AwaitingApproval));
        assert!(!Suspended.can_transition_to(Working));
        assert!(!Terminated.can_transition_to(Working));
    }
}
