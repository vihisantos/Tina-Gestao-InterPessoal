//! Repositório da memória profissional individual dos funcionários IA
//! (issue #59, migration 029).
//!
//! A memória é **explícita, auditável e revogável** (espírito da
//! issue #25): nada de memória oculta. Toda entrada nasce candidata
//! com proveniência obrigatória, só vira memória vigente após revisão
//! supervisionada e pode ser revogada sem apagar o histórico.
//! Correções são novas versões encadeadas (`supersedes_id`), nunca
//! edições do conteúdo original.
//!
//! Regras aplicadas aqui e reforçadas no banco (CHECKs e triggers):
//!
//! - **Escopo estrito:** toda leitura e escrita exige
//!   `installation_id` + `company_id` + `employee_id` e resolve o
//!   funcionário pela cadeia cargo → departamento → empresa →
//!   instalação. A memória de um funcionário nunca é visível nem
//!   gravável a partir de outro funcionário, empresa ou instalação.
//!   Não existe compartilhamento automático de dados privados.
//! - **Proveniência obrigatória:** candidata sem tipo de origem,
//!   referência à origem, conteúdo ou autor é rejeitada antes da
//!   escrita (e o banco rejeita de novo).
//! - **Aprendizado supervisionado:** [`Self::list_current`] devolve
//!   apenas entradas `approved`. Candidatas aguardam em
//!   [`Self::list_pending_review`] e rejeitadas nunca são utilizáveis.
//! - **Revogação registrada:** revogar exige motivo; a entrada sai da
//!   leitura corrente e permanece no histórico
//!   ([`Self::list_history`]) com autor, instante e motivo.
//! - **Vínculo com a matrícula:** a memória acompanha
//!   `employees.id` (migration 024); transferências de cargo ou de
//!   departamento dentro da empresa a preservam integralmente.
//!
//! Este repositório é interno: quem chama deve ter autenticado e
//! autorizado o ator antes (autorização unificada no backend). Os
//! atores registrados (`created_by`, `reviewed_by`, `revoked_by`)
//! devem vir desse contexto autenticado, nunca de entrada livre do
//! cliente. As variantes `*_as_owner` executam a escrita na transação
//! de autoria verificada do proprietário, para que a trilha de
//! auditoria organizacional (migrations 009/011/012) atribua o evento
//! corretamente.
//!
//! Nenhuma chamada de modelo acontece nesta camada: memória é
//! armazenamento e governança locais. Extrair aprendizados de
//! conversas com modelo (NVIDIA NIM) é responsabilidade das camadas
//! de chat/agente, que propõem candidatas por esta API.

use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use crate::core::memory::{
    ensure_owner_source_kind, has_visible_content, normalize_optional, EmployeeMemoryEntry,
    MemoryCategory, MemorySourceKind, MemoryStatus, NewMemoryCandidate,
};
use crate::error::{Result, TinaError};
use crate::infra::audit::{begin_owner_write, commit_owner_write};

/// Limite de conteúdo de uma entrada de memória (bytes UTF-8).
const MAX_CONTENT_BYTES: usize = 20_000;
/// Limite da referência de origem (bytes UTF-8).
const MAX_SOURCE_REF_BYTES: usize = 1_000;
/// Limite de contexto/nota/motivo (bytes UTF-8).
const MAX_NOTE_BYTES: usize = 2_000;

/// Linha de memória do banco.
#[derive(sqlx::FromRow, Debug)]
struct MemoryRow {
    id: String,
    employee_id: String,
    installation_id: String,
    company_id: String,
    category: String,
    content: String,
    source_kind: String,
    source_ref: String,
    source_context: Option<String>,
    status: String,
    supersedes_id: Option<String>,
    superseded_by: Option<String>,
    version: i64,
    created_by: String,
    created_at: String,
    reviewed_by: Option<String>,
    reviewed_at: Option<String>,
    review_note: Option<String>,
    revoked_by: Option<String>,
    revoked_at: Option<String>,
    revocation_reason: Option<String>,
}

impl TryFrom<MemoryRow> for EmployeeMemoryEntry {
    type Error = TinaError;

    fn try_from(row: MemoryRow) -> Result<Self> {
        let category = MemoryCategory::from_persisted(&row.category).ok_or_else(|| {
            TinaError::Other(format!(
                "categoria de memória desconhecida: {}",
                row.category
            ))
        })?;
        let source_kind = MemorySourceKind::from_persisted(&row.source_kind).ok_or_else(|| {
            TinaError::Other(format!(
                "origem de memória desconhecida: {}",
                row.source_kind
            ))
        })?;
        let status = MemoryStatus::from_persisted(&row.status).ok_or_else(|| {
            TinaError::Other(format!("estado de memória desconhecido: {}", row.status))
        })?;
        Ok(Self {
            id: row.id,
            employee_id: row.employee_id,
            installation_id: row.installation_id,
            company_id: row.company_id,
            category,
            content: row.content,
            source_kind,
            source_ref: row.source_ref,
            source_context: row.source_context,
            status,
            supersedes_id: row.supersedes_id,
            superseded_by: row.superseded_by,
            version: row.version,
            created_by: row.created_by,
            created_at: row.created_at,
            reviewed_by: row.reviewed_by,
            reviewed_at: row.reviewed_at,
            review_note: row.review_note,
            revoked_by: row.revoked_by,
            revoked_at: row.revoked_at,
            revocation_reason: row.revocation_reason,
        })
    }
}

const MEMORY_COLUMNS: &str = "m.id, m.employee_id, m.installation_id, m.company_id, \
    m.category, m.content, m.source_kind, m.source_ref, m.source_context, m.status, \
    m.supersedes_id, m.superseded_by, m.version, m.created_by, m.created_at, \
    m.reviewed_by, m.reviewed_at, m.review_note, m.revoked_by, m.revoked_at, \
    m.revocation_reason";

fn validate_actor(actor: &str, action: &str) -> Result<()> {
    if actor.trim().is_empty() {
        return Err(TinaError::Unauthorized(format!(
            "ator autenticado é obrigatório para {action} memória profissional"
        )));
    }
    Ok(())
}

fn validate_candidate(candidate: &NewMemoryCandidate<'_>) -> Result<()> {
    // Conteúdo e referência precisam de texto visível: só whitespace
    // ou só caracteres de formatação invisíveis (ZWSP, BOM…) não
    // valem como conteúdo nem como proveniência.
    if !has_visible_content(candidate.content) {
        return Err(TinaError::Validation(
            "conteúdo da memória é obrigatório".to_string(),
        ));
    }
    if candidate.content.len() > MAX_CONTENT_BYTES {
        return Err(TinaError::Validation(
            "conteúdo da memória excede o limite permitido".to_string(),
        ));
    }
    if !has_visible_content(candidate.source_ref) {
        return Err(TinaError::Validation(
            "proveniência é obrigatória: referência à origem ausente".to_string(),
        ));
    }
    if candidate.source_ref.len() > MAX_SOURCE_REF_BYTES {
        return Err(TinaError::Validation(
            "referência à origem excede o limite permitido".to_string(),
        ));
    }
    if let Some(context) = candidate.source_context {
        if context.len() > MAX_NOTE_BYTES {
            return Err(TinaError::Validation(
                "contexto da origem excede o limite permitido".to_string(),
            ));
        }
    }
    Ok(())
}

/// Valida e normaliza uma nota opcional (observação de revisão ou
/// motivo): acima do limite é erro de validação; nota sem conteúdo
/// visível (vazia, só com espaços ou só com caracteres invisíveis)
/// vira ausente (`None`), a mesma regra de `normalize_optional` da
/// camada pura — nota invisível gravada no histórico seria um
/// registro vazio disfarçado de texto. Devolve o texto a gravar.
fn validate_note<'a>(note: Option<&'a str>, label: &str) -> Result<Option<&'a str>> {
    if let Some(note) = note {
        if note.len() > MAX_NOTE_BYTES {
            return Err(TinaError::Validation(format!(
                "{label} excede o limite permitido"
            )));
        }
    }
    Ok(normalize_optional(note))
}

/// Repositório da memória profissional individual.
pub struct EmployeeMemoryRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> EmployeeMemoryRepository<'a> {
    /// Cria um novo repositório de memória profissional.
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Lista a memória **vigente** do funcionário: apenas entradas
    /// aprovadas. Candidatas, rejeitadas, revogadas e substituídas
    /// nunca aparecem aqui — aprendizado candidato não vira instrução
    /// até validação. Fora do escopo, o resultado é vazio.
    pub(crate) async fn list_current(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
    ) -> Result<Vec<EmployeeMemoryEntry>> {
        self.list_by_status(
            installation_id,
            company_id,
            employee_id,
            MemoryStatus::Approved,
        )
        .await
    }

    /// Lista as candidatas aguardando revisão supervisionada, da mais
    /// antiga para a mais recente (ordem da fila de revisão).
    pub(crate) async fn list_pending_review(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
    ) -> Result<Vec<EmployeeMemoryEntry>> {
        let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
            "SELECT {MEMORY_COLUMNS} FROM employee_memory_entries m \
             WHERE m.installation_id = ? AND m.company_id = ? AND m.employee_id = ? \
               AND m.status = 'candidate' \
             ORDER BY m.created_at ASC, m.rowid ASC"
        ))
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .fetch_all(self.pool)
        .await?;
        rows.into_iter().map(TryInto::try_into).collect()
    }

    /// Lista o histórico completo (todas as versões e decisões, da
    /// mais recente para a mais antiga), incluindo revogadas e
    /// substituídas. É a visão auditável da memória.
    pub(crate) async fn list_history(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
    ) -> Result<Vec<EmployeeMemoryEntry>> {
        let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
            "SELECT {MEMORY_COLUMNS} FROM employee_memory_entries m \
             WHERE m.installation_id = ? AND m.company_id = ? AND m.employee_id = ? \
             ORDER BY m.created_at DESC, m.rowid DESC"
        ))
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .fetch_all(self.pool)
        .await?;
        rows.into_iter().map(TryInto::try_into).collect()
    }

    /// Busca uma entrada pelo id dentro do escopo. Fora do escopo
    /// (outro funcionário, empresa ou instalação), retorna `None`:
    /// a existência da memória não vaza entre escopos.
    pub(crate) async fn get(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
    ) -> Result<Option<EmployeeMemoryEntry>> {
        let row: Option<MemoryRow> = sqlx::query_as(&format!(
            "SELECT {MEMORY_COLUMNS} FROM employee_memory_entries m \
             WHERE m.id = ? AND m.installation_id = ? AND m.company_id = ? \
               AND m.employee_id = ?"
        ))
        .bind(memory_id)
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .fetch_optional(self.pool)
        .await?;
        row.map(TryInto::try_into).transpose()
    }

    async fn list_by_status(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        status: MemoryStatus,
    ) -> Result<Vec<EmployeeMemoryEntry>> {
        let rows: Vec<MemoryRow> = sqlx::query_as(&format!(
            "SELECT {MEMORY_COLUMNS} FROM employee_memory_entries m \
             WHERE m.installation_id = ? AND m.company_id = ? AND m.employee_id = ? \
               AND m.status = ? \
             ORDER BY m.created_at DESC, m.rowid DESC"
        ))
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .bind(status.as_str())
        .fetch_all(self.pool)
        .await?;
        rows.into_iter().map(TryInto::try_into).collect()
    }

    /// Propõe um aprendizado candidato e devolve a identidade da
    /// entrada criada (estado `candidate`).
    ///
    /// A escrita só acontece se o funcionário pertencer à instalação
    /// e à empresa informadas (cadeia cargo → departamento → empresa
    /// → instalação); fora do escopo, retorna erro sem gravar nada.
    /// Correções (`supersedes_id`) devem apontar para uma entrada
    /// aprovada do mesmo funcionário e escopo — o banco rejeita
    /// vínculos entre memórias diferentes.
    pub(crate) async fn propose_candidate(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        actor: &str,
        candidate: NewMemoryCandidate<'_>,
    ) -> Result<String> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
        let outcome = Self::propose_in_tx(
            &mut conn,
            installation_id,
            company_id,
            employee_id,
            actor,
            &candidate,
        )
        .await;
        match outcome {
            Ok(id) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(id)
            }
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(error)
            }
        }
    }

    /// Variante com autoria transacional do proprietário: o evento de
    /// auditoria organizacional é atribuído ao proprietário verificado.
    ///
    /// O caminho do proprietário só registra a origem do
    /// proprietário: a proveniência só pode ser declarada por quem a
    /// produziu, então conversa, tarefa, sistema, importação ou o
    /// próprio funcionário não podem ser cunhados aqui. Esses
    /// aprendizados usarão [`Self::propose_candidate`] pelos
    /// caminhos próprios de extração, com ator e referência reais.
    pub(crate) async fn propose_candidate_as_owner(
        &self,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        employee_id: &str,
        candidate: NewMemoryCandidate<'_>,
    ) -> Result<String> {
        ensure_owner_source_kind(candidate.source_kind).map_err(TinaError::Validation)?;
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        let id = Self::propose_in_tx(
            &mut tx,
            installation_id,
            company_id,
            employee_id,
            owner_id,
            &candidate,
        )
        .await?;
        commit_owner_write(tx, installation_id).await?;
        Ok(id)
    }

    async fn propose_in_tx(
        conn: &mut SqliteConnection,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        actor: &str,
        candidate: &NewMemoryCandidate<'_>,
    ) -> Result<String> {
        validate_actor(actor, "registrar")?;
        validate_candidate(candidate)?;

        // Versão da cadeia: correção continua a numeração da versão
        // vigente substituída; registro novo começa em 1.
        let version: i64 = match candidate.supersedes_id {
            Some(previous_id) => {
                let previous: Option<(i64, String)> = sqlx::query_as(
                    "SELECT version, status FROM employee_memory_entries \
                     WHERE id = ? AND employee_id = ? AND installation_id = ? \
                       AND company_id = ?",
                )
                .bind(previous_id)
                .bind(employee_id)
                .bind(installation_id)
                .bind(company_id)
                .fetch_optional(&mut *conn)
                .await?;
                let (previous_version, previous_status) = previous.ok_or_else(|| {
                    TinaError::Validation(
                        "versão anterior não encontrada no escopo do funcionário".to_string(),
                    )
                })?;
                if previous_status != MemoryStatus::Approved.as_str() {
                    return Err(TinaError::Validation(
                        "correção só pode substituir uma memória vigente (aprovada)".to_string(),
                    ));
                }
                // Pré-checagem da sucessora viva: a migration 029
                // impede duas sucessoras vivas da mesma versão, mas
                // sem esta validação a falha chegaria como erro
                // genérico de banco. A trigger continua como última
                // defesa; aqui o diagnóstico é claro e acionável.
                let live_successor: Option<String> = sqlx::query_scalar(
                    "SELECT id FROM employee_memory_entries \
                     WHERE supersedes_id = ? AND status IN ('candidate', 'approved') \
                       AND employee_id = ? AND installation_id = ? AND company_id = ? \
                     LIMIT 1",
                )
                .bind(previous_id)
                .bind(employee_id)
                .bind(installation_id)
                .bind(company_id)
                .fetch_optional(&mut *conn)
                .await?;
                if live_successor.is_some() {
                    return Err(TinaError::Validation(
                        "já existe uma correção aguardando revisão para esta memória; \
                         aprove ou rejeite a correção pendente antes de propor outra"
                            .to_string(),
                    ));
                }
                previous_version + 1
            }
            None => 1,
        };

        // Contexto opcional só com caracteres invisíveis não é
        // contexto: grava como ausente (mesma regra da camada pura).
        let source_context = candidate
            .source_context
            .filter(|context| has_visible_content(context));

        let id = Uuid::new_v4().to_string();
        let result = sqlx::query(
            r#"
            INSERT INTO employee_memory_entries
                (id, employee_id, installation_id, company_id, category, content,
                 source_kind, source_ref, source_context, status, supersedes_id,
                 version, created_by)
            SELECT ?, e.id, c.installation_id, c.id, ?, ?, ?, ?, ?, 'candidate', ?, ?, ?
            FROM employees e
            JOIN positions p ON p.id = e.position_id
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE c.installation_id = ? AND c.id = ? AND e.id = ?
            "#,
        )
        .bind(&id)
        .bind(candidate.category.as_str())
        .bind(candidate.content)
        .bind(candidate.source_kind.as_str())
        .bind(candidate.source_ref)
        .bind(source_context)
        .bind(candidate.supersedes_id)
        .bind(version)
        .bind(actor)
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .execute(&mut *conn)
        .await?;

        if result.rows_affected() != 1 {
            return Err(TinaError::Other(
                "funcionário não encontrado no escopo informado".to_string(),
            ));
        }
        Ok(id)
    }

    /// Aprova uma candidata: ela se torna memória vigente. Se a
    /// candidata corrige uma versão anterior, a anterior passa a
    /// `superseded` na mesma transação.
    pub(crate) async fn approve(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        reviewer: &str,
        review_note: Option<&str>,
    ) -> Result<()> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
        let outcome = Self::approve_in_tx(
            &mut conn,
            installation_id,
            company_id,
            employee_id,
            memory_id,
            reviewer,
            review_note,
        )
        .await;
        match outcome {
            Ok(()) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(())
            }
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(error)
            }
        }
    }

    /// Variante com autoria transacional do proprietário.
    pub(crate) async fn approve_as_owner(
        &self,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        review_note: Option<&str>,
    ) -> Result<()> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        Self::approve_in_tx(
            &mut tx,
            installation_id,
            company_id,
            employee_id,
            memory_id,
            owner_id,
            review_note,
        )
        .await?;
        commit_owner_write(tx, installation_id).await
    }

    async fn approve_in_tx(
        conn: &mut SqliteConnection,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        reviewer: &str,
        review_note: Option<&str>,
    ) -> Result<()> {
        validate_actor(reviewer, "revisar")?;
        let review_note = validate_note(review_note, "observação da revisão")?;

        let supersedes_id: Option<Option<String>> = sqlx::query_scalar(
            "SELECT supersedes_id FROM employee_memory_entries \
             WHERE id = ? AND installation_id = ? AND company_id = ? \
               AND employee_id = ? AND status = 'candidate'",
        )
        .bind(memory_id)
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .fetch_optional(&mut *conn)
        .await?;
        let supersedes_id = supersedes_id.ok_or_else(|| {
            TinaError::Other(
                "candidata não encontrada no escopo informado ou já revisada".to_string(),
            )
        })?;

        // Supersessão bidirecional imposta no banco (migration 029): a
        // antecessora é substituída primeiro, apontando para esta
        // candidata, e só então a candidata é aprovada — tudo na mesma
        // transação, sem janela com duas vigentes da mesma cadeia. Se
        // qualquer passo falhar, a transação inteira é desfeita.
        if let Some(previous_id) = &supersedes_id {
            let superseded = sqlx::query(
                "UPDATE employee_memory_entries \
                 SET status = 'superseded', superseded_by = ? \
                 WHERE id = ? AND status = 'approved'",
            )
            .bind(memory_id)
            .bind(previous_id)
            .execute(&mut *conn)
            .await?;
            if superseded.rows_affected() != 1 {
                return Err(TinaError::Other(
                    "versão anterior não está mais vigente; aprovação cancelada".to_string(),
                ));
            }
        }

        let approved = sqlx::query(
            "UPDATE employee_memory_entries \
             SET status = 'approved', reviewed_by = ?, \
                 reviewed_at = datetime('now'), review_note = ? \
             WHERE id = ? AND status = 'candidate'",
        )
        .bind(reviewer)
        .bind(review_note)
        .bind(memory_id)
        .execute(&mut *conn)
        .await?;
        if approved.rows_affected() != 1 {
            return Err(TinaError::Other(
                "candidata não encontrada ou já revisada".to_string(),
            ));
        }
        Ok(())
    }

    /// Rejeita uma candidata na revisão supervisionada. A entrada
    /// permanece no histórico como `rejected` e nunca é utilizável.
    pub(crate) async fn reject(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        reviewer: &str,
        review_note: Option<&str>,
    ) -> Result<()> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
        let outcome = Self::reject_in_tx(
            &mut conn,
            installation_id,
            company_id,
            employee_id,
            memory_id,
            reviewer,
            review_note,
        )
        .await;
        match outcome {
            Ok(()) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(())
            }
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(error)
            }
        }
    }

    /// Variante com autoria transacional do proprietário.
    pub(crate) async fn reject_as_owner(
        &self,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        review_note: Option<&str>,
    ) -> Result<()> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        Self::reject_in_tx(
            &mut tx,
            installation_id,
            company_id,
            employee_id,
            memory_id,
            owner_id,
            review_note,
        )
        .await?;
        commit_owner_write(tx, installation_id).await
    }

    async fn reject_in_tx(
        conn: &mut SqliteConnection,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        reviewer: &str,
        review_note: Option<&str>,
    ) -> Result<()> {
        validate_actor(reviewer, "revisar")?;
        let review_note = validate_note(review_note, "observação da revisão")?;

        let rejected = sqlx::query(
            "UPDATE employee_memory_entries \
             SET status = 'rejected', reviewed_by = ?, \
                 reviewed_at = datetime('now'), review_note = ? \
             WHERE id = ? AND installation_id = ? AND company_id = ? \
               AND employee_id = ? AND status = 'candidate'",
        )
        .bind(reviewer)
        .bind(review_note)
        .bind(memory_id)
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .execute(&mut *conn)
        .await?;
        if rejected.rows_affected() != 1 {
            return Err(TinaError::Other(
                "candidata não encontrada no escopo informado ou já revisada".to_string(),
            ));
        }
        Ok(())
    }

    /// Revoga uma memória vigente, com motivo obrigatório. A entrada
    /// sai da leitura corrente imediatamente e permanece no histórico
    /// com autor, instante e motivo — revogação nunca apaga o passado.
    pub(crate) async fn revoke(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        actor: &str,
        reason: &str,
    ) -> Result<()> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
        let outcome = Self::revoke_in_tx(
            &mut conn,
            installation_id,
            company_id,
            employee_id,
            memory_id,
            actor,
            reason,
        )
        .await;
        match outcome {
            Ok(()) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(())
            }
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(error)
            }
        }
    }

    /// Variante com autoria transacional do proprietário.
    pub(crate) async fn revoke_as_owner(
        &self,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        reason: &str,
    ) -> Result<()> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        Self::revoke_in_tx(
            &mut tx,
            installation_id,
            company_id,
            employee_id,
            memory_id,
            owner_id,
            reason,
        )
        .await?;
        commit_owner_write(tx, installation_id).await
    }

    async fn revoke_in_tx(
        conn: &mut SqliteConnection,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        memory_id: &str,
        actor: &str,
        reason: &str,
    ) -> Result<()> {
        validate_actor(actor, "revogar")?;
        // Motivo só com whitespace ou só com caracteres invisíveis
        // (ZWSP, BOM…) não é motivo: a revogação exige texto visível
        // registrado no histórico.
        if !has_visible_content(reason) {
            return Err(TinaError::Validation(
                "motivo da revogação é obrigatório".to_string(),
            ));
        }
        // Só o limite de tamanho: o motivo já passou na regra de
        // conteúdo visível acima e é gravado como informado.
        let _ = validate_note(Some(reason), "motivo da revogação")?;

        let revoked = sqlx::query(
            "UPDATE employee_memory_entries \
             SET status = 'revoked', revoked_by = ?, \
                 revoked_at = datetime('now'), revocation_reason = ? \
             WHERE id = ? AND installation_id = ? AND company_id = ? \
               AND employee_id = ? AND status = 'approved'",
        )
        .bind(actor)
        .bind(reason)
        .bind(memory_id)
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .execute(&mut *conn)
        .await?;
        if revoked.rows_affected() != 1 {
            return Err(TinaError::Other(
                "memória vigente não encontrada no escopo informado".to_string(),
            ));
        }
        Ok(())
    }
}
