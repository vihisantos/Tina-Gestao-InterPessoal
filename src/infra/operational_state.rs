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

        let outcome = self
            .apply_transition(
                &mut conn,
                employee_id,
                company_id,
                new_state,
                origin,
                reason,
                actor_id,
                delegation_id,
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

        let outcome = self
            .apply_transition(
                &mut tx,
                employee_id,
                company_id,
                new_state,
                TransitionOrigin::Owner,
                reason,
                Some(owner_uuid),
                delegation_id,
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

    /// Estado operacional atual derivado do histórico.
    pub async fn current_state(
        &self,
        employee_id: &str,
        company_id: &str,
    ) -> Result<OperationalSnapshot> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;

        let outcome = self.snapshot_in(&mut conn, employee_id, company_id).await;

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

    /// Recupera os estados operacionais após o reinício do aplicativo.
    ///
    /// Execuções interrompidas (`working`/`awaiting_approval`) voltam a
    /// `available` com origem `recovery` — ou a `terminated`, se o
    /// cadastro foi inativado enquanto o aplicativo estava fechado.
    /// Suspensos permanecem suspensos: a recuperação nunca desbloqueia
    /// quem estava bloqueado. Chamado na inicialização da Tina.
    pub async fn recover_after_restart(
        &self,
        installation_id: &str,
    ) -> Result<OperationalRecoveryReport> {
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
            let target = if status == "active" {
                OperationalState::Available
            } else {
                OperationalState::Terminated
            };
            self.transition(
                &employee_id,
                &company_id,
                target,
                TransitionOrigin::Recovery,
                "Recuperação após reinício: execução interrompida encerrada",
                None,
                None,
            )
            .await?;
            report.recovered_employee_ids.push(employee_id);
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

    async fn apply_transition(
        &self,
        conn: &mut SqliteConnection,
        employee_id: &str,
        company_id: &str,
        new_state: OperationalState,
        origin: TransitionOrigin,
        reason: &str,
        actor_id: Option<&str>,
        delegation_id: Option<&str>,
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

        let effective_delegation: Option<&str> = delegation_id.or(current_link.as_deref());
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

        Self::fetch_event(conn, &id).await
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
        &self,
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
