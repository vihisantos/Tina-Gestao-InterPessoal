//! Conversa de grupo por setor: uma sessão ativa por departamento,
//! mensagens do proprietário e respostas dos funcionários do setor com
//! autoria real persistida (`author_employee_id`).
//!
//! O grupo não inventa presença nem resposta: quem responde é o
//! runtime existente do funcionário, e a resposta só entra aqui depois
//! de entregue (resultado retido para revisão não é publicado).

use serde::Serialize;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::core::authorization::Operation;
use crate::error::{Result, TinaError};
use crate::TinaApp;

/// Sessão de grupo de um setor.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupChatSession {
    /// Identificador da sessão de grupo.
    pub id: String,
    /// Setor dono do grupo.
    pub department_id: String,
    /// Título persistido (nome real do setor na criação).
    pub title: String,
    /// Criação da sessão.
    pub created_at: String,
    /// Última atividade real persistida.
    pub updated_at: String,
    /// Arquivamento; nulo significa grupo ativo.
    pub archived_at: Option<String>,
}

/// Mensagem do grupo com autoria real.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupChatMessage {
    /// Identificador da mensagem.
    pub id: String,
    /// Papel: `user` (proprietário) ou `assistant` (funcionário).
    pub role: String,
    /// Conteúdo textual.
    pub content: String,
    /// Data de criação.
    pub created_at: String,
    /// Funcionário autor, quando a mensagem é de um funcionário.
    pub author_employee_id: Option<String>,
    /// Nome real do autor no momento da leitura.
    pub author_name: Option<String>,
    /// Cargo real do autor no momento da leitura.
    pub author_position: Option<String>,
}

fn validate_id(id: &str) -> Result<()> {
    if Uuid::parse_str(id).is_err() {
        return Err(TinaError::Validation(
            "identificador de mensagem inválido".into(),
        ));
    }
    Ok(())
}

const SESSION_COLUMNS: &str = "id, department_id, title, created_at, updated_at, archived_at";

/// Abre (criando se preciso) a sessão ativa do grupo do setor.
///
/// Setor ou empresa inativos, ou fora da instalação, não abrem grupo.
/// Reabrir devolve a mesma sessão ativa, sem duplicar.
pub(crate) async fn open_group(
    pool: &SqlitePool,
    installation: &str,
    department: &str,
) -> Result<GroupChatSession> {
    let mut tx = pool.begin().await?;
    let existing: Option<GroupChatSession> = sqlx::query_as(&format!(
        "SELECT {SESSION_COLUMNS} FROM chat_sessions \
         WHERE installation_id = ? AND department_id = ? AND archived_at IS NULL"
    ))
    .bind(installation)
    .bind(department)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = existing {
        tx.commit().await?;
        return Ok(row);
    }
    let id = Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO chat_sessions(id, installation_id, title, department_id) \
         SELECT ?, ?, substr(d.name, 1, 120), d.id \
         FROM departments d JOIN companies c ON c.id = d.company_id \
         WHERE d.id = ? AND d.status = 'active' AND c.status = 'active' \
           AND c.installation_id = ?",
    )
    .bind(&id)
    .bind(installation)
    .bind(department)
    .bind(installation)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() != 1 {
        return Err(TinaError::Unauthorized(
            "setor não encontrado ou inativo nesta instalação".into(),
        ));
    }
    let row: GroupChatSession = sqlx::query_as(&format!(
        "SELECT {SESSION_COLUMNS} FROM chat_sessions WHERE id = ? AND installation_id = ?"
    ))
    .bind(&id)
    .bind(installation)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

async fn active_group_id(
    conn: &mut sqlx::SqliteConnection,
    installation: &str,
    department: &str,
) -> Result<String> {
    sqlx::query_scalar(
        "SELECT id FROM chat_sessions \
         WHERE installation_id = ? AND department_id = ? AND archived_at IS NULL",
    )
    .bind(installation)
    .bind(department)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| TinaError::Unauthorized("grupo do setor não está aberto".into()))
}

/// Histórico do grupo com autoria, mais recentes 500 em ordem cronológica.
pub(crate) async fn list_messages(
    pool: &SqlitePool,
    installation: &str,
    department: &str,
) -> Result<Vec<GroupChatMessage>> {
    let mut conn = pool.acquire().await?;
    let session = active_group_id(&mut conn, installation, department).await?;
    Ok(sqlx::query_as(
        "SELECT id, role, content, created_at, author_employee_id, author_name, author_position FROM ( \
           SELECT m.id, m.role, m.content, m.created_at, m.author_employee_id, \
                  e.name AS author_name, p.name AS author_position, m.rowid AS message_order \
           FROM chat_messages m \
           LEFT JOIN employees e ON e.id = m.author_employee_id \
           LEFT JOIN positions p ON p.id = e.position_id \
           WHERE m.session_id = ? AND m.installation_id = ? \
           ORDER BY m.created_at DESC, m.rowid DESC LIMIT 500 \
         ) ORDER BY created_at ASC, message_order ASC",
    )
    .bind(&session)
    .bind(installation)
    .fetch_all(&mut *conn)
    .await?)
}

async fn append(
    pool: &SqlitePool,
    installation: &str,
    department: &str,
    message_id: &str,
    role: &str,
    author_employee: Option<&str>,
    content: &str,
) -> Result<GroupChatMessage> {
    validate_id(message_id)?;
    let limit = if role == "user" {
        crate::infra::chat::MAX_USER_MESSAGE_BYTES
    } else {
        100_000
    };
    if content.trim().is_empty() || content.len() > limit {
        return Err(TinaError::Validation(
            "mensagem inválida ou extensa demais".into(),
        ));
    }
    let mut tx = pool.begin().await?;
    let session = active_group_id(&mut tx, installation, department).await?;
    // Resposta só de funcionário ativo do próprio setor, em empresa
    // ativa da instalação. A trigger da migration 045 impõe o mesmo
    // escopo no banco, mesmo para escrita direta.
    let inserted = match author_employee {
        Some(employee) => {
            sqlx::query(
                "INSERT INTO chat_messages(id, session_id, installation_id, role, content, author_employee_id) \
                 SELECT ?, ?, ?, 'assistant', ?, e.id \
                 FROM employees e \
                 JOIN positions p ON p.id = e.position_id \
                 JOIN departments d ON d.id = p.department_id \
                 JOIN companies c ON c.id = d.company_id \
                 WHERE e.id = ? AND p.department_id = ? \
                   AND e.status = 'active' AND p.status = 'active' \
                   AND d.status = 'active' AND c.status = 'active' \
                   AND c.installation_id = ? \
                 ON CONFLICT(id) DO NOTHING",
            )
            .bind(message_id)
            .bind(&session)
            .bind(installation)
            .bind(content)
            .bind(employee)
            .bind(department)
            .bind(installation)
            .execute(&mut *tx)
            .await?
        }
        None => {
            sqlx::query(
                "INSERT INTO chat_messages(id, session_id, installation_id, role, content) \
                 VALUES (?, ?, ?, 'user', ?) ON CONFLICT(id) DO NOTHING",
            )
            .bind(message_id)
            .bind(&session)
            .bind(installation)
            .bind(content)
            .execute(&mut *tx)
            .await?
        }
    };
    let message: GroupChatMessage = sqlx::query_as(
        "SELECT m.id, m.role, m.content, m.created_at, m.author_employee_id, \
                e.name AS author_name, p.name AS author_position \
         FROM chat_messages m \
         LEFT JOIN employees e ON e.id = m.author_employee_id \
         LEFT JOIN positions p ON p.id = e.position_id \
         WHERE m.id = ? AND m.session_id = ? AND m.installation_id = ? \
           AND m.role = ? AND m.content = ? AND m.author_employee_id IS ?",
    )
    .bind(message_id)
    .bind(&session)
    .bind(installation)
    .bind(role)
    .bind(content)
    .bind(author_employee)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        TinaError::Unauthorized("mensagem fora do grupo ou funcionário fora do setor".into())
    })?;
    if inserted.rows_affected() == 1 {
        sqlx::query(
            "UPDATE chat_sessions SET updated_at = datetime('now') \
             WHERE id = ? AND installation_id = ?",
        )
        .bind(&session)
        .bind(installation)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(message)
}

impl TinaApp {
    /// Abre o grupo do setor para o proprietário autenticado.
    pub async fn owner_open_group_chat(&self, department_id: &str) -> Result<GroupChatSession> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let row = open_group(db.pool(), &self.config().installation_id, department_id).await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Histórico do grupo do setor.
    pub async fn owner_group_chat_messages(
        &self,
        department_id: &str,
    ) -> Result<Vec<GroupChatMessage>> {
        self.require_owner(Operation::Read)?;
        let db = self.owner_database(Operation::Read)?;
        let rows = list_messages(db.pool(), &self.config().installation_id, department_id).await?;
        self.require_owner(Operation::Read)?;
        Ok(rows)
    }

    /// Mensagem do proprietário no grupo, idempotente por tentativa.
    pub async fn owner_append_group_chat_message(
        &self,
        department_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<GroupChatMessage> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let row = append(
            db.pool(),
            &self.config().installation_id,
            department_id,
            message_id,
            "user",
            None,
            content,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }

    /// Resposta entregue de um funcionário do setor, com autoria real.
    pub async fn owner_append_group_chat_reply(
        &self,
        department_id: &str,
        employee_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<GroupChatMessage> {
        self.require_owner(Operation::Write)?;
        let db = self.owner_database(Operation::Write)?;
        let row = append(
            db.pool(),
            &self.config().installation_id,
            department_id,
            message_id,
            "assistant",
            Some(employee_id),
            content,
        )
        .await?;
        self.require_owner(Operation::Write)?;
        Ok(row)
    }
}
