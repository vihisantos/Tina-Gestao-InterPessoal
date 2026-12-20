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
        "no such table",
        "unique constraint",
        "foreign key constraint",
        "database is locked",
        "erro de banco de dados",
        "erro de migração",
        "erro de i/o",
        "checksum",
        ".db",
        "/home/",
        "c:\\",
        "\\\\",
    ];
    let lowered = message.to_lowercase();
    MARKERS.iter().any(|marker| lowered.contains(marker))
}
