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
    MARKERS.iter().any(|marker| lowered.contains(marker)) || has_windows_path(&lowered)
}

/// Caminho do Windows em qualquer das formas que vazam estrutura de
/// disco local, mesmo sem extensão conhecida (M1/A3/R1/R2 da #169):
///
/// - absoluto de unidade (`C:/...`, `C:\...`), inclusive colado em
///   alfanumérico (`1C:/dados`, `xC:/dados` — R2);
/// - drive-relativo (`C:arquivo`, `C:.\arquivo` — A3), exigindo que o
///   caractere anterior à unidade não seja letra: sem isso, texto
///   colado tipo `chave:valor` (janela `e:v`) genericizaria mensagem
///   legítima. Drive-relativo colado em letra segue como limite;
/// - relativo ou enraizado com barra invertida simples
///   (`dados\arquivo`, `\dados\arquivo` — A3). Barra invertida entre
///   segmentos não aparece em mensagem de domínio em pt-BR; texto
///   com escape literal tipo `a\b` genericiza, custo aceito da
///   segunda camada.
///
/// Links `http(s)://` são mascarados antes da varredura: a janela
/// `s:/` do esquema e um segmento em forma de unidade dentro da URL
/// (`https://exemplo.com/C:/dados` — R1) não são caminho local. Só
/// `http`/`https` mascaram: `file:///C:/...` é caminho e continua
/// barrado. O mascaramento encerra em separadores (`;`, `,`, `?`,
/// `&`, `#`, `=` e delimitadores), então caminho colado depois de
/// um deles (`https://exemplo.com/ajuda;C:/segredo`) ou fora do
/// link, na mesma mensagem, segue barrado.
/// Horário e proporção (`10:30`, `1:2`) não casam: a unidade é letra
/// e o drive-relativo exige segmento iniciado por letra, `.` ou `_`.
/// Limites nomeados: drive-relativo de um caractere (`C:a`) ou com
/// segmento iniciado por dígito (`C:1arquivo`) atravessa como
/// fragmento curto; rótulo de uma letra colado nos dois-pontos
/// (`nota a:revisar`) genericiza, custo aceito da segunda camada.
fn has_windows_path(lowered: &str) -> bool {
    let bytes = mask_http_urls(lowered.as_bytes());
    let is_path_char =
        |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-');

    for index in 0..bytes.len() {
        let byte = bytes[index];
        // Unidade: letra seguida de dois-pontos.
        if byte.is_ascii_alphabetic() && bytes.get(index + 1) == Some(&b':') {
            match bytes.get(index + 2) {
                // Absoluto, colado ou não (R2).
                Some(b'/') | Some(b'\\') => return true,
                // Drive-relativo (A3): segmento após os dois-pontos,
                // sem letra antes da unidade.
                Some(&next)
                    if (next.is_ascii_alphabetic() || matches!(next, b'.' | b'_'))
                        && (index == 0 || !bytes[index - 1].is_ascii_alphabetic())
                        && bytes
                            .get(index + 3)
                            .is_some_and(|&after| is_path_char(after)) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        // Barra invertida simples entre segmentos, ou enraizada no
        // início de um token (A3). A forma UNC (`\\servidor`) já é
        // marcador na lista acima.
        if byte == b'\\' {
            let before = index.checked_sub(1).map(|i| bytes[i]);
            let after = bytes.get(index + 1).copied();
            // Segmento de um caractere também conta (`dados\x`,
            // escape literal `a\b`): barra invertida colada em
            // segmento não aparece em mensagem de domínio.
            let segment_after = after.is_some_and(is_path_char);
            let glued_before = before.is_some_and(is_path_char);
            let rooted = before.is_none_or(|prev| {
                prev.is_ascii_whitespace() || matches!(prev, b'(' | b'"' | b'\'' | b'=')
            });
            if segment_after && (glued_before || rooted) {
                return true;
            }
        }
    }
    false
}

/// Substitui cada link `http://`/`https://` por espaços, preservando
/// os índices, para a varredura de caminho não enxergar o esquema
/// nem os segmentos da URL (R1 da #169). O mascaramento para em
/// espaço, delimitador ou separador (`;`, `,`, `?`, `&`, `#`, `=`,
/// `|`, barra invertida): o que vem depois de um separador não é
/// tratado como parte do link, então caminho local colado ali
/// (`.../ajuda;C:/segredo`) continua visível para a varredura.
fn mask_http_urls(bytes: &[u8]) -> Vec<u8> {
    let mut masked = bytes.to_vec();
    let mut index = 0;
    while index < bytes.len() {
        let scheme_len = if bytes[index..].starts_with(b"https://") {
            Some(8)
        } else if bytes[index..].starts_with(b"http://") {
            Some(7)
        } else {
            None
        };
        // O esquema precisa começar num token: `xhttps://` não é link.
        let at_token_start = index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
        match scheme_len {
            Some(len) if at_token_start => {
                let mut end = index + len;
                while end < bytes.len()
                    && !bytes[end].is_ascii_whitespace()
                    && !matches!(
                        bytes[end],
                        b'<' | b'>'
                            | b'"'
                            | b'\''
                            | b'('
                            | b')'
                            | b'['
                            | b']'
                            | b'{'
                            | b'}'
                            | b';'
                            | b','
                            | b'?'
                            | b'&'
                            | b'#'
                            | b'='
                            | b'|'
                            | b'\\'
                            | b'`'
                    )
                {
                    end += 1;
                }
                masked[index..end].fill(b' ');
                index = end;
            }
            _ => index += 1,
        }
    }
    masked
}
