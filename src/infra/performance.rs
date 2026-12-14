//! Repositório de avaliações profissionais com evidências (issue #60).
//!
//! Uma avaliação é um registro versionado sobre a matrícula permanente do
//! funcionário (`employees.id`, migration 024). O ciclo de vida é:
//! `draft` → `completed` (com revisão do proprietário) → `superseded`
//! (quando uma nova avaliação a substitui, com justificativa). Avaliação
//! concluída é imutável — os triggers da migration 030 barram
//! UPDATE/DELETE/REPLACE e qualquer alteração de critérios/evidências — e
//! nenhuma avaliação é concluída sem evidência referenciada e critério
//! estruturado. Os invariantes centrais valem no banco, não só aqui:
//! avaliação só nasce como rascunho, o escopo é imutável após a criação e
//! revalidado na conclusão, critérios/evidências nunca entram nem saem de
//! avaliação concluída, e cada cadeia de supersessão tem um único sucessor
//! concluído e um único vigente. Métricas são contagens derivadas desses
//! registros lastreados; não há nota numérica inventada nesta camada.
//!
//! Todas as consultas são escopadas por instalação (e empresa, na escrita),
//! no padrão dos demais repositórios de `src/infra/`.

use sqlx::SqlitePool;
use uuid::Uuid;

use crate::core::memory::has_visible_content;
use crate::core::performance::{
    validate_criterion_key, validate_iso_date, validate_iso_date_or_datetime,
};
use crate::error::{Result, TinaError};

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
    pub fn from_str(value: &str) -> Result<Self> {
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
    pub fn from_str(value: &str) -> Result<Self> {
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
    pub fn from_str(value: &str) -> Result<Self> {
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
    pub fn from_str(value: &str) -> Result<Self> {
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
    /// Registro do prontuário (migration 028, em integração).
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
    pub fn from_str(value: &str) -> Result<Self> {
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
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceReview {
    /// Identidade da avaliação.
    pub id: String,
    /// Instalação à qual a avaliação pertence. Identificador interno
    /// de escopo: não é exposto à camada de uso.
    #[serde(skip_serializing)]
    pub installation_id: String,
    /// Empresa do funcionário no momento do registro.
    pub company_id: String,
    /// Matrícula permanente do funcionário avaliado.
    pub employee_id: String,
    /// Início do período avaliado (ISO 8601).
    pub period_start: String,
    /// Fim do período avaliado (ISO 8601).
    pub period_end: String,
    /// Tipo do avaliador.
    #[serde(serialize_with = "serialize_reviewer_type")]
    pub reviewer_type: ReviewerType,
    /// Identidade do avaliador (proprietário, Tina Central ou superior).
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
    /// Avaliação substituída por esta, quando houver.
    pub supersedes_id: Option<String>,
    /// Justificativa da supersessão, quando houver.
    pub supersession_reason: Option<String>,
    /// Proprietário que revisou e concluiu a avaliação.
    pub owner_reviewer_id: Option<String>,
    /// Momento da revisão do proprietário.
    pub owner_reviewed_at: Option<String>,
    /// Momento da criação do registro.
    pub created_at: String,
    /// Momento da conclusão, quando concluída.
    pub completed_at: Option<String>,
}

/// Critério estruturado de uma avaliação.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCriterion {
    /// Identidade do critério.
    pub id: String,
    /// Avaliação à qual o critério pertence.
    pub review_id: String,
    /// Chave estável do critério (ex.: `qualidade_entrega`).
    pub criterion_key: String,
    /// Veredito do critério.
    #[serde(serialize_with = "serialize_verdict")]
    pub verdict: CriterionVerdict,
    /// Justificativa do veredito.
    pub justification: String,
    /// Momento da criação do registro.
    pub created_at: String,
}

/// Evidência referenciada por uma avaliação.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEvidence {
    /// Identidade da evidência.
    pub id: String,
    /// Avaliação à qual a evidência pertence.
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
    /// Momento da criação do registro.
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

/// Linha bruta de `performance_reviews`.
#[derive(sqlx::FromRow, Debug)]
struct PerformanceReviewRow {
    id: String,
    installation_id: String,
    company_id: String,
    employee_id: String,
    period_start: String,
    period_end: String,
    reviewer_type: String,
    reviewer_id: String,
    outcome: String,
    summary: String,
    status: String,
    version: i64,
    supersedes_id: Option<String>,
    supersession_reason: Option<String>,
    owner_reviewer_id: Option<String>,
    owner_reviewed_at: Option<String>,
    created_at: String,
    completed_at: Option<String>,
}

impl PerformanceReviewRow {
    fn into_review(self) -> Result<PerformanceReview> {
        Ok(PerformanceReview {
            id: self.id,
            installation_id: self.installation_id,
            company_id: self.company_id,
            employee_id: self.employee_id,
            period_start: self.period_start,
            period_end: self.period_end,
            reviewer_type: ReviewerType::from_str(&self.reviewer_type)?,
            reviewer_id: self.reviewer_id,
            outcome: ReviewOutcome::from_str(&self.outcome)?,
            summary: self.summary,
            status: ReviewStatus::from_str(&self.status)?,
            version: self.version,
            supersedes_id: self.supersedes_id,
            supersession_reason: self.supersession_reason,
            owner_reviewer_id: self.owner_reviewer_id,
            owner_reviewed_at: self.owner_reviewed_at,
            created_at: self.created_at,
            completed_at: self.completed_at,
        })
    }
}

/// Linha bruta de `performance_review_criteria`.
#[derive(sqlx::FromRow, Debug)]
struct ReviewCriterionRow {
    id: String,
    review_id: String,
    criterion_key: String,
    verdict: String,
    justification: String,
    created_at: String,
}

/// Linha bruta de `performance_review_evidence`.
#[derive(sqlx::FromRow, Debug)]
struct ReviewEvidenceRow {
    id: String,
    review_id: String,
    evidence_kind: String,
    evidence_ref: String,
    description: String,
    occurred_at: Option<String>,
    created_at: String,
}

const REVIEW_COLUMNS: &str = "id, installation_id, company_id, employee_id, period_start, \
    period_end, reviewer_type, reviewer_id, outcome, summary, status, version, \
    supersedes_id, supersession_reason, owner_reviewer_id, owner_reviewed_at, \
    created_at, completed_at";

/// Repositório de avaliações profissionais.
pub struct PerformanceReviewRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> PerformanceReviewRepository<'a> {
    /// Cria um novo repositório de avaliações profissionais.
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Registra um rascunho de avaliação para um funcionário da
    /// empresa/instalação informadas.
    ///
    /// O rascunho só se torna avaliação válida ao ser concluído com
    /// evidências, critérios e revisão do proprietário (ver
    /// [`Self::complete`]).
    pub async fn create_draft(&self, new: NewPerformanceReview<'_>) -> Result<PerformanceReview> {
        self.insert_draft(new, None, None, 1).await
    }

    async fn insert_draft(
        &self,
        new: NewPerformanceReview<'_>,
        supersedes_id: Option<&str>,
        supersession_reason: Option<&str>,
        version: i64,
    ) -> Result<PerformanceReview> {
        // Valores textuais são aparados antes de gravar e textos sem
        // conteúdo visível são rejeitados aqui, com mensagem de
        // domínio — a exposição (IPC/UI) nunca vaza o erro cru dos
        // CHECKs da migration 030.
        let summary = new.summary.trim();
        if !has_visible_content(summary) {
            return Err(TinaError::Validation(
                "avaliação exige síntese contextualizada".to_string(),
            ));
        }
        let reviewer_id = new.reviewer_id.trim();
        if reviewer_id.is_empty() {
            return Err(TinaError::Validation(
                "avaliação exige avaliador identificado".to_string(),
            ));
        }
        let period_start = validate_iso_date(new.period_start).map_err(TinaError::Validation)?;
        let period_end = validate_iso_date(new.period_end).map_err(TinaError::Validation)?;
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
                Some(reason)
            }
            None => None,
        };

        let id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO performance_reviews (
                id, installation_id, company_id, employee_id, period_start,
                period_end, reviewer_type, reviewer_id, outcome, summary,
                status, version, supersedes_id, supersession_reason
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'draft', ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(new.installation_id)
        .bind(new.company_id)
        .bind(new.employee_id)
        .bind(period_start)
        .bind(period_end)
        .bind(new.reviewer_type.as_str())
        .bind(reviewer_id)
        .bind(new.outcome.as_str())
        .bind(summary)
        .bind(version)
        .bind(supersedes_id)
        .bind(supersession_reason)
        .execute(self.pool)
        .await?;

        self.get(&id, new.installation_id)
            .await?
            .ok_or_else(|| TinaError::Other("avaliação recém-criada não localizada".to_string()))
    }

    /// Adiciona uma evidência referenciada a um rascunho de avaliação.
    pub async fn add_evidence(
        &self,
        review_id: &str,
        installation_id: &str,
        evidence: NewReviewEvidence<'_>,
    ) -> Result<ReviewEvidence> {
        self.require_draft(review_id, installation_id).await?;
        let evidence_ref = evidence.evidence_ref.trim();
        let description = evidence.description.trim();
        if !has_visible_content(evidence_ref) || !has_visible_content(description) {
            return Err(TinaError::Validation(
                "evidência exige referência e descrição".to_string(),
            ));
        }
        // Data do fato: aparada; vazia ou só com caracteres invisíveis
        // vira `None`; presente, precisa ser data ISO real (datetime
        // com `T` também é aceito).
        let occurred_at = match evidence
            .occurred_at
            .map(str::trim)
            .filter(|text| has_visible_content(text))
        {
            Some(value) => {
                Some(validate_iso_date_or_datetime(value).map_err(TinaError::Validation)?)
            }
            None => None,
        };

        let id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO performance_review_evidence
                (id, review_id, evidence_kind, evidence_ref, description, occurred_at)
            VALUES (?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(review_id)
        .bind(evidence.evidence_kind.as_str())
        .bind(evidence_ref)
        .bind(description)
        .bind(occurred_at)
        .execute(self.pool)
        .await?;

        let row = sqlx::query_as::<_, ReviewEvidenceRow>(
            "SELECT id, review_id, evidence_kind, evidence_ref, description, occurred_at, created_at \
             FROM performance_review_evidence WHERE id = ?",
        )
        .bind(&id)
        .fetch_one(self.pool)
        .await?;
        Ok(ReviewEvidence {
            id: row.id,
            review_id: row.review_id,
            evidence_kind: EvidenceKind::from_str(&row.evidence_kind)?,
            evidence_ref: row.evidence_ref,
            description: row.description,
            occurred_at: row.occurred_at,
            created_at: row.created_at,
        })
    }

    /// Adiciona um critério estruturado a um rascunho de avaliação.
    pub async fn add_criterion(
        &self,
        review_id: &str,
        installation_id: &str,
        criterion: NewReviewCriterion<'_>,
    ) -> Result<ReviewCriterion> {
        self.require_draft(review_id, installation_id).await?;
        // A chave é um identificador estável: aparada, com conteúdo
        // visível e sem whitespace (nem caracteres invisíveis) no
        // meio. A justificativa também exige conteúdo visível.
        let criterion_key =
            validate_criterion_key(criterion.criterion_key).map_err(TinaError::Validation)?;
        let justification = criterion.justification.trim();
        if !has_visible_content(justification) {
            return Err(TinaError::Validation(
                "critério exige chave e justificativa".to_string(),
            ));
        }

        let id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO performance_review_criteria
                (id, review_id, criterion_key, verdict, justification)
            VALUES (?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(review_id)
        .bind(criterion_key)
        .bind(criterion.verdict.as_str())
        .bind(justification)
        .execute(self.pool)
        .await?;

        let row = sqlx::query_as::<_, ReviewCriterionRow>(
            "SELECT id, review_id, criterion_key, verdict, justification, created_at \
             FROM performance_review_criteria WHERE id = ?",
        )
        .bind(&id)
        .fetch_one(self.pool)
        .await?;
        Ok(ReviewCriterion {
            id: row.id,
            review_id: row.review_id,
            criterion_key: row.criterion_key,
            verdict: CriterionVerdict::from_str(&row.verdict)?,
            justification: row.justification,
            created_at: row.created_at,
        })
    }

    /// Conclui um rascunho com a revisão do proprietário.
    ///
    /// Rejeita avaliações sem evidência referenciada ou sem critério
    /// estruturado: avaliação sem lastro não vira registro profissional.
    /// Rascunhos de supersessão não concluem por aqui — concluir um deles
    /// sem superseder a anterior deixaria dois vigentes na cadeia; eles
    /// concluem por [`Self::complete_supersession`].
    pub async fn complete(
        &self,
        review_id: &str,
        installation_id: &str,
        owner_reviewer_id: &str,
    ) -> Result<PerformanceReview> {
        let owner_reviewer_id = owner_reviewer_id.trim();
        if owner_reviewer_id.is_empty() {
            return Err(TinaError::Validation(
                "conclusão exige revisão do proprietário identificado".to_string(),
            ));
        }
        let draft = self.require_draft(review_id, installation_id).await?;
        if draft.supersedes_id.is_some() {
            return Err(TinaError::Validation(
                "avaliação de supersessão conclui pela supersessão, não pela conclusão comum"
                    .to_string(),
            ));
        }

        let evidence_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM performance_review_evidence WHERE review_id = ?",
        )
        .bind(review_id)
        .fetch_one(self.pool)
        .await?;
        if evidence_count == 0 {
            return Err(TinaError::Validation(
                "avaliação sem evidência não pode ser concluída".to_string(),
            ));
        }

        let criteria_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM performance_review_criteria WHERE review_id = ?",
        )
        .bind(review_id)
        .fetch_one(self.pool)
        .await?;
        if criteria_count == 0 {
            return Err(TinaError::Validation(
                "avaliação sem critério estruturado não pode ser concluída".to_string(),
            ));
        }

        let completed = sqlx::query(
            r#"
            UPDATE performance_reviews
            SET status = 'completed',
                owner_reviewer_id = ?,
                owner_reviewed_at = datetime('now'),
                completed_at = datetime('now')
            WHERE id = ? AND installation_id = ? AND status = 'draft'
            "#,
        )
        .bind(owner_reviewer_id)
        .bind(review_id)
        .bind(installation_id)
        .execute(self.pool)
        .await?;
        if completed.rows_affected() != 1 {
            return Err(TinaError::Validation(
                "avaliação não está mais em rascunho para concluir".to_string(),
            ));
        }

        self.get(review_id, installation_id)
            .await?
            .ok_or_else(|| TinaError::Other("avaliação concluída não localizada".to_string()))
    }

    /// Supersede uma avaliação concluída com uma nova versão justificada.
    ///
    /// A avaliação anterior é preservada (status `superseded`, conteúdo
    /// intacto) e a nova nasce como rascunho `version + 1` referenciando a
    /// anterior; ela só substitui a anterior ao ser concluída com
    /// evidências, critérios e revisão do proprietário. Se a nova versão
    /// for abandonada em rascunho, a anterior permanece vigente.
    pub async fn supersede(
        &self,
        review_id: &str,
        installation_id: &str,
        reason: &str,
        replacement: NewPerformanceReview<'_>,
    ) -> Result<PerformanceReview> {
        let reason = reason.trim();
        if !has_visible_content(reason) {
            return Err(TinaError::Validation(
                "supersessão exige justificativa".to_string(),
            ));
        }
        let current = self.get(review_id, installation_id).await?.ok_or_else(|| {
            TinaError::Validation("avaliação a superseder não localizada".to_string())
        })?;
        if current.status != ReviewStatus::Completed {
            return Err(TinaError::Validation(
                "somente avaliação concluída pode ser supersedida".to_string(),
            ));
        }
        if replacement.employee_id != current.employee_id {
            return Err(TinaError::Validation(
                "supersessão deve manter o mesmo funcionário".to_string(),
            ));
        }
        if replacement.installation_id != current.installation_id
            || replacement.company_id != current.company_id
        {
            return Err(TinaError::Validation(
                "supersessão deve manter a mesma instalação e empresa".to_string(),
            ));
        }

        self.insert_draft(
            replacement,
            Some(review_id),
            Some(reason),
            current.version + 1,
        )
        .await
    }

    /// Conclui a nova versão de uma supersessão e marca a anterior como
    /// supersedida, na mesma transação.
    ///
    /// A anterior precisa continuar vigente (`completed`) no momento da
    /// conclusão: se outro sucessor já concluiu, esta supersessão é
    /// rejeitada e nada é gravado — a cadeia mantém um único vigente. A
    /// conclusão do sucessor supersede a anterior pelo trigger da
    /// migration 030; aqui a transição é conferida antes do commit.
    pub async fn complete_supersession(
        &self,
        new_review_id: &str,
        installation_id: &str,
        owner_reviewer_id: &str,
    ) -> Result<PerformanceReview> {
        let owner_reviewer_id = owner_reviewer_id.trim();
        if owner_reviewer_id.is_empty() {
            return Err(TinaError::Validation(
                "conclusão exige revisão do proprietário identificado".to_string(),
            ));
        }
        let draft = self.require_draft(new_review_id, installation_id).await?;
        let previous_id = draft
            .supersedes_id
            .clone()
            .ok_or_else(|| TinaError::Validation("avaliação não é uma supersessão".to_string()))?;

        let mut tx = self.pool.begin().await?;

        // A anterior precisa estar vigente: se outro sucessor já concluiu
        // (e supersedeu a anterior), esta supersessão perdeu a vez.
        let previous_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM performance_reviews WHERE id = ? AND installation_id = ?",
        )
        .bind(&previous_id)
        .bind(installation_id)
        .fetch_optional(&mut *tx)
        .await?;
        if previous_status.as_deref() != Some("completed") {
            return Err(TinaError::Validation(
                "avaliação anterior não está mais vigente para ser supersedida".to_string(),
            ));
        }

        let evidence_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM performance_review_evidence WHERE review_id = ?",
        )
        .bind(new_review_id)
        .fetch_one(&mut *tx)
        .await?;
        let criteria_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM performance_review_criteria WHERE review_id = ?",
        )
        .bind(new_review_id)
        .fetch_one(&mut *tx)
        .await?;
        if evidence_count == 0 || criteria_count == 0 {
            return Err(TinaError::Validation(
                "supersessão sem evidência ou critério não pode ser concluída".to_string(),
            ));
        }

        let completed = sqlx::query(
            r#"
            UPDATE performance_reviews
            SET status = 'completed',
                owner_reviewer_id = ?,
                owner_reviewed_at = datetime('now'),
                completed_at = datetime('now')
            WHERE id = ? AND installation_id = ? AND status = 'draft'
            "#,
        )
        .bind(owner_reviewer_id)
        .bind(new_review_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        if completed.rows_affected() != 1 {
            return Err(TinaError::Validation(
                "supersessão não está mais em rascunho para concluir".to_string(),
            ));
        }

        // Concluir o sucessor supersede a anterior (trigger da 030). Se a
        // anterior ainda estiver vigente, a transição é feita aqui; em
        // qualquer caso ela precisa terminar supersedida antes do commit.
        let superseded = sqlx::query(
            "UPDATE performance_reviews SET status = 'superseded' \
             WHERE id = ? AND installation_id = ? AND status = 'completed'",
        )
        .bind(&previous_id)
        .bind(installation_id)
        .execute(&mut *tx)
        .await?;
        if superseded.rows_affected() == 0 {
            let previous_status: Option<String> = sqlx::query_scalar(
                "SELECT status FROM performance_reviews WHERE id = ? AND installation_id = ?",
            )
            .bind(&previous_id)
            .bind(installation_id)
            .fetch_optional(&mut *tx)
            .await?;
            if previous_status.as_deref() != Some("superseded") {
                return Err(TinaError::Validation(
                    "avaliação anterior não foi supersedida pela nova versão".to_string(),
                ));
            }
        }

        tx.commit().await?;

        self.get(new_review_id, installation_id)
            .await?
            .ok_or_else(|| TinaError::Other("supersessão concluída não localizada".to_string()))
    }

    /// Busca uma avaliação pelo ID dentro da instalação.
    pub async fn get(
        &self,
        review_id: &str,
        installation_id: &str,
    ) -> Result<Option<PerformanceReview>> {
        let row = sqlx::query_as::<_, PerformanceReviewRow>(&format!(
            "SELECT {REVIEW_COLUMNS} FROM performance_reviews WHERE id = ? AND installation_id = ?"
        ))
        .bind(review_id)
        .bind(installation_id)
        .fetch_optional(self.pool)
        .await?;
        row.map(PerformanceReviewRow::into_review).transpose()
    }

    /// Lista o histórico completo de avaliações de um funcionário na
    /// instalação, incluindo versões supersedidas, em ordem cronológica.
    ///
    /// O histórico é chaveado pela matrícula permanente: transferências de
    /// cargo/departamento não o fragmentam.
    pub async fn list_history(
        &self,
        employee_id: &str,
        installation_id: &str,
    ) -> Result<Vec<PerformanceReview>> {
        let rows = sqlx::query_as::<_, PerformanceReviewRow>(&format!(
            "SELECT {REVIEW_COLUMNS} FROM performance_reviews \
             WHERE employee_id = ? AND installation_id = ? \
             ORDER BY period_start, created_at, version"
        ))
        .bind(employee_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(PerformanceReviewRow::into_review)
            .collect()
    }

    /// Lista as avaliações vigentes (concluídas, não supersedidas) de um
    /// funcionário na instalação.
    pub async fn list_current(
        &self,
        employee_id: &str,
        installation_id: &str,
    ) -> Result<Vec<PerformanceReview>> {
        let rows = sqlx::query_as::<_, PerformanceReviewRow>(&format!(
            "SELECT {REVIEW_COLUMNS} FROM performance_reviews \
             WHERE employee_id = ? AND installation_id = ? AND status = 'completed' \
             ORDER BY period_start, created_at, version"
        ))
        .bind(employee_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(PerformanceReviewRow::into_review)
            .collect()
    }

    /// Lista os critérios de uma avaliação dentro da instalação.
    pub async fn list_criteria(
        &self,
        review_id: &str,
        installation_id: &str,
    ) -> Result<Vec<ReviewCriterion>> {
        if self.get(review_id, installation_id).await?.is_none() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query_as::<_, ReviewCriterionRow>(
            "SELECT id, review_id, criterion_key, verdict, justification, created_at \
             FROM performance_review_criteria WHERE review_id = ? ORDER BY criterion_key",
        )
        .bind(review_id)
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(ReviewCriterion {
                    id: row.id,
                    review_id: row.review_id,
                    criterion_key: row.criterion_key,
                    verdict: CriterionVerdict::from_str(&row.verdict)?,
                    justification: row.justification,
                    created_at: row.created_at,
                })
            })
            .collect()
    }

    /// Lista as evidências de uma avaliação dentro da instalação.
    pub async fn list_evidence(
        &self,
        review_id: &str,
        installation_id: &str,
    ) -> Result<Vec<ReviewEvidence>> {
        if self.get(review_id, installation_id).await?.is_none() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query_as::<_, ReviewEvidenceRow>(
            "SELECT id, review_id, evidence_kind, evidence_ref, description, occurred_at, created_at \
             FROM performance_review_evidence WHERE review_id = ? ORDER BY created_at, id",
        )
        .bind(review_id)
        .fetch_all(self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(ReviewEvidence {
                    id: row.id,
                    review_id: row.review_id,
                    evidence_kind: EvidenceKind::from_str(&row.evidence_kind)?,
                    evidence_ref: row.evidence_ref,
                    description: row.description,
                    occurred_at: row.occurred_at,
                    created_at: row.created_at,
                })
            })
            .collect()
    }

    /// Conta os resultados das avaliações vigentes de um funcionário.
    ///
    /// Métrica verificável: recusa legítima é contada separadamente de
    /// falha, e apenas avaliações concluídas com evidências entram.
    pub async fn outcome_counts(
        &self,
        employee_id: &str,
        installation_id: &str,
    ) -> Result<OutcomeCounts> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            r#"
            SELECT outcome, COUNT(*)
            FROM performance_reviews
            WHERE employee_id = ? AND installation_id = ? AND status = 'completed'
            GROUP BY outcome
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;

        let mut counts = OutcomeCounts::default();
        for (outcome, count) in rows {
            match ReviewOutcome::from_str(&outcome)? {
                ReviewOutcome::Success => counts.success = count,
                ReviewOutcome::Failure => counts.failure = count,
                ReviewOutcome::Rework => counts.rework = count,
                ReviewOutcome::LegitimateRefusal => counts.legitimate_refusal = count,
                ReviewOutcome::Mixed => counts.mixed = count,
            }
        }
        Ok(counts)
    }

    /// Exige que a avaliação exista na instalação e esteja em rascunho.
    async fn require_draft(
        &self,
        review_id: &str,
        installation_id: &str,
    ) -> Result<PerformanceReview> {
        let review = self
            .get(review_id, installation_id)
            .await?
            .ok_or_else(|| TinaError::Validation("avaliação não localizada".to_string()))?;
        if review.status != ReviewStatus::Draft {
            return Err(TinaError::Validation(
                "avaliação concluída é imutável; superseda para corrigir".to_string(),
            ));
        }
        Ok(review)
    }
}
