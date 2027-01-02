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

    /// Já existe uma geração ativa: a geração é uma por vez
    /// (cadeado do chat). Quem chama decide se isso é fila — a
    /// tarefa programada volta para `queued` — ou recusa imediata
    /// ao usuário, como no uso manual. A identificação é pelo
    /// tipo, nunca pelo texto da mensagem.
    #[error("já existe uma geração ativa")]
    GenerationBusy,

    /// A geração foi interrompida a pedido do proprietário (botão de
    /// parar do chat ou cancelamento de uma execução programada em
    /// andamento). Não é falha do provedor nem do trabalho: quem
    /// chama registra o desfecho como cancelamento, nunca como
    /// falha comum. A identificação é pelo tipo, nunca pelo texto.
    #[error("geração cancelada")]
    GenerationCancelled,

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

/// Forma segura de IPC de um erro, com a classificação de como ela
/// foi obtida: `genericized` diz se o texto original foi substituído
/// pela mensagem genérica da área (erro interno ou domínio
/// contaminado), em vez de atravessar como domínio limpo ou virar
/// uma orientação conhecida e segura. Quem combina mensagens (ex.:
/// o backup, ao juntar erro principal e falha de limpeza do
/// staging) usa essa classificação em vez de comparar o texto
/// genérico, que pode mudar sem quebrar a combinação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IpcMessage {
    pub(crate) text: String,
    pub(crate) genericized: bool,
}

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
    ///
    /// M3 (#169): inferência e ferramenta não atravessam como texto
    /// livre, porque o corpo cru do provedor, uma URL com credencial
    /// ou a chave poderiam vir embutidos numa mensagem futura dessas
    /// variantes. Só orientações conhecidas e seguras (lista fechada
    /// em `inference_ipc_message`/`tool_ipc_message`) viram texto
    /// pt-BR acionável — por exemplo, configurar a chave NVIDIA,
    /// chave recusada pelo provedor (HTTP 401/403) e limite de uso
    /// (HTTP 429). Qualquer outra mensagem dessas variantes, e a
    /// configuração fora da orientação conhecida do endpoint NVIDIA,
    /// vira a mensagem genérica da área.
    pub fn ipc_message(&self, operation: &str) -> String {
        self.ipc_message_classified(operation).text
    }

    /// A mesma forma segura de [`Self::ipc_message`], expondo se ela
    /// é a mensagem genérica da área (`genericized`) ou o texto de
    /// domínio limpo / uma orientação conhecida. É a única fonte da
    /// classificação: nenhum chamador precisa conhecer nem comparar
    /// o texto genérico.
    pub(crate) fn ipc_message_classified(&self, operation: &str) -> IpcMessage {
        let generic = || IpcMessage {
            text: format!("Não foi possível concluir a operação de {operation}. Tente novamente."),
            genericized: true,
        };
        let safe = |text: String| IpcMessage {
            text,
            genericized: false,
        };
        match self {
            TinaError::Database(sqlx::Error::RowNotFound) => safe(IPC_NOT_FOUND_MESSAGE.to_string()),
            // M2 (#169): funcionário duplicado no mesmo cargo bate
            // antes no trigger de identidade (migration 024), cuja
            // mensagem estática é conhecida; a matrícula é sempre
            // gerada na criação, então o conflito é o nome repetido
            // no cargo, e a orientação é a mesma do UNIQUE.
            TinaError::Database(sqlx::Error::Database(db))
                if operation == "funcionários" && db.message() == "employee identity conflict" =>
            {
                safe(
                    "Já existe um funcionário com esse nome neste cargo. Use outro nome e tente novamente."
                        .to_string(),
                )
            }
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
                unique_violation_message(db.as_ref(), operation)
                    .map(safe)
                    .unwrap_or_else(generic)
            }
            // Mensagem estática e segura, idêntica à que o
            // `Other` equivalente expunha: atravessa como está,
            // sem detalhe interno para sanitizar.
            TinaError::GenerationBusy | TinaError::GenerationCancelled => safe(self.to_string()),
            TinaError::Inference(message) => {
                inference_ipc_message(message).map(safe).unwrap_or_else(generic)
            }
            TinaError::ToolError(message) => {
                tool_ipc_message(message).map(safe).unwrap_or_else(generic)
            }
            // Única orientação de configuração conhecida e segura do
            // caminho de inferência: o endpoint fora do autorizado
            // não expõe a URL configurada, só a ação de corrigir.
            TinaError::Config(message) if message.trim() == "endpoint NVIDIA não autorizado" => {
                safe(
                    "O endpoint NVIDIA configurado não é autorizado. Verifique a configuração."
                        .to_string(),
                )
            }
            TinaError::Database(_)
            | TinaError::Migration(_)
            | TinaError::MigrationChecksumConflict(_)
            | TinaError::Io(_)
            | TinaError::Config(_)
            | TinaError::TomlParse(_)
            | TinaError::TomlWrite(_)
            | TinaError::Delegation(_)
            | TinaError::Memory(_)
            | TinaError::Event(_) => generic(),
            TinaError::Other(message) => {
                // O stream do chat sinaliza a recusa do provedor só
                // pelo código (`NVIDIA HTTP 401`); a orientação é a
                // mesma classificação da inferência, sem corpo cru.
                if let Some(guidance) = nvidia_http_message(message.trim()) {
                    safe(guidance)
                } else if contains_internal_detail(message) {
                    generic()
                } else {
                    safe(message.clone())
                }
            }
            TinaError::Auth(_)
            | TinaError::Unauthorized(_)
            | TinaError::PermissionDenied(_)
            | TinaError::Validation(_)
            | TinaError::Hierarchy(_) => {
                let message = self.to_string();
                if contains_internal_detail(&message) {
                    generic()
                } else {
                    safe(message)
                }
            }
        }
    }
}

/// URL com credencial embutida (`https://usuario:senha@host` ou
/// a forma sem esquema `//usuario:senha@host`) é
/// detalhe interno: o `@` antes do primeiro `/`, `?` ou `#` após o
/// esquema só aparece com userinfo. Link web comum, sem userinfo,
/// continua atravessando (R1).
fn has_url_with_credential(lowered: &str) -> bool {
    let mut rest = lowered;
    while let Some(pos) = rest.find("://") {
        let after_scheme = &rest[pos + 3..];
        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if authority.contains('@') {
            return true;
        }
        rest = &after_scheme[authority_end..];
    }
    // Forma sem esquema (M2 menor da auditoria da #194):
    // `//usuario:senha@host` também embute credencial. Exige
    // dois-pontos no userinfo para não barrar texto comum com
    // `//` ou arroba solta, e a autoridade encerra em espaço ou
    // delimitador, como no mascaramento de links. Nenhum
    // subdelimitador válido no userinfo encerra a autoridade:
    // `;` (M2 menor da auditoria da #196), `,`, `'` e `(`
    // (M1 menor da auditoria da #199) e também `)` (M1 menor
    // da auditoria da #205, o último subdelimitador que ainda
    // encerrava), pois `//usuario:senha,extra@host`,
    // `//usuario:senha)extra@host` e afins embutem a mesma
    // credencial. Vírgula de prosa não vira falso positivo:
    // ela vem seguida de espaço, que encerra a autoridade
    // antes de qualquer `@`, e sem dois-pontos no trecho não
    // há forma de credencial. Link legítimo entre parênteses
    // também não vira falso positivo, com ou sem caminho e
    // com porta (`(//exemplo.com:8080/ajuda)`,
    // `(//exemplo.com:8080)`, `(//exemplo.com)`): sem `@`
    // colado após o `)` não há userinfo, e o caminho encerra
    // a autoridade na barra antes do fechamento. O custo
    // aceito é texto colado sem espaço após o `)` em forma
    // de credencial (`(//exemplo.com:8080)contato:fulano@host`),
    // indistinguível de userinfo com `)` e porta no lugar da
    // senha, como já valia para a vírgula colada. Os
    // dois-pontos percent-encoded
    // (`%3A`, já em minúsculas aqui) contam como separador de
    // credencial. Host vazio também barra (M2 menor da
    // auditoria da #199): `//usuario:senha@` e
    // `//usuario:senha@/ajuda` expõem a credencial do mesmo
    // jeito, e a forma com esquema já barrava pelo laço acima.
    let mut rest = lowered;
    while let Some(pos) = rest.find("//") {
        let after = &rest[pos + 2..];
        let authority_end = after
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '/' | '?'
                            | '#'
                            | '<'
                            | '>'
                            | '"'
                            | '['
                            | ']'
                            | '{'
                            | '}'
                            | '|'
                            | '\\'
                            | '`'
                    )
            })
            .unwrap_or(after.len());
        let authority = &after[..authority_end];
        if let Some((userinfo, _host)) = authority.rsplit_once('@') {
            if userinfo.contains(':') || userinfo.contains("%3a") {
                return true;
            }
        }
        rest = &after[authority_end..];
    }
    false
}

/// Orientação acionável para a recusa do provedor sinalizada só
/// pelo código HTTP, sem corpo cru da resposta: 401/403 é chave
/// recusada, 429 é limite de uso, 404 é recurso/modelo ausente e
/// 5xx é indisponibilidade do provedor. Código fora dessas faixas
/// não vira orientação e cai na mensagem genérica da área.
fn nvidia_http_message(message: &str) -> Option<String> {
    let code: u16 = message.strip_prefix("NVIDIA HTTP ")?.trim().parse().ok()?;
    let guidance = match code {
        401 | 403 => {
            "A NVIDIA recusou a chave configurada. Verifique ou configure novamente a chave NVIDIA."
        }
        404 => {
            "A NVIDIA não encontrou o modelo ou recurso solicitado. Verifique o modelo configurado."
        }
        429 => "A NVIDIA atingiu o limite de uso no momento. Aguarde e tente novamente.",
        500..=599 => "A NVIDIA está indisponível no momento. Tente novamente mais tarde.",
        _ => return None,
    };
    Some(guidance.to_string())
}

/// Classificação fechada das mensagens de inferência conhecidas
/// (M3 da #169): cada orientação segura e acionável do caminho
/// NVIDIA vira texto pt-BR equivalente; qualquer outra mensagem
/// — corpo cru do provedor, URL, chave, SQL, caminho ou texto
/// futuro não classificado — não atravessa e vira a genérica.
/// Nova orientação de inferência só atravessa entrando nesta
/// lista, com teste dos dois lados.
fn inference_ipc_message(message: &str) -> Option<String> {
    let message = message.trim();
    if let Some(guidance) = nvidia_http_message(message) {
        return Some(guidance);
    }
    // Extração de memória e rascunho de desempenho detalham o
    // motivo estático da resposta inválida entre parênteses. O
    // detalhe só atravessa curto e sem marcador interno ou de
    // credencial; o restante da frase é fixo e conhecido.
    for (prefix, suffix) in [
        (
            "resposta de extração inválida (",
            "); nenhuma candidata foi gravada",
        ),
        (
            "resposta de rascunho inválida (",
            "); nenhum rascunho foi gravado",
        ),
    ] {
        if let Some(detail) = message
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(suffix))
        {
            if !detail.is_empty()
                && detail.chars().count() <= 80
                && !detail.contains(['{', '}', '"', '\\'])
                && !contains_internal_detail(detail)
            {
                return Some(format!("{prefix}{detail}{suffix}."));
            }
            return None;
        }
    }
    let guidance = match message {
        "configure a chave NVIDIA" => "Configure a chave NVIDIA para continuar.",
        "cofre NVIDIA indisponível" => {
            "O cofre da chave NVIDIA está indisponível. Tente novamente."
        }
        "cofre NVIDIA requer Windows" => "O cofre da chave NVIDIA requer Windows.",
        "cliente NVIDIA indisponível" => "O cliente NVIDIA está indisponível. Tente novamente.",
        "falha de conexão NVIDIA" => {
            "Não foi possível conectar à NVIDIA. Verifique sua conexão e tente novamente."
        }
        "resposta NVIDIA interrompida" => "A resposta da NVIDIA foi interrompida. Tente novamente.",
        "resposta NVIDIA excede limite" => {
            "A resposta da NVIDIA excedeu o limite aceito. Tente novamente."
        }
        "JSON NVIDIA inválido" | "catálogo NVIDIA inválido" => {
            "A NVIDIA retornou uma resposta inválida. Tente novamente."
        }
        "NVIDIA retornou erro" => "A NVIDIA retornou um erro. Tente novamente.",
        "catálogo NVIDIA vazio" => {
            "O catálogo de modelos da NVIDIA está vazio no momento. Tente novamente mais tarde."
        }
        "resposta inválida" => "O modelo retornou uma resposta inválida. Tente novamente.",
        "resposta do funcionário incompleta" => {
            "A resposta do funcionário ficou incompleta. Tente novamente."
        }
        _ => return None,
    };
    Some(guidance.to_string())
}

/// Classificação fechada das orientações de ferramenta e de
/// plano que o proprietário precisa ler (M3 e M3 restante da
/// #169): plano ativo, plano já decidido ou em estado que não
/// permite cancelar, retomar ou substituir, e plano alterado
/// após a apresentação. Falhas internas de protocolo de
/// ferramenta não atravessam como texto livre.
fn tool_ipc_message(message: &str) -> Option<String> {
    let message = message.trim();
    // Plano ativo com o id embutido (criação do plano): a
    // orientação atravessa sem o identificador interno.
    if message.starts_with("já existe um plano ativo (")
        && message.ends_with("); aprove, recuse ou cancele antes de continuar")
    {
        return Some(
            "Já existe um plano ativo. Aprove, recuse ou cancele o plano atual antes de continuar."
                .to_string(),
        );
    }
    // Estado do plano/etapa só atravessa traduzido e vindo da
    // lista fechada de estados conhecidos; estado desconhecido
    // (texto futuro ou contaminado) vira a genérica da área.
    for (prefix, guidance) in [
        (
            "plano não está aguardando autorização: ",
            "Este plano não está aguardando autorização",
        ),
        (
            "plano não pode ser cancelado no estado ",
            "Este plano não pode ser cancelado",
        ),
        (
            "plano não pode ser retomado no estado ",
            "Este plano não pode ser retomado",
        ),
        (
            "etapa em estado não executável: ",
            "Uma etapa do plano não está executável",
        ),
    ] {
        if let Some(state) = message.strip_prefix(prefix) {
            let label = plan_state_label(state.trim())?;
            return Some(format!("{guidance} (estado atual: {label})."));
        }
    }
    let guidance = match message {
        "já existe um plano ativo; aprove, recuse, cancele ou substitua o plano atual antes de continuar" => {
            "Já existe um plano ativo. Aprove, recuse, cancele ou substitua o plano atual antes de continuar."
        }
        "mensagem ausente" => {
            "Nenhuma mensagem disponível para continuar. Envie uma mensagem e tente novamente."
        }
        // Orientações de plano dos comandos de decisão, retomada,
        // cancelamento e substituição (M3 restante da #169): o
        // usuário precisa ler por que o plano não avançou, sem
        // detalhe interno.
        "o plano foi alterado após a apresentação; nova autorização necessária" => {
            "O plano foi alterado após a apresentação. Revise o plano e autorize novamente."
        }
        "plano não autorizado ou alterado após decisão" => {
            "O plano não está autorizado ou foi alterado após a decisão. Revise o plano e tente novamente."
        }
        "somente plano ativo pode ser substituído" => {
            "Somente um plano ativo pode ser substituído."
        }
        "plano excede limite de chamadas" => {
            "O plano excede o limite de chamadas permitido. Reduza as etapas e tente novamente."
        }
        _ => return None,
    };
    Some(guidance.to_string())
}

/// Rótulo pt-BR dos estados conhecidos de plano e de etapa, para
/// a orientação de estado atravessar legível sem expor o código
/// interno. Estado fora da lista não tem rótulo e genericiza.
fn plan_state_label(state: &str) -> Option<&'static str> {
    Some(match state {
        "draft" => "rascunho",
        "awaiting_authorization" => "aguardando autorização",
        "authorized" => "autorizado",
        "running" => "em execução",
        "completed" | "executed" => "concluído",
        "failed" => "com falha",
        "cancelled" => "cancelado",
        "rejected" => "recusado",
        "superseded" => "substituído",
        "planned" => "planejado",
        "skipped" => "ignorado",
        _ => return None,
    })
}

/// Mensagem de domínio para violação de unicidade nas áreas
/// organizacionais, classificada pela constraint violada sem expor
/// tabela, coluna, índice ou texto do SQLite:
///
/// - organização pessoal duplicada (índice de uma por instalação),
///   só na área de empresas: trocar o nome não destrava, então a
///   orientação nomeia a regra e tem precedência sobre o nome
///   duplicado nessa área; fora dela, a mesma unicidade é
///   invariante interna da transação e cai na específica da área
///   quando a coluna casa, ou na genérica;
/// - código/nome duplicado nas unicidades organizacionais conhecidas
///   (empresa, departamento, cargo e funcionário): orientação de
///   usar outro código ou nome;
/// - qualquer outra unicidade (invariante interna da transação, como
///   auditoria ou histórico): mensagem genérica, sem rotular como
///   duplicidade do usuário.
/// `None` é a mensagem genérica da área (quem chama a monta e marca
/// a classificação); `Some` é a orientação de domínio específica.
fn unique_violation_message(
    db: &dyn sqlx::error::DatabaseError,
    operation: &str,
) -> Option<String> {
    let detail = format!("{} {}", db.constraint().unwrap_or_default(), db.message()).to_lowercase();
    // O SQLite nomeia as colunas do índice parcial, não o índice:
    // a organização pessoal duplicada viola só `installation_id`,
    // enquanto o nome duplicado viola `installation_id` + `name`.
    // A2 (auditoria da PR #234): a orientação da organização
    // pessoal só vale na área de empresas, onde a criação acontece;
    // fora dela não rotula unicidade interna de outra transação.
    if operation == "empresas"
        && (detail.contains("idx_companies_one_personal")
            || (detail.contains("companies.installation_id")
                && !detail.contains("companies.name")))
    {
        Some(
            "Já existe uma organização pessoal nesta instalação. Use a existente ou crie uma organização empresarial."
                .to_string(),
        )
    } else if let Some(message) = match operation {
        // A coluna precisa casar com a área da operação: unicidade
        // de outra entidade dentro da mesma transação é invariante
        // interna e não vira orientação de duplicidade do usuário.
        "empresas" if detail.contains("companies.name") => Some(
            "Já existe uma empresa com esse nome nesta instalação. Use outro nome e tente novamente.",
        ),
        "departamentos" if detail.contains("departments.code") => Some(
            "Já existe um departamento com esse código nesta empresa. Use outro código e tente novamente.",
        ),
        "cargos" if detail.contains("positions.name") => Some(
            "Já existe um cargo com esse nome neste departamento. Use outro nome e tente novamente.",
        ),
        "funcionários" if detail.contains("employees.name") => Some(
            "Já existe um funcionário com esse nome neste cargo. Use outro nome e tente novamente.",
        ),
        _ => None,
    } {
        Some(message.to_string())
    } else {
        None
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
        "select*",
        "insert into",
        "replace into",
        "delete from",
        "update ",
        "on conflict",
        "union select",
        "union all",
        "group by",
        "order by",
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
        "no such index",
        "no such trigger",
        "no such view",
        "no such module",
        "has no column",
        "readonly database",
        "attempt to write a readonly",
        "disk image is malformed",
        "database disk image",
        "is not a database",
        "not a database",
        "foreign key mismatch",
        "datatype mismatch",
        "database schema has changed",
        "malformed database schema",
        "unable to open database",
        "database or disk is full",
        "error returned from database",
        "table already exists",
        "index already exists",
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
        ".sqlite3",
        ".sql",
        "tina.toml",
        "/home/",
        "/users/",
        "/tmp/",
        "/var/",
        "/etc/",
        "/opt/",
        "/usr/",
        "/root/",
        "/mnt/",
        "/media/",
        "/srv/",
        "/proc/",
        "/dev/",
        "/sys/",
        "/private/",
        "/volumes/",
        "~/",
        "../",
        "file://",
        "$home/",
        "${home}",
        "%userprofile%",
        "%localappdata%",
        "%temp%",
        "appdata",
        "\\\\",
        // Credenciais e segredos nunca atravessam, mesmo embutidos
        // numa mensagem de domínio ou num corpo cru do provedor.
        "nvapi-",
        "bearer ",
        "authorization:",
        "authorization =",
        "api_key",
        "api-key",
        "x-api-key",
        "access_token",
        "refresh_token",
        "token=",
        "?key=",
        "&key=",
        "password=",
        "password:",
        "senha=",
        "secret=",
    ];
    let lowered = message.to_lowercase();
    MARKERS.iter().any(|marker| lowered.contains(marker))
        || has_windows_path(&lowered)
        || has_url_with_credential(&lowered)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt;

    /// Erro de unicidade sintético para classificar detalhe que o
    /// SQLite real não produz numa violação só (índice da
    /// organização pessoal junto de outra coluna): é o único jeito
    /// determinístico de provar precedência e queda para a
    /// específica da área fora de empresas.
    #[derive(Debug)]
    struct ErroUnicidadeFalso {
        constraint: &'static str,
        message: &'static str,
    }

    impl fmt::Display for ErroUnicidadeFalso {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{}", self.message)
        }
    }

    impl std::error::Error for ErroUnicidadeFalso {}

    impl sqlx::error::DatabaseError for ErroUnicidadeFalso {
        fn message(&self) -> &str {
            self.message
        }

        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }

        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }

        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }

        fn constraint(&self) -> Option<&str> {
            Some(self.constraint)
        }

        fn kind(&self) -> sqlx::error::ErrorKind {
            sqlx::error::ErrorKind::UniqueViolation
        }
    }

    /// A2 (auditoria da PR #234): dentro de empresas a orientação
    /// da organização pessoal tem precedência sobre o nome
    /// duplicado; fora de empresas ela não aparece — cai na
    /// específica da área quando a coluna casa e na genérica
    /// quando não casa, sem expor índice, tabela ou coluna.
    #[test]
    fn duplicidade_organizacao_pessoal_so_em_empresas_com_precedencia() {
        let pessoal_e_nome = ErroUnicidadeFalso {
            constraint: "idx_companies_one_personal",
            message: "UNIQUE constraint failed: companies.installation_id, companies.name",
        };
        assert_eq!(
            unique_violation_message(&pessoal_e_nome, "empresas").as_deref(),
            Some("Já existe uma organização pessoal nesta instalação. Use a existente ou crie uma organização empresarial.")
        );
        for area in ["departamentos", "cargos", "funcionários"] {
            // Fora de empresas, sem coluna da área casando, é a
            // genérica (`None`): nenhum detalhe da constraint sai.
            assert_eq!(
                unique_violation_message(&pessoal_e_nome, area),
                None,
                "{area}"
            );
        }

        // Fora de empresas, a específica da área continua valendo
        // quando a coluna violada casa com ela.
        let pessoal_e_codigo = ErroUnicidadeFalso {
            constraint: "idx_companies_one_personal",
            message: "UNIQUE constraint failed: departments.code",
        };
        assert_eq!(
            unique_violation_message(&pessoal_e_codigo, "departamentos").as_deref(),
            Some("Já existe um departamento com esse código nesta empresa. Use outro código e tente novamente.")
        );
    }
    /// Menor m1 da auditoria da #252: a classificação expõe se a
    /// forma segura é a genérica, sem ninguém comparar texto.
    /// Domínio limpo e orientação conhecida não genericizam;
    /// interno e domínio contaminado, sim. A forma segura é
    /// exatamente a de `ipc_message` nos dois casos.
    #[test]
    fn ipc_message_classified_expoe_se_genericizou() {
        let casos: Vec<(TinaError, bool)> = vec![
            (TinaError::Validation("nome inválido".into()), false),
            (
                TinaError::Validation("falha em /home/usuario/tina.db".into()),
                true,
            ),
            (TinaError::Other("Funcionário não encontrado".into()), false),
            // Orientação conhecida: não é genérica nem o texto cru.
            (TinaError::Other("NVIDIA HTTP 401".into()), false),
            (TinaError::Other("segredo em /home/usuario".into()), true),
            (
                TinaError::Io(std::io::Error::other("falha em /home/usuario")),
                true,
            ),
            (
                TinaError::Inference("configure a chave NVIDIA".into()),
                false,
            ),
            (TinaError::Inference("corpo cru do provedor".into()), true),
            (TinaError::Database(sqlx::Error::RowNotFound), false),
            (TinaError::GenerationBusy, false),
        ];
        for (erro, genericized) in casos {
            let classified = erro.ipc_message_classified("backup");
            assert_eq!(classified.genericized, genericized, "{erro}");
            assert_eq!(classified.text, erro.ipc_message("backup"), "{erro}");
        }
        let orientacao =
            TinaError::Other("NVIDIA HTTP 401".into()).ipc_message_classified("backup");
        assert!(
            orientacao.text.contains("recusou a chave"),
            "{}",
            orientacao.text
        );
        assert!(!orientacao.text.contains("HTTP 401"), "{}", orientacao.text);
    }
}
