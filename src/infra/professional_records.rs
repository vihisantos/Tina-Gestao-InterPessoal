//! Repositório do currículo e prontuário profissional dos funcionários IA
//! (issue #57, migration 028).
//!
//! O prontuário é vinculado à matrícula permanente do funcionário
//! (`employees.id`, identidade imutável da migration 024 / issue #54):
//! transferências de cargo ou de departamento não criam um prontuário
//! novo nem apagam o anterior — o histórico acompanha a matrícula.
//!
//! Regras de domínio aplicadas aqui e reforçadas no banco:
//!
//! - **Escopo organizacional rigoroso:** toda leitura e escrita exige
//!   `installation_id` + `company_id` e resolve o funcionário pela cadeia
//!   cargo → departamento → empresa → instalação. Um prontuário nunca é
//!   visível nem gravável a partir de outra empresa ou instalação.
//! - **Evidência × declaração:** registros nascem como declaração
//!   (`claimed`). Só viram evidência (`verified`) com referência à
//!   comprovação (`evidence_ref`) — validação no repositório e CHECK no
//!   banco.
//! - **Versionamento append-only:** nada é editado ou apagado. O banco
//!   bloqueia UPDATE, DELETE e a reescrita via `INSERT OR REPLACE`.
//!   Correções e comprovações são novos registros com `supersedes_id`
//!   apontando para a versão anterior do mesmo funcionário; a versão
//!   vigente é a que não foi substituída.
//!
//! Este repositório é interno: quem chama deve ter autenticado e
//! autorizado o ator antes (autorização unificada no backend). O `actor`
//! registrado em `recorded_by` deve vir desse contexto autenticado,
//! nunca de entrada livre do cliente.

use sqlx::SqlitePool;
use uuid::Uuid;

use crate::error::{Result, TinaError};

/// Categorias aceitas no prontuário (espelha o CHECK da migration 028).
pub(crate) const PROFESSIONAL_RECORD_CATEGORIES: [&str; 9] = [
    "hiring",
    "qualification",
    "training",
    "specialty",
    "skill",
    "promotion",
    "transfer",
    "review",
    "termination",
];

/// Registro do prontuário profissional de um funcionário.
#[derive(Debug, sqlx::FromRow, serde::Serialize)]
pub(crate) struct ProfessionalRecord {
    /// Identidade do registro (versão).
    pub id: String,
    /// Matrícula permanente do funcionário dono do prontuário.
    pub employee_id: String,
    /// Categoria do registro (ver [`PROFESSIONAL_RECORD_CATEGORIES`]).
    pub category: String,
    /// Descrição do fato profissional registrado.
    pub description: String,
    /// Referência à comprovação, quando houver.
    pub evidence_ref: Option<String>,
    /// `claimed` (declaração) ou `verified` (evidência comprovada).
    pub evidence_status: String,
    /// Versão anterior substituída por este registro, se for correção.
    pub supersedes_id: Option<String>,
    /// Ator autenticado que registrou esta versão.
    pub recorded_by: String,
    /// Momento do registro.
    pub recorded_at: String,
}

/// Dados de um novo registro do prontuário.
///
/// Por padrão o registro é uma **declaração** (`claimed`): use
/// [`NewProfessionalRecord::claimed`]. Para registrar uma **evidência**,
/// use [`NewProfessionalRecord::verified`], que exige a referência à
/// comprovação. Correções e comprovações posteriores apontam para a
/// versão anterior com [`NewProfessionalRecord::superseding`].
pub(crate) struct NewProfessionalRecord<'a> {
    /// Categoria do registro.
    pub category: &'a str,
    /// Descrição do fato profissional.
    pub description: &'a str,
    /// Referência à comprovação (obrigatória para evidências).
    pub evidence_ref: Option<&'a str>,
    /// `claimed` ou `verified`.
    pub evidence_status: &'a str,
    /// Versão anterior substituída, quando for correção/comprovação.
    pub supersedes_id: Option<&'a str>,
}

impl<'a> NewProfessionalRecord<'a> {
    /// Novo registro como declaração (alegação ainda não comprovada).
    pub(crate) fn claimed(category: &'a str, description: &'a str) -> Self {
        Self {
            category,
            description,
            evidence_ref: None,
            evidence_status: "claimed",
            supersedes_id: None,
        }
    }

    /// Novo registro como evidência, com referência à comprovação.
    pub(crate) fn verified(category: &'a str, description: &'a str, evidence_ref: &'a str) -> Self {
        Self {
            category,
            description,
            evidence_ref: Some(evidence_ref),
            evidence_status: "verified",
            supersedes_id: None,
        }
    }

    /// Marca este registro como correção/comprovação da versão anterior.
    pub(crate) fn superseding(mut self, previous_record_id: &'a str) -> Self {
        self.supersedes_id = Some(previous_record_id);
        self
    }

    /// Valida o registro antes da escrita (o banco reforça as mesmas
    /// regras com CHECKs e triggers).
    fn validate(&self) -> Result<()> {
        if !PROFESSIONAL_RECORD_CATEGORIES.contains(&self.category) {
            return Err(TinaError::Validation(format!(
                "categoria de prontuário inválida: {}",
                self.category
            )));
        }
        if self.description.trim().is_empty() {
            return Err(TinaError::Validation(
                "descrição do registro de prontuário é obrigatória".to_string(),
            ));
        }
        match self.evidence_status {
            "claimed" => {}
            "verified" => {
                let has_ref = self
                    .evidence_ref
                    .map(|reference| !reference.trim().is_empty())
                    .unwrap_or(false);
                if !has_ref {
                    return Err(TinaError::Validation(
                        "evidência exige referência à comprovação".to_string(),
                    ));
                }
            }
            other => {
                return Err(TinaError::Validation(format!(
                    "estado de evidência inválido: {other}"
                )));
            }
        }
        Ok(())
    }
}

/// Repositório do prontuário profissional.
pub struct ProfessionalRecordRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> ProfessionalRecordRepository<'a> {
    /// Cria um novo repositório de prontuário profissional.
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Lista o histórico completo do prontuário (todas as versões, da
    /// mais recente para a mais antiga), restrito à instalação e à
    /// empresa informadas. Fora do escopo, o resultado é vazio: o
    /// prontuário de uma empresa nunca vaza para outra.
    pub(crate) async fn list_records(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
    ) -> Result<Vec<ProfessionalRecord>> {
        let records = sqlx::query_as::<_, ProfessionalRecord>(
            r#"
            SELECT r.id, r.employee_id, r.category, r.description,
                   r.evidence_ref, r.evidence_status, r.supersedes_id,
                   r.recorded_by, r.recorded_at
            FROM employee_professional_records r
            JOIN employees e ON e.id = r.employee_id
            JOIN positions p ON p.id = e.position_id
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE c.installation_id = ? AND c.id = ? AND e.id = ?
            ORDER BY r.recorded_at DESC, r.rowid DESC
            "#,
        )
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .fetch_all(self.pool)
        .await?;
        Ok(records)
    }

    /// Lista apenas as versões vigentes do prontuário: registros que
    /// ainda não foram substituídos por uma correção/comprovação. É a
    /// visão de "perfil atual" (especialidades, habilidades e formação
    /// vigentes) sobre o histórico versionado.
    pub(crate) async fn list_current_records(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
    ) -> Result<Vec<ProfessionalRecord>> {
        let records = sqlx::query_as::<_, ProfessionalRecord>(
            r#"
            SELECT r.id, r.employee_id, r.category, r.description,
                   r.evidence_ref, r.evidence_status, r.supersedes_id,
                   r.recorded_by, r.recorded_at
            FROM employee_professional_records r
            JOIN employees e ON e.id = r.employee_id
            JOIN positions p ON p.id = e.position_id
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE c.installation_id = ? AND c.id = ? AND e.id = ?
              AND NOT EXISTS (
                  SELECT 1 FROM employee_professional_records newer
                  WHERE newer.supersedes_id = r.id
              )
            ORDER BY r.recorded_at DESC, r.rowid DESC
            "#,
        )
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .fetch_all(self.pool)
        .await?;
        Ok(records)
    }

    /// Acrescenta um registro ao prontuário e devolve a identidade da
    /// nova versão.
    ///
    /// A escrita só acontece se o funcionário pertencer à instalação e
    /// à empresa informadas (resolvido pela cadeia cargo →
    /// departamento → empresa → instalação); fora do escopo, retorna
    /// erro de "não encontrado" sem gravar nada. Correções devem
    /// apontar para um registro do mesmo funcionário — o banco rejeita
    /// vínculos entre prontuários diferentes.
    pub(crate) async fn append_record(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        actor: &str,
        record: NewProfessionalRecord<'_>,
    ) -> Result<String> {
        if actor.trim().is_empty() {
            return Err(TinaError::Unauthorized(
                "ator autenticado é obrigatório para registrar no prontuário".to_string(),
            ));
        }
        record.validate()?;

        let id = Uuid::new_v4().to_string();
        let result = sqlx::query(
            r#"
            INSERT INTO employee_professional_records
                (id, employee_id, category, description, evidence_ref,
                 evidence_status, supersedes_id, recorded_by)
            SELECT ?, e.id, ?, ?, ?, ?, ?, ?
            FROM employees e
            JOIN positions p ON p.id = e.position_id
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE c.installation_id = ? AND c.id = ? AND e.id = ?
            "#,
        )
        .bind(&id)
        .bind(record.category)
        .bind(record.description)
        .bind(record.evidence_ref)
        .bind(record.evidence_status)
        .bind(record.supersedes_id)
        .bind(actor)
        .bind(installation_id)
        .bind(company_id)
        .bind(employee_id)
        .execute(self.pool)
        .await?;

        if result.rows_affected() != 1 {
            return Err(TinaError::Other(
                "funcionário não encontrado no escopo informado".to_string(),
            ));
        }
        Ok(id)
    }
}
