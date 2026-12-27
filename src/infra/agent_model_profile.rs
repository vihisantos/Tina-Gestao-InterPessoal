//! Acesso fail-closed aos perfis de modelo NVIDIA aprovados.
//!
//! Este módulo é deliberadamente pequeno: a decisão de qual modelo pode ser
//! executado não é derivada do valor legado em `employees.model_config`, nem
//! de entradas recebidas pelo IPC. O chamador precisa fornecer o escopo de
//! instalação resolvido pelo backend; a consulta retorna somente um perfil
//! aprovado e ainda compatível com o contexto organizacional atual.

use sqlx::SqlitePool;

use crate::error::Result;

/// Modelos NVIDIA NIM conhecidos pelo código (catálogo local de aprovação).
///
/// Fontes no repositório: defaults de `NvidiaConfig` (`src/config.rs`),
/// registro por papel do `ModelRouter` (`src/route/router.rs`) e modelo
/// provisório de funcionário (`src/infra/employee.rs`). A aprovação é
/// fail-closed: um modelo fora desta lista é rejeitado até ser incluído aqui
/// deliberadamente. A validação contra o catálogo remoto da NVIDIA exige
/// credencial e rede, e fica fora deste escopo local-first.
pub(crate) const KNOWN_NVIDIA_MODELS: &[&str] = &[
    "nvidia/nemotron-3.5-bolt-e4b",
    "nvidia/nemotron-3.5-lightning-30b-a3b",
    "nvidia/nemotron-3.5-super-vl-120b-a12b",
    "nvidia/nemotron-3-ultra-550b-a55b",
];

/// Valida formato e existência local do identificador de modelo NIM.
///
/// Formato aceito: `publicador/modelo`, com cada parte em minúsculas usando
/// apenas letras, dígitos, `.`, `-` e `_`, sem separadores nas bordas nem
/// separadores consecutivos. Depois do formato, o modelo precisa constar em
/// [`KNOWN_NVIDIA_MODELS`]: um identificador bem-formado mas desconhecido é
/// tratado como modelo inexistente/incompatível e rejeitado.
fn validate_nvidia_model_id(nvidia_model_id: &str) -> Result<()> {
    fn valid_part(part: &str) -> bool {
        !part.is_empty()
            && part.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_')
            })
            && part
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            && part
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            && !part.contains("..")
            && !part.contains("--")
            && !part.contains("__")
            && !part.contains(".-")
            && !part.contains("-.")
    }

    let mut parts = nvidia_model_id.split('/');
    let format_ok = matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(publisher), Some(model), None) if valid_part(publisher) && valid_part(model)
    );
    if !format_ok {
        return Err(crate::error::TinaError::Validation(
            "identificador de modelo NVIDIA inválido".into(),
        ));
    }
    if !KNOWN_NVIDIA_MODELS.contains(&nvidia_model_id) {
        return Err(crate::error::TinaError::Validation(
            "modelo NVIDIA fora do catálogo conhecido".into(),
        ));
    }
    Ok(())
}

/// Perfil de modelo fixado para um funcionário.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, sqlx::FromRow)]
pub struct ApprovedAgentModelProfile {
    /// Funcionário ao qual o perfil pertence.
    pub employee_id: String,
    /// Identificador estável do modelo NVIDIA NIM aprovado.
    pub nvidia_model_id: String,
    /// Revisão monotônica do perfil.
    pub revision: i64,
    /// Instalação autenticada do proprietário.
    pub installation_id: String,
    /// Empresa capturada no momento da aprovação.
    pub company_id_at_approval: String,
    /// Departamento capturado no momento da aprovação.
    pub department_id_at_approval: String,
    /// Cargo capturado no momento da aprovação.
    pub position_id_at_approval: String,
    /// Proprietário que aprovou o perfil.
    pub owner_uuid: String,
    /// Instante da aprovação.
    pub approved_at: String,
}

/// Repositório de leitura para o ponto de execução do agente.
pub struct AgentModelProfileRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> AgentModelProfileRepository<'a> {
    /// Cria um repositório vinculado ao banco local já migrado.
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Persiste uma aprovação realizada pelo proprietário.
    ///
    /// A instalação e o proprietário são recebidos do contexto autenticado pelo
    /// chamador; os gatilhos SQLite ainda revalidam toda a cadeia organizacional.
    pub async fn approve_for_employee(
        &self,
        employee_id: &str,
        installation_id: &str,
        owner_uuid: &str,
        company_id_at_approval: &str,
        department_id_at_approval: &str,
        position_id_at_approval: &str,
        nvidia_model_id: &str,
        justification: &str,
    ) -> Result<ApprovedAgentModelProfile> {
        if employee_id.trim().is_empty()
            || installation_id.trim().is_empty()
            || owner_uuid.trim().is_empty()
            || company_id_at_approval.trim().is_empty()
            || department_id_at_approval.trim().is_empty()
            || position_id_at_approval.trim().is_empty()
            || justification.trim().is_empty()
        {
            return Err(crate::error::TinaError::Validation(
                "perfil NVIDIA inválido".into(),
            ));
        }
        validate_nvidia_model_id(nvidia_model_id)?;

        // A aprovação roda na transação de escrita do proprietário
        // (`BEGIN IMMEDIATE` + contexto de autoria): o lock de escrita
        // serializa o cálculo `MAX(revision) + 1` com o INSERT entre
        // aprovações concorrentes, e o gatilho de auditoria da migration 023
        // registra o evento de sucesso com o ator verificado na mesma
        // transação. Em qualquer falha, o rollback descarta perfil e evento.
        let mut tx = crate::infra::audit::begin_owner_write_immediate(
            self.pool,
            installation_id,
            owner_uuid,
        )
        .await?;

        // Uma nova aprovação cria uma revisão: transferências de cargo,
        // departamento ou empresa invalidam a revisão anterior, mas não podem
        // impedir uma aprovação posterior (a PK antiga por employee_id impedia
        // exatamente isso).
        let revision: i64 = sqlx::query_scalar(
            r#"
            SELECT COALESCE(MAX(revision), 0) + 1
            FROM agent_model_profiles
            WHERE employee_id = ? AND installation_id = ? AND owner_uuid = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(owner_uuid)
        .fetch_one(&mut *tx)
        .await?;

        let id = sqlx::query(
            r#"
            INSERT INTO agent_model_profiles (
                employee_id,
                installation_id,
                company_id_at_approval,
                department_id_at_approval,
                position_id_at_approval,
                nvidia_model_id,
                approved_by,
                owner_uuid,
                justification,
                revision
            ) VALUES (?, ?, ?, ?, ?, ?, 'owner', ?, ?, ?)
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(company_id_at_approval)
        .bind(department_id_at_approval)
        .bind(position_id_at_approval)
        .bind(nvidia_model_id)
        .bind(owner_uuid)
        .bind(justification.trim())
        .bind(revision)
        .execute(&mut *tx)
        .await?;

        if id.rows_affected() != 1 {
            return Err(crate::error::TinaError::Other(
                "aprovação NVIDIA não persistida".into(),
            ));
        }

        // Lê de volta a revisão recém-inserida dentro da mesma transação:
        // filtrar pela revisão calculada evita devolver a aprovação de outro
        // escritor concorrente.
        let profile = sqlx::query_as::<_, ApprovedAgentModelProfile>(
            r#"
            SELECT employee_id, nvidia_model_id, revision, installation_id,
                   company_id_at_approval, department_id_at_approval,
                   position_id_at_approval, owner_uuid, approved_at
            FROM agent_model_profiles
            WHERE employee_id = ? AND installation_id = ? AND owner_uuid = ?
              AND revision = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(owner_uuid)
        .bind(revision)
        .fetch_one(&mut *tx)
        .await?;

        crate::infra::audit::commit_owner_write(tx, installation_id).await?;
        Ok(profile)
    }

    /// Obtém o perfil executável para o funcionário no escopo autenticado.
    ///
    /// A consulta nega por padrão: perfil ausente, instalação divergente,
    /// proprietário divergente, funcionário/cargo/departamento/empresa
    /// inativos ou qualquer mudança de contexto retornam `None`.
    pub async fn find_executable_for_employee(
        &self,
        installation_id: &str,
        owner_uuid: &str,
        employee_id: &str,
    ) -> Result<Option<ApprovedAgentModelProfile>> {
        let row = sqlx::query_as::<_, ApprovedAgentModelProfile>(
            r#"
            SELECT
                a.employee_id,
                a.nvidia_model_id,
                a.revision,
                a.installation_id,
                a.company_id_at_approval,
                a.department_id_at_approval,
                a.position_id_at_approval,
                a.owner_uuid,
                a.approved_at
            FROM approved_active_agent_models a
            WHERE a.employee_id = ?
              AND a.installation_id = ?
              AND a.owner_uuid = ?
            LIMIT 1
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(owner_uuid)
        .fetch_optional(self.pool)
        .await?;

        // F9: o catálogo conhecido também é imposto na execução, não só na
        // aprovação — um modelo removido do catálogo deixa de ser executável
        // mesmo que a view ainda retorne o perfil.
        Ok(row.filter(|profile| validate_nvidia_model_id(&profile.nvidia_model_id).is_ok()))
    }

    /// Indica se o funcionário já possui algum perfil aprovado no contexto
    /// autenticado, mesmo que a view fail-closed o exclua hoje. Usado apenas
    /// para diagnosticar a negação: `true` significa que uma aprovação
    /// anterior existe, mas deixou de ser compatível com o cargo ou a
    /// organização atual; `false` significa que nunca houve aprovação.
    pub async fn has_any_profile_for_employee(
        &self,
        installation_id: &str,
        owner_uuid: &str,
        employee_id: &str,
    ) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM agent_model_profiles
            WHERE employee_id = ? AND installation_id = ? AND owner_uuid = ?
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(owner_uuid)
        .fetch_one(self.pool)
        .await?;

        Ok(count > 0)
    }
}

/// Sinais estruturados usados pela recomendação de modelo (#22).
///
/// Todos os valores vêm do backend (cargo e funcionário reais resolvidos na
/// instalação autenticada e concessões ativas de ferramentas); nenhum sinal
/// é aceito do IPC ou do modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRecommendationSignals {
    /// Nível hierárquico do cargo (0 = topo).
    pub position_level: i32,
    /// Nível de autoridade do cargo.
    pub authority_level: i32,
    /// Descrição cadastrada do cargo, se houver.
    pub position_description: Option<String>,
    /// Responsabilidades cadastradas do funcionário, se houver.
    pub responsibilities: Option<String>,
    /// Ferramentas permitidas ativas do funcionário (nomes exatos).
    pub allowed_tools: Vec<String>,
}

/// Modelo do catálogo que não foi recomendado, com o motivo em pt-BR.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RejectedModelAlternative {
    /// Identificador do modelo não recomendado.
    pub nvidia_model_id: String,
    /// Por que este modelo não foi o recomendado para os sinais atuais.
    pub reason: String,
}

/// Resultado puro da recomendação de modelo, antes do escopo organizacional.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ModelRecommendation {
    /// Modelo recomendado, sempre um dos [`KNOWN_NVIDIA_MODELS`].
    pub recommended_model_id: String,
    /// Tier da recomendação: `visao`, `raciocinio-complexo`, `leve` ou
    /// `operacional-padrao`.
    pub tier: String,
    /// Justificativa completa em pt-BR, com sinais e alternativas.
    pub justification: String,
    /// Sinais considerados, em linguagem simples.
    pub signals_used: Vec<String>,
    /// Por que cada outro modelo do catálogo não foi recomendado.
    pub alternatives: Vec<RejectedModelAlternative>,
    /// `true` quando os sinais são insuficientes ou ambíguos e o tier
    /// padrão conservador foi recomendado declarando a incerteza.
    pub uncertain: bool,
}

/// Recomendação de modelo para um funcionário, com o escopo organizacional
/// resolvido pelo backend para o proprietário aprovar junto (#22).
///
/// A recomendação é apenas uma sugestão: ela nunca grava aprovação. A
/// aprovação continua sendo o ato explícito do proprietário em
/// `owner_approve_agent_model`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AgentModelRecommendation {
    /// Funcionário para o qual o modelo foi recomendado.
    pub employee_id: String,
    /// Empresa real do funcionário, resolvida pelo backend.
    pub company_id: String,
    /// Departamento real do funcionário, resolvido pelo backend.
    pub department_id: String,
    /// Cargo real do funcionário, resolvido pelo backend.
    pub position_id: String,
    /// Modelo recomendado, sempre um dos [`KNOWN_NVIDIA_MODELS`].
    pub recommended_model_id: String,
    /// Tier da recomendação (ver [`ModelRecommendation::tier`]).
    pub tier: String,
    /// Justificativa completa em pt-BR, com sinais e alternativas.
    pub justification: String,
    /// Sinais considerados, em linguagem simples.
    pub signals_used: Vec<String>,
    /// Por que cada outro modelo do catálogo não foi recomendado.
    pub alternatives: Vec<RejectedModelAlternative>,
    /// `true` quando a recomendação declara incerteza por sinais
    /// insuficientes ou ambíguos.
    pub uncertain: bool,
}

/// Contexto organizacional e sinais brutos de um funcionário para a
/// recomendação, resolvidos no escopo da instalação autenticada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecommendationContext {
    /// Funcionário resolvido.
    pub employee_id: String,
    /// Empresa real do funcionário.
    pub company_id: String,
    /// Departamento real do funcionário.
    pub department_id: String,
    /// Cargo real do funcionário.
    pub position_id: String,
    /// Nível hierárquico do cargo (0 = topo).
    pub position_level: i32,
    /// Nível de autoridade do cargo.
    pub authority_level: i32,
    /// Descrição cadastrada do cargo, se houver.
    pub position_description: Option<String>,
    /// Responsabilidades cadastradas do funcionário, se houver.
    pub responsibilities: Option<String>,
    /// Ferramentas permitidas ativas do funcionário (nomes exatos).
    pub allowed_tools: Vec<String>,
}

/// Linha da consulta de contexto de recomendação, antes das ferramentas.
#[derive(Debug, sqlx::FromRow)]
struct RecommendationContextRow {
    employee_id: String,
    company_id: String,
    department_id: String,
    position_id: String,
    position_level: i32,
    authority_level: i32,
    position_description: Option<String>,
    responsibilities: Option<String>,
}

impl<'a> AgentModelProfileRepository<'a> {
    /// Resolve o contexto de recomendação do funcionário somente dentro da
    /// instalação informada e com a cadeia organizacional ativa, incluindo
    /// as ferramentas permitidas ativas (#58).
    ///
    /// Funcionário inexistente, de outra instalação ou com cadeia inativa
    /// retorna `None`: a recomendação nunca vaza escopo de outra instalação
    /// nem recomenda modelo para uma cadeia que não pode executar.
    pub async fn recommendation_context_for_employee(
        &self,
        installation_id: &str,
        employee_id: &str,
    ) -> Result<Option<RecommendationContext>> {
        let row = sqlx::query_as::<_, RecommendationContextRow>(
            r#"
            SELECT e.id AS employee_id, c.id AS company_id,
                   d.id AS department_id, p.id AS position_id,
                   p.level AS position_level,
                   p.authority_level AS authority_level,
                   p.description AS position_description,
                   e.responsibilities AS responsibilities
            FROM employees e
            JOIN positions p ON p.id = e.position_id
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE e.id = ? AND c.installation_id = ?
              AND e.status = 'active' AND p.status = 'active'
              AND d.status = 'active' AND c.status = 'active'
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(self.pool)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        let grants = crate::infra::agent_permissions::list_active_grants(
            self.pool,
            installation_id,
            employee_id,
        )
        .await?;
        let allowed_tools: Vec<String> = grants.into_iter().map(|grant| grant.tool).collect();

        Ok(Some(RecommendationContext {
            employee_id: row.employee_id,
            company_id: row.company_id,
            department_id: row.department_id,
            position_id: row.position_id,
            position_level: row.position_level,
            authority_level: row.authority_level,
            position_description: row.position_description,
            responsibilities: row.responsibilities,
            allowed_tools,
        }))
    }
}

/// Remove acentos e baixa a caixa para casar termos em pt-BR de forma
/// determinística, sem depender de biblioteca de normalização.
///
/// Exceção de homógrafo (F16 da reauditoria 12 da PR #166, issue
/// #172): "más", plural feminino de mau, tem grafia acentuada
/// distinta do conectivo de contraste "mas", que nunca leva acento.
/// Remover o acento fazia o adjetivo virar conectivo e encerrar o
/// alcance da negação ("conforme as más condições de trabalho"
/// invertia para VL). O token acentuado isolado vira o marcador
/// interno "maas" antes da remoção de acentos, para seguir adjetivo
/// em todo o desenho (transparente na fronteira de determinante,
/// ver `is_adjectival_transparent_at_boundary`). Sem acento, "mas"
/// segue ambíguo e só o contexto o desambigua em
/// `token_segments`, sempre sem vírgula anterior: determinante,
/// numeral ou "e" de pilha como token imediatamente anterior, ou
/// pilha curta de até três adjetivos plurais intervenientes em
/// "-as"/"-es"/"-is" (com um "e" opcional entre eles) ancorada
/// em determinante ou numeral e seguida de substantivo plural
/// aceito pela heurística de conteúdo (pelo menos quatro
/// letras, terminado em "-s" mas não em "-os"). Numeral inclui
/// a classe fechada, algarismo puro (com indicador ordinal
/// opcional) e ordinais além de terceiro. Fora desse contexto
/// vale o contraste, e o resíduo (ex.: "conforme mas listas"
/// nu, sem âncora; pilha com mais de três adjetivos
/// intervenientes ou sem âncora; interveniente fora de
/// "-as"/"-es"/"-is", como "suas comuns mas listas";
/// substantivo seguinte em "-os", como "suas novas mas fotos";
/// numeral em forma mista como "2a") segue ambíguo na issue
/// #172.
fn normalize_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut normalized = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        let is_mas_adjective = index + 2 < chars.len()
            && chars[index].to_lowercase().next() == Some('m')
            && chars[index + 1].to_lowercase().next() == Some('á')
            && chars[index + 2].to_lowercase().next() == Some('s')
            && (index == 0 || !chars[index - 1].is_alphanumeric())
            && (index + 3 == chars.len() || !chars[index + 3].is_alphanumeric());
        if is_mas_adjective {
            normalized.push_str("maas");
            index += 3;
            continue;
        }
        let lower = chars[index].to_lowercase().next().unwrap_or(chars[index]);
        normalized.push(match lower {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        });
        index += 1;
    }
    normalized
}

/// Sufixos de flexão/derivação aceitos depois de um radical.
///
/// O casamento por radical é controlado: um token só conta quando é o
/// radical exato ou o radical seguido de um destes sufixos (plural,
/// gênero, formas verbais e derivações conhecidas em pt-BR/en). Sem
/// isso, prefixo solto gerava falsos positivos como "fotossíntese"
/// contando como "foto" (auditoria da PR #166, F1).
const STEM_SUFFIXES: &[&str] = &[
    "s",
    "m",
    "ns",
    "mente",
    "izar",
    "izando",
    "izacao",
    "izado",
    "izada",
    "izados",
    "izadas",
    "grafia",
    "grafias",
    "grafar",
    "grafico",
    "grafica",
    "graficos",
    "graficas",
    "grafo",
    "grafos",
    "grafando",
    "grafado",
    "grafada",
    "ar",
    "acao",
    "acoes",
    "ado",
    "ada",
    "ados",
    "adas",
    "ando",
    "a",
    "am",
    "ou",
    "amento",
    "amentos",
    "o",
    "os",
    "as",
    "ista",
    "istas",
    "ia",
    "ias",
    "ico",
    "ica",
    "icos",
    "icas",
    "icamente",
    "cao",
    "coes",
    "r",
    "do",
    "da",
    "ndo",
    "amente",
    "al",
    "ais",
    "ao",
    "oes",
    "ativo",
    "ativa",
    "ativos",
    "ativas",
    "idade",
    "idades",
    "e",
    "es",
    "er",
    "ido",
    "ida",
    "endo",
    "em",
    "ens",
    "dor",
    "dora",
    "dores",
    "ador",
    "adora",
    "ing",
    "ers",
    "ed",
    "graphy",
    "graphic",
    "graphics",
    "processing",
    "analysis",
    "analyzer",
    "analyser",
    "capture",
    "reader",
    "scanner",
    "scan",
    "view",
    "viewer",
    "ize",
    "ise",
    "ization",
    "isation",
    "detect",
    "detection",
    "recognition",
];

/// Um token casa com um radical quando é o radical exato ou o radical
/// seguido de sufixo de flexão/derivação conhecido. Radicais curtos
/// (menos de 3 letras, como o "de" das frases) só casam exatos.
fn token_matches_stem(token: &str, stem: &str) -> bool {
    if token == stem {
        return true;
    }
    if stem.chars().count() < 3 {
        return false;
    }
    token
        .strip_prefix(stem)
        .is_some_and(|suffix| STEM_SUFFIXES.contains(&suffix))
}

/// Tokens de negação em pt-BR (texto já normalizado, sem acentos).
const NEGATION_TOKENS: &[&str] = &[
    "nao", "nem", "sem", "nunca", "jamais", "nenhum", "nenhuma", "nenhuns", "nenhumas", "nada",
    "tampouco",
];

/// Conectivos de contraste: encerram o alcance de uma negação anterior
/// ("não é texto, mas imagem" — o termo depois do contraste é positivo).
const CONTRAST_TOKENS: &[&str] = &["mas", "porem", "contudo", "todavia", "entretanto"];

/// Conjunções que ligam itens de uma lista coordenada sob a mesma
/// negação ("imagens, documentos e fotos" sob o mesmo "não").
const CONJUNCTION_TOKENS: &[&str] = &["e", "nem", "ou"];

/// Negações que também anulam a ocorrência quando vêm depois dela,
/// como sujeito negado ("imagens não fazem parte das atribuições").
const POSTPOSED_NEGATION_TOKENS: &[&str] = &["nao", "nunca", "jamais"];

/// Tokens funcionais (artigos, preposições, pronomes e conjunções):
/// nunca abrem um predicado novo depois de vírgula.
const FUNCTION_TOKENS: &[&str] = &[
    "e",
    "nem",
    "ou",
    "o",
    "a",
    "os",
    "as",
    "um",
    "uma",
    "uns",
    "umas",
    "de",
    "do",
    "da",
    "dos",
    "das",
    "em",
    "no",
    "na",
    "nos",
    "nas",
    "com",
    "por",
    "pelo",
    "pela",
    "pelos",
    "pelas",
    "para",
    "pra",
    "ao",
    "aos",
    "num",
    "numa",
    "nuns",
    "numas",
    "dum",
    "duma",
    "duns",
    "dumas",
    "que",
    "como",
    "se",
    "lhe",
    "lhes",
    "seu",
    "sua",
    "seus",
    "suas",
    "este",
    "esta",
    "esse",
    "essa",
    "isso",
    "isto",
    // Possessivos e quantificadores/indefinidos prenominais
    // (F1-residual11 da reauditoria 8): fora desta lista, formas
    // em -a como "nossa", "cada", "outra" e "toda" funcionavam
    // elas próprias como cabeça verbal espúria ("conforme nossa
    // pasta de fotos" invertia a negação). Como tokens
    // funcionais, nunca são cabeça nem substantivo de conteúdo;
    // como determinantes (ver `is_determiner_token`), barram a
    // cabeça homógrafa do sintagma nominal que introduzem.
    "meu",
    "minha",
    "meus",
    "minhas",
    "teu",
    "tua",
    "teus",
    "tuas",
    "nosso",
    "nossa",
    "nossos",
    "nossas",
    "vosso",
    "vossa",
    "vossos",
    "vossas",
    "cada",
    "todo",
    "toda",
    "todos",
    "todas",
    "qualquer",
    "quaisquer",
    "nenhum",
    "nenhuma",
    "nenhuns",
    "nenhumas",
    "algum",
    "alguma",
    "alguns",
    "algumas",
    "outro",
    "outra",
    "outros",
    "outras",
    "mesmo",
    "mesma",
    "mesmos",
    "mesmas",
    "proprio",
    "propria",
    "proprios",
    "proprias",
    "certo",
    "certa",
    "certos",
    "certas",
    "tal",
    "tais",
    "tanto",
    "tanta",
    "tantos",
    "tantas",
    "varios",
    "varias",
    "diversos",
    "diversas",
    "ambos",
    "ambas",
    "muito",
    "muita",
    "muitos",
    "muitas",
    "pouco",
    "pouca",
    "poucos",
    "poucas",
];

/// Formas do verbo ser/estar que a heurística de sufixo não cobre.
const COPULA_TOKENS: &[&str] = &[
    "sao", "serao", "foi", "foram", "era", "eram", "esta", "estao", "seja", "sejam", "ser",
];

/// Cópulas no subjuntivo ("seja qual for…"): abrem inciso concessivo,
/// não predicado retomado.
const SUBJUNCTIVE_COPULA_TOKENS: &[&str] = &[
    "seja", "sejam", "esteja", "estejam", "for", "forem", "fosse", "fossem",
];

/// Aberturas concessivas de classe fechada ("apesar", "embora",
/// "ainda"): palavras funcionais invariáveis que a heurística de
/// sufixo marcaria como verbo. Não decidem mais o inciso — quem
/// decide é o teste de predicado finito completo —; só impedem que
/// uma palavra funcional concessiva seja tomada como cabeça verbal
/// ("apesar de tudo" não é "cuida de fotos").
const CONCESSIVE_OPENING_TOKENS: &[&str] = &[
    "qualquer", "seja", "sejam", "dada", "dado", "dadas", "dados", "vista", "visto", "vistas",
    "vistos", "conforme", "segundo", "mediante", "obstante", "veja", "olha", "apesar", "embora",
    "ainda", "acima", "via", "venha", "haja", "aconteca",
];

/// Marcadores de subordinação: nunca são complemento nominal de um
/// predicado ("trabalha onde necessário" não governa "onde" como
/// objeto).
const SUBORDINATE_MARKER_TOKENS: &[&str] = &["que", "quem", "onde"];

/// Particípios irregulares frequentes em texto de cargo, para a
/// negação posposta elíptica ("imagens não abertas neste cargo").
/// A lista cobre as famílias irregulares plausíveis em descrição de
/// cargo; `is_participle_like` ainda fecha a classe por morfologia
/// (terminações -to/-so de particípio), para a próxima flexão fora
/// da lista não reabrir a inversão (F7-residual3 da reauditoria 5).
const IRREGULAR_PARTICIPLE_TOKENS: &[&str] = &[
    "aceita",
    "aceito",
    "aceitas",
    "aceitos",
    "entregue",
    "entregues",
    "expressa",
    "expresso",
    "expressas",
    "expressos",
    "inclusa",
    "incluso",
    "inclusas",
    "inclusos",
    "ganha",
    "ganho",
    "ganhas",
    "ganhos",
    "paga",
    "pago",
    "pagas",
    "pagos",
    "solta",
    "solto",
    "soltas",
    "soltos",
    "fixa",
    "fixo",
    "fixas",
    "fixos",
    "presa",
    "preso",
    "presas",
    "presos",
    "eleita",
    "eleito",
    "eleitas",
    "eleitos",
    "aberta",
    "aberto",
    "abertas",
    "abertos",
    "vista",
    "visto",
    "vistas",
    "vistos",
    "exposta",
    "exposto",
    "expostas",
    "expostos",
    "feita",
    "feito",
    "feitas",
    "feitos",
    "dita",
    "dito",
    "ditas",
    "ditos",
    "posta",
    "posto",
    "postas",
    "postos",
    "escrita",
    "escrito",
    "escritas",
    "escritos",
    "impressa",
    "impresso",
    "impressas",
    "impressos",
    "anexa",
    "anexo",
    "anexas",
    "anexos",
    "suspensa",
    "suspenso",
    "suspensas",
    "suspensos",
    "oculta",
    "oculto",
    "ocultas",
    "ocultos",
    "omissa",
    "omisso",
    "omissas",
    "omissos",
    "dispersa",
    "disperso",
    "dispersas",
    "dispersos",
    "manifesta",
    "manifesto",
    "manifestas",
    "manifestos",
    "expulsa",
    "expulso",
    "expulsas",
    "expulsos",
    "enxuta",
    "enxuto",
    "enxutas",
    "enxutos",
    "isenta",
    "isento",
    "isentas",
    "isentos",
    "rota",
    "roto",
    "rotas",
    "rotos",
];

/// Demonstrativos em pt-BR, classe fechada da gramática: as bases
/// (esse/este/aquele e neutros) e as contrações com "de" e "em"
/// ("dessa", "nessa", "naquela"...). Reconhecer o paradigma inteiro
/// por morfologia — base, "d"+base e "n"+base — impede que um
/// demonstrativo contraído pareça verbo finito pelo sufixo "a"
/// (F1-residual7 da reauditoria 5).
const DEMONSTRATIVE_BASE_TOKENS: &[&str] = &[
    "esse", "essa", "esses", "essas", "este", "esta", "estes", "estas", "aquele", "aquela",
    "aqueles", "aquelas", "isso", "isto", "aquilo",
];

fn is_demonstrative_token(token: &str) -> bool {
    DEMONSTRATIVE_BASE_TOKENS.contains(&token)
        || token
            .strip_prefix('d')
            .is_some_and(|base| DEMONSTRATIVE_BASE_TOKENS.contains(&base))
        || token
            .strip_prefix('n')
            .is_some_and(|base| DEMONSTRATIVE_BASE_TOKENS.contains(&base))
}

/// Possessivos e quantificadores/indefinidos prenominais
/// (classes fechadas da gramática; texto já normalizado, sem
/// acentos): introduzem sintagma nominal como o artigo
/// ("conforme sua pasta de fotos", "conforme cada pasta de
/// fotos", "conforme qualquer lista de relatórios"). Fora do
/// conjunto de determinante, essas formas não barravam a
/// cabeça homógrafa e as em -a ("nossa", "cada", "outra",
/// "toda") viravam cabeça espúria (F1-residual11 da
/// reauditoria 8). Os mesmos tokens estão em
/// `FUNCTION_TOKENS`, para nunca serem cabeça nem substantivo
/// de conteúdo.
const POSSESSIVE_OR_QUANTIFIER_TOKENS: &[&str] = &[
    "meu",
    "minha",
    "meus",
    "minhas",
    "teu",
    "tua",
    "teus",
    "tuas",
    "seu",
    "sua",
    "seus",
    "suas",
    "nosso",
    "nossa",
    "nossos",
    "nossas",
    "vosso",
    "vossa",
    "vossos",
    "vossas",
    "cada",
    "todo",
    "toda",
    "todos",
    "todas",
    "qualquer",
    "quaisquer",
    "nenhum",
    "nenhuma",
    "nenhuns",
    "nenhumas",
    "algum",
    "alguma",
    "alguns",
    "algumas",
    "outro",
    "outra",
    "outros",
    "outras",
    "mesmo",
    "mesma",
    "mesmos",
    "mesmas",
    "proprio",
    "propria",
    "proprios",
    "proprias",
    "certo",
    "certa",
    "certos",
    "certas",
    "tal",
    "tais",
    "tanto",
    "tanta",
    "tantos",
    "tantas",
    "varios",
    "varias",
    "diversos",
    "diversas",
    "ambos",
    "ambas",
    "muito",
    "muita",
    "muitos",
    "muitas",
    "pouco",
    "pouca",
    "poucos",
    "poucas",
];

/// Determinante de sintagma nominal: artigo/contração,
/// demonstrativo nu ou contraído ("essa pasta de fotos",
/// "nessa pasta de fotos") ou possessivo/quantificador
/// prenominal ("sua pasta de fotos", "cada pasta de fotos").
/// Cabeça homógrafa no sintagma que ele introduz é nominal,
/// não verbo finito (ver a varredura em
/// `determiner_bars_homograph_head`). O custo seguro é o
/// sujeito pronominal demonstrativo ("essa revisa
/// relatórios") virar falso negativo com incerteza declarada,
/// nunca inversão; a cópula "esta" segue fechando como cabeça
/// inequívoca antes de qualquer guarda.
fn is_determiner_token(token: &str) -> bool {
    ARTICLE_OR_CONTRACTION_TOKENS.contains(&token)
        || is_demonstrative_token(token)
        || POSSESSIVE_OR_QUANTIFIER_TOKENS.contains(&token)
}

/// Numerais cardinais e ordinais prenominais (classe fechada;
/// texto já normalizado, sem acentos): introduzem sintagma
/// nominal como o determinante ("conforme duas listas de
/// relatórios"). Usados só na desambiguação do "mas" sem
/// acento em `token_segments`, via `is_numeral_token`;
/// "um/uma" já estão nos artigos. Ordinais além de terceiro
/// entram por radical em `is_numeral_token`, não nesta lista.
const NUMERAL_TOKENS: &[&str] = &[
    "dois",
    "duas",
    "tres",
    "quatro",
    "cinco",
    "seis",
    "sete",
    "oito",
    "nove",
    "dez",
    "onze",
    "doze",
    "treze",
    "catorze",
    "quatorze",
    "quinze",
    "dezesseis",
    "dezasseis",
    "dezessete",
    "dezassete",
    "dezoito",
    "dezenove",
    "dezanove",
    "vinte",
    "trinta",
    "quarenta",
    "cinquenta",
    "sessenta",
    "setenta",
    "oitenta",
    "noventa",
    "cem",
    "cento",
    "duzentos",
    "duzentas",
    "trezentos",
    "trezentas",
    "quatrocentos",
    "quatrocentas",
    "quinhentos",
    "quinhentas",
    "seiscentos",
    "seiscentas",
    "setecentos",
    "setecentas",
    "oitocentos",
    "oitocentas",
    "novecentos",
    "novecentas",
    "mil",
    "primeiro",
    "primeira",
    "primeiros",
    "primeiras",
    "segundo",
    "segunda",
    "segundos",
    "segundas",
    "terceiro",
    "terceira",
    "terceiros",
    "terceiras",
];

/// Radicais dos ordinais de quarto em diante (texto já
/// normalizado): a forma prenominal é radical + "o"/"a"/"os"/
/// "as" ("quartas listas", "décima lista" sem acento). Fecha o
/// resíduo nomeado na reauditoria 2 da PR #192, em que ordinal
/// além de terceiro ("conforme quartas mas listas") seguia
/// contraste. O custo é o mesmo dos ordinais já listados
/// ("segunda"/"terceira" também são substantivos): sem vírgula
/// anterior, a leitura adjetival de "mas" prevalece e o erro
/// possível é falso negativo seguro, com incerteza declarada.
const ORDINAL_STEMS: &[&str] = &[
    "quart",
    "quint",
    "sext",
    "setim",
    "oitav",
    "non",
    "decim",
    "undecim",
    "duodecim",
    "vigesim",
    "trigesim",
    "quadragesim",
    "quinquagesim",
    "sexagesim",
    "septuagesim",
    "octogesim",
    "nonagesim",
    "centesim",
];

/// Numeral prenominal para a desambiguação do "mas" sem acento:
/// classe fechada de `NUMERAL_TOKENS`, ordinal de quarto em
/// diante por radical ou algarismo puro, com indicador ordinal
/// opcional ("conforme 2 mas listas", "conforme 2ª mas
/// listas"). Forma mista alfanumérica ("2a") fica fora e segue
/// o resíduo nomeado da issue #172. A vírgula anterior continua
/// preservando o contraste elíptico ("não 2, mas 3 imagens"),
/// porque quem chama exige ausência de vírgula. Sem vírgula, o
/// contraste elíptico com algarismo ou ordinal antes do "mas"
/// ("não 2 mas 3 imagens", "não quartas mas quintas imagens",
/// "não analisa quartos mas imagens") vira falso negativo
/// seguro, com incerteza declarada: custo nomeado da classe,
/// M1 da auditoria da PR #202.
fn is_numeral_token(token: &str) -> bool {
    if NUMERAL_TOKENS.contains(&token) {
        return true;
    }
    if ORDINAL_STEMS.iter().any(|stem| {
        token
            .strip_prefix(stem)
            .is_some_and(|ending| matches!(ending, "o" | "a" | "os" | "as"))
    }) {
        return true;
    }
    let digits = token
        .strip_suffix('ª')
        .or_else(|| token.strip_suffix('º'))
        .unwrap_or(token);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

/// Adjetivo plural interveniente na pilha antes do "mas" sem
/// acento ("suas novas mas listas"): pelo menos quatro letras,
/// forma feminina plural em "-as" ou invariante plural em
/// "-es"/"-is" ("recentes", "difíceis" sem acento), concordando
/// com o adjetivo "más". Interveniente fora dessas terminações
/// segue contraste, resíduo nomeado da issue #172 (B1 da
/// auditoria da PR #202): "-ns" ("suas comuns mas listas"),
/// masculino plural em "-os" ("seus novos mas listas") e forma
/// com menos de quatro letras. Token funcional, determinante,
/// numeral, pronome, negação ou conectivo nunca é interveniente,
/// e advérbios plurais em "-is" de classe fechada ("mais",
/// "demais") ficam fora. A morfologia sozinha não separa
/// adjetivo de substantivo feminino plural ("novas" ×
/// "listas"): quem delimita é a janela curta ancorada em
/// determinante ou numeral, sem vírgula, seguida de substantivo
/// plural aceito pela heurística de conteúdo, em
/// `mas_is_adjective_in_pile`. O custo nomeado é a classe do
/// contraste elíptico sem vírgula em contexto coberto virar
/// falso negativo seguro, com incerteza declarada: substantivo
/// no lugar do adjetivo interveniente ("não analisa as novas
/// mas imagens", lido como "as novas más imagens"; "não analisa
/// suas listas mas imagens") e token imediato determinante ou
/// numeral (ver `is_numeral_token`); com vírgula ou com verbo
/// depois do "mas" o contraste segue fechando o positivo.
fn is_plural_adjective_token(token: &str) -> bool {
    token.chars().count() >= 4
        && token.chars().all(|c| c.is_alphabetic())
        && (token.ends_with("as") || token.ends_with("es") || token.ends_with("is"))
        && !matches!(token, "mais" | "menos" | "depois" | "demais" | "alias")
        && !FUNCTION_TOKENS.contains(&token)
        && !NEGATION_TOKENS.contains(&token)
        && !CONTRAST_TOKENS.contains(&token)
        && !PRONOUN_TOKENS.contains(&token)
        && !SUBORDINATE_MARKER_TOKENS.contains(&token)
        && !is_determiner_token(token)
        && !is_numeral_token(token)
}

/// O "mas" sem acento fecha uma pilha curta de adjetivos sem
/// "e" final ("conforme suas novas mas listas", resíduo
/// nomeado na reauditoria 2 da PR #192)? Varre para trás no
/// máximo três adjetivos plurais intervenientes, com um "e"
/// opcional entre eles ("suas novas e antigas mas listas",
/// "suas novas recentes e antigas mas listas"),
/// até uma âncora determinante ou numeral, sem vírgula antes
/// de nenhum interveniente nem do "mas", e exige substantivo
/// plural aceito pela heurística de conteúdo logo depois do
/// "mas", sem vírgula, para o contraste com verbo depois ("não
/// analisa as listas mas analisa imagens") seguir contraste. A
/// condição do substantivo seguinte é exata: pelo menos quatro
/// letras, terminado em "-s" mas não em "-os" e aprovado por
/// `is_content_noun` (sem morfologia adjetival, participial ou
/// verbal). Sem âncora ("conforme mas listas" nu, "conforme
/// novas antigas mas listas"), com mais de três intervenientes
/// ("conforme suas novas recentes antigas atuais mas listas"),
/// com interveniente fora de "-as"/"-es"/"-is" ("suas comuns
/// mas listas"), com substantivo singular depois ou com
/// substantivo seguinte em "-os" mesmo feminino plural ("suas
/// novas mas fotos", "suas novas mas relatórios"), com menos
/// de quatro letras ("suas novas mas pés") ou rejeitado por
/// `is_content_noun` ("suas novas mas analisadas listas"),
/// segue contraste e pode encerrar o alcance da negação:
/// resíduo nomeado da issue #172 (B1 da auditoria da PR #202).
fn mas_is_adjective_in_pile(
    tokens: &[String],
    comma_before: &[bool],
    following: Option<(&str, bool)>,
) -> bool {
    let Some((next, next_comma)) = following else {
        return false;
    };
    // Substantivo plural depois do "mas": pelo menos quatro
    // letras, plural em "-s" mas não em "-os" ("listas",
    // "imagens", "condições" sem acento; "fotos" e "relatórios"
    // ficam fora) e aprovado por `is_content_noun`, para
    // concordar com "más". Fora disso segue contraste: resíduo
    // nomeado da issue #172.
    if next_comma
        || next.chars().count() < 4
        || !next.ends_with('s')
        || next.ends_with("os")
        || !is_content_noun(next)
    {
        return false;
    }
    let mut index = tokens.len();
    let mut intervening = 0;
    let mut skipped_conjunction = false;
    while index > 0 && intervening < 3 {
        let previous = tokens[index - 1].as_str();
        if previous == "e" && (1..=2).contains(&intervening) && !skipped_conjunction {
            // "e" só entre dois adjetivos da pilha, nunca como
            // âncora da varredura nem colado no "mas" (esse caso
            // já é a regra do token imediato).
            if comma_before[index - 1] {
                return false;
            }
            skipped_conjunction = true;
            index -= 1;
            continue;
        }
        if !is_plural_adjective_token(previous) || comma_before[index - 1] {
            break;
        }
        intervening += 1;
        index -= 1;
    }
    if intervening == 0 || index == 0 {
        return false;
    }
    let anchor = tokens[index - 1].as_str();
    is_determiner_token(anchor) || is_numeral_token(anchor)
}

/// Preposições "nuas" que governam complemento verbal ("trabalha
/// com textos", "cuida de fotos"). Contrações com artigo ("da",
/// "no") ficam fora de propósito: em "apesar da situação" e "dada a
/// urgência" a preposição contraída pertence ao sintagma nominal do
/// inciso, não a um predicado retomado.
const BARE_PREPOSITION_TOKENS: &[&str] = &[
    "com", "de", "em", "por", "para", "pra", "sobre", "sob", "entre", "apos", "antes", "durante",
    "desde", "ate",
];

/// Artigos definidos e indefinidos e suas contrações com "de",
/// "em", "por" e "a" (classe fechada da gramática; texto já
/// normalizado, sem acentos — "à"/"às" viram "a"/"as"). Cabeça
/// homógrafa em sintagma nominal com determinante ("conforme a
/// pasta de fotos", "na data de pagamentos") não é verbo
/// finito: o complemento 1 não fecha predicado nesse caso
/// (F1-residual10 da reauditoria 7; a varredura até o
/// determinante, com adjetivo interveniente ou pós-posto, é o
/// F1-residual11 da reauditoria 8 — ver
/// `determiner_bars_homograph_head`). O paradigma inclui as
/// contrações plurais e as de "em" com indefinido ("nas",
/// "pelas", "numa") para a mesma forma natural não reabrir a
/// inversão só por trocar a contração. Advérbio antes da cabeça
/// ("ainda revisa relatórios", "sempre revisa relatórios") não
/// é determinante e não barra o complemento 1.
const ARTICLE_OR_CONTRACTION_TOKENS: &[&str] = &[
    "a", "o", "as", "os", "um", "uma", "uns", "umas", "da", "do", "das", "dos", "na", "no", "nas",
    "nos", "pela", "pelo", "pelas", "pelos", "ao", "aos", "num", "numa", "nuns", "numas", "dum",
    "duma", "duns", "dumas",
];

/// Pronomes indefinidos/neutros: não são objeto nominal de predicado
/// ("apesar de tudo" não é "cuida de fotos").
const PRONOUN_TOKENS: &[&str] = &[
    "tudo", "algo", "nada", "alguem", "ninguem", "quem", "que", "onde", "qual", "quais",
];

/// Segmento de tokens de uma cláusula, com a posição das vírgulas:
/// `comma_before[i]` indica vírgula entre o token `i - 1` e o `i`.
/// A vírgula importa para distinguir lista ("imagens, documentos e
/// fotos") de predicado novo ("textos, analisa imagens").
struct TokenSegment {
    tokens: Vec<String>,
    comma_before: Vec<bool>,
}

/// Divide o texto normalizado em segmentos de tokens por cláusula
/// (pontuação de frase e conectivos de contraste), para o escopo da
/// negação não atravessar cláusulas, preservando as vírgulas.
fn token_segments(normalized: &str) -> Vec<TokenSegment> {
    let mut segments: Vec<TokenSegment> = Vec::new();
    for clause in normalized.split(|c: char| matches!(c, '.' | ';' | ':' | '!' | '?' | '\n' | '\r'))
    {
        // Coleta os tokens da cláusula com a vírgula que precede
        // cada um, para a decisão do "mas" poder olhar também o
        // token seguinte (pilha de adjetivos, ver abaixo).
        let mut raw_tokens: Vec<(String, bool)> = Vec::new();
        let mut token = String::new();
        let mut pending_comma = false;
        let mut token_comma = false;
        for c in clause.chars() {
            if c.is_alphanumeric() {
                if token.is_empty() {
                    token_comma = pending_comma;
                    pending_comma = false;
                }
                token.push(c);
            } else {
                if !token.is_empty() {
                    raw_tokens.push((std::mem::take(&mut token), token_comma));
                }
                token_comma = false;
                if c == ',' {
                    pending_comma = true;
                }
            }
        }
        if !token.is_empty() {
            raw_tokens.push((token, token_comma));
        }

        let mut tokens: Vec<String> = Vec::new();
        let mut comma_before: Vec<bool> = Vec::new();
        for (index, (token, token_comma)) in raw_tokens.iter().enumerate() {
            // O "mas" sem acento, sem vírgula anterior e com
            // determinante (artigo/contração, demonstrativo,
            // possessivo/quantificador), numeral ou "e" em pilha
            // de adjetivos como token imediatamente anterior é o
            // adjetivo "más" grafado sem acento (F16 da
            // reauditoria 12 da PR #166, issue #172; B1 da
            // auditoria da PR #192 estendeu o contexto além do
            // artigo): o conectivo de contraste genuíno nunca
            // segue determinante ou numeral, que exigem
            // substantivo, nem "e" de pilha ("as novas e mas
            // listas" sem acento). Numeral inclui algarismo puro
            // e ordinal além de terceiro ("conforme 2 mas
            // listas", "conforme quartas mas listas"), resíduo
            // nomeado na reauditoria 2 da PR #192. A vírgula
            // anterior preserva as formas elípticas genuínas
            // ("não as suas, mas as minhas fotos", "não todas,
            // mas algumas fotos", "não 2, mas 3 imagens") e o
            // contraste depois da cópula ("não é, mas analisa
            // imagens", em que o "é" normalizado casava o "e" de
            // pilha). A pilha sem "e" final ("conforme suas
            // novas mas listas") fecha pela varredura curta de
            // `mas_is_adjective_in_pile`. Fora desses contextos
            // (ex.: "conforme mas listas" nu, sem âncora; pilha
            // com mais de três adjetivos intervenientes;
            // interveniente fora de "-as"/"-es"/"-is", como
            // "suas comuns mas listas"; substantivo seguinte em
            // "-os", como "suas novas mas fotos") o "mas" segue
            // ambíguo e vale como contraste, resíduo nomeado na
            // issue #172. O custo nomeado da classe é o contraste
            // elíptico sem vírgula em contexto coberto ("não
            // analisa suas listas mas imagens", "não 2 mas 3
            // imagens") virar falso negativo seguro. O adjetivo
            // entra no segmento
            // como o marcador "maas" de `normalize_text`.
            let following = raw_tokens
                .get(index + 1)
                .map(|(next, next_comma)| (next.as_str(), *next_comma));
            let mas_adjective = token.as_str() == "mas"
                && !token_comma
                && (tokens.last().is_some_and(|previous| {
                    previous == "e" || is_determiner_token(previous) || is_numeral_token(previous)
                }) || mas_is_adjective_in_pile(&tokens, &comma_before, following));
            if mas_adjective {
                comma_before.push(*token_comma && !tokens.is_empty());
                tokens.push("maas".to_string());
            } else if CONTRAST_TOKENS.contains(&token.as_str()) {
                if !tokens.is_empty() {
                    segments.push(TokenSegment {
                        tokens: std::mem::take(&mut tokens),
                        comma_before: std::mem::take(&mut comma_before),
                    });
                }
            } else {
                comma_before.push(*token_comma && !tokens.is_empty());
                tokens.push(token.clone());
            }
        }
        if !tokens.is_empty() {
            segments.push(TokenSegment {
                tokens,
                comma_before,
            });
        }
    }
    segments
}

/// Heurística morfológica de token verbal em pt-BR, usada só para
/// reconhecer predicado novo depois de vírgula e o verbo que segue
/// uma negação posposta. É deliberadamente simples (sufixos de
/// infinitivo, gerúndio e presente, mais as cópulas listadas): um
/// substantivo terminado em "a" pode parecer verbal, por isso a
/// quebra de predicado exige ainda os guardas de
/// `is_predicate_break` (conjunção de lista e consumo prévio).
fn is_verb_like(token: &str) -> bool {
    if FUNCTION_TOKENS.contains(&token)
        || NEGATION_TOKENS.contains(&token)
        || CONTRAST_TOKENS.contains(&token)
    {
        return false;
    }
    if COPULA_TOKENS.contains(&token) {
        return true;
    }
    if token.chars().count() < 3 {
        return false;
    }
    [
        "ar", "er", "ir", "ando", "endo", "indo", "ou", "am", "em", "z", "a",
    ]
    .iter()
    .any(|suffix| token.ends_with(suffix))
}

/// Particípio passado ("analisadas", "incluídas", "abertas"), usado
/// para reconhecer o verbo elíptico de uma negação posposta
/// ("imagens não analisadas neste cargo") e para excluir particípios
/// da noção de verbo finito estrito. Não entra em `is_verb_like`
/// para não afrouxar a quebra de predicado.
///
/// Forma estreita (lista de irregulares + terminações regulares
/// -ada/-ado/-ida/-ido): é a usada para excluir cabeças de
/// predicado e substantivos de conteúdo, onde uma terminação
/// -to/-so genérica capturaria verbos e substantivos comuns
/// ("analisa", "textos", "documentos"). As terminações regulares
/// exigem radical de pelo menos 4 letras: verbos no presente como
/// "cuida" e "duvida" terminam em -ida sem serem particípio.
fn is_participle_like(token: &str) -> bool {
    IRREGULAR_PARTICIPLE_TOKENS.contains(&token)
        || (token.chars().count() >= 7
            && ["ada", "ado", "adas", "ados", "ida", "ido", "idas", "idos"]
                .iter()
                .any(|suffix| token.ends_with(suffix)))
}

/// Particípio na posição posposta ("imagens não ___ neste cargo"):
/// além da forma estreita, a morfologia fecha a classe por
/// terminações de concordância de particípio/adjetivo
/// (-o/-a/-os/-as): cobre os irregulares em -to/-so
/// ("suspensas", "ocultas", "manifestas", F7-residual3 da
/// reauditoria 5), as regulares de radical curto ("usadas",
/// "lidas") e os particípios curtos ("salvas", "limpas",
/// F7-residual4 da reauditoria 6). Só vale nessa posição, onde o
/// token depois de "não/nunca/jamais" e do sujeito ocupa o slot
/// de predicado elíptico e não pode ser verbo finito nem
/// substantivo comum em fraseado gramatical; adjetivo nesse slot
/// ("não claras") também nega o sujeito, então errar a mais nega
/// junto (direção segura), com a guarda de objeto colado
/// preservando "analisa imagens não tratadas". A forma estreita
/// de cabeça/conteúdo mantém o limiar ≥7, para "cuida" e
/// "duvida" seguirem verbos finitos capazes de governar
/// complemento.
fn is_participle_like_postposed(token: &str) -> bool {
    is_participle_like(token)
        || (token.chars().count() >= 5
            && ["o", "a", "os", "as"]
                .iter()
                .any(|suffix| token.ends_with(suffix)))
}

/// Adjetivo pela terminação derivacional comum ("geral",
/// "necessário", "comercial"): não é objeto nominal de predicado.
/// Em "regra geral" o segundo token é adjetivo do sintagma nominal
/// do inciso, não complemento de um verbo (F1-residual7).
fn is_adjective_like(token: &str) -> bool {
    [
        "al", "ais", "vel", "veis", "oso", "osa", "osos", "osas", "ico", "ica", "icos", "icas",
        "ivo", "iva", "ivos", "ivas", "io", "ios",
    ]
    .iter()
    .any(|suffix| token.ends_with(suffix))
}

/// Substantivo de conteúdo capaz de ser complemento governado por
/// um verbo: não é token funcional, pronome, demonstrativo,
/// marcador de subordinação, adjetivo, particípio nem token de
/// sufixo verbal. "textos", "documentos" e "relatórios" são;
/// "geral", "forma" (sufixo verbal), "tudo" e "urgência" depois de
/// artigo não fecham predicado sozinhos.
fn is_content_noun(token: &str) -> bool {
    !FUNCTION_TOKENS.contains(&token)
        && !NEGATION_TOKENS.contains(&token)
        && !CONTRAST_TOKENS.contains(&token)
        && !PRONOUN_TOKENS.contains(&token)
        && !SUBORDINATE_MARKER_TOKENS.contains(&token)
        && !is_demonstrative_token(token)
        && !is_adjective_like(token)
        && !is_participle_like(token)
        && !is_verb_like(token)
}

/// Cabeça com morfologia verbal finita inequívoca: cópulas
/// listadas e terminações finitas que substantivo comum não tem
/// (-ou, -am, -aram/-eram/-iram, -iu), o mesmo conjunto que
/// `cluster_path_blocked` usa para verbo finito genuíno. Sufixo
/// -a/-em/-ar/-er/-ir sozinho é homógrafo de substantivo
/// ("forma", "origem", "lugar"), por isso não entra aqui.
fn head_has_unambiguous_verbal_morphology(token: &str) -> bool {
    COPULA_TOKENS.contains(&token)
        || (token.chars().count() >= 5
            && ["ou", "am", "aram", "eram", "iram", "iu"]
                .iter()
                .any(|suffix| token.ends_with(suffix)))
}

/// A cabeça homógrafa em `head` está dentro de um sintagma
/// nominal com determinante? Varre a cláusula para a esquerda
/// a partir da cabeça: se um determinante (artigo/contração,
/// demonstrativo, possessivo ou quantificador) aparece antes
/// de qualquer substantivo de conteúdo com pelo menos 3
/// letras, a cabeça é nominal e o complemento 1 não fecha
/// (F1-residual11 da reauditoria 8, desenho G4b testado por
/// execução na auditoria).
///
/// A guarda anterior olhava só o token imediatamente anterior
/// à cabeça, e o sintagma nominal natural raramente tem o
/// determinante colado nela: adjetivo pré-posto ("a nova
/// pasta de fotos", "a referida lista de relatórios") ou
/// pós-posto ("a pasta nova de fotos", "a lista citada de
/// relatórios") interpõe um token em -a que virava cabeça
/// espúria ou quebrava a imediatidade, invertendo a negação
/// em 17 de 18 frases de falsificação. Na varredura, adjetivo,
/// particípio, advérbio curto (menos de 3 letras, como "já" em
/// "a já citada pasta") e cabeça homógrafa intervenientes são
/// transparentes — nenhum deles é substantivo de conteúdo, por
/// construção de `is_content_noun` —, e o determinante barra
/// mesmo com esses tokens no caminho.
///
/// O substantivo de conteúdo com ≥3 letras é a fronteira que
/// preserva o sujeito nominal de predicado retomado: em "a
/// equipe revisa relatórios", "sua equipe revisa relatórios" e
/// "a equipe nova revisa relatórios" a varredura encontra
/// "equipe" antes do determinante e não barra. O custo medido
/// é o sujeito nominal em -a com verbo retomado ("a
/// funcionária revisa relatórios", "a funcionária cuida de
/// fotos"): "funcionária" é homógrafa e transparente, o
/// artigo barra, e a cláusula vira falso negativo seguro com
/// incerteza declarada — direção segura, nunca inversão; a
/// restauração é o desenho de cabeça da issue #172. Sem
/// determinante no caminho (fragmento nu, "pasta de fotos"), a
/// varredura não barra: esse resíduo segue como limite
/// documentado da #172.
///
/// Transparência adjetival na fronteira (F1-residual12 da
/// reauditoria 9, desenho G5 testado por execução na
/// auditoria): o adjetivo pré-posto comum em -e ("seguinte",
/// "presente", "grande"), em -o ("novo", "antigo"), em -or
/// ("anterior", "maior"), em -il ("fácil"), em -es
/// ("simples"), em -um ("comum") e em -im ("ruim"), e o
/// advérbio em -mente antes de particípio ("recentemente
/// criada"), são substantivos de conteúdo pela definição de
/// `is_content_noun` e encerravam a varredura antes de ela
/// alcançar o determinante: "conforme a seguinte lista de
/// relatórios", "conforme a grande pasta de fotos" e
/// "conforme o novo sistema de fotos" invertiam em 28 de 28
/// frases de falsificação. Na fronteira, token com essas
/// terminações é transparente e a varredura segue até o
/// determinante. As exceções preservam os sujeitos
/// documentados: "equipe" e "time" em -e e os sujeitos em
/// -ção ("direção", "coordenação", "gestão", normalizados
/// para "direcao"/"coordenacao"/"gestao") fora da
/// transparência em -o seguem encerrando a varredura. O custo
/// medido novo é o sujeito com artigo em -or/-nte/-o ("o
/// setor revisa relatórios", "o gerente revisa relatórios",
/// "o diretor revisa relatórios", "o grupo revisa
/// relatórios") virar falso negativo seguro com incerteza
/// declarada — mesma família do custo do sujeito em -a,
/// restauração no desenho de cabeça da issue #172. Sem
/// artigo, o sujeito segue fechando ("grupo revisa
/// relatórios" em início de cláusula não encontra
/// determinante na varredura).
///
/// Extensão G6b (F1-residual13 da reauditoria 10, testada por
/// execução na auditoria): a exclusão de todo token em -ao
/// da transparência em -o também barrava o advérbio "então"
/// antes de adjetivo pré-posto ("conforme a então vigente
/// lista de relatórios" invertia em 13 frases) e o adjetivo
/// em -el ("fiel", "cruel") e em -is ("grátis") encerravam a
/// varredura pelo mesmo mecanismo. A exclusão em -o fica
/// estreitada aos sufixos de nominalização -cao/-sao/-xao/
/// -stao ("direção", "coordenação", "administração",
/// "supervisão", "questão", "gestão", "sugestão" seguem
/// fronteira; -stao é necessário porque "gestao"/"questao"
/// não terminam em -sao), e -el e -is entram na
/// transparência. O custo medido novo é o sujeito com
/// artigo em -ão fora das nominalizações e em -el/-is ("o
/// irmão revisa relatórios", "o capitão revisa relatórios",
/// "o papel revisa relatórios", "o país revisa relatórios")
/// virar falso negativo seguro com incerteza declarada —
/// mesma família dos custos anteriores, restauração no
/// desenho de cabeça da issue #172.
///
/// Ajuste G6c (F1-residual14 da reauditoria 11, testado por
/// execução na auditoria): o adjetivo pré-posto "bom" (-om)
/// e "mau" (-au) encerrava a varredura antes do
/// determinante ("conforme o bom sistema de fotos"
/// invertia em 5 frases) e o adjetivo em -eu ("o europeu
/// sistema de fotos") pelo mesmo mecanismo. -om, -au e -eu
/// entram na transparência. O custo medido novo é o
/// sujeito com artigo em -om/-au/-eu ("o europeu revisa
/// relatórios", "o judeu revisa relatórios", "o cupom
/// revisa relatórios", "o grau revisa relatórios") virar
/// falso negativo seguro com incerteza declarada — mesma
/// família dos custos anteriores, restauração no desenho
/// de cabeça da issue #172. Após esse ajuste, as
/// terminações restantes de modificador pré-posto natural
/// estão cobertas; o que resta é a classe nu da #172,
/// custos seguros e frases contrived/marcadas nomeadas
/// ("são" por cópula, "cristão" em -stao, "aqui", "menos").
///
/// Limite F16 da reauditoria 12 da PR #166 (issue #172): o
/// adjetivo pré-posto em -u ("cru", único adjetivo comum em
/// -u com pelo menos 3 letras nessa posição) encerrava a
/// varredura antes do determinante ("conforme o cru sistema
/// de fotos" invertia; a forma natural posposta, "o sistema
/// cru", já fechava). -u entra na transparência, cobrindo
/// -au/-eu já presentes. O custo medido novo é o sujeito com
/// artigo em -u ("o peru revisa relatórios", "o bambu revisa
/// relatórios") virar falso negativo seguro com incerteza
/// declarada — mesma família dos custos anteriores,
/// restauração no desenho de cabeça da issue #172. O
/// marcador "maas" do adjetivo "más" (ver `normalize_text`)
/// também é transparente aqui, para "a más lista de
/// relatórios" não encerrar a varredura antes do artigo.
fn is_adjectival_transparent_at_boundary(token: &str) -> bool {
    token == "maas"
        || token.ends_with('u')
        || (token.ends_with('e') && token != "equipe" && token != "time")
        || (token.ends_with('o')
            && !token.ends_with("cao")
            && !token.ends_with("sao")
            && !token.ends_with("xao")
            && !token.ends_with("stao"))
        || token.ends_with("or")
        || token.ends_with("il")
        || token.ends_with("el")
        || token.ends_with("es")
        || token.ends_with("is")
        || token.ends_with("um")
        || token.ends_with("im")
        || token.ends_with("om")
        || token.ends_with("au")
        || token.ends_with("eu")
}

fn determiner_bars_homograph_head(segment: &TokenSegment, start: usize, head: usize) -> bool {
    for index in (start..head).rev() {
        let token = segment.tokens[index].as_str();
        if is_determiner_token(token) {
            return true;
        }
        // Fronteira: substantivo de conteúdo com ≥3 letras
        // encerra a varredura sem barrar — o determinante, se
        // houver, pertence ao sintagma desse substantivo
        // (sujeito nominal), não ao da cabeça. Qualquer outro
        // token (adjetivo, particípio, advérbio curto, cabeça
        // homógrafa, token funcional) é transparente. O
        // adjetivo pré-posto em -e/-o/-or/-il/-el/-es/-is/
        // -um/-im/-om/-au/-eu/-u, o marcador "maas" de "más",
        // o advérbio em -mente e o
        // advérbio "então" antes de adjetivo pré-posto
        // também são transparentes aqui (F1-residual12,
        // F1-residual13/G6b, F1-residual14/G6c e F16), com
        // "equipe"/"time" e os sujeitos em
        // nominalização -cao/-sao/-xao/-stao preservados como
        // fronteira.
        if is_content_noun(token)
            && token.chars().count() >= 3
            && !is_adjectival_transparent_at_boundary(token)
        {
            return false;
        }
    }
    false
}

/// A cláusula `[start, end)` contém um predicado finito completo —
/// cabeça verbal finita governando um complemento dentro da própria
/// cláusula? É o teste estrutural que separa predicado retomado de
/// inciso entre vírgulas sem depender do sufixo da palavra de
/// abertura (F1-residual7 da reauditoria 5):
///
/// - cabeça: token verbal finito ou infinitivo em início de
///   cláusula, mas não gerúndio, cópula subjuntiva, demonstrativo
///   nem abertura concessiva de classe fechada. Particípio não é
///   excluído pela forma: o particípio absoluto de inciso vem com
///   artigo ("dada a natureza", "suspensa a reunião") e o artigo
///   já quebra o complemento governado, enquanto verbos finitos
///   em -ida ("cuida", "convida") governam objeto nu. Infinitivo
///   depois de preposição ("ao analisar relatórios") é adjunto,
///   não cabeça;
/// - complemento governado: ocorrência de termo sinal como objeto
///   da cabeça ("revisa relatórios"), substantivo de conteúdo
///   colado ("analisa textos") ou preposição nua + substantivo de
///   conteúdo ("trabalha com textos").
///
/// Estreitamento seguro contra cabeça nominal homógrafa
/// (F1-residual9 da reauditoria 6, F1-residual10 da reauditoria
/// 7, F1-residual11 da reauditoria 8 e F1-residual12 da
/// reauditoria 9): substantivo terminado em "a" imita verbo
/// de 3ª pessoa, e nem o sufixo nem o número do complemento
/// distinguem objeto verbal de genitivo nominal — "forma de
/// documentos" imita "organiza documentos" como "forma de
/// trabalho" imitava "trabalha com textos". Por isso, cabeça
/// homógrafa (sem morfologia verbal inequívoca) só fecha
/// predicado pelo complemento 1, a ocorrência governada, e só
/// quando a varredura à esquerda não encontra determinante
/// antes da fronteira de substantivo de conteúdo com ≥3
/// letras (`determiner_bars_homograph_head`, com
/// transparência adjetival em -e/-o/-or/-il/-el/-es/-is/
/// -um/-im/-om/-au/-eu e -mente desde o F1-residual12, o
/// advérbio "então" antes de adjetivo pré-posto desde o
/// F1-residual13/G6b e o adjetivo "bom"/"mau"/-eu desde o
/// F1-residual14/G6c): "conforme a pasta de
/// fotos", "na data de pagamentos", "a nova pasta de fotos",
/// "a pasta nova de fotos", "conforme sua pasta de fotos",
/// "conforme a seguinte lista de relatórios", "conforme o
/// novo sistema de fotos" e "conforme a então vigente lista
/// de relatórios" são sintagmas nominais com
/// determinante, não predicados, enquanto o sujeito nominal
/// de fronteira ("a equipe revisa relatórios", "o time
/// revisa relatórios", "a direção revisa relatórios") segue
/// fechando. Os complementos 2/3 ficam só para cabeça de
/// morfologia verbal inequívoca (cópulas e
/// -ou/-am/-aram/-eram/-iram/-iu); cabeça em -em segue sem
/// fechar por 2/3. O custo medido é falso negativo seguro
/// com incerteza declarada nos guardas que só fechavam por
/// 2/3 ("trabalha com textos", "organiza documentos",
/// "convida clientes"), no sujeito nominal em -a ("a
/// funcionária revisa relatórios") e no sujeito com artigo
/// em -or/-nte/-o ("o setor revisa relatórios", "o gerente
/// revisa relatórios", "o diretor revisa relatórios", "o
/// grupo revisa relatórios"), desde o G6b no sujeito com
/// artigo em -ão fora das nominalizações e em -el/-is ("o
/// irmão revisa relatórios", "o capitão revisa relatórios",
/// "o papel revisa relatórios", "o país revisa relatórios")
/// e, desde o G6c, no sujeito com artigo em -om/-au/-eu
/// ("o europeu revisa relatórios", "o judeu revisa
/// relatórios", "o cupom revisa relatórios", "o grau revisa
/// relatórios")
/// — direção segura, nunca
/// inversão. Restaurar esses guardas e fechar o resíduo nu
/// de ocorrência ("pasta de fotos" sem determinante) exige
/// desenho de cabeça verbal (léxico de verbos de cargo),
/// follow-up registrado na issue #172.
///
/// "regra geral", "dessa forma", "nessa hipótese", "data a
/// urgência" e "agora" não têm cabeça com complemento: são inciso
/// por construção, qualquer que seja o sufixo da abertura. Uma
/// relativa dentro da cláusula ("revisa relatórios que chegam")
/// não desfaz o predicado: a cabeça já governou o objeto antes do
/// "que" (F8 da reauditoria 5).
fn clause_has_finite_predicate_head(
    segments: &[TokenSegment],
    occurrences: &[TermOccurrence],
    segment_index: usize,
    start: usize,
    end: usize,
) -> bool {
    let segment = &segments[segment_index];
    (start..end).any(|head| {
        let token = segment.tokens[head].as_str();
        if !is_verb_like(token)
            || is_gerund_like(token)
            || SUBJUNCTIVE_COPULA_TOKENS.contains(&token)
            || CONCESSIVE_OPENING_TOKENS.contains(&token)
            || is_demonstrative_token(token)
        {
            return false;
        }
        // Infinitivo só é cabeça em início de cláusula ("analisar
        // imagens"); depois de preposição é adjunto ("ao analisar
        // relatórios", "por analisar imagens").
        let infinitive = ["ar", "er", "ir"]
            .iter()
            .any(|suffix| token.ends_with(suffix));
        if infinitive && head > start {
            return false;
        }
        let unambiguous_head = head_has_unambiguous_verbal_morphology(token);
        // Complemento 1: ocorrência de termo sinal governada pela
        // cabeça — objeto depois dela ou frase que a inclui com o
        // objeto ("revisa relatórios", "organiza a agenda"). Para
        // cabeça homógrafa, a varredura à esquerda barra o
        // fechamento quando um determinante (artigo/contração,
        // demonstrativo, possessivo ou quantificador) aparece
        // antes da fronteira de substantivo de conteúdo com ≥3
        // letras (com transparência adjetival em
        // -e/-o/-or/-il/-es/-um/-im e -mente): "conforme a pasta
        // de fotos", "a nova pasta de fotos", "a pasta nova de
        // fotos", "conforme sua pasta de fotos", "conforme a
        // seguinte lista de relatórios" e "conforme o novo
        // sistema de fotos" são sintagmas nominais com
        // determinante (F1-residual10/11/12). Advérbio antes da
        // cabeça ("ainda revisa relatórios") e sujeito nominal
        // de fronteira ("a equipe revisa relatórios", "o time
        // revisa relatórios") não barram e seguem fechando.
        // Cabeça de morfologia verbal inequívoca não sofre a
        // guarda.
        let barred_by_determiner = determiner_bars_homograph_head(segment, start, head);
        let governs_occurrence = occurrences.iter().any(|occurrence| {
            occurrence.segment == segment_index
                && occurrence.start >= head
                && occurrence.start < end
                && occurrence.end > head + 1
        });
        if governs_occurrence && (unambiguous_head || !barred_by_determiner) {
            return true;
        }
        // Complementos 2/3 desligados para cabeça homógrafa
        // (F1-residual10): o plural genérico do complemento não
        // separa objeto verbal de genitivo nominal ("forma de
        // documentos" imita "organiza documentos"), então só
        // cabeça de morfologia verbal inequívoca fecha por objeto
        // colado ou preposição nua + conteúdo. Cabeça em -em
        // também segue sem fechar por aqui: -em sozinho não é
        // verbo finito genuíno (mesma leitura de
        // `cluster_path_blocked`) e substantivos comerciais em
        // -em ("origem", "margem") são cabeças nominais plausíveis
        // de inciso. Guardas de cabeça homógrafa que só fechavam
        // por 2/3 viram falso negativo seguro com incerteza
        // declarada; a restauração é o follow-up da issue #172.
        if !unambiguous_head {
            return false;
        }
        let closes_with_content = |candidate: &str| is_content_noun(candidate);
        // Complemento 2: objeto direto colado ("analisa textos").
        // Artigo no caminho não conta ("data a urgência" é sintagma
        // nominal de inciso, não predicado).
        if head + 1 < end && closes_with_content(&segment.tokens[head + 1]) {
            return true;
        }
        // Complemento 3: preposição nua + substantivo de conteúdo
        // ("trabalhou com textos", cabeça inequívoca), pulando
        // artigos entre a preposição e o substantivo.
        if head + 1 < end && BARE_PREPOSITION_TOKENS.contains(&segment.tokens[head + 1].as_str()) {
            return (head + 2..end)
                .find(|index| !FUNCTION_TOKENS.contains(&segment.tokens[*index].as_str()))
                .is_some_and(|index| closes_with_content(&segment.tokens[index]));
        }
        false
    })
}

/// O caminho entre o fim do cluster e a próxima ocorrência está
/// bloqueado para a extensão do cluster? Bloqueia: conjunção,
/// negação, contraste, cópula ou verbo finito genuíno fora de
/// relativa. Não bloqueia: modificador comum — substantivo ou
/// adjetivo em -em ("de origem comercial", "de margem alta", "de
/// equipe jovem") é modificador do sintagma, e cópula/verbo dentro
/// de relativa restritiva sem vírgula ("negociações que são
/// complexas", "que demandam análise complexa") modifica o
/// sintagma negado, não abre predicação nova (F1-residual8 da
/// reauditoria 5). Verbo finito genuíno aqui é só morfologia
/// inequívoca (-ou, -am, -aram/-eram/-iram, -iu): o sufixo -em
/// sozinho nunca bloqueia, porque substantivos comerciais em -em
/// são modificadores e um verbo finito real em caminho de
/// modificador sem relativa nem vírgula não é fraseado gramatical;
/// predicação separada de verdade já é limitada por vírgula,
/// conjunção, negação e quebra de predicado (o fim do escopo).
fn cluster_path_blocked(segment: &TokenSegment, from: usize, to: usize) -> bool {
    let mut in_relative = false;
    for token in &segment.tokens[from..to] {
        let token = token.as_str();
        if token == "que" {
            in_relative = true;
            continue;
        }
        if CONJUNCTION_TOKENS.contains(&token)
            || NEGATION_TOKENS.contains(&token)
            || CONTRAST_TOKENS.contains(&token)
        {
            return true;
        }
        if in_relative {
            continue;
        }
        if COPULA_TOKENS.contains(&token) {
            return true;
        }
        if token.chars().count() >= 5
            && ["ou", "am", "aram", "eram", "iram", "iu"]
                .iter()
                .any(|suffix| token.ends_with(suffix))
        {
            return true;
        }
    }
    false
}

/// Gerúndio ("analisando"): abre adjunto adverbial, não predicado
/// principal, quando aparece no início de um inciso.
fn is_gerund_like(token: &str) -> bool {
    ["ando", "endo", "indo"]
        .iter()
        .any(|suffix| token.ends_with(suffix))
}

struct TermOccurrence {
    set_index: usize,
    term: String,
    segment: usize,
    start: usize,
    end: usize,
    negated: bool,
}

/// Intervalos `[inicio, fim)` dos incisos entre vírgulas que abrem
/// antes de qualquer consumo desde `guard_from`, até o token `q`.
///
/// Regra posicional estrutural (redesenho da reauditoria 5 da PR
/// #166): a cláusula entre vírgulas após a negação, sem consumo
/// prévio, é inciso por posição — qualquer que seja a palavra de
/// abertura ("regra geral", "dessa forma", "nessa hipótese", "data
/// a urgência", "qualquer que seja…") — salvo se contiver um
/// predicado finito completo, cabeça verbal governando um
/// complemento dentro da cláusula ("revisa relatórios",
/// "cuida de fotos", "revisa relatórios que chegam"): nesse
/// caso é o predicado retomado e consome o escopo. A decisão não
/// depende mais do sufixo da palavra de abertura, que classificava
/// demonstrativos e adverbiais em "a" como verbo e invertia a
/// negação (F1-residual7). Cláusulas seguintes passam pelo mesmo
/// teste, preservando o predicado retomado depois de um inciso
/// ("Não, em hipótese alguma, revisa relatórios, analisa
/// imagens"). Depois que um verbo ou termo consumiu o escopo fora
/// de inciso, a vírgula seguinte abre predicado ou lista, não
/// inciso. Sem a vírgula de abertura, o texto antes da vírgula de
/// fechamento recebe o mesmo tratamento quando também não contém
/// predicado finito completo ("Não regra geral, analisa imagens",
/// "Não qualquer que seja a situação, analisa imagens"); com
/// predicado completo, consome ("Não revisa relatórios, analisa
/// imagens", "não se revisa relatórios, analisa imagens").
///
/// Tokens dentro de um inciso não contam como consumo para a quebra
/// de predicado: substantivos de inciso como "circunstância",
/// "forma" ou "qualquer" parecem verbais pelo sufixo, mas estão
/// antes do verbo principal e não podem encerrar o escopo da
/// negação.
fn inciso_spans(
    segments: &[TokenSegment],
    occurrences: &[TermOccurrence],
    segment_index: usize,
    guard_from: usize,
    q: usize,
) -> Vec<(usize, usize)> {
    let segment = &segments[segment_index];
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let in_spans = |index: usize, spans: &[(usize, usize)]| {
        spans
            .iter()
            .any(|(start, end)| index >= *start && index < *end)
    };
    let mut cursor = guard_from;
    loop {
        // Próxima vírgula de abertura antes de `q`.
        let Some(open) = (cursor..q).find(|index| segment.comma_before[*index]) else {
            // Sem vírgula de abertura: o trecho até a vírgula de
            // fechamento em `q` é adjunto (não consome) quando não
            // contém predicado finito completo. Sem vírgula de
            // fechamento (`q` é o fim do segmento) o trecho é a
            // região do predicado principal e nunca vira inciso.
            if spans.is_empty()
                && cursor < q
                && q < segment.tokens.len()
                && segment.comma_before[q]
                && !clause_has_finite_predicate_head(
                    segments,
                    occurrences,
                    segment_index,
                    cursor,
                    q,
                )
            {
                spans.push((cursor, q));
            }
            break;
        };
        // Consumo (verbo ou termo) fora dos incisos já mapeados,
        // antes da abertura: se houve, a vírgula não abre inciso.
        // Julgado antes da abertura, para a regra posicional valer.
        let consumed_before = (guard_from..open).any(|index| {
            !in_spans(index, &spans)
                && (is_verb_like(&segment.tokens[index])
                    || occurrences.iter().any(|occurrence| {
                        occurrence.segment == segment_index && occurrence.start == index
                    }))
        });
        if consumed_before {
            break;
        }
        // O inciso fecha na vírgula seguinte, no máximo a de `q`
        // (`q` pode ser o fim do segmento, sem token próprio).
        let close = (open + 1..=q)
            .find(|index| *index < segment.tokens.len() && segment.comma_before[*index])
            .unwrap_or(q);
        // Predicado retomado não é inciso: cláusula com predicado
        // finito completo consome o escopo em vez de abrir inciso.
        if clause_has_finite_predicate_head(segments, occurrences, segment_index, open, close) {
            break;
        }
        spans.push((open, close));
        cursor = close;
    }
    spans
}

/// Indica se a vírgula antes do token `q` abre um predicado novo que
/// encerra o escopo de uma negação anterior, em vez de continuar uma
/// lista coordenada ou um inciso entre vírgulas.
///
/// Quebra quando o token depois da vírgula parece verbal (ou repete
/// um token anterior, como o segundo "analisa"), não é ele próprio
/// o início de um termo, nenhuma conjunção de lista aparece entre
/// ele e o próximo termo, e o escopo já tinha conteúdo consumido
/// fora de inciso (um termo ou um token verbal desde `guard_from`;
/// ver `inciso_spans`). O último guarda preserva o inciso: em
/// "nunca, em qualquer hipótese, trabalha com imagens" nada foi
/// consumido fora do inciso antes da segunda vírgula, então
/// "trabalha" continua sob a negação.
fn is_predicate_break(
    segments: &[TokenSegment],
    occurrences: &[TermOccurrence],
    segment_index: usize,
    q: usize,
    guard_from: usize,
) -> bool {
    let segment = &segments[segment_index];
    if !segment.comma_before[q] {
        return false;
    }
    let token = segment.tokens[q].as_str();
    if FUNCTION_TOKENS.contains(&token)
        || NEGATION_TOKENS.contains(&token)
        || CONTRAST_TOKENS.contains(&token)
    {
        return false;
    }
    if occurrences
        .iter()
        .any(|occurrence| occurrence.segment == segment_index && occurrence.start == q)
    {
        return false;
    }
    let repeats = segment.tokens[guard_from..q]
        .iter()
        .any(|earlier| earlier == token);
    if !is_verb_like(token) && !repeats {
        return false;
    }
    let Some(next_start) = occurrences
        .iter()
        .filter(|occurrence| occurrence.segment == segment_index && occurrence.start > q)
        .map(|occurrence| occurrence.start)
        .min()
    else {
        return false;
    };
    if segment.tokens[q..next_start]
        .iter()
        .any(|between| CONJUNCTION_TOKENS.contains(&between.as_str()))
    {
        return false;
    }
    // Consumo fora de inciso: repetição, termo ou token verbal
    // dentro de um inciso entre vírgulas não encerra o escopo.
    let spans = inciso_spans(segments, occurrences, segment_index, guard_from, q);
    let in_inciso = |index: usize| {
        spans
            .iter()
            .any(|(start, end)| index >= *start && index < *end)
    };
    (guard_from..q).any(|index| !in_inciso(index) && segment.tokens[index] == token)
        || occurrences.iter().any(|occurrence| {
            occurrence.segment == segment_index
                && occurrence.start >= guard_from
                && occurrence.start < q
                && !in_inciso(occurrence.start)
        })
        || (guard_from..q).any(|index| !in_inciso(index) && is_verb_like(&segment.tokens[index]))
}

/// Fim (exclusivo) do escopo da negação na posição `p`: a primeira
/// quebra de predicado depois dela, ou o fim do segmento.
fn negation_scope_end(
    segments: &[TokenSegment],
    occurrences: &[TermOccurrence],
    segment_index: usize,
    p: usize,
) -> usize {
    let segment = &segments[segment_index];
    (p + 1..segment.tokens.len())
        .find(|q| is_predicate_break(segments, occurrences, segment_index, *q, p + 1))
        .unwrap_or(segment.tokens.len())
}

/// Coleta, para cada conjunto, os termos que aparecem no texto
/// normalizado como sinal positivo.
///
/// Frases casam como sequência de tokens (cada token da frase casa
/// com o token do texto pelo radical controlado); prefixos casam
/// pelo radical controlado, para "imagina" não contar como "imagem"
/// e "fotossíntese" não contar como "foto".
///
/// O escopo da negação é resolvido sobre as ocorrências de todos os
/// conjuntos juntas, porque uma negação é consumida pelo primeiro
/// termo que ela alcança, seja ele de qual conjunto for ("sem
/// rotina fixa, conduz negociações complexas": "rotina" consome o
/// "sem" e o complexo continua positivo). Regras, na mesma cláusula:
///
/// - negação posposta: "nao/nunca/jamais" até 2 tokens depois do fim
///   da ocorrência, seguido de verbo ou particípio elíptico, anula a
///   ocorrência-sujeito ("imagens não fazem parte", "imagens não
///   analisadas neste cargo"); com vírgula no caminho, só anula
///   quando nenhum verbo precede a ocorrência, para "analisa
///   imagens, não analisa textos" manter o positivo; ocorrência
///   colada num verbo anterior é objeto dele ("analisa imagens não
///   tratadas") e não é anulada;
/// - janela clássica: negação até 3 tokens antes anula;
/// - alcance estendido: a negação alcança a primeira ocorrência
///   seguinte no seu escopo mesmo além de 3 tokens ("não é
///   responsável por analisar imagens"), parando depois dela e da
///   sua cadeia coordenada; o escopo termina numa quebra de
///   predicado ("não analisa textos, analisa imagens"), mas tokens
///   de um inciso entre vírgulas não contam como consumo para essa
///   quebra ("não, em nenhuma circunstância, analisa imagens");
/// - coordenação: ocorrência ligada por conjunção (e/nem/ou) a uma
///   já negada herda a negação mesmo com substantivos não-termo no
///   caminho ("imagens, documentos e fotos"), desde que nenhuma
///   quebra de predicado atravesse a lista.
///
/// Limites conhecidos (falsos negativos na direção segura, F6):
/// idiomatismos como "não deixa de analisar imagens", "não só
/// analisa imagens" e "sem dúvida analisa imagens" podem sair como
/// sinal negado ou incerto em vez de positivo; nunca afirmam o
/// contrário do texto.
fn matched_terms_by_set(normalized: &str, sets: &[(&[&str], &[&str])]) -> Vec<Vec<String>> {
    let segments = token_segments(normalized);
    let mut occurrences: Vec<TermOccurrence> = Vec::new();

    for (set_index, (phrases, prefixes)) in sets.iter().enumerate() {
        for phrase in *phrases {
            let phrase_tokens: Vec<&str> = phrase.split_whitespace().collect();
            if phrase_tokens.is_empty() {
                continue;
            }
            for (segment_index, segment) in segments.iter().enumerate() {
                if segment.tokens.len() < phrase_tokens.len() {
                    continue;
                }
                for start in 0..=segment.tokens.len() - phrase_tokens.len() {
                    let matches = phrase_tokens
                        .iter()
                        .enumerate()
                        .all(|(offset, phrase_token)| {
                            token_matches_stem(&segment.tokens[start + offset], phrase_token)
                        });
                    if matches {
                        occurrences.push(TermOccurrence {
                            set_index,
                            term: (*phrase).to_string(),
                            segment: segment_index,
                            start,
                            end: start + phrase_tokens.len(),
                            negated: false,
                        });
                    }
                }
            }
        }
        for prefix in *prefixes {
            for (segment_index, segment) in segments.iter().enumerate() {
                for (start, token) in segment.tokens.iter().enumerate() {
                    if token_matches_stem(token, prefix) {
                        occurrences.push(TermOccurrence {
                            set_index,
                            term: (*prefix).to_string(),
                            segment: segment_index,
                            start,
                            end: start + 1,
                            negated: false,
                        });
                    }
                }
            }
        }
    }

    // Negação posposta: a ocorrência é o sujeito negado pelo verbo
    // seguinte ("imagens não fazem parte das atribuições"). A posição
    // da negação posposta não volta a negar termos seguintes como
    // pré-negação: o escopo dela é a ocorrência-sujeito e o verbo.
    let mut postposed_positions: Vec<(usize, usize)> = Vec::new();
    for occurrence in &mut occurrences {
        let segment = &segments[occurrence.segment];
        let last = (occurrence.end + 2).min(segment.tokens.len().saturating_sub(1));
        for j in occurrence.end..=last {
            if !POSTPOSED_NEGATION_TOKENS.contains(&segment.tokens[j].as_str()) {
                continue;
            }
            // O verbo da posposta pode ser particípio elíptico
            // ("imagens não analisadas neste cargo", F7), incluindo
            // irregulares em -to/-so pela morfologia da posição.
            let verb_follows = segment
                .tokens
                .get(j + 1)
                .is_some_and(|next| is_verb_like(next) || is_participle_like_postposed(next));
            if !verb_follows {
                continue;
            }
            // Ocorrência colada num verbo anterior, sem vírgula, é
            // objeto desse verbo, não sujeito da posposta: em
            // "analisa imagens não tratadas" a negação qualifica as
            // imagens analisadas, não anula o sinal.
            let object_of_previous_verb = occurrence.start > 0
                && !segment.comma_before[occurrence.start]
                && is_verb_like(&segment.tokens[occurrence.start - 1]);
            if object_of_previous_verb {
                continue;
            }
            let comma_between = segment.comma_before[occurrence.end..=j]
                .iter()
                .any(|comma| *comma);
            let verb_before = segment.tokens[..occurrence.start]
                .iter()
                .any(|earlier| is_verb_like(earlier));
            if comma_between && verb_before {
                continue;
            }
            occurrence.negated = true;
            postposed_positions.push((occurrence.segment, j));
            break;
        }
    }

    // Pré-negação: janela de 3 tokens mais alcance estendido até a
    // primeira ocorrência do escopo (incluindo ocorrências que se
    // sobrepõem a ela, como o prefixo dentro da frase casada).
    for (segment_index, segment) in segments.iter().enumerate() {
        for p in 0..segment.tokens.len() {
            if !NEGATION_TOKENS.contains(&segment.tokens[p].as_str())
                || postposed_positions.contains(&(segment_index, p))
            {
                continue;
            }
            let scope_end = negation_scope_end(&segments, &occurrences, segment_index, p);
            // Termo dentro de inciso não consome a negação: em
            // "não, ao analisar relatórios, analisa imagens" quem a
            // negação alcança é "imagens", não o termo do inciso.
            let spans = inciso_spans(&segments, &occurrences, segment_index, p + 1, scope_end);
            let in_inciso = |index: usize| {
                spans
                    .iter()
                    .any(|(start, end)| index >= *start && index < *end)
            };
            let first_start = occurrences
                .iter()
                .filter(|occurrence| {
                    occurrence.segment == segment_index
                        && occurrence.start > p
                        && occurrence.start < scope_end
                        && !in_inciso(occurrence.start)
                })
                .map(|occurrence| occurrence.start)
                .min();
            // Fim do cluster da primeira ocorrência: ocorrências
            // sobrepostas, adjacentes ou separadas por modificadores
            // sem bloqueador nem vírgula fazem parte do mesmo
            // sintagma e compartilham a negação ("negociações
            // complexas", "negociações de origem comercial muito
            // complexas", "negociações que são complexas"). Sem teto
            // numérico de folga dentro do escopo: o teto de 5 tokens
            // invertia com modificadores de 6–7 tokens
            // (F1-residual8 da reauditoria 5). O limite é estrutural
            // — vírgula, conjunção, negação, contraste, cópula/verbo
            // finito fora de relativa e o fim do escopo (quebra de
            // predicado) — e estender demais só nega junto (falso
            // negativo com incerteza), nunca afirma ultra contra o
            // texto.
            let first_end_max = first_start.and_then(|start| {
                let mut cluster_end = occurrences
                    .iter()
                    .filter(|occurrence| {
                        occurrence.segment == segment_index && occurrence.start == start
                    })
                    .map(|occurrence| occurrence.end)
                    .max()?;
                loop {
                    let extended = occurrences
                        .iter()
                        .filter(|occurrence| {
                            occurrence.segment == segment_index
                                && occurrence.start >= start
                                && occurrence.start < scope_end
                                && (occurrence.start <= cluster_end
                                    || (!cluster_path_blocked(
                                        segment,
                                        cluster_end,
                                        occurrence.start,
                                    ) && !(cluster_end + 1..=occurrence.start)
                                        .any(|index| segment.comma_before[index])))
                        })
                        .map(|occurrence| occurrence.end)
                        .max()
                        .unwrap_or(cluster_end);
                    if extended == cluster_end {
                        break;
                    }
                    cluster_end = extended;
                }
                Some(cluster_end)
            });
            for occurrence in &mut occurrences {
                if occurrence.segment != segment_index
                    || occurrence.start <= p
                    || occurrence.start >= scope_end
                {
                    continue;
                }
                let in_window = occurrence.start - p <= 3;
                let in_first = first_end_max.is_some_and(|first_end| occurrence.start < first_end);
                if in_window || in_first {
                    occurrence.negated = true;
                }
            }
        }
    }

    // Coordenação: conjunção entre uma ocorrência negada e a
    // candidata herda a negação, mesmo com substantivos não-termo no
    // caminho, desde que nenhuma quebra de predicado atravesse a
    // lista. Repete até estabilizar, para cadeias longas.
    loop {
        let mut changed = false;
        for index in 0..occurrences.len() {
            if occurrences[index].negated {
                continue;
            }
            let segment_index = occurrences[index].segment;
            let start = occurrences[index].start;
            let coordinated = occurrences.iter().any(|other| {
                other.negated
                    && other.segment == segment_index
                    && other.end <= start
                    && segments[segment_index].tokens[other.end..start]
                        .iter()
                        .any(|token| CONJUNCTION_TOKENS.contains(&token.as_str()))
                    && !(other.end..start).any(|q| {
                        is_predicate_break(&segments, &occurrences, segment_index, q, other.start)
                    })
            });
            if coordinated {
                occurrences[index].negated = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    sets.iter()
        .enumerate()
        .map(|(set_index, (phrases, prefixes))| {
            let mut found: Vec<String> = Vec::new();
            for term in phrases.iter().chain(prefixes.iter()) {
                if occurrences.iter().any(|occurrence| {
                    occurrence.set_index == set_index
                        && !occurrence.negated
                        && occurrence.term == *term
                }) {
                    found.push((*term).to_string());
                }
            }
            found
        })
        .collect()
}

/// Tokens de um nome de ferramenta: separa por não alfanuméricos,
/// camelCase e fronteiras letra/dígito, normalizados. Assim
/// "read_screenshot" e "imageAnalysis" expõem o token visual, mas
/// "reimage_disk" não casa com "image" por substring solta.
fn tool_name_tokens(tool: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    for chunk in tool
        .split(|c: char| !c.is_alphanumeric())
        .filter(|chunk| !chunk.is_empty())
    {
        let chars: Vec<char> = chunk.chars().collect();
        let mut start = 0;
        for index in 1..chars.len() {
            let previous = chars[index - 1];
            let current = chars[index];
            let next_is_lowercase = chars.get(index + 1).is_some_and(|c| c.is_lowercase());
            let boundary = (previous.is_lowercase() && current.is_uppercase())
                || (previous.is_uppercase() && current.is_uppercase() && next_is_lowercase)
                || (previous.is_alphabetic() && current.is_numeric())
                || (previous.is_numeric() && current.is_alphabetic());
            if boundary {
                tokens.push(normalize_text(
                    &chars[start..index].iter().collect::<String>(),
                ));
                start = index;
            }
        }
        tokens.push(normalize_text(&chars[start..].iter().collect::<String>()));
    }
    tokens
}

/// Indício visual no nome da ferramenta, com fronteira de token: o
/// hint precisa casar um token inteiro do nome (ou radical controlado
/// dele), nunca uma substring dentro de outro identificador.
fn tool_has_visual_hint(tool: &str) -> bool {
    const VISUAL_TOOL_HINTS: &[&str] = &[
        "image",
        "vision",
        "photo",
        "ocr",
        "screenshot",
        "camera",
        "visual",
        "imagem",
        "foto",
    ];
    tool_name_tokens(tool).iter().any(|token| {
        VISUAL_TOOL_HINTS
            .iter()
            .any(|hint| token_matches_stem(token, hint))
    })
}

/// Recomenda um modelo NVIDIA do catálogo local a partir de sinais
/// estruturados do backend (#22).
///
/// Lógica pura e determinística, em cascata de tiers:
///
/// 1. necessidade visual (imagem/foto/documento visual nas
///    responsabilidades, na descrição ou nas ferramentas) → variante VL,
///    a única com capacidade visual do catálogo;
/// 2. raciocínio complexo/estratégico, alta autoridade, cargo no topo ou
///    conjunto amplo de ferramentas → modelo de maior porte;
/// 3. tarefas simples/rápidas com baixa autoridade e poucas ferramentas →
///    modelo leve;
/// 4. rotina operacional padrão → modelo intermediário.
///
/// Fail-closed: sinal insuficiente ou ambíguo nunca recomenda o tier leve
/// nem inventa modelo fora do catálogo; recomenda o intermediário padrão
/// declarando a incerteza. A recomendação nunca aprova sozinha.
pub fn recommend_agent_model(signals: &ModelRecommendationSignals) -> ModelRecommendation {
    let responsibilities = signals.responsibilities.as_deref().unwrap_or("");
    let description = signals.position_description.as_deref().unwrap_or("");
    let text = normalize_text(&format!("{responsibilities} {description}"));
    let has_text = !responsibilities.trim().is_empty() || !description.trim().is_empty();

    let mut tools: Vec<String> = signals.allowed_tools.clone();
    tools.sort();
    tools.dedup();

    let visual_tools: Vec<String> = tools
        .iter()
        .filter(|tool| tool_has_visual_hint(tool))
        .cloned()
        .collect();

    // Os quatro conjuntos casam juntos: o escopo da negação é
    // resolvido sobre todas as ocorrências, porque a primeira
    // ocorrência alcançada consome a negação (ver
    // `matched_terms_by_set`).
    let matched = matched_terms_by_set(
        &text,
        &[
            (
                &[
                    "captura de tela",
                    "documento visual",
                    "documentos visuais",
                    "analise de imagem",
                    "analise de imagens",
                    "leitura de imagem",
                    "reconhecimento de imagem",
                ],
                &[
                    "image",
                    "foto",
                    "visual",
                    "ocr",
                    "screenshot",
                    "camera",
                    "digitaliz",
                    "escane",
                    "desenh",
                ],
            ),
            (
                &[
                    "planejamento estrategico",
                    "decisoes complexas",
                    "decisao complexa",
                    "analise complexa",
                    "raciocinio complexo",
                    "gestao estrategica",
                    "multiplas empresas",
                    "varias empresas",
                    "auditoria complexa",
                    "pesquisa profunda",
                    "negociacao complexa",
                    "lideranca de equipes",
                    "coordenacao de equipes",
                    "decisoes criticas",
                    "analise juridica",
                    "analise financeira",
                ],
                &[
                    "estrateg",
                    "negocia",
                    "juridic",
                    "arquitetur",
                    "lideranc",
                    "coordena",
                    "auditori",
                    "investigac",
                    "complex",
                ],
            ),
            (
                &[
                    "rotina operacional",
                    "atendimento ao cliente",
                    "suporte ao cliente",
                    "processar pedidos",
                    "organizar documentos",
                    "elaborar relatorios",
                    "responder clientes",
                    "acompanhar processos",
                    "atualizar cadastros",
                    "gestao de tarefas",
                ],
                &[
                    "atendiment",
                    "suporte",
                    "organiz",
                    "registr",
                    "atualiz",
                    "acompanh",
                    "relatorio",
                    "process",
                    "respond",
                    "elabor",
                    "cadastr",
                    "rotina",
                ],
            ),
            (
                &[
                    "tarefas simples",
                    "respostas rapidas",
                    "resposta rapida",
                    "tarefas repetitivas",
                    "classificacao simples",
                    "triagem simples",
                    "respostas curtas",
                    "lembretes simples",
                    "consultas simples",
                ],
                &[
                    "triag",
                    "lembret",
                    "classific",
                    "simples",
                    "repetitiv",
                    "rapida",
                    "rapido",
                    "agend",
                ],
            ),
        ],
    );
    let visual_terms = matched[0].clone();
    let complex_terms = matched[1].clone();
    let operational_terms = matched[2].clone();
    let simple_terms = matched[3].clone();

    let visual = !visual_terms.is_empty() || !visual_tools.is_empty();
    let high_authority = signals.authority_level >= 3;
    let top_level = signals.position_level == 0;
    let broad_tools = tools.len() >= 5;
    let complex = !complex_terms.is_empty() || high_authority || top_level || broad_tools;
    let low_authority = signals.authority_level <= 1;
    let few_tools = tools.len() <= 2;

    let mut signals_used: Vec<String> = vec![
        format!(
            "nível hierárquico do cargo: {} (0 = topo)",
            signals.position_level
        ),
        format!("nível de autoridade do cargo: {}", signals.authority_level),
    ];
    if responsibilities.trim().is_empty() {
        signals_used.push("sem responsabilidades cadastradas para o funcionário".to_string());
    } else {
        signals_used.push("responsabilidades do funcionário cadastradas".to_string());
    }
    if description.trim().is_empty() {
        signals_used.push("sem descrição cadastrada para o cargo".to_string());
    } else {
        signals_used.push("descrição do cargo cadastrada".to_string());
    }
    if tools.is_empty() {
        signals_used.push("nenhuma ferramenta permitida ativa".to_string());
    } else {
        signals_used.push(format!(
            "ferramentas permitidas ativas: {} ({})",
            tools.len(),
            tools.join(", ")
        ));
    }
    if !visual_terms.is_empty() {
        signals_used.push(format!(
            "termos de necessidade visual detectados: {}",
            visual_terms.join(", ")
        ));
    }
    if !visual_tools.is_empty() {
        signals_used.push(format!(
            "ferramentas com indício visual: {}",
            visual_tools.join(", ")
        ));
    }
    if !complex_terms.is_empty() {
        signals_used.push(format!(
            "termos de complexidade detectados: {}",
            complex_terms.join(", ")
        ));
    }
    if !operational_terms.is_empty() {
        signals_used.push(format!(
            "termos de rotina operacional detectados: {}",
            operational_terms.join(", ")
        ));
    }
    if !simple_terms.is_empty() {
        signals_used.push(format!(
            "termos de tarefas simples detectados: {}",
            simple_terms.join(", ")
        ));
    }

    // Cascata de tiers. A ordem importa: a necessidade visual é um
    // requisito dominante (só a variante VL processa conteúdo visual no
    // catálogo), e o tier leve exige sinal positivo de tarefa simples com
    // baixa autoridade — nunca é o padrão por ausência de sinal.
    let (recommended, tier, tier_sentence, uncertain, uncertainty_sentence) = if visual {
        (
            "nvidia/nemotron-3.5-super-vl-120b-a12b",
            "visao",
            "As responsabilidades indicam necessidade de trabalhar com conteúdo visual, e este é o único modelo do catálogo local com variante visual (VL).",
            false,
            "",
        )
    } else if complex {
        (
            "nvidia/nemotron-3-ultra-550b-a55b",
            "raciocinio-complexo",
            "Os sinais indicam raciocínio complexo, decisão estratégica ou alta autoridade, que pedem o modelo de maior porte do catálogo.",
            false,
            "",
        )
    } else if !simple_terms.is_empty() && low_authority && few_tools && operational_terms.is_empty()
    {
        (
            "nvidia/nemotron-3.5-bolt-e4b",
            "leve",
            "Os sinais indicam tarefas simples e rápidas com baixa autoridade, compatíveis com o modelo leve e rápido do catálogo.",
            false,
            "",
        )
    } else if !operational_terms.is_empty() {
        (
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "operacional-padrao",
            "Os sinais indicam rotina operacional padrão, compatível com o modelo intermediário do catálogo.",
            false,
            "",
        )
    } else if !tools.is_empty() && has_text {
        // Texto e ferramentas existem, mas nenhum termo de tier foi
        // detectado: o modelo conservador é o mesmo, sem declarar
        // confiança nem afirmar rotina operacional não detectada (F2).
        (
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "operacional-padrao",
            "Há texto cadastrado e ferramentas ativas, mas nenhum sinal fechou outro tier (sem termo operacional detectado), então a recomendação conservadora é o modelo intermediário padrão do catálogo.",
            true,
            "Há incerteza nesta recomendação: as responsabilidades e a descrição do cargo não trazem termos que fechem um tier específico; vale revisar os sinais antes de aprovar.",
        )
    } else {
        (
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "operacional-padrao",
            "Os sinais disponíveis são insuficientes ou ambíguos para justificar outro tier, então a recomendação conservadora é o modelo intermediário padrão do catálogo.",
            true,
            "Há incerteza nesta recomendação: sem sinais mais completos de responsabilidades, descrição do cargo ou ferramentas, nenhum outro tier foi justificado.",
        )
    };

    debug_assert!(KNOWN_NVIDIA_MODELS.contains(&recommended));

    let alternatives: Vec<RejectedModelAlternative> = KNOWN_NVIDIA_MODELS
        .iter()
        .filter(|model| **model != recommended)
        .map(|model| RejectedModelAlternative {
            nvidia_model_id: (*model).to_string(),
            reason: rejection_reason(model, tier, uncertain).to_string(),
        })
        .collect();

    let alternatives_text = alternatives
        .iter()
        .map(|alternative| format!("{}: {}", alternative.nvidia_model_id, alternative.reason))
        .collect::<Vec<_>>()
        .join("; ");
    let mut justification = format!(
        "Modelo recomendado: {recommended}. {tier_sentence} Sinais considerados: {}. Por que não os demais modelos do catálogo: {alternatives_text}.",
        signals_used.join("; ")
    );
    if uncertain {
        justification.push_str(&format!(" {uncertainty_sentence}"));
    }
    justification.push_str(
        " Esta recomendação é apenas uma sugestão para o proprietário: nenhum modelo foi aprovado ou executado automaticamente.",
    );

    ModelRecommendation {
        recommended_model_id: recommended.to_string(),
        tier: tier.to_string(),
        justification,
        signals_used,
        alternatives,
        uncertain,
    }
}

/// Motivo, em pt-BR, de um modelo do catálogo não ter sido recomendado
/// para o tier escolhido.
fn rejection_reason(model: &str, chosen_tier: &str, uncertain: bool) -> &'static str {
    match (chosen_tier, model) {
        ("visao", "nvidia/nemotron-3.5-bolt-e4b") => {
            "não atende à necessidade visual detectada e tem o menor porte do catálogo"
        }
        ("visao", "nvidia/nemotron-3.5-lightning-30b-a3b") => {
            "não atende à necessidade visual detectada"
        }
        ("visao", _) => {
            "apesar do maior porte, não é a variante visual do catálogo; a necessidade visual é o requisito dominante"
        }
        ("raciocinio-complexo", "nvidia/nemotron-3.5-bolt-e4b") => {
            "porte insuficiente para a complexidade ou autoridade detectada"
        }
        ("raciocinio-complexo", "nvidia/nemotron-3.5-lightning-30b-a3b") => {
            "porte intermediário, abaixo do exigido pela complexidade ou autoridade detectada"
        }
        ("raciocinio-complexo", _) => {
            "a capacidade visual não é necessária pelos sinais e o porte é menor para raciocínio complexo"
        }
        ("leve", "nvidia/nemotron-3.5-lightning-30b-a3b") => {
            "capacidade acima do necessário para as tarefas simples de baixa autoridade detectadas"
        }
        ("leve", "nvidia/nemotron-3.5-super-vl-120b-a12b") => {
            "sem necessidade visual detectada e porte acima do necessário"
        }
        ("leve", _) => {
            "maior porte do catálogo, desproporcional às tarefas simples detectadas"
        }
        (_, "nvidia/nemotron-3.5-bolt-e4b") if uncertain => {
            "sem sinal positivo de tarefas simples que justifique o tier leve"
        }
        (_, "nvidia/nemotron-3.5-bolt-e4b") => {
            "porte leve pode ficar abaixo da rotina operacional padrão detectada"
        }
        (_, "nvidia/nemotron-3.5-super-vl-120b-a12b") => {
            "sem necessidade visual detectada nos sinais"
        }
        (_, _) if uncertain => {
            "sem sinal de complexidade ou alta autoridade que justifique o maior porte"
        }
        (_, _) => "maior porte sem sinal de complexidade ou alta autoridade que o justifique",
    }
}

#[cfg(test)]
mod recommendation_tests {
    use super::*;

    fn signals(
        position_level: i32,
        authority_level: i32,
        description: Option<&str>,
        responsibilities: Option<&str>,
        tools: &[&str],
    ) -> ModelRecommendationSignals {
        ModelRecommendationSignals {
            position_level,
            authority_level,
            position_description: description.map(str::to_string),
            responsibilities: responsibilities.map(str::to_string),
            allowed_tools: tools.iter().map(|tool| tool.to_string()).collect(),
        }
    }

    #[test]
    fn necessidade_visual_recomenda_variante_vl() {
        let recommendation = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Analisar imagens de comprovantes e fotos de documentos dos clientes"),
            &[],
        ));
        assert_eq!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
        assert_eq!(recommendation.tier, "visao");
        assert!(!recommendation.uncertain);
    }

    #[test]
    fn ferramenta_visual_tambem_recomenda_vl() {
        let recommendation = recommend_agent_model(&signals(
            2,
            1,
            Some("Cargo de conferência"),
            Some("Conferir registros recebidos"),
            &["read_screenshot"],
        ));
        assert_eq!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
    }

    #[test]
    fn visual_prevalece_sobre_complexidade() {
        let recommendation = recommend_agent_model(&signals(
            0,
            5,
            Some("Planejamento estratégico com análise de imagens"),
            Some("Decisões complexas sobre documentos visuais"),
            &[],
        ));
        assert_eq!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
    }

    #[test]
    fn complexidade_e_alta_autoridade_recomendam_maior_porte() {
        for case in [
            signals(
                2,
                1,
                None,
                Some("Planejamento estratégico e decisões complexas"),
                &[],
            ),
            signals(2, 4, None, Some("Acompanhar a operação"), &[]),
            signals(0, 1, None, Some("Acompanhar a operação"), &[]),
            signals(
                2,
                1,
                None,
                Some("Acompanhar a operação"),
                &["a_tool", "b_tool", "c_tool", "d_tool", "e_tool"],
            ),
        ] {
            let recommendation = recommend_agent_model(&case);
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3-ultra-550b-a55b",
                "sinais: {case:?}"
            );
            assert_eq!(recommendation.tier, "raciocinio-complexo");
            assert!(!recommendation.uncertain);
        }
    }

    #[test]
    fn tarefas_simples_e_baixa_autoridade_recomendam_leve() {
        let recommendation = recommend_agent_model(&signals(
            3,
            0,
            None,
            Some("Triagem simples de mensagens e lembretes rápidos"),
            &["list_positions"],
        ));
        assert_eq!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-bolt-e4b"
        );
        assert_eq!(recommendation.tier, "leve");
        assert!(!recommendation.uncertain);
    }

    #[test]
    fn rotina_operacional_recomenda_intermediario() {
        let recommendation = recommend_agent_model(&signals(
            2,
            2,
            Some("Atendimento e suporte ao cliente"),
            Some("Registrar atendimentos, atualizar cadastros e elaborar relatórios"),
            &["list_positions"],
        ));
        assert_eq!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );
        assert_eq!(recommendation.tier, "operacional-padrao");
        assert!(!recommendation.uncertain);
    }

    #[test]
    fn sinal_insuficiente_recomenda_padrao_com_incerteza() {
        let recommendation = recommend_agent_model(&signals(2, 1, None, None, &[]));
        assert_eq!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );
        assert!(recommendation.uncertain);
        assert!(recommendation.justification.contains("incerteza"));
    }

    #[test]
    fn simples_com_autoridade_media_nao_recomenda_leve() {
        let recommendation = recommend_agent_model(&signals(
            2,
            2,
            None,
            Some("Triagem simples de mensagens"),
            &[],
        ));
        assert_eq!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );
    }

    #[test]
    fn recomendacao_sempre_esta_no_catalogo_e_explica_alternativas() {
        for case in [
            signals(2, 1, None, Some("Analisar fotos de produtos"), &[]),
            signals(1, 3, None, Some("Estratégia da empresa"), &[]),
            signals(3, 0, None, Some("Lembretes simples"), &[]),
            signals(2, 2, None, Some("Suporte ao cliente"), &[]),
            signals(2, 1, None, None, &[]),
            signals(2, 1, Some(""), Some("   "), &["x_tool"]),
        ] {
            let recommendation = recommend_agent_model(&case);
            assert!(
                KNOWN_NVIDIA_MODELS.contains(&recommendation.recommended_model_id.as_str()),
                "modelo fora do catálogo: {}",
                recommendation.recommended_model_id
            );
            assert_eq!(recommendation.alternatives.len(), 3);
            assert!(recommendation
                .alternatives
                .iter()
                .all(|alternative| !alternative.reason.trim().is_empty()
                    && alternative.nvidia_model_id != recommendation.recommended_model_id));
            assert!(!recommendation.signals_used.is_empty());
            assert!(recommendation
                .justification
                .contains("nenhum modelo foi aprovado"));
            // Determinística: mesmos sinais, mesma recomendação.
            assert_eq!(recommendation, recommend_agent_model(&case));
        }
    }

    #[test]
    fn imaginar_nao_conta_como_necessidade_visual() {
        let recommendation = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Imaginar cenários de atendimento e registrar os resultados"),
            &[],
        ));
        assert_ne!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
    }

    #[test]
    fn negacao_na_mesma_clausula_nao_conta_como_sinal_visual() {
        // Sonda F1 da auditoria: o texto diz o oposto de necessidade
        // visual; a recomendação não pode afirmar VL com confiança.
        for responsibilities in [
            "Não analisar imagens nem fotos; apenas texto",
            "Trabalhar sem imagens, apenas com texto",
            "Nunca analisar fotos de documentos",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn negacao_coordenada_cobre_a_lista_e_clausula_positiva_continua_valendo() {
        // "e fotos" está fora da janela de 3 tokens do "não", mas a
        // coordenação mantém os dois termos sob a mesma negação.
        let negated = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Não analisar imagens e fotos de documentos"),
            &[],
        ));
        assert_ne!(
            negated.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );

        // Negação em cláusula anterior não bloqueia o positivo depois
        // da pontuação.
        let positive = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Não analisar vídeos; analisar imagens de documentos"),
            &[],
        ));
        assert_eq!(
            positive.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
        assert!(!positive.uncertain);
    }

    #[test]
    fn negacao_coordenada_com_substantivo_no_meio_nao_recomenda_vl() {
        // F1-residual (reauditoria da PR #166): a lista com
        // substantivo não-termo no caminho ("documentos") quebrava a
        // herança de coordenação e "fotos" contava como positivo.
        for responsibilities in [
            "Não analisar imagens, documentos e fotos",
            "Não analisar imagens, documentos, planilhas e fotos",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn negacao_distante_nao_recomenda_vl() {
        // F1-residual: negação a mais de 3 tokens do termo, sem termo
        // intermediário, também nega ("não é responsável por
        // analisar imagens"; inciso entre vírgulas em "nunca, em
        // nenhuma hipótese, trabalha com imagens").
        for responsibilities in [
            "Não é responsável por analisar imagens",
            "Não é responsável por analisar imagens e fotos",
            "Nunca, em nenhuma hipótese, trabalha com imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn negacao_posposta_nao_recomenda_vl() {
        // F1-residual: negação depois do termo-sujeito ("imagens não
        // fazem parte") também anula o sinal positivo.
        for responsibilities in [
            "Imagens não fazem parte das atribuições",
            "Fotos de documentos não fazem parte das atribuições",
            "Imagens nunca são analisadas neste cargo",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
        }
    }

    #[test]
    fn negacao_com_inciso_entre_virgulas_nao_recomenda_vl() {
        // F1-residual2 (reauditoria 2 da PR #166): substantivos de
        // inciso terminados em sufixo verbal ("circunstância",
        // "forma", "alguma", "qualquer") contavam como consumo e a
        // quebra de predicado disparava no verbo principal,
        // invertendo a negação distante.
        for responsibilities in [
            "Não, em nenhuma circunstância, analisa imagens",
            "Nunca, em qualquer hipótese, trabalha com imagens",
            "Não, de forma alguma, analisa imagens",
            "Sem, em hipótese alguma, analisar imagens",
            // Termo dentro do inciso não consome a negação.
            "Não, ao analisar relatórios, analisa imagens",
            // Adjunto sem a vírgula de abertura também não consome.
            "Não em nenhuma circunstância, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn negacao_posposta_com_participio_nao_recomenda_vl() {
        // F7 (reauditoria 2): particípio elíptico depois da negação
        // posposta também anula a ocorrência-sujeito.
        for responsibilities in [
            "Imagens não analisadas neste cargo",
            "Fotos não incluídas nas atribuições",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
        }

        // Guarda: ocorrência-objeto de verbo anterior não é anulada
        // pela posposta ("analisa imagens não tratadas").
        let object = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Analisa imagens não tratadas pela equipe"),
            &[],
        ));
        assert_eq!(
            object.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
        assert!(!object.uncertain);
    }

    #[test]
    fn negacao_com_inciso_de_complexidade_nao_recomenda_maior_porte() {
        // Termos adjacentes do mesmo sintagma ("negociações
        // complexas") compartilham a negação distante com inciso.
        let negated = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Não, em nenhuma circunstância, conduz negociações complexas"),
            &[],
        ));
        assert_ne!(
            negated.recommended_model_id,
            "nvidia/nemotron-3-ultra-550b-a55b"
        );
        assert!(!negated
            .signals_used
            .iter()
            .any(|signal| signal.contains("complexidade detectados")));
    }

    #[test]
    fn positivos_apos_inciso_e_predicado_novo_continuam_casando() {
        // Guardas do F1-residual2: excluir o inciso do consumo não
        // pode derrubar predicado novo real depois do inciso nem o
        // positivo sem inciso. As frases usam predicado retomado
        // por ocorrência governada (complemento 1), que sobrevive
        // ao estreitamento do F1-residual10; as variantes com
        // "trabalha com textos" viraram falso negativo seguro e
        // estão no teste próprio, com follow-up na issue #172.
        for responsibilities in [
            "Não revisa relatórios, analisa imagens",
            "Não, em hipótese alguma, revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }
    }

    #[test]
    fn negacao_com_inciso_concessivo_nao_recomenda_vl() {
        // F1-residual3 (reauditoria 3 da PR #166): inciso que abre
        // com token de sufixo verbal ou cópula não formava span e a
        // quebra de predicado invertia a negação. A regra posicional
        // trata a primeira cláusula como inciso por posição.
        for responsibilities in [
            "Não, qualquer que seja a circunstância, analisa imagens",
            "Não, seja qual for a situação, analisa imagens",
            "Não, dada a natureza do cargo, analisa imagens",
            "Não, em nenhuma circunstância, dada a situação, analisa imagens",
            "Não qualquer que seja a situação, analisa imagens",
            "Não, circunstância alguma, analisa imagens",
            "Não, em nenhuma circunstância, forma alguma, analisa imagens",
            "Não dada a situação, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn negacao_com_cluster_com_modificador_nao_recomenda_maior_porte() {
        // F1-residual4 (reauditoria 3): modificador entre os termos
        // do sintagma fazia o segundo termo escapar da negação.
        for responsibilities in [
            "Não, em nenhuma circunstância, conduz negociações muito complexas",
            "Não conduz negociações comerciais complexas",
            "Não conduz negociações de alta complexidade",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3-ultra-550b-a55b",
                "responsabilidades: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("complexidade detectados")),
                "sinal de complexidade não pode ser declarado: {responsibilities}"
            );
        }

        // Positivo: sem negação, o cluster com modificador casa.
        let positive = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Conduz negociações muito complexas"),
            &[],
        ));
        assert_eq!(
            positive.recommended_model_id,
            "nvidia/nemotron-3-ultra-550b-a55b"
        );
    }

    #[test]
    fn negacao_posposta_com_participio_irregular_nao_recomenda_vl() {
        // F7-residual (reauditoria 3): particípios irregulares na
        // posposta elíptica também anulam a ocorrência-sujeito.
        for responsibilities in [
            "Imagens não abertas neste cargo",
            "Fotos não expostas nas atribuições",
            "Fotos não vistas neste cargo",
            "Imagens não impressas neste cargo",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
        }
    }

    #[test]
    fn guardas_do_redesenho_de_inciso_continuam_casando() {
        // Guardas da regra posicional: cláusula com predicado
        // finito completo não vira inciso e o predicado retomado
        // continua consumindo. Sobrevivem ao estreitamento do
        // F1-residual10 os predicados por ocorrência governada e
        // o consumo verbal anterior à abertura do inciso ("Não
        // trabalha com textos, qualquer que seja o caso, ...": o
        // verbo antes da vírgula já consumiu o escopo, então a
        // cláusula seguinte não abre inciso).
        for responsibilities in [
            "Não, revisa relatórios, analisa imagens",
            "Não, em hipótese alguma, cuida de fotos, analisa imagens",
            "Não trabalha com textos, qualquer que seja o caso, analisa imagens",
            "Não, qualquer que seja o caso, revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }
    }

    #[test]
    fn negacao_com_inciso_concessivo_canonico_nao_recomenda_vl() {
        // F1-residual5 (reauditoria 4 da PR #166): concessivos
        // canônicos com abertura em sufixo verbal fora das listas
        // invertiam a negação.
        for responsibilities in [
            "Não, apesar de tudo, analisa imagens",
            "Não, apesar disso, analisa imagens",
            "Não, apesar da situação, analisa imagens",
            "Não, embora necessário, analisa imagens",
            "Não, ainda que necessário, analisa imagens",
            "Não, ainda que solicitado, analisa imagens",
            "Não, acima de tudo, analisa imagens",
            "Não, via de regra, analisa imagens",
            "Não, venha o que vier, analisa imagens",
            "Não, haja o que houver, analisa imagens",
            "Não, aconteça o que acontecer, analisa imagens",
            "Não, doa a quem doer, analisa imagens",
            "Não, toda vez que necessário, analisa imagens",
            "Não, cada vez que solicitado, analisa imagens",
            "Não apesar de tudo, analisa imagens",
            "Não, em nenhuma circunstância, apesar de tudo, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn negacao_com_modificador_adverbial_nao_recomenda_maior_porte() {
        // F1-residual6 (reauditoria 4): advérbio/adjetivo no caminho
        // do cluster bloqueava a folga e invertia a negação.
        for responsibilities in [
            "Não conduz negociações bem complexas",
            "Não conduz negociações também complexas",
            "Não conduz negociações muito bem complexas",
            "Não conduz negociações de máxima complexidade",
            "Não conduz negociações de extrema complexidade",
            "Não conduz negociações de natureza comercial muito complexas",
            "Não conduz negociações de clientes internacionais muito complexas",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3-ultra-550b-a55b",
                "responsabilidades: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("complexidade detectados")),
                "sinal de complexidade não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn negacao_posposta_com_participio_irregular2_nao_recomenda_vl() {
        // F7-residual2 (reauditoria 4): particípios irregulares
        // fora da primeira lista.
        for responsibilities in [
            "Imagens não aceitas neste cargo",
            "Imagens não entregues neste cargo",
            "Fotos não expressas nas atribuições",
            "Imagens não inclusas neste cargo",
            "Imagens não ganhas neste cargo",
            "Imagens não pagas neste cargo",
            "Imagens não soltas neste cargo",
            "Imagens não fixas neste cargo",
            "Imagens não presas neste cargo",
            "Imagens não eleitas neste cargo",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
        }
    }

    #[test]
    fn negacao_com_inciso_demonstrativo_e_adverbial_nao_recomenda_vl() {
        // F1-residual7 (reauditoria 5 da PR #166): inciso com
        // abertura demonstrativa/adverbial em "a" fora das listas
        // era classificado como predicado pelo sufixo e invertia a
        // negação. A regra posicional estrutural trata a cláusula
        // sem predicado finito completo como inciso, qualquer que
        // seja a abertura — paradigma inteiro, não palavras soltas.
        for responsibilities in [
            "Não, regra geral, analisa imagens",
            "Não regra geral, analisa imagens",
            "Não, dessa forma, analisa imagens",
            "Não, desta forma, analisa imagens",
            "Não, dessa maneira, analisa imagens",
            "Não, dessa vez, analisa imagens",
            "Não, desta vez, analisa imagens",
            "Não dessa forma, analisa imagens",
            "Não, nessa hipótese, analisa imagens",
            "Não, nessa época, analisa imagens",
            "Não, nesta situação, analisa imagens",
            "Não, naquela situação, analisa imagens",
            "Não, daquela forma, analisa imagens",
            "Não, nessas hipóteses, analisa imagens",
            "Não, naquelas situações, analisa imagens",
            "Não, data a urgência, analisa imagens",
            "Não, agora, analisa imagens",
            "Não, porventura necessário, analisa imagens",
            "Não, em nenhuma circunstância, dessa forma, analisa imagens",
            "Não, em regra geral, analisa imagens",
            "Não, de outra forma, analisa imagens",
            "Não, a essa altura, analisa imagens",
            "Não, salvo melhor juízo, analisa imagens",
            "Não, quando solicitado, analisa imagens",
            "Não, onde necessário, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn negacao_com_modificador_em_em_e_relativa_nao_recomenda_maior_porte() {
        // F1-residual8 (reauditoria 5): substantivo/adjetivo em -em,
        // relativa com cópula/verbo finito e modificador longo
        // escapavam do cluster e invertiam a negação.
        for responsibilities in [
            "Não conduz negociações de origem comercial muito complexas",
            "Não conduz negociações de origem internacional muito complexas",
            "Não conduz negociações de margem alta muito complexas",
            "Não conduz negociações de equipe jovem complexas",
            "Não conduz negociações de ordem pública muito complexas",
            "Não conduz negociações que são complexas",
            "Não conduz negociações que demandam análise complexa",
            "Não conduz negociações que exigem análise complexa",
            "Não conduz negociações que envolvem decisões complexas",
            "Não conduz negociações com clientes internacionais de grande porte muito complexas",
            "Não conduz negociações com clientes internacionais de grande porte complexas",
            "Não conduz negociações com empresas nacionais e internacionais de grande porte muito complexas",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3-ultra-550b-a55b",
                "responsabilidades: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("complexidade detectados")),
                "sinal de complexidade não pode ser declarado: {responsibilities}"
            );
        }

        // Positivos correspondentes: sem negação, o mesmo
        // modificador casa e recomenda o maior porte.
        for responsibilities in [
            "Conduz negociações de origem comercial muito complexas",
            "Conduz negociações que são complexas",
            "Conduz negociações com clientes internacionais de grande porte muito complexas",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3-ultra-550b-a55b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }
    }

    #[test]
    fn negacao_posposta_com_participio_irregular3_nao_recomenda_vl() {
        // F7-residual3 (reauditoria 5): particípios irregulares em
        // -to/-so fora da lista estendida.
        for responsibilities in [
            "Imagens não anexas neste cargo",
            "Imagens não suspensas neste cargo",
            "Fotos não ocultas nas atribuições",
            "Imagens não omissas neste cargo",
            "Fotos não dispersas nas atribuições",
            "Imagens não manifestas neste cargo",
            "Imagens não isentas neste cargo",
            "Fotos não enxutas nas atribuições",
            "Imagens não são anexas neste cargo",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
        }
    }

    #[test]
    fn predicado_retomado_com_relativa_continua_casando() {
        // F8 (reauditoria 5): relativa dentro do predicado retomado
        // não pode transformar a cláusula em inciso; a cabeça já
        // governou o complemento antes do "que". As frases usam
        // ocorrência governada ou cabeça inequívoca, que
        // sobrevivem ao estreitamento do F1-residual10; as
        // variantes de cabeça homógrafa com complemento 2/3
        // ("analisa textos que chegam") viraram falso negativo
        // seguro no teste próprio (follow-up na issue #172).
        for responsibilities in [
            "Não, revisa relatórios que chegam, analisa imagens",
            "Não, cuida de fotos que chegam, analisa imagens",
            "Não, organizou documentos que chegam, analisa imagens",
            "Não, qualquer que seja o caso, revisa relatórios que chegam, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }
    }

    #[test]
    fn negacao_posposta_com_participio_regular_curto_nao_recomenda_vl() {
        // F7-residual4 (reauditoria 6): particípios regulares de
        // radical curto na posposta invertiam quando o limiar da
        // forma estreita subiu para ≥7 sem reposição na posposta.
        for responsibilities in [
            "Imagens não usadas neste cargo",
            "Imagens não lidas neste cargo",
            "Fotos não salvas nas atribuições",
            "Imagens não limpas neste cargo",
            "Documentos visuais não lidos neste cargo",
            "Documentos visuais não usados neste cargo",
            "Imagens não são usadas neste cargo",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
        }

        // Guarda de objeto colado: o limiar baixo da posposta não
        // pode derrubar o positivo de "analisa imagens não ___".
        for responsibilities in ["Analisa imagens não tratadas", "Analisa imagens não usadas"] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }
    }

    #[test]
    fn inciso_nominal_com_genitivo_nao_vira_predicado() {
        // F1-residual9 (reauditoria 6): inciso com cabeça nominal
        // homógrafa + preposição nua + substantivo de conteúdo
        // ("forma de trabalho") virava predicado retomado pelos
        // complementos 2/3 e invertia a negação.
        for responsibilities in [
            "Não, forma de trabalho, analisa imagens",
            "Não, regra de ouro, analisa imagens",
            "Não, maneira de trabalho, analisa imagens",
            "Não, forma de pagamento, analisa imagens",
            "Não, data limite, analisa imagens",
            "Não, em nenhuma circunstância, regra de ouro, analisa imagens",
            "Não, lugar de trabalho, analisa imagens",
            "Não, rotina de trabalho, analisa imagens",
            "Não, data de vencimento, analisa imagens",
            "Não, forma de atuação, analisa imagens",
            "Não, origem de documentos, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_ne!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }

        // Objeto singular de cabeça homógrafa cai no falso negativo
        // seguro com incerteza declarada (família do F9), sem
        // inversão: a cláusula vira inciso e nada é afirmado.
        let singular_object = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Não, organiza documento, analisa imagens"),
            &[],
        ));
        assert_ne!(
            singular_object.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
        assert!(singular_object.uncertain);
    }

    #[test]
    fn predicado_retomado_por_ocorrencia_ou_cabeca_inequivoca_continua_casando() {
        // Guardas sobreviventes do estreitamento do
        // F1-residual10 (reauditoria 7): cabeça homógrafa fecha
        // predicado pela ocorrência governada (complemento 1,
        // "revisa relatórios", "cuida de fotos", "organiza a
        // agenda"), inclusive com advérbio antes da cabeça
        // ("ainda revisa relatórios" — advérbio não é artigo);
        // cabeça de morfologia verbal inequívoca segue fechando
        // pelos complementos 2/3, até com objeto singular
        // ("organizou documento", "trabalhou com textos").
        for responsibilities in [
            "Não, revisa relatórios, analisa imagens",
            "Não, cuida de fotos, analisa imagens",
            "Não, organiza agenda, analisa imagens",
            "Não, organiza a agenda, analisa imagens",
            "Não, sempre revisa relatórios, analisa imagens",
            "Não, ainda revisa relatórios, analisa imagens",
            "Não, organizou documento, analisa imagens",
            "Não, analisou texto, revisa imagens",
            "Não, trabalhou com textos, analisa imagens",
            "Não, organizou documentos, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }
    }

    #[test]
    fn guardas_de_complemento_2_3_viram_falso_negativo_seguro() {
        // Custo medido do estreitamento do F1-residual10
        // (reauditoria 7): guardas de cabeça homógrafa que só
        // fechavam pelos complementos 2/3 (objeto colado ou
        // preposição nua + conteúdo) deixam de consumir a negação
        // e caem no falso negativo seguro — tier padrão com
        // incerteza declarada e nenhum sinal visual afirmado
        // contra o texto. É direção segura, nunca inversão. A
        // restauração desses guardas exige desenho de cabeça
        // verbal e é o follow-up da issue #172.
        for responsibilities in [
            "Não, trabalha com textos, analisa imagens",
            "Não, organiza documentos, analisa imagens",
            "Não, analisa textos que chegam, revisa imagens",
            "Não, convida clientes, analisa imagens",
            "Não, duvida de clientes, analisa imagens",
            "Não, cuida de clientes, analisa imagens",
            "Não trabalha com textos, analisa imagens",
            "Não, em hipótese alguma, trabalha com textos, analisa imagens",
            "Não, em hipótese alguma, organiza documentos, analisa imagens",
            "Não, qualquer que seja o caso, organiza documentos, analisa imagens",
            "Não, trabalha com textos que chegam, analisa imagens",
            "Não, organiza documentos que chegam, analisa imagens",
            "Não, trabalha com textos, costuma analisar imagens",
            // Família do F9, mesmo destino seguro: objeto singular
            // ou não nominal de cabeça homógrafa.
            "Não, organiza material, analisa imagens",
            "Não, cuida de tudo, analisa imagens",
            "Não, trabalha com texto, analisa imagens",
            "Não, convida cliente, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn inciso_nominal_com_complemento_plural_nao_vira_predicado() {
        // F1-residual10 (reauditoria 7): inciso nominal com
        // complemento no plural genérico ("data de pagamentos",
        // "rotina de entregas") imitava objeto verbal pelos
        // complementos 2/3 e invertia a negação em fraseado
        // natural de texto de cargo. Com os complementos 2/3
        // desligados para cabeça homógrafa e a guarda de artigo
        // no complemento 1, a classe fecha: nenhum sinal visual
        // é declarado contra a negação explícita. As formas com
        // artigo/contração e demonstrativo cobrem a guarda do
        // complemento 1 ("conforme a pasta de fotos", "nessa
        // pasta de fotos"). O resíduo nu de ocorrência ("pasta
        // de fotos" sem determinante) segue como limite
        // documentado do follow-up da issue #172, sem teste
        // afirmando a inversão como comportamento desejado.
        for responsibilities in [
            "Não, na data de pagamentos, analisa imagens",
            "Não, conforme a rotina de entregas, analisa imagens",
            "Não, conforme a lista de documentos, analisa imagens",
            "Não, segundo a regra de exceções, analisa imagens",
            "Não, na forma de entregas, analisa imagens",
            "Não, pela regra com exceções, analisa imagens",
            "Não, data de pagamentos, analisa imagens",
            "Não, rotina de entregas, analisa imagens",
            "Não, regra de exceções, analisa imagens",
            "Não, forma de entregas, analisa imagens",
            "Não, lista de documentos, analisa imagens",
            "Não, sala de reuniões, analisa imagens",
            "Não, forma de documentos, analisa imagens",
            "Não data de pagamentos, analisa imagens",
            "Não, em nenhuma circunstância, data de pagamentos, analisa imagens",
            "Não, conforme a pasta de fotos, analisa imagens",
            "Não, segundo a lista de relatórios, analisa imagens",
            "Não, na pasta de fotos, analisa imagens",
            "Não, nas pastas de fotos, analisa imagens",
            "Não, pelas listas de relatórios, analisa imagens",
            "Não, numa pasta de fotos, analisa imagens",
            "Não, nessa pasta de fotos, analisa imagens",
            "Não, essa pasta de fotos, analisa imagens",
            // Controles singulares do F1-residual9, seguem seguros.
            "Não, data de pagamento, analisa imagens",
            "Não, rotina de entrega, analisa imagens",
            "Não, forma de documento, analisa imagens",
            "Não, regra com exceção, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn inciso_nominal_com_adjetivo_ou_possessivo_nao_vira_predicado() {
        // F1-residual11 (reauditoria 8): a guarda de determinante
        // do complemento 1 só olhava o token imediatamente
        // anterior à cabeça, e o sintagma nominal natural com
        // determinante + adjetivo interveniente ou pós-posto, ou
        // com possessivo/quantificador, invertia a negação em
        // 17 de 18 frases ("conforme a nova pasta de fotos",
        // "segundo a referida lista de relatórios", "conforme
        // sua pasta de fotos", "conforme cada pasta de fotos" →
        // VL com `uncertain=false`). A varredura à esquerda até
        // o determinante antes de substantivo de conteúdo com
        // ≥3 letras (adjetivo, particípio, advérbio curto e
        // cabeça homógrafa transparentes) e os possessivos/
        // quantificadores em `FUNCTION_TOKENS` fecham a
        // subclasse: nenhum sinal visual é declarado contra a
        // negação explícita. O resíduo nu sem determinante
        // ("pasta de fotos") segue limite da issue #172, sem
        // teste afirmando a inversão como comportamento
        // desejado.
        for responsibilities in [
            // F3 — adjetivo interveniente ou pós-posto.
            "Não, conforme a nova pasta de fotos, analisa imagens",
            "Não, conforme a pasta nova de fotos, analisa imagens",
            "Não, conforme a mesma pasta de fotos, analisa imagens",
            "Não, conforme a própria pasta de fotos, analisa imagens",
            "Não, segundo a referida lista de relatórios, analisa imagens",
            "Não, na antiga pasta de fotos, analisa imagens",
            "Não, conforme a pasta antiga de fotos, analisa imagens",
            "Não, segundo a lista citada de relatórios, analisa imagens",
            "Não, conforme a última lista de relatórios, analisa imagens",
            "Não, conforme a nova pasta de fotos do setor, analisa imagens",
            "Não, conforme a lista atual de relatórios, analisa imagens",
            // F4 — possessivo ou quantificador como determinante.
            "Não, conforme sua pasta de fotos, analisa imagens",
            "Não, segundo sua lista de relatórios, analisa imagens",
            "Não, conforme nossa pasta de fotos, analisa imagens",
            "Não, conforme cada pasta de fotos, analisa imagens",
            "Não, conforme outra pasta de fotos, analisa imagens",
            "Não, conforme toda pasta de fotos, analisa imagens",
            "Não, conforme qualquer pasta de fotos, analisa imagens",
            // F6 — sondas de alargamento: advérbio curto e
            // particípio entre o determinante e a cabeça.
            "Não, conforme a já citada pasta de fotos, analisa imagens",
            "Não, segundo a já referida lista de relatórios, analisa imagens",
            "Não, segundo a acima citada lista de relatórios, analisa imagens",
            // Paradigmas vizinhos da mesma classe fechada.
            "Não, conforme nenhuma pasta de fotos, analisa imagens",
            "Não, conforme qualquer lista de relatórios, analisa imagens",
            "Não, conforme essa nova pasta de fotos, analisa imagens",
            "Não, nessa antiga lista de relatórios, analisa imagens",
            "Não, conforme meu arquivo de fotos, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn sujeito_nominal_de_conteudo_continua_casando_e_sujeito_em_a_vira_falso_negativo_seguro() {
        // Sobreviventes da varredura G4b (reauditoria 8): o
        // substantivo de conteúdo com ≥3 letras é a fronteira
        // da varredura, então sujeito nominal de conteúdo com
        // verbo retomado segue fechando o predicado pelo
        // complemento 1, e o inciso com determinante seguido de
        // predicado retomado segue consumindo a negação.
        for responsibilities in [
            "Não, a equipe revisa relatórios, analisa imagens",
            "Não, sua equipe revisa relatórios, analisa imagens",
            "Não, a equipe nova revisa relatórios, analisa imagens",
            "Não, a nova equipe revisa relatórios, analisa imagens",
            "Não, a equipe cuida de fotos, analisa imagens",
            "Não, já revisa relatórios, analisa imagens",
            "Não, conforme a pasta de fotos, revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }

        // Custo seguro novo da varredura, medido na reauditoria
        // 8: sujeito nominal em -a com verbo retomado ("a
        // funcionária revisa relatórios") é homógrafo e
        // transparente na varredura, o artigo barra a cabeça e
        // a cláusula vira falso negativo seguro — tier padrão,
        // incerteza declarada e nenhum sinal visual afirmado
        // contra o texto. É direção segura, nunca inversão; a
        // restauração desse sujeito é o desenho de cabeça da
        // issue #172.
        for responsibilities in [
            "Não, a funcionária revisa relatórios, analisa imagens",
            "Não, a funcionária cuida de fotos, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn inciso_nominal_com_adjetivo_preposto_em_e_o_or_nao_vira_predicado() {
        // F1-residual12 (reauditoria 9): a fronteira da
        // varredura de determinante parava no adjetivo
        // pré-posto em -e/-o/-or/-il/-es/-um/-im (e no
        // advérbio em -mente antes de particípio), tratado
        // como substantivo de conteúdo, e nunca alcançava o
        // determinante: "conforme a seguinte lista de
        // relatórios", "conforme a presente lista de
        // relatórios", "conforme a grande pasta de fotos" e
        // "conforme o novo sistema de fotos" invertiam em 28
        // de 28 frases, mais as sondas masculinas e aninhadas.
        // A transparência adjetival na fronteira
        // (`is_adjectival_transparent_at_boundary`, desenho G5
        // testado por execução na auditoria) fecha a
        // subclasse: nenhum sinal visual é declarado contra a
        // negação explícita. O resíduo nu sem determinante
        // ("pasta de fotos") segue limite da issue #172, sem
        // teste afirmando a inversão como comportamento
        // desejado.
        for responsibilities in [
            // Grupo C — adjetivo pré-posto em -e/-or/-il/-es e
            // advérbio em -mente antes de particípio.
            "Não, conforme a seguinte lista de relatórios, analisa imagens",
            "Não, conforme a seguinte pasta de fotos, analisa imagens",
            "Não, conforme a presente lista de relatórios, analisa imagens",
            "Não, conforme a grande pasta de fotos, analisa imagens",
            "Não, conforme a recente lista de relatórios, analisa imagens",
            "Não, conforme a permanente lista de relatórios, analisa imagens",
            "Não, conforme a corrente pasta de fotos, analisa imagens",
            "Não, conforme a vigente lista de relatórios, analisa imagens",
            "Não, conforme a correspondente pasta de fotos, analisa imagens",
            "Não, conforme a importante lista de relatórios, analisa imagens",
            "Não, conforme a anterior lista de relatórios, analisa imagens",
            "Não, conforme a maior pasta de fotos, analisa imagens",
            "Não, conforme a menor lista de relatórios, analisa imagens",
            "Não, conforme a melhor lista de relatórios, analisa imagens",
            "Não, conforme a simples pasta de fotos, analisa imagens",
            "Não, conforme a fácil lista de relatórios, analisa imagens",
            "Não, conforme a recentemente criada pasta de fotos, analisa imagens",
            "Não, conforme a anteriormente citada lista de relatórios, analisa imagens",
            "Não, conforme a muito grande pasta de fotos, analisa imagens",
            "Não, conforme cada grande pasta de fotos, analisa imagens",
            "Não, conforme sua seguinte lista de relatórios, analisa imagens",
            "Não, conforme essa presente lista de relatórios, analisa imagens",
            "Não, conforme a grande origem de fotos, analisa imagens",
            "Não, conforme a seguinte forma de fotos, analisa imagens",
            "Não, conforme a seguinte pasta e lista de relatórios, analisa imagens",
            "Não, conforme a pasta e a seguinte lista de relatórios, analisa imagens",
            "Não, conforme a seguinte lista de imagens, analisa imagens",
            "Não, conforme a presente pasta de fotos, analisa imagens",
            // Sondas masculinas e vizinhas — adjetivo em -o,
            // -um e -e fora de -nte.
            "Não, conforme o novo sistema de fotos, analisa imagens",
            "Não, conforme o antigo sistema de relatórios, analisa imagens",
            "Não, conforme o novo programa de fotos, analisa imagens",
            "Não, conforme o grande sistema de fotos, analisa imagens",
            "Não, conforme o seguinte sistema de fotos, analisa imagens",
            "Não, conforme seu novo sistema de fotos, analisa imagens",
            "Não, conforme a comum lista de relatórios, analisa imagens",
            "Não, conforme a breve lista de relatórios, analisa imagens",
            "Não, conforme a livre pasta de fotos, analisa imagens",
            // Sondas aninhadas — genitivo com adjetivo
            // pré-posto e o adjetivo em -im.
            "Não, conforme a lista de relatórios da seguinte pasta de fotos, analisa imagens",
            "Não, conforme a pasta de fotos da seguinte lista de relatórios, analisa imagens",
            "Não, conforme a ruim lista de relatórios, analisa imagens",
            "Não, conforme a seguinte lista de relatórios da pasta de fotos, analisa imagens",
            // Variantes da mesma classe: adjetivo empilhado e
            // advérbio em -mente com outro particípio.
            "Não, conforme o novo grande sistema de fotos, analisa imagens",
            "Não, conforme a anteriormente referida pasta de fotos, analisa imagens",
            "Não, segundo a presente pasta de fotos, analisa imagens",
            "Não, conforme a seguinte caixa de fotos, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn sujeito_equipe_time_e_sufixo_ao_continuam_casando_e_sujeito_em_or_nte_o_vira_falso_negativo_seguro(
    ) {
        // Guardas da transparência adjetival (reauditoria 9):
        // "equipe" e "time" em -e e os sujeitos em -ção
        // ("direção", "coordenação", "gestão") são fronteira
        // da varredura e seguem fechando o predicado pelo
        // complemento 1, inclusive com adjetivo antes ou
        // depois do sujeito. O inciso com adjetivo pré-posto
        // seguido de predicado retomado segue consumindo a
        // negação, e o sujeito em -o sem artigo segue
        // fechando, porque a varredura não encontra
        // determinante.
        for responsibilities in [
            "Não, a equipe revisa relatórios, analisa imagens",
            "Não, sua equipe revisa relatórios, analisa imagens",
            "Não, a nova equipe revisa relatórios, analisa imagens",
            "Não, a grande equipe revisa relatórios, analisa imagens",
            "Não, a equipe grande revisa relatórios, analisa imagens",
            "Não, a equipe nova revisa relatórios, analisa imagens",
            "Não, a equipe cuida de fotos, analisa imagens",
            "Não, o time revisa relatórios, analisa imagens",
            "Não, a direção revisa relatórios, analisa imagens",
            "Não, a coordenação revisa relatórios, analisa imagens",
            "Não, a gestão revisa relatórios, analisa imagens",
            "Não, grupo revisa relatórios, analisa imagens",
            "Não, conforme a seguinte lista de relatórios, revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }

        // Custo seguro novo da transparência adjetival,
        // medido na reauditoria 9: sujeito com artigo em
        // -or/-nte/-o ("o setor revisa relatórios", "o
        // gerente revisa relatórios", "o diretor revisa
        // relatórios", "o grupo revisa relatórios") é
        // transparente na fronteira, o artigo barra a cabeça
        // e a cláusula vira falso negativo seguro — tier
        // padrão, incerteza declarada e nenhum sinal visual
        // afirmado contra o texto. É direção segura, nunca
        // inversão, mesma família do custo do sujeito em -a;
        // a restauração desses sujeitos é o desenho de
        // cabeça da issue #172.
        for responsibilities in [
            "Não, o setor revisa relatórios, analisa imagens",
            "Não, o gerente revisa relatórios, analisa imagens",
            "Não, o diretor revisa relatórios, analisa imagens",
            "Não, o grupo revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn inciso_com_entao_e_adjetivo_em_el_is_nao_vira_predicado() {
        // F1-residual13 (reauditoria 10): a fronteira da
        // varredura de determinante parava no advérbio
        // "então" antes de adjetivo pré-posto ("conforme a
        // então vigente lista de relatórios" invertia em 13
        // frases) e no adjetivo em -el ("fiel", "cruel") e
        // em -is ("grátis"), tratados como substantivo de
        // conteúdo, e nunca alcançava o determinante. A
        // extensão G6b da transparência adjetival
        // (`is_adjectival_transparent_at_boundary`, testada
        // por execução na auditoria: -o transparente exceto
        // nominalizações -cao/-sao/-xao/-stao, mais -el e
        // -is) fecha a subclasse: nenhum sinal visual é
        // declarado contra a negação explícita. O resíduo
        // nu sem determinante segue limite da issue #172,
        // sem teste afirmando a inversão como comportamento
        // desejado.
        for responsibilities in [
            // Grupo N1 — "então" antes de adjetivo pré-posto
            // (-ao), adjetivo em -el e invariável em -is.
            "Não, conforme a então vigente lista de relatórios, analisa imagens",
            "Não, conforme a então vigente pasta de fotos, analisa imagens",
            "Não, conforme a então atual lista de relatórios, analisa imagens",
            "Não, conforme o então novo sistema de fotos, analisa imagens",
            "Não, conforme a então seguinte lista de relatórios, analisa imagens",
            "Não, conforme o vão sistema de fotos, analisa imagens",
            "Não, conforme a fiel lista de relatórios, analisa imagens",
            "Não, conforme a cruel lista de relatórios, analisa imagens",
            "Não, conforme o cruel sistema de fotos, analisa imagens",
            "Não, conforme a fiel e seguinte lista de relatórios, analisa imagens",
            "Não, conforme a seguinte e fiel lista de relatórios, analisa imagens",
            "Não, conforme a grátis lista de relatórios, analisa imagens",
            // Grupo N3 — pilhas e aninhadas com "então".
            "Não, conforme a então vigente e seguinte lista de relatórios, analisa imagens",
            "Não, conforme a seguinte lista de relatórios da então vigente pasta de fotos, analisa imagens",
            "Não, conforme a lista de relatórios da então vigente pasta de fotos, analisa imagens",
            "Não, conforme a então vigente lista de relatórios da pasta de fotos, analisa imagens",
            // Grupo N4 — cabeças novas com "então" e -el.
            "Não, conforme a então vigente regra de fotos, analisa imagens",
            "Não, conforme a então vigente rotina de fotos, analisa imagens",
            "Não, conforme a então vigente tela de fotos, analisa imagens",
            "Não, conforme a então vigente data de fotos, analisa imagens",
            "Não, conforme o então vigente programa de fotos, analisa imagens",
            "Não, conforme a fiel tela de imagens, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn sujeito_em_nominalizacao_continua_casando_e_sujeito_em_ao_el_is_vira_falso_negativo_seguro()
    {
        // Guardas da extensão G6b (reauditoria 10): os
        // sujeitos em nominalização -cao/-sao/-xao/-stao
        // ("direção", "coordenação", "administração",
        // "supervisão", "questão", "gestão", "sugestão")
        // seguem fronteira da varredura e fechando o
        // predicado pelo complemento 1, inclusive com
        // adjetivo antes ou depois do sujeito ("a grande
        // gestão revisa relatórios" exige o -stao, porque
        // "gestao" não termina em -sao).
        for responsibilities in [
            "Não, a direção revisa relatórios, analisa imagens",
            "Não, a coordenação revisa relatórios, analisa imagens",
            "Não, a coordenação geral revisa relatórios, analisa imagens",
            "Não, a administração revisa relatórios, analisa imagens",
            "Não, a supervisão revisa relatórios, analisa imagens",
            "Não, a questão revisa relatórios, analisa imagens",
            "Não, a gestão revisa relatórios, analisa imagens",
            "Não, a grande gestão revisa relatórios, analisa imagens",
            "Não, a nova gestão revisa relatórios, analisa imagens",
            "Não, a sugestão revisa relatórios, analisa imagens",
            "Não, a nova direção revisa relatórios, analisa imagens",
            "Não, conforme a então vigente lista de relatórios, revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert!(!recommendation.uncertain);
        }

        // Custo seguro novo do G6b, medido na reauditoria
        // 10: sujeito com artigo em -ão fora das
        // nominalizações e em -el/-is ("o irmão revisa
        // relatórios", "o capitão revisa relatórios", "o
        // papel revisa relatórios", "o país revisa
        // relatórios") é transparente na fronteira, o
        // artigo barra a cabeça e a cláusula vira falso
        // negativo seguro — tier padrão, incerteza
        // declarada e nenhum sinal visual afirmado contra
        // o texto. É direção segura, nunca inversão, mesma
        // família dos custos anteriores; a restauração
        // desses sujeitos é o desenho de cabeça da issue
        // #172.
        for responsibilities in [
            "Não, o irmão revisa relatórios, analisa imagens",
            "Não, o capitão revisa relatórios, analisa imagens",
            "Não, o papel revisa relatórios, analisa imagens",
            "Não, o país revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn inciso_com_bom_mau_e_adjetivo_em_eu_nao_vira_predicado() {
        // F1-residual14 (reauditoria 11): o adjetivo
        // pré-posto "bom" (-om) e "mau" (-au) era
        // substantivo de conteúdo fora da transparência
        // adjetival, encerrava a varredura de determinante
        // antes do artigo e invertia a recomendação em 5
        // frases ("conforme o bom sistema de fotos"); o
        // adjetivo em -eu ("o europeu sistema de fotos")
        // invertia pelo mesmo mecanismo. O ajuste G6c
        // (testado por execução na auditoria) soma -om,
        // -au e -eu à transparência: nenhum sinal visual é
        // declarado contra a negação explícita. O resíduo
        // nu sem determinante segue limite da issue #172,
        // sem teste afirmando a inversão como comportamento
        // desejado.
        for responsibilities in [
            "Não, conforme o bom sistema de fotos, analisa imagens",
            "Não, conforme o mau sistema de fotos, analisa imagens",
            "Não, conforme o bom programa de fotos, analisa imagens",
            "Não, conforme o bom e novo sistema de fotos, analisa imagens",
            "Não, conforme o novo e bom sistema de fotos, analisa imagens",
            "Não, conforme o europeu sistema de fotos, analisa imagens",
            "Não, conforme o então bom sistema de fotos, analisa imagens",
            "Não, conforme o bom então sistema de fotos, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn sujeito_em_om_au_eu_vira_falso_negativo_seguro() {
        // Custo seguro novo do ajuste G6c (F1-residual14 da
        // reauditoria 11), medido na auditoria: o sujeito
        // com artigo em -om/-au/-eu ("o europeu revisa
        // relatórios", "o judeu revisa relatórios", "o
        // cupom revisa relatórios", "o grau revisa
        // relatórios") é transparente na fronteira, o
        // artigo barra a cabeça e a cláusula vira falso
        // negativo seguro — tier padrão, incerteza
        // declarada e nenhum sinal visual afirmado contra
        // o texto. É direção segura, nunca inversão, mesma
        // família dos custos do G5/G6b; a restauração
        // desses sujeitos é o desenho de cabeça da issue
        // #172.
        for responsibilities in [
            "Não, o europeu revisa relatórios, analisa imagens",
            "Não, o judeu revisa relatórios, analisa imagens",
            "Não, o cupom revisa relatórios, analisa imagens",
            "Não, o grau revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn inciso_com_mas_adjetivo_e_cru_preposto_nao_vira_predicado() {
        // Limites F16 da reauditoria 12 da PR #166, registrados na
        // issue #172: "más" (plural feminino de mau) perdia o acento
        // na normalização, virava o conectivo de contraste "mas" e
        // encerrava o alcance da negação, invertendo qualquer inciso
        // com a forma ("conforme as más condições de trabalho" →
        // VL); e "cru" pré-posto em -u era substantivo de conteúdo
        // fora da transparência adjetival, encerrava a varredura de
        // determinante antes do artigo e invertia pelo mecanismo do
        // F1-residual14 ("conforme o cru sistema de fotos" → VL).
        // A grafia acentuada de "más" é distinta do conectivo e o
        // "mas" sem acento depois de artigo ou de "e" em pilha de
        // adjetivos também é adjetivo; "-u" entra na transparência
        // da fronteira. Nenhum sinal visual é declarado contra a
        // negação explícita. O B1 da auditoria da PR #192 estendeu
        // o contexto do sem-acento a qualquer determinante ou
        // numeral sem vírgula anterior (possessivo, demonstrativo,
        // quantificador e numeral invertiam). O resíduo nomeado
        // na reauditoria 2 da PR #192 fecha aqui: pilha de
        // adjetivos sem "e" depois de determinante ou numeral
        // ("suas novas mas listas" e variantes), algarismo como
        // numeral ("2 mas listas") e ordinal além de terceiro
        // ("quartas mas listas"), pela varredura curta ancorada
        // de `mas_is_adjective_in_pile` e por `is_numeral_token`.
        // O "mas" sem acento e sem esse contexto segue ambíguo e
        // vale como contraste, e o resíduo nu sem âncora segue
        // limite da #172.
        for responsibilities in [
            "Não, conforme as más condições de trabalho, analisa imagens",
            "Não, conforme as más práticas de registro, analisa imagens",
            "Não, conforme as más listas de relatórios, analisa imagens",
            "Não, conforme suas más listas de relatórios, analisa imagens",
            "Não, conforme as más e novas listas de relatórios, analisa imagens",
            "Não, conforme as novas e más listas de relatórios, analisa imagens",
            "Não, conforme a más lista de relatórios, analisa imagens",
            "Não, conforme a má lista de relatórios, analisa imagens",
            "Não, conforme más condições de trabalho, analisa imagens",
            "Não, conforme as mas listas de relatórios, analisa imagens",
            "Não, conforme suas mas listas de relatórios, analisa imagens",
            "Não, conforme essas mas listas de relatórios, analisa imagens",
            "Não, conforme todas mas listas de relatórios, analisa imagens",
            "Não, conforme duas mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas e mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas mas listas de relatórios, analisa imagens",
            "Não, conforme essas novas mas listas de relatórios, analisa imagens",
            "Não, conforme todas novas mas listas de relatórios, analisa imagens",
            "Não, conforme duas novas mas listas de relatórios, analisa imagens",
            "Não, conforme as novas mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas antigas mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas e antigas mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas recentes antigas mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas recentes e antigas mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas e recentes antigas mas listas de relatórios, analisa imagens",
            "Não, conforme duas novas recentes antigas mas listas de relatórios, analisa imagens",
            "Não, conforme suas recentes mas listas de relatórios, analisa imagens",
            "Não, conforme 2 mas listas de relatórios, analisa imagens",
            "Não, conforme 2ª mas listas de relatórios, analisa imagens",
            "Não, conforme 2 novas mas listas de relatórios, analisa imagens",
            "Não, conforme quartas mas listas de relatórios, analisa imagens",
            "Não, conforme décimas mas listas de relatórios, analisa imagens",
            "Não, conforme quartas novas mas listas de relatórios, analisa imagens",
            "Não, conforme o cru sistema de fotos, analisa imagens",
            "Não, conforme o cru programa de fotos, analisa imagens",
            "Não, conforme o novo e cru sistema de fotos, analisa imagens",
            "Não, conforme o cru e novo sistema de fotos, analisa imagens",
            "Não, conforme o sistema cru de fotos, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn contraste_genuino_e_sujeito_em_u_sem_artigo_continuam_casando() {
        // Guardas do ajuste F16 e do B1/M1 da auditoria da PR #192:
        // o conectivo de contraste genuíno nunca segue determinante
        // ou numeral sem vírgula, e as formas elípticas com
        // possessivo, quantificador ou numeral antes do "mas" com
        // vírgula ("não as suas, mas as minhas fotos", "não todas,
        // mas algumas fotos", "não duas, mas três imagens") e o
        // contraste depois da cópula ("não é, mas analisa imagens",
        // M1) seguem fechando o positivo. O sujeito em
        // -u sem artigo também segue fechando ("peru revisa
        // relatórios" não encontra determinante na varredura).
        // Guardas da pilha sem "e", do algarismo e do ordinal:
        // contraste sem vírgula com verbo depois do "mas" segue
        // contraste mesmo com âncora e adjetivo interveniente
        // ("não analisa as listas mas analisa imagens"), a
        // vírgula anterior preserva o elíptico com algarismo e
        // ordinal, e o resíduo delimitado segue contraste
        // ("conforme mas listas" nu, sem âncora; pilha com quatro
        // adjetivos intervenientes, acima do teto de três da
        // pilha; substantivo singular depois
        // do "mas" da pilha). B1 da auditoria da PR #202: a
        // condição morfológica exata da pilha deixa fora, como
        // resíduo nomeado da #172, substantivo seguinte em "-os"
        // mesmo feminino plural ("suas novas mas fotos",
        // "suas novas mas relatórios"), substantivo seguinte com
        // menos de quatro letras ("suas novas mas pés") ou
        // rejeitado pela heurística de conteúdo ("suas novas
        // mas analisadas listas") e adjetivo interveniente fora
        // de "-as"/"-es"/"-is" ("suas comuns mas listas", em
        // "-ns"; "seus novos mas listas", masculino plural em
        // "-os", M2 da reauditoria); todos seguem contraste
        // aqui, sem inversão nova além do resíduo nomeado.
        for responsibilities in [
            "Não cuida de fotos, mas analisa imagens",
            "Não é texto, mas imagem",
            "Não analisa as suas fotos, mas analisa imagens",
            "Não as suas, mas as minhas fotos",
            "Não todas, mas algumas fotos",
            "Não duas, mas três imagens",
            "Não é, mas analisa imagens",
            "Não analisa fotos mas analisa imagens",
            "Não analisa as listas mas analisa imagens",
            "Não analisa as novas, mas analisa imagens",
            "Não 2, mas 3 imagens",
            "Não quartas, mas quintas imagens",
            "Não, conforme mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas recentes antigas atuais mas listas de relatórios, analisa imagens",
            "Não, conforme suas novas mas lista de relatórios, analisa imagens",
            "Não, conforme suas novas mas fotos de relatórios, analisa imagens",
            "Não, conforme suas novas mas relatórios de imagens, analisa imagens",
            "Não, conforme suas novas mas pés de relatórios, analisa imagens",
            "Não, conforme suas novas mas analisadas listas de relatórios, analisa imagens",
            "Não, conforme suas comuns mas listas de relatórios, analisa imagens",
            "Não, conforme seus novos mas listas de relatórios, analisa imagens",
            "Não, peru revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "responsabilidades: {responsibilities}"
            );
            assert_eq!(recommendation.tier, "visao");
            assert!(
                !recommendation.uncertain,
                "positivo de contraste não declara incerteza: {responsibilities}"
            );
        }
    }

    #[test]
    fn contraste_eliptico_sem_virgula_vira_falso_negativo_seguro() {
        // M1 da auditoria da PR #202: o custo nomeado é a classe
        // inteira do contraste elíptico sem vírgula em contexto
        // coberto, não só o exemplo da pilha. Substantivo no
        // lugar do adjetivo interveniente ("não analisa as novas
        // mas imagens", "não analisa suas listas mas imagens") e
        // token imediato determinante ou numeral, mesmo
        // substantivo ou algarismo ("não 2 mas 3 imagens", "não
        // quartas mas quintas imagens", "não analisa quartos
        // mas imagens") e a pilha de três intervenientes
        // ("não analisa as novas recentes antigas mas imagens"),
        // leem o "mas" como adjetivo e viram
        // falso negativo seguro: tier padrão, incerteza
        // declarada e nenhum sinal visual afirmado. Com vírgula
        // anterior o contraste segue fechando o positivo, como
        // nas guardas do teste de contraste genuíno.
        for responsibilities in [
            "Não analisa as novas mas imagens",
            "Não analisa suas listas mas imagens",
            "Não 2 mas 3 imagens",
            "Não quartas mas quintas imagens",
            "Não analisa quartos mas imagens",
            "Não analisa as novas recentes antigas mas imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn sujeito_com_artigo_em_u_vira_falso_negativo_seguro() {
        // Custo seguro novo da transparência em -u (F16 da
        // reauditoria 12 da PR #166): o sujeito com artigo em -u
        // ("o peru revisa relatórios", "o bambu revisa relatórios")
        // é transparente na fronteira, o artigo barra a cabeça e a
        // cláusula vira falso negativo seguro — tier padrão,
        // incerteza declarada e nenhum sinal visual afirmado contra
        // o texto. É direção segura, nunca inversão, mesma família
        // dos custos do G5/G6b/G6c; a restauração desses sujeitos é
        // o desenho de cabeça da issue #172.
        for responsibilities in [
            "Não, o peru revisa relatórios, analisa imagens",
            "Não, o bambu revisa relatórios, analisa imagens",
        ] {
            let recommendation =
                recommend_agent_model(&signals(2, 1, None, Some(responsibilities), &[]));
            assert_eq!(
                recommendation.recommended_model_id, "nvidia/nemotron-3.5-lightning-30b-a3b",
                "responsabilidades: {responsibilities}"
            );
            assert_ne!(recommendation.tier, "visao");
            assert!(
                recommendation.uncertain,
                "incerteza deve ser declarada: {responsibilities}"
            );
            assert!(
                !recommendation
                    .signals_used
                    .iter()
                    .any(|signal| signal.contains("necessidade visual detectados")),
                "sinal visual não pode ser declarado: {responsibilities}"
            );
        }
    }

    #[test]
    fn positivos_de_contraste_e_consumo_continuam_casando() {
        // Critério de aceitação do F1-residual: alargar o alcance da
        // negação não pode derrubar os positivos já verdes.
        // Contraste com "mas" preserva o positivo (sonda P3).
        let contrast = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Não cuida de fotos, mas analisa imagens"),
            &[],
        ));
        assert_eq!(
            contrast.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
        assert!(!contrast.uncertain);

        // Sonda P10 após o estreitamento do F1-residual10: o
        // primeiro "analisa textos" é cabeça homógrafa com objeto
        // colado (complemento 2) e não consome mais a negação,
        // então a sonda cai no falso negativo seguro — tier
        // padrão, incerteza declarada e nenhum sinal visual
        // afirmado. Restaurar o P10 é parte do follow-up de
        // desenho de cabeça verbal da issue #172.
        let new_predicate = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Não analisa textos, analisa imagens"),
            &[],
        ));
        assert_eq!(
            new_predicate.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );
        assert!(new_predicate.uncertain);
        assert!(!new_predicate
            .signals_used
            .iter()
            .any(|signal| signal.contains("necessidade visual detectados")));

        // O primeiro termo consome a negação e o complexo continua
        // positivo (sonda P14).
        let consumed = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("Sem rotina fixa, conduz negociações complexas"),
            &[],
        ));
        assert_eq!(
            consumed.recommended_model_id,
            "nvidia/nemotron-3-ultra-550b-a55b"
        );
        assert_eq!(consumed.tier, "raciocinio-complexo");
        assert!(!consumed.uncertain);
        assert!(consumed
            .signals_used
            .iter()
            .any(|signal| signal.contains("complexidade detectados")));
    }

    #[test]
    fn negacao_de_complexidade_nao_recomenda_maior_porte() {
        // Sonda F1: "não complexas" casava o radical "complex".
        let negated = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("tarefas não complexas de rotina"),
            &[],
        ));
        assert_eq!(
            negated.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );
        assert!(!negated
            .signals_used
            .iter()
            .any(|signal| signal.contains("complexidade detectados")));

        // O correspondente positivo continua recomendando o maior porte.
        let positive = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("tarefas complexas de rotina"),
            &[],
        ));
        assert_eq!(
            positive.recommended_model_id,
            "nvidia/nemotron-3-ultra-550b-a55b"
        );
    }

    #[test]
    fn fotossintese_nao_conta_como_foto_mas_fotografia_conta() {
        // Sonda F1: o prefixo solto "foto" casava "fotossíntese".
        let negated = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("estudar fotossíntese das plantas"),
            &[],
        ));
        assert_ne!(
            negated.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
        assert!(negated.uncertain);

        let positive = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("fotografar produtos e organizar fotografias do catálogo"),
            &[],
        ));
        assert_eq!(
            positive.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
    }

    #[test]
    fn ferramenta_com_substring_nao_conta_como_visual_mas_token_visual_conta() {
        // Sonda F1: "reimage_disk" casava a substring "image".
        let negated = recommend_agent_model(&signals(
            2,
            1,
            Some("Cargo de conferência"),
            Some("Conferir registros recebidos"),
            &["reimage_disk"],
        ));
        assert_ne!(
            negated.recommended_model_id,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
        assert!(!negated
            .signals_used
            .iter()
            .any(|signal| signal.contains("indício visual")));

        for tool in ["process_image", "imageAnalysis", "read_screenshot"] {
            let positive = recommend_agent_model(&signals(
                2,
                1,
                Some("Cargo de conferência"),
                Some("Conferir registros recebidos"),
                &[tool],
            ));
            assert_eq!(
                positive.recommended_model_id, "nvidia/nemotron-3.5-super-vl-120b-a12b",
                "ferramenta: {tool}"
            );
        }
    }

    #[test]
    fn texto_neutro_com_ferramenta_declara_incerteza() {
        // F2: sem termo de tier detectado, o padrão conservador sai
        // com incerteza declarada, sem afirmar rotina operacional.
        let recommendation = recommend_agent_model(&signals(
            2,
            1,
            None,
            Some("cuidar do jardim"),
            &["list_positions"],
        ));
        assert_eq!(
            recommendation.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );
        assert!(recommendation.uncertain);
        assert!(recommendation.justification.contains("incerteza"));
        assert!(!recommendation
            .justification
            .contains("indicam rotina operacional padrão"));
    }

    #[test]
    fn fronteira_de_autoridade_dois_para_tres() {
        let text = Some("Cuidar das tarefas do setor");
        let authority_two = recommend_agent_model(&signals(2, 2, None, text, &[]));
        assert_eq!(
            authority_two.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );
        assert!(authority_two.uncertain);

        let authority_three = recommend_agent_model(&signals(2, 3, None, text, &[]));
        assert_eq!(
            authority_three.recommended_model_id,
            "nvidia/nemotron-3-ultra-550b-a55b"
        );
        assert!(!authority_three.uncertain);
    }

    #[test]
    fn fronteira_de_ferramentas_quatro_para_cinco() {
        let text = Some("Cuidar das tarefas do setor");
        let four_tools = recommend_agent_model(&signals(
            2,
            1,
            None,
            text,
            &["a_tool", "b_tool", "c_tool", "d_tool"],
        ));
        assert_eq!(
            four_tools.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );

        let five_tools = recommend_agent_model(&signals(
            2,
            1,
            None,
            text,
            &["a_tool", "b_tool", "c_tool", "d_tool", "e_tool"],
        ));
        assert_eq!(
            five_tools.recommended_model_id,
            "nvidia/nemotron-3-ultra-550b-a55b"
        );
        assert!(!five_tools.uncertain);
    }

    #[test]
    fn fronteira_do_leve_duas_para_tres_ferramentas() {
        let text = Some("Triagem simples de mensagens");
        let two_tools = recommend_agent_model(&signals(
            3,
            1,
            None,
            text,
            &["list_positions", "list_departments"],
        ));
        assert_eq!(
            two_tools.recommended_model_id,
            "nvidia/nemotron-3.5-bolt-e4b"
        );
        assert_eq!(two_tools.tier, "leve");

        let three_tools = recommend_agent_model(&signals(
            3,
            1,
            None,
            text,
            &["list_positions", "list_departments", "list_companies"],
        ));
        assert_eq!(
            three_tools.recommended_model_id,
            "nvidia/nemotron-3.5-lightning-30b-a3b"
        );
        assert_ne!(three_tools.tier, "leve");
    }
}
