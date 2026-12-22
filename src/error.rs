//! Tipos de erro da plataforma Tina.

use thiserror::Error;

/// Erro principal das operações da Tina.
#[derive(Error, Debug)]
pub enum TinaError {
    /// Falha em operação do banco local.
    #[error("erro de banco de dados: {0}")]
    Database(#[from] sqlx::Error),

    /// Falha em migração do banco de dados SQLite.
    #[error("erro de migração do banco de dados: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    /// Incompatibilidade de checksum que exige decisão explícita do operador.
    #[error("incompatibilidade de checksum de migration: {0}")]
    MigrationChecksumConflict(String),

    /// Falha de sistema de arquivos.
    #[error("erro de I/O: {0}")]
    Io(#[from] std::io::Error),

    /// Configuração inválida ou incompleta.
    #[error("configuração inválida: {0}")]
    Config(String),

    /// Falha ao interpretar `tina.toml`.
    #[error("erro ao ler TOML: {0}")]
    TomlParse(#[from] toml::de::Error),

    /// Falha ao gravar `tina.toml`.
    #[error("erro ao gravar TOML: {0}")]
    TomlWrite(#[from] toml::ser::Error),

    /// Falha de autenticação local.
    #[error("erro de autenticação: {0}")]
    Auth(String),

    /// Acesso negado por política local.
    #[error("acesso negado: {0}")]
    Unauthorized(String),

    /// Permissão insuficiente.
    #[error("permissão negada: {0}")]
    PermissionDenied(String),

    /// Falha em inferência com provedor de IA autorizado.
    #[error("erro de inferência: {0}")]
    Inference(String),

    /// Falha em execução de ferramenta.
    #[error("erro de ferramenta: {0}")]
    ToolError(String),

    /// Falha em delegação.
    #[error("erro de delegação: {0}")]
    Delegation(String),

    /// Falha em memória.
    #[error("erro de memória: {0}")]
    Memory(String),

    /// Falha no sistema de eventos.
    #[error("erro de evento: {0}")]
    Event(String),

    /// Resultado inválido.
    #[error("validação falhou: {0}")]
    Validation(String),

    /// Violação de regra de hierarquia organizacional.
    #[error("hierarquia inválida: {0}")]
    Hierarchy(String),

    /// Erro genérico.
    #[error("{0}")]
    Other(String),
}

/// Alias de resultado usado pelo núcleo da Tina.
pub type Result<T> = std::result::Result<T, TinaError>;

/// Mensagem única das leituras pontuais escopadas quando o registro
/// não existe **ou** não pertence à instalação atual. Os dois casos
/// devolvem exatamente o mesmo texto: distinguir "não encontrado" de
/// "fora de escopo" viraria um oráculo de existência de registros de
/// outra instalação (issue #9).
pub const IPC_NOT_FOUND_MESSAGE: &str = "O registro solicitado não foi encontrado.";

impl TinaError {
    /// Mensagem segura para atravessar a fronteira IPC (Tauri → frontend).
    ///
    /// Erros internos (banco, migração, I/O, configuração e TOML) nunca
    /// expõem detalhe de implementação — nada de texto de sqlx/SQLite,
    /// SQL, caminhos ou checksums. Eles viram uma mensagem genérica em
    /// pt-BR nomeando apenas a área da operação. A única exceção é o
    /// "registro não encontrado" do banco, que vira uma mensagem de
    /// domínio segura, sem o texto interno.
    ///
    /// Erros de domínio (autorização, permissão, validação, hierarquia
    /// e mensagens operacionais estáticas) atravessam como estão, para
    /// preservar as negações e validações que o usuário precisa ler.
    /// Como segunda camada, qualquer mensagem de domínio que contenha
    /// marcadores de detalhe interno também é substituída pela
    /// mensagem genérica.
    pub fn ipc_message(&self, operation: &str) -> String {
        let generic =
            || format!("Não foi possível concluir a operação de {operation}. Tente novamente.");
        match self {
            TinaError::Database(sqlx::Error::RowNotFound) => IPC_NOT_FOUND_MESSAGE.to_string(),
            // M2 (#169): código/nome duplicado nas áreas organizacionais
            // ganha mensagem de domínio específica, sem expor tabela,
            // coluna ou texto do SQLite. A classificação lê a constraint
            // violada só internamente: nem toda unicidade dessas áreas é
            // código/nome (a segunda organização pessoal viola o índice
            // de uma por instalação, e unicidade interna da transação,
            // como auditoria/histórico, não é duplicidade do usuário).
            // Fora dessas áreas segue genérica, porque unicidade pode
            // ser invariante interna (proposta pendente, revisão ativa).
            TinaError::Database(sqlx::Error::Database(db))
                if db.is_unique_violation()
                    && matches!(
                        operation,
                        "empresas" | "departamentos" | "cargos" | "funcionários"
                    ) =>
            {
                unique_violation_message(db.as_ref(), operation, &generic)
            }
            TinaError::Database(_)
            | TinaError::Migration(_)
            | TinaError::MigrationChecksumConflict(_)
            | TinaError::Io(_)
            | TinaError::Config(_)
            | TinaError::TomlParse(_)
            | TinaError::TomlWrite(_)
            | TinaError::Inference(_)
            | TinaError::ToolError(_)
            | TinaError::Delegation(_)
            | TinaError::Memory(_)
            | TinaError::Event(_) => generic(),
            TinaError::Auth(_)
            | TinaError::Unauthorized(_)
            | TinaError::PermissionDenied(_)
            | TinaError::Validation(_)
            | TinaError::Hierarchy(_)
            | TinaError::Other(_) => {
                let message = self.to_string();
                if contains_internal_detail(&message) {
                    generic()
                } else {
                    message
                }
            }
        }
    }
}

/// Mensagem de domínio para violação de unicidade nas áreas
/// organizacionais, classificada pela constraint violada sem expor
/// tabela, coluna, índice ou texto do SQLite:
///
/// - organização pessoal duplicada (índice de uma por instalação):
///   trocar o nome não destrava, então a orientação nomeia a regra;
/// - código/nome duplicado nas unicidades organizacionais conhecidas
///   (empresa, departamento, cargo e funcionário): orientação de
///   usar outro código ou nome;
/// - qualquer outra unicidade (invariante interna da transação, como
///   auditoria ou histórico): mensagem genérica, sem rotular como
///   duplicidade do usuário.
fn unique_violation_message(
    db: &dyn sqlx::error::DatabaseError,
    operation: &str,
    generic: &dyn Fn() -> String,
) -> String {
    let detail = format!("{} {}", db.constraint().unwrap_or_default(), db.message()).to_lowercase();
    // O SQLite nomeia as colunas do índice parcial, não o índice:
    // a organização pessoal duplicada viola só `installation_id`,
    // enquanto o nome duplicado viola `installation_id` + `name`.
    if detail.contains("idx_companies_one_personal")
        || (detail.contains("companies.installation_id") && !detail.contains("companies.name"))
    {
        "Já existe uma organização pessoal nesta instalação. Use a existente ou crie uma organização empresarial."
            .to_string()
    } else if [
        "companies.name",
        "departments.code",
        "positions.name",
        "employees.name",
    ]
    .iter()
    .any(|column| detail.contains(column))
    {
        format!(
            "Já existe um registro com esse código ou nome em {operation}. Use outro e tente novamente."
        )
    } else {
        generic()
    }
}

/// Marcadores de detalhe interno que nunca devem atravessar o IPC:
/// nomes de bibliotecas, fragmentos de SQL, erros crus do SQLite e
/// caminhos de arquivo. A comparação é insensível a caixa.
fn contains_internal_detail(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "sqlx",
        "sqlite",
        "select ",
        "insert into",
        "delete from",
        "update ",
        "drop table",
        "drop index",
        "alter table",
        "create table",
        "create index",
        "create trigger",
        "create view",
        "pragma",
        "attach ",
        "vacuum",
        "no such table",
        "no such column",
        "has no column",
        "unique constraint",
        "foreign key constraint",
        "constraint failed",
        "database is locked",
        "erro de banco de dados",
        "erro de migração",
        "erro de i/o",
        "checksum",
        ".db",
        ".sqlite",
        "tina.toml",
        "/home/",
        "/users/",
        "/tmp/",
        "/var/",
        "~/",
        "appdata",
        "\\\\",
    ];
    let lowered = message.to_lowercase();
    MARKERS.iter().any(|marker| lowered.contains(marker)) || has_windows_drive_path(&lowered)
}

/// Caminho absoluto do Windows (`C:/...` ou `C:\\...`) de qualquer
/// unidade, mesmo sem extensão conhecida (M1 da #169: `C:/dados/arquivo`
/// sem `.db` atravessava a segunda camada). Exige a barra logo após os
/// dois-pontos para não confundir horário ou proporção com caminho, e
/// que o caractere anterior à letra da unidade não seja alfanumérico:
/// sem essa fronteira, a janela `s:/` de `https://...` (ou `e:/` de
/// `chave:/valor`) genericizava mensagem de domínio legítima com link.
fn has_windows_drive_path(lowered: &str) -> bool {
    let bytes = lowered.as_bytes();
    bytes.windows(3).enumerate().any(|(index, window)| {
        let at_boundary = index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
        at_boundary
            && window[0].is_ascii_alphabetic()
            && window[1] == b':'
            && (window[2] == b'/' || window[2] == b'\\')
    })
}
