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

/// `true` se o caractere, sozinho, renderiza um glifo visível.
///
/// A regra é por categoria geral Unicode (`General_Category`), não
/// por lista de caracteres proibidos: contam letras (L), números
/// (N), pontuação (P) e símbolos (S). Todo o resto não conta como
/// conteúdo por si só:
///
/// - separadores e whitespace (Z, incl. NBSP) e controles (Cc);
/// - formatação invisível (Cf): ZWSP/ZWNJ/ZWJ, marcas direcionais
///   (ex.: U+061C, U+200E), word-joiner e operadores invisíveis
///   (U+2060–U+2064, U+2066–U+206F), BOM (U+FEFF), hífen suave
///   (U+00AD), U+180E, interlinear annotation anchors
///   (U+FFF9–U+FFFB) e tags (U+E0001, U+E0020–U+E007F);
/// - marcas combinantes (M: Mn, Mc, Me), incluindo variation
///   selectors (U+FE00–U+FE0F, U+E0100–U+E01EF), U+034F e
///   U+17B4–U+17B5: marca sem base não tem glifo próprio — ela só
///   aparece sobre um caractere-base, que é quem conta (ex.:
///   "e" + U+0301 vale pelo "e"; U+0301 sozinho, não);
/// - uso privado (Co), não atribuídos (Cn) e surrogates (Cs).
///
/// Exceções explícitas dentro de L/S: caracteres classificados
/// como letra ou símbolo mas desenhados como branco — os hangul
/// fillers (U+115F, U+1160, U+3164, U+FFA0), o braille em branco
/// (U+2800) e os brancos hieroglíficos egípcios (U+13441,
/// U+13442: controles de formatação de quadrantes desenhados como
/// espaço em branco, F2d da auditoria da PR #141). Sem a exceção,
/// um texto só com eles passaria como "visível" sem mostrar nada.
fn is_visible_base_char(c: char) -> bool {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

    if matches!(
        c,
        '\u{115F}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{FFA0}' | '\u{13441}' | '\u{13442}'
    ) {
        return false;
    }
    matches!(
        c.general_category_group(),
        GeneralCategoryGroup::Letter
            | GeneralCategoryGroup::Number
            | GeneralCategoryGroup::Punctuation
            | GeneralCategoryGroup::Symbol
    )
}

/// `true` se o texto tem ao menos um caractere visível.
///
/// Texto vazio, só com whitespace, só com caracteres invisíveis ou
/// só com marcas combinantes sem base não tem conteúdo visível e
/// não pode valer como conteúdo, referência de origem ou motivo de
/// revogação. Caracteres invisíveis no meio de texto visível
/// continuam aceitos (ex.: o ZWJ de um emoji composto, marcas
/// direcionais em texto árabe/hebraico): a regra é sobre texto sem
/// nenhum caractere que renderize um glifo.
pub fn has_visible_content(text: &str) -> bool {
    text.chars().any(is_visible_base_char)
}

/// `true` se o caractere é formatação invisível: não renderiza
/// glifo próprio e só pode afetar (ou esconder) o texto ao redor.
///
/// A classificação reusa a mesma regra por categoria Unicode de
/// [`has_visible_content`]: é invisível o que não é caractere-base
/// visível (L, N, P, S — incluindo as exceções desenhadas como
/// branco, como U+13441/U+13442), não é whitespace e não é marca
/// combinante. Isso cobre a formatação (Cf: ZWSP, ZWNJ/ZWJ,
/// marcas direcionais, word-joiner, BOM, tags), controles (Cc),
/// uso privado (Co) e não atribuídos (Cn). Whitespace fica fora
/// porque quem chama trata separadores à parte (colapso/aparo), e
/// marcas combinantes (M) ficam fora porque carregam acentos e
/// sinais vocálicos legítimos sobre um caractere-base (ex.:
/// "e" + U+0301) — exceto as marcas sem qualquer efeito visual
/// conhecido (U+034F, U+17B4, U+17B5), que contam como
/// formatação invisível.
pub fn is_invisible_formatting_char(c: char) -> bool {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

    if matches!(c, '\u{034F}' | '\u{17B4}' | '\u{17B5}') {
        return true;
    }
    !is_visible_base_char(c)
        && !c.is_whitespace()
        && c.general_category_group() != GeneralCategoryGroup::Mark
}

/// Remove os caracteres de formatação invisíveis do texto,
/// preservando todo o conteúdo visível, os separadores e as
/// marcas combinantes legítimas.
///
/// Usado nas fronteiras em que invisíveis não têm uso legítimo e
/// só serviriam para esconder codificação ou evadir comparação:
/// a chave de deduplicação da extração e o conteúdo extraído do
/// modelo antes de validar/gravar (F-C/F-D da auditoria da PR
/// #149). O registro manual do proprietário não passa por esta
/// limpeza: texto visível com ZWJ ou marcas direcionais continua
/// aceito e gravado como digitado.
pub fn strip_invisible_formatting(text: &str) -> String {
    text.chars()
        .filter(|c| !is_invisible_formatting_char(*c))
        .collect()
}

/// Converte os valores textuais recebidos da camada de uso (IPC/UI)
/// em uma [`NewMemoryCandidate`] validada.
///
/// Função pura e testável sem Tauri: categoria e origem desconhecidas
/// são rejeitadas com mensagem clara em pt-BR, conteúdo e referência
/// de origem sem conteúdo visível (vazios, só com espaços ou só com
/// caracteres invisíveis) são rejeitados, e campos opcionais sem
/// conteúdo visível viram `None`. A validação de escopo, estado e
/// proveniência continua no repositório.
pub fn candidate_from_persisted<'a>(
    category: &str,
    content: &'a str,
    source_kind: &str,
    source_ref: &'a str,
    source_context: Option<&'a str>,
    supersedes_id: Option<&'a str>,
) -> Result<NewMemoryCandidate<'a>, String> {
    let category = MemoryCategory::from_persisted(category.trim()).ok_or_else(|| {
        "Categoria de memória desconhecida. Use preferência, procedimento, projeto, cliente, habilidade ou contexto."
            .to_string()
    })?;
    let source_kind = MemorySourceKind::from_persisted(source_kind.trim()).ok_or_else(|| {
        "Origem do aprendizado desconhecida. Informe uma origem válida para registrar a proveniência."
            .to_string()
    })?;
    if !has_visible_content(content) {
        return Err(
            "O conteúdo do aprendizado não pode ficar vazio nem conter apenas caracteres invisíveis."
                .to_string(),
        );
    }
    if !has_visible_content(source_ref) {
        return Err(
            "Informe a referência da origem do aprendizado (conversa, documento ou observação)."
                .to_string(),
        );
    }
    Ok(NewMemoryCandidate {
        category,
        content: content.trim(),
        source_kind,
        source_ref: source_ref.trim(),
        source_context: normalize_optional(source_context),
        supersedes_id: normalize_optional(supersedes_id),
    })
}

/// Garante que um registro do caminho do proprietário declare apenas
/// a origem do proprietário.
///
/// A proveniência só pode ser declarada por quem realmente a
/// produziu: o registro manual do proprietário não pode cunhar
/// origem de conversa, tarefa, sistema, importação ou do próprio
/// funcionário com referência arbitrária. Esses aprendizados terão
/// caminhos próprios de extração, com ator e referência reais. O
/// repositório genérico continua aceitando todas as origens para
/// esses caminhos futuros; a restrição é do caminho do proprietário.
pub fn ensure_owner_source_kind(source_kind: MemorySourceKind) -> Result<(), String> {
    if source_kind == MemorySourceKind::Owner {
        return Ok(());
    }
    Err(
        "O registro manual do proprietário só pode declarar a origem do proprietário. \
         Aprendizados de conversa, tarefa, sistema, importação ou do próprio funcionário \
         serão registrados pelos caminhos próprios de extração, com a referência real da origem."
            .to_string(),
    )
}

/// Variante de [`candidate_from_persisted`] para o caminho do
/// proprietário (IPC de registro manual): além das validações
/// genéricas, rejeita qualquer origem diferente da do proprietário
/// (ver [`ensure_owner_source_kind`]).
pub fn owner_candidate_from_persisted<'a>(
    category: &str,
    content: &'a str,
    source_kind: &str,
    source_ref: &'a str,
    source_context: Option<&'a str>,
    supersedes_id: Option<&'a str>,
) -> Result<NewMemoryCandidate<'a>, String> {
    let candidate = candidate_from_persisted(
        category,
        content,
        source_kind,
        source_ref,
        source_context,
        supersedes_id,
    )?;
    ensure_owner_source_kind(candidate.source_kind)?;
    Ok(candidate)
}

/// Normaliza um texto opcional vindo da camada de uso: vazio, só com
/// espaços ou só com caracteres invisíveis vira `None`; caso
/// contrário, devolve o texto aparado.
pub fn normalize_optional(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|text| has_visible_content(text))
}

/// Valida o motivo obrigatório de uma revogação de memória.
///
/// Função pura e testável sem Tauri: motivo sem conteúdo visível
/// (vazio, só com espaços ou só com caracteres invisíveis) é
/// rejeitado; caso contrário, devolve o motivo aparado.
pub fn validate_revocation_reason(reason: &str) -> Result<&str, String> {
    let reason = reason.trim();
    if !has_visible_content(reason) {
        return Err("Informe o motivo da revogação.".to_string());
    }
    Ok(reason)
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn candidate_from_persisted_accepts_known_values() {
        let candidate = candidate_from_persisted(
            "procedure",
            "  Enviar o relatório às segundas  ",
            "owner",
            " observacao:reuniao-semanal ",
            Some(" combinado com o cliente "),
            None,
        )
        .expect("valores conhecidos devem ser aceitos");
        assert_eq!(candidate.category, MemoryCategory::Procedure);
        assert_eq!(candidate.source_kind, MemorySourceKind::Owner);
        assert_eq!(candidate.content, "Enviar o relatório às segundas");
        assert_eq!(candidate.source_ref, "observacao:reuniao-semanal");
        assert_eq!(candidate.source_context, Some("combinado com o cliente"));
        assert_eq!(candidate.supersedes_id, None);
    }

    #[test]
    fn candidate_from_persisted_rejects_unknown_category_and_source() {
        let category_error =
            candidate_from_persisted("segredo", "conteúdo", "owner", "referência", None, None)
                .expect_err("categoria desconhecida deve ser rejeitada");
        assert!(category_error.contains("Categoria de memória desconhecida"));

        let source_error =
            candidate_from_persisted("context", "conteúdo", "telepatia", "referência", None, None)
                .expect_err("origem desconhecida deve ser rejeitada");
        assert!(source_error.contains("Origem do aprendizado desconhecida"));
    }

    #[test]
    fn candidate_from_persisted_rejects_empty_content_and_reference() {
        assert!(
            candidate_from_persisted("context", "   ", "owner", "referência", None, None).is_err()
        );
        assert!(
            candidate_from_persisted("context", "conteúdo", "owner", "  ", None, None).is_err()
        );
    }

    #[test]
    fn candidate_from_persisted_normalizes_optional_fields() {
        let candidate = candidate_from_persisted(
            "skill",
            "conteúdo",
            "chat",
            "chat-123",
            Some("   "),
            Some("  "),
        )
        .expect("opcionais vazios viram None");
        assert_eq!(candidate.source_context, None);
        assert_eq!(candidate.supersedes_id, None);

        let correction = candidate_from_persisted(
            "skill",
            "conteúdo corrigido",
            "owner",
            "observacao:correcao",
            None,
            Some("memoria-v1"),
        )
        .expect("correção válida");
        assert_eq!(correction.supersedes_id, Some("memoria-v1"));
    }

    #[test]
    fn revocation_reason_must_not_be_empty() {
        assert!(validate_revocation_reason("").is_err());
        assert!(validate_revocation_reason("   ").is_err());
        assert_eq!(
            validate_revocation_reason("  procedimento mudou  ").expect("motivo válido"),
            "procedimento mudou"
        );
    }

    #[test]
    fn invisible_only_text_is_rejected_everywhere() {
        // ZWSP, ZWJ + word-joiner e BOM não são whitespace: sem a
        // validação de conteúdo visível, passariam como texto válido.
        for invisible in [
            "\u{200B}\u{200B}",
            "\u{200D}\u{2060}",
            "\u{FEFF}",
            "\u{00AD}",
        ] {
            assert!(
                candidate_from_persisted("context", invisible, "owner", "referência", None, None)
                    .is_err(),
                "conteúdo só invisível deve ser rejeitado: {invisible:?}"
            );
            assert!(
                candidate_from_persisted("context", "conteúdo", "owner", invisible, None, None)
                    .is_err(),
                "referência só invisível deve ser rejeitada: {invisible:?}"
            );
            assert!(
                validate_revocation_reason(invisible).is_err(),
                "motivo só invisível deve ser rejeitado: {invisible:?}"
            );
        }
        // Opcionais só invisíveis viram None, como os vazios.
        let candidate = candidate_from_persisted(
            "skill",
            "conteúdo",
            "owner",
            "referência",
            Some("\u{200B}"),
            Some("\u{FEFF}"),
        )
        .expect("opcionais só invisíveis viram None");
        assert_eq!(candidate.source_context, None);
        assert_eq!(candidate.supersedes_id, None);
    }

    #[test]
    fn invisible_chars_inside_visible_text_are_accepted() {
        // A regra é sobre texto sem nenhum caractere visível: ZWJ
        // legítimo (emoji composto, palavra composta) continua aceito.
        let candidate = candidate_from_persisted(
            "context",
            "A funcionária usa 👩\u{200D}💻 no suporte",
            "owner",
            "observacao:\u{200B}reuniao",
            None,
            None,
        )
        .expect("texto visível com ZWJ no meio deve ser aceito");
        assert!(candidate.content.contains('\u{200D}'));
        assert_eq!(
            validate_revocation_reason("motivo\u{200D}registrado").expect("motivo visível"),
            "motivo\u{200D}registrado"
        );
        assert!(has_visible_content(" \u{200B}texto\u{200B} "));
        assert!(!has_visible_content(" \u{200B}\u{FEFF} "));
    }

    #[test]
    fn invisible_beyond_format_list_is_rejected_everywhere() {
        // F2b (reauditoria da PR #141): a regra é por categoria
        // Unicode, não por lista de proibidos. Caracteres invisíveis
        // fora da antiga enumeração — outros Cf, variation
        // selectors, tags, marcas combinantes sem base e "brancos"
        // classificados como letra/símbolo — não valem como texto.
        for invisible in [
            "\u{061C}",  // Cf: marca direcional árabe
            "\u{180E}",  // Cf: separador vocálico mongol
            "\u{206A}",  // Cf: operador invisível
            "\u{206F}",  // Cf: forma nominal (deprecated)
            "\u{FFF9}",  // Cf: âncora de anotação interlinear
            "\u{E0001}", // Cf: tag de idioma
            "\u{E0020}", // Cf: tag espaço
            "\u{FE0F}",  // Mn: variation selector (emoji)
            "\u{FE00}",  // Mn: variation selector
            "\u{E0100}", // Mn: variation selector suplementar
            "\u{0301}",  // Mn: acento combinante sem base
            "\u{034F}",  // Mn: combining grapheme joiner
            "\u{17B4}",  // Mn: vogal khmer inerente
            "\u{093E}",  // Mc: sinal vocálico sem base
            "\u{2800}",  // So: braille em branco
            "\u{115F}",  // Lo: hangul filler inicial
            "\u{1160}",  // Lo: hangul filler medial
            "\u{3164}",  // Lo: hangul filler
            "\u{FFA0}",  // Lo: hangul filler halfwidth
            "\u{13441}", // branco hieroglífico egípcio (F2d)
            "\u{13442}", // branco hieroglífico egípcio (F2d)
            "\u{13441}\u{13442}",
            "\u{00A0}", // Zs: NBSP
            // Mistura só de invisíveis de classes diferentes.
            "\u{061C}\u{FE0F}\u{2800}\u{0301}\u{200B}",
        ] {
            assert!(
                !has_visible_content(invisible),
                "texto só invisível não tem conteúdo visível: {invisible:?}"
            );
            assert!(
                candidate_from_persisted("context", invisible, "owner", "referência", None, None)
                    .is_err(),
                "conteúdo só invisível deve ser rejeitado: {invisible:?}"
            );
            assert!(
                candidate_from_persisted("context", "conteúdo", "owner", invisible, None, None)
                    .is_err(),
                "referência só invisível deve ser rejeitada: {invisible:?}"
            );
            assert!(
                validate_revocation_reason(invisible).is_err(),
                "motivo só invisível deve ser rejeitado: {invisible:?}"
            );
            assert_eq!(
                normalize_optional(Some(invisible)),
                None,
                "opcional só invisível vira None: {invisible:?}"
            );
        }
    }

    #[test]
    fn visible_text_with_marks_and_zwj_is_accepted() {
        // A regra por categoria não pode rejeitar texto legítimo:
        // emoji composto com ZWJ, combinante com base, pontuação
        // sozinha, português acentuado, CJK e marcas direcionais no
        // meio de texto visível continuam aceitos.
        for visible in [
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", // família (ZWJ)
            "e\u{0301}",                                   // combinante com base
            "\u{0915}\u{093E}",                            // Mc com base (devanágari)
            "—",
            "...",
            "Relatório às segundas, com acentuação",
            "会議の記録",
            "\u{13000}",             // hieróglifo egípcio visível (contraste do F2d)
            "مرحبا\u{200F} بالعالم", // árabe com RLM no meio
            "שלום\u{200F} עולם",     // hebraico com RLM no meio
        ] {
            assert!(
                has_visible_content(visible),
                "texto visível deve ser aceito: {visible:?}"
            );
            assert!(
                candidate_from_persisted("context", visible, "owner", "referência", None, None)
                    .is_ok(),
                "conteúdo visível deve ser aceito: {visible:?}"
            );
            assert!(
                validate_revocation_reason(visible).is_ok(),
                "motivo visível deve ser aceito: {visible:?}"
            );
        }
    }

    #[test]
    fn strip_invisible_formatting_removes_only_invisible_formatting() {
        // F-C/F-D (auditoria da PR #149): a limpeza remove a
        // formatação invisível colada no texto — ZWSP, branco
        // hieroglífico, word-joiner, BOM, marca direcional — sem
        // tocar no conteúdo visível, nos separadores nem nos
        // acentos combinantes legítimos.
        for invisible in [
            '\u{200B}',  // ZWSP
            '\u{13441}', // branco hieroglífico (F2d)
            '\u{13442}',
            '\u{2060}', // word-joiner
            '\u{FEFF}', // BOM
            '\u{200E}', // marca direcional
            '\u{034F}', // combining grapheme joiner (sem efeito visual)
            '\u{2800}', // braille em branco
        ] {
            assert!(
                is_invisible_formatting_char(invisible),
                "deve ser formatação invisível: {invisible:?}"
            );
        }
        assert_eq!(
            strip_invisible_formatting("O cliente prefere segundas\u{200B}"),
            "O cliente prefere segundas"
        );
        assert_eq!(strip_invisible_formatting("segun\u{13441}das"), "segundas");
        assert_eq!(strip_invisible_formatting("relato\u{2060}rio"), "relatorio");
        // Texto visível, separadores e combinantes com base ficam.
        assert_eq!(
            strip_invisible_formatting("Relatório às segundas"),
            "Relatório às segundas"
        );
        assert_eq!(strip_invisible_formatting("e\u{0301}"), "e\u{0301}");
        assert_eq!(
            strip_invisible_formatting("a\u{00A0}b"),
            "a\u{00A0}b",
            "NBSP é separador, não formatação: quem chama colapsa"
        );
        // Só invisíveis: nada resta (a fronteira rejeita depois).
        let only_invisible = strip_invisible_formatting("\u{200B}\u{FEFF}\u{13441}");
        assert!(only_invisible.is_empty());
        assert!(!has_visible_content(&only_invisible));
        // Caso da sonda P13: 1 visível + 1.999 ZWSP vira só o visível.
        let p13 = format!("x{}", "\u{200B}".repeat(1_999));
        assert_eq!(strip_invisible_formatting(&p13), "x");
    }

    #[test]
    fn owner_path_rejects_forged_source_kinds() {
        for forged in ["employee", "chat", "task", "system", "import"] {
            let error = owner_candidate_from_persisted(
                "procedure",
                "conteúdo",
                forged,
                "referência-inventada",
                None,
                None,
            )
            .expect_err("caminho do proprietário não pode cunhar outra origem");
            assert!(
                error.contains("só pode declarar a origem do proprietário"),
                "mensagem deve explicar a restrição: {error}"
            );
        }
        let candidate = owner_candidate_from_persisted(
            "procedure",
            "conteúdo",
            "owner",
            "observacao:reuniao",
            None,
            None,
        )
        .expect("origem do proprietário deve ser aceita");
        assert_eq!(candidate.source_kind, MemorySourceKind::Owner);

        // A conversão genérica continua aceitando as outras origens
        // para os caminhos futuros de extração.
        assert!(
            candidate_from_persisted("procedure", "conteúdo", "chat", "chat-123", None, None)
                .is_ok()
        );
        assert!(ensure_owner_source_kind(MemorySourceKind::Owner).is_ok());
        assert!(ensure_owner_source_kind(MemorySourceKind::Chat).is_err());
    }
}
