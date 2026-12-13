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
}
