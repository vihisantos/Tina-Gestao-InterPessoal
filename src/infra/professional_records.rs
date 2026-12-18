//! Repositório do currículo e prontuário profissional dos funcionários IA
//! (issue #57, migrations 028 e 036).
//!
//! O prontuário é vinculado à matrícula permanente do funcionário
//! (`employees.id`, identidade imutável da migration 024 / issue #54):
//! transferências de cargo, de departamento ou de empresa não criam um
//! prontuário novo nem apagam o anterior — o histórico acompanha a
//! matrícula (decisão F2 do proprietário, 14/12/2026).
//!
//! Regras de domínio aplicadas aqui e reforçadas no banco:
//!
//! - **Origem imutável por registro:** cada registro guarda a empresa
//!   (e a instalação) em que o fato aconteceu
//!   (`origin_company_id`/`origin_installation_id`). Registros novos
//!   nascem com origem igual à empresa atual do funcionário
//!   (`origin_status = 'recorded'`, imposto por trigger na migration
//!   036). Registros legados só têm origem quando ela foi comprovada
//!   no upgrade (`legacy_proven`); sem comprovação, ficam
//!   `legacy_unproven`, com origem nula — nunca se atribui a empresa
//!   atual por suposição.
//! - **Visibilidade por escopo:** a leitura por escopo de empresa
//!   ([`Self::list_records`]) enxerga os registros do período daquela
//!   empresa — inclusive depois de o funcionário sair dela, porque o
//!   histórico pertence ao período e à empresa do fato. Registros
//!   `legacy_unproven` não têm período comprovável: são visíveis
//!   apenas para a empresa atual do funcionário, que é a custodiante
//!   do prontuário. O histórico completo, com todas as empresas
//!   ([`Self::list_full_history`]), é o caminho autorizado do
//!   proprietário, com consulta auditada na camada de uso. Uma
//!   terceira empresa nunca enxerga registros alheios.
//! - **Evidência × declaração:** registros nascem como declaração
//!   (`claimed`). Só viram evidência (`verified`) com referência à
//!   comprovação (`evidence_ref`) — validação no repositório e CHECK no
//!   banco.
//! - **Versionamento append-only:** nada é editado ou apagado. O banco
//!   bloqueia UPDATE, DELETE e a reescrita via `INSERT OR REPLACE`.
//!   Correções e comprovações são novos registros com `supersedes_id`
//!   apontando para a versão anterior do mesmo funcionário (a cadeia
//!   pode atravessar empresas; cada versão mantém a sua origem); a
//!   versão vigente é a que não foi substituída.
//! - **Transferência entre empresas:** [`Self::transfer_employee`]
//!   move a matrícula para um cargo de outra empresa da mesma
//!   instalação em uma única transação: atualiza o cargo, registra a
//!   movimentação, grava o fato em `employee_company_transfers`,
//!   encerra o vínculo com o superior da empresa de origem (com
//!   histórico) e acrescenta o registro `transfer` ao prontuário,
//!   com origem na empresa destino e evidência referenciando o
//!   registro da transferência. Transferência com subordinados é
//!   recusada: os vínculos precisam ser reorganizados antes, para
//!   nenhum funcionário ficar respondendo a um superior de outra
//!   empresa.
//! - **Auditoria:** criação de registro e transferência geram eventos
//!   em `organizational_audit_events` por triggers da migration 036,
//!   na mesma transação. As variantes `*_as_owner` executam a escrita
//!   na transação de autoria verificada do proprietário, para a
//!   trilha atribuir o evento corretamente. Consultas ao prontuário
//!   são auditadas na camada de uso (`TinaApp`).
//!
//! Este repositório é interno: quem chama deve ter autenticado e
//! autorizado o ator antes (autorização unificada no backend). O
//! `actor` registrado em `recorded_by`/`transferred_by` deve vir desse
//! contexto autenticado, nunca de entrada livre do cliente.

use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use crate::core::hierarchy::HierarchyOperation;
use crate::core::memory::has_visible_content;
use crate::error::{Result, TinaError};
use crate::infra::audit::{begin_owner_write, begin_owner_write_immediate, commit_owner_write};
use crate::infra::hierarchy::HierarchyRepository;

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
#[serde(rename_all = "camelCase")]
pub struct ProfessionalRecord {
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
    /// Empresa em que o fato aconteceu; nula apenas em registros
    /// legados sem origem comprovável.
    pub origin_company_id: Option<String>,
    /// Nome da empresa de origem, quando comprovável.
    pub origin_company_name: Option<String>,
    /// Instalação da empresa de origem; nula apenas em legados sem
    /// origem comprovável.
    pub origin_installation_id: Option<String>,
    /// `recorded`, `legacy_proven` ou `legacy_unproven` (migration
    /// 036).
    pub origin_status: String,
    /// `true` quando esta é a versão vigente (nenhuma correção a
    /// substituiu ainda).
    pub is_current: bool,
}

/// Transferência de um funcionário entre empresas da mesma
/// instalação, com os nomes resolvidos para apresentação.
#[derive(Debug, sqlx::FromRow, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanyTransfer {
    /// Identidade do registro da transferência.
    pub id: String,
    /// Matrícula permanente do funcionário transferido.
    pub employee_id: String,
    /// Instalação da transferência.
    pub installation_id: String,
    /// Empresa de origem.
    pub from_company_id: String,
    /// Nome da empresa de origem.
    pub from_company_name: String,
    /// Empresa destino.
    pub to_company_id: String,
    /// Nome da empresa destino.
    pub to_company_name: String,
    /// Cargo ocupado na empresa de origem.
    pub from_position_id: String,
    /// Nome do cargo de origem.
    pub from_position_name: String,
    /// Cargo ocupado na empresa destino.
    pub to_position_id: String,
    /// Nome do cargo destino.
    pub to_position_name: String,
    /// Motivo registrado da transferência.
    pub reason: String,
    /// Ator autenticado que executou a transferência.
    pub transferred_by: String,
    /// Momento da transferência.
    pub transferred_at: String,
}

/// Cargo de outra empresa disponível como destino de transferência.
#[derive(Debug, sqlx::FromRow, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferTarget {
    /// Cargo destino.
    pub position_id: String,
    /// Nome do cargo destino.
    pub position: String,
    /// Departamento do cargo destino.
    pub department_id: String,
    /// Nome do departamento destino.
    pub department: String,
    /// Empresa destino.
    pub company_id: String,
    /// Nome da empresa destino.
    pub company: String,
}

/// Dados de um novo registro do prontuário.
///
/// Por padrão o registro é uma **declaração** (`claimed`): use
/// [`NewProfessionalRecord::claimed`]. Para registrar uma **evidência**,
/// use [`NewProfessionalRecord::verified`], que exige a referência à
/// comprovação. Correções e comprovações posteriores apontam para a
/// versão anterior com [`NewProfessionalRecord::superseding`]. A
/// empresa de origem não faz parte do pedido: ela é resolvida pela
/// cadeia do funcionário no momento da escrita.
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
        if !has_visible_content(self.description) {
            return Err(TinaError::Validation(
                "descrição do registro de prontuário é obrigatória".to_string(),
            ));
        }
        match self.evidence_status {
            "claimed" => {}
            "verified" => {
                let has_ref = self.evidence_ref.map(has_visible_content).unwrap_or(false);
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

const RECORD_COLUMNS: &str = "r.id, r.employee_id, r.category, r.description, \
    r.evidence_ref, r.evidence_status, r.supersedes_id, r.recorded_by, r.recorded_at, \
    r.origin_company_id, oc.name AS origin_company_name, r.origin_installation_id, \
    r.origin_status, \
    NOT EXISTS (SELECT 1 FROM employee_professional_records newer \
                WHERE newer.supersedes_id = r.id) AS is_current";

const RECORD_FROM: &str = "FROM employee_professional_records r \
    JOIN employees e ON e.id = r.employee_id \
    JOIN positions p ON p.id = e.position_id \
    JOIN departments d ON d.id = p.department_id \
    JOIN companies c ON c.id = d.company_id \
    LEFT JOIN companies oc ON oc.id = r.origin_company_id";

/// Condição de visibilidade por escopo de empresa: registros do
/// período da empresa consultada, mais os legados sem origem
/// comprovável quando a empresa consultada é a atual do funcionário.
const SCOPED_VISIBILITY: &str = "(r.origin_company_id = ? \
    OR (r.origin_status = 'legacy_unproven' AND c.id = ?))";

/// Repositório do prontuário profissional.
pub struct ProfessionalRecordRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> ProfessionalRecordRepository<'a> {
    /// Cria um novo repositório de prontuário profissional.
    pub(crate) fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Lista o histórico visível para uma empresa (da mais recente
    /// para a mais antiga): os registros do período daquela empresa,
    /// mais os legados sem origem comprovável quando ela é a empresa
    /// atual do funcionário. Fora do escopo, o resultado é vazio: o
    /// prontuário de um período nunca vaza para outra empresa.
    pub(crate) async fn list_records(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
    ) -> Result<Vec<ProfessionalRecord>> {
        let records = sqlx::query_as::<_, ProfessionalRecord>(&format!(
            "SELECT {RECORD_COLUMNS} {RECORD_FROM} \
             WHERE c.installation_id = ? AND e.id = ? AND {SCOPED_VISIBILITY} \
             ORDER BY r.recorded_at DESC, r.rowid DESC"
        ))
        .bind(installation_id)
        .bind(employee_id)
        .bind(company_id)
        .bind(company_id)
        .fetch_all(self.pool)
        .await?;
        Ok(records)
    }

    /// Lista as versões vigentes visíveis para uma empresa: registros
    /// do período daquela empresa que ainda não foram substituídos por
    /// uma correção/comprovação. É a visão de "perfil do período"
    /// sobre o histórico versionado.
    pub(crate) async fn list_current_records(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
    ) -> Result<Vec<ProfessionalRecord>> {
        let records = sqlx::query_as::<_, ProfessionalRecord>(&format!(
            "SELECT {RECORD_COLUMNS} {RECORD_FROM} \
             WHERE c.installation_id = ? AND e.id = ? AND {SCOPED_VISIBILITY} \
               AND NOT EXISTS ( \
                   SELECT 1 FROM employee_professional_records newer \
                   WHERE newer.supersedes_id = r.id \
               ) \
             ORDER BY r.recorded_at DESC, r.rowid DESC"
        ))
        .bind(installation_id)
        .bind(employee_id)
        .bind(company_id)
        .bind(company_id)
        .fetch_all(self.pool)
        .await?;
        Ok(records)
    }

    /// Lista o histórico completo do prontuário (todas as versões e
    /// todas as empresas, da mais recente para a mais antiga), com a
    /// empresa de origem de cada registro. É a visão do caminho
    /// autorizado do proprietário; quem chama é responsável por
    /// autorizar e auditar a consulta.
    pub(crate) async fn list_full_history(
        &self,
        installation_id: &str,
        employee_id: &str,
    ) -> Result<Vec<ProfessionalRecord>> {
        let records = sqlx::query_as::<_, ProfessionalRecord>(&format!(
            "SELECT {RECORD_COLUMNS} {RECORD_FROM} \
             WHERE c.installation_id = ? AND e.id = ? \
             ORDER BY r.recorded_at DESC, r.rowid DESC"
        ))
        .bind(installation_id)
        .bind(employee_id)
        .fetch_all(self.pool)
        .await?;
        Ok(records)
    }

    /// Lista as versões vigentes do histórico completo: o perfil
    /// atual da pessoa (especialidades, habilidades e formação
    /// vigentes), com a empresa de origem de cada registro.
    pub(crate) async fn list_current_full_history(
        &self,
        installation_id: &str,
        employee_id: &str,
    ) -> Result<Vec<ProfessionalRecord>> {
        let records = sqlx::query_as::<_, ProfessionalRecord>(&format!(
            "SELECT {RECORD_COLUMNS} {RECORD_FROM} \
             WHERE c.installation_id = ? AND e.id = ? \
               AND NOT EXISTS ( \
                   SELECT 1 FROM employee_professional_records newer \
                   WHERE newer.supersedes_id = r.id \
               ) \
             ORDER BY r.recorded_at DESC, r.rowid DESC"
        ))
        .bind(installation_id)
        .bind(employee_id)
        .fetch_all(self.pool)
        .await?;
        Ok(records)
    }

    /// Busca um registro pelo id dentro do escopo do funcionário.
    /// Fora do escopo (outro funcionário ou instalação), retorna
    /// `None`: a existência do registro não vaza entre escopos.
    pub(crate) async fn get_record(
        &self,
        installation_id: &str,
        employee_id: &str,
        record_id: &str,
    ) -> Result<Option<ProfessionalRecord>> {
        let record = sqlx::query_as::<_, ProfessionalRecord>(&format!(
            "SELECT {RECORD_COLUMNS} {RECORD_FROM} \
             WHERE c.installation_id = ? AND e.id = ? AND r.id = ?"
        ))
        .bind(installation_id)
        .bind(employee_id)
        .bind(record_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(record)
    }

    /// Acrescenta um registro ao prontuário e devolve a identidade da
    /// nova versão, com a empresa de origem resolvida pela cadeia do
    /// funcionário no momento da escrita.
    ///
    /// A escrita só acontece se o funcionário pertencer à instalação
    /// e à empresa informadas (resolvido pela cadeia cargo →
    /// departamento → empresa → instalação); fora do escopo, retorna
    /// erro de "não encontrado" sem gravar nada. Correções devem
    /// apontar para um registro do mesmo funcionário — o banco
    /// rejeita vínculos entre prontuários diferentes.
    pub(crate) async fn append_record(
        &self,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        actor: &str,
        record: NewProfessionalRecord<'_>,
    ) -> Result<String> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
        let outcome = Self::append_in_tx(
            &mut conn,
            installation_id,
            company_id,
            employee_id,
            actor,
            &record,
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
    /// auditoria organizacional é atribuído ao proprietário
    /// verificado.
    pub(crate) async fn append_record_as_owner(
        &self,
        installation_id: &str,
        owner_id: &str,
        company_id: &str,
        employee_id: &str,
        record: NewProfessionalRecord<'_>,
    ) -> Result<String> {
        let mut tx = begin_owner_write(self.pool, installation_id, owner_id).await?;
        let id = Self::append_in_tx(
            &mut tx,
            installation_id,
            company_id,
            employee_id,
            owner_id,
            &record,
        )
        .await?;
        commit_owner_write(tx, installation_id).await?;
        Ok(id)
    }

    async fn append_in_tx(
        conn: &mut SqliteConnection,
        installation_id: &str,
        company_id: &str,
        employee_id: &str,
        actor: &str,
        record: &NewProfessionalRecord<'_>,
    ) -> Result<String> {
        if !has_visible_content(actor) {
            return Err(TinaError::Unauthorized(
                "ator autenticado é obrigatório para registrar no prontuário".to_string(),
            ));
        }
        record.validate()?;

        // Correção precisa apontar para um registro do mesmo
        // funcionário; a pré-checagem dá um diagnóstico claro e o
        // trigger da migration 028 continua como última defesa.
        if let Some(previous_id) = record.supersedes_id {
            let target: Option<String> = sqlx::query_scalar(
                "SELECT id FROM employee_professional_records \
                 WHERE id = ? AND employee_id = ?",
            )
            .bind(previous_id)
            .bind(employee_id)
            .fetch_optional(&mut *conn)
            .await?;
            if target.is_none() {
                return Err(TinaError::Validation(
                    "versão anterior não encontrada no prontuário deste funcionário".to_string(),
                ));
            }
        }

        let id = Uuid::new_v4().to_string();
        let result = sqlx::query(
            r#"
            INSERT INTO employee_professional_records
                (id, employee_id, category, description, evidence_ref,
                 evidence_status, supersedes_id, recorded_by,
                 origin_company_id, origin_installation_id, origin_status)
            SELECT ?, e.id, ?, ?, ?, ?, ?, ?, c.id, c.installation_id, 'recorded'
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
        .execute(&mut *conn)
        .await?;

        if result.rows_affected() != 1 {
            return Err(TinaError::Other(
                "funcionário não encontrado no escopo informado".to_string(),
            ));
        }
        Ok(id)
    }

    /// Transfere um funcionário para um cargo de outra empresa da
    /// mesma instalação, preservando integralmente o prontuário e as
    /// origens dos registros existentes.
    ///
    /// Em uma única transação: valida escopo e estados, encerra o
    /// vínculo com o superior da empresa de origem (com histórico),
    /// atualiza o cargo, registra a movimentação de cargo, grava o
    /// fato em `employee_company_transfers` e acrescenta o registro
    /// `transfer` ao prontuário (origem na empresa destino, evidência
    /// referenciando o registro da transferência). Funcionário com
    /// subordinados não é transferido: os vínculos de supervisão
    /// precisam ser reorganizados antes. Revisões de execução
    /// ativas tiradas de escopo pela transferência (issue #158) são
    /// encerradas pelo sistema na mesma transação, sem entrega —
    /// a transferência não é bloqueada por uma revisão pendente.
    pub(crate) async fn transfer_employee(
        &self,
        installation_id: &str,
        employee_id: &str,
        to_position_id: &str,
        reason: &str,
        actor: &str,
    ) -> Result<CompanyTransfer> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
        let outcome = Self::transfer_in_tx(
            &mut conn,
            installation_id,
            employee_id,
            to_position_id,
            reason,
            actor,
        )
        .await;
        match outcome {
            Ok(transfer) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(transfer)
            }
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(error)
            }
        }
    }

    /// Variante com autoria transacional do proprietário: os eventos
    /// de auditoria da transferência são atribuídos ao proprietário
    /// verificado.
    pub(crate) async fn transfer_employee_as_owner(
        &self,
        installation_id: &str,
        owner_id: &str,
        employee_id: &str,
        to_position_id: &str,
        reason: &str,
    ) -> Result<CompanyTransfer> {
        let mut tx = begin_owner_write_immediate(self.pool, installation_id, owner_id).await?;
        let transfer = Self::transfer_in_tx(
            &mut tx,
            installation_id,
            employee_id,
            to_position_id,
            reason,
            owner_id,
        )
        .await?;
        commit_owner_write(tx, installation_id).await?;
        Ok(transfer)
    }

    async fn transfer_in_tx(
        conn: &mut SqliteConnection,
        installation_id: &str,
        employee_id: &str,
        to_position_id: &str,
        reason: &str,
        actor: &str,
    ) -> Result<CompanyTransfer> {
        if !has_visible_content(actor) {
            return Err(TinaError::Unauthorized(
                "ator autenticado é obrigatório para transferir entre empresas".to_string(),
            ));
        }
        if !has_visible_content(reason) {
            return Err(TinaError::Validation(
                "motivo da transferência é obrigatório".to_string(),
            ));
        }
        let reason = reason.trim();

        // Estado atual do funcionário dentro da instalação.
        let current: Option<(String, String, Option<String>, String, String, String)> =
            sqlx::query_as(
                r#"
                SELECT e.position_id, e.status, e.supervisor_id,
                       p.department_id, d.company_id, c.name
                FROM employees e
                JOIN positions p ON p.id = e.position_id
                JOIN departments d ON d.id = p.department_id
                JOIN companies c ON c.id = d.company_id
                WHERE e.id = ? AND c.installation_id = ?
                "#,
            )
            .bind(employee_id)
            .bind(installation_id)
            .fetch_optional(&mut *conn)
            .await?;
        let (
            from_position_id,
            status,
            supervisor_id,
            from_department_id,
            from_company_id,
            from_company_name,
        ) = current.ok_or_else(|| {
            TinaError::Other("funcionário não encontrado no escopo informado".to_string())
        })?;
        if status != "active" {
            return Err(TinaError::Validation(
                "funcionário inativo não pode ser transferido entre empresas".to_string(),
            ));
        }

        // Destino: cargo e departamento ativos de empresa ativa da
        // mesma instalação, diferente da empresa atual.
        let target: Option<(String, String, String)> = sqlx::query_as(
            r#"
            SELECT p.department_id, d.company_id, c.name
            FROM positions p
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE p.id = ? AND p.status = 'active' AND d.status = 'active'
              AND c.status = 'active' AND c.installation_id = ?
            "#,
        )
        .bind(to_position_id)
        .bind(installation_id)
        .fetch_optional(&mut *conn)
        .await?;
        let (to_department_id, to_company_id, to_company_name) = target.ok_or_else(|| {
            TinaError::Validation(
                "cargo destino não encontrado, inativo ou fora da instalação".to_string(),
            )
        })?;
        if to_company_id == from_company_id {
            return Err(TinaError::Validation(
                "o cargo destino pertence à mesma empresa; para mudar de cargo dentro da empresa, use a alteração de cargo".to_string(),
            ));
        }

        // Nenhum funcionário pode ficar respondendo a um superior de
        // outra empresa: subordinados precisam ser reorganizados
        // antes da transferência.
        let subordinates: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM employees WHERE supervisor_id = ?")
                .bind(employee_id)
                .fetch_one(&mut *conn)
                .await?;
        if subordinates > 0 {
            return Err(TinaError::Validation(
                "o funcionário tem subordinados; reorganize os vínculos de supervisão antes de transferir entre empresas".to_string(),
            ));
        }

        // O vínculo com o superior da empresa de origem é encerrado
        // com histórico: superior e subordinado precisam pertencer à
        // mesma empresa.
        if let Some(previous_supervisor_id) = &supervisor_id {
            HierarchyRepository::update_supervisor(conn, employee_id, None).await?;
            HierarchyRepository::insert_history(
                conn,
                employee_id,
                Some(previous_supervisor_id),
                None,
                HierarchyOperation::Removed,
                Some(reason),
                Some(actor),
            )
            .await?;
        }

        // Nova posição atual e movimentação de cargo (mesmo padrão do
        // serviço de movimentação).
        let updated = sqlx::query(
            "UPDATE employees SET position_id = ?, updated_at = datetime('now') WHERE id = ?",
        )
        .bind(to_position_id)
        .bind(employee_id)
        .execute(&mut *conn)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(TinaError::Other("funcionário não encontrado".to_string()));
        }
        sqlx::query(
            r#"
            INSERT INTO employee_assignment_history
                (id, employee_id, previous_position_id, new_position_id,
                 previous_department_id, new_department_id,
                 reason, author_id, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, datetime('now'))
            "#,
        )
        .bind(Uuid::new_v4().to_string())
        .bind(employee_id)
        .bind(&from_position_id)
        .bind(to_position_id)
        .bind(&from_department_id)
        .bind(&to_department_id)
        .bind(reason)
        .bind(actor)
        .execute(&mut *conn)
        .await?;

        // Fato da transferência entre empresas.
        let transfer_id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO employee_company_transfers
                (id, employee_id, installation_id, from_company_id, to_company_id,
                 from_position_id, to_position_id, reason, transferred_by)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&transfer_id)
        .bind(employee_id)
        .bind(installation_id)
        .bind(&from_company_id)
        .bind(&to_company_id)
        .bind(&from_position_id)
        .bind(to_position_id)
        .bind(reason)
        .bind(actor)
        .execute(&mut *conn)
        .await?;

        // Registro no prontuário: o fato da transferência, com origem
        // na empresa destino (a cadeia já resolve para ela) e
        // evidência referenciando o registro da transferência. Os
        // registros anteriores não são tocados: histórico e origens
        // permanecem como estavam.
        let description = format!(
            "Transferência de {from_company_name} para {to_company_name}. Motivo: {reason}"
        );
        let evidence_ref = format!("employee_company_transfers:{transfer_id}");
        Self::append_in_tx(
            conn,
            installation_id,
            &to_company_id,
            employee_id,
            actor,
            &NewProfessionalRecord::verified("transfer", &description, &evidence_ref),
        )
        .await?;

        // Revisões de execução ativas que esta transferência tira
        // de escopo (issue #158): a revisão do funcionário
        // transferido e as revisões delegadas por ele são
        // encerradas pelo sistema na mesma transação, fail-closed
        // e sem entrega, liberando cada funcionário revisado na
        // empresa atual. A transferência não é bloqueada por uma
        // revisão pendente, e nenhuma revisão fica sem saída por
        // causa dela; o prontuário e as origens não são tocados.
        crate::infra::execution_review::close_active_reviews_on_transfer(conn, employee_id).await?;

        Self::get_transfer_in_tx(conn, installation_id, employee_id, &transfer_id).await
    }

    async fn get_transfer_in_tx(
        conn: &mut SqliteConnection,
        installation_id: &str,
        employee_id: &str,
        transfer_id: &str,
    ) -> Result<CompanyTransfer> {
        let transfer = sqlx::query_as::<_, CompanyTransfer>(
            r#"
            SELECT t.id, t.employee_id, t.installation_id,
                   t.from_company_id, fc.name AS from_company_name,
                   t.to_company_id, tc.name AS to_company_name,
                   t.from_position_id, fp.name AS from_position_name,
                   t.to_position_id, tp.name AS to_position_name,
                   t.reason, t.transferred_by, t.transferred_at
            FROM employee_company_transfers t
            JOIN companies fc ON fc.id = t.from_company_id
            JOIN companies tc ON tc.id = t.to_company_id
            JOIN positions fp ON fp.id = t.from_position_id
            JOIN positions tp ON tp.id = t.to_position_id
            WHERE t.id = ? AND t.installation_id = ? AND t.employee_id = ?
            "#,
        )
        .bind(transfer_id)
        .bind(installation_id)
        .bind(employee_id)
        .fetch_optional(&mut *conn)
        .await?;
        transfer.ok_or_else(|| {
            TinaError::Other("transferência não localizada após o registro".to_string())
        })
    }

    /// Lista as transferências entre empresas de um funcionário (da
    /// mais recente para a mais antiga), restrito à instalação.
    pub(crate) async fn list_transfers(
        &self,
        installation_id: &str,
        employee_id: &str,
    ) -> Result<Vec<CompanyTransfer>> {
        let transfers = sqlx::query_as::<_, CompanyTransfer>(
            r#"
            SELECT t.id, t.employee_id, t.installation_id,
                   t.from_company_id, fc.name AS from_company_name,
                   t.to_company_id, tc.name AS to_company_name,
                   t.from_position_id, fp.name AS from_position_name,
                   t.to_position_id, tp.name AS to_position_name,
                   t.reason, t.transferred_by, t.transferred_at
            FROM employee_company_transfers t
            JOIN companies fc ON fc.id = t.from_company_id
            JOIN companies tc ON tc.id = t.to_company_id
            JOIN positions fp ON fp.id = t.from_position_id
            JOIN positions tp ON tp.id = t.to_position_id
            JOIN employees e ON e.id = t.employee_id
            JOIN positions ep ON ep.id = e.position_id
            JOIN departments ed ON ed.id = ep.department_id
            JOIN companies ec ON ec.id = ed.company_id
            WHERE t.installation_id = ? AND t.employee_id = ? AND ec.installation_id = ?
            ORDER BY t.transferred_at DESC, t.rowid DESC
            "#,
        )
        .bind(installation_id)
        .bind(employee_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;
        Ok(transfers)
    }

    /// Lista os cargos ativos de outras empresas da instalação que
    /// podem receber o funcionário em uma transferência. Com
    /// instalação divergente da do funcionário, retorna vazio —
    /// mesmo padrão de `list_transfers`.
    pub(crate) async fn list_transfer_targets(
        &self,
        installation_id: &str,
        employee_id: &str,
    ) -> Result<Vec<TransferTarget>> {
        let targets = sqlx::query_as::<_, TransferTarget>(
            r#"
            SELECT p.id AS position_id, p.name AS position,
                   d.id AS department_id, d.name AS department,
                   c.id AS company_id, c.name AS company
            FROM positions p
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            JOIN employees e ON e.id = ?
            JOIN positions ep ON ep.id = e.position_id
            JOIN departments ed ON ed.id = ep.department_id
            JOIN companies ec ON ec.id = ed.company_id
            WHERE c.installation_id = ? AND ec.installation_id = ?
              AND c.id <> ed.company_id
              AND p.status = 'active' AND d.status = 'active' AND c.status = 'active'
            ORDER BY c.name, c.id, d.name, d.id, p.name, p.id
            "#,
        )
        .bind(employee_id)
        .bind(installation_id)
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;
        Ok(targets)
    }
}
