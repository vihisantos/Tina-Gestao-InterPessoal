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
//!
//! Evidências dos tipos verificáveis (prontuário, evento, tarefa,
//! delegação) só entram referenciando fatos reais das fontes vivas
//! no escopo funcionário + empresa + instalação — ver
//! `validate_live_evidence_source`. Rascunhos da Tina Central
//! lastreados nessas fontes nascem em
//! `create_tina_central_draft_as_owner` (geração em
//! `performance_draft.rs`) e as métricas agregadas do Comando
//! Central saem de `installation_metrics`. Nenhuma migration nova
//! foi necessária: a referência tipada (`evidence_kind` +
//! `evidence_ref`) já existia na 030 e a verificação é de leitura
//! sobre as fontes.

use std::collections::HashSet;

use serde_json::json;
use sqlx::SqlitePool;
use uuid::Uuid;

use super::audit::{begin_owner_write_immediate, commit_owner_write_checked, SessionGuard};
use super::professional_records::ProfessionalRecordRepository;
use crate::core::memory::has_visible_content;
use crate::core::performance::{
    duplicate_criterion_error, validate_criterion_fields, validate_criterion_key,
    validate_draft_fields, validate_evidence_fields, validate_iso_date,
    validate_iso_date_or_datetime, validate_reviewer_id, validate_reviewer_identity,
    ValidatedDraftFields,
};
use crate::error::{Result, TinaError};

pub(crate) use crate::core::performance::TINA_CENTRAL_REVIEWER_ID;
/// Tipos de domínio e parâmetros das avaliações vivem no `core`
/// (issue #156, M7): a infra só persiste e reexporta para manter os
/// caminhos existentes (`crate::infra::...`).
pub use crate::core::performance::{
    CriterionVerdict, EmployeePerformanceMetrics, EvidenceKind, NewPerformanceReview,
    NewReviewCriterion, NewReviewEvidence, OutcomeCounts, PerformanceCentralMetrics,
    PerformanceReview, ReviewCriterion, ReviewEvidence, ReviewOutcome, ReviewStatus, ReviewerType,
    TinaCentralDraft,
};

/// Linha bruta de `performance_reviews`, com a versão da avaliação
/// substituída resolvida por junção (a tela não recebe o id da
/// versão anterior).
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
    supersedes_version: Option<i64>,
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
            supersedes_version: self.supersedes_version,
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

/// Colunas de leitura de uma avaliação (alias `r`), com a versão da
/// avaliação substituída resolvida pela junção `prev`: a camada de
/// uso mostra "substitui a versão N" sem receber o id anterior (M3).
const REVIEW_COLUMNS: &str = "r.id, r.installation_id, r.company_id, r.employee_id, \
    r.period_start, r.period_end, r.reviewer_type, r.reviewer_id, r.outcome, r.summary, \
    r.status, r.version, r.supersedes_id, prev.version AS supersedes_version, \
    r.supersession_reason, r.owner_reviewer_id, r.owner_reviewed_at, r.created_at, \
    r.completed_at";

/// Origem das leituras de avaliação: a tabela com alias `r` e a
/// junção com a versão substituída.
const REVIEW_FROM: &str = "performance_reviews r \
    LEFT JOIN performance_reviews prev ON prev.id = r.supersedes_id";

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
        let fields = validate_draft_fields(
            new.summary,
            new.reviewer_id,
            new.period_start,
            new.period_end,
            supersession_reason,
        )?;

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
        .bind(&fields.period_start)
        .bind(&fields.period_end)
        .bind(new.reviewer_type.as_str())
        .bind(&fields.reviewer_id)
        .bind(new.outcome.as_str())
        .bind(&fields.summary)
        .bind(version)
        .bind(supersedes_id)
        .bind(&fields.supersession_reason)
        .execute(self.pool)
        .await?;

        self.get(&id, new.installation_id)
            .await?
            .ok_or_else(|| TinaError::Other("avaliação recém-criada não localizada".to_string()))
    }

    /// Grava um rascunho da Tina Central com critérios e evidências
    /// em uma única transação de autoria do proprietário (issue #60).
    ///
    /// Tudo ou nada: escopo e atividade do funcionário são
    /// reconferidos dentro da transação, cada critério/evidência é
    /// validado como nos caminhos individuais e qualquer falha
    /// descarta a transação inteira — nenhum rascunho parcial
    /// permanece. O evento de auditoria da geração é minimizado
    /// (contagens, período e modelo; sem síntese, justificativas ou
    /// descrições) e a sessão do proprietário é revalidada
    /// imediatamente antes do commit pela guarda informada. O
    /// rascunho nasce editável e só vira registro pela conclusão
    /// com revisão do proprietário ([`Self::complete`]).
    pub async fn create_tina_central_draft_as_owner(
        &self,
        draft: TinaCentralDraft<'_>,
        session_guard: SessionGuard<'_>,
    ) -> Result<PerformanceReview> {
        if draft.criteria.is_empty() {
            return Err(TinaError::Validation(
                "rascunho da Tina exige ao menos um critério estruturado".to_string(),
            ));
        }
        if draft.evidence.is_empty() {
            return Err(TinaError::Validation(
                "rascunho da Tina exige ao menos uma evidência referenciada".to_string(),
            ));
        }
        let fields = validate_draft_fields(
            draft.summary,
            TINA_CENTRAL_REVIEWER_ID,
            draft.period_start,
            draft.period_end,
            None,
        )?;
        // Critérios e evidências validados antes de abrir a
        // transação: chave repetida dentro do próprio lote é o
        // mesmo erro específico do caminho individual (M1).
        let mut criteria = Vec::with_capacity(draft.criteria.len());
        let mut seen_keys: HashSet<String> = HashSet::new();
        for criterion in draft.criteria {
            let (criterion_key, justification) =
                validate_criterion_fields(criterion.criterion_key, criterion.justification)?;
            if !seen_keys.insert(criterion_key.clone()) {
                return Err(duplicate_criterion_error(&criterion_key));
            }
            criteria.push((criterion_key, criterion.verdict, justification));
        }
        let mut evidence = Vec::with_capacity(draft.evidence.len());
        for item in draft.evidence {
            // Contrato do lote supervisionado: só evidência de fonte
            // viva verificada. Referências livres (`chat`/`other`)
            // pertencem ao caminho manual do proprietário e nunca
            // entram num rascunho da Tina Central.
            if matches!(item.evidence_kind, EvidenceKind::Chat | EvidenceKind::Other) {
                return Err(TinaError::Validation(
                    "rascunho da Tina Central aceita apenas evidências de fontes vivas \
                     verificadas; referências livres de conversa ou de outra fonte não \
                     entram no lote supervisionado"
                        .to_string(),
                ));
            }
            let (evidence_ref, description, occurred_at) =
                validate_evidence_fields(item.evidence_ref, item.description, item.occurred_at)?;
            // Defesa em profundidade: mesmo vindo dos fatos reunidos
            // pela geração, cada evidência é reconferida contra as
            // fontes vivas neste escopo antes de gravar.
            self.validate_live_evidence_source(
                draft.installation_id,
                draft.company_id,
                draft.employee_id,
                item.evidence_kind,
                &evidence_ref,
            )
            .await?;
            evidence.push((item.evidence_kind, evidence_ref, description, occurred_at));
        }

        let mut tx =
            begin_owner_write_immediate(self.pool, draft.installation_id, draft.owner_id).await?;

        // Escopo e atividade reconferidos na transação da escrita:
        // funcionário fora da empresa/instalação é erro genérico e
        // funcionário inativo não recebe avaliação nova (padrão F5
        // da memória). O trigger de escopo da 030 reforça no INSERT.
        let employee_status: Option<String> = sqlx::query_scalar(
            "SELECT e.status FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE e.id = ? AND c.id = ? AND c.installation_id = ?",
        )
        .bind(draft.employee_id)
        .bind(draft.company_id)
        .bind(draft.installation_id)
        .fetch_optional(&mut *tx)
        .await?;
        match employee_status.as_deref() {
            None => {
                return Err(TinaError::Validation(
                    "funcionário não encontrado nesta instalação".to_string(),
                ));
            }
            Some("active") => {}
            Some(_) => {
                return Err(TinaError::Validation(
                    "funcionário inativo não pode receber nova avaliação; \
                     reative o funcionário antes de continuar"
                        .to_string(),
                ));
            }
        }

        let review_id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO performance_reviews (
                id, installation_id, company_id, employee_id, period_start,
                period_end, reviewer_type, reviewer_id, outcome, summary,
                status, version, supersedes_id, supersession_reason
            ) VALUES (?, ?, ?, ?, ?, ?, 'tina_central', ?, ?, ?, 'draft', 1, NULL, NULL)
            "#,
        )
        .bind(&review_id)
        .bind(draft.installation_id)
        .bind(draft.company_id)
        .bind(draft.employee_id)
        .bind(&fields.period_start)
        .bind(&fields.period_end)
        .bind(&fields.reviewer_id)
        .bind(draft.outcome.as_str())
        .bind(&fields.summary)
        .execute(&mut *tx)
        .await?;

        for (criterion_key, verdict, justification) in &criteria {
            sqlx::query(
                r#"
                INSERT INTO performance_review_criteria
                    (id, review_id, criterion_key, verdict, justification)
                VALUES (?, ?, ?, ?, ?)
                "#,
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&review_id)
            .bind(criterion_key)
            .bind(verdict.as_str())
            .bind(justification)
            .execute(&mut *tx)
            .await
            .map_err(|error| {
                if error.to_string().contains("UNIQUE constraint failed") {
                    duplicate_criterion_error(criterion_key)
                } else {
                    TinaError::from(error)
                }
            })?;
        }
        for (evidence_kind, evidence_ref, description, occurred_at) in &evidence {
            sqlx::query(
                r#"
                INSERT INTO performance_review_evidence
                    (id, review_id, evidence_kind, evidence_ref, description, occurred_at)
                VALUES (?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&review_id)
            .bind(evidence_kind.as_str())
            .bind(evidence_ref)
            .bind(description)
            .bind(occurred_at)
            .execute(&mut *tx)
            .await?;
        }

        // Auditoria minimizada da geração: contagens, período e
        // modelo — nenhum conteúdo do rascunho ou dos fatos.
        sqlx::query(
            "INSERT INTO organizational_audit_events \
             (id, installation_id, company_id, entity_type, entity_id, action, outcome, \
              actor_type, actor_id, metadata_json) \
             VALUES (?, ?, ?, 'performance_review', ?, 'draft_generated', 'success', \
                     'owner', ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(draft.installation_id)
        .bind(draft.company_id)
        .bind(&review_id)
        .bind(draft.owner_id)
        .bind(
            json!({
                "reviewer_type": "tina_central",
                "model_id": draft.model_id,
                "period_start": fields.period_start,
                "period_end": fields.period_end,
                "facts_considered": draft.facts_considered,
                "criteria": criteria.len(),
                "evidence": evidence.len(),
            })
            .to_string(),
        )
        .execute(&mut *tx)
        .await?;

        commit_owner_write_checked(tx, draft.installation_id, session_guard).await?;

        self.get(&review_id, draft.installation_id)
            .await?
            .ok_or_else(|| TinaError::Other("rascunho gerado não localizado".to_string()))
    }

    /// Adiciona uma evidência referenciada a um rascunho de avaliação.
    pub async fn add_evidence(
        &self,
        review_id: &str,
        installation_id: &str,
        evidence: NewReviewEvidence<'_>,
    ) -> Result<ReviewEvidence> {
        let draft = self.require_draft(review_id, installation_id).await?;
        let (evidence_ref, description, occurred_at) = validate_evidence_fields(
            evidence.evidence_ref,
            evidence.description,
            evidence.occurred_at,
        )?;
        // Fontes vivas: a referência precisa apontar para um fato
        // real do funcionário neste escopo (issue #60, follow-up 2).
        self.validate_live_evidence_source(
            installation_id,
            &draft.company_id,
            &draft.employee_id,
            evidence.evidence_kind,
            &evidence_ref,
        )
        .await?;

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
        .bind(&evidence_ref)
        .bind(&description)
        .bind(&occurred_at)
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
        let (criterion_key, justification) =
            validate_criterion_fields(criterion.criterion_key, criterion.justification)?;
        // Chave repetida no mesmo rascunho é erro específico (M1),
        // conferido antes da escrita; a UNIQUE da 030 segue como
        // última linha contra escrita concorrente.
        let duplicate: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM performance_review_criteria \
             WHERE review_id = ? AND criterion_key = ?",
        )
        .bind(review_id)
        .bind(&criterion_key)
        .fetch_one(self.pool)
        .await?;
        if duplicate > 0 {
            return Err(duplicate_criterion_error(&criterion_key));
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
        .bind(&criterion_key)
        .bind(criterion.verdict.as_str())
        .bind(&justification)
        .execute(self.pool)
        .await
        .map_err(|error| {
            if error.to_string().contains("UNIQUE constraint failed") {
                duplicate_criterion_error(&criterion_key)
            } else {
                TinaError::from(error)
            }
        })?;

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
        // M2: identidade do revisor no padrão das validações puras
        // (conteúdo visível e identificador estável, sem whitespace
        // nem invisíveis internos).
        let owner_reviewer_id = validate_reviewer_identity(
            owner_reviewer_id,
            "conclusão exige revisão do proprietário identificado",
        )?;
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
        // M2: identidade do revisor no padrão das validações puras
        // (conteúdo visível e identificador estável, sem whitespace
        // nem invisíveis internos).
        let owner_reviewer_id = validate_reviewer_identity(
            owner_reviewer_id,
            "conclusão exige revisão do proprietário identificado",
        )?;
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
            "SELECT {REVIEW_COLUMNS} FROM {REVIEW_FROM} WHERE r.id = ? AND r.installation_id = ?"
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
            "SELECT {REVIEW_COLUMNS} FROM {REVIEW_FROM} \
             WHERE r.employee_id = ? AND r.installation_id = ? \
             ORDER BY r.period_start, r.created_at, r.version"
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
            "SELECT {REVIEW_COLUMNS} FROM {REVIEW_FROM} \
             WHERE r.employee_id = ? AND r.installation_id = ? AND r.status = 'completed' \
             ORDER BY r.period_start, r.created_at, r.version"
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
            counts.add(ReviewOutcome::from_str(&outcome)?, count);
        }
        Ok(counts)
    }

    /// Valida que uma evidência referencia um fato real das fontes
    /// vivas, dentro do escopo funcionário + empresa + instalação
    /// (issue #60, follow-up 2). Fonte inexistente ou de outro
    /// escopo recebe a mesma rejeição genérica, sem vazar existência
    /// fora do escopo.
    ///
    /// Fontes verificáveis:
    ///
    /// - `prontuario_record`: versão vigente do registro do
    ///   prontuário visível para a empresa da avaliação
    ///   (visibilidade por período da decisão F2, via
    ///   `list_current_records`; versão já substituída por correção
    ///   não lastreia avaliação);
    /// - `event`: evento assinado de execução do funcionário
    ///   (cadeia #56, escopo por instalação via credenciais) ou
    ///   registro organizacional de execução sem assinatura do
    ///   gateway (escopo instalação + empresa + funcionário);
    /// - `task`: tarefa com ao menos um evento de execução
    ///   registrado para o funcionário (assinado ou organizacional);
    /// - `delegation`: delegação registrada com o funcionário como
    ///   delegado, na instalação.
    ///
    /// Janela de empresa completa: para eventos, tarefas e
    /// delegações, o fato precisa ter ocorrido durante o vínculo
    /// do funcionário com a empresa da avaliação — entre a entrada
    /// nela e a saída dela, conforme as transferências entre
    /// empresas registradas. Fato do período de outra empresa
    /// nunca valida, nem em avaliação de empresa anterior após a
    /// transferência (o piso sozinho vazaria entre empresas).
    /// Registros organizacionais precisam, além disso, ter a
    /// empresa da avaliação gravada como empresa do fato.
    ///
    /// `chat` e `other` não têm registro verificável no sistema
    /// (conversa é do proprietário com a Tina, não do funcionário):
    /// seguem como referência livre validada só pelo formato, como
    /// antes — declarado, não fingido como verificado.
    async fn validate_live_evidence_source(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        evidence_kind: EvidenceKind,
        evidence_ref: &str,
    ) -> Result<()> {
        let not_found = || {
            TinaError::Validation(
                "evidência não localizada nas fontes verificáveis deste funcionário; \
                 confira o tipo e o identificador do registro"
                    .to_string(),
            )
        };
        // Janela completa de vínculo com a empresa da avaliação: a
        // cadeia assinada e as delegações não guardam a empresa do
        // fato, então a empresa de cada fato é derivada das
        // transferências registradas — o fato pertence à empresa
        // destino da última transferência até o dia dele (ou à
        // empresa de origem da primeira transferência, antes dela;
        // sem transferência alguma, à empresa atual). Exigir a
        // empresa do fato igual à da avaliação impõe entrada e
        // saída: fato anterior à entrada e fato posterior à saída
        // pertencem ao período de outra empresa. A comparação é
        // por dia (`AAAA-MM-DD`), como o piso anterior: fato no
        // dia da transferência já pertence à empresa destino.
        let transfers: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT from_company_id, to_company_id, substr(transferred_at, 1, 10) \
             FROM employee_company_transfers \
             WHERE employee_id = ? AND installation_id = ? \
             ORDER BY transferred_at ASC, rowid ASC",
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;
        let current_company: Option<String> = sqlx::query_scalar(
            "SELECT c.id FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE e.id = ? AND c.installation_id = ?",
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(self.pool)
        .await?;
        let in_company_window = |day: &str| {
            let mut fact_company: Option<&str> = transfers
                .first()
                .map(|(from_company_id, _, _)| from_company_id.as_str())
                .or(current_company.as_deref());
            for (_, to_company_id, transfer_day) in &transfers {
                if day >= transfer_day.as_str() {
                    fact_company = Some(to_company_id.as_str());
                } else {
                    break;
                }
            }
            fact_company == Some(company_id)
        };

        let found = match evidence_kind {
            EvidenceKind::ProntuarioRecord => ProfessionalRecordRepository::new(self.pool)
                .list_current_records(installation_id, company_id, employee_id)
                .await?
                .iter()
                .any(|record| record.id == evidence_ref),
            EvidenceKind::Event => {
                let signed_days: Vec<String> = sqlx::query_scalar(
                    "SELECT substr(ev.occurred_at, 1, 10) FROM agent_audit_events ev \
                     JOIN agent_credentials c ON c.id = ev.credential_id \
                     JOIN employees e ON e.id = c.employee_id \
                     JOIN positions p ON p.id = e.position_id \
                     JOIN departments d ON d.id = p.department_id \
                     JOIN companies co ON co.id = d.company_id \
                     WHERE co.installation_id = ? AND c.employee_id = ? AND ev.id = ?",
                )
                .bind(installation_id)
                .bind(employee_id)
                .bind(evidence_ref)
                .fetch_all(self.pool)
                .await?;
                if signed_days.iter().any(|day| in_company_window(day)) {
                    true
                } else {
                    let organizational_days: Vec<String> = sqlx::query_scalar(
                        "SELECT substr(occurred_at, 1, 10) FROM organizational_audit_events \
                         WHERE installation_id = ? AND company_id = ? \
                           AND entity_type = 'agent_execution' AND entity_id = ? AND id = ?",
                    )
                    .bind(installation_id)
                    .bind(company_id)
                    .bind(employee_id)
                    .bind(evidence_ref)
                    .fetch_all(self.pool)
                    .await?;
                    organizational_days.iter().any(|day| in_company_window(day))
                }
            }
            EvidenceKind::Task => {
                let signed_days: Vec<String> = sqlx::query_scalar(
                    "SELECT substr(ev.occurred_at, 1, 10) FROM agent_audit_events ev \
                     JOIN agent_credentials c ON c.id = ev.credential_id \
                     JOIN employees e ON e.id = c.employee_id \
                     JOIN positions p ON p.id = e.position_id \
                     JOIN departments d ON d.id = p.department_id \
                     JOIN companies co ON co.id = d.company_id \
                     WHERE co.installation_id = ? AND c.employee_id = ? AND ev.task_id = ?",
                )
                .bind(installation_id)
                .bind(employee_id)
                .bind(evidence_ref)
                .fetch_all(self.pool)
                .await?;
                if signed_days.iter().any(|day| in_company_window(day)) {
                    true
                } else {
                    let organizational_days: Vec<String> = sqlx::query_scalar(
                        "SELECT substr(occurred_at, 1, 10) FROM organizational_audit_events \
                         WHERE installation_id = ? AND company_id = ? \
                           AND entity_type = 'agent_execution' AND entity_id = ? \
                           AND json_extract(metadata_json, '$.task_id') = ?",
                    )
                    .bind(installation_id)
                    .bind(company_id)
                    .bind(employee_id)
                    .bind(evidence_ref)
                    .fetch_all(self.pool)
                    .await?;
                    organizational_days.iter().any(|day| in_company_window(day))
                }
            }
            EvidenceKind::Delegation => {
                let delegation_days: Vec<String> = sqlx::query_scalar(
                    "SELECT substr(dg.created_at, 1, 10) FROM delegations dg \
                     JOIN employees e ON e.id = dg.delegado_id \
                     JOIN positions p ON p.id = e.position_id \
                     JOIN departments d ON d.id = p.department_id \
                     JOIN companies co ON co.id = d.company_id \
                     WHERE co.installation_id = ? AND dg.delegado_id = ? AND dg.id = ?",
                )
                .bind(installation_id)
                .bind(employee_id)
                .bind(evidence_ref)
                .fetch_all(self.pool)
                .await?;
                delegation_days.iter().any(|day| in_company_window(day))
            }
            EvidenceKind::Chat | EvidenceKind::Other => true,
        };
        if found {
            Ok(())
        } else {
            Err(not_found())
        }
    }

    /// Métricas agregadas de avaliação da instalação para o Comando
    /// Central (issue #60, follow-up 3): contagens verificáveis
    /// derivadas só dos registros reais — avaliações vigentes por
    /// resultado (recusa legítima separada de falha), rascunhos
    /// aguardando revisão (com os da Tina Central destacados) e o
    /// detalhe por funcionário com alguma avaliação registrada.
    pub async fn installation_metrics(
        &self,
        installation_id: &str,
    ) -> Result<PerformanceCentralMetrics> {
        #[derive(sqlx::FromRow)]
        struct MetricsRow {
            employee_id: String,
            employee_name: String,
            company_name: String,
            status: String,
            outcome: String,
            reviewer_type: String,
            total: i64,
        }
        let rows: Vec<MetricsRow> = sqlx::query_as(
            "SELECT e.id AS employee_id, e.name AS employee_name, c.name AS company_name, \
                    r.status, r.outcome, r.reviewer_type, COUNT(*) AS total \
             FROM performance_reviews r \
             JOIN employees e ON e.id = r.employee_id \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE r.installation_id = ? AND c.installation_id = ? \
             GROUP BY e.id, r.status, r.outcome, r.reviewer_type",
        )
        .bind(installation_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;

        let mut metrics = PerformanceCentralMetrics::default();
        let mut by_employee: std::collections::BTreeMap<String, EmployeePerformanceMetrics> =
            std::collections::BTreeMap::new();
        for row in rows {
            let entry =
                by_employee
                    .entry(row.employee_id)
                    .or_insert_with(|| EmployeePerformanceMetrics {
                        employee_name: row.employee_name.clone(),
                        company_name: row.company_name.clone(),
                        ..Default::default()
                    });
            match ReviewStatus::from_str(&row.status)? {
                ReviewStatus::Completed => {
                    let outcome = ReviewOutcome::from_str(&row.outcome)?;
                    entry.outcomes.add(outcome, row.total);
                    metrics.outcomes.add(outcome, row.total);
                }
                ReviewStatus::Draft => {
                    entry.drafts_pending += row.total;
                    metrics.drafts_pending += row.total;
                    if row.reviewer_type == ReviewerType::TinaCentral.as_str() {
                        entry.tina_central_drafts_pending += row.total;
                        metrics.tina_central_drafts_pending += row.total;
                    }
                }
                ReviewStatus::Superseded => {}
            }
        }
        for entry in by_employee.values_mut() {
            entry.current_reviews = entry.outcomes.total();
        }
        metrics.current_reviews = metrics.outcomes.total();
        metrics.employees_with_current_reviews = by_employee
            .values()
            .filter(|entry| entry.current_reviews > 0)
            .count() as i64;
        let mut employees: Vec<EmployeePerformanceMetrics> = by_employee.into_values().collect();
        employees.sort_by(|a, b| {
            a.employee_name
                .cmp(&b.employee_name)
                .then(a.company_name.cmp(&b.company_name))
        });
        metrics.employees = employees;
        Ok(metrics)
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
