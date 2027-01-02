//! Credenciais individuais de agentes: registro, revogação e assinatura.
//!
//! Modelo de segurança (issue #55):
//! - Cada funcionário (agente) tem no máximo uma credencial ativa, com par de
//!   chaves Ed25519 próprio. A chave privada vive somente no cofre Windows
//!   (ver `agent_crypto`); o SQLite guarda apenas a chave pública.
//! - Assinar exige, na mesma transação: credencial ativa, funcionário ativo,
//!   escopo da instalação conferido pela cadeia
//!   funcionário → cargo → departamento → empresa → instalação, chave de
//!   assinatura correspondente à chave pública registrada e reserva de um
//!   nonce único (anti-replay). Os triggers da migration 025 reforçam essas
//!   regras no banco, mesmo para escritas fora deste módulo.
//! - Revogar é permanente e bloqueia novas assinaturas e verificações
//!   correntes, mas preserva a verificação histórica de assinaturas feitas
//!   enquanto a credencial estava ativa (auditoria, issue #56).
//! - Assinatura não substitui autorização: quem chama deve autorizar a
//!   operação antes de pedir a assinatura.

use ed25519_dalek::SigningKey;
use sqlx::{SqlitePool, Transaction};
use uuid::Uuid;

use crate::error::{Result, TinaError};
use crate::infra::agent_crypto;
use crate::infra::audit::{begin_owner_write, commit_owner_write, record_owner_success_event};

/// Domínio da assinatura de operações de agentes (separação de domínio).
const SIGNING_DOMAIN: &[u8] = b"tina-agent-sign-v1";

/// Credencial registrada de um agente (somente dados públicos).
#[derive(Debug, Clone)]
pub struct AgentCredential {
    /// Identidade da credencial.
    pub id: String,
    /// Funcionário dono da credencial.
    pub employee_id: String,
    /// Chave pública Ed25519 (32 bytes).
    pub public_key: [u8; 32],
    /// Verdadeiro quando a credencial já foi revogada.
    pub revoked: bool,
}

/// Resultado de uma assinatura: nonce reservado e assinatura produzida.
#[derive(Debug, Clone)]
pub struct SignedOperation {
    /// Credencial que assinou.
    pub credential_id: String,
    /// Nonce único consumido nesta assinatura (UUID textual, 36 caracteres).
    pub nonce: String,
    /// Assinatura Ed25519 (64 bytes) sobre domínio + nonce + mensagem.
    pub signature: [u8; 64],
}

/// Monta o payload efetivamente assinado: domínio, nonce e mensagem.
///
/// O nonce dentro do payload impede reaproveitar uma assinatura com outro
/// nonce, e a reserva única no banco impede assinar duas vezes com o mesmo
/// nonce. Atenção ao contrato anti-replay: `verify_operation` confirma que
/// o nonce foi reservado, mas não o consome — quem aceita a operação (a
/// auditoria da issue #56) deve registrar unicidade de
/// (credencial, nonce) por operação aceita para impedir que o mesmo trio
/// (nonce, mensagem, assinatura) seja apresentado de novo como operação
/// nova.
pub(crate) fn signing_payload(nonce: &str, message: &[u8]) -> Vec<u8> {
    let mut payload =
        Vec::with_capacity(SIGNING_DOMAIN.len() + 1 + nonce.len() + 1 + message.len());
    payload.extend_from_slice(SIGNING_DOMAIN);
    payload.push(0);
    payload.extend_from_slice(nonce.as_bytes());
    payload.push(0);
    payload.extend_from_slice(message);
    payload
}

/// Registra a chave pública de uma nova credencial para o funcionário.
///
/// O banco rejeita o registro se o funcionário não estiver ativo ou já
/// tiver uma credencial ativa (rotação exige revogar antes). Retorna a
/// identidade da credencial criada.
///
/// Uso interno de semeadura/teste: não é o caminho do proprietário
/// (esse é [`provision_credential`], que guarda a privada no cofre e
/// gera o evento organizacional) e por isso não gera evento próprio.
pub(crate) async fn register_credential(
    pool: &SqlitePool,
    employee_id: &str,
    public_key: &[u8; 32],
) -> Result<String> {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO agent_credentials (id, employee_id, public_key, algorithm) \
         VALUES (?, ?, ?, 'Ed25519')",
    )
    .bind(&id)
    .bind(employee_id)
    .bind(public_key.as_slice())
    .execute(pool)
    .await?;
    Ok(id)
}

/// Revoga uma credencial de forma permanente, no escopo da instalação
/// do proprietário.
///
/// Revogar uma credencial já revogada (ou de outra instalação) é um
/// erro de validação, para que o chamador não presuma uma transição
/// que não ocorreu — e falha assim não gera evento de sucesso. A
/// revogação e o evento organizacional pousam na mesma transação, com
/// autoria do proprietário validada contra a instalação; os metadados
/// levam só o funcionário e o algoritmo, nunca material de chave.
pub async fn revoke_credential(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    credential_id: &str,
) -> Result<()> {
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    let scope: Option<(String, String)> = sqlx::query_as(
        "SELECT c.employee_id, co.id FROM agent_credentials c \
         JOIN employees e ON e.id = c.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies co ON co.id = d.company_id \
         WHERE c.id = ? AND co.installation_id = ?",
    )
    .bind(credential_id)
    .bind(installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((employee_id, company_id)) = scope else {
        return Err(TinaError::Validation(
            "credencial inexistente ou já revogada".into(),
        ));
    };
    let result = sqlx::query(
        "UPDATE agent_credentials SET revoked_at = CURRENT_TIMESTAMP \
         WHERE id = ? AND revoked_at IS NULL",
    )
    .bind(credential_id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        return Err(TinaError::Validation(
            "credencial inexistente ou já revogada".into(),
        ));
    }
    let metadata = serde_json::json!({
        "employee_id": employee_id,
        "algorithm": "Ed25519",
    });
    record_owner_success_event(
        &mut tx,
        installation_id,
        Some(&company_id),
        "agent_credential",
        credential_id,
        "credential_revoke",
        owner_id,
        &metadata.to_string(),
    )
    .await?;
    commit_owner_write(tx, installation_id).await?;
    Ok(())
}

/// Busca a credencial ativa do funcionário, se existir.
pub async fn active_credential_for_employee(
    pool: &SqlitePool,
    employee_id: &str,
) -> Result<Option<AgentCredential>> {
    let row = sqlx::query(
        "SELECT id, employee_id, public_key, revoked_at FROM agent_credentials \
         WHERE employee_id = ? AND revoked_at IS NULL",
    )
    .bind(employee_id)
    .fetch_optional(pool)
    .await?;
    row.map(|row| credential_from_row(&row)).transpose()
}

/// Estado público da credencial de um funcionário, para revisão do
/// proprietário. Nunca expõe material de chave.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeCredentialStatus {
    /// Identidade da credencial mais recente do funcionário.
    pub credential_id: String,
    /// `true` quando a credencial pode assinar (não revogada).
    pub active: bool,
}

/// Estado da credencial do funcionário dentro da instalação.
///
/// Retorna a credencial ativa quando existe; senão, a revogada mais
/// recente; `None` quando o funcionário nunca teve credencial.
/// Funcionário de outra instalação é indistinguível de inexistente.
pub async fn credential_status_for_employee(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
) -> Result<Option<EmployeeCredentialStatus>> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT c.id, c.revoked_at FROM agent_credentials c \
         JOIN employees e ON e.id = c.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies co ON co.id = d.company_id \
         WHERE c.employee_id = ? AND co.installation_id = ? \
         ORDER BY (c.revoked_at IS NULL) DESC, c.rowid DESC LIMIT 1",
    )
    .bind(employee_id)
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    Ok(
        row.map(|(credential_id, revoked_at)| EmployeeCredentialStatus {
            credential_id,
            active: revoked_at.is_none(),
        }),
    )
}

/// Provisiona uma credencial completa no Windows: gera o par de chaves,
/// guarda a chave privada no cofre e registra a chave pública.
///
/// O registro e o evento organizacional de sucesso pousam na mesma
/// transação, com autoria do proprietário validada contra a instalação
/// e o funcionário conferido no escopo dela; os metadados levam só o
/// funcionário e o algoritmo, nunca material de chave (nem a pública).
/// Se o registro ou o evento falhar, a transação faz rollback e a
/// entrada do cofre é removida para não deixar chave privada órfã sem
/// credencial correspondente nem evento de sucesso enganoso.
#[cfg(target_os = "windows")]
pub async fn provision_credential(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    employee_id: &str,
) -> Result<String> {
    let credential_id = Uuid::new_v4();
    let key = agent_crypto::generate();
    agent_crypto::store_key(credential_id, &key)
        .map_err(|e| TinaError::Auth(format!("cofre Windows indisponível: {e}")))?;
    let public_key = key.verifying_key().to_bytes();
    let registered = async {
        let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
        let company_id: Option<String> = sqlx::query_scalar(
            "SELECT co.id FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies co ON co.id = d.company_id \
             WHERE e.id = ? AND co.installation_id = ?",
        )
        .bind(employee_id)
        .bind(installation_id)
        .fetch_optional(&mut *tx)
        .await?;
        let company_id = company_id.ok_or_else(|| {
            TinaError::Validation("funcionário não encontrado nesta instalação".into())
        })?;
        sqlx::query(
            "INSERT INTO agent_credentials (id, employee_id, public_key, algorithm) \
             VALUES (?, ?, ?, 'Ed25519')",
        )
        .bind(credential_id.to_string())
        .bind(employee_id)
        .bind(public_key.as_slice())
        .execute(&mut *tx)
        .await?;
        let metadata = serde_json::json!({
            "employee_id": employee_id,
            "algorithm": "Ed25519",
        });
        record_owner_success_event(
            &mut tx,
            installation_id,
            Some(&company_id),
            "agent_credential",
            &credential_id.to_string(),
            "credential_provision",
            owner_id,
            &metadata.to_string(),
        )
        .await?;
        commit_owner_write(tx, installation_id).await?;
        Ok::<(), TinaError>(())
    }
    .await;
    if let Err(error) = registered {
        let _ = agent_crypto::delete_key(credential_id);
        return Err(error);
    }
    Ok(credential_id.to_string())
}

/// Carrega a chave de assinatura do cofre e assina a operação.
///
/// Atalho Windows para `sign_operation` sem expor a chave privada ao
/// chamador: a chave nasce, é usada e morre dentro desta chamada.
#[cfg(target_os = "windows")]
pub async fn sign_operation_from_vault(
    pool: &SqlitePool,
    installation_id: &str,
    credential_id: &str,
    message: &[u8],
) -> Result<SignedOperation> {
    let uuid = Uuid::parse_str(credential_id)
        .map_err(|_| TinaError::Validation("identidade de credencial inválida".into()))?;
    let key = agent_crypto::load_key(uuid)
        .map_err(|e| TinaError::Auth(format!("cofre Windows indisponível: {e}")))?;
    sign_operation(pool, installation_id, credential_id, &key, message).await
}

/// Assina uma operação em nome da credencial, com anti-replay.
///
/// Exige credencial ativa de funcionário ativo dentro da instalação
/// indicada e chave correspondente à registrada. O nonce é reservado na
/// mesma transação; credencial revogada/inativa nunca chega a assinar.
pub async fn sign_operation(
    pool: &SqlitePool,
    installation_id: &str,
    credential_id: &str,
    key: &SigningKey,
    message: &[u8],
) -> Result<SignedOperation> {
    let mut tx = pool.begin().await?;
    let credential = fetch_scoped_credential(&mut tx, installation_id, credential_id)
        .await?
        .ok_or_else(|| TinaError::Auth("credencial inexistente nesta instalação".into()))?;
    if credential.revoked {
        return Err(TinaError::Auth("credencial revogada não assina".into()));
    }
    if key.verifying_key().to_bytes() != credential.public_key {
        return Err(TinaError::Auth(
            "chave de assinatura não corresponde à credencial".into(),
        ));
    }

    let nonce = Uuid::new_v4().to_string();
    // O trigger agent_nonce_active_credential revalida o estado ativo no
    // momento da reserva; uma revogação concorrente aborta a transação.
    sqlx::query("INSERT INTO agent_signing_nonces (credential_id, nonce) VALUES (?, ?)")
        .bind(credential_id)
        .bind(&nonce)
        .execute(&mut *tx)
        .await?;

    let signature = agent_crypto::sign(key, &signing_payload(&nonce, message));
    tx.commit().await?;
    Ok(SignedOperation {
        credential_id: credential_id.to_string(),
        nonce,
        signature,
    })
}

/// Verifica uma assinatura como operação corrente.
///
/// Só aceita credencial ainda ativa, funcionário ativo, escopo da
/// instalação conferido e nonce previamente reservado. É a verificação
/// para aceitar uma operação nova. Não consome o nonce: registrar a
/// unicidade de (credencial, nonce) da operação aceita é obrigação de
/// quem aceita (ver o contrato anti-replay em `signing_payload`).
pub async fn verify_operation(
    pool: &SqlitePool,
    installation_id: &str,
    credential_id: &str,
    nonce: &str,
    message: &[u8],
    signature: &[u8; 64],
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let Some(credential) = fetch_scoped_credential(&mut tx, installation_id, credential_id).await?
    else {
        return Ok(false);
    };
    if credential.revoked {
        return Ok(false);
    }
    if !nonce_was_reserved(&mut tx, credential_id, nonce).await? {
        return Ok(false);
    }
    Ok(agent_crypto::verify(
        &credential.public_key,
        &signing_payload(nonce, message),
        signature,
    ))
}

/// Verifica uma assinatura histórica, mesmo após a revogação.
///
/// Usada pela auditoria para conferir operações assinadas enquanto a
/// credencial estava ativa. Exige que o nonce tenha sido reservado (a
/// reserva só ocorre com a credencial ativa), o que prova que a assinatura
/// pertence ao período de validade da credencial.
///
/// O escopo da instalação é conferido pela mesma cadeia de
/// `verify_operation` (funcionário → cargo → departamento → empresa →
/// instalação), mas sem os filtros de funcionário ativo e credencial não
/// revogada: a cadeia continua existindo após revogação ou desativação, e
/// uma credencial de outra instalação é indistinguível de inexistente
/// para o chamador.
pub async fn verify_historical(
    pool: &SqlitePool,
    installation_id: &str,
    credential_id: &str,
    nonce: &str,
    message: &[u8],
    signature: &[u8; 64],
) -> Result<bool> {
    let row = sqlx::query(
        "SELECT c.public_key FROM agent_credentials c \
         JOIN employees e ON e.id = c.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies co ON co.id = d.company_id \
         WHERE c.id = ? AND co.installation_id = ?",
    )
    .bind(credential_id)
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    let public_key = public_key_from_row(&row)?;
    let reserved: Option<String> = sqlx::query_scalar(
        "SELECT nonce FROM agent_signing_nonces WHERE credential_id = ? AND nonce = ?",
    )
    .bind(credential_id)
    .bind(nonce)
    .fetch_optional(pool)
    .await?;
    if reserved.is_none() {
        return Ok(false);
    }
    Ok(agent_crypto::verify(
        &public_key,
        &signing_payload(nonce, message),
        signature,
    ))
}

/// Busca a credencial garantindo funcionário ativo e escopo da instalação.
///
/// O escopo segue a cadeia funcionário → cargo → departamento → empresa →
/// instalação; uma credencial de outra instalação é indistinguível de
/// inexistente para o chamador.
async fn fetch_scoped_credential(
    tx: &mut Transaction<'_, sqlx::Sqlite>,
    installation_id: &str,
    credential_id: &str,
) -> Result<Option<AgentCredential>> {
    let row = sqlx::query(
        "SELECT c.id, c.employee_id, c.public_key, c.revoked_at \
         FROM agent_credentials c \
         JOIN employees e ON e.id = c.employee_id AND e.status = 'active' \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies co ON co.id = d.company_id \
         WHERE c.id = ? AND co.installation_id = ?",
    )
    .bind(credential_id)
    .bind(installation_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| credential_from_row(&row)).transpose()
}

async fn nonce_was_reserved(
    tx: &mut Transaction<'_, sqlx::Sqlite>,
    credential_id: &str,
    nonce: &str,
) -> Result<bool> {
    let reserved: Option<String> = sqlx::query_scalar(
        "SELECT nonce FROM agent_signing_nonces WHERE credential_id = ? AND nonce = ?",
    )
    .bind(credential_id)
    .bind(nonce)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(reserved.is_some())
}

fn credential_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<AgentCredential> {
    use sqlx::Row;
    Ok(AgentCredential {
        id: row.try_get("id")?,
        employee_id: row.try_get("employee_id")?,
        public_key: public_key_from_row(row)?,
        revoked: row.try_get::<Option<String>, _>("revoked_at")?.is_some(),
    })
}

fn public_key_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<[u8; 32]> {
    use sqlx::Row;
    let raw: Vec<u8> = row.try_get("public_key")?;
    <[u8; 32]>::try_from(raw.as_slice())
        .map_err(|_| TinaError::Validation("chave pública registrada com tamanho inválido".into()))
}
