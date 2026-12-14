//! Eventos de auditoria assinados por agente, com cadeia de integridade.
//!
//! Modelo de segurança (issue #56, sobre as credenciais da #55):
//! - Cada ação ou decisão de um agente vira um evento assinado pela sua
//!   credencial individual: solicitante, delegante, revisor (aprovador ou
//!   recusante), tarefa, modelo e versão, horário, resultado e motivo.
//!   Recusas são eventos próprios (`outcome = 'denied'`) com motivo
//!   obrigatório, consultáveis separadamente das execuções.
//! - Minimização: o evento guarda apenas o digest SHA-256 do payload
//!   antes/depois já redigido ([`digest_payload`]); conteúdo bruto e
//!   segredos nunca são persistidos.
//! - O evento só persiste após verificação criptográfica na mesma
//!   transação: credencial ativa no escopo da instalação, nonce reservado
//!   na migration 025 (anti-replay), assinatura Ed25519 válida sobre o
//!   digest de conteúdo e elo anterior igual à cabeça atual da cadeia.
//!   O conteúdo assinado inclui o `id` do evento e o `previous_digest`,
//!   de modo que a própria assinatura atesta a identidade e a posição do
//!   evento na cadeia (propriedade restaurada da PR #64 original): trocar
//!   o elo anterior ou o id invalida a assinatura, mesmo sem a âncora.
//!   Os triggers da migration 026 reforçam essas regras no banco,
//!   incluindo o bloqueio de reescrita via `INSERT OR REPLACE`.
//! - A cabeça da cadeia é ancorada fora do SQLite (cofre Windows). Se a
//!   âncora divergir do histórico persistido, novas gravações são
//!   bloqueadas de forma segura (fail-closed): nada é apagado nem
//!   reconstruído automaticamente; a divergência exige revisão.
//! - Verificação histórica usa a chave pública registrada mesmo após
//!   rotação ou revogação, exigindo nonce reservado (prova de que a
//!   assinatura ocorreu no período de validade) e o escopo da instalação:
//!   uma credencial de outra instalação não verifica nesta.

use ed25519_dalek::SigningKey;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool, Transaction};
use uuid::Uuid;

use crate::error::{Result, TinaError};
use crate::infra::agent_credentials::{sign_operation, signing_payload};
use crate::infra::agent_crypto;

/// Domínio do digest de conteúdo do evento (separação de domínio).
const CONTENT_DOMAIN: &[u8] = b"Tina.AgentAudit.v1\0";
/// Domínio do digest de encadeamento entre eventos.
const CHAIN_DOMAIN: &[u8] = b"Tina.AgentAudit.Chain.v1\0";
/// Domínio do digest do payload redigido antes/depois.
const PAYLOAD_DOMAIN: &[u8] = b"Tina.AgentAudit.Payload.v1\0";

/// Serviço do cofre Windows que guarda as âncoras da cadeia de auditoria.
/// Convenção unificada com as credenciais (`Tina.AgentSigning.v1`):
/// um serviço por finalidade e o UUID da credencial como usuário da
/// entrada. A instalação é conferida no banco antes de qualquer uso da
/// âncora, por isso não entra no nome da entrada.
#[cfg(target_os = "windows")]
const ANCHOR_VAULT_SERVICE: &str = "Tina.AgentAudit.Anchor.v1";

/// Dados de um evento de auditoria a registrar.
///
/// `payload_digest` deve ser o digest do payload antes/depois já
/// redigido (ver [`digest_payload`]); nunca passe segredos em nenhum
/// campo — todos os campos textuais são persistidos.
#[derive(Debug, Clone)]
pub struct AuditEventInput {
    /// Tarefa à qual o evento pertence.
    pub task_id: String,
    /// Quem solicitou a ação (proprietário ou funcionário).
    pub requester_id: String,
    /// Quem delegou a tarefa ao executor, quando houver delegação.
    pub delegator_id: Option<String>,
    /// Quem aprovou ou recusou, quando houve revisão.
    pub reviewer_id: Option<String>,
    /// Ação executada, recusada ou que falhou.
    pub action: String,
    /// Tipo do recurso afetado.
    pub resource_type: String,
    /// Identificador do recurso afetado.
    pub resource_id: String,
    /// Resultado: `executed`, `denied` ou `failed`.
    pub outcome: String,
    /// Motivo; obrigatório para `denied` e `failed`.
    pub reason: Option<String>,
    /// Modelo que executou a ação.
    pub model_id: String,
    /// Versão do modelo que executou a ação.
    pub model_version: String,
    /// Horário do evento (ISO 8601 UTC).
    pub occurred_at: String,
    /// Digest do payload antes/depois redigido.
    pub payload_digest: [u8; 32],
}

/// Evento assinado, pronto para persistir após verificação.
#[derive(Debug, Clone)]
pub struct SignedAuditEvent {
    /// Identidade do evento.
    pub id: String,
    /// Credencial do agente executor.
    pub credential_id: String,
    /// Dados do evento.
    pub input: AuditEventInput,
    /// Nonce reservado na assinatura (anti-replay).
    pub nonce: String,
    /// Digest do conteúdo canônico do evento.
    pub content_digest: [u8; 32],
    /// Digest do elo anterior da cadeia (`None` no primeiro evento).
    pub previous_digest: Option<[u8; 32]>,
    /// Digest do evento na cadeia (nova cabeça após a gravação).
    pub event_digest: [u8; 32],
    /// Assinatura Ed25519 sobre domínio + nonce + digest de conteúdo
    /// (o conteúdo inclui o id do evento e o elo anterior da cadeia).
    pub signature: [u8; 64],
}

/// Calcula o digest do payload antes/depois já redigido.
///
/// O chamador redige segredos e minimiza o payload antes de chamar; só o
/// digest resultante é persistido no evento.
pub fn digest_payload(redacted_payload: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(PAYLOAD_DOMAIN);
    hash.update(redacted_payload);
    hash.finalize().into()
}

/// Conteúdo canônico assinado de um evento.
///
/// Espelha o `AuditPayload` da PR #64 original: além dos dados do evento,
/// inclui o `id` e o `previous_digest`, para que a assinatura ateste a
/// identidade do evento e a sua posição na cadeia — não apenas o conteúdo
/// da ação. O nonce é vinculado separadamente pelo `signing_payload` da
/// #55 (domínio + nonce + este digest).
#[derive(serde::Serialize)]
struct CanonicalContent<'a> {
    id: &'a str,
    credential_id: &'a str,
    task_id: &'a str,
    requester_id: &'a str,
    delegator_id: Option<&'a str>,
    reviewer_id: Option<&'a str>,
    action: &'a str,
    resource_type: &'a str,
    resource_id: &'a str,
    outcome: &'a str,
    reason: Option<&'a str>,
    model_id: &'a str,
    model_version: &'a str,
    occurred_at: &'a str,
    payload_digest: [u8; 32],
    previous_digest: Option<[u8; 32]>,
}

fn content_digest(
    event_id: &str,
    credential_id: &str,
    previous_digest: Option<&[u8; 32]>,
    input: &AuditEventInput,
) -> Result<[u8; 32]> {
    let canonical = CanonicalContent {
        id: event_id,
        credential_id,
        task_id: &input.task_id,
        requester_id: &input.requester_id,
        delegator_id: input.delegator_id.as_deref(),
        reviewer_id: input.reviewer_id.as_deref(),
        action: &input.action,
        resource_type: &input.resource_type,
        resource_id: &input.resource_id,
        outcome: &input.outcome,
        reason: input.reason.as_deref(),
        model_id: &input.model_id,
        model_version: &input.model_version,
        occurred_at: &input.occurred_at,
        payload_digest: input.payload_digest,
        previous_digest: previous_digest.copied(),
    };
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|e| TinaError::Validation(format!("evento de auditoria não serializável: {e}")))?;
    let mut hash = Sha256::new();
    hash.update(CONTENT_DOMAIN);
    hash.update(bytes);
    Ok(hash.finalize().into())
}

fn chain_digest(
    credential_id: &str,
    previous_digest: Option<&[u8; 32]>,
    nonce: &str,
    content_digest: &[u8; 32],
) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(CHAIN_DOMAIN);
    hash.update(credential_id.as_bytes());
    hash.update([0]);
    match previous_digest {
        Some(previous) => {
            hash.update([1]);
            hash.update(previous);
        }
        None => hash.update([0]),
    }
    hash.update(nonce.as_bytes());
    hash.update([0]);
    hash.update(content_digest);
    hash.finalize().into()
}

fn validate_input(input: &AuditEventInput) -> Result<()> {
    for (field, value) in [
        ("task_id", &input.task_id),
        ("requester_id", &input.requester_id),
        ("action", &input.action),
        ("resource_type", &input.resource_type),
        ("resource_id", &input.resource_id),
        ("model_id", &input.model_id),
        ("model_version", &input.model_version),
        ("occurred_at", &input.occurred_at),
    ] {
        if value.trim().is_empty() {
            return Err(TinaError::Validation(format!(
                "evento de auditoria sem {field}"
            )));
        }
    }
    match input.outcome.as_str() {
        "executed" => Ok(()),
        "denied" | "failed" => match &input.reason {
            Some(reason) if !reason.trim().is_empty() => Ok(()),
            _ => Err(TinaError::Validation(
                "recusa ou falha de auditoria exige motivo".into(),
            )),
        },
        _ => Err(TinaError::Validation(
            "resultado de auditoria inválido".into(),
        )),
    }
}

/// Armazenamento da âncora externa da cadeia (cabeça esperada).
///
/// A âncora vive fora do SQLite para que adulterar o banco não baste para
/// reescrever o histórico: qualquer divergência entre âncora e histórico
/// bloqueia novas gravações sem apagar nada.
pub trait AnchorStore: Send + Sync {
    /// Lê a âncora da credencial; `None` quando ainda não há âncora.
    fn load(&self, credential_id: &str) -> Result<Option<[u8; 32]>>;
    /// Grava a nova âncora após um evento persistido.
    fn store(&self, credential_id: &str, digest: &[u8; 32]) -> Result<()>;
}

/// Âncora no cofre nativo do Windows (Credential Manager).
#[cfg(target_os = "windows")]
pub struct WindowsAnchorStore;

#[cfg(target_os = "windows")]
impl AnchorStore for WindowsAnchorStore {
    fn load(&self, credential_id: &str) -> Result<Option<[u8; 32]>> {
        let entry = keyring::Entry::new(ANCHOR_VAULT_SERVICE, credential_id)
            .map_err(|e| TinaError::Auth(format!("cofre Windows indisponível: {e}")))?;
        match entry.get_secret() {
            Ok(secret) => <[u8; 32]>::try_from(secret.as_slice())
                .map(Some)
                .map_err(|_| TinaError::Auth("âncora de auditoria corrompida".into())),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(TinaError::Auth(format!("cofre Windows indisponível: {e}"))),
        }
    }

    fn store(&self, credential_id: &str, digest: &[u8; 32]) -> Result<()> {
        keyring::Entry::new(ANCHOR_VAULT_SERVICE, credential_id)
            .and_then(|entry| entry.set_secret(digest))
            .map_err(|e| TinaError::Auth(format!("cofre Windows indisponível: {e}")))
    }
}

/// Âncora em memória, somente para testes com bancos descartáveis.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryAnchorStore {
    anchors: std::sync::Mutex<std::collections::HashMap<String, [u8; 32]>>,
}

#[cfg(test)]
impl AnchorStore for MemoryAnchorStore {
    fn load(&self, credential_id: &str) -> Result<Option<[u8; 32]>> {
        Ok(self
            .anchors
            .lock()
            .expect("mutex da âncora de teste")
            .get(credential_id)
            .copied())
    }

    fn store(&self, credential_id: &str, digest: &[u8; 32]) -> Result<()> {
        self.anchors
            .lock()
            .expect("mutex da âncora de teste")
            .insert(credential_id.to_string(), *digest);
        Ok(())
    }
}

/// Registra um evento assinado e ancorado.
///
/// Fluxo fail-closed: confere o histórico persistido contra a âncora
/// externa antes de assinar; assina com a credencial (nonce reservado na
/// mesma transação da #55); persiste somente após reverificar a
/// assinatura na transação de gravação; por fim atualiza a âncora. Se o
/// cofre falhar após a gravação, a próxima operação falha fechada por
/// divergência de âncora — nunca reconstruir a âncora a partir de um
/// banco suspeito.
pub async fn record_event(
    pool: &SqlitePool,
    installation_id: &str,
    credential_id: &str,
    key: &SigningKey,
    input: AuditEventInput,
    anchors: &dyn AnchorStore,
) -> Result<SignedAuditEvent> {
    validate_input(&input)?;
    let anchor = anchors.load(credential_id)?;
    if !verify_stored_history(pool, installation_id, credential_id, anchor).await? {
        return Err(TinaError::Auth(
            "divergência entre âncora e histórico de auditoria; revisão necessária".into(),
        ));
    }

    // O id nasce antes da assinatura: ele faz parte do conteúdo assinado,
    // junto com o elo anterior (a âncora conferida acima).
    let event_id = Uuid::new_v4().to_string();
    let content = content_digest(&event_id, credential_id, anchor.as_ref(), &input)?;
    let signed = sign_operation(pool, installation_id, credential_id, key, &content).await?;
    let event = SignedAuditEvent {
        id: event_id,
        credential_id: credential_id.to_string(),
        input,
        nonce: signed.nonce.clone(),
        content_digest: content,
        previous_digest: anchor,
        event_digest: chain_digest(credential_id, anchor.as_ref(), &signed.nonce, &content),
        signature: signed.signature,
    };
    append_verified(pool, installation_id, &event).await?;
    anchors
        .store(credential_id, &event.event_digest)
        .map_err(|e| {
            TinaError::Auth(format!(
                "evento gravado, mas a âncora não foi atualizada; revisão necessária: {e}"
            ))
        })?;
    Ok(event)
}

/// Carrega a chave do cofre Windows e registra o evento ancorado no cofre.
#[cfg(target_os = "windows")]
pub async fn record_event_from_vault(
    pool: &SqlitePool,
    installation_id: &str,
    credential_id: &str,
    input: AuditEventInput,
) -> Result<SignedAuditEvent> {
    let uuid = Uuid::parse_str(credential_id)
        .map_err(|_| TinaError::Validation("identidade de credencial inválida".into()))?;
    let key = agent_crypto::load_key(uuid)
        .map_err(|e| TinaError::Auth(format!("cofre Windows indisponível: {e}")))?;
    record_event(
        pool,
        installation_id,
        credential_id,
        &key,
        input,
        &WindowsAnchorStore,
    )
    .await
}

/// Persiste o evento somente após verificação criptográfica na transação.
///
/// Reconfere, na mesma transação da inserção: escopo da instalação com
/// credencial e funcionário ativos, nonce reservado, digests recalculados
/// (incluindo id e elo anterior no conteúdo assinado), assinatura válida
/// com a chave pública registrada e elo anterior igual à cabeça atual.
/// Qualquer divergência aborta sem gravar nada.
///
/// Uso interno do crate: esta função não confere nem atualiza a âncora
/// externa. Produção deve gravar por [`record_event`] ou
/// [`record_event_from_vault`], que fazem o fluxo ancorado completo.
pub(crate) async fn append_verified(
    pool: &SqlitePool,
    installation_id: &str,
    event: &SignedAuditEvent,
) -> Result<()> {
    validate_input(&event.input)?;
    let mut tx = pool.begin().await?;
    let public_key = scoped_public_key(&mut tx, installation_id, &event.credential_id, true)
        .await?
        .ok_or_else(|| {
            TinaError::Auth("credencial inexistente ou inativa nesta instalação".into())
        })?;
    if !nonce_was_reserved(&mut tx, &event.credential_id, &event.nonce).await? {
        return Err(TinaError::Auth(
            "nonce do evento de auditoria não foi reservado".into(),
        ));
    }
    let content = content_digest(
        &event.id,
        &event.credential_id,
        event.previous_digest.as_ref(),
        &event.input,
    )?;
    if content != event.content_digest
        || chain_digest(
            &event.credential_id,
            event.previous_digest.as_ref(),
            &event.nonce,
            &content,
        ) != event.event_digest
        || !agent_crypto::verify(
            &public_key,
            &signing_payload(&event.nonce, &content),
            &event.signature,
        )
    {
        return Err(TinaError::Auth(
            "assinatura do evento de auditoria inválida".into(),
        ));
    }
    let head = stored_head(&mut tx, &event.credential_id).await?;
    if head != event.previous_digest {
        return Err(TinaError::Auth(
            "elo anterior não corresponde à cabeça da cadeia de auditoria".into(),
        ));
    }

    let p = &event.input;
    sqlx::query(
        "INSERT INTO agent_audit_events \
         (id, credential_id, task_id, requester_id, delegator_id, reviewer_id, action, \
          resource_type, resource_id, outcome, reason, model_id, model_version, occurred_at, \
          nonce, payload_digest, content_digest, previous_digest, event_digest, signature) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&event.id)
    .bind(&event.credential_id)
    .bind(&p.task_id)
    .bind(&p.requester_id)
    .bind(&p.delegator_id)
    .bind(&p.reviewer_id)
    .bind(&p.action)
    .bind(&p.resource_type)
    .bind(&p.resource_id)
    .bind(&p.outcome)
    .bind(&p.reason)
    .bind(&p.model_id)
    .bind(&p.model_version)
    .bind(&p.occurred_at)
    .bind(&event.nonce)
    .bind(p.payload_digest.as_slice())
    .bind(event.content_digest.as_slice())
    .bind(event.previous_digest.as_ref().map(|v| v.as_slice()))
    .bind(event.event_digest.as_slice())
    .bind(event.signature.as_slice())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Verifica o histórico persistido contra a âncora externa.
///
/// Recalcula digests e assinaturas de todos os eventos na ordem da
/// cadeia, com a chave histórica registrada (válida mesmo após rotação
/// ou revogação), exigindo nonce reservado por evento e o escopo da
/// instalação. Retorna `false` para qualquer adulteração, truncamento,
/// bifurcação ou divergência da cabeça com a âncora — sem apagar nada.
pub async fn verify_stored_history(
    pool: &SqlitePool,
    installation_id: &str,
    credential_id: &str,
    expected_head: Option<[u8; 32]>,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Escopo histórico: a credencial precisa pertencer à instalação,
    // mesmo revogada ou com o funcionário hoje inativo.
    let Some(public_key) =
        scoped_public_key(&mut tx, installation_id, credential_id, false).await?
    else {
        return Ok(false);
    };
    let rows =
        sqlx::query("SELECT * FROM agent_audit_events WHERE credential_id = ? ORDER BY rowid")
            .bind(credential_id)
            .fetch_all(&mut *tx)
            .await?;

    let mut by_previous: std::collections::HashMap<Option<[u8; 32]>, usize> =
        std::collections::HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let previous: Option<Vec<u8>> = row.try_get("previous_digest")?;
        let previous = match previous {
            Some(raw) => match <[u8; 32]>::try_from(raw.as_slice()) {
                Ok(value) => Some(value),
                Err(_) => return Ok(false),
            },
            None => None,
        };
        if by_previous.insert(previous, index).is_some() {
            return Ok(false);
        }
    }

    let mut previous: Option<[u8; 32]> = None;
    for _ in 0..rows.len() {
        let Some(&index) = by_previous.get(&previous) else {
            return Ok(false);
        };
        let row = &rows[index];
        let Some(event) = event_from_row(row)? else {
            return Ok(false);
        };
        if event.credential_id != credential_id
            || event.previous_digest != previous
            || content_digest(&event.id, credential_id, previous.as_ref(), &event.input).ok()
                != Some(event.content_digest)
            || chain_digest(
                credential_id,
                previous.as_ref(),
                &event.nonce,
                &event.content_digest,
            ) != event.event_digest
            || !nonce_was_reserved(&mut tx, credential_id, &event.nonce).await?
            || !agent_crypto::verify(
                &public_key,
                &signing_payload(&event.nonce, &event.content_digest),
                &event.signature,
            )
        {
            return Ok(false);
        }
        previous = Some(event.event_digest);
    }
    tx.commit().await?;
    Ok(previous == expected_head)
}

// -- consulta de eventos e recusas (#56) ------------------------------------

/// Evento de auditoria assinado exposto para consulta.
///
/// Expõe apenas o necessário para revisão: identidade do evento,
/// participantes, tarefa, resultado, motivo, modelo e os digests da
/// cadeia. Nonce e assinatura não são expostos (a verificação da
/// cadeia é feita por [`verify_employee_history`], não pelo cliente).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEventRecord {
    /// Identidade do evento.
    pub id: String,
    /// Funcionário executor (dono da credencial que assinou).
    pub employee_id: String,
    /// Tarefa à qual o evento pertence.
    pub task_id: String,
    /// Quem solicitou a ação.
    pub requester_id: String,
    /// Quem delegou a tarefa ao executor, quando houve delegação.
    pub delegator_id: Option<String>,
    /// Quem aprovou ou recusou (responsável resolvido), quando houve.
    pub reviewer_id: Option<String>,
    /// Ação executada, recusada ou que falhou.
    pub action: String,
    /// Tipo do recurso afetado.
    pub resource_type: String,
    /// Identificador do recurso afetado.
    pub resource_id: String,
    /// Resultado: `executed`, `denied` ou `failed`.
    pub outcome: String,
    /// Motivo registrado (obrigatório em recusas e falhas).
    pub reason: Option<String>,
    /// Modelo que executou a ação.
    pub model_id: String,
    /// Versão/revisão do modelo que executou a ação.
    pub model_version: String,
    /// Horário do evento (ISO 8601 UTC).
    pub occurred_at: String,
    /// Digest do payload antes/depois minimizado e redigido (hex).
    pub payload_digest: String,
    /// Digest do elo anterior da cadeia (hex); `None` no primeiro.
    pub previous_digest: Option<String>,
    /// Digest deste evento na cadeia (hex).
    pub event_digest: String,
}

/// Filtros da consulta de eventos de auditoria.
///
/// Todos os filtros são opcionais e combináveis; o escopo da
/// instalação é sempre aplicado. `limit` é limitado ao intervalo
/// 1..=500 (valores fora são ajustados, nunca ignorados).
#[derive(Debug, Clone, Default)]
pub struct AuditEventFilter {
    /// Restringe ao funcionário executor.
    pub employee_id: Option<String>,
    /// Restringe ao resultado (`executed`, `denied` ou `failed`).
    pub outcome: Option<String>,
    /// Restringe à tarefa.
    pub task_id: Option<String>,
    /// Início do período (data `AAAA-MM-DD` ou instante ISO UTC).
    pub occurred_from: Option<String>,
    /// Fim do período, inclusivo (data ou instante ISO UTC).
    pub occurred_to: Option<String>,
    /// Máximo de eventos retornados (1..=500).
    pub limit: i64,
}

/// Resultado da verificação da cadeia de um funcionário.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditHistoryVerification {
    /// Funcionário verificado.
    pub employee_id: String,
    /// `true` quando todas as cadeias do funcionário verificam
    /// contra as âncoras externas.
    pub valid: bool,
    /// Credenciais verificadas (ativas e revogadas).
    pub credentials: usize,
    /// Eventos cobertos pela verificação.
    pub events: i64,
}

fn hex_digest(raw: &[u8]) -> String {
    raw.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Normaliza um limite de período para o formato persistido
/// (`AAAA-MM-DDTHH:MM:SSZ`), aceitando data simples ou instante UTC.
fn normalize_period_bound(value: &str, end_of_day: bool) -> Result<String> {
    let value = value.trim();
    if chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok() {
        return Ok(format!(
            "{value}T{}Z",
            if end_of_day { "23:59:59" } else { "00:00:00" }
        ));
    }
    if chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%SZ").is_ok() {
        return Ok(value.to_string());
    }
    Err(TinaError::Validation(
        "período de consulta de auditoria inválido; use AAAA-MM-DD ou instante UTC".into(),
    ))
}

/// Lista eventos de auditoria da instalação, do mais recente ao mais
/// antigo, com os filtros informados.
///
/// O escopo é transitivo e sempre aplicado (credencial → funcionário
/// → cargo → departamento → empresa → instalação): eventos de outra
/// instalação nunca aparecem, mesmo com filtros forjados.
pub async fn list_events(
    pool: &SqlitePool,
    installation_id: &str,
    filter: &AuditEventFilter,
) -> Result<Vec<AuditEventRecord>> {
    if let Some(outcome) = &filter.outcome {
        if !matches!(outcome.as_str(), "executed" | "denied" | "failed") {
            return Err(TinaError::Validation(
                "resultado de auditoria inválido para consulta".into(),
            ));
        }
    }
    let from = filter
        .occurred_from
        .as_deref()
        .map(|value| normalize_period_bound(value, false))
        .transpose()?;
    let to = filter
        .occurred_to
        .as_deref()
        .map(|value| normalize_period_bound(value, true))
        .transpose()?;
    if let (Some(from), Some(to)) = (&from, &to) {
        if from > to {
            return Err(TinaError::Validation(
                "período de consulta de auditoria invertido".into(),
            ));
        }
    }
    let limit = filter.limit.clamp(1, 500);

    let mut builder = sqlx::QueryBuilder::new(
        "SELECT ev.id, c.employee_id, ev.task_id, ev.requester_id, ev.delegator_id, \
                ev.reviewer_id, ev.action, ev.resource_type, ev.resource_id, ev.outcome, \
                ev.reason, ev.model_id, ev.model_version, ev.occurred_at, \
                ev.payload_digest, ev.previous_digest, ev.event_digest \
         FROM agent_audit_events ev \
         JOIN agent_credentials c ON c.id = ev.credential_id \
         JOIN employees e ON e.id = c.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies co ON co.id = d.company_id \
         WHERE co.installation_id = ",
    );
    builder.push_bind(installation_id);
    if let Some(employee_id) = &filter.employee_id {
        builder.push(" AND c.employee_id = ");
        builder.push_bind(employee_id);
    }
    if let Some(outcome) = &filter.outcome {
        builder.push(" AND ev.outcome = ");
        builder.push_bind(outcome);
    }
    if let Some(task_id) = &filter.task_id {
        builder.push(" AND ev.task_id = ");
        builder.push_bind(task_id);
    }
    if let Some(from) = &from {
        builder.push(" AND ev.occurred_at >= ");
        builder.push_bind(from);
    }
    if let Some(to) = &to {
        builder.push(" AND ev.occurred_at <= ");
        builder.push_bind(to);
    }
    builder.push(" ORDER BY ev.occurred_at DESC, ev.rowid DESC LIMIT ");
    builder.push_bind(limit);

    let rows = builder.build().fetch_all(pool).await?;
    rows.iter().map(record_from_row).collect()
}

/// Lista somente as recusas (`outcome = 'denied'`) da instalação.
///
/// Recusas são consultáveis separadamente das execuções, como pede a
/// issue #56; os demais filtros funcionam como em [`list_events`].
pub async fn list_refusals(
    pool: &SqlitePool,
    installation_id: &str,
    filter: &AuditEventFilter,
) -> Result<Vec<AuditEventRecord>> {
    let mut refusals = filter.clone();
    refusals.outcome = Some("denied".into());
    list_events(pool, installation_id, &refusals).await
}

/// Verifica as cadeias de auditoria de todas as credenciais do
/// funcionário (ativas e revogadas) contra as âncoras externas.
///
/// Funcionário sem credencial tem histórico vazio válido (nenhum
/// evento, nenhuma âncora). Funcionário fora da instalação é erro de
/// escopo, sem vazar existência em outra instalação.
pub async fn verify_employee_history(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    anchors: &dyn AnchorStore,
) -> Result<AuditHistoryVerification> {
    let in_scope: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies co ON co.id = d.company_id \
         WHERE e.id = ? AND co.installation_id = ?)",
    )
    .bind(employee_id)
    .bind(installation_id)
    .fetch_one(pool)
    .await?;
    if in_scope != 1 {
        return Err(TinaError::Unauthorized(
            "funcionário não localizado nesta instalação".into(),
        ));
    }

    let credential_ids: Vec<String> = sqlx::query_scalar(
        "SELECT c.id FROM agent_credentials c WHERE c.employee_id = ? ORDER BY c.rowid",
    )
    .bind(employee_id)
    .fetch_all(pool)
    .await?;

    let mut valid = true;
    let mut events = 0i64;
    for credential_id in &credential_ids {
        let anchor = anchors.load(credential_id)?;
        let chain_valid =
            verify_stored_history(pool, installation_id, credential_id, anchor).await?;
        valid &= chain_valid;
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_audit_events WHERE credential_id = ?")
                .bind(credential_id)
                .fetch_one(pool)
                .await?;
        events += count;
    }

    Ok(AuditHistoryVerification {
        employee_id: employee_id.to_string(),
        valid,
        credentials: credential_ids.len(),
        events,
    })
}

fn record_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<AuditEventRecord> {
    let payload: Vec<u8> = row.try_get("payload_digest")?;
    let event_digest: Vec<u8> = row.try_get("event_digest")?;
    let previous: Option<Vec<u8>> = row.try_get("previous_digest")?;
    Ok(AuditEventRecord {
        id: row.try_get("id")?,
        employee_id: row.try_get("employee_id")?,
        task_id: row.try_get("task_id")?,
        requester_id: row.try_get("requester_id")?,
        delegator_id: row.try_get("delegator_id")?,
        reviewer_id: row.try_get("reviewer_id")?,
        action: row.try_get("action")?,
        resource_type: row.try_get("resource_type")?,
        resource_id: row.try_get("resource_id")?,
        outcome: row.try_get("outcome")?,
        reason: row.try_get("reason")?,
        model_id: row.try_get("model_id")?,
        model_version: row.try_get("model_version")?,
        occurred_at: row.try_get("occurred_at")?,
        payload_digest: hex_digest(&payload),
        previous_digest: previous.as_deref().map(hex_digest),
        event_digest: hex_digest(&event_digest),
    })
}

/// Cabeça atual da cadeia segundo o banco (sem confiar na âncora).
async fn stored_head(
    tx: &mut Transaction<'_, sqlx::Sqlite>,
    credential_id: &str,
) -> Result<Option<[u8; 32]>> {
    let rows = sqlx::query(
        "SELECT previous_digest, event_digest FROM agent_audit_events WHERE credential_id = ?",
    )
    .bind(credential_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut successors: std::collections::HashSet<[u8; 32]> = std::collections::HashSet::new();
    let mut digests: Vec<[u8; 32]> = Vec::new();
    for row in &rows {
        let previous: Option<Vec<u8>> = row.try_get("previous_digest")?;
        if let Some(raw) = previous {
            let Ok(value) = <[u8; 32]>::try_from(raw.as_slice()) else {
                return Err(TinaError::Auth(
                    "histórico de auditoria com elo inválido".into(),
                ));
            };
            successors.insert(value);
        }
        let raw: Vec<u8> = row.try_get("event_digest")?;
        let Ok(value) = <[u8; 32]>::try_from(raw.as_slice()) else {
            return Err(TinaError::Auth(
                "histórico de auditoria com digest inválido".into(),
            ));
        };
        digests.push(value);
    }
    let heads: Vec<[u8; 32]> = digests
        .into_iter()
        .filter(|digest| !successors.contains(digest))
        .collect();
    match heads.len() {
        0 if rows.is_empty() => Ok(None),
        1 => Ok(Some(heads[0])),
        _ => Err(TinaError::Auth(
            "cadeia de auditoria bifurcada ou truncada; revisão necessária".into(),
        )),
    }
}

/// Chave pública da credencial dentro da instalação.
///
/// Com `require_active`, exige credencial não revogada e funcionário
/// ativo (gravação). Sem, aceita credencial revogada ou funcionário
/// inativo (verificação histórica), mas nunca outra instalação.
async fn scoped_public_key(
    tx: &mut Transaction<'_, sqlx::Sqlite>,
    installation_id: &str,
    credential_id: &str,
    require_active: bool,
) -> Result<Option<[u8; 32]>> {
    let active_filter = if require_active {
        "AND c.revoked_at IS NULL AND e.status = 'active'"
    } else {
        ""
    };
    let sql = format!(
        "SELECT c.public_key FROM agent_credentials c \
         JOIN employees e ON e.id = c.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies co ON co.id = d.company_id \
         WHERE c.id = ? AND co.installation_id = ? {active_filter}"
    );
    let row = sqlx::query(&sql)
        .bind(credential_id)
        .bind(installation_id)
        .fetch_optional(&mut **tx)
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let raw: Vec<u8> = row.try_get("public_key")?;
    <[u8; 32]>::try_from(raw.as_slice())
        .map(Some)
        .map_err(|_| TinaError::Validation("chave pública registrada com tamanho inválido".into()))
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

fn digest_from_row(row: &sqlx::sqlite::SqliteRow, column: &str) -> Result<Option<[u8; 32]>> {
    let raw: Vec<u8> = row.try_get(column)?;
    Ok(<[u8; 32]>::try_from(raw.as_slice()).ok())
}

fn event_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<Option<SignedAuditEvent>> {
    let Some(payload_digest) = digest_from_row(row, "payload_digest")? else {
        return Ok(None);
    };
    let Some(content) = digest_from_row(row, "content_digest")? else {
        return Ok(None);
    };
    let Some(event_digest) = digest_from_row(row, "event_digest")? else {
        return Ok(None);
    };
    let previous_raw: Option<Vec<u8>> = row.try_get("previous_digest")?;
    let previous_digest = match previous_raw {
        Some(raw) => match <[u8; 32]>::try_from(raw.as_slice()) {
            Ok(value) => Some(value),
            Err(_) => return Ok(None),
        },
        None => None,
    };
    let signature_raw: Vec<u8> = row.try_get("signature")?;
    let Ok(signature) = <[u8; 64]>::try_from(signature_raw.as_slice()) else {
        return Ok(None);
    };
    Ok(Some(SignedAuditEvent {
        id: row.try_get("id")?,
        credential_id: row.try_get("credential_id")?,
        input: AuditEventInput {
            task_id: row.try_get("task_id")?,
            requester_id: row.try_get("requester_id")?,
            delegator_id: row.try_get("delegator_id")?,
            reviewer_id: row.try_get("reviewer_id")?,
            action: row.try_get("action")?,
            resource_type: row.try_get("resource_type")?,
            resource_id: row.try_get("resource_id")?,
            outcome: row.try_get("outcome")?,
            reason: row.try_get("reason")?,
            model_id: row.try_get("model_id")?,
            model_version: row.try_get("model_version")?,
            occurred_at: row.try_get("occurred_at")?,
            payload_digest,
        },
        nonce: row.try_get("nonce")?,
        content_digest: content,
        previous_digest,
        event_digest,
        signature,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input() -> AuditEventInput {
        AuditEventInput {
            task_id: "task-1".into(),
            requester_id: "owner".into(),
            delegator_id: None,
            reviewer_id: Some("reviewer".into()),
            action: "read".into(),
            resource_type: "file".into(),
            resource_id: "file-1".into(),
            outcome: "executed".into(),
            reason: None,
            model_id: "model".into(),
            model_version: "1".into(),
            occurred_at: "2026-12-13T00:00:00Z".into(),
            payload_digest: digest_payload(b"antes/depois redigido"),
        }
    }

    #[test]
    fn digests_are_deterministic_and_sensitive_to_tampering() {
        let input = sample_input();
        let first = content_digest("ev-1", "cred", None, &input).unwrap();
        assert_eq!(first, content_digest("ev-1", "cred", None, &input).unwrap());

        let mut tampered = input.clone();
        tampered.action = "delete".into();
        assert_ne!(
            first,
            content_digest("ev-1", "cred", None, &tampered).unwrap()
        );
        assert_ne!(
            first,
            content_digest("ev-1", "outra-cred", None, &input).unwrap()
        );
        // Identidade e posição na cadeia também entram no digest assinado.
        assert_ne!(first, content_digest("ev-2", "cred", None, &input).unwrap());
        assert_ne!(
            first,
            content_digest("ev-1", "cred", Some(&first), &input).unwrap()
        );

        let chained = chain_digest("cred", None, "nonce", &first);
        assert_ne!(chained, chain_digest("cred", Some(&first), "nonce", &first));
        assert_ne!(chained, chain_digest("cred", None, "outro", &first));
    }

    #[test]
    fn signature_binds_event_id_and_previous_digest() {
        let input = sample_input();
        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        let public_key = key.verifying_key().to_bytes();
        let previous = [7u8; 32];
        let nonce = "00000000-0000-4000-8000-000000000001";

        let content = content_digest("ev-2", "cred", Some(&previous), &input).unwrap();
        let signature = agent_crypto::sign(&key, &signing_payload(nonce, &content));

        // O par (id, elo anterior) assinado verifica...
        assert!(agent_crypto::verify(
            &public_key,
            &signing_payload(nonce, &content),
            &signature
        ));
        // ...mas trocar o id ou o elo anterior invalida a assinatura:
        // a ordem da cadeia é atestada pela própria assinatura, sem
        // depender da âncora externa.
        let other_id = content_digest("ev-3", "cred", Some(&previous), &input).unwrap();
        assert!(!agent_crypto::verify(
            &public_key,
            &signing_payload(nonce, &other_id),
            &signature
        ));
        let other_previous = content_digest("ev-2", "cred", None, &input).unwrap();
        assert!(!agent_crypto::verify(
            &public_key,
            &signing_payload(nonce, &other_previous),
            &signature
        ));
    }

    #[test]
    fn denied_and_failed_require_reason() {
        let mut input = sample_input();
        input.outcome = "denied".into();
        assert!(validate_input(&input).is_err());
        input.reason = Some("sem autorização".into());
        assert!(validate_input(&input).is_ok());
        input.outcome = "desconhecido".into();
        assert!(validate_input(&input).is_err());
    }
}
