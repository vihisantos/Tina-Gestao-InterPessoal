//! Sessões de chat vinculadas à identidade permanente do funcionário (#76).
//!
//! O chat central continua usando sessões com employee_id NULL. As sessões
//! individuais reutilizam chat_sessions/chat_messages, mas toda leitura e
//! escrita exige o par exato (instalação, funcionário, sessão).

use serde::Serialize;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::core::authorization::Operation;
use crate::error::{Result, TinaError};
use crate::infra::chat::ChatMessage;
use crate::TinaApp;

/// Sessão individual de um funcionário IA.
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
    /// Última atividade persistida.
    pub updated_at: String,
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

async fn ensure_employee_installation(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
) -> Result<()> {
    let belongs: i64 = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM employees e
            JOIN positions p ON p.id = e.position_id
            JOIN departments d ON d.id = p.department_id
            JOIN companies c ON c.id = d.company_id
            WHERE e.id = ? AND c.installation_id = ?
         )",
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

pub(crate) async fn create_session(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    id: &str,
    title: &str,
) -> Result<EmployeeChatSession> {
    validate_id(id)?;
    let title = validate_title(title)?;
    let inserted = sqlx::query(
        "INSERT INTO chat_sessions(id, installation_id, title, employee_id)
         SELECT ?, ?, ?, e.id
         FROM employees e
         JOIN positions p ON p.id = e.position_id
         JOIN departments d ON d.id = p.department_id
         JOIN companies c ON c.id = d.company_id
         WHERE e.id = ? AND e.status = 'active'
           AND p.status = 'active' AND d.status = 'active'
           AND c.status = 'active' AND c.installation_id = ?
         ON CONFLICT(id) DO NOTHING",
    )
    .bind(id)
    .bind(installation)
    .bind(&title)
    .bind(employee)
    .bind(installation)
    .execute(pool)
    .await?;
    if inserted.rows_affected() != 1 {
        return Err(TinaError::Unauthorized(
            "não foi possível criar o chat para este funcionário".into(),
        ));
    }
    Ok(sqlx::query_as(
        "SELECT id, employee_id, title, created_at, updated_at
         FROM chat_sessions
         WHERE id = ? AND installation_id = ? AND employee_id = ?",
    )
    .bind(id)
    .bind(installation)
    .bind(employee)
    .fetch_one(pool)
    .await?)
}

pub(crate) async fn list_sessions(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
) -> Result<Vec<EmployeeChatSession>> {
    ensure_employee_installation(pool, installation, employee).await?;
    Ok(sqlx::query_as(
        "SELECT id, employee_id, title, created_at, updated_at
         FROM chat_sessions
         WHERE installation_id = ? AND employee_id = ?
         ORDER BY updated_at DESC, id DESC LIMIT 100",
    )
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
        "UPDATE chat_sessions SET title = ?, updated_at = datetime('now')
         WHERE id = ? AND installation_id = ? AND employee_id = ?",
    )
    .bind(&title)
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
    Ok(sqlx::query_as(
        "SELECT id, employee_id, title, created_at, updated_at
         FROM chat_sessions
         WHERE id = ? AND installation_id = ? AND employee_id = ?",
    )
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
         WHERE id = ? AND installation_id = ? AND employee_id = ?)",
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
        "SELECT id, role, content, created_at, tool_call_id, tool_calls_json
         FROM (
             SELECT m.id, m.role, m.content, m.created_at, m.tool_call_id,
                    m.tool_calls_json, m.rowid AS message_order
             FROM chat_messages m
             JOIN chat_sessions s
               ON s.id = m.session_id AND s.installation_id = m.installation_id
             WHERE s.id = ? AND s.installation_id = ? AND s.employee_id = ?
             ORDER BY m.created_at DESC, m.rowid DESC LIMIT 500
         )
         ORDER BY created_at ASC, message_order ASC",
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
    if !matches!(role, "user" | "assistant") || content.trim().is_empty() || content.len() > limit {
        return Err(TinaError::Validation(
            "mensagem inválida ou extensa demais".into(),
        ));
    }
    validate_id(id)?;
    let mut tx = pool.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO chat_messages(id, session_id, installation_id, role, content)
         SELECT ?, s.id, s.installation_id, ?, ?
         FROM chat_sessions s
         JOIN employees e ON e.id = s.employee_id
         JOIN positions p ON p.id = e.position_id
         JOIN departments d ON d.id = p.department_id
         JOIN companies c ON c.id = d.company_id
         WHERE s.id = ? AND s.installation_id = ? AND s.employee_id = ?
           AND c.installation_id = ?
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
        "SELECT id, role, content, created_at, tool_call_id, tool_calls_json
         FROM chat_messages
         WHERE id = ? AND session_id = ? AND installation_id = ?
           AND role = ? AND content = ?",
    )
    .bind(id)
    .bind(session)
    .bind(installation)
    .bind(role)
    .bind(content)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| TinaError::Unauthorized("mensagem não pertence a esta sessão".into()))?;
    if inserted.rows_affected() == 1 {
        sqlx::query(
            "UPDATE chat_sessions SET updated_at = datetime('now')
             WHERE id = ? AND installation_id = ? AND employee_id = ?",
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
    /// Cria uma sessão individual para um funcionário ativo da instalação.
    pub async fn owner_create_employee_chat(
        &self,
        employee_id: &str,
        title: &str,
    ) -> Result<EmployeeChatSession> {
        self.require_owner(Operation::Write)?;
        let id = Uuid::new_v4().to_string();
        let db = self.owner_database(Operation::Write)?;
        let session = create_session(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            &id,
            title,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(session)
    }

    /// Lista sessões da identidade de um funcionário, inclusive histórico de inativos.
    pub async fn owner_list_employee_chats(
        &self,
        employee_id: &str,
    ) -> Result<Vec<EmployeeChatSession>> {
        self.require_owner(Operation::Read)?;
        let db = self.owner_database(Operation::Read)?;
        let sessions =
            list_sessions(db.pool(), &self.config().installation_id, employee_id).await?;
        self.require_owner(Operation::Read)?;
        Ok(sessions)
    }

    /// Renomeia uma sessão sem alterar a identidade dona do histórico.
    pub async fn owner_rename_employee_chat(
        &self,
        employee_id: &str,
        session_id: &str,
        title: &str,
    ) -> Result<EmployeeChatSession> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let session = rename_session(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            session_id,
            title,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(session)
    }

    /// Consulta histórico somente quando sessão e funcionário correspondem.
    pub async fn owner_employee_chat_messages(
        &self,
        employee_id: &str,
        session_id: &str,
    ) -> Result<Vec<ChatMessage>> {
        self.require_owner(Operation::Read)?;
        let db = self.owner_database(Operation::Read)?;
        let messages = list_messages(
            db.pool(),
            &self.config().installation_id,
            employee_id,
            session_id,
        )
        .await?;
        self.require_owner(Operation::Read)?;
        Ok(messages)
    }

    /// Persiste mensagem do proprietário no chat individual, com idempotência.
    pub async fn owner_append_employee_chat_message(
        &self,
        employee_id: &str,
        session_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<ChatMessage> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let message = append_message(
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
        Ok(message)
    }

    /// Persiste resposta concluída do funcionário na mesma sessão e identidade.
    pub async fn owner_append_employee_chat_reply(
        &self,
        employee_id: &str,
        session_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<ChatMessage> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let message = append_message(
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
        Ok(message)
    }
}
