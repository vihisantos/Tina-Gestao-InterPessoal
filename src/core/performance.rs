//! Domínio e validação pura das avaliações profissionais
//! (issue #60, migration 030; separação core/infra da issue #156).
//!
//! Este módulo é o dono dos tipos de domínio das avaliações
//! (resultados, avaliadores, estados, vereditos, tipos de evidência,
//! avaliação/critério/evidência, parâmetros de registro e métricas)
//! e das validações puras: converte os valores textuais recebidos da
//! camada de uso (IPC/UI) em entradas validadas e aparadas, sem
//! depender de Tauri nem da infra — resultados, vereditos e tipos de
//! evidência desconhecidos, datas fora do formato ISO ou
//! inexistentes no calendário e textos sem conteúdo visível (vazios,
//! só com espaços ou só com caracteres invisíveis) são rejeitados
//! com mensagens claras em pt-BR. A persistência, a validação de
//! escopo, estado e lastro continuam no repositório
//! (`src/infra/performance.rs`), que reexporta estes tipos.
//!
//! **Proveniência não forjável:** nenhum pedido desta camada carrega
//! tipo ou identidade do avaliador. O caminho do proprietário grava
//! sempre `ReviewerType::Owner` com o `owner_uuid` da configuração.
//! Rascunhos da Tina Central têm caminho próprio supervisionado
//! (fontes vivas + NVIDIA NIM, em `src/infra/performance_draft.rs`),
//! com ator e referências reais — nunca declarados pela UI.
//! Rascunhos de superior direto virão com a supervisão.

use crate::core::memory::{has_visible_content, is_visible_base_char};
use crate::core::prontuario::OriginStatus;
use crate::error::{Result as TinaResult, TinaError};

/// Identidade estável da Tina Central como avaliadora de rascunhos
/// gerados a partir das fontes vivas de evidência (issue #60). É a
/// coordenadora da instalação, nunca acima do proprietário: o
/// rascunho só vira registro com a revisão do proprietário.
pub(crate) const TINA_CENTRAL_REVIEWER_ID: &str = "tina-central";

/// Resultado profissional avaliado em um período.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewOutcome {
    /// Entrega concluída com sucesso.
    Success,
    /// Falha atribuível à execução.
    Failure,
    /// Retrabalho necessário após a entrega.
    Rework,
    /// Recusa legítima (não é falha): pedido fora de escopo, inseguro ou
    /// incompatível com as regras vigentes.
    LegitimateRefusal,
    /// Período com resultados distintos combinados.
    Mixed,
}

impl ReviewOutcome {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Rework => "rework",
            Self::LegitimateRefusal => "legitimate_refusal",
            Self::Mixed => "mixed",
        }
    }

    /// Converte o valor persistido; valores desconhecidos são erro de dados.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value {
            "success" => Ok(Self::Success),
            "failure" => Ok(Self::Failure),
            "rework" => Ok(Self::Rework),
            "legitimate_refusal" => Ok(Self::LegitimateRefusal),
            "mixed" => Ok(Self::Mixed),
            other => Err(TinaError::Validation(format!(
                "resultado de avaliação desconhecido: {other}"
            ))),
        }
    }
}

/// Origem/autoria de uma avaliação.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewerType {
    /// Proprietário da instalação.
    Owner,
    /// Tina Central, como coordenadora (nunca acima do proprietário).
    TinaCentral,
    /// Superior direto do funcionário.
    Supervisor,
}

impl ReviewerType {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::TinaCentral => "tina_central",
            Self::Supervisor => "supervisor",
        }
    }

    /// Converte o valor persistido; valores desconhecidos são erro de dados.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value {
            "owner" => Ok(Self::Owner),
            "tina_central" => Ok(Self::TinaCentral),
            "supervisor" => Ok(Self::Supervisor),
            other => Err(TinaError::Validation(format!(
                "tipo de avaliador desconhecido: {other}"
            ))),
        }
    }
}

/// Estado do ciclo de vida de uma avaliação.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    /// Rascunho editável, ainda sem revisão do proprietário.
    Draft,
    /// Concluída e imutável, com revisão do proprietário registrada.
    Completed,
    /// Substituída por uma nova versão; conteúdo preservado para auditoria.
    Superseded,
}

impl ReviewStatus {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Completed => "completed",
            Self::Superseded => "superseded",
        }
    }

    /// Converte o valor persistido; valores desconhecidos são erro de dados.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value {
            "draft" => Ok(Self::Draft),
            "completed" => Ok(Self::Completed),
            "superseded" => Ok(Self::Superseded),
            other => Err(TinaError::Validation(format!(
                "estado de avaliação desconhecido: {other}"
            ))),
        }
    }
}

/// Veredito estruturado de um critério avaliado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CriterionVerdict {
    /// Critério atendido.
    Met,
    /// Critério parcialmente atendido.
    PartiallyMet,
    /// Critério não atendido.
    NotMet,
    /// Critério não se aplica ao período.
    NotApplicable,
}

impl CriterionVerdict {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Met => "met",
            Self::PartiallyMet => "partially_met",
            Self::NotMet => "not_met",
            Self::NotApplicable => "not_applicable",
        }
    }

    /// Converte o valor persistido; valores desconhecidos são erro de dados.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value {
            "met" => Ok(Self::Met),
            "partially_met" => Ok(Self::PartiallyMet),
            "not_met" => Ok(Self::NotMet),
            "not_applicable" => Ok(Self::NotApplicable),
            other => Err(TinaError::Validation(format!(
                "veredito de critério desconhecido: {other}"
            ))),
        }
    }
}

/// Tipo de fonte referenciada por uma evidência.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    /// Tarefa executada pelo funcionário.
    Task,
    /// Delegação registrada.
    Delegation,
    /// Evento organizacional/auditoria.
    Event,
    /// Registro do prontuário profissional (migrations 028/036).
    ProntuarioRecord,
    /// Conversa registrada.
    Chat,
    /// Outra fonte referenciável por ID.
    Other,
}

impl EvidenceKind {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Delegation => "delegation",
            Self::Event => "event",
            Self::ProntuarioRecord => "prontuario_record",
            Self::Chat => "chat",
            Self::Other => "other",
        }
    }

    /// Converte o valor persistido; valores desconhecidos são erro de dados.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value {
            "task" => Ok(Self::Task),
            "delegation" => Ok(Self::Delegation),
            "event" => Ok(Self::Event),
            "prontuario_record" => Ok(Self::ProntuarioRecord),
            "chat" => Ok(Self::Chat),
            "other" => Ok(Self::Other),
            other => Err(TinaError::Validation(format!(
                "tipo de evidência desconhecido: {other}"
            ))),
        }
    }
}

/// Dados de uma avaliação profissional.
///
/// O payload IPC carrega só o que a tela usa (M3 da auditoria da
/// PR #142, padrão F6 da memória): identificadores internos de
/// escopo e de proveniência (`installation_id`, `company_id`,
/// `employee_id`, `reviewer_id`, `owner_reviewer_id`,
/// `supersedes_id`, `completed_at`) não são serializados. A tela
/// mostra "substitui a versão N" a partir de `supersedes_version`,
/// calculado no backend, sem receber o id da versão anterior.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceReview {
    /// Identidade da avaliação.
    pub id: String,
    /// Instalação à qual a avaliação pertence. Identificador interno
    /// de escopo: não é exposto à camada de uso.
    #[serde(skip_serializing)]
    pub installation_id: String,
    /// Empresa do funcionário no momento do registro. Interno: a
    /// tela já sabe o funcionário selecionado.
    #[serde(skip_serializing)]
    pub company_id: String,
    /// Matrícula permanente do funcionário avaliado. Interno: a
    /// tela já sabe o funcionário selecionado.
    #[serde(skip_serializing)]
    pub employee_id: String,
    /// Início do período avaliado (ISO 8601).
    pub period_start: String,
    /// Fim do período avaliado (ISO 8601).
    pub period_end: String,
    /// Tipo do avaliador.
    #[serde(serialize_with = "serialize_reviewer_type")]
    pub reviewer_type: ReviewerType,
    /// Identidade do avaliador (proprietário, Tina Central ou
    /// superior). Interno: a tela exibe o tipo, não a identidade.
    #[serde(skip_serializing)]
    pub reviewer_id: String,
    /// Resultado profissional do período.
    #[serde(serialize_with = "serialize_outcome")]
    pub outcome: ReviewOutcome,
    /// Síntese contextualizada da avaliação.
    pub summary: String,
    /// Estado do ciclo de vida.
    #[serde(serialize_with = "serialize_status")]
    pub status: ReviewStatus,
    /// Versão na cadeia de supersessão (1 = avaliação original).
    pub version: i64,
    /// Avaliação substituída por esta, quando houver. Interno: a
    /// tela usa `supersedes_version`.
    #[serde(skip_serializing)]
    pub supersedes_id: Option<String>,
    /// Versão da avaliação substituída por esta, quando houver.
    pub supersedes_version: Option<i64>,
    /// Justificativa da supersessão, quando houver.
    pub supersession_reason: Option<String>,
    /// Proprietário que revisou e concluiu a avaliação. Interno: a
    /// tela exibe o momento da revisão, não a identidade.
    #[serde(skip_serializing)]
    pub owner_reviewer_id: Option<String>,
    /// Momento da revisão do proprietário.
    pub owner_reviewed_at: Option<String>,
    /// Momento da criação do registro.
    pub created_at: String,
    /// Momento da conclusão, quando concluída. Interno: a tela usa
    /// o momento da revisão do proprietário.
    #[serde(skip_serializing)]
    pub completed_at: Option<String>,
}

/// Critério estruturado de uma avaliação. O payload IPC não carrega
/// o id da avaliação nem o carimbo de criação, que a tela não usa
/// (M3 da auditoria da PR #142).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCriterion {
    /// Identidade do critério.
    pub id: String,
    /// Avaliação à qual o critério pertence. Interno.
    #[serde(skip_serializing)]
    pub review_id: String,
    /// Chave estável do critério (ex.: `qualidade_entrega`).
    pub criterion_key: String,
    /// Veredito do critério.
    #[serde(serialize_with = "serialize_verdict")]
    pub verdict: CriterionVerdict,
    /// Justificativa do veredito.
    pub justification: String,
    /// Momento da criação do registro. Interno.
    #[serde(skip_serializing)]
    pub created_at: String,
}

/// Evidência referenciada por uma avaliação. O payload IPC não
/// carrega o id da avaliação nem o carimbo de criação, que a tela
/// não usa (M3 da auditoria da PR #142).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEvidence {
    /// Identidade da evidência.
    pub id: String,
    /// Avaliação à qual a evidência pertence. Interno.
    #[serde(skip_serializing)]
    pub review_id: String,
    /// Tipo da fonte referenciada.
    #[serde(serialize_with = "serialize_evidence_kind")]
    pub evidence_kind: EvidenceKind,
    /// Referência (ID) do registro na fonte.
    pub evidence_ref: String,
    /// Descrição do que a evidência comprova.
    pub description: String,
    /// Momento do fato evidenciado, quando conhecido.
    pub occurred_at: Option<String>,
    /// Momento da criação do registro. Interno.
    #[serde(skip_serializing)]
    pub created_at: String,
}

/// Parâmetros para registrar um rascunho de avaliação.
#[derive(Debug, Clone)]
pub struct NewPerformanceReview<'a> {
    /// Instalação à qual a avaliação pertence.
    pub installation_id: &'a str,
    /// Empresa do funcionário.
    pub company_id: &'a str,
    /// Matrícula permanente do funcionário avaliado.
    pub employee_id: &'a str,
    /// Início do período avaliado (ISO 8601).
    pub period_start: &'a str,
    /// Fim do período avaliado (ISO 8601).
    pub period_end: &'a str,
    /// Tipo do avaliador.
    pub reviewer_type: ReviewerType,
    /// Identidade do avaliador.
    pub reviewer_id: &'a str,
    /// Resultado profissional do período.
    pub outcome: ReviewOutcome,
    /// Síntese contextualizada da avaliação.
    pub summary: &'a str,
}

/// Parâmetros de um critério a registrar em um rascunho.
#[derive(Debug, Clone)]
pub struct NewReviewCriterion<'a> {
    /// Chave estável do critério.
    pub criterion_key: &'a str,
    /// Veredito do critério.
    pub verdict: CriterionVerdict,
    /// Justificativa do veredito.
    pub justification: &'a str,
}

/// Parâmetros de uma evidência a registrar em um rascunho.
#[derive(Debug, Clone)]
pub struct NewReviewEvidence<'a> {
    /// Tipo da fonte referenciada.
    pub evidence_kind: EvidenceKind,
    /// Referência (ID) do registro na fonte.
    pub evidence_ref: &'a str,
    /// Descrição do que a evidência comprova.
    pub description: &'a str,
    /// Momento do fato evidenciado, quando conhecido.
    pub occurred_at: Option<&'a str>,
}

/// Contagem verificável de resultados concluídos de um funcionário.
///
/// Derivada apenas de avaliações concluídas (lastreadas em evidências);
/// rascunhos e avaliações supersedidas não entram na contagem.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutcomeCounts {
    /// Avaliações concluídas com sucesso.
    pub success: i64,
    /// Avaliações concluídas com falha.
    pub failure: i64,
    /// Avaliações concluídas com retrabalho.
    pub rework: i64,
    /// Avaliações concluídas com recusa legítima (não é falha).
    pub legitimate_refusal: i64,
    /// Avaliações concluídas com resultado misto.
    pub mixed: i64,
}

impl OutcomeCounts {
    /// Soma uma contagem de avaliações concluídas com o resultado
    /// dado. Recusa legítima soma só no seu campo: nunca entra em
    /// falha.
    pub(crate) fn add(&mut self, outcome: ReviewOutcome, count: i64) {
        match outcome {
            ReviewOutcome::Success => self.success += count,
            ReviewOutcome::Failure => self.failure += count,
            ReviewOutcome::Rework => self.rework += count,
            ReviewOutcome::LegitimateRefusal => self.legitimate_refusal += count,
            ReviewOutcome::Mixed => self.mixed += count,
        }
    }

    /// Total de avaliações concluídas contadas.
    pub(crate) fn total(&self) -> i64 {
        self.success + self.failure + self.rework + self.legitimate_refusal + self.mixed
    }
}

/// Métricas de avaliação de um funcionário para o Comando Central:
/// contagens verificáveis derivadas só dos registros reais (sem nota
/// inventada). O payload carrega nome e empresa para exibição; ids
/// internos de escopo não vão ao IPC (M3).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmployeePerformanceMetrics {
    /// Nome do funcionário.
    pub employee_name: String,
    /// Empresa atual do funcionário.
    pub company_name: String,
    /// Avaliações vigentes (concluídas) do funcionário.
    pub current_reviews: i64,
    /// Rascunhos aguardando a revisão do proprietário.
    pub drafts_pending: i64,
    /// Rascunhos da Tina Central aguardando revisão, incluídos em
    /// `drafts_pending`.
    pub tina_central_drafts_pending: i64,
    /// Resultados das avaliações vigentes, com recusa legítima
    /// separada de falha.
    pub outcomes: OutcomeCounts,
}

/// Métricas agregadas de avaliação da instalação para o Comando
/// Central (issue #60): totais verificáveis e o detalhe por
/// funcionário com alguma avaliação registrada.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceCentralMetrics {
    /// Avaliações vigentes (concluídas) na instalação.
    pub current_reviews: i64,
    /// Rascunhos aguardando a revisão do proprietário.
    pub drafts_pending: i64,
    /// Rascunhos da Tina Central aguardando revisão, incluídos em
    /// `drafts_pending`.
    pub tina_central_drafts_pending: i64,
    /// Funcionários com ao menos uma avaliação vigente.
    pub employees_with_current_reviews: i64,
    /// Resultados das avaliações vigentes da instalação, com recusa
    /// legítima separada de falha.
    pub outcomes: OutcomeCounts,
    /// Detalhe por funcionário, em ordem alfabética.
    pub employees: Vec<EmployeePerformanceMetrics>,
}

fn serialize_outcome<S>(
    value: &ReviewOutcome,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

fn serialize_reviewer_type<S>(
    value: &ReviewerType,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

fn serialize_status<S>(value: &ReviewStatus, serializer: S) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

fn serialize_verdict<S>(
    value: &CriterionVerdict,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

fn serialize_evidence_kind<S>(
    value: &EvidenceKind,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

/// Detalhe completo de uma avaliação para a camada de uso: a
/// avaliação com seus critérios estruturados e evidências
/// referenciadas.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceReviewDetail {
    /// Avaliação (rascunho, vigente ou substituída).
    pub review: PerformanceReview,
    /// Critérios estruturados da avaliação.
    pub criteria: Vec<ReviewCriterion>,
    /// Evidências referenciadas da avaliação.
    pub evidence: Vec<ReviewEvidence>,
}

/// Rascunho de avaliação validado a partir dos valores textuais do
/// IPC. Valores devolvidos aparados; datas no formato `AAAA-MM-DD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedReviewDraft {
    /// Início do período avaliado (`AAAA-MM-DD`).
    pub period_start: String,
    /// Fim do período avaliado (`AAAA-MM-DD`, não anterior ao início).
    pub period_end: String,
    /// Resultado profissional do período.
    pub outcome: ReviewOutcome,
    /// Síntese contextualizada, com conteúdo visível.
    pub summary: String,
}

/// Critério estruturado validado a partir dos valores textuais do IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCriterion {
    /// Chave estável do critério (sem espaços nem caracteres
    /// invisíveis).
    pub criterion_key: String,
    /// Veredito do critério.
    pub verdict: CriterionVerdict,
    /// Justificativa do veredito, com conteúdo visível.
    pub justification: String,
}

/// Evidência referenciada validada a partir dos valores textuais do
/// IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedEvidence {
    /// Tipo da fonte referenciada.
    pub evidence_kind: EvidenceKind,
    /// Referência (ID) do registro na fonte, com conteúdo visível.
    pub evidence_ref: String,
    /// Descrição do que a evidência comprova, com conteúdo visível.
    pub description: String,
    /// Data do fato evidenciado (`AAAA-MM-DD` ou datetime ISO com
    /// `T`), quando informada.
    pub occurred_at: Option<String>,
}

/// Valida uma data ISO no formato `AAAA-MM-DD` com data real de
/// calendário e devolve o valor aparado.
///
/// Rejeita textos livres ("ontem"), datas inexistentes
/// ("2026-13-40", "2026-02-30") e datetimes com hora: período de
/// avaliação é sempre uma data simples.
pub fn validate_iso_date(value: &str) -> Result<&str, String> {
    let value = value.trim();
    if !is_real_iso_date(value) {
        return Err(
            "Informe uma data válida no formato AAAA-MM-DD (por exemplo, 2026-11-30).".to_string(),
        );
    }
    Ok(value)
}

/// Valida uma data ISO simples (`AAAA-MM-DD`) ou um datetime ISO com
/// `T` (`AAAA-MM-DDTHH:MM[:SS[.fração]][Z|±HH:MM]`) e devolve o
/// valor aparado.
pub fn validate_iso_date_or_datetime(value: &str) -> Result<&str, String> {
    let value = value.trim();
    if is_real_iso_date(value) || is_real_iso_datetime(value) {
        return Ok(value);
    }
    Err("Informe uma data válida no formato AAAA-MM-DD (por exemplo, 2026-11-30).".to_string())
}

/// `true` se o valor é exatamente `AAAA-MM-DD` com data real de
/// calendário (mês 1–12, dia válido para o mês, anos bissextos
/// incluídos).
fn is_real_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> { value[range].parse().ok() };
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= days_in_month
}

/// `true` se o valor é um datetime ISO com `T`: data real, hora
/// `HH:MM` válida, segundos/fração opcionais e fuso opcional (`Z` ou
/// `±HH:MM`).
fn is_real_iso_datetime(value: &str) -> bool {
    let Some((date, time)) = value.split_once('T') else {
        return false;
    };
    if !is_real_iso_date(date) {
        return false;
    }
    let time = time.strip_suffix('Z').unwrap_or(time);
    // Fuso explícito ±HH:MM no fim (o sinal não pode ser o da data,
    // já separada pelo `T`).
    let time = match time.rfind(['+', '-']) {
        Some(index) if index > 0 => {
            let offset = &time[index + 1..];
            let offset_ok = offset.len() == 5
                && offset.as_bytes()[2] == b':'
                && offset[..2].parse::<u32>().is_ok_and(|hours| hours <= 23)
                && offset[3..]
                    .parse::<u32>()
                    .is_ok_and(|minutes| minutes <= 59);
            if !offset_ok {
                return false;
            }
            &time[..index]
        }
        _ => time,
    };
    let (time, fraction_ok) = match time.split_once('.') {
        Some((before, fraction)) => (
            before,
            !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit()),
        ),
        None => (time, true),
    };
    if !fraction_ok {
        return false;
    }
    let parts: Vec<&str> = time.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return false;
    }
    let valid_part = |part: &str, max: u32| -> bool {
        part.len() == 2
            && part.bytes().all(|byte| byte.is_ascii_digit())
            && part.parse::<u32>().is_ok_and(|number| number <= max)
    };
    valid_part(parts[0], 23)
        && valid_part(parts[1], 59)
        && (parts.len() == 2 || valid_part(parts[2], 59))
}

/// Valida a chave estável de um critério e devolve o valor aparado.
///
/// A chave é um identificador estável (ex.: `qualidade_entrega`):
/// precisa ter conteúdo visível e não pode conter espaços, quebras,
/// controles nem caracteres invisíveis — nem nas bordas (aparadas)
/// nem no meio. Marcas combinantes só valem sobre um caractere-base
/// (ex.: "ação" decomposto continua aceito; uma marca solta, não).
pub fn validate_criterion_key(key: &str) -> Result<&str, String> {
    validate_stable_identifier(
        key,
        "Informe a chave do critério.",
        "A chave do critério deve ser um identificador estável, sem espaços nem caracteres invisíveis (por exemplo, qualidade_entrega).",
    )
}

/// Valida a identidade de um avaliador (`reviewer_id` /
/// `owner_reviewer_id`) com o mesmo padrão da chave de critério: um
/// identificador estável, sem whitespace nem caracteres invisíveis
/// internos. Um identificador só com caracteres invisíveis não é
/// identidade (M2 da auditoria da PR #142) — antes, o repositório
/// rejeitava apenas o vazio após o corte.
pub fn validate_reviewer_id(reviewer_id: &str) -> Result<&str, String> {
    validate_stable_identifier(
        reviewer_id,
        "Informe a identidade do avaliador.",
        "A identidade do avaliador deve ser um identificador estável, sem espaços nem caracteres invisíveis.",
    )
}

/// Identificador estável: aparado, com ao menos um caractere base
/// visível e nenhum whitespace, formatação invisível ou controle no
/// meio. Marcas combinantes só são aceitas após uma base (acentos
/// legítimos). É a regra compartilhada da chave de critério e da
/// identidade do avaliador.
fn validate_stable_identifier<'a>(
    value: &'a str,
    empty_message: &str,
    invalid_message: &str,
) -> Result<&'a str, String> {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

    let value = value.trim();
    let mut has_base = false;
    for character in value.chars() {
        // Mesma classificação de caractere-base de
        // `has_visible_content` (inclui as exceções desenhadas como
        // branco, como U+13441/U+13442): reutilizada, não duplicada,
        // para as duas regras nunca divergirem.
        let is_base = is_visible_base_char(character);
        if is_base {
            has_base = true;
            continue;
        }
        if has_base && character.general_category_group() == GeneralCategoryGroup::Mark {
            continue;
        }
        return Err(invalid_message.to_string());
    }
    if !has_base {
        return Err(empty_message.to_string());
    }
    Ok(value)
}

/// Valida o motivo obrigatório de uma supersessão (correção de uma
/// avaliação concluída) e devolve o valor aparado.
///
/// Motivo sem conteúdo visível (vazio, só com espaços ou só com
/// caracteres invisíveis) é rejeitado.
pub fn validate_supersession_reason(reason: &str) -> Result<&str, String> {
    let reason = reason.trim();
    if !has_visible_content(reason) {
        return Err(
            "Informe o motivo da correção: por que a nova versão substitui a avaliação atual?"
                .to_string(),
        );
    }
    Ok(reason)
}

/// Converte os valores textuais do IPC em um rascunho de avaliação
/// validado.
///
/// Função pura e testável sem Tauri: resultado desconhecido, datas
/// inválidas, período invertido e síntese sem conteúdo visível são
/// rejeitados com mensagem clara em pt-BR. O pedido não carrega
/// avaliador: a proveniência é gravada pelo caminho do proprietário.
pub fn review_draft_from_persisted(
    period_start: &str,
    period_end: &str,
    outcome: &str,
    summary: &str,
) -> Result<ValidatedReviewDraft, String> {
    let outcome = ReviewOutcome::from_str(outcome.trim()).map_err(|_| {
        "Resultado de avaliação desconhecido. Use sucesso, falha, retrabalho, recusa legítima ou misto."
            .to_string()
    })?;
    let period_start = validate_iso_date(period_start).map_err(|_| {
        "Informe a data inicial do período avaliado no formato AAAA-MM-DD.".to_string()
    })?;
    let period_end = validate_iso_date(period_end).map_err(|_| {
        "Informe a data final do período avaliado no formato AAAA-MM-DD.".to_string()
    })?;
    if period_end < period_start {
        return Err(
            "O período avaliado termina antes de começar. Confira as datas inicial e final."
                .to_string(),
        );
    }
    if !has_visible_content(summary) {
        return Err(
            "A síntese da avaliação não pode ficar vazia nem conter apenas caracteres invisíveis."
                .to_string(),
        );
    }
    Ok(ValidatedReviewDraft {
        period_start: period_start.to_string(),
        period_end: period_end.to_string(),
        outcome,
        summary: summary.trim().to_string(),
    })
}

/// Converte os valores textuais do IPC em um critério estruturado
/// validado.
///
/// Veredito desconhecido, chave instável (com espaços ou caracteres
/// invisíveis) e justificativa sem conteúdo visível são rejeitados.
pub fn criterion_from_persisted(
    criterion_key: &str,
    verdict: &str,
    justification: &str,
) -> Result<ValidatedCriterion, String> {
    let verdict = CriterionVerdict::from_str(verdict.trim()).map_err(|_| {
        "Veredito de critério desconhecido. Use atendido, parcialmente atendido, não atendido ou não se aplica."
            .to_string()
    })?;
    let criterion_key = validate_criterion_key(criterion_key)?;
    if !has_visible_content(justification) {
        return Err(
            "A justificativa do critério não pode ficar vazia nem conter apenas caracteres invisíveis."
                .to_string(),
        );
    }
    Ok(ValidatedCriterion {
        criterion_key: criterion_key.to_string(),
        verdict,
        justification: justification.trim().to_string(),
    })
}

/// Converte os valores textuais do IPC em uma evidência referenciada
/// validada.
///
/// Tipo de evidência desconhecido, referência ou descrição sem
/// conteúdo visível e data do fato inválida são rejeitados. Data
/// vazia ou só com caracteres invisíveis vira `None`.
pub fn evidence_from_persisted(
    evidence_kind: &str,
    evidence_ref: &str,
    description: &str,
    occurred_at: Option<&str>,
) -> Result<ValidatedEvidence, String> {
    let evidence_kind = EvidenceKind::from_str(evidence_kind.trim()).map_err(|_| {
        "Tipo de evidência desconhecido. Use tarefa, delegação, evento, registro do prontuário, conversa ou outra fonte."
            .to_string()
    })?;
    if !has_visible_content(evidence_ref) {
        return Err(
            "Informe a referência da evidência (o identificador do registro na fonte).".to_string(),
        );
    }
    if !has_visible_content(description) {
        return Err(
            "A descrição da evidência não pode ficar vazia nem conter apenas caracteres invisíveis."
                .to_string(),
        );
    }
    let occurred_at = match occurred_at
        .map(str::trim)
        .filter(|text| has_visible_content(text))
    {
        Some(value) => Some(
            validate_iso_date_or_datetime(value)
                .map_err(|_| {
                    "Informe a data do fato evidenciado no formato AAAA-MM-DD.".to_string()
                })?
                .to_string(),
        ),
        None => None,
    };
    Ok(ValidatedEvidence {
        evidence_kind,
        evidence_ref: evidence_ref.trim().to_string(),
        description: description.trim().to_string(),
        occurred_at,
    })
}

/// Campos de um rascunho já aparados e validados pelo repositório.
pub(crate) struct ValidatedDraftFields {
    pub(crate) summary: String,
    pub(crate) reviewer_id: String,
    pub(crate) period_start: String,
    pub(crate) period_end: String,
    pub(crate) supersession_reason: Option<String>,
}

/// Valida a identidade de um avaliador no padrão das validações
/// puras (M2 da auditoria da PR #142): conteúdo visível e
/// identificador estável, sem whitespace nem caracteres invisíveis
/// internos. `missing_message` é a mensagem de domínio quando não
/// há identidade visível; identidade com conteúdo visível mas fora
/// do formato estável recebe a mensagem específica do validador.
pub(crate) fn validate_reviewer_identity(
    reviewer_id: &str,
    missing_message: &str,
) -> TinaResult<String> {
    let reviewer_id = reviewer_id.trim();
    if !has_visible_content(reviewer_id) {
        return Err(TinaError::Validation(missing_message.to_string()));
    }
    validate_reviewer_id(reviewer_id).map_err(TinaError::Validation)?;
    Ok(reviewer_id.to_string())
}

/// Aparara e valida os campos textuais de um rascunho com mensagens
/// de domínio — a exposição (IPC/UI) nunca vaza o erro cru dos
/// CHECKs da migration 030. Identidades (avaliador) seguem
/// [`validate_reviewer_identity`] (M2 da auditoria da PR #142).
pub(crate) fn validate_draft_fields(
    summary: &str,
    reviewer_id: &str,
    period_start: &str,
    period_end: &str,
    supersession_reason: Option<&str>,
) -> TinaResult<ValidatedDraftFields> {
    let summary = summary.trim();
    if !has_visible_content(summary) {
        return Err(TinaError::Validation(
            "avaliação exige síntese contextualizada".to_string(),
        ));
    }
    let reviewer_id =
        validate_reviewer_identity(reviewer_id, "avaliação exige avaliador identificado")?;
    let period_start = validate_iso_date(period_start).map_err(TinaError::Validation)?;
    let period_end = validate_iso_date(period_end).map_err(TinaError::Validation)?;
    if period_end < period_start {
        return Err(TinaError::Validation(
            "período da avaliação termina antes de começar".to_string(),
        ));
    }
    let supersession_reason = match supersession_reason {
        Some(reason) => {
            let reason = reason.trim();
            if !has_visible_content(reason) {
                return Err(TinaError::Validation(
                    "supersessão exige justificativa".to_string(),
                ));
            }
            Some(reason.to_string())
        }
        None => None,
    };
    Ok(ValidatedDraftFields {
        summary: summary.to_string(),
        reviewer_id,
        period_start: period_start.to_string(),
        period_end: period_end.to_string(),
        supersession_reason,
    })
}

/// Valida os campos textuais de uma evidência e devolve os valores
/// aparados. Data do fato vazia ou só com caracteres invisíveis
/// vira `None`; presente, precisa ser data ISO real.
pub(crate) fn validate_evidence_fields(
    evidence_ref: &str,
    description: &str,
    occurred_at: Option<&str>,
) -> TinaResult<(String, String, Option<String>)> {
    let evidence_ref = evidence_ref.trim();
    let description = description.trim();
    if !has_visible_content(evidence_ref) || !has_visible_content(description) {
        return Err(TinaError::Validation(
            "evidência exige referência e descrição".to_string(),
        ));
    }
    let occurred_at = match occurred_at
        .map(str::trim)
        .filter(|text| has_visible_content(text))
    {
        Some(value) => Some(
            validate_iso_date_or_datetime(value)
                .map_err(TinaError::Validation)?
                .to_string(),
        ),
        None => None,
    };
    Ok((
        evidence_ref.to_string(),
        description.to_string(),
        occurred_at,
    ))
}

/// Valida os campos textuais de um critério e devolve os valores
/// aparados: chave estável e justificativa com conteúdo visível.
pub(crate) fn validate_criterion_fields(
    criterion_key: &str,
    justification: &str,
) -> TinaResult<(String, String)> {
    let criterion_key = validate_criterion_key(criterion_key).map_err(TinaError::Validation)?;
    let justification = justification.trim();
    if !has_visible_content(justification) {
        return Err(TinaError::Validation(
            "critério exige chave e justificativa".to_string(),
        ));
    }
    Ok((criterion_key.to_string(), justification.to_string()))
}

/// Erro específico de chave de critério repetida no mesmo rascunho
/// (M1 da auditoria da PR #142): a UNIQUE da migration 030 continua
/// sendo a última linha, mas quem usa a tela recebe a causa, não um
/// erro genérico de banco.
pub(crate) fn duplicate_criterion_error(criterion_key: &str) -> TinaError {
    TinaError::Validation(format!(
        "este rascunho já tem um critério com a chave '{criterion_key}'; \
         use outra chave para o novo critério"
    ))
}

/// Parâmetros para gravar, em uma única transação, um rascunho da
/// Tina Central lastreado nas fontes vivas de evidência (issue #60).
///
/// O rascunho nasce `draft` com avaliadora Tina Central; critérios e
/// evidências entram na mesma transação (ou nada entra) e a
/// conclusão continua exigindo a revisão do proprietário pelo fluxo
/// existente.
#[derive(Debug, Clone)]
pub struct TinaCentralDraft<'a> {
    /// Instalação à qual a avaliação pertence.
    pub installation_id: &'a str,
    /// Proprietário autenticado que autorizou a geração (ator da
    /// trilha de auditoria; a avaliadora gravada é a Tina Central).
    pub owner_id: &'a str,
    /// Empresa atual do funcionário.
    pub company_id: &'a str,
    /// Matrícula permanente do funcionário avaliado.
    pub employee_id: &'a str,
    /// Início do período avaliado (`AAAA-MM-DD`).
    pub period_start: &'a str,
    /// Fim do período avaliado (`AAAA-MM-DD`).
    pub period_end: &'a str,
    /// Resultado sugerido a partir dos fatos do período.
    pub outcome: ReviewOutcome,
    /// Síntese contextualizada do rascunho.
    pub summary: &'a str,
    /// Critérios estruturados do rascunho (ao menos um).
    pub criteria: &'a [NewReviewCriterion<'a>],
    /// Evidências referenciadas do rascunho (ao menos uma).
    pub evidence: &'a [NewReviewEvidence<'a>],
    /// Total de fatos verificáveis reunidos das fontes vivas no
    /// período (antes do teto de exibição ao modelo). Vai só para a
    /// auditoria minimizada, como contagem.
    pub facts_considered: usize,
    /// Modelo NIM que produziu o rascunho (auditoria minimizada).
    pub model_id: &'a str,
}

/// Monta o resumo factual de um fato do prontuário exibido ao
/// modelo na geração de rascunho e persistido como descrição da
/// evidência (issue #156).
///
/// Registro legado sem origem comprovável (`legacy_unproven`)
/// valida como evidência da empresa custodiante atual pela
/// visibilidade F2, mas nunca é atribuído à empresa anterior: o
/// resumo declara "origem não comprovada" logo no cabeçalho, para
/// o modelo e o registro persistido não tratarem o fato como se a
/// empresa de origem fosse conhecida. O rótulo fica no início do
/// texto para sobreviver ao truncamento do trecho factual.
pub fn prontuario_fact_summary(
    category_label: &str,
    evidence_status_label: &str,
    day: &str,
    description: &str,
    origin_status: OriginStatus,
) -> String {
    match origin_status {
        OriginStatus::LegacyUnproven => format!(
            "Registro do prontuário ({category_label}, {evidence_status_label}, origem não comprovada) de {day}: {description}"
        ),
        OriginStatus::Recorded | OriginStatus::LegacyProven => format!(
            "Registro do prontuário ({category_label}, {evidence_status_label}) de {day}: {description}"
        ),
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn review_draft_accepts_known_values_and_trims() {
        let draft = review_draft_from_persisted(
            " 2026-11-01 ",
            "2026-11-30",
            " legitimate_refusal ",
            "  Recusa aderente ao escopo aprovado.  ",
        )
        .expect("valores conhecidos devem ser aceitos");
        assert_eq!(draft.period_start, "2026-11-01");
        assert_eq!(draft.period_end, "2026-11-30");
        assert_eq!(draft.outcome, ReviewOutcome::LegitimateRefusal);
        assert_eq!(draft.summary, "Recusa aderente ao escopo aprovado.");
    }

    #[test]
    fn review_draft_rejects_unknown_outcome() {
        let error =
            review_draft_from_persisted("2026-11-01", "2026-11-30", "nota_10", "Síntese válida.")
                .expect_err("resultado desconhecido deve ser rejeitado");
        assert!(error.contains("Resultado de avaliação desconhecido"));
    }

    #[test]
    fn review_draft_rejects_invalid_period_dates() {
        for invalid in [
            "ontem",
            "2026-13-40",
            "2026-02-30",
            "2026-11-01T08:00:00",
            "01/11/2026",
            "2026-1-01",
            "",
        ] {
            assert!(
                review_draft_from_persisted(invalid, "2026-11-30", "success", "Síntese.").is_err(),
                "data inicial inválida deve ser rejeitada: {invalid:?}"
            );
            assert!(
                review_draft_from_persisted("2026-11-01", invalid, "success", "Síntese.").is_err(),
                "data final inválida deve ser rejeitada: {invalid:?}"
            );
        }
        // Período invertido e bissexto real.
        assert!(
            review_draft_from_persisted("2026-11-30", "2026-11-01", "success", "Síntese.").is_err()
        );
        assert!(
            review_draft_from_persisted("2024-02-29", "2024-02-29", "success", "Síntese.").is_ok()
        );
        assert!(
            review_draft_from_persisted("2026-02-29", "2026-03-01", "success", "Síntese.").is_err()
        );
    }

    #[test]
    fn review_draft_rejects_invisible_summary() {
        for invisible in [
            "",
            "   ",
            "\u{200B}\u{200B}",
            "\u{FEFF}",
            "\u{061C}",
            "\u{2800}",
        ] {
            assert!(
                review_draft_from_persisted("2026-11-01", "2026-11-30", "success", invisible)
                    .is_err(),
                "síntese só invisível deve ser rejeitada: {invisible:?}"
            );
        }
    }

    #[test]
    fn criterion_accepts_stable_key_and_trims() {
        let criterion = criterion_from_persisted(
            " qualidade_entrega ",
            " partially_met ",
            " Entrega parcial conferida na evidência. ",
        )
        .expect("critério válido");
        assert_eq!(criterion.criterion_key, "qualidade_entrega");
        assert_eq!(criterion.verdict, CriterionVerdict::PartiallyMet);
        assert_eq!(
            criterion.justification,
            "Entrega parcial conferida na evidência."
        );
    }

    #[test]
    fn criterion_rejects_unknown_verdict_and_invisible_justification() {
        let error = criterion_from_persisted("prazo", "mais_ou_menos", "Justificativa.")
            .expect_err("veredito desconhecido deve ser rejeitado");
        assert!(error.contains("Veredito de critério desconhecido"));
        assert!(criterion_from_persisted("prazo", "met", "\u{200D}\u{2060}").is_err());
        assert!(criterion_from_persisted("prazo", "met", "   ").is_err());
    }

    #[test]
    fn criterion_key_rejects_internal_whitespace_and_invisible_chars() {
        for invalid in [
            "qualidade entrega",
            "qualidade\tentrega",
            "qualidade\u{00A0}entrega",
            "qualidade\u{200B}entrega",
            "qualidade\nentrega",
            "\u{0301}prazo",
            "\u{200B}",
            "  ",
            "",
        ] {
            assert!(
                criterion_from_persisted(invalid, "met", "Justificativa.").is_err(),
                "chave instável deve ser rejeitada: {invalid:?}"
            );
        }
        // Chaves estáveis legítimas continuam aceitas, inclusive com
        // acento decomposto sobre uma base.
        for valid in [
            "qualidade_entrega",
            "prazo",
            "aderencia-escopo",
            "ac\u{0301}a\u{0303}o",
        ] {
            assert!(
                criterion_from_persisted(valid, "met", "Justificativa.").is_ok(),
                "chave estável deve ser aceita: {valid:?}"
            );
        }
    }

    #[test]
    fn evidence_accepts_known_values_and_normalizes_date() {
        let evidence = evidence_from_persisted(
            " prontuario_record ",
            " prontuario-42 ",
            " Registro do atendimento no período. ",
            Some(" 2026-11-15 "),
        )
        .expect("evidência válida");
        assert_eq!(evidence.evidence_kind, EvidenceKind::ProntuarioRecord);
        assert_eq!(evidence.evidence_ref, "prontuario-42");
        assert_eq!(evidence.occurred_at.as_deref(), Some("2026-11-15"));

        let without_date = evidence_from_persisted("task", "task-1", "Descrição.", Some("  "))
            .expect("data vazia vira None");
        assert_eq!(without_date.occurred_at, None);
        let invisible_date =
            evidence_from_persisted("task", "task-1", "Descrição.", Some("\u{FEFF}"))
                .expect("data só invisível vira None");
        assert_eq!(invisible_date.occurred_at, None);

        let with_datetime = evidence_from_persisted(
            "event",
            "event-1",
            "Descrição.",
            Some("2026-11-15T14:30:00-03:00"),
        )
        .expect("datetime ISO deve ser aceito");
        assert_eq!(
            with_datetime.occurred_at.as_deref(),
            Some("2026-11-15T14:30:00-03:00")
        );
    }

    #[test]
    fn evidence_rejects_unknown_kind_invisible_text_and_invalid_date() {
        let error = evidence_from_persisted("boato", "ref-1", "Descrição.", None)
            .expect_err("tipo desconhecido deve ser rejeitado");
        assert!(error.contains("Tipo de evidência desconhecido"));
        assert!(evidence_from_persisted("task", "\u{200B}", "Descrição.", None).is_err());
        assert!(evidence_from_persisted("task", "ref-1", "\u{061C}", None).is_err());
        for invalid in [
            "ontem",
            "2026-13-40",
            "2026-11-15T25:00",
            "2026-11-15 14:30",
        ] {
            assert!(
                evidence_from_persisted("task", "ref-1", "Descrição.", Some(invalid)).is_err(),
                "data inválida deve ser rejeitada: {invalid:?}"
            );
        }
    }

    #[test]
    fn supersession_reason_must_have_visible_content() {
        assert!(validate_supersession_reason("").is_err());
        assert!(validate_supersession_reason("   ").is_err());
        assert!(validate_supersession_reason("\u{200B}\u{FEFF}").is_err());
        assert_eq!(
            validate_supersession_reason("  evidência nova do escopo  ").expect("motivo válido"),
            "evidência nova do escopo"
        );
    }

    #[test]
    fn iso_date_validation_covers_calendar_edges() {
        assert!(validate_iso_date("2026-12-31").is_ok());
        assert!(validate_iso_date("2000-02-29").is_ok());
        assert!(validate_iso_date("1900-02-29").is_err());
        assert!(validate_iso_date("2026-04-31").is_err());
        assert!(validate_iso_date("2026-00-10").is_err());
        assert!(validate_iso_date("2026-01-00").is_err());
        assert!(validate_iso_date_or_datetime("2026-01-01T00:00Z").is_ok());
        assert!(validate_iso_date_or_datetime("2026-01-01T23:59:59.5+03:00").is_ok());
        assert!(validate_iso_date_or_datetime("2026-01-01T24:00").is_err());
        assert!(validate_iso_date_or_datetime("2026-01-01T12:60").is_err());
    }

    #[test]
    fn prontuario_summary_labels_unproven_origin() {
        // Issue #156: o resumo factual de registro `legacy_unproven`
        // declara a origem não comprovada; origem registrada ou
        // legada comprovada não ganha o rótulo.
        let unproven = prontuario_fact_summary(
            "treinamento",
            "evidência comprovada",
            "2026-11-15",
            "Concluiu o treinamento de relatórios.",
            OriginStatus::LegacyUnproven,
        );
        assert_eq!(
            unproven,
            "Registro do prontuário (treinamento, evidência comprovada, origem não comprovada) \
             de 2026-11-15: Concluiu o treinamento de relatórios."
        );
        for proven in [OriginStatus::Recorded, OriginStatus::LegacyProven] {
            let summary = prontuario_fact_summary(
                "treinamento",
                "evidência comprovada",
                "2026-11-15",
                "Concluiu o treinamento de relatórios.",
                proven,
            );
            assert_eq!(
                summary,
                "Registro do prontuário (treinamento, evidência comprovada) \
                 de 2026-11-15: Concluiu o treinamento de relatórios."
            );
            assert!(!summary.contains("origem não comprovada"));
        }
    }

    #[test]
    fn domain_types_convert_persisted_values() {
        // M7 (issue #156): os tipos de domínio vivem no core e
        // convertem os valores persistidos sem depender da infra.
        assert_eq!(ReviewOutcome::Mixed.as_str(), "mixed");
        assert_eq!(
            ReviewOutcome::from_str("legitimate_refusal").expect("resultado conhecido"),
            ReviewOutcome::LegitimateRefusal
        );
        assert!(ReviewOutcome::from_str("nota_10").is_err());
        assert_eq!(ReviewerType::TinaCentral.as_str(), "tina_central");
        assert_eq!(ReviewStatus::Superseded.as_str(), "superseded");
        assert_eq!(CriterionVerdict::PartiallyMet.as_str(), "partially_met");
        assert_eq!(EvidenceKind::ProntuarioRecord.as_str(), "prontuario_record");
        assert_eq!(
            EvidenceKind::from_str("task").expect("tipo conhecido"),
            EvidenceKind::Task
        );
        assert!(EvidenceKind::from_str("boato").is_err());
    }
}
