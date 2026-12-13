//! Modelo da memória profissional individual dos funcionários IA
//! (issue #59, migration 029).
//!
//! A memória é **explícita, auditável e revogável**: toda entrada nasce
//! como candidata com proveniência obrigatória, só vira memória
//! vigente após revisão supervisionada e pode ser revogada sem apagar
//! o histórico. Correções são novas versões encadeadas, nunca edições.
//!
//! O vínculo é com a matrícula permanente do funcionário
//! (`employees.id`, migration 024): transferências de cargo ou de
//! departamento dentro da empresa preservam a memória integralmente.
//! Não existe compartilhamento automático entre funcionários — a
//! leitura exige sempre o escopo exato (instalação, empresa e
//! funcionário).

/// Categorias aceitas para uma entrada de memória profissional.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryCategory {
    /// Preferência de trabalho.
    Preference,
    /// Procedimento ou rotina aprendida.
    Procedure,
    /// Conhecimento de projeto.
    Project,
    /// Informação de cliente.
    Client,
    /// Habilidade ou competência.
    Skill,
    /// Contexto profissional geral.
    Context,
}

impl MemoryCategory {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Preference => "preference",
            Self::Procedure => "procedure",
            Self::Project => "project",
            Self::Client => "client",
            Self::Skill => "skill",
            Self::Context => "context",
        }
    }

    /// Converte o valor persistido; `None` para categoria desconhecida.
    pub fn from_persisted(value: &str) -> Option<Self> {
        match value {
            "preference" => Some(Self::Preference),
            "procedure" => Some(Self::Procedure),
            "project" => Some(Self::Project),
            "client" => Some(Self::Client),
            "skill" => Some(Self::Skill),
            "context" => Some(Self::Context),
            _ => None,
        }
    }
}

/// Tipo de origem (proveniência) de um aprendizado candidato.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemorySourceKind {
    /// Registro manual do proprietário.
    Owner,
    /// Proposto pelo próprio funcionário IA.
    Employee,
    /// Extraído de conversa.
    Chat,
    /// Resultado de tarefa ou delegação.
    Task,
    /// Gerado pelo sistema.
    System,
    /// Importado de fonte externa registrada.
    Import,
}

impl MemorySourceKind {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Employee => "employee",
            Self::Chat => "chat",
            Self::Task => "task",
            Self::System => "system",
            Self::Import => "import",
        }
    }

    /// Converte o valor persistido; `None` para origem desconhecida.
    pub fn from_persisted(value: &str) -> Option<Self> {
        match value {
            "owner" => Some(Self::Owner),
            "employee" => Some(Self::Employee),
            "chat" => Some(Self::Chat),
            "task" => Some(Self::Task),
            "system" => Some(Self::System),
            "import" => Some(Self::Import),
            _ => None,
        }
    }
}

/// Estado de uma entrada de memória no ciclo de aprendizado
/// supervisionado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryStatus {
    /// Aguardando revisão; ainda NÃO é memória vigente.
    Candidate,
    /// Memória vigente, utilizável pelo funcionário.
    Approved,
    /// Rejeitada na revisão; nunca utilizável.
    Rejected,
    /// Aprovada e depois revogada, com motivo registrado.
    Revoked,
    /// Substituída por uma versão mais nova aprovada.
    Superseded,
}

impl MemoryStatus {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Revoked => "revoked",
            Self::Superseded => "superseded",
        }
    }

    /// Converte o valor persistido; `None` para estado desconhecido.
    pub fn from_persisted(value: &str) -> Option<Self> {
        match value {
            "candidate" => Some(Self::Candidate),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            "revoked" => Some(Self::Revoked),
            "superseded" => Some(Self::Superseded),
            _ => None,
        }
    }

    /// `true` apenas para a memória vigente utilizável. Candidatas,
    /// rejeitadas, revogadas e substituídas nunca são lidas como
    /// memória corrente.
    pub fn is_current(&self) -> bool {
        matches!(self, Self::Approved)
    }
}

/// Entrada de memória profissional de um funcionário, com proveniência
/// e histórico de decisões.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeMemoryEntry {
    /// Identidade da entrada (versão).
    pub id: String,
    /// Matrícula permanente do funcionário dono da memória.
    pub employee_id: String,
    /// Instalação do escopo registrado.
    pub installation_id: String,
    /// Empresa do escopo registrado.
    pub company_id: String,
    /// Categoria da memória.
    #[serde(serialize_with = "serialize_category")]
    pub category: MemoryCategory,
    /// Conteúdo aprendido.
    pub content: String,
    /// Tipo de origem do aprendizado.
    #[serde(serialize_with = "serialize_source_kind")]
    pub source_kind: MemorySourceKind,
    /// Referência verificável à origem (sessão, tarefa, documento…).
    pub source_ref: String,
    /// Contexto adicional da origem, quando houver.
    pub source_context: Option<String>,
    /// Estado no ciclo de aprendizado supervisionado.
    #[serde(serialize_with = "serialize_status")]
    pub status: MemoryStatus,
    /// Versão anterior corrigida por esta entrada, se houver.
    pub supersedes_id: Option<String>,
    /// Versão mais nova que substituiu esta entrada, se houver.
    pub superseded_by: Option<String>,
    /// Número da versão na cadeia (1 = registro original).
    pub version: i64,
    /// Ator que registrou a candidata.
    pub created_by: String,
    /// Momento do registro.
    pub created_at: String,
    /// Revisor da aprovação/rejeição, quando revisada.
    pub reviewed_by: Option<String>,
    /// Momento da revisão, quando revisada.
    pub reviewed_at: Option<String>,
    /// Observação da revisão, quando houver.
    pub review_note: Option<String>,
    /// Autor da revogação, quando revogada.
    pub revoked_by: Option<String>,
    /// Momento da revogação, quando revogada.
    pub revoked_at: Option<String>,
    /// Motivo da revogação, quando revogada.
    pub revocation_reason: Option<String>,
}

fn serialize_category<S>(value: &MemoryCategory, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

fn serialize_source_kind<S>(value: &MemorySourceKind, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

fn serialize_status<S>(value: &MemoryStatus, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

/// Dados de um novo aprendizado candidato.
///
/// A proveniência é obrigatória por construção: não existe candidata
/// sem tipo de origem, referência à origem e conteúdo. Para corrigir
/// uma memória vigente, use [`NewMemoryCandidate::superseding`] — a
/// correção nasce candidata e só substitui a versão atual após
/// aprovação.
#[derive(Debug, Clone)]
pub struct NewMemoryCandidate<'a> {
    /// Categoria do aprendizado.
    pub category: MemoryCategory,
    /// Conteúdo aprendido.
    pub content: &'a str,
    /// Tipo de origem.
    pub source_kind: MemorySourceKind,
    /// Referência verificável à origem.
    pub source_ref: &'a str,
    /// Contexto adicional da origem, quando houver.
    pub source_context: Option<&'a str>,
    /// Versão vigente corrigida por esta candidata, se for correção.
    pub supersedes_id: Option<&'a str>,
}

impl<'a> NewMemoryCandidate<'a> {
    /// Novo aprendizado candidato com proveniência completa.
    pub fn new(
        category: MemoryCategory,
        content: &'a str,
        source_kind: MemorySourceKind,
        source_ref: &'a str,
    ) -> Self {
        Self {
            category,
            content,
            source_kind,
            source_ref,
            source_context: None,
            supersedes_id: None,
        }
    }

    /// Acrescenta contexto à proveniência.
    pub fn with_source_context(mut self, source_context: &'a str) -> Self {
        self.source_context = Some(source_context);
        self
    }

    /// Marca a candidata como correção da versão vigente informada.
    pub fn superseding(mut self, current_entry_id: &'a str) -> Self {
        self.supersedes_id = Some(current_entry_id);
        self
    }
}
