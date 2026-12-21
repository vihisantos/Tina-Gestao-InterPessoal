//! Serviço de estado operacional e cadeia de responsabilidade (issue #61).
//!
//! # Fonte de verdade
//!
//! O estado atual é derivado da transição mais recente de
//! `employee_operational_events` (migration 031); não há coluna de estado
//! mutável. Transições usam `BEGIN IMMEDIATE`, como a hierarquia: o lock
//! de escrita é adquirido antes de ler o estado atual, então duas
//! transições simultâneas são serializadas e a segunda valida contra o
//! estado já confirmado pela primeira. A validação da matriz de
//! transições, do gate cadastral e do vínculo com a delegação acontece
//! na mesma transação da inserção do evento; os triggers da migration
//! 031 repetem as garantias estruturais como defesa em profundidade.
//!
//! # Escopo
//!
//! Toda operação recebe `company_id` e resolve o funcionário pela cadeia
//! cargo → departamento → empresa (→ instalação). Funcionário de outra
//! empresa ou instalação é indistinguível de inexistente.

use sqlx::sqlite::SqlitePool;
use sqlx::SqliteConnection;
use uuid::Uuid;

use crate::core::operational_state::{
    delegation_link_allowed, delegation_status_label_pt, OperationalRecoveryReport,
    OperationalSnapshot, OperationalState, OperationalTransition, ResponsibilityLink,
    ResponsibilityResolution, TransitionOrigin,
};
use crate::error::{Result, TinaError};

/// Limite defensivo de profundidade da cadeia de supervisão.
///
/// A CTE da cadeia já encerra ciclos pelo caminho visitado; este teto
/// é apenas uma segunda barreira contra laço infinito em dados
/// legados, não um limite funcional da organização (mesmo valor da
/// hierarquia).
const RECURSION_GUARD: i64 = 10_000;

/// Erros tipados das regras de estado operacional.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OperationalStateError {
    /// Funcionário inexistente ou fora do escopo da empresa.
    #[error("funcionário não encontrado ou fora do escopo da empresa")]
    EmployeeUnavailable,
    /// Transição fora da matriz permitida (inclui salto proibido e
    /// transição para o mesmo estado).
    #[error("transição operacional inválida: de {from} para {to}")]
    InvalidTransition {
        /// Estado atual.
        from: OperationalState,
        /// Estado solicitado.
        to: OperationalState,
    },
    /// Funcionário cadastralmente inativo não entra em estados ativos.
    #[error("funcionário inativo não pode entrar em estado operacional ativo")]
    EmployeeInactive,
    /// Toda transição exige motivo registrado.
    #[error("motivo da transição é obrigatório")]
    ReasonRequired,
    /// Delegação inexistente ou não executada por este funcionário.
    #[error("delegação não encontrada ou não executada por este funcionário")]
    DelegationUnavailable,
    /// Delegação informada difere da vinculada à execução em
    /// andamento: o elo delegação → execução → revisão → aprovação
    /// é um só e não pode ser trocado na saída.
    #[error("delegação informada difere da delegação vinculada à execução em andamento")]
    DelegationLinkMismatch,
    /// Delegação em estado final que não sustenta esta transição
    /// (ver `delegation_link_allowed`).
    #[error("delegação {0} não pode ser vinculada a esta transição")]
    DelegationClosed(&'static str),
    /// Funcionário bloqueado para execução no estado atual.
    #[error("funcionário bloqueado para execução no estado {0}")]
    Blocked(OperationalState),
    /// Há uma revisão de execução pendente (issue #158): aprovar ou
    /// liberar pela fila genérica furaria a decisão da revisão e
    /// entregaria (ou descartaria) o resultado retido sem o evento
    /// assinado da decisão.
    #[error("funcionário com revisão de execução pendente: decida a revisão antes de aprovar ou liberar")]
    ReviewPendingDecision,
}

impl From<OperationalStateError> for TinaError {
    fn from(error: OperationalStateError) -> Self {
        TinaError::Validation(error.to_string())
    }
}

/// Escopo organizacional resolvido de um funcionário.
#[derive(sqlx::FromRow, Debug)]
struct EmployeeScope {
    id: String,
    status: String,
    position_id: String,
    department_id: String,
    company_id: String,
    installation_id: String,
}

impl EmployeeScope {
    fn cadastral_active(&self) -> bool {
        self.status == "active"
    }

    /// Estado derivado do cadastro, usado apenas no registro inicial de
    /// funcionários sem eventos (legado anterior à migration 031).
    fn derived_initial_state(&self) -> OperationalState {
        if self.cadastral_active() {
            OperationalState::Available
        } else {
            OperationalState::Terminated
        }
    }
}

/// Linha de `employee_operational_events`.
#[derive(sqlx::FromRow, Debug)]
struct EventRecord {
    id: String,
    employee_id: String,
    installation_id: String,
    company_id: String,
    previous_state: Option<String>,
    new_state: String,
    origin: String,
    reason: String,
    actor_id: Option<String>,
    delegation_id: Option<String>,
    responsible_id: Option<String>,
    position_id: Option<String>,
    department_id: Option<String>,
    occurred_at: String,
}

impl EventRecord {
    fn into_transition(self) -> OperationalTransition {
        OperationalTransition {
            id: self.id,
            employee_id: self.employee_id,
            installation_id: self.installation_id,
            company_id: self.company_id,
            previous_state: self
                .previous_state
                .as_deref()
                .and_then(OperationalState::from_db),
            new_state: OperationalState::from_db(&self.new_state)
                .unwrap_or(OperationalState::Terminated),
            origin: TransitionOrigin::from_db(&self.origin).unwrap_or(TransitionOrigin::System),
            reason: self.reason,
            actor_id: self.actor_id,
            delegation_id: self.delegation_id,
            responsible_id: self.responsible_id,
            position_id: self.position_id,
            department_id: self.department_id,
            occurred_at: self.occurred_at,
        }
    }
}

const EVENT_COLUMNS: &str = "id, employee_id, installation_id, company_id, previous_state, \
    new_state, origin, reason, actor_id, delegation_id, responsible_id, \
    position_id, department_id, occurred_at";

/// Revisão ativa (`pending`/`deciding`) a resolver na recuperação
/// (issue #158), com os campos necessários para conferir o vínculo
/// do evento assinado e o escopo atual do funcionário. A empresa
/// atual é resolvida pela cadeia organizacional vigente: revisão
/// cuja empresa diverge da cadeia atual saiu de escopo (ex.:
/// transferência entre empresas durante a espera) e é encerrada
/// pelo sistema na recuperação, sem entrega.
#[derive(sqlx::FromRow, Debug)]
struct ActiveReviewRecord {
    id: String,
    employee_id: String,
    company_id: String,
    current_company_id: String,
    state: String,
    task_id: String,
    payload_digest: String,
    delegation_id: Option<String>,
    audit_event_id: Option<String>,
    action: String,
    retained_content_json: String,
    retained_digest: String,
}

/// Escopo de uma delegação vinculada em relação à empresa de uma
/// revisão (issue #158). Distingue delegação fora de escopo
/// (delegante ou funcionário transferido entre empresas durante a
/// espera) de delegação inexistente e de delegação em estado
/// final: os motivos registrados do encerramento pelo sistema
/// nomeiam a causa real, sem chamar delegação viva fora de escopo
/// de "estado não reconhecido".
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DelegationScope {
    /// Delegação executada por este funcionário, com delegante na
    /// empresa consultada; carrega o estado persistido.
    InScope(String),
    /// Delegação existe, mas não é executada por este funcionário
    /// ou o delegante não pertence à empresa consultada.
    OutOfScope,
    /// Nenhuma delegação com este identificador.
    Missing,
}

/// Evento assinado vinculado a uma revisão, para conferência do
/// vínculo (tarefa, credencial do funcionário, desfecho e digest).
#[derive(sqlx::FromRow, Debug)]
struct BoundEventRecord {
    task_id: String,
    outcome: String,
    employee_id: String,
    payload_digest: Vec<u8>,
}

/// Digest em hex minúsculo a partir dos bytes persistidos.
fn digest_bytes_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Linha da cadeia de superiores com estado operacional derivado.
#[derive(sqlx::FromRow, Debug)]
struct ChainRecord {
    id: String,
    name: String,
    status: String,
    depth: i64,
    state: Option<String>,
}

impl ChainRecord {
    fn into_link(self) -> ResponsibilityLink {
        let cadastral_active = self.status == "active";
        let state = self
            .state
            .as_deref()
            .and_then(OperationalState::from_db)
            .unwrap_or(if cadastral_active {
                OperationalState::Available
            } else {
                OperationalState::Terminated
            });
        ResponsibilityLink {
            employee_id: self.id,
            name: self.name,
            depth: self.depth,
            cadastral_active,
            state,
            eligible: cadastral_active && state.can_be_responsible(),
        }
    }
}

/// Serviço de estado operacional: valida transições, deriva o estado
/// atual, resolve a cadeia de responsabilidade e recupera execuções
/// interrompidas após o reinício.
pub struct OperationalStateService<'a> {
    pool: &'a SqlitePool,
}

impl<'a> OperationalStateService<'a> {
    /// Cria o serviço sobre um pool SQLite.
    pub fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Transiciona o estado operacional de um funcionário.
    ///
    /// Valida, na mesma transação: escopo da empresa, motivo presente,
    /// matriz de transições, gate cadastral (inativo só vai para
    /// desligado) e vínculo com a delegação (quando informada, o
    /// funcionário precisa ser o delegado/executor dela e a delegação
    /// precisa pertencer à mesma empresa). O vínculo da execução em
    /// andamento é preservado: ao sair de `working` ou
    /// `awaiting_approval` sem delegação informada, a transição herda
    /// a delegação da execução vigente; informar uma delegação
    /// diferente da vigente é rejeitado. Delegação em estado final
    /// não sustenta execução nem aprovação (ver
    /// `delegation_link_allowed`). O responsável resolvido pela
    /// cadeia de supervisão é gravado como snapshot do evento.
    /// Transições rejeitadas não gravam evento. Os triggers da
    /// migration 031 impõem as mesmas regras no banco.
    #[allow(clippy::too_many_arguments)]
    pub async fn transition(
        &self,
        employee_id: &str,
        company_id: &str,
        new_state: OperationalState,
        origin: TransitionOrigin,
        reason: &str,
        actor_id: Option<&str>,
        delegation_id: Option<&str>,
    ) -> Result<OperationalTransition> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;

        let outcome = Self::apply_transition(
            &mut conn,
            employee_id,
            company_id,
            new_state,
            origin,
            reason,
            actor_id,
            delegation_id,
            false,
        )
        .await;

        match outcome {
            Ok(transition) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(transition)
            }
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(error)
            }
        }
    }

    /// Transiciona com autoria do proprietário verificada na transação.
    ///
    /// Insere o contexto de autoria da trilha organizacional
    /// (migrations 011/012) na mesma transação, de modo que o evento de
    /// auditoria gerado pelo trigger atribua a transição ao
    /// proprietário. A origem registrada é sempre
    /// [`TransitionOrigin::Owner`].
    #[allow(clippy::too_many_arguments)]
    pub async fn transition_with_owner(
        &self,
        employee_id: &str,
        company_id: &str,
        installation_id: &str,
        owner_uuid: &str,
        new_state: OperationalState,
        reason: &str,
        delegation_id: Option<&str>,
    ) -> Result<OperationalTransition> {
        let mut tx = self.pool.begin().await?;

        let inserted = sqlx::query(
            "INSERT INTO organizational_audit_actor_context (installation_id, actor_id) \
             SELECT id, owner_uuid FROM installations WHERE id = ? AND owner_uuid = ?",
        )
        .bind(installation_id)
        .bind(owner_uuid)
        .execute(&mut *tx)
        .await?;

        if inserted.rows_affected() == 0 {
            let _ = tx.rollback().await;
            return Err(TinaError::Unauthorized(
                "identidade de auditoria inválida".into(),
            ));
        }

        let outcome = Self::apply_transition(
            &mut tx,
            employee_id,
            company_id,
            new_state,
            TransitionOrigin::Owner,
            reason,
            Some(owner_uuid),
            delegation_id,
            false,
        )
        .await;

        match outcome {
            Ok(transition) => {
                sqlx::query(
                    "DELETE FROM organizational_audit_actor_context WHERE installation_id = ?",
                )
                .bind(installation_id)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                Ok(transition)
            }
            Err(error) => {
                let _ = sqlx::query(
                    "DELETE FROM organizational_audit_actor_context WHERE installation_id = ?",
                )
                .bind(installation_id)
                .execute(&mut *tx)
                .await;
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// Transiciona dentro de uma transação já aberta pelo chamador
    /// (issue #158): a criação e a decisão de revisões de execução
    /// gravam a transição e a revisão na mesma transação. O chamador
    /// é responsável por `BEGIN IMMEDIATE`/`COMMIT`/`ROLLBACK`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn transition_in_transaction(
        conn: &mut SqliteConnection,
        employee_id: &str,
        company_id: &str,
        new_state: OperationalState,
        origin: TransitionOrigin,
        reason: &str,
        actor_id: Option<&str>,
        delegation_id: Option<&str>,
    ) -> Result<OperationalTransition> {
        Self::apply_transition(
            conn,
            employee_id,
            company_id,
            new_state,
            origin,
            reason,
            actor_id,
            delegation_id,
            false,
        )
        .await
    }

    /// Estado atual derivado dentro de uma transação já aberta pelo
    /// chamador (issue #158), sem abrir uma segunda transação.
    pub(crate) async fn snapshot_in_transaction(
        conn: &mut SqliteConnection,
        employee_id: &str,
        company_id: &str,
    ) -> Result<OperationalSnapshot> {
        Self::snapshot_in(conn, employee_id, company_id).await
    }

    /// Delegação vinculada à execução em andamento (a do evento
    /// operacional mais recente), dentro de uma transação já aberta
    /// pelo chamador (issue #158). É o mesmo elo que
    /// `apply_transition` herda ao sair de `working`/
    /// `awaiting_approval` sem delegação informada.
    pub(crate) async fn current_delegation_link_in_transaction(
        conn: &mut SqliteConnection,
        employee_id: &str,
    ) -> Result<Option<String>> {
        let latest: Option<Option<String>> = sqlx::query_scalar(
            "SELECT delegation_id FROM employee_operational_events \
             WHERE employee_id = ? ORDER BY rowid DESC LIMIT 1",
        )
        .bind(employee_id)
        .fetch_optional(&mut *conn)
        .await?;
        Ok(latest.flatten())
    }

    /// Escopo de uma delegação em relação a uma empresa, dentro de
    /// uma transação já aberta pelo chamador (issue #158): distingue
    /// delegação fora de escopo (transferência entre empresas
    /// durante a espera) de delegação inexistente, para o motivo
    /// do encerramento pelo sistema nomear a causa real.
    pub(crate) async fn delegation_scope_in_transaction(
        conn: &mut SqliteConnection,
        delegation_id: &str,
        employee_id: &str,
        company_id: &str,
    ) -> Result<DelegationScope> {
        Self::delegation_scope(conn, delegation_id, employee_id, company_id).await
    }

    /// Empresa atual do funcionário pela cadeia organizacional
    /// vigente, dentro de uma transação já aberta pelo chamador
    /// (issue #158). Após uma transferência entre empresas, é a
    /// empresa destino — não a empresa registrada na revisão.
    pub(crate) async fn current_company_id_in_transaction(
        conn: &mut SqliteConnection,
        employee_id: &str,
    ) -> Result<Option<String>> {
        let company_id: Option<String> = sqlx::query_scalar(
            "SELECT d.company_id FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             WHERE e.id = ?",
        )
        .bind(employee_id)
        .fetch_optional(&mut *conn)
        .await?;
        Ok(company_id)
    }

    /// Libera o funcionário após o encerramento de uma revisão
    /// pelo sistema, dentro de uma transação já aberta pelo
    /// chamador (issue #158). A liberação acontece na empresa
    /// atual do funcionário e não depende do elo de delegação:
    /// tenta a transição normal (preservando o elo quando ele
    /// confere) e, se a delegação não sustentar a saída, registra
    /// a saída sem vínculo. Funcionário ativo aguardando aprovação
    /// ou trabalhando volta a `available`; cadastro inativo vai a
    /// `terminated`. Estados que já têm saída (`available`,
    /// `suspended`, `terminated`) não são alterados. Retorna
    /// `true` quando uma transição foi registrada.
    pub(crate) async fn release_after_system_close_in_transaction(
        conn: &mut SqliteConnection,
        employee_id: &str,
        origin: TransitionOrigin,
        reason: &str,
    ) -> Result<bool> {
        let Some(company_id) = Self::current_company_id_in_transaction(conn, employee_id).await?
        else {
            return Ok(false);
        };
        let snapshot = Self::snapshot_in(conn, employee_id, &company_id).await?;
        if !matches!(
            snapshot.state,
            OperationalState::AwaitingApproval | OperationalState::Working
        ) {
            return Ok(false);
        }
        let target = if snapshot.cadastral_active {
            OperationalState::Available
        } else {
            OperationalState::Terminated
        };
        match Self::apply_transition(
            conn,
            employee_id,
            &company_id,
            target,
            origin,
            reason,
            None,
            None,
            false,
        )
        .await
        {
            Ok(_) => Ok(true),
            Err(_) => {
                // A delegação vinculada não sustenta a saída (ex.:
                // estado final que não fecha o elo vigente): a
                // saída do sistema é registrada sem vínculo, para
                // o funcionário nunca ficar preso sem saída.
                Self::apply_transition(
                    conn,
                    employee_id,
                    &company_id,
                    target,
                    origin,
                    reason,
                    None,
                    None,
                    true,
                )
                .await?;
                Ok(true)
            }
        }
    }

    /// Libera o funcionário após o encerramento de uma revisão
    /// pelo sistema, em transação própria (recuperação pós-reinício,
    /// issue #158). Melhor esforço: quem chama decide como tratar
    /// uma falha — a recuperação nunca aborta por causa de uma
    /// revisão.
    pub(crate) async fn release_after_system_close(
        &self,
        employee_id: &str,
        origin: TransitionOrigin,
        reason: &str,
    ) -> Result<bool> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;
        let outcome =
            Self::release_after_system_close_in_transaction(&mut conn, employee_id, origin, reason)
                .await;
        match outcome {
            Ok(released) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(released)
            }
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(error)
            }
        }
    }

    /// Estado operacional atual derivado do histórico.
    pub async fn current_state(
        &self,
        employee_id: &str,
        company_id: &str,
    ) -> Result<OperationalSnapshot> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;

        let outcome = Self::snapshot_in(&mut conn, employee_id, company_id).await;

        match outcome {
            Ok(snapshot) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(snapshot)
            }
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(error)
            }
        }
    }

    /// Histórico completo de transições, em ordem cronológica.
    pub async fn history(
        &self,
        employee_id: &str,
        company_id: &str,
    ) -> Result<Vec<OperationalTransition>> {
        let _scope = self.load_scope_pool(employee_id, company_id).await?;

        let rows: Vec<EventRecord> = sqlx::query_as(&format!(
            "SELECT {EVENT_COLUMNS} FROM employee_operational_events \
             WHERE employee_id = ? AND company_id = ? ORDER BY rowid"
        ))
        .bind(employee_id)
        .bind(company_id)
        .fetch_all(self.pool)
        .await?;

        Ok(rows.into_iter().map(EventRecord::into_transition).collect())
    }

    /// Transições vinculadas a uma delegação, em ordem cronológica.
    ///
    /// Reconstrói o vínculo delegação → execução → revisão → aprovação:
    /// início da execução, pedido de aprovação e decisão do responsável
    /// aparecem como transições da mesma delegação. Delegação de outra
    /// empresa retorna lista vazia (sem vazar existência).
    pub async fn history_for_delegation(
        &self,
        delegation_id: &str,
        company_id: &str,
    ) -> Result<Vec<OperationalTransition>> {
        let rows: Vec<EventRecord> = sqlx::query_as(&format!(
            "SELECT {EVENT_COLUMNS} FROM employee_operational_events \
             WHERE delegation_id = ? AND company_id = ? ORDER BY rowid"
        ))
        .bind(delegation_id)
        .bind(company_id)
        .fetch_all(self.pool)
        .await?;

        Ok(rows.into_iter().map(EventRecord::into_transition).collect())
    }

    /// Estados atuais de todos os funcionários da empresa.
    pub async fn list_by_company(&self, company_id: &str) -> Result<Vec<OperationalSnapshot>> {
        #[derive(sqlx::FromRow)]
        struct ListRecord {
            #[sqlx(flatten)]
            event: EventRecord,
            cadastral_status: String,
        }

        let rows: Vec<ListRecord> = sqlx::query_as(
            "SELECT ev.id, ev.employee_id, ev.installation_id, ev.company_id, \
                    ev.previous_state, ev.new_state, ev.origin, ev.reason, \
                    ev.actor_id, ev.delegation_id, ev.responsible_id, \
                    ev.position_id, ev.department_id, ev.occurred_at, \
                    e.status AS cadastral_status \
             FROM employee_operational_events ev \
             JOIN employees e ON e.id = ev.employee_id \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             WHERE d.company_id = ? \
               AND ev.id = (SELECT latest.id FROM employee_operational_events latest \
                            WHERE latest.employee_id = ev.employee_id \
                            ORDER BY latest.rowid DESC LIMIT 1) \
             ORDER BY e.name, e.id",
        )
        .bind(company_id)
        .fetch_all(self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|row| {
                let transition = row.event.into_transition();
                OperationalSnapshot {
                    employee_id: transition.employee_id.clone(),
                    state: transition.new_state,
                    cadastral_active: row.cadastral_status == "active",
                    last_transition: transition,
                }
            })
            .collect())
    }

    /// Resolve quem responde pelo funcionário agora.
    ///
    /// Percorre a cadeia de superiores do direto à raiz e escolhe o
    /// primeiro elo cadastralmente ativo e operacionalmente apto
    /// (disponível ou trabalhando). Superiores suspensos, desligados,
    /// inativos ou aguardando a própria aprovação são pulados. Sem elo
    /// elegível, a responsabilidade recai sobre o proprietário da
    /// instalação (`responsible_employee_id` = `None`).
    pub async fn resolve_responsibility(
        &self,
        employee_id: &str,
        company_id: &str,
    ) -> Result<ResponsibilityResolution> {
        let _scope = self.load_scope_pool(employee_id, company_id).await?;

        let chain = self.chain_links_pool(employee_id, company_id).await?;
        let responsible_employee_id = chain
            .iter()
            .find(|link| link.eligible)
            .map(|link| link.employee_id.clone());

        Ok(ResponsibilityResolution {
            employee_id: employee_id.to_string(),
            responsible_employee_id,
            chain,
        })
    }

    /// Garante que o funcionário pode executar trabalho agora.
    ///
    /// É o bloqueio aplicado a agentes suspensos (e desligados ou
    /// aguardando aprovação): o executor deve chamar esta verificação
    /// antes de iniciar qualquer execução em nome do funcionário.
    pub async fn ensure_can_work(&self, employee_id: &str, company_id: &str) -> Result<()> {
        let snapshot = self.current_state(employee_id, company_id).await?;
        if !snapshot.cadastral_active {
            return Err(OperationalStateError::EmployeeInactive.into());
        }
        if !snapshot.state.allows_execution() {
            return Err(OperationalStateError::Blocked(snapshot.state).into());
        }
        Ok(())
    }

    /// Resolve revisões ativas interrompidas por reinício (issue
    /// #158). Revisão `deciding` sem evento assinado volta a
    /// `pending`; com evento assinado, a recuperação conclui a
    /// decisão registrada, sem gravar um segundo evento. Revisão
    /// ativa fora de escopo — empresa da revisão divergente da
    /// cadeia atual do funcionário, ou delegação vinculada fora do
    /// escopo da empresa da revisão (transferência entre empresas
    /// durante a espera) — é encerrada pelo sistema, fail-closed
    /// e com o motivo registrado, e o funcionário é liberado na
    /// empresa atual: nenhuma revisão fica sem saída.
    ///
    /// Nenhuma revisão pode abortar a inicialização: cada revisão
    /// é resolvida de forma independente e qualquer falha ao
    /// concluir a decisão registrada encerra a revisão pelo
    /// sistema em vez de propagar o erro. Retorna os funcionários
    /// cujas revisões foram encerradas pelo sistema, para a
    /// recuperação principal tolerar uma eventual falha ao
    /// liberá-los.
    async fn recover_execution_reviews(
        &self,
        installation_id: &str,
    ) -> Result<std::collections::HashSet<String>> {
        let active: Vec<ActiveReviewRecord> = sqlx::query_as(
            "SELECT r.id, r.employee_id, r.company_id,                     d.company_id AS current_company_id, r.state,                     r.task_id, r.payload_digest, r.delegation_id,                     r.audit_event_id, r.action, r.retained_content_json,                     r.retained_digest              FROM employee_execution_reviews r              JOIN employees e ON e.id = r.employee_id              JOIN positions p ON p.id = e.position_id              JOIN departments d ON d.id = p.department_id              JOIN companies c ON c.id = d.company_id              WHERE c.installation_id = ? AND r.state IN ('pending', 'deciding')              ORDER BY r.created_at, r.id",
        )
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;

        let mut closed_by_system = std::collections::HashSet::new();
        for review in active {
            match self.recover_active_review(&review).await {
                Ok(false) => {}
                Ok(true) => {
                    closed_by_system.insert(review.employee_id.clone());
                }
                Err(_) => {
                    // A resolução da revisão falhou: ela é encerrada
                    // pelo sistema, sem entrega, e a recuperação
                    // segue para as demais. O erro original não
                    // aborta a inicialização.
                    self.close_review_in_recovery(
                        &review,
                        "Encerrada pelo sistema na recuperação: a revisão interrompida não pôde ser concluída; resultado retido não entregue.",
                    )
                    .await;
                    closed_by_system.insert(review.employee_id.clone());
                }
            }
        }
        Ok(closed_by_system)
    }

    /// Resolve uma revisão ativa. Retorna `true` quando a revisão
    /// foi encerrada pelo sistema (fail-closed).
    async fn recover_active_review(&self, review: &ActiveReviewRecord) -> Result<bool> {
        // Funcionário transferido para outra empresa durante a
        // espera: a revisão pertence à empresa de origem e o
        // resultado retido nunca é entregue na nova empresa.
        if review.company_id != review.current_company_id {
            self.close_review_in_recovery(
                review,
                "Encerrada pelo sistema na recuperação: funcionário transferido para outra empresa durante a espera; a revisão pertence à empresa de origem e o resultado retido não é entregue na nova empresa.",
            )
            .await;
            return Ok(true);
        }

        // Delegação fora do escopo da empresa da revisão (ex.:
        // delegante transferido durante a espera): a decisão não
        // pode ser concluída com esse elo, e o motivo registrado
        // nomeia a saída de escopo — não um estado desconhecido.
        if let Some(delegation_id) = &review.delegation_id {
            let mut conn = self.pool.acquire().await?;
            match Self::delegation_scope(
                &mut conn,
                delegation_id,
                &review.employee_id,
                &review.company_id,
            )
            .await?
            {
                DelegationScope::InScope(_) => {}
                DelegationScope::OutOfScope => {
                    self.close_review_in_recovery(
                        review,
                        "Encerrada pelo sistema na recuperação: a delegação vinculada saiu do escopo da empresa da revisão durante a espera; resultado retido não entregue.",
                    )
                    .await;
                    return Ok(true);
                }
                DelegationScope::Missing => {
                    self.close_review_in_recovery(
                        review,
                        "Encerrada pelo sistema na recuperação: a delegação vinculada não foi localizada no escopo da revisão; resultado retido não entregue.",
                    )
                    .await;
                    return Ok(true);
                }
            }
        }

        if review.state == "pending" {
            // Pendente no escopo: continua decidível após o
            // reinício (cadastro inativado é tratado na recuperação
            // principal, que encerra e desliga).
            return Ok(false);
        }
        self.recover_deciding_review(review).await
    }

    /// Resolve uma revisão `deciding` no escopo. Retorna `true`
    /// quando a revisão foi encerrada pelo sistema (fail-closed).
    async fn recover_deciding_review(&self, review: &ActiveReviewRecord) -> Result<bool> {
        let Some(audit_event_id) = &review.audit_event_id else {
            sqlx::query(
                "UPDATE employee_execution_reviews SET state = 'pending'                  WHERE id = ? AND state = 'deciding' AND audit_event_id IS NULL",
            )
            .bind(&review.id)
            .execute(self.pool)
            .await?;
            return Ok(false);
        };

        // O evento vinculado só conclui a decisão se o vínculo
        // conferir por inteiro (tarefa, credencial do funcionário,
        // desfecho e digest): evento de outra tarefa ou com digest
        // divergente nunca aprova nem entrega.
        let bound: Option<BoundEventRecord> = sqlx::query_as(
            "SELECT ev.task_id, ev.outcome, cred.employee_id, ev.payload_digest              FROM agent_audit_events ev              JOIN agent_credentials cred ON cred.id = ev.credential_id              WHERE ev.id = ?",
        )
        .bind(audit_event_id)
        .fetch_optional(self.pool)
        .await?;
        let approved = match bound {
            Some(event)
                if event.task_id == review.task_id
                    && event.employee_id == review.employee_id
                    && digest_bytes_hex(&event.payload_digest) == review.payload_digest
                    && matches!(event.outcome.as_str(), "executed" | "denied") =>
            {
                event.outcome == "executed"
            }
            _ => {
                self.close_review_in_recovery(
                    review,
                    "Encerrada pelo sistema na recuperação: o evento assinado vinculado não confere com esta revisão; resultado retido não entregue.",
                )
                .await;
                return Ok(true);
            }
        };

        // Conteúdo retido adulterado nunca conclui a decisão
        // registrada (issue #160, itens m5 e F3 da auditoria da PR
        // #175): sem esta conferência, a recuperação concluiria a
        // aprovação e gravaria `success` organizacional para um
        // conteúdo que a entrega bloquearia pelo digest. O
        // tratamento é o do caminho de integridade: encerramento
        // pelo sistema, sem entrega, liberando o funcionário.
        let retained_digest_matches = crate::infra::agent_execution::digest_hex(
            &crate::infra::agent_audit_chain::digest_payload(
                review.retained_content_json.as_bytes(),
            ),
        ) == review.retained_digest
            && serde_json::from_str::<serde_json::Value>(&review.retained_content_json).is_ok();
        if !retained_digest_matches {
            self.close_review_in_recovery(
                review,
                "Encerrada pelo sistema na recuperação: o conteúdo retido divergiu do digest registrado na retenção; resultado retido não entregue.",
            )
            .await;
            return Ok(true);
        }

        let snapshot = self
            .current_state(&review.employee_id, &review.current_company_id)
            .await?;
        if snapshot.state != OperationalState::AwaitingApproval || !snapshot.cadastral_active {
            // Funcionário bloqueado ou já fora de
            // `awaiting_approval`: fail-closed, sem entrega. O
            // evento assinado permanece na cadeia como registro
            // da decisão interrompida.
            self.close_review_in_recovery(
                review,
                "Encerrada pelo sistema na recuperação: funcionário bloqueado com decisão interrompida; resultado retido não entregue.",
            )
            .await;
            return Ok(true);
        }

        // Delegação encerrada durante a espera não sustenta a
        // retomada da aprovação (regra da #61): em vez de falhar e
        // abortar a inicialização, a revisão é encerrada pelo
        // sistema, sem entrega, com o motivo registrado.
        if let Some(reason) = self.delegation_blocks_recovery(review, approved).await? {
            self.close_review_in_recovery(review, &reason).await;
            return Ok(true);
        }

        if approved {
            self.transition(
                &review.employee_id,
                &review.current_company_id,
                OperationalState::Working,
                TransitionOrigin::Recovery,
                "Recuperação após reinício: aprovação de revisão concluída",
                None,
                None,
            )
            .await?;
            self.transition(
                &review.employee_id,
                &review.current_company_id,
                OperationalState::Available,
                TransitionOrigin::Recovery,
                "Recuperação após reinício: execução aprovada concluída",
                None,
                None,
            )
            .await?;
        } else {
            self.transition(
                &review.employee_id,
                &review.current_company_id,
                OperationalState::Available,
                TransitionOrigin::Recovery,
                "Recuperação após reinício: recusa de revisão concluída",
                None,
                None,
            )
            .await?;
        }
        let concluded = sqlx::query(
            "UPDATE employee_execution_reviews              SET state = ?,                  decision_reason = 'Decisão concluída na recuperação após reinício: o evento assinado da decisão já estava gravado.',                  decided_by = 'owner', decided_at = datetime('now')              WHERE id = ? AND state = 'deciding'",
        )
        .bind(if approved { "approved" } else { "rejected" })
        .bind(&review.id)
        .execute(self.pool)
        .await?;
        // Trilha organizacional da execução experimental concluída
        // na recuperação (issue #160, item m4): o evento nasce na
        // conclusão da decisão registrada, como na decisão do
        // proprietário — sucesso na aprovação, negado na recusa.
        // Melhor esforço, mas só com a conclusão efetiva: se o
        // UPDATE não afetou a linha (outra operação decidiu no
        // meio do caminho), nenhum evento é gravado por esta
        // recuperação. O digest do conteúdo já foi conferido
        // acima, antes das transições.
        if concluded.rows_affected() != 1 {
            return Ok(false);
        }
        let retained_content: serde_json::Value =
            serde_json::from_str(&review.retained_content_json).unwrap_or(serde_json::Value::Null);
        let installation_id: Option<String> = sqlx::query_scalar(
            "SELECT installation_id FROM employee_execution_reviews WHERE id = ?",
        )
        .bind(&review.id)
        .fetch_optional(self.pool)
        .await
        .ok()
        .flatten();
        if let Some(installation_id) = installation_id {
            let _ = crate::infra::execution_review::record_experimental_run_decision_event(
                self.pool,
                &installation_id,
                &review.company_id,
                &review.employee_id,
                &review.action,
                &retained_content,
                approved,
                "system",
                None,
                &review.id,
            )
            .await;
        }
        Ok(false)
    }

    /// Motivo do encerramento quando a delegação não sustenta
    /// concluir o desfecho registrado na recuperação (aprovação
    /// exige retomar `working`; recusa exige liberar para
    /// `available` fechando o elo vigente), ou `None` quando a
    /// conclusão é sustentável.
    async fn delegation_blocks_recovery(
        &self,
        review: &ActiveReviewRecord,
        approved: bool,
    ) -> Result<Option<String>> {
        let Some(delegation_id) = &review.delegation_id else {
            return Ok(None);
        };
        let mut conn = self.pool.acquire().await?;
        let status = match Self::delegation_scope(
            &mut conn,
            delegation_id,
            &review.employee_id,
            &review.company_id,
        )
        .await?
        {
            DelegationScope::InScope(status) => status,
            DelegationScope::OutOfScope => {
                return Ok(Some(
                    "Encerrada pelo sistema na recuperação: a delegação vinculada saiu do escopo da empresa da revisão durante a espera; resultado retido não entregue.".to_string(),
                ));
            }
            DelegationScope::Missing => {
                return Ok(Some(
                    "Encerrada pelo sistema na recuperação: a delegação vinculada não foi localizada no escopo da revisão; resultado retido não entregue.".to_string(),
                ));
            }
        };
        let current_link =
            Self::current_delegation_link_in_transaction(&mut conn, &review.employee_id).await?;
        let closes_current_link = current_link.as_deref() == Some(delegation_id.as_str());
        let sustains = if approved {
            delegation_link_allowed(&status, OperationalState::Working, closes_current_link)
                && delegation_link_allowed(&status, OperationalState::Available, true)
        } else {
            delegation_link_allowed(&status, OperationalState::Available, closes_current_link)
        };
        Ok(if sustains {
            None
        } else {
            Some(format!(
                "Encerrada pelo sistema na recuperação: delegação {} não sustenta a conclusão da decisão registrada; resultado retido não entregue.",
                delegation_status_label_pt(&status)
            ))
        })
    }

    /// Encerra uma revisão ativa pelo sistema na recuperação,
    /// fail-closed e sem entrega, liberando o funcionário na
    /// empresa atual sem depender do elo de delegação. Melhor
    /// esforço: uma falha aqui nunca aborta a inicialização — a
    /// revisão permanece registrada e a próxima recuperação tenta
    /// de novo.
    async fn close_review_in_recovery(&self, review: &ActiveReviewRecord, reason: &str) {
        let _ = sqlx::query(
            "UPDATE employee_execution_reviews              SET state = 'rejected', decision_reason = ?,                  decided_by = 'system', decided_at = datetime('now')              WHERE id = ? AND state IN ('pending', 'deciding')",
        )
        .bind(reason)
        .bind(&review.id)
        .execute(self.pool)
        .await;
        let _ = self
            .release_after_system_close(
                &review.employee_id,
                TransitionOrigin::Recovery,
                "Recuperação após reinício: revisão encerrada pelo sistema, sem entrega",
            )
            .await;
    }

    /// `true` quando uma falha ao liberar o funcionário na
    /// recuperação está ligada a uma revisão (revisão ativa,
    /// revisão encerrada pelo sistema em qualquer rodada, ou elo
    /// de delegação fora de escopo): nesses casos a recuperação
    /// nunca aborta a inicialização por causa da revisão.
    ///
    /// Limite aceito e documentado (issue #160, item n1): a
    /// tolerância é deliberadamente larga. Uma revisão encerrada
    /// pelo sistema em rodada anterior conta como relacionada
    /// mesmo que a falha atual tenha outra causa, e uma falha da
    /// própria consulta de relação também tolera
    /// (`unwrap_or(true)`). O custo aceito é mascarar uma falha de
    /// transição não relacionada em vez de abortar a inicialização
    /// — e ele é limitado por três fatos: o funcionário permanece
    /// no estado atual (nada é entregue nem desbloqueado por esta
    /// tolerância), a próxima recuperação tenta a liberação de
    /// novo e a falha continua visível pela ausência do funcionário
    /// no relatório de recuperados. A alternativa — abortar a
    /// inicialização — transformaria qualquer resíduo de revisão
    /// (ex.: liberação que falhou numa recuperação anterior, com o
    /// funcionário preso em `awaiting_approval`) num laço de
    /// abortos a cada abertura do aplicativo, sem caminho de
    /// resolução pela interface. Falha sem nenhuma relação com
    /// revisão (sem revisão ativa ou encerrada pelo sistema e com
    /// elo de delegação no escopo) continua propagando e aborta a
    /// recuperação, como antes.
    async fn recovery_failure_is_review_related(
        &self,
        employee_id: &str,
        company_id: &str,
    ) -> bool {
        let review_related: Result<bool> = async {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM employee_execution_reviews                  WHERE employee_id = ?                    AND (state IN ('pending', 'deciding') OR decided_by = 'system'))",
            )
            .bind(employee_id)
            .fetch_one(self.pool)
            .await?;
            if exists {
                return Ok(true);
            }
            let mut conn = self.pool.acquire().await?;
            let link = Self::current_delegation_link_in_transaction(&mut conn, employee_id)
                .await?;
            match link {
                Some(link) => Ok(!matches!(
                    Self::delegation_scope(&mut conn, &link, employee_id, company_id).await?,
                    DelegationScope::InScope(_)
                )),
                None => Ok(false),
            }
        }
        .await;
        review_related.unwrap_or(true)
    }

    /// Recupera os estados operacionais após o reinício do aplicativo.
    ///
    /// Execuções interrompidas (`working`/`awaiting_approval`) voltam a
    /// `available` com origem `recovery` — ou a `terminated`, se o
    /// cadastro foi inativado enquanto o aplicativo estava fechado.
    /// Suspensos permanecem suspensos: a recuperação nunca desbloqueia
    /// quem estava bloqueado. Chamado na inicialização da Tina.
    ///
    /// Revisões de execução (issue #158) são resolvidas antes, sem
    /// nunca entregar um resultado retido sem decisão:
    ///
    /// - revisão `deciding` sem evento assinado volta a `pending`
    ///   (a decisão foi interrompida antes de gravar o evento);
    /// - revisão `deciding` com evento assinado já gravado conclui a
    ///   decisão registrada no evento (`executed` aprova, `denied`
    ///   recusa), com as transições de conclusão em origem
    ///   `recovery`, desde que o vínculo do evento confira por
    ///   inteiro e a delegação vinculada ainda sustente a conclusão;
    /// - decisão registrada que não pode ser concluída (delegação
    ///   encerrada durante a espera, vínculo divergente, funcionário
    ///   bloqueado) encerra a revisão pelo sistema, fail-closed e
    ///   com o motivo registrado — nenhuma revisão aborta a
    ///   inicialização;
    /// - revisão ativa fora de escopo (funcionário ou delegante
    ///   transferido entre empresas durante a espera) também é
    ///   encerrada pelo sistema, com o funcionário liberado na
    ///   empresa atual sem depender do elo de delegação — inclusive
    ///   quando o encerramento aconteceu em uma recuperação
    ///   anterior;
    /// - funcionário em `awaiting_approval` com revisão `pending`
    ///   no escopo permanece aguardando: a revisão continua
    ///   decidível e o resultado retido não é entregue nem apagado.
    ///   Se o cadastro foi inativado com o aplicativo fechado, a
    ///   revisão é encerrada pelo sistema (fail-closed) e o
    ///   funcionário vai a `terminated`.
    pub async fn recover_after_restart(
        &self,
        installation_id: &str,
    ) -> Result<OperationalRecoveryReport> {
        let reviews_closed_by_system = self.recover_execution_reviews(installation_id).await?;
        // Empresa e instalação são resolvidas pela cadeia organizacional
        // atual (cargo → departamento → empresa), não pelo snapshot do
        // último evento: a recuperação nunca depende de um snapshot
        // para localizar o funcionário, e o trigger de escopo da
        // migration 031 já impede snapshots divergentes da cadeia.
        let interrupted: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT ev.employee_id, d.company_id, e.status \
             FROM employee_current_operational_state ev \
             JOIN employees e ON e.id = ev.employee_id \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE c.installation_id = ? \
               AND ev.state IN ('working', 'awaiting_approval') \
             ORDER BY ev.employee_id",
        )
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;

        let mut report = OperationalRecoveryReport::default();
        for (employee_id, company_id, status) in interrupted {
            // Revisão pendente no escopo preserva a decidibilidade
            // (issue #158): funcionário ativo aguardando decisão
            // permanece em `awaiting_approval`. Pendente fora de
            // escopo (transferência entre empresas durante a
            // espera) não é preservada: ela já foi encerrada na
            // resolução de revisões acima; se restou alguma, é
            // encerrada aqui. Cadastro inativado com o app fechado
            // também encerra a revisão pelo sistema, sem entrega, e
            // o funcionário é desligado pela transição abaixo.
            let pending_review: Option<(String, Option<String>)> = sqlx::query_as(
                "SELECT company_id, delegation_id FROM employee_execution_reviews \
                 WHERE employee_id = ? AND state = 'pending' \
                 ORDER BY created_at, id LIMIT 1",
            )
            .bind(&employee_id)
            .fetch_optional(self.pool)
            .await?;
            if let Some((review_company_id, review_delegation_id)) = &pending_review {
                let mut pending_in_scope = review_company_id == &company_id;
                if pending_in_scope {
                    if let Some(delegation_id) = review_delegation_id {
                        let mut conn = self.pool.acquire().await?;
                        pending_in_scope = matches!(
                            Self::delegation_scope(
                                &mut conn,
                                delegation_id,
                                &employee_id,
                                review_company_id,
                            )
                            .await?,
                            DelegationScope::InScope(_)
                        );
                    }
                }
                if pending_in_scope && status == "active" {
                    report.preserved_review_employee_ids.push(employee_id);
                    continue;
                }
                let close_reason = if status != "active" {
                    "Encerrada pelo sistema na recuperação: cadastro inativo com revisão pendente; resultado retido não entregue."
                } else if review_company_id != &company_id {
                    "Encerrada pelo sistema na recuperação: funcionário transferido para outra empresa durante a espera; a revisão pertence à empresa de origem e o resultado retido não é entregue na nova empresa."
                } else {
                    "Encerrada pelo sistema na recuperação: a delegação vinculada saiu do escopo da empresa da revisão durante a espera; resultado retido não entregue."
                };
                sqlx::query(
                    "UPDATE employee_execution_reviews \
                     SET state = 'rejected', decision_reason = ?, \
                         decided_by = 'system', decided_at = datetime('now') \
                     WHERE employee_id = ? AND state = 'pending'",
                )
                .bind(close_reason)
                .bind(&employee_id)
                .execute(self.pool)
                .await?;
            }
            let target = if status == "active" {
                OperationalState::Available
            } else {
                OperationalState::Terminated
            };
            match self
                .transition(
                    &employee_id,
                    &company_id,
                    target,
                    TransitionOrigin::Recovery,
                    "Recuperação após reinício: execução interrompida encerrada",
                    None,
                    None,
                )
                .await
            {
                Ok(_) => report.recovered_employee_ids.push(employee_id),
                Err(error) => {
                    // Falha ligada a uma revisão — encerrada nesta
                    // recuperação ou em uma anterior, ainda ativa, ou
                    // com elo de delegação fora de escopo — nunca
                    // aborta a inicialização: a revisão já está
                    // encerrada e registrada (ou será encerrada na
                    // próxima recuperação), e o funcionário permanece
                    // no estado atual para a próxima recuperação ou
                    // para a ação do proprietário. Falha sem relação
                    // com revisão continua propagando.
                    if !reviews_closed_by_system.contains(&employee_id)
                        && !self
                            .recovery_failure_is_review_related(&employee_id, &company_id)
                            .await
                    {
                        return Err(error);
                    }
                }
            }
        }

        let kept_blocked: Vec<String> = sqlx::query_scalar(
            "SELECT ev.employee_id FROM employee_current_operational_state ev \
             JOIN employees e ON e.id = ev.employee_id \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE c.installation_id = ? \
               AND ev.state IN ('suspended', 'terminated') \
             ORDER BY ev.employee_id",
        )
        .bind(installation_id)
        .fetch_all(self.pool)
        .await?;
        report.kept_blocked_employee_ids = kept_blocked;

        Ok(report)
    }

    // -- internos -----------------------------------------------------------

    /// Aplica uma transição. Com `detach_delegation`, o evento é
    /// registrado sem vínculo de delegação: é a liberação do
    /// sistema após o encerramento de uma revisão (issue #158),
    /// quando a delegação vinculada não sustenta a saída ou saiu do
    /// escopo — o trigger de escopo da migration 031 rejeitaria um
    /// evento vinculado a delegação de outra empresa, e sem a
    /// liberação desvinculada o funcionário ficaria preso em
    /// `awaiting_approval` sem saída registrada.
    #[allow(clippy::too_many_arguments)]
    async fn apply_transition(
        conn: &mut SqliteConnection,
        employee_id: &str,
        company_id: &str,
        new_state: OperationalState,
        origin: TransitionOrigin,
        reason: &str,
        actor_id: Option<&str>,
        delegation_id: Option<&str>,
        detach_delegation: bool,
    ) -> Result<OperationalTransition> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(OperationalStateError::ReasonRequired.into());
        }

        let scope = Self::load_scope(conn, employee_id, company_id).await?;
        let current = Self::ensure_initial_event(conn, &scope).await?;

        if !current.can_transition_to(new_state) {
            return Err(OperationalStateError::InvalidTransition {
                from: current,
                to: new_state,
            }
            .into());
        }

        if !scope.cadastral_active() && new_state != OperationalState::Terminated {
            return Err(OperationalStateError::EmployeeInactive.into());
        }

        // Revisão de execução pendente (issue #158): sair de
        // `awaiting_approval` para `working`/`available` pela fila
        // genérica entregaria ou descartaria o resultado retido sem
        // a decisão da revisão (e sem o evento assinado dela). A
        // decisão passa por `deciding`; aqui, `pending` bloqueia. O
        // trigger da migration 037 repete a garantia no banco.
        // Suspensão e desligamento seguem permitidos e encerram a
        // revisão pelo sistema após o registro da transição.
        if current == OperationalState::AwaitingApproval
            && matches!(
                new_state,
                OperationalState::Working | OperationalState::Available
            )
        {
            let pending_review: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM employee_execution_reviews \
                 WHERE employee_id = ? AND state = 'pending')",
            )
            .bind(employee_id)
            .fetch_one(&mut *conn)
            .await?;
            if pending_review {
                return Err(OperationalStateError::ReviewPendingDecision.into());
            }
        }

        // Vínculo vigente da execução em andamento: a delegação da
        // transição que colocou o funcionário em `working` ou
        // `awaiting_approval`. Sair desses estados sem informar a
        // delegação herda o elo (a aprovação/recusa continua visível
        // em `history_for_delegation`); informar outra delegação é
        // rejeitado — o elo é o mesmo da entrada. Fora de uma
        // execução em andamento não há herança.
        let current_link: Option<String> = if matches!(
            current,
            OperationalState::Working | OperationalState::AwaitingApproval
        ) {
            let latest: Option<Option<String>> = sqlx::query_scalar(
                "SELECT delegation_id FROM employee_operational_events \
                 WHERE employee_id = ? ORDER BY rowid DESC LIMIT 1",
            )
            .bind(employee_id)
            .fetch_optional(&mut *conn)
            .await?;
            latest.flatten()
        } else {
            None
        };

        // A delegação precisa ser executada por este funcionário e
        // pertencer à mesma empresa: o delegante é resolvido pela
        // cadeia cargo → departamento → empresa. Delegação de
        // outra empresa é indistinguível de inexistente (o trigger
        // de escopo da migration 031 repete a garantia no banco). O
        // estado da delegação também é conferido: delegação final
        // (concluída/cancelada/falhada) não sustenta execução nem
        // aprovação — ver `delegation_link_allowed`.
        //
        // Saída desvinculada (issue #158): a liberação do sistema
        // após o encerramento de uma revisão registra o evento sem
        // vínculo (`detach_delegation`). Além disso, quando o elo
        // herdado saiu do escopo — delegante ou funcionário
        // transferido entre empresas durante a execução/espera —,
        // um evento vinculado seria rejeitado pelo trigger de
        // escopo e o funcionário ficaria preso sem saída: as
        // saídas que encerram a execução (`available`, `suspended`,
        // `terminated`) são registradas sem o elo. Retomar
        // `working`/`awaiting_approval` nunca desvincula: execução
        // e aprovação exigem delegação conferível no escopo.
        // Delegação informada explicitamente fora do escopo
        // continua rejeitada — quem informou o elo precisa saber
        // que ele não confere.
        let mut provided_status: Option<String> = None;
        if let Some(delegation_id) = delegation_id {
            provided_status =
                Self::delegation_status(conn, delegation_id, employee_id, company_id).await?;
            if provided_status.is_none() {
                return Err(OperationalStateError::DelegationUnavailable.into());
            }
        }

        if let (Some(link), Some(provided)) = (current_link.as_deref(), delegation_id) {
            if link != provided {
                return Err(OperationalStateError::DelegationLinkMismatch.into());
            }
        }

        let inherited_out_of_scope = if delegation_id.is_none() {
            match current_link.as_deref() {
                Some(link) => !matches!(
                    Self::delegation_scope(conn, link, employee_id, company_id).await?,
                    DelegationScope::InScope(_)
                ),
                None => false,
            }
        } else {
            false
        };
        let detach = detach_delegation
            || (inherited_out_of_scope
                && matches!(
                    new_state,
                    OperationalState::Available
                        | OperationalState::Suspended
                        | OperationalState::Terminated
                ));

        let effective_delegation: Option<&str> = if detach {
            None
        } else {
            delegation_id.or(current_link.as_deref())
        };
        let closes_current_link =
            current_link.is_some() && effective_delegation == current_link.as_deref();
        if let Some(effective) = effective_delegation {
            let status = match provided_status {
                Some(status) => status,
                None => Self::delegation_status(conn, effective, employee_id, company_id)
                    .await?
                    .ok_or(OperationalStateError::DelegationUnavailable)?,
            };
            if !delegation_link_allowed(&status, new_state, closes_current_link) {
                return Err(
                    OperationalStateError::DelegationClosed(delegation_status_label_pt(&status))
                        .into(),
                );
            }
        }

        let responsible_id = Self::resolve_responsible_id(conn, employee_id, company_id).await?;

        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO employee_operational_events \
             (id, employee_id, installation_id, company_id, previous_state, new_state, \
              origin, reason, actor_id, delegation_id, responsible_id, position_id, \
              department_id, occurred_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, datetime('now'))",
        )
        .bind(&id)
        .bind(employee_id)
        .bind(&scope.installation_id)
        .bind(&scope.company_id)
        .bind(current.as_str())
        .bind(new_state.as_str())
        .bind(origin.as_str())
        .bind(reason)
        .bind(actor_id)
        .bind(effective_delegation)
        .bind(responsible_id.as_deref())
        .bind(&scope.position_id)
        .bind(&scope.department_id)
        .execute(&mut *conn)
        .await?;

        // Suspensão/desligamento com revisão ativa (issue #158): a
        // revisão é encerrada pelo sistema na mesma transação,
        // fail-closed — o resultado retido nunca é entregue a
        // funcionário bloqueado, e a decisão tardia não o ressuscita.
        // O evento assinado `denied` correspondente é gravado pelo
        // caminho de decisão do proprietário logo após a transição
        // (a trilha organizacional já registra o encerramento pelo
        // trigger da migration 037).
        if current == OperationalState::AwaitingApproval
            && matches!(
                new_state,
                OperationalState::Suspended | OperationalState::Terminated
            )
        {
            sqlx::query(
                "UPDATE employee_execution_reviews \
                 SET state = 'rejected', \
                     decision_reason = 'Encerrada pelo sistema: funcionário suspenso ou desligado com revisão pendente; resultado retido não entregue.', \
                     decided_by = 'system', decided_at = datetime('now') \
                 WHERE employee_id = ? AND state IN ('pending', 'deciding')",
            )
            .bind(employee_id)
            .execute(&mut *conn)
            .await?;
        }

        Self::fetch_event(conn, &id).await
    }

    /// Escopo de uma delegação em relação a uma empresa: no escopo
    /// apenas quando é executada por este funcionário e o
    /// delegante pertence à empresa. Fora do escopo cobre
    /// delegante transferido para outra empresa e delegação de
    /// outro funcionário; inexistente é ausência da linha.
    async fn delegation_scope(
        conn: &mut SqliteConnection,
        delegation_id: &str,
        employee_id: &str,
        company_id: &str,
    ) -> Result<DelegationScope> {
        let row: Option<(String, String, String)> = sqlx::query_as(
            "SELECT dg.status, dg.delegado_id, d.company_id FROM delegations dg \
             JOIN employees delegante ON delegante.id = dg.delegante_id \
             JOIN positions p ON p.id = delegante.position_id \
             JOIN departments d ON d.id = p.department_id \
             WHERE dg.id = ?",
        )
        .bind(delegation_id)
        .fetch_optional(&mut *conn)
        .await?;
        Ok(match row {
            None => DelegationScope::Missing,
            Some((status, delegado_id, delegator_company_id))
                if delegado_id == employee_id && delegator_company_id == company_id =>
            {
                DelegationScope::InScope(status)
            }
            Some(_) => DelegationScope::OutOfScope,
        })
    }

    /// Estado de uma delegação executada por este funcionário na
    /// empresa, ou `None` quando ela não existe nesse escopo.
    async fn delegation_status(
        conn: &mut SqliteConnection,
        delegation_id: &str,
        employee_id: &str,
        company_id: &str,
    ) -> Result<Option<String>> {
        let status: Option<String> = sqlx::query_scalar(
            "SELECT dg.status FROM delegations dg \
             JOIN employees delegante ON delegante.id = dg.delegante_id \
             JOIN positions p ON p.id = delegante.position_id \
             JOIN departments d ON d.id = p.department_id \
             WHERE dg.id = ? AND dg.delegado_id = ? AND d.company_id = ?",
        )
        .bind(delegation_id)
        .bind(employee_id)
        .bind(company_id)
        .fetch_optional(&mut *conn)
        .await?;
        Ok(status)
    }

    async fn snapshot_in(
        conn: &mut SqliteConnection,
        employee_id: &str,
        company_id: &str,
    ) -> Result<OperationalSnapshot> {
        let scope = Self::load_scope(conn, employee_id, company_id).await?;
        Self::ensure_initial_event(conn, &scope).await?;

        let record: EventRecord = sqlx::query_as(&format!(
            "SELECT {EVENT_COLUMNS} FROM employee_operational_events \
             WHERE employee_id = ? ORDER BY rowid DESC LIMIT 1"
        ))
        .bind(employee_id)
        .fetch_one(&mut *conn)
        .await?;

        let transition = record.into_transition();
        Ok(OperationalSnapshot {
            employee_id: transition.employee_id.clone(),
            state: transition.new_state,
            cadastral_active: scope.cadastral_active(),
            last_transition: transition,
        })
    }

    /// Garante o registro inicial e retorna o estado atual.
    ///
    /// Funcionários criados após a migration 031 já nascem com o evento
    /// inicial (trigger); o registro aqui cobre apenas bancos em que o
    /// evento esteja ausente, derivando o estado do cadastro em vez de
    /// inventar um estado sem lastro.
    async fn ensure_initial_event(
        conn: &mut SqliteConnection,
        scope: &EmployeeScope,
    ) -> Result<OperationalState> {
        let latest: Option<String> = sqlx::query_scalar(
            "SELECT new_state FROM employee_operational_events \
             WHERE employee_id = ? ORDER BY rowid DESC LIMIT 1",
        )
        .bind(&scope.id)
        .fetch_optional(&mut *conn)
        .await?;

        if let Some(state) = latest {
            return Ok(OperationalState::from_db(&state).unwrap_or(OperationalState::Terminated));
        }

        let initial = scope.derived_initial_state();
        let responsible_id =
            Self::resolve_responsible_id(conn, &scope.id, &scope.company_id).await?;
        sqlx::query(
            "INSERT INTO employee_operational_events \
             (id, employee_id, installation_id, company_id, previous_state, new_state, \
              origin, reason, actor_id, delegation_id, responsible_id, position_id, \
              department_id, occurred_at) \
             VALUES (?, ?, ?, ?, NULL, ?, 'system', \
                     'Estado operacional inicial derivado do cadastro', \
                     NULL, NULL, ?, ?, ?, datetime('now'))",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&scope.id)
        .bind(&scope.installation_id)
        .bind(&scope.company_id)
        .bind(initial.as_str())
        .bind(responsible_id.as_deref())
        .bind(&scope.position_id)
        .bind(&scope.department_id)
        .execute(&mut *conn)
        .await?;

        Ok(initial)
    }

    async fn resolve_responsible_id(
        conn: &mut SqliteConnection,
        employee_id: &str,
        company_id: &str,
    ) -> Result<Option<String>> {
        let chain = Self::chain_links(conn, employee_id, company_id).await?;
        Ok(chain
            .into_iter()
            .find(|link| link.eligible)
            .map(|link| link.employee_id))
    }

    async fn chain_links(
        conn: &mut SqliteConnection,
        employee_id: &str,
        company_id: &str,
    ) -> Result<Vec<ResponsibilityLink>> {
        // A CTE carrega o caminho visitado (`path`) e nunca revisita um
        // elo: um ciclo de supervisão forjado por escrita direta
        // (A ↔ B, auto-supervisão) termina no primeiro repetido em vez
        // de gerar milhares de elos, e o próprio funcionário nunca
        // aparece na própria cadeia — sem isso, ele viraria o
        // responsável por si mesmo (auto-aprovação). Com ciclo, a
        // resolução escolhe o próximo elo válido antes do repetido
        // ou recai sobre o proprietário. A hierarquia já previne
        // ciclos no caminho normal (`is_in_supervisor_chain`); isto é
        // a defesa para dados legados/forjados. O trigger de escopo
        // da migration 031 resolve o responsável com a mesma regra.
        let rows: Vec<ChainRecord> = sqlx::query_as(
            "WITH RECURSIVE chain(id, supervisor_id, depth, path) AS ( \
                 SELECT e.id, e.supervisor_id, 0, '/' || e.id || '/' \
                 FROM employees e \
                 JOIN positions p ON p.id = e.position_id \
                 JOIN departments d ON d.id = p.department_id \
                 WHERE e.id = ?1 AND d.company_id = ?2 \
                 UNION ALL \
                 SELECT e.id, e.supervisor_id, c.depth + 1, \
                        c.path || e.id || '/' \
                 FROM employees e \
                 JOIN chain c ON e.id = c.supervisor_id \
                 WHERE c.depth < ?3 \
                   AND instr(c.path, '/' || e.id || '/') = 0 \
             ) \
             SELECT e.id, e.name, e.status, c.depth, \
                    (SELECT ev.new_state FROM employee_operational_events ev \
                     WHERE ev.employee_id = e.id ORDER BY ev.rowid DESC LIMIT 1) AS state \
             FROM chain c \
             JOIN employees e ON e.id = c.id \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             WHERE c.depth > 0 AND c.id <> ?1 AND d.company_id = ?2 \
             ORDER BY c.depth",
        )
        .bind(employee_id)
        .bind(company_id)
        .bind(RECURSION_GUARD)
        .fetch_all(&mut *conn)
        .await?;

        Ok(rows.into_iter().map(ChainRecord::into_link).collect())
    }

    async fn chain_links_pool(
        &self,
        employee_id: &str,
        company_id: &str,
    ) -> Result<Vec<ResponsibilityLink>> {
        let mut conn = self.pool.acquire().await?;
        Self::chain_links(&mut conn, employee_id, company_id).await
    }

    async fn load_scope(
        conn: &mut SqliteConnection,
        employee_id: &str,
        company_id: &str,
    ) -> Result<EmployeeScope> {
        let scope: Option<EmployeeScope> = sqlx::query_as(
            "SELECT e.id, e.status, e.position_id, d.id AS department_id, \
                    c.id AS company_id, c.installation_id \
             FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE e.id = ? AND c.id = ?",
        )
        .bind(employee_id)
        .bind(company_id)
        .fetch_optional(&mut *conn)
        .await?;

        scope.ok_or_else(|| OperationalStateError::EmployeeUnavailable.into())
    }

    async fn load_scope_pool(&self, employee_id: &str, company_id: &str) -> Result<EmployeeScope> {
        let mut conn = self.pool.acquire().await?;
        Self::load_scope(&mut conn, employee_id, company_id).await
    }

    async fn fetch_event(conn: &mut SqliteConnection, id: &str) -> Result<OperationalTransition> {
        let record: EventRecord = sqlx::query_as(&format!(
            "SELECT {EVENT_COLUMNS} FROM employee_operational_events WHERE id = ?"
        ))
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
        Ok(record.into_transition())
    }
}
