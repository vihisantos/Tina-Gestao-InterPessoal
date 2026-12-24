//! Sessões de chat vinculadas à identidade permanente do funcionário (#76/#77).

use serde::Serialize;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::core::authorization::Operation;
use crate::error::{Result, TinaError};
use crate::infra::chat::ChatMessage;
use crate::TinaApp;

/// Sessão individual com estado e vínculo de continuação persistidos.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeChatSession {
    /// Identificador estável da sessão.
    pub id: String,
    /// Identidade permanente do funcionário dono do histórico.
    pub employee_id: String,
    /// Título exibido na lista de sessões.
    pub title: String,
    /// Criação da sessão.
    pub created_at: String,
    /// Última atividade real persistida na sessão.
    pub updated_at: String,
    /// Momento do arquivamento; nulo significa sessão ativa.
    pub archived_at: Option<String>,
    /// Sessão anterior da qual esta é uma continuação explícita.
    pub continued_from_session_id: Option<String>,
}

fn validate_title(title: &str) -> Result<String> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(TinaError::Validation("título inválido".into()));
    }
    Ok(title.to_owned())
}

fn validate_id(id: &str) -> Result<()> {
    if Uuid::parse_str(id).is_err() {
        return Err(TinaError::Validation(
            "identificador de sessão inválido".into(),
        ));
    }
    Ok(())
}

const SESSION_COLUMNS: &str = "id, employee_id, title, created_at, updated_at, archived_at, continued_from_session_id";

async fn ensure_employee_installation(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
) -> Result<()> {
    let belongs: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM employees e
         JOIN positions p ON p.id=e.position_id
         JOIN departments d ON d.id=p.department_id
         JOIN companies c ON c.id=d.company_id
         WHERE e.id=? AND c.installation_id=?)",
    )
    .bind(employee)
    .bind(installation)
    .fetch_one(pool)
    .await?;

    if belongs != 1 {
        return Err(TinaError::Unauthorized(
            "funcionário não encontrado nesta instalação".into(),
        ));
    }
    Ok(())
}

async fn create_session_in(
    conn: &mut sqlx::SqliteConnection,
    installation: &str,
    employee: &str,
    id: &str,
    title: &str,
    continued_from: Option<&str>,
) -> Result<EmployeeChatSession> {
    validate_id(id)?;
    let title = validate_title(title)?;
    let inserted = sqlx::query(
        "INSERT INTO chat_sessions(id, installation_id, title, employee_id, continued_from_session_id)
         SELECT ?, ?, ?, e.id, ?
         FROM employees e
         JOIN positions p ON p.id=e.position_id
         JOIN departments d ON d.id=p.department_id
         JOIN companies c ON c.id=d.company_id
         WHERE e.id=? AND e.status='active' AND p.status='active'
           AND d.status='active' AND c.status='active' AND c.installation_id=?
         ON CONFLICT(id) DO NOTHING",
    )
    .bind(id)
    .bind(installation)
    .bind(title)
    .bind(continued_from)
    .bind(employee)
    .bind(installation)
    .execute(&mut *conn)
    .await?;

    if inserted.rows_affected() != 1 {
        return Err(TinaError::Unauthorized(
            "não foi possível criar o chat para este funcionário".into(),
        ));
    }

    let sql = format!(
        "SELECT {SESSION_COLUMNS} FROM chat_sessions
         WHERE id=? AND installation_id=? AND employee_id=?"
    );
    Ok(sqlx::query_as(&sql)
        .bind(id)
        .bind(installation)
        .bind(employee)
        .fetch_one(&mut *conn)
        .await?)
}

pub(crate) async fn create_session(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    id: &str,
    title: &str,
) -> Result<EmployeeChatSession> {
    let mut tx = pool.begin().await?;
    let row = create_session_in(&mut *tx, installation, employee, id, title, None).await?;
    tx.commit().await?;
    Ok(row)
}

pub(crate) async fn list_sessions(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
) -> Result<Vec<EmployeeChatSession>> {
    ensure_employee_installation(pool, installation, employee).await?;
    let sql = format!(
        "SELECT {SESSION_COLUMNS} FROM chat_sessions
         WHERE installation_id=? AND employee_id=?
         ORDER BY (archived_at IS NULL) DESC, updated_at DESC, id DESC LIMIT 100"
    );
    Ok(sqlx::query_as(&sql)
        .bind(installation)
        .bind(employee)
        .fetch_all(pool)
        .await?)
}

pub(crate) async fn rename_session(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    session: &str,
    title: &str,
) -> Result<EmployeeChatSession> {
    let title = validate_title(title)?;
    let updated = sqlx::query(
        "UPDATE chat_sessions SET title=?
         WHERE id=? AND installation_id=? AND employee_id=?",
    )
    .bind(title)
    .bind(session)
    .bind(installation)
    .bind(employee)
    .execute(pool)
    .await?;

    if updated.rows_affected() != 1 {
        return Err(TinaError::Unauthorized(
            "sessão não encontrada para este funcionário".into(),
        ));
    }

    let sql = format!(
        "SELECT {SESSION_COLUMNS} FROM chat_sessions
         WHERE id=? AND installation_id=? AND employee_id=?"
    );
    Ok(sqlx::query_as(&sql)
        .bind(session)
        .bind(installation)
        .bind(employee)
        .fetch_one(pool)
        .await?)
}

/// Arquiva a sessão ativa e cria outra em uma única transação.
pub(crate) async fn start_session(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    current: Option<&str>,
    id: &str,
    title: &str,
) -> Result<EmployeeChatSession> {
    let mut tx = pool.begin().await?;

    // A primeira instrução é uma escrita: serializa transições concorrentes
    // antes de validar a sessão selecionada e inserir a sucessora.
    sqlx::query(
        "UPDATE chat_sessions
         SET archived_at=COALESCE(archived_at, datetime('now'))
         WHERE installation_id=? AND employee_id=? AND archived_at IS NULL",
    )
    .bind(installation)
    .bind(employee)
    .execute(&mut *tx)
    .await?;

    if let Some(current) = current {
        let exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM chat_sessions
             WHERE id=? AND installation_id=? AND employee_id=?)",
        )
        .bind(current)
        .bind(installation)
        .bind(employee)
        .fetch_one(&mut *tx)
        .await?;

        if exists != 1 {
            return Err(TinaError::Unauthorized(
                "sessão atual não pertence a este funcionário".into(),
            ));
        }
    }

    let row = create_session_in(&mut *tx, installation, employee, id, title, None).await?;
    tx.commit().await?;
    Ok(row)
}

/// Cria uma continuação vinculada à origem e arquiva a origem atomicamente.
pub(crate) async fn continue_session(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    source: &str,
    id: &str,
) -> Result<EmployeeChatSession> {
    let mut tx = pool.begin().await?;

    sqlx::query(
        "UPDATE chat_sessions
         SET archived_at=COALESCE(archived_at, datetime('now'))
         WHERE installation_id=? AND employee_id=? AND archived_at IS NULL",
    )
    .bind(installation)
    .bind(employee)
    .execute(&mut *tx)
    .await?;

    let exists: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM chat_sessions
         WHERE id=? AND installation_id=? AND employee_id=?)",
    )
    .bind(source)
    .bind(installation)
    .bind(employee)
    .fetch_one(&mut *tx)
    .await?;

    if exists != 1 {
        return Err(TinaError::Unauthorized(
            "sessão de origem não pertence a este funcionário".into(),
        ));
    }

    let source_title: String = sqlx::query_scalar(
        "SELECT title FROM chat_sessions
         WHERE id=? AND installation_id=? AND employee_id=?",
    )
    .bind(source)
    .bind(installation)
    .bind(employee)
    .fetch_one(&mut *tx)
    .await?;
    let title = format!(
        "Continuação: {}",
        source_title.chars().take(105).collect::<String>()
    );

    let row = create_session_in(
        &mut *tx,
        installation,
        employee,
        id,
        &title,
        Some(source),
    )
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Reabre uma sessão e arquiva qualquer outra ativa, sem tocar nas mensagens.
pub(crate) async fn reopen_session(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    session: &str,
) -> Result<EmployeeChatSession> {
    let mut tx = pool.begin().await?;

    sqlx::query(
        "UPDATE chat_sessions
         SET archived_at=COALESCE(archived_at, datetime('now'))
         WHERE installation_id=? AND employee_id=? AND archived_at IS NULL AND id<>?",
    )
    .bind(installation)
    .bind(employee)
    .bind(session)
    .execute(&mut *tx)
    .await?;

    let exists: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM chat_sessions
         WHERE id=? AND installation_id=? AND employee_id=?)",
    )
    .bind(session)
    .bind(installation)
    .bind(employee)
    .fetch_one(&mut *tx)
    .await?;

    if exists != 1 {
        return Err(TinaError::Unauthorized(
            "sessão não encontrada para este funcionário".into(),
        ));
    }

    sqlx::query(
        "UPDATE chat_sessions SET archived_at=NULL
         WHERE id=? AND installation_id=? AND employee_id=?",
    )
    .bind(session)
    .bind(installation)
    .bind(employee)
    .execute(&mut *tx)
    .await?;

    let sql = format!(
        "SELECT {SESSION_COLUMNS} FROM chat_sessions
         WHERE id=? AND installation_id=? AND employee_id=?"
    );
    let row = sqlx::query_as(&sql)
        .bind(session)
        .bind(installation)
        .bind(employee)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(row)
}

pub(crate) async fn archive_session(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    session: &str,
) -> Result<EmployeeChatSession> {
    let updated = sqlx::query(
        "UPDATE chat_sessions
         SET archived_at=COALESCE(archived_at, datetime('now'))
         WHERE id=? AND installation_id=? AND employee_id=?",
    )
    .bind(session)
    .bind(installation)
    .bind(employee)
    .execute(pool)
    .await?;

    if updated.rows_affected() != 1 {
        return Err(TinaError::Unauthorized(
            "sessão não encontrada para este funcionário".into(),
        ));
    }

    let sql = format!(
        "SELECT {SESSION_COLUMNS} FROM chat_sessions
         WHERE id=? AND installation_id=? AND employee_id=?"
    );
    Ok(sqlx::query_as(&sql)
        .bind(session)
        .bind(installation)
        .bind(employee)
        .fetch_one(pool)
        .await?)
}

pub(crate) async fn list_messages(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    session: &str,
) -> Result<Vec<ChatMessage>> {
    ensure_employee_installation(pool, installation, employee).await?;

    let exists: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM chat_sessions
         WHERE id=? AND installation_id=? AND employee_id=?)",
    )
    .bind(session)
    .bind(installation)
    .bind(employee)
    .fetch_one(pool)
    .await?;

    if exists != 1 {
        return Err(TinaError::Unauthorized(
            "sessão não encontrada para este funcionário".into(),
        ));
    }

    Ok(sqlx::query_as(
        "SELECT id, role, content, created_at, tool_call_id, tool_calls_json FROM (
           SELECT m.id,m.role,m.content,m.created_at,m.tool_call_id,m.tool_calls_json,m.rowid AS message_order
           FROM chat_messages m
           JOIN chat_sessions s ON s.id=m.session_id AND s.installation_id=m.installation_id
           WHERE s.id=? AND s.installation_id=? AND s.employee_id=?
           ORDER BY m.created_at DESC,m.rowid DESC LIMIT 500
         ) ORDER BY created_at ASC,message_order ASC",
    )
    .bind(session)
    .bind(installation)
    .bind(employee)
    .fetch_all(pool)
    .await?)
}

pub(crate) async fn append_message(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    session: &str,
    id: &str,
    role: &str,
    content: &str,
) -> Result<ChatMessage> {
    let limit = if role == "user" {
        crate::infra::chat::MAX_USER_MESSAGE_BYTES
    } else {
        100_000
    };

    if !matches!(role, "user" | "assistant") || content.trim().is_empty() || content.len() > limit
    {
        return Err(TinaError::Validation(
            "mensagem inválida ou extensa demais".into(),
        ));
    }
    validate_id(id)?;

    let mut tx = pool.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO chat_messages(id,session_id,installation_id,role,content)
         SELECT ?,s.id,s.installation_id,?,? FROM chat_sessions s
         JOIN employees e ON e.id=s.employee_id
         JOIN positions p ON p.id=e.position_id
         JOIN departments d ON d.id=p.department_id
         JOIN companies c ON c.id=d.company_id
         WHERE s.id=? AND s.installation_id=? AND s.employee_id=? AND c.installation_id=?
           AND s.archived_at IS NULL
         ON CONFLICT(id) DO NOTHING",
    )
    .bind(id)
    .bind(role)
    .bind(content)
    .bind(session)
    .bind(installation)
    .bind(employee)
    .bind(installation)
    .execute(&mut *tx)
    .await?;

    let message = sqlx::query_as(
        "SELECT id,role,content,created_at,tool_call_id,tool_calls_json
         FROM chat_messages
         WHERE id=? AND session_id=? AND installation_id=? AND role=? AND content=?",
    )
    .bind(id)
    .bind(session)
    .bind(installation)
    .bind(role)
    .bind(content)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        TinaError::Unauthorized(
            "sessão arquivada ou mensagem não pertence a este funcionário".into(),
        )
    })?;

    if inserted.rows_affected() == 1 {
        sqlx::query(
            "UPDATE chat_sessions SET updated_at=datetime('now')
             WHERE id=? AND installation_id=? AND employee_id=?",
        )
        .bind(session)
        .bind(installation)
        .bind(employee)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(message)
}

impl TinaApp {
    /// Cria uma sessão individual para um funcionário ativo.
    pub async fn owner_create_employee_chat(
        &self,
        employee_id: &str,
        title: &str,
    ) -> Result<EmployeeChatSession> {
        self.require_owner(Operation::Write)?;
        let id = Uuid::new_v4().to_string();
        let db = self.owner_database(Operation::Write)?;
        let row = create_session(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            &id,
            title,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Inicia um chat novo, arquivando a sessão ativa na mesma transação.
    pub async fn owner_start_employee_chat(
        &self,
        employee_id: &str,
        current: Option<&str>,
    ) -> Result<EmployeeChatSession> {
        self.require_owner(Operation::Write)?;
        let id = Uuid::new_v4().to_string();
        let db = self.owner_database(Operation::Write)?;
        let row = start_session(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            current,
            &id,
            "Nova conversa",
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Cria uma continuação com referência imutável à sessão de origem.
    pub async fn owner_continue_employee_chat(
        &self,
        employee_id: &str,
        source: &str,
    ) -> Result<EmployeeChatSession> {
        self.require_owner(Operation::Write)?;
        let id = Uuid::new_v4().to_string();
        let db = self.owner_database(Operation::Write)?;
        let row = continue_session(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            source,
            &id,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Reabre sessão arquivada, arquivando outra sessão ativa se necessário.
    pub async fn owner_reopen_employee_chat(
        &self,
        employee_id: &str,
        session: &str,
    ) -> Result<EmployeeChatSession> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let row = reopen_session(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            session,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Arquiva sessão sem remover mensagens ou referências.
    pub async fn owner_archive_employee_chat(
        &self,
        employee_id: &str,
        session: &str,
    ) -> Result<EmployeeChatSession> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let row = archive_session(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            session,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Lista sessões e metadados reais, inclusive arquivadas.
    pub async fn owner_list_employee_chats(
        &self,
        employee_id: &str,
    ) -> Result<Vec<EmployeeChatSession>> {
        self.require_owner(Operation::Read)?;
        let db = self.owner_database(Operation::Read)?;
        let rows = list_sessions(db.pool(), &self.config().installation_id, employee_id).await?;
        self.require_owner(Operation::Read)?;
        Ok(rows)
    }

    /// Renomeia sessão sem alterar mensagens ou identidade.
    pub async fn owner_rename_employee_chat(
        &self,
        employee_id: &str,
        session_id: &str,
        title: &str,
    ) -> Result<EmployeeChatSession> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let row = rename_session(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            session_id,
            title,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Consulta histórico apenas da sessão pertencente ao funcionário.
    pub async fn owner_employee_chat_messages(
        &self,
        employee_id: &str,
        session_id: &str,
    ) -> Result<Vec<ChatMessage>> {
        self.require_owner(Operation::Read)?;
        let db = self.owner_database(Operation::Read)?;
        let rows = list_messages(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            session_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(rows)
    }

    /// Persiste mensagem do proprietário com idempotência.
    pub async fn owner_append_employee_chat_message(
        &self,
        employee_id: &str,
        session_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<ChatMessage> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let row = append_message(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            session_id,
            message_id,
            "user",
            content,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Persiste resposta do funcionário na sessão individual.
    pub async fn owner_append_employee_chat_reply(
        &self,
        employee_id: &str,
        session_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<ChatMessage> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let row = append_message(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            session_id,
            message_id,
            "assistant",
            content,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }
}
