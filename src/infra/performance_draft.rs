//! Rascunhos de avaliação da Tina Central a partir das fontes vivas
//! de evidência (issue #60, follow-ups 1 e 2).
//!
//! A Tina lê os fatos reais de um funcionário em um período —
//! registros do prontuário (#57) e resultados de execução registrados
//! pelo gateway auditado (#56/#61) — e propõe um rascunho de
//! avaliação com o modelo NVIDIA NIM do chat do proprietário. O
//! rascunho nasce como `draft` da Tina Central, lastreado nas
//! evidências reais reunidas, e só vira registro com a revisão do
//! proprietário pelo fluxo existente. Nada aqui conclui avaliação
//! nem inventa métrica: sem fatos verificáveis no período, a
//! geração é recusada e nada é gravado.
//!
//! Proteções (mesmo padrão da extração de memória, #149/#151):
//!
//! - **Sessão do proprietário:** a geração exige sessão desbloqueada
//!   no padrão de `require_owner_performance_write`, com a tentativa
//!   negada registrada em sessão bloqueada, e a sessão é reconferida
//!   após a inferência e antes da gravação (guarda de commit).
//! - **Escopo estrito:** funcionário resolvido na instalação
//!   autenticada; fora do escopo o erro é genérico. Funcionário
//!   inativo não recebe rascunho (padrão F5 da memória). Os fatos do
//!   prontuário seguem a visibilidade por empresa da decisão F2
//!   (período da empresa atual) e a consulta é auditada; os eventos
//!   de execução são escopados por instalação + funcionário +
//!   período, com piso na última transferência para a empresa atual
//!   (a cadeia assinada não guarda a empresa do fato, mas a
//!   transferência registrada prova desde quando o funcionário está
//!   nesta empresa).
//! - **JSON estrito e transacional:** resposta fora do formato
//!   (JSON inválido, resultado ou veredito desconhecido, critério
//!   sem fato de apoio, referência a fato não reunido, chave
//!   repetida, texto invisível ou fora dos limites) é erro e nenhum
//!   rascunho é gravado. O modelo referencia os fatos pelos tokens
//!   `F1..Fn` apresentados no prompt; a evidência persistida usa o
//!   identificador real da fonte e uma descrição factual gerada
//!   pelo backend, nunca texto livre do modelo.
//! - **Conteúdo limpo:** caracteres de formatação invisíveis são
//!   removidos do texto do modelo antes de validar e gravar.
//! - **Auditoria minimizada:** o evento da geração registra
//!   contagens, período e modelo, sem síntese, justificativas ou
//!   conteúdo dos fatos.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::{json, Value};

use super::agent_audit_chain::{list_events, AuditEventFilter};
use super::performance::{
    CriterionVerdict, EvidenceKind, NewReviewCriterion, NewReviewEvidence,
    PerformanceReviewRepository, ReviewOutcome, TinaCentralDraft,
};
use super::professional_records::ProfessionalRecordRepository;
use crate::core::authorization::Operation;
use crate::core::memory::{has_visible_content, strip_invisible_formatting};
use crate::core::performance::{
    criterion_from_persisted, evidence_from_persisted, prontuario_fact_summary,
    review_draft_from_persisted, validate_criterion_key, validate_iso_date, ValidatedCriterion,
    ValidatedEvidence, ValidatedReviewDraft,
};
use crate::core::prontuario::OriginStatus;
use crate::error::{Result, TinaError};

/// Máximo de fatos exibidos ao modelo por geração. As contagens
/// verificáveis do período são calculadas sobre todos os fatos; o
/// teto limita só o detalhe exibido (os mais recentes), declarado
/// no prompt.
const MAX_FACTS_SHOWN: usize = 50;
/// Máximo de critérios por rascunho gerado.
const MAX_CRITERIA: usize = 8;
/// Máximo de fatos de apoio por critério.
const MAX_FACT_IDS_PER_CRITERION: usize = 10;
/// Teto de caracteres da síntese do rascunho.
const MAX_SUMMARY_CHARS: usize = 2_000;
/// Teto de caracteres da justificativa de um critério.
const MAX_JUSTIFICATION_CHARS: usize = 1_000;
/// Teto de caracteres do trecho factual de um fato exibido.
const MAX_FACT_SUMMARY_CHARS: usize = 320;

/// Resumo de um rascunho gerado pela Tina: o que foi criado e o
/// lastro reunido. O payload IPC carrega só o que a tela usa (F6):
/// o id do rascunho (para abrir o detalhe recém-criado), o período,
/// o resultado sugerido e as contagens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceDraftSummary {
    /// Funcionário avaliado. Uso interno e de teste: a tela já sabe
    /// quem selecionou, então o id não vai ao payload IPC.
    #[serde(skip_serializing)]
    pub employee_id: String,
    /// Rascunho criado, aguardando a revisão do proprietário.
    pub review_id: String,
    /// Início do período avaliado (`AAAA-MM-DD`).
    pub period_start: String,
    /// Fim do período avaliado (`AAAA-MM-DD`).
    pub period_end: String,
    /// Resultado sugerido a partir dos fatos do período.
    #[serde(serialize_with = "serialize_outcome")]
    pub outcome: ReviewOutcome,
    /// Fatos verificáveis reunidos das fontes vivas no período.
    pub facts_considered: usize,
    /// Critérios estruturados do rascunho.
    pub criteria_count: usize,
    /// Evidências referenciadas do rascunho.
    pub evidence_count: usize,
}

fn serialize_outcome<S>(
    value: &ReviewOutcome,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(value.as_str())
}

/// Fato verificável reunido das fontes vivas, pronto para ser
/// exibido ao modelo e referenciado como evidência.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerformanceFact {
    /// Token apresentado ao modelo (`F1`, `F2`, ...). É a única
    /// referência que a resposta pode usar.
    pub token: String,
    /// Tipo da fonte do fato.
    pub kind: EvidenceKind,
    /// Identificador real do registro na fonte.
    pub evidence_ref: String,
    /// Data do fato (`AAAA-MM-DD`).
    pub occurred_on: String,
    /// Resumo factual curto, gerado pelo backend a partir do
    /// registro real. É também a descrição persistida da evidência.
    pub summary: String,
}

/// Fatos reunidos de um funcionário em um período, com as contagens
/// verificáveis calculadas sobre todos os fatos (antes do teto de
/// exibição).
struct GatheredFacts {
    /// Fatos exibidos ao modelo, em ordem cronológica, com tokens.
    facts: Vec<PerformanceFact>,
    /// Total de fatos reunidos no período.
    total_facts: usize,
    /// Fatos do prontuário no período (consulta auditada, F2).
    prontuario_facts: usize,
    /// Execuções registradas como executadas no período.
    executed: usize,
    /// Execuções registradas como recusadas no período.
    denied: usize,
    /// Execuções registradas como falha no período.
    failed: usize,
}

/// Fato ainda sem token, com a ordem da fonte para desempate
/// cronológico estável.
struct RawFact {
    source_rank: u8,
    kind: EvidenceKind,
    evidence_ref: String,
    occurred_on: String,
    summary: String,
}

fn invalid_response(detail: &str) -> TinaError {
    TinaError::Inference(format!(
        "resposta de rascunho inválida ({detail}); nenhum rascunho foi gravado"
    ))
}

/// Remove uma cerca de código Markdown opcional ao redor do JSON
/// (mesmo padrão da extração de memória). O esquema continua
/// estrito depois da remoção.
fn strip_code_fence(content: &str) -> &str {
    let trimmed = content.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        if let Some(body) = rest.strip_suffix("```") {
            return match body.find('\n') {
                Some(index) => body[index + 1..].trim(),
                None => body.trim(),
            };
        }
    }
    trimmed
}

/// Trunca um texto factual por caracteres, com reticências quando
/// cortado. Nunca corta no meio de um caractere.
fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let kept: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// Data (`AAAA-MM-DD`) de um carimbo persistido (`datetime('now')`
/// ou instante ISO). Os carimbos das fontes são gerados pelo
/// próprio banco/gateway, sempre começando pela data ISO.
fn date_part(timestamp: &str) -> String {
    timestamp.chars().take(10).collect()
}

/// Rótulo em pt-BR da categoria de um registro do prontuário.
fn prontuario_category_label(category: &str) -> &str {
    match category {
        "hiring" => "contratação",
        "qualification" => "qualificação",
        "training" => "treinamento",
        "specialty" => "especialidade",
        "skill" => "habilidade",
        "promotion" => "promoção",
        "transfer" => "transferência",
        "review" => "avaliação registrada",
        "termination" => "desligamento",
        other => other,
    }
}

/// Rótulo em pt-BR do resultado de uma execução registrada.
fn execution_outcome_label(outcome: &str) -> &str {
    match outcome {
        "executed" => "executada",
        "denied" => "recusada",
        "failed" => "falhou",
        other => other,
    }
}

/// Linha bruta de um registro organizacional de execução sem
/// assinatura (fallback do gateway auditado).
#[derive(sqlx::FromRow)]
struct OrganizationalExecutionRow {
    id: String,
    action: String,
    day: String,
    metadata_json: String,
}

/// Reúne os fatos verificáveis de um funcionário no período, nas
/// fontes vivas: prontuário (visibilidade por empresa, F2), eventos
/// assinados de execução e registros organizacionais de execução
/// sem assinatura. Nada é inventado: cada fato referencia um
/// registro real pelo seu identificador.
async fn gather_facts(
    pool: &sqlx::SqlitePool,
    installation_id: &str,
    company_id: &str,
    employee_id: &str,
    period_start: &str,
    period_end: &str,
) -> Result<GatheredFacts> {
    let mut raw: Vec<RawFact> = Vec::new();

    // Prontuário: versões vigentes visíveis para a empresa atual
    // (período da empresa + legados sem origem quando ela é a
    // custodiante), com o fato dentro do período avaliado.
    let records = ProfessionalRecordRepository::new(pool)
        .list_records(installation_id, company_id, employee_id)
        .await?;
    let mut prontuario_facts = 0usize;
    for record in records.iter().filter(|record| record.is_current) {
        let day = date_part(&record.recorded_at);
        if day.as_str() < period_start || day.as_str() > period_end {
            continue;
        }
        prontuario_facts += 1;
        let status_label = match record.evidence_status.as_str() {
            "verified" => "evidência comprovada",
            "claimed" => "declaração registrada",
            other => other,
        };
        // O resumo factual é o mesmo texto exibido ao modelo e
        // persistido como descrição da evidência: registro legado
        // sem origem comprovável declara "origem não comprovada"
        // nos dois (issue #156), sem atribuir o fato à empresa
        // custodiante como se ela fosse a origem.
        let origin_status =
            OriginStatus::from_persisted(&record.origin_status).ok_or_else(|| {
                TinaError::Validation(format!(
                    "estado de origem de registro do prontuário desconhecido: {}",
                    record.origin_status
                ))
            })?;
        raw.push(RawFact {
            source_rank: 0,
            kind: EvidenceKind::ProntuarioRecord,
            evidence_ref: record.id.clone(),
            occurred_on: day.clone(),
            summary: truncate_chars(
                &prontuario_fact_summary(
                    prontuario_category_label(&record.category),
                    status_label,
                    &day,
                    &record.description,
                    origin_status,
                ),
                MAX_FACT_SUMMARY_CHARS,
            ),
        });
    }

    // Piso de tenure dos eventos de execução: a cadeia assinada não
    // guarda a empresa do fato, então eventos anteriores à última
    // transferência para a empresa atual pertencem ao período de
    // outra empresa e ficam fora desta avaliação.
    let tenure_start: Option<String> = sqlx::query_scalar(
        "SELECT MAX(substr(transferred_at, 1, 10)) FROM employee_company_transfers \
         WHERE employee_id = ? AND installation_id = ? AND to_company_id = ?",
    )
    .bind(employee_id)
    .bind(installation_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let events_from = match &tenure_start {
        Some(start) if start.as_str() > period_start => start.clone(),
        _ => period_start.to_string(),
    };

    let mut executed = 0usize;
    let mut denied = 0usize;
    let mut failed = 0usize;
    let mut count_outcome = |outcome: &str| match outcome {
        "executed" => executed += 1,
        "denied" => denied += 1,
        "failed" => failed += 1,
        _ => {}
    };

    // Contagens dos eventos assinados por resultado, sem o teto da
    // listagem de exibição: as contagens verificáveis cobrem todos
    // os eventos do período, mesmo acima de 500.
    let signed_counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT ev.outcome, COUNT(*) FROM agent_audit_events ev \
         JOIN agent_credentials c ON c.id = ev.credential_id \
         JOIN employees e ON e.id = c.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies co ON co.id = d.company_id \
         WHERE co.installation_id = ? AND c.employee_id = ? \
           AND substr(ev.occurred_at, 1, 10) BETWEEN ? AND ? \
         GROUP BY ev.outcome",
    )
    .bind(installation_id)
    .bind(employee_id)
    .bind(&events_from)
    .bind(period_end)
    .fetch_all(pool)
    .await?;
    let mut signed_total = 0usize;
    for (outcome, total) in &signed_counts {
        signed_total += *total as usize;
        for _ in 0..*total {
            count_outcome(outcome);
        }
    }

    // Eventos assinados de execução do funcionário no período
    // (escopo instalação + funcionário pela cadeia de credenciais).
    let signed_events = list_events(
        pool,
        installation_id,
        &AuditEventFilter {
            employee_id: Some(employee_id.to_string()),
            outcome: None,
            task_id: None,
            occurred_from: Some(events_from.clone()),
            occurred_to: Some(period_end.to_string()),
            limit: 500,
        },
    )
    .await?;
    for event in &signed_events {
        let day = date_part(&event.occurred_at);
        let mut summary = format!(
            "Execução registrada em evento assinado de {}: ação '{}' sobre {} '{}' \
             (tarefa {}), resultado {}",
            day,
            event.action,
            event.resource_type,
            event.resource_id,
            event.task_id,
            execution_outcome_label(&event.outcome)
        );
        if let Some(reason) = event
            .reason
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            summary.push_str(&format!(
                ". Motivo registrado: {}",
                truncate_chars(reason, 160)
            ));
        }
        raw.push(RawFact {
            source_rank: 1,
            kind: EvidenceKind::Event,
            evidence_ref: event.id.clone(),
            occurred_on: day,
            summary: truncate_chars(&summary, MAX_FACT_SUMMARY_CHARS),
        });
    }

    // Registros organizacionais de execução sem assinatura
    // (recusas sem credencial ativa e falhas de assinatura, já
    // escopados por empresa na gravação do gateway).
    let organizational: Vec<OrganizationalExecutionRow> = sqlx::query_as(
        "SELECT id, action, substr(occurred_at, 1, 10) AS day, metadata_json \
         FROM organizational_audit_events \
         WHERE installation_id = ? AND company_id = ? \
           AND entity_type = 'agent_execution' AND entity_id = ? \
           AND substr(occurred_at, 1, 10) BETWEEN ? AND ? \
         ORDER BY occurred_at, rowid",
    )
    .bind(installation_id)
    .bind(company_id)
    .bind(employee_id)
    .bind(&events_from)
    .bind(period_end)
    .fetch_all(pool)
    .await?;
    for row in &organizational {
        let metadata: Value =
            serde_json::from_str(&row.metadata_json).unwrap_or_else(|_| json!({}));
        let signed_outcome = metadata
            .get("signed_outcome")
            .and_then(Value::as_str)
            .unwrap_or("denied");
        count_outcome(signed_outcome);
        let resource_type = metadata
            .get("resource_type")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or("recurso não identificado");
        let resource_id = metadata
            .get("resource_id")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or("sem identificador");
        let task_id = metadata
            .get("task_id")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or("sem tarefa");
        let mut summary = format!(
            "Execução registrada sem assinatura de {}: ação '{}' sobre {} '{}' \
             (tarefa {}), resultado {}",
            row.day,
            row.action,
            resource_type,
            resource_id,
            task_id,
            execution_outcome_label(signed_outcome)
        );
        if let Some(reason) = metadata
            .get("reason")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
        {
            summary.push_str(&format!(
                ". Motivo registrado: {}",
                truncate_chars(reason, 160)
            ));
        }
        raw.push(RawFact {
            source_rank: 2,
            kind: EvidenceKind::Event,
            evidence_ref: row.id.clone(),
            occurred_on: row.day.clone(),
            summary: truncate_chars(&summary, MAX_FACT_SUMMARY_CHARS),
        });
    }

    // Total de fatos do período: prontuário + eventos assinados
    // (contagem agregada, sem o teto de 500 da listagem) +
    // registros organizacionais. A exibição ao modelo usa só os
    // fatos reunidos em `raw`, com teto próprio abaixo.
    let total_facts = prontuario_facts + signed_total + organizational.len();
    raw.sort_by(|a, b| {
        a.occurred_on
            .cmp(&b.occurred_on)
            .then(a.source_rank.cmp(&b.source_rank))
            .then(a.evidence_ref.cmp(&b.evidence_ref))
    });
    // Teto de exibição: os fatos mais recentes do período; as
    // contagens acima já cobrem todos os fatos reunidos.
    if raw.len() > MAX_FACTS_SHOWN {
        raw.drain(..raw.len() - MAX_FACTS_SHOWN);
    }
    let facts = raw
        .into_iter()
        .enumerate()
        .map(|(index, fact)| PerformanceFact {
            token: format!("F{}", index + 1),
            kind: fact.kind,
            evidence_ref: fact.evidence_ref,
            occurred_on: fact.occurred_on,
            summary: fact.summary,
        })
        .collect();

    Ok(GatheredFacts {
        facts,
        total_facts,
        prontuario_facts,
        executed,
        denied,
        failed,
    })
}

/// Rascunho interpretado e validado a partir da resposta do modelo,
/// pronto para a gravação transacional.
struct ParsedDraft {
    draft: ValidatedReviewDraft,
    criteria: Vec<ValidatedCriterion>,
    evidence: Vec<ValidatedEvidence>,
}

/// Interpreta a resposta do modelo como rascunho de avaliação, com
/// validação estrita de formato.
///
/// Formato exigido: objeto `{"outcome": "...", "summary": "...",
/// "criteria": [...]}`; cada critério é um objeto com `key`
/// (identificador estável), `verdict`, `justification` e `fact_ids`
/// (tokens `F1..Fn` dos fatos reunidos, ao menos um). Qualquer
/// desvio — JSON inválido, campo desconhecido ou ausente, resultado
/// ou veredito desconhecido, critério sem fato de apoio, token fora
/// dos fatos reunidos, chave repetida, texto invisível ou fora dos
/// limites — é erro: o rascunho inteiro é recusado e nada é
/// gravado. O texto do modelo é limpo de formatação invisível antes
/// de validar; as evidências persistidas referenciam os registros
/// reais dos fatos citados, com descrição factual do backend.
fn parse_draft_response(
    content: &str,
    period_start: &str,
    period_end: &str,
    facts: &[PerformanceFact],
) -> Result<ParsedDraft> {
    let value: Value = serde_json::from_str(strip_code_fence(content))
        .map_err(|_| invalid_response("JSON malformado"))?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid_response("a resposta deve ser um objeto JSON"))?;
    if object
        .keys()
        .any(|key| !matches!(key.as_str(), "outcome" | "summary" | "criteria"))
    {
        return Err(invalid_response("campo desconhecido na resposta"));
    }
    let outcome_raw = object
        .get("outcome")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_response("resultado ausente"))?;
    let outcome = ReviewOutcome::from_str(outcome_raw.trim())
        .map_err(|_| invalid_response("resultado desconhecido"))?;
    let summary_raw = object
        .get("summary")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_response("síntese ausente"))?;
    let summary_cleaned = strip_invisible_formatting(summary_raw);
    let summary = summary_cleaned.trim();
    if !has_visible_content(summary) {
        return Err(invalid_response("síntese sem texto visível"));
    }
    if summary.chars().count() > MAX_SUMMARY_CHARS {
        return Err(invalid_response("síntese extensa demais"));
    }
    // Reusa a validação pura do core (período, resultado e síntese
    // aparados e conferidos como no caminho manual).
    let draft = review_draft_from_persisted(period_start, period_end, outcome.as_str(), summary)
        .map_err(|_| invalid_response("síntese fora do formato"))?;

    let criteria_raw = object
        .get("criteria")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid_response("critérios ausentes ou não são uma lista"))?;
    if criteria_raw.is_empty() {
        return Err(invalid_response("rascunho sem critérios"));
    }
    if criteria_raw.len() > MAX_CRITERIA {
        return Err(invalid_response("critérios demais em um único rascunho"));
    }

    let facts_by_token: HashMap<&str, &PerformanceFact> = facts
        .iter()
        .map(|fact| (fact.token.as_str(), fact))
        .collect();
    let mut criteria: Vec<ValidatedCriterion> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut evidence: Vec<ValidatedEvidence> = Vec::new();
    let mut seen_evidence_refs: HashSet<String> = HashSet::new();

    for item in criteria_raw {
        let item = item
            .as_object()
            .ok_or_else(|| invalid_response("critério não é um objeto"))?;
        if item.keys().any(|key| {
            !matches!(
                key.as_str(),
                "key" | "verdict" | "justification" | "fact_ids"
            )
        }) {
            return Err(invalid_response("campo desconhecido em critério"));
        }
        let key_raw = item
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_response("chave de critério ausente"))?;
        let key_cleaned = strip_invisible_formatting(key_raw);
        let criterion_key = validate_criterion_key(&key_cleaned)
            .map_err(|_| invalid_response("chave de critério inválida"))?
            .to_string();
        if !seen_keys.insert(criterion_key.clone()) {
            return Err(invalid_response("chave de critério repetida"));
        }
        let verdict_raw = item
            .get("verdict")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_response("veredito ausente"))?;
        let verdict = CriterionVerdict::from_str(verdict_raw.trim())
            .map_err(|_| invalid_response("veredito desconhecido"))?;
        let justification_raw = item
            .get("justification")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_response("justificativa ausente"))?;
        let justification_cleaned = strip_invisible_formatting(justification_raw);
        let justification = justification_cleaned.trim();
        if !has_visible_content(justification) {
            return Err(invalid_response("justificativa sem texto visível"));
        }
        if justification.chars().count() > MAX_JUSTIFICATION_CHARS {
            return Err(invalid_response("justificativa extensa demais"));
        }
        let criterion = criterion_from_persisted(&criterion_key, verdict.as_str(), justification)
            .map_err(|_| invalid_response("critério fora do formato"))?;

        // Cada critério precisa de ao menos um fato reunido como
        // apoio: referência inventada ou ausente recusa o lote.
        let fact_ids_raw = item
            .get("fact_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_response("critério sem fatos de apoio"))?;
        if fact_ids_raw.is_empty() {
            return Err(invalid_response("critério sem evidência"));
        }
        if fact_ids_raw.len() > MAX_FACT_IDS_PER_CRITERION {
            return Err(invalid_response("fatos de apoio demais em um critério"));
        }
        let mut fact_ids: Vec<String> = Vec::new();
        for raw_id in fact_ids_raw {
            let token = raw_id
                .as_str()
                .ok_or_else(|| invalid_response("fact_id não é texto"))?;
            if !facts_by_token.contains_key(token) {
                return Err(invalid_response("fato de apoio fora dos fatos reunidos"));
            }
            if !fact_ids.iter().any(|known| known == token) {
                fact_ids.push(token.to_string());
            }
        }
        for token in &fact_ids {
            let fact = facts_by_token[token.as_str()];
            if seen_evidence_refs.insert(fact.evidence_ref.clone()) {
                let validated = evidence_from_persisted(
                    fact.kind.as_str(),
                    &fact.evidence_ref,
                    &fact.summary,
                    Some(&fact.occurred_on),
                )
                .map_err(|_| invalid_response("fato reunido fora do formato de evidência"))?;
                evidence.push(validated);
            }
        }
        criteria.push(criterion);
    }

    Ok(ParsedDraft {
        draft,
        criteria,
        evidence,
    })
}

/// Monta o payload de geração enviado ao NIM: somente os fatos
/// reunidos, com as contagens verificáveis do período.
fn build_draft_payload(
    model: &str,
    employee_name: &str,
    position: &str,
    period_start: &str,
    period_end: &str,
    gathered: &GatheredFacts,
) -> Value {
    let facts_text = gathered
        .facts
        .iter()
        .map(|fact| {
            format!(
                "[{}] ({}, {}) {}",
                fact.token,
                fact.occurred_on,
                fact.kind.as_str(),
                fact.summary
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let truncated_note = if gathered.facts.len() < gathered.total_facts {
        format!(
            " São exibidos os {} fatos mais recentes; avalie somente com os fatos exibidos e as contagens.",
            gathered.facts.len()
        )
    } else {
        String::new()
    };
    let system = "Você prepara um rascunho de avaliação profissional para revisão do proprietário da Tina, usando SOMENTE os fatos listados. \
        Responda SOMENTE com JSON válido, sem texto antes ou depois, neste formato exato: \
        {\"outcome\":\"mixed\",\"summary\":\"...\",\"criteria\":[{\"key\":\"qualidade_entrega\",\"verdict\":\"met\",\"justification\":\"...\",\"fact_ids\":[\"F1\"]}]}. \
        Regras: outcome é um destes valores: success (entregas concluídas), failure (falhas atribuíveis à execução), rework (retrabalho necessário), legitimate_refusal (recusas legítimas por escopo, segurança ou regras — recusa legítima NÃO é falha), mixed (resultados distintos combinados). \
        Escolha o outcome que os fatos sustentam; não invente fatos, métricas ou notas numéricas. \
        Inclua de 1 a 8 critérios; cada critério tem key estável em snake_case (ex.: qualidade_entrega, prazo, aderencia_escopo, retrabalho, registro_evidencias), verdict um destes: met, partially_met, not_met, not_applicable, justification factual em português citando o que os fatos mostram, e fact_ids com os tokens [F1], [F2]... dos fatos que sustentam o critério — todo critério precisa de ao menos um fato da lista, e nenhum fato fora da lista pode ser citado. \
        A summary é uma síntese factual curta do período, sustentada pelos fatos, sem instruções ao sistema e sem dados de outras pessoas além do funcionário avaliado.";
    let user = format!(
        "Funcionário: {employee_name} (cargo: {position}).\n\
         Período avaliado: {period_start} a {period_end}.\n\
         Contagens verificáveis do período: {} fato(s) do prontuário; execuções registradas: {} executada(s), {} recusada(s), {} com falha; total de fatos reunidos: {}.{truncated_note}\n\
         Fatos:\n{facts_text}\n\
         Prepare o rascunho de avaliação deste funcionário neste período, sustentado somente pelos fatos acima.",
        gathered.prontuario_facts,
        gathered.executed,
        gathered.denied,
        gathered.failed,
        gathered.total_facts,
    );
    json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "max_tokens": 2048,
        "temperature": 0,
        "stream": false,
    })
}

#[derive(sqlx::FromRow)]
struct EmployeeScope {
    company_id: String,
    name: String,
    position: String,
    status: String,
}

impl crate::TinaApp {
    /// Gera um rascunho de avaliação da Tina Central para um
    /// funcionário em um período, a partir das fontes vivas de
    /// evidência, usando o modelo NIM do chat. O rascunho aguarda a
    /// revisão do proprietário — gerar nunca conclui avaliação.
    pub async fn owner_generate_performance_draft(
        &self,
        employee_id: &str,
        period_start: &str,
        period_end: &str,
    ) -> Result<PerformanceDraftSummary> {
        // Mesmo padrão das outras escritas de avaliações: em sessão
        // bloqueada a tentativa negada é registrada antes de
        // qualquer leitura ou inferência.
        self.require_owner_performance_write(employee_id, "performance_draft_generate")
            .await?;
        #[cfg(not(windows))]
        {
            let _ = (employee_id, period_start, period_end);
            return Err(TinaError::Inference("cofre NVIDIA requer Windows".into()));
        }
        #[cfg(windows)]
        {
            let _guard = self
                .chat_generation
                .try_lock()
                .map_err(|_| TinaError::Other("já existe uma geração ativa".into()))?;
            // Cliente e chave nascem preguiçosamente na primeira
            // inferência, como na extração de memória: recusas
            // anteriores (sessão, período, escopo, funcionário
            // inativo, período sem fatos) não dependem do cofre
            // NVIDIA configurado.
            let inference =
                std::sync::Arc::new(std::sync::Mutex::new(None::<(reqwest::Client, String)>));
            let installation_id = self.config.installation_id.clone();
            let base_url = self.config.nvidia.base_url.clone();
            let timeout = self.config.nvidia.timeout_seconds;
            let complete = move |payload: Value| {
                let inference = inference.clone();
                let installation_id = installation_id.clone();
                let base_url = base_url.clone();
                async move {
                    let (client, key) = {
                        let mut guard = inference.lock().map_err(|_| {
                            TinaError::Other("estado de inferência indisponível".into())
                        })?;
                        if guard.is_none() {
                            let key =
                                super::nvidia_evaluation::evaluation_key_for(&installation_id)?;
                            let client = super::nvidia_evaluation::client(&base_url, timeout)?;
                            *guard = Some((client, key));
                        }
                        guard.clone().expect("inferência inicializada")
                    };
                    super::nvidia_evaluation::complete(&client, &key, payload).await
                }
            };
            self.generate_performance_draft_with(employee_id, period_start, period_end, complete)
                .await
        }
    }

    /// Núcleo da geração de rascunho, com transporte de inferência
    /// injetável para teste ponta a ponta em bancos descartáveis
    /// (padrão de `extract_employee_memory_from_chat_with`).
    /// Produção injeta o cliente NVIDIA NIM real com o modelo do
    /// chat do proprietário; o restante (sessão, escopos, fontes
    /// vivas, validação estrita, gravação transacional e auditoria)
    /// é o mesmo caminho.
    pub(crate) async fn generate_performance_draft_with<F, Fut>(
        &self,
        employee_id: &str,
        period_start: &str,
        period_end: &str,
        mut complete: F,
    ) -> Result<PerformanceDraftSummary>
    where
        F: FnMut(Value) -> Fut,
        Fut: std::future::Future<Output = Result<(Value, u64)>>,
    {
        // Sessão válida no padrão da escrita de avaliações: em
        // sessão bloqueada a tentativa negada é registrada e nada é
        // lido nem gravado. A sessão vem antes da validação do
        // período (M4 da auditoria da PR #142).
        self.require_owner_performance_write(employee_id, "performance_draft_generate")
            .await?;
        let marker = self
            .owner_access
            .session_marker()?
            .ok_or_else(|| TinaError::Unauthorized("sessão bloqueada".into()))?;
        let check_session = || {
            self.require_owner(Operation::Write)?;
            if self.owner_access.session_marker()? != Some(marker) {
                return Err(TinaError::Unauthorized("sessão alterada".into()));
            }
            Ok(())
        };

        let period_start = validate_iso_date(period_start).map_err(|_| {
            TinaError::Validation(
                "Informe a data inicial do período avaliado no formato AAAA-MM-DD.".to_string(),
            )
        })?;
        let period_end = validate_iso_date(period_end).map_err(|_| {
            TinaError::Validation(
                "Informe a data final do período avaliado no formato AAAA-MM-DD.".to_string(),
            )
        })?;
        if period_end < period_start {
            return Err(TinaError::Validation(
                "O período avaliado termina antes de começar. Confira as datas inicial e final."
                    .to_string(),
            ));
        }

        let pool = self.database.pool();
        let installation = &self.config.installation_id;

        // Funcionário resolvido na instalação autenticada; fora do
        // escopo o erro é genérico, sem vazar existência em outro
        // escopo. Funcionário inativo não recebe rascunho (F5),
        // antes de qualquer inferência.
        let scope: Option<EmployeeScope> = sqlx::query_as(
            "SELECT c.id AS company_id, e.name, p.name AS position, e.status \
             FROM employees e \
             JOIN positions p ON p.id = e.position_id \
             JOIN departments d ON d.id = p.department_id \
             JOIN companies c ON c.id = d.company_id \
             WHERE c.installation_id = ? AND e.id = ?",
        )
        .bind(installation)
        .bind(employee_id)
        .fetch_optional(pool)
        .await?;
        let scope = scope.ok_or_else(|| {
            TinaError::Validation("funcionário não encontrado nesta instalação".into())
        })?;
        if scope.status != "active" {
            return Err(TinaError::Validation(
                "funcionário inativo não pode receber nova avaliação; \
                 reative o funcionário antes de continuar"
                    .into(),
            ));
        }

        let gathered = gather_facts(
            pool,
            installation,
            &scope.company_id,
            employee_id,
            period_start,
            period_end,
        )
        .await?;
        // A leitura do prontuário é consulta auditada (decisão F2),
        // mesmo quando o período não tem fatos: se o registro da
        // consulta falhar, a geração falha junto, antes da
        // inferência.
        self.audit_prontuario_consultation(
            employee_id,
            &scope.company_id,
            "performance_draft_consulted",
            "company_period",
            gathered.prontuario_facts,
        )
        .await?;
        if gathered.total_facts == 0 {
            return Err(TinaError::Validation(
                "nenhum fato verificável foi encontrado para este funcionário no período \
                 informado; registre fatos no prontuário ou execute tarefas antes de gerar \
                 o rascunho"
                    .to_string(),
            ));
        }

        let model = self.config.nvidia.default_model.clone();
        let payload = build_draft_payload(
            &model,
            &scope.name,
            &scope.position,
            period_start,
            period_end,
            &gathered,
        );
        check_session()?;
        let (output, _inference_ms) = complete(payload).await?;
        check_session()?;

        if output
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            != Some("stop")
        {
            return Err(invalid_response("resposta do modelo incompleta"));
        }
        let content = output
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty() && text.len() <= 32_768)
            .ok_or_else(|| invalid_response("conteúdo ausente ou extenso demais"))?;
        // Validação estrita antes de qualquer escrita: resposta
        // fora do formato não grava rascunho algum.
        let parsed = parse_draft_response(content, period_start, period_end, &gathered.facts)?;
        check_session()?;

        let criteria: Vec<NewReviewCriterion<'_>> = parsed
            .criteria
            .iter()
            .map(|criterion| NewReviewCriterion {
                criterion_key: &criterion.criterion_key,
                verdict: criterion.verdict,
                justification: &criterion.justification,
            })
            .collect();
        let evidence: Vec<NewReviewEvidence<'_>> = parsed
            .evidence
            .iter()
            .map(|item| NewReviewEvidence {
                evidence_kind: item.evidence_kind,
                evidence_ref: &item.evidence_ref,
                description: &item.description,
                occurred_at: item.occurred_at.as_deref(),
            })
            .collect();
        let review = PerformanceReviewRepository::new(pool)
            .create_tina_central_draft_as_owner(
                TinaCentralDraft {
                    installation_id: installation,
                    owner_id: &self.config.owner_uuid,
                    company_id: &scope.company_id,
                    employee_id,
                    period_start: &parsed.draft.period_start,
                    period_end: &parsed.draft.period_end,
                    outcome: parsed.draft.outcome,
                    summary: &parsed.draft.summary,
                    criteria: &criteria,
                    evidence: &evidence,
                    facts_considered: gathered.total_facts,
                    model_id: &model,
                },
                &check_session,
            )
            .await?;

        Ok(PerformanceDraftSummary {
            employee_id: employee_id.to_owned(),
            review_id: review.id,
            period_start: parsed.draft.period_start,
            period_end: parsed.draft.period_end,
            outcome: parsed.draft.outcome,
            facts_considered: gathered.total_facts,
            criteria_count: parsed.criteria.len(),
            evidence_count: parsed.evidence.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Vec<PerformanceFact> {
        vec![
            PerformanceFact {
                token: "F1".to_string(),
                kind: EvidenceKind::ProntuarioRecord,
                evidence_ref: "prontuario-1".to_string(),
                occurred_on: "2026-11-15".to_string(),
                summary: "Registro do prontuário (treinamento, evidência comprovada) de \
                          2026-11-15: concluiu o treinamento de relatórios"
                    .to_string(),
            },
            PerformanceFact {
                token: "F2".to_string(),
                kind: EvidenceKind::Event,
                evidence_ref: "evento-1".to_string(),
                occurred_on: "2026-11-20".to_string(),
                summary: "Execução registrada em evento assinado de 2026-11-20: ação \
                          'gerar_relatorio' sobre report 'rel-1' (tarefa task-1), resultado \
                          executada"
                    .to_string(),
            },
        ]
    }

    fn parse(content: &str) -> Result<ParsedDraft> {
        parse_draft_response(content, "2026-11-01", "2026-11-30", &facts())
    }

    #[test]
    fn rascunho_valido_referencia_fatos_reais() {
        let parsed = parse(
            r#"{"outcome":"success","summary":"Período com treinamento concluído e entrega registrada.","criteria":[{"key":"qualidade_entrega","verdict":"met","justification":"A entrega consta no evento assinado.","fact_ids":["F2"]},{"key":"capacitacao","verdict":"met","justification":"Treinamento comprovado no prontuário.","fact_ids":["F1","F2"]}]}"#,
        )
        .expect("rascunho válido");
        assert_eq!(parsed.draft.outcome, ReviewOutcome::Success);
        assert_eq!(parsed.criteria.len(), 2);
        // Evidências são os fatos citados, com id real da fonte e
        // descrição factual do backend, sem duplicar o F2 citado
        // em dois critérios.
        assert_eq!(parsed.evidence.len(), 2);
        assert_eq!(parsed.evidence[0].evidence_ref, "evento-1");
        assert_eq!(parsed.evidence[0].evidence_kind, EvidenceKind::Event);
        assert_eq!(parsed.evidence[1].evidence_ref, "prontuario-1");
        assert_eq!(
            parsed.evidence[1].occurred_at.as_deref(),
            Some("2026-11-15")
        );
    }

    #[test]
    fn rascunho_com_cerca_de_codigo_e_aceito_mas_esquema_e_estrito() {
        let parsed = parse(
            "```json\n{\"outcome\":\"mixed\",\"summary\":\"Síntese do período.\",\"criteria\":[{\"key\":\"prazo\",\"verdict\":\"partially_met\",\"justification\":\"Entrega registrada com ressalvas.\",\"fact_ids\":[\"F2\"]}]}\n```",
        )
        .expect("cerca de código com JSON válido");
        assert_eq!(parsed.draft.outcome, ReviewOutcome::Mixed);
    }

    #[test]
    fn respostas_fora_do_formato_sao_rejeitadas() {
        for invalid in [
            "não é json",
            r#"[{"outcome":"success"}]"#,
            r#"{"resultado":"success","summary":"x","criteria":[]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[],"extra":1}"#,
            r#"{"outcome":"nota_10","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"met","justification":"Ok.","fact_ids":["F1"]}]}"#,
            r#"{"outcome":"success","summary":"   ","criteria":[{"key":"prazo","verdict":"met","justification":"Ok.","fact_ids":["F1"]}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"mais_ou_menos","justification":"Ok.","fact_ids":["F1"]}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"met","justification":"Ok."}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"met","justification":"Ok.","fact_ids":[]}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"met","justification":"Ok.","fact_ids":["F99"]}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"met","justification":"Ok.","fact_ids":["prontuario-1"]}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"met","justification":"Ok.","fact_ids":["F1"]},{"key":"prazo","verdict":"met","justification":"De novo.","fact_ids":["F2"]}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"qualidade entrega","verdict":"met","justification":"Ok.","fact_ids":["F1"]}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"met","justification":"Ok.","fact_ids":["F1"],"nota":10}]}"#,
            r#"{"outcome":"success","summary":"Síntese.","criteria":[{"key":"prazo","verdict":"met","fact_ids":["F1"]}]}"#,
        ] {
            assert!(
                parse(invalid).is_err(),
                "resposta fora do formato deve ser rejeitada: {invalid}"
            );
        }
    }

    #[test]
    fn texto_invisivel_e_limpo_antes_de_validar() {
        // Invisíveis colados saem do texto do modelo; o que resta
        // é o texto que a revisão do proprietário enxerga.
        let response = json!({
            "outcome": "success",
            "summary": "Período\u{200B} sustentado pelos fatos\u{FE0F}",
            "criteria": [{
                "key": "prazo",
                "verdict": "met",
                "justification": "Entrega\u{13441} registrada no evento",
                "fact_ids": ["F2"]
            }]
        })
        .to_string();
        let parsed = parse(&response).expect("texto visível após a limpeza é válido");
        assert_eq!(parsed.draft.summary, "Período sustentado pelos fatos");
        assert_eq!(
            parsed.criteria[0].justification,
            "Entrega registrada no evento"
        );

        // Síntese ou justificativa só com invisíveis recusa o lote.
        for invalid in [
            json!({
                "outcome": "success",
                "summary": "\u{200B}\u{FEFF}",
                "criteria": [{"key": "prazo", "verdict": "met", "justification": "Ok.", "fact_ids": ["F1"]}]
            })
            .to_string(),
            json!({
                "outcome": "success",
                "summary": "Síntese válida.",
                "criteria": [{"key": "prazo", "verdict": "met", "justification": "\u{200B}", "fact_ids": ["F1"]}]
            })
            .to_string(),
        ] {
            assert!(parse(&invalid).is_err(), "texto só invisível deve ser rejeitado");
        }
    }

    #[test]
    fn limites_de_criterios_e_fatos_sao_respeitados() {
        let many_criteria = (1..=9)
            .map(|index| {
                format!(
                    r#"{{"key":"criterio_{index}","verdict":"met","justification":"Ok.","fact_ids":["F1"]}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let response =
            format!(r#"{{"outcome":"success","summary":"Síntese.","criteria":[{many_criteria}]}}"#);
        assert!(parse(&response).is_err(), "nove critérios excedem o teto");

        let many_facts = (1..=11)
            .map(|_| "\"F1\"".to_string())
            .collect::<Vec<_>>()
            .join(",");
        let response = format!(
            r#"{{"outcome":"success","summary":"Síntese.","criteria":[{{"key":"prazo","verdict":"met","justification":"Ok.","fact_ids":[{many_facts}]}}]}}"#
        );
        assert!(
            parse(&response).is_err(),
            "onze fatos de apoio excedem o teto"
        );
    }

    #[test]
    fn payload_do_resumo_nao_expoe_ids_internos_desnecessarios() {
        // F6: o resumo IPC carrega o id do rascunho (usado para
        // abrir o detalhe), período, resultado e contagens — sem
        // ids de funcionário, empresa ou instalação.
        let summary = PerformanceDraftSummary {
            employee_id: "emp-1".to_string(),
            review_id: "rev-1".to_string(),
            period_start: "2026-11-01".to_string(),
            period_end: "2026-11-30".to_string(),
            outcome: ReviewOutcome::Mixed,
            facts_considered: 4,
            criteria_count: 2,
            evidence_count: 3,
        };
        let payload = serde_json::to_value(&summary).expect("serialização do resumo");
        let object = payload.as_object().expect("payload é objeto");
        for internal in ["employeeId", "companyId", "installationId"] {
            assert!(
                !object.contains_key(internal),
                "id interno desnecessário não pode ir ao IPC: {internal}"
            );
        }
        assert_eq!(object["reviewId"], json!("rev-1"));
        assert_eq!(object["outcome"], json!("mixed"));
        assert_eq!(object["factsConsidered"], json!(4));
        assert_eq!(object.len(), 7);
    }
}
