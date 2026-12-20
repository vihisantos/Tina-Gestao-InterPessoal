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
fn normalize_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            let lower = c.to_lowercase().next().unwrap_or(c);
            match lower {
                'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
                'é' | 'è' | 'ê' | 'ë' => 'e',
                'í' | 'ì' | 'î' | 'ï' => 'i',
                'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
                'ú' | 'ù' | 'û' | 'ü' => 'u',
                'ç' => 'c',
                'ñ' => 'n',
                other => other,
            }
        })
        .collect()
}

/// Coleta os termos de um conjunto que aparecem no texto normalizado.
///
/// Frases casam como trecho do texto; prefixos casam no início de uma
/// palavra (token alfanumérico), para "imagina" não contar como "imagem".
fn matched_terms(normalized: &str, phrases: &[&str], prefixes: &[&str]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for phrase in phrases {
        if normalized.contains(phrase) {
            found.push((*phrase).to_string());
        }
    }
    let tokens: Vec<&str> = normalized
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    for prefix in prefixes {
        if tokens.iter().any(|token| token.starts_with(prefix)) {
            found.push((*prefix).to_string());
        }
    }
    found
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
        .filter(|tool| {
            let normalized = normalize_text(tool);
            [
                "image",
                "vision",
                "photo",
                "ocr",
                "screenshot",
                "camera",
                "visual",
                "imagem",
                "foto",
            ]
            .iter()
            .any(|hint| normalized.contains(hint))
        })
        .cloned()
        .collect();

    let visual_terms = matched_terms(
        &text,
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
    );
    let complex_terms = matched_terms(
        &text,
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
    );
    let operational_terms = matched_terms(
        &text,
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
    );
    let simple_terms = matched_terms(
        &text,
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
    );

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
    } else if !operational_terms.is_empty() || (!tools.is_empty() && has_text) {
        (
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "operacional-padrao",
            "Os sinais indicam rotina operacional padrão, compatível com o modelo intermediário do catálogo.",
            false,
            "",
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
}
