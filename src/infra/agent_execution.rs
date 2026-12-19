//! Gateway de execução de trabalho de agentes (issues #56 e #61).
//!
//! Este é o caminho real pelo qual um funcionário IA executa trabalho:
//! nenhuma execução em nome de um funcionário acontece fora daqui sem
//! passar, nesta ordem, por:
//!
//! 1. **Gate de estado operacional (#61)**: `ensure_can_work` bloqueia
//!    funcionário suspenso, desligado, aguardando aprovação ou
//!    cadastralmente inativo antes de qualquer trabalho. A cadeia de
//!    responsabilidade é resolvida no mesmo passo (superior ativo mais
//!    próximo, ou o proprietário no fallback) e registrada como
//!    revisor dos eventos.
//! 2. **Credencial de assinatura ativa (#55)**: sem credencial ativa
//!    não há como assinar eventos, e trabalho sem auditoria assinada
//!    não executa (fail-closed). A recusa é registrada na trilha
//!    organizacional, já que uma credencial revogada/inexistente não
//!    pode assinar a própria recusa.
//! 3. **Transição operacional do executor (#61)**: a execução
//!    reivindica `working` de forma transacional (origem
//!    `executor`, vinculada à delegação quando houver) e volta a
//!    `available` ao terminar. A reivindicação é a exclusão de
//!    concorrência: funcionário já em `working` por outra execução
//!    recebe recusa registrada e não executa em paralelo. Se o
//!    funcionário for bloqueado durante a execução — suspenso,
//!    desligado, inativo ou aguardando aprovação do responsável —
//!    o resultado é descartado e a falha é registrada: trabalho de
//!    funcionário bloqueado nunca é aceito como executado.
//! 4. **Gate de revisão do responsável (#158)**: com
//!    `require_review`, o trabalho bem-sucedido transiciona
//!    `working` → `awaiting_approval` e o conteúdo entregável fica
//!    retido de forma durável (`employee_execution_reviews`), sem
//!    evento `executed` e sem entrega ao chamador — o retorno é um
//!    recibo de aguardando revisão. A decisão do responsável
//!    ([`crate::infra::execution_review`]) grava o evento assinado
//!    e só então entrega (aprovação) ou descarta (recusa).
//! 5. **Evento de auditoria assinado (#56)**: sucesso registra
//!    `executed`; bloqueio por estado ou permissão registra
//!    `denied`; falha de execução registra `failed` — sempre com
//!    solicitante, delegante, revisor (responsável resolvido),
//!    tarefa, modelo, versão, horário e o digest do payload
//!    antes/depois já minimizado e redigido ([`minimized_digest`]).
//!
//! Falha ao registrar o evento de sucesso reprova a execução (o
//! trabalho não é entregue sem auditoria). Falha ao registrar
//! qualquer evento — inclusive pós-trabalho, como quando a
//! desativação durante a execução revoga a credencial — deixa
//! rastro na trilha organizacional (com o resultado assinado
//! pretendido nos metadados) e nunca converte a recusa/falha em
//! permissão: o erro original é o resultado, como no padrão das
//! permissões (#58).

use std::future::Future;
use std::pin::Pin;

use serde_json::{json, Value};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::core::operational_state::{OperationalState, TransitionOrigin};
use crate::error::{Result, TinaError};
use crate::infra::agent_audit_chain::{digest_payload, AuditEventInput, SignedAuditEvent};
use crate::infra::agent_credentials::active_credential_for_employee;
use crate::infra::operational_state::OperationalStateService;

// -- minimização e redação de payload (#56) ----------------------------------

/// Substituto de qualquer valor redigido.
const REDACTED: &str = "[redigido]";
/// Marcador de truncamento de textos e coleções.
const TRUNCATED: &str = "[truncado]";
/// Teto de caracteres por texto no payload minimizado.
const MAX_STRING_CHARS: usize = 256;
/// Teto de caracteres do motivo persistido em recusas/falhas.
const MAX_REASON_CHARS: usize = 512;
/// Profundidade máxima de aninhamento preservada.
const MAX_DEPTH: usize = 6;
/// Máximo de itens/chaves preservados por coleção.
const MAX_ITEMS: usize = 32;
/// Segmentos de chave considerados sensíveis (comparação por segmento
/// separado por não-alfanuméricos, sem diferenciar caixa).
const SENSITIVE_SEGMENTS: &[&str] = &[
    "password",
    "senha",
    "secret",
    "segredo",
    "token",
    "apikey",
    "authorization",
    "auth",
    "credential",
    "credencial",
    "private",
    "cookie",
    "bearer",
    "session",
    "sessao",
    "signature",
    "assinatura",
    "key",
    "chave",
];

/// Normaliza um segmento de chave para comparação: minúsculas e
/// acentos latinos removidos (`passwörd` casa com `password`).
fn fold_segment(segment: &str) -> String {
    segment
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

/// Divide um trecho alfanumérico nas transições camelCase:
/// `authToken` → `auth`/`token`, `APIKey` → `api`/`key`.
fn split_camel(part: &str) -> Vec<String> {
    let chars: Vec<char> = part.chars().collect();
    let mut segments = Vec::new();
    let mut current = String::new();
    for (index, ch) in chars.iter().enumerate() {
        let boundary = index > 0
            && ch.is_uppercase()
            && (chars[index - 1].is_lowercase()
                || chars[index - 1].is_numeric()
                || (chars[index - 1].is_uppercase()
                    && chars.get(index + 1).is_some_and(|next| next.is_lowercase())));
        if boundary {
            segments.push(std::mem::take(&mut current));
        }
        current.push(*ch);
    }
    if !current.is_empty() {
        segments.push(current);
    }
    segments
}

fn sensitive_key(key: &str) -> bool {
    key.split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .flat_map(split_camel)
        .map(|segment| fold_segment(&segment))
        .any(|segment| {
            SENSITIVE_SEGMENTS.iter().any(|sensitive| {
                segment == *sensitive
                    // Radicais com 4+ letras também casam por
                    // substring (`userpassword`): só o digest
                    // persiste, então redigir a mais é seguro.
                    || (sensitive.len() >= 4 && segment.contains(sensitive))
            })
        })
}

/// Comprimento de um JWT (`eyJ….….…`) no início de `rest`, quando
/// os três segmentos têm cara de base64url. O prefixo `eyJ`
/// (base64url de `{"`) evita redigir versões e nomes de arquivo.
fn jwt_len(rest: &str) -> Option<usize> {
    if !rest.starts_with("eyJ") {
        return None;
    }
    let token_prefix = |segment: &str| {
        segment
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .map(char::len_utf8)
            .sum::<usize>()
    };
    let mut parts = rest.splitn(3, '.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let signature = parts.next()?;
    if token_prefix(header) != header.len() || header.len() < 4 {
        return None;
    }
    if token_prefix(payload) != payload.len() || payload.len() < 4 {
        return None;
    }
    let signature_len = token_prefix(signature);
    if signature_len < 4 {
        return None;
    }
    Some(header.len() + payload.len() + signature_len + 2)
}

/// Redige formatos de segredo conhecidos dentro de um texto livre:
/// chaves `nvapi-…` e `sk-…`, tokens `Bearer …`, JWTs, blocos PEM
/// e sequências longas de caracteres de token (≥ 40) que não sejam
/// identificadores comuns (UUIDs têm segmentos curtos e sobrevivem).
fn redact_string(value: &str) -> String {
    if value.contains("-----BEGIN") {
        return REDACTED.to_string();
    }
    let mut output = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let rest = &value[index..];
        if let Some(len) = jwt_len(rest) {
            output.push_str(REDACTED);
            index += len;
            continue;
        }
        let secret_prefix = ["nvapi-", "sk-"]
            .iter()
            .find(|prefix| rest.starts_with(**prefix));
        let bearer = rest
            .get(..7)
            .is_some_and(|head| head.eq_ignore_ascii_case("bearer "));
        if secret_prefix.is_some() || bearer {
            let prefix_len = secret_prefix.map_or(7, |prefix| prefix.len());
            let token_len = rest[prefix_len..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .map(char::len_utf8)
                .sum::<usize>();
            if token_len >= 4 {
                output.push_str(REDACTED);
                index += prefix_len + token_len;
                continue;
            }
        }
        // Sequência longa de caracteres de token (hex/base64/chaves).
        let run_len = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
            .map(char::len_utf8)
            .sum::<usize>();
        if run_len >= 40 {
            output.push_str(REDACTED);
            index += run_len;
            continue;
        }
        let ch = rest.chars().next().expect("índice dentro do texto");
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut truncated: String = value.chars().take(max_chars).collect();
    truncated.push_str(TRUNCATED);
    truncated
}

fn minimize_value(value: &Value, depth: usize) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        Value::String(text) => {
            Value::String(truncate_chars(&redact_string(text), MAX_STRING_CHARS))
        }
        Value::Array(items) => {
            if depth >= MAX_DEPTH {
                return Value::String(TRUNCATED.into());
            }
            let mut minimized: Vec<Value> = items
                .iter()
                .take(MAX_ITEMS)
                .map(|item| minimize_value(item, depth + 1))
                .collect();
            if items.len() > MAX_ITEMS {
                minimized.push(Value::String(TRUNCATED.into()));
            }
            Value::Array(minimized)
        }
        Value::Object(map) => {
            if depth >= MAX_DEPTH {
                return Value::String(TRUNCATED.into());
            }
            let mut minimized = serde_json::Map::new();
            for (key, item) in map.iter().take(MAX_ITEMS) {
                if sensitive_key(key) {
                    minimized.insert(key.clone(), Value::String(REDACTED.into()));
                } else {
                    minimized.insert(key.clone(), minimize_value(item, depth + 1));
                }
            }
            if map.len() > MAX_ITEMS {
                minimized.insert(TRUNCATED.into(), Value::String(TRUNCATED.into()));
            }
            Value::Object(minimized)
        }
    }
}

/// Minimiza um payload para fins de auditoria: redige segredos por
/// nome de chave e por formato, trunca textos longos e limita
/// profundidade e tamanho de coleções. Função pura e determinística:
/// o mesmo payload produz sempre a mesma minimização (e o mesmo
/// digest). Payloads crus de ferramentas nunca chegam ao digest sem
/// passar por aqui.
pub fn minimize_payload(value: &Value) -> Value {
    minimize_value(value, 0)
}

/// Digest do payload antes/depois minimizado e redigido — o único
/// vestígio do payload persistido no evento assinado.
pub fn minimized_digest(before: Option<&Value>, after: Option<&Value>) -> [u8; 32] {
    let minimized = json!({
        "before": before.map(minimize_payload),
        "after": after.map(minimize_payload),
    });
    digest_payload(minimized.to_string().as_bytes())
}

/// Minimiza o motivo persistido de uma recusa/falha: redige segredos
/// que possam ter vazado numa mensagem de erro e trunca o texto.
/// Nunca retorna vazio (recusas e falhas exigem motivo).
pub fn minimize_reason(reason: &str) -> String {
    let minimized = truncate_chars(&redact_string(reason.trim()), MAX_REASON_CHARS);
    if minimized.trim().is_empty() {
        "motivo não registrado".into()
    } else {
        minimized
    }
}

// -- registro de eventos assinados -------------------------------------------

/// Registra um evento assinado na cadeia do funcionário.
///
/// A implementação de produção é [`VaultAuditRecorder`] (cofre
/// Windows, via `record_event_from_vault`). Testes injetam um
/// registrador com chave e âncora em memória sobre bancos
/// descartáveis — o restante do gateway é o mesmo caminho.
pub trait AuditEventRecorder: Send + Sync {
    /// Assina e persiste o evento, retornando o evento gravado.
    fn record<'a>(
        &'a self,
        pool: &'a SqlitePool,
        installation_id: &'a str,
        credential_id: &'a str,
        input: AuditEventInput,
    ) -> Pin<Box<dyn Future<Output = Result<SignedAuditEvent>> + Send + 'a>>;
}

/// Registrador de produção: chave e âncora no cofre Windows.
pub struct VaultAuditRecorder;

impl AuditEventRecorder for VaultAuditRecorder {
    fn record<'a>(
        &'a self,
        pool: &'a SqlitePool,
        installation_id: &'a str,
        credential_id: &'a str,
        input: AuditEventInput,
    ) -> Pin<Box<dyn Future<Output = Result<SignedAuditEvent>> + Send + 'a>> {
        Box::pin(async move {
            #[cfg(target_os = "windows")]
            {
                crate::infra::agent_audit_chain::record_event_from_vault(
                    pool,
                    installation_id,
                    credential_id,
                    input,
                )
                .await
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (pool, installation_id, credential_id, input);
                Err(TinaError::Auth(
                    "auditoria assinada requer o cofre Windows".into(),
                ))
            }
        })
    }
}

// -- gateway de execução ------------------------------------------------------

/// Pedido de execução de trabalho em nome de um funcionário.
///
/// Todos os campos vêm do backend (sessão, perfil aprovado, contexto
/// da tarefa), nunca de argumentos do modelo.
#[derive(Debug, Clone)]
pub struct ExecutionRequest {
    /// Tarefa à qual a execução pertence (delegação ou execução).
    pub task_id: String,
    /// Delegação vinculada, quando a execução cumpre uma delegação.
    pub delegation_id: Option<String>,
    /// Quem solicitou o trabalho (proprietário ou funcionário).
    pub requester_id: String,
    /// Quem delegou o trabalho ao executor, quando houver.
    pub delegator_id: Option<String>,
    /// Ação executada (ex.: `experimental_run`, `list_positions`).
    pub action: String,
    /// Tipo do recurso afetado.
    pub resource_type: String,
    /// Identificador do recurso afetado.
    pub resource_id: String,
    /// Modelo aprovado que executa o trabalho.
    pub model_id: String,
    /// Versão/revisão do modelo aprovado.
    pub model_version: String,
    /// Payload anterior à execução (minimizado antes do digest).
    pub payload_before: Option<Value>,
    /// Exige revisão do responsável antes da entrega (issue #158).
    ///
    /// Com `true`, o trabalho bem-sucedido termina em
    /// `awaiting_approval` com o conteúdo retido de forma durável,
    /// sem evento `executed` e sem entrega ao chamador. O padrão
    /// (`false`) mantém o comportamento atual: entrega imediata com
    /// evento `executed`.
    pub require_review: bool,
}

/// Resultado do trabalho executado, com o payload posterior para o
/// digest antes/depois do evento.
pub struct WorkOutput<T> {
    /// Valor produzido pelo trabalho.
    pub value: T,
    /// Payload posterior à execução (minimizado antes do digest).
    pub payload_after: Option<Value>,
    /// Conteúdo entregável retido quando a execução exige revisão
    /// (issue #158): o JSON que a decisão de aprovação entrega ao
    /// responsável. Obrigatório com `require_review` — sem ele, o
    /// gateway reprova a execução em vez de reter um resultado que
    /// não poderia ser entregue depois. Sem revisão, é ignorado.
    pub retained_content: Option<Value>,
}

/// Desfecho de uma execução auditada.
#[derive(Debug)]
pub enum ExecutionOutcome<T> {
    /// Trabalho entregue ao chamador, com o evento `executed`
    /// gravado.
    Delivered {
        /// Valor produzido pelo trabalho.
        value: T,
        /// Recibo da execução auditada.
        receipt: ExecutionReceipt,
    },
    /// Trabalho bem-sucedido aguardando a revisão do responsável
    /// (issue #158): nenhum evento `executed` foi gravado e o
    /// conteúdo retido só é entregue após a aprovação.
    AwaitingReview {
        /// Revisão pendente criada para esta execução.
        review_id: String,
        /// Responsável resolvido pela cadeia de supervisão; `None`
        /// significa responsabilidade do proprietário.
        responsible_employee_id: Option<String>,
    },
}

/// Recibo de uma execução auditada.
#[derive(Debug, Clone)]
pub struct ExecutionReceipt {
    /// Evento assinado gravado para esta execução.
    pub event_id: String,
    /// Resultado registrado (`executed`).
    pub outcome: String,
    /// Responsável resolvido pela cadeia de supervisão; `None`
    /// significa responsabilidade do proprietário.
    pub responsible_employee_id: Option<String>,
}

/// Como uma recusa foi registrada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DenialRecord {
    /// `true` quando a recusa virou evento assinado na cadeia;
    /// `false` quando só a trilha organizacional a registrou (sem
    /// credencial ativa para assinar).
    pub signed: bool,
    /// Evento assinado da recusa, quando houve.
    pub event_id: Option<String>,
}

fn now_utc() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Empresa do funcionário dentro da instalação, sem exigir cadeia
/// ativa: funcionário inativo precisa ser localizado para a recusa
/// ser registrada, não sumir como inexistente.
async fn resolve_company_id(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
) -> Result<Option<String>> {
    let company_id: Option<String> = sqlx::query_scalar(
        "SELECT c.id FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE e.id = ? AND c.installation_id = ?",
    )
    .bind(employee_id)
    .bind(installation_id)
    .fetch_optional(pool)
    .await?;
    Ok(company_id)
}

fn build_input(
    request: &ExecutionRequest,
    reviewer_id: &str,
    outcome: &str,
    reason: Option<&str>,
    payload_after: Option<&Value>,
) -> AuditEventInput {
    build_input_with_digest(
        request,
        reviewer_id,
        outcome,
        reason,
        minimized_digest(request.payload_before.as_ref(), payload_after),
    )
}

/// Monta o evento assinado com um digest de payload já calculado.
///
/// A decisão de revisão (issue #158) usa o digest gravado na
/// retenção: o evento da decisão carrega exatamente o digest
/// antes/depois da execução original, sem depender de payloads em
/// memória após um reinício.
pub(crate) fn build_input_with_digest(
    request: &ExecutionRequest,
    reviewer_id: &str,
    outcome: &str,
    reason: Option<&str>,
    payload_digest: [u8; 32],
) -> AuditEventInput {
    AuditEventInput {
        task_id: request.task_id.clone(),
        requester_id: request.requester_id.clone(),
        delegator_id: request.delegator_id.clone(),
        reviewer_id: Some(reviewer_id.to_string()),
        action: request.action.clone(),
        resource_type: request.resource_type.clone(),
        resource_id: request.resource_id.clone(),
        outcome: outcome.to_string(),
        reason: reason.map(minimize_reason),
        model_id: request.model_id.clone(),
        model_version: request.model_version.clone(),
        occurred_at: now_utc(),
        payload_digest,
    }
}

/// Digest em hex minúsculo, o formato persistido nas revisões.
pub(crate) fn digest_hex(digest: &[u8; 32]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Recupera um digest persistido em hex; formato inválido é
/// rejeitado (a entrega nunca confia num digest ilegível).
pub(crate) fn digest_from_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut digest = [0u8; 32];
    for (index, pair) in hex.as_bytes().chunks(2).enumerate() {
        let text = std::str::from_utf8(pair).ok()?;
        digest[index] = u8::from_str_radix(text, 16).ok()?;
    }
    Some(digest)
}

/// Registra na trilha organizacional um desfecho que não pôde ser
/// assinado (sem credencial ativa, credencial revogada durante a
/// execução ou falha do registrador). Melhor esforço: o desfecho
/// já foi decidido e nunca depende desta gravação.
///
/// A coluna `outcome` da trilha organizacional só admite
/// `success`/`denied` (CHECK da migration 009): o registro usa
/// `denied` — a execução não foi aceita nem entregue — e preserva
/// o resultado assinado pretendido (`denied`/`failed`/`executed`)
/// em `signed_outcome` nos metadados, sem migration nova.
pub(crate) async fn record_execution_organizational(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    request: &ExecutionRequest,
    signed_outcome: &str,
    reason: &str,
) {
    let _ = sqlx::query(
        "INSERT INTO organizational_audit_events \
            (id, installation_id, company_id, entity_type, entity_id, action, outcome, metadata_json) \
         SELECT ?, ?, c.id, 'agent_execution', ?, ?, 'denied', \
                json_object('task_id', ?, 'resource_type', ?, 'resource_id', ?, \
                            'model_id', ?, 'signed_outcome', ?, 'reason', ?) \
         FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id AND c.installation_id = ? \
         WHERE e.id = ?",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(installation_id)
    .bind(employee_id)
    .bind(&request.action)
    .bind(&request.task_id)
    .bind(&request.resource_type)
    .bind(&request.resource_id)
    .bind(&request.model_id)
    .bind(signed_outcome)
    .bind(minimize_reason(reason))
    .bind(installation_id)
    .bind(employee_id)
    .execute(pool)
    .await;
}

/// Registra o evento assinado e, se a assinatura falhar, deixa o
/// rastro na trilha organizacional antes de propagar o erro.
/// Usado nos ramos pós-trabalho: desativar o funcionário durante a
/// execução revoga a credencial e faz o registro assinado de
/// `failed` falhar — sem este fallback, nenhum rastro restaria.
/// A falha nunca converte o desfecho em permissão.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_outcome_with_fallback(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    credential_id: &str,
    request: &ExecutionRequest,
    reviewer_id: &str,
    outcome: &str,
    reason: Option<&str>,
    payload_after: Option<&Value>,
    recorder: &dyn AuditEventRecorder,
) -> Result<SignedAuditEvent> {
    let digest = minimized_digest(request.payload_before.as_ref(), payload_after);
    record_outcome_with_digest(
        pool,
        installation_id,
        employee_id,
        credential_id,
        request,
        reviewer_id,
        outcome,
        reason,
        digest,
        recorder,
    )
    .await
}

/// Como [`record_outcome_with_fallback`], com o digest de payload já
/// calculado — a decisão de revisão (issue #158) grava o evento com
/// o digest persistido na retenção.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_outcome_with_digest(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    credential_id: &str,
    request: &ExecutionRequest,
    reviewer_id: &str,
    outcome: &str,
    reason: Option<&str>,
    payload_digest: [u8; 32],
    recorder: &dyn AuditEventRecorder,
) -> Result<SignedAuditEvent> {
    let input = build_input_with_digest(request, reviewer_id, outcome, reason, payload_digest);
    match recorder
        .record(pool, installation_id, credential_id, input)
        .await
    {
        Ok(event) => Ok(event),
        Err(error) => {
            let fallback_reason = match reason {
                Some(reason) => {
                    format!("registro assinado de '{outcome}' falhou ({error}); {reason}")
                }
                None => format!(
                    "registro assinado de '{outcome}' falhou ({error}); resultado retido sem auditoria assinada"
                ),
            };
            record_execution_organizational(
                pool,
                installation_id,
                employee_id,
                request,
                outcome,
                &fallback_reason,
            )
            .await;
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn record_denied(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
    credential_id: Option<&str>,
    request: &ExecutionRequest,
    reviewer_id: &str,
    reason: &str,
    recorder: &dyn AuditEventRecorder,
) -> DenialRecord {
    if let Some(credential_id) = credential_id {
        let input = build_input(request, reviewer_id, "denied", Some(reason), None);
        if let Ok(event) = recorder
            .record(pool, installation_id, credential_id, input)
            .await
        {
            return DenialRecord {
                signed: true,
                event_id: Some(event.id),
            };
        }
    }
    record_execution_organizational(
        pool,
        installation_id,
        employee_id,
        request,
        "denied",
        reason,
    )
    .await;
    DenialRecord {
        signed: false,
        event_id: None,
    }
}

/// Registra uma recusa de execução decidida antes do gateway (ex.:
/// perfil de modelo ausente), com o mesmo padrão do gateway: evento
/// assinado quando há credencial ativa, trilha organizacional caso
/// contrário. Nunca altera a decisão de recusar.
pub async fn record_execution_denial(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    employee_id: &str,
    request: &ExecutionRequest,
    reason: &str,
    recorder: &dyn AuditEventRecorder,
) -> DenialRecord {
    let unsigned = DenialRecord {
        signed: false,
        event_id: None,
    };
    let Ok(Some(company_id)) = resolve_company_id(pool, installation_id, employee_id).await else {
        return unsigned;
    };
    let reviewer_id = OperationalStateService::new(pool)
        .resolve_responsibility(employee_id, &company_id)
        .await
        .ok()
        .and_then(|resolution| resolution.responsible_employee_id)
        .unwrap_or_else(|| owner_id.to_string());
    let credential_id = active_credential_for_employee(pool, employee_id)
        .await
        .ok()
        .flatten()
        .map(|credential| credential.id);
    record_denied(
        pool,
        installation_id,
        employee_id,
        credential_id.as_deref(),
        request,
        &reviewer_id,
        reason,
        recorder,
    )
    .await
}

/// Executa trabalho em nome de um funcionário pelo caminho auditado.
///
/// `work` só é executado depois do gate de estado, da credencial e
/// da transição para `working` — funcionário bloqueado não executa
/// nada e a recusa fica registrada. O futuro `work` é preguiçoso:
/// criá-lo não executa efeito algum antes do gate.
///
/// Com `request.require_review` (issue #158), o sucesso retorna
/// [`ExecutionOutcome::AwaitingReview`]: o funcionário fica em
/// `awaiting_approval`, o conteúdo retido é persistido e nenhum
/// evento `executed` é gravado até a decisão do responsável.
pub async fn execute_employee_work<T, Fut>(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    employee_id: &str,
    request: ExecutionRequest,
    recorder: &dyn AuditEventRecorder,
    work: Fut,
) -> Result<ExecutionOutcome<T>>
where
    Fut: Future<Output = Result<WorkOutput<T>>>,
{
    let company_id = resolve_company_id(pool, installation_id, employee_id)
        .await?
        .ok_or_else(|| {
            TinaError::Unauthorized("funcionário não encontrado nesta instalação".into())
        })?;
    let service = OperationalStateService::new(pool);
    let responsibility = service
        .resolve_responsibility(employee_id, &company_id)
        .await?;
    let reviewer_id = responsibility
        .responsible_employee_id
        .clone()
        .unwrap_or_else(|| owner_id.to_string());
    let credential = active_credential_for_employee(pool, employee_id).await?;
    let credential_id = credential.as_ref().map(|credential| credential.id.as_str());

    // Gate de estado operacional: suspenso/desligado/inativo não executa.
    if let Err(gate) = service.ensure_can_work(employee_id, &company_id).await {
        record_denied(
            pool,
            installation_id,
            employee_id,
            credential_id,
            &request,
            &reviewer_id,
            &gate.to_string(),
            recorder,
        )
        .await;
        return Err(gate);
    }

    // Sem credencial ativa não há assinatura: trabalho sem auditoria
    // assinada não executa.
    let Some(credential_id) = credential_id else {
        let error = TinaError::PermissionDenied(
            "funcionário sem credencial de assinatura ativa; provisione a credencial para executar trabalho auditado".into(),
        );
        record_denied(
            pool,
            installation_id,
            employee_id,
            None,
            &request,
            &reviewer_id,
            &error.to_string(),
            recorder,
        )
        .await;
        return Err(error);
    };

    // Reivindicação de `working`: é a exclusão de concorrência do
    // gateway. Funcionário já em `working` está ocupado por outra
    // execução e recebe recusa registrada, sem executar em
    // paralelo. Estado alterado entre o gate e a reivindicação é
    // revalidado e recusado. A transição em si roda em
    // `BEGIN IMMEDIATE` com a matriz revalidada na mesma
    // transação: duas reivindicações simultâneas se serializam e
    // a segunda falha, sem executar.
    let snapshot = service.current_state(employee_id, &company_id).await?;
    if snapshot.state == OperationalState::Working {
        let error = TinaError::PermissionDenied(
            "funcionário já em execução; execução concorrente recusada".into(),
        );
        record_denied(
            pool,
            installation_id,
            employee_id,
            Some(credential_id),
            &request,
            &reviewer_id,
            &error.to_string(),
            recorder,
        )
        .await;
        return Err(error);
    }
    if snapshot.state != OperationalState::Available || !snapshot.cadastral_active {
        let error = service
            .ensure_can_work(employee_id, &company_id)
            .await
            .err()
            .unwrap_or_else(|| {
                TinaError::PermissionDenied(
                    "funcionário bloqueado para execução; reivindicação recusada".into(),
                )
            });
        record_denied(
            pool,
            installation_id,
            employee_id,
            Some(credential_id),
            &request,
            &reviewer_id,
            &error.to_string(),
            recorder,
        )
        .await;
        return Err(error);
    }
    if let Err(error) = service
        .transition(
            employee_id,
            &company_id,
            OperationalState::Working,
            TransitionOrigin::Executor,
            &format!("Execução iniciada: {}", request.action),
            Some(employee_id),
            request.delegation_id.as_deref(),
        )
        .await
    {
        record_denied(
            pool,
            installation_id,
            employee_id,
            Some(credential_id),
            &request,
            &reviewer_id,
            &error.to_string(),
            recorder,
        )
        .await;
        return Err(error);
    }

    let outcome = work.await;

    // Estado após o trabalho: quem foi bloqueado durante a
    // execução não tem o resultado aceito como executado —
    // incluindo `awaiting_approval`, cujo resultado só pode ser
    // entregue após a decisão do responsável. Falha ao reler o
    // estado é fail-closed: sem prova de que o funcionário segue
    // apto, o resultado é retido e a falha registrada.
    let after = service.current_state(employee_id, &company_id).await;
    let blocked_during = match &after {
        Ok(snapshot) => !snapshot.cadastral_active || !snapshot.state.allows_execution(),
        Err(_) => true,
    };

    match outcome {
        Ok(output) if !blocked_during && request.require_review => {
            // Gate de revisão (issue #158): transição para
            // `awaiting_approval` e retenção durável do conteúdo na
            // mesma transação — ou os dois pousam, ou nenhum. Sem
            // conteúdo retido entregável, a execução é reprovada
            // (fail-closed): reter um resultado que a aprovação não
            // poderia entregar seria uma entrega vazia.
            let retained = match output.retained_content.clone() {
                Some(content) => content,
                None => {
                    let error = TinaError::Validation(
                        "execução com revisão exige conteúdo retido entregável".into(),
                    );
                    if let Ok(snapshot) = &after {
                        if snapshot.state == OperationalState::Working {
                            let _ = service
                                .transition(
                                    employee_id,
                                    &company_id,
                                    OperationalState::Available,
                                    TransitionOrigin::Executor,
                                    &format!("Execução encerrada com falha: {}", request.action),
                                    Some(employee_id),
                                    request.delegation_id.as_deref(),
                                )
                                .await;
                        }
                    }
                    let _ = record_outcome_with_fallback(
                        pool,
                        installation_id,
                        employee_id,
                        credential_id,
                        &request,
                        &reviewer_id,
                        "failed",
                        Some(&error.to_string()),
                        output.payload_after.as_ref(),
                        recorder,
                    )
                    .await;
                    return Err(error);
                }
            };
            let review_id = match crate::infra::execution_review::retain_for_review(
                pool,
                installation_id,
                &company_id,
                employee_id,
                &request,
                &retained,
                output.payload_after.as_ref(),
            )
            .await
            {
                Ok(review_id) => review_id,
                Err(error) => {
                    // Retenção falhou: nada foi entregue e nenhum
                    // evento `executed` existe. Encerra a execução
                    // como falha registrada, sem deixar o funcionário
                    // preso em `working` por esta execução.
                    if let Ok(snapshot) = service.current_state(employee_id, &company_id).await {
                        if snapshot.state == OperationalState::Working {
                            let _ = service
                                .transition(
                                    employee_id,
                                    &company_id,
                                    OperationalState::Available,
                                    TransitionOrigin::Executor,
                                    &format!("Execução encerrada com falha: {}", request.action),
                                    Some(employee_id),
                                    request.delegation_id.as_deref(),
                                )
                                .await;
                        }
                    }
                    let _ = record_outcome_with_fallback(
                        pool,
                        installation_id,
                        employee_id,
                        credential_id,
                        &request,
                        &reviewer_id,
                        "failed",
                        Some(&format!(
                            "retenção para revisão falhou; resultado não entregue: {error}"
                        )),
                        output.payload_after.as_ref(),
                        recorder,
                    )
                    .await;
                    return Err(TinaError::Other(format!(
                        "trabalho executado, mas a retenção para revisão falhou; resultado não entregue: {error}"
                    )));
                }
            };
            Ok(ExecutionOutcome::AwaitingReview {
                review_id,
                responsible_employee_id: responsibility.responsible_employee_id,
            })
        }
        Ok(output) if !blocked_during => {
            if let Ok(snapshot) = &after {
                if snapshot.state == OperationalState::Working {
                    if let Err(error) = service
                        .transition(
                            employee_id,
                            &company_id,
                            OperationalState::Available,
                            TransitionOrigin::Executor,
                            &format!("Execução concluída: {}", request.action),
                            Some(employee_id),
                            request.delegation_id.as_deref(),
                        )
                        .await
                    {
                        let _ = record_outcome_with_fallback(
                            pool,
                            installation_id,
                            employee_id,
                            credential_id,
                            &request,
                            &reviewer_id,
                            "failed",
                            Some(&error.to_string()),
                            output.payload_after.as_ref(),
                            recorder,
                        )
                        .await;
                        return Err(error);
                    }
                }
            }
            // Limite declarado (F9): os efeitos organizacionais do
            // trabalho (inserts de sucesso dentro de `run_work`) já
            // pousaram quando o evento assinado é gravado; se a
            // gravação falhar, o resultado é retido e o rastro fica
            // na trilha organizacional, mas as trilhas divergem
            // quanto ao sucesso. Antes de existirem ferramentas de
            // escrita, o registro do evento deve preceder os
            // efeitos organizacionais (outbox/transação única).
            let event = record_outcome_with_fallback(
                pool,
                installation_id,
                employee_id,
                credential_id,
                &request,
                &reviewer_id,
                "executed",
                None,
                output.payload_after.as_ref(),
                recorder,
            )
            .await
            .map_err(|error| {
                TinaError::Auth(format!(
                    "trabalho executado, mas o evento de auditoria não foi gravado; resultado retido: {error}"
                ))
            })?;
            Ok(ExecutionOutcome::Delivered {
                value: output.value,
                receipt: ExecutionReceipt {
                    event_id: event.id,
                    outcome: "executed".into(),
                    responsible_employee_id: responsibility.responsible_employee_id,
                },
            })
        }
        Ok(_) => {
            let state_label = after
                .as_ref()
                .map(|snapshot| snapshot.state.label_pt())
                .unwrap_or("indisponível");
            let error = TinaError::PermissionDenied(format!(
                "funcionário bloqueado durante a execução (estado: {state_label}); resultado descartado"
            ));
            let _ = record_outcome_with_fallback(
                pool,
                installation_id,
                employee_id,
                credential_id,
                &request,
                &reviewer_id,
                "failed",
                Some(&error.to_string()),
                None,
                recorder,
            )
            .await;
            Err(error)
        }
        Err(error) => {
            if let Ok(snapshot) = &after {
                if snapshot.state == OperationalState::Working {
                    let _ = service
                        .transition(
                            employee_id,
                            &company_id,
                            OperationalState::Available,
                            TransitionOrigin::Executor,
                            &format!("Execução encerrada com falha: {}", request.action),
                            Some(employee_id),
                            request.delegation_id.as_deref(),
                        )
                        .await;
                }
            }
            // Bloqueio por permissão/autorização durante o trabalho é
            // recusa; qualquer outra falha é `failed`.
            let outcome = if matches!(
                error,
                TinaError::PermissionDenied(_) | TinaError::Unauthorized(_)
            ) {
                "denied"
            } else {
                "failed"
            };
            let _ = record_outcome_with_fallback(
                pool,
                installation_id,
                employee_id,
                credential_id,
                &request,
                &reviewer_id,
                outcome,
                Some(&error.to_string()),
                None,
                recorder,
            )
            .await;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimization_redacts_sensitive_keys_and_secret_formats() {
        let payload = json!({
            "task": "consultar cargos",
            "api_key": "nvapi-SEGREDO-PLANTADO-123456",
            "nested": {"password": "hunter2", "note": "usar Bearer abcdef123456 depois"},
            "headers": {"Authorization": "Bearer xyz987654321"},
            "employee_id": "00000000-0000-4000-8000-000000000001",
            "long_blob": "a".repeat(64),
        });
        let minimized = minimize_payload(&payload);
        let text = minimized.to_string();
        assert!(!text.contains("SEGREDO-PLANTADO"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("abcdef123456"), "{text}");
        assert!(!text.contains("xyz987654321"), "{text}");
        assert!(!text.contains(&"a".repeat(64)), "{text}");
        assert!(text.contains("consultar cargos"), "{text}");
        // UUID (identificador comum) sobrevive à redação.
        assert!(
            text.contains("00000000-0000-4000-8000-000000000001"),
            "{text}"
        );
        assert_eq!(minimized["api_key"], REDACTED);
        assert_eq!(minimized["nested"]["password"], REDACTED);
    }

    #[test]
    fn minimization_truncates_and_is_deterministic() {
        let payload = json!({
            "text": "palavra ".repeat(100),
            "items": (0..50).collect::<Vec<_>>(),
            "deep": {"a": {"b": {"c": {"d": {"e": {"f": {"g": "fundo"}}}}}}},
        });
        let first = minimize_payload(&payload);
        let second = minimize_payload(&payload);
        assert_eq!(first, second);
        let text = first["text"].as_str().unwrap();
        assert!(text.chars().count() <= MAX_STRING_CHARS + TRUNCATED.len());
        assert!(text.ends_with(TRUNCATED));
        assert_eq!(first["items"].as_array().unwrap().len(), MAX_ITEMS + 1);
        assert_eq!(
            minimized_digest(Some(&payload), None),
            minimized_digest(Some(&payload), None)
        );
        assert_ne!(
            minimized_digest(Some(&payload), None),
            digest_payload(payload.to_string().as_bytes()),
            "digest minimizado difere do digest do payload cru"
        );
    }

    #[test]
    fn minimization_redacts_camel_case_keys_and_jwts() {
        let payload = json!({
            "authToken": "valor-1",
            "apiSecret": "valor-2",
            "APIKey": "valor-3",
            "passwörd": "valor-4",
            "userpassword": "valor-5",
            "jwt": "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
            "versao": "1.2.3",
            "arquivo": "relatorio.final.pdf",
            "task": "consultar cargos",
        });
        let minimized = minimize_payload(&payload);
        let text = minimized.to_string();
        for leaked in [
            "valor-1",
            "valor-2",
            "valor-3",
            "valor-4",
            "valor-5",
            "eyJhbGciOiJIUzI1NiJ9",
            "eyJzdWIiOiIxMjM0NTY3ODkwIn0",
            "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
        ] {
            assert!(!text.contains(leaked), "{leaked} vazou: {text}");
        }
        assert_eq!(minimized["authToken"], REDACTED);
        assert_eq!(minimized["apiSecret"], REDACTED);
        assert_eq!(minimized["APIKey"], REDACTED);
        assert_eq!(minimized["passwörd"], REDACTED);
        assert_eq!(minimized["userpassword"], REDACTED);
        assert_eq!(minimized["jwt"], REDACTED);
        // Versões e nomes de arquivo não são JWTs e sobrevivem.
        assert_eq!(minimized["versao"], "1.2.3");
        assert_eq!(minimized["arquivo"], "relatorio.final.pdf");
        assert!(text.contains("consultar cargos"), "{text}");
    }

    #[test]
    fn reason_minimization_redacts_and_never_empties() {
        let reason = minimize_reason("falha com a chave nvapi-SEGREDO-999 no cabeçalho");
        assert!(!reason.contains("SEGREDO-999"), "{reason}");
        assert_eq!(minimize_reason("   "), "motivo não registrado");
        let long = minimize_reason(&"erro ".repeat(300));
        assert!(long.chars().count() <= MAX_REASON_CHARS + TRUNCATED.len());
    }
}
