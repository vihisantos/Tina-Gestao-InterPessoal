//! Extração supervisionada de aprendizados de memória a partir do
//! chat do proprietário (issue #59).
//!
//! A extração é um caminho de **proposta**, nunca de instrução: o
//! modelo (NVIDIA NIM, mesmo caminho de modelo e chave do chat do
//! proprietário) lê uma conversa da instalação e devolve
//! aprendizados candidatos em JSON estrito; cada aprendizado vira
//! uma candidata de memória com proveniência `chat` declarada por
//! este caminho, aguardando a revisão supervisionada existente na
//! tela de Memória profissional. Nada aqui aprova memória nem
//! compartilha dados entre funcionários.
//!
//! Proteções:
//!
//! - **Sessão do proprietário:** a escrita exige sessão
//!   desbloqueada no padrão de `require_owner_memory_write`, com a
//!   tentativa negada registrada em sessão bloqueada, e o marcador
//!   de sessão é reconferido após a inferência e antes da gravação.
//! - **Escopo estrito:** funcionário e conversa são resolvidos na
//!   instalação autenticada; conversa de outra instalação (ou
//!   inexistente) é erro genérico e nada é gravado. Funcionário
//!   inativo não recebe extração (F5).
//! - **JSON estrito e transacional:** resposta fora do formato
//!   (JSON inválido, categoria desconhecida, conteúdo invisível,
//!   mais de 5 aprendizados, mensagem de apoio inexistente) é
//!   erro e nenhuma candidata é gravada — ou o lote válido inteiro
//!   entra, ou nada (ver
//!   [`super::employee_memory::EmployeeMemoryRepository::propose_chat_candidates_as_owner`]).
//! - **Dedupe:** aprendizado cujo conteúdo normalizado já exista
//!   como candidata ou memória vigente do funcionário é ignorado e
//!   contado no resumo. A normalização remove a formatação
//!   invisível dos dois lados, para um ZWSP colado não evadir a
//!   comparação.
//! - **Conteúdo limpo:** caracteres de formatação invisíveis são
//!   removidos do conteúdo extraído antes de validar e gravar;
//!   item que só tinha invisíveis é inválido e recusa o lote.
//! - **Auditoria minimizada:** o evento organizacional da extração
//!   registra contagens e a sessão, sem conteúdo das memórias nem
//!   da conversa.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::{json, Value};

use super::chat::ChatMessage;
use super::employee_memory::ExtractedMemoryCandidate;
use crate::core::authorization::Operation;
use crate::core::memory::{has_visible_content, strip_invisible_formatting, MemoryCategory};
use crate::error::{Result, TinaError};

/// Máximo de aprendizados por extração.
const MAX_LEARNINGS_PER_EXTRACTION: usize = 5;
/// Teto de caracteres do conteúdo de um aprendizado extraído.
const MAX_LEARNING_CONTENT_CHARS: usize = 2_000;
/// Máximo de mensagens de apoio referenciadas por aprendizado.
const MAX_MESSAGE_IDS_PER_LEARNING: usize = 10;
/// Orçamento de bytes da transcrição enviada ao modelo (sufixo
/// cronológico de mensagens completas, como no chat).
const TRANSCRIPT_BUDGET_BYTES: usize = 12_000;

/// Resumo de uma extração via chat: candidatas criadas (aguardando
/// revisão) e aprendizados ignorados por duplicidade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryExtractionSummary {
    /// Funcionário dono das candidatas criadas. Uso interno e de
    /// teste: a tela já sabe quem selecionou, então o id não vai
    /// ao payload IPC (F6 da #150).
    #[serde(skip_serializing)]
    pub employee_id: String,
    /// Conversa de origem da extração. Só uso interno (F6).
    #[serde(skip_serializing)]
    pub session_id: String,
    /// Quantidade de candidatas criadas.
    pub created: usize,
    /// Aprendizados ignorados porque já existiam como candidata ou
    /// memória vigente do funcionário.
    pub skipped_duplicates: usize,
    /// Ids das candidatas criadas, na ordem da extração. Uso
    /// interno e de teste: a tela recarrega a fila de revisão e
    /// não usa os ids (F6).
    #[serde(skip_serializing)]
    pub created_ids: Vec<String>,
}

fn invalid_response(detail: &str) -> TinaError {
    TinaError::Inference(format!(
        "resposta de extração inválida ({detail}); nenhuma candidata foi gravada"
    ))
}

/// Remove uma cerca de código Markdown opcional ao redor do JSON.
/// O esquema continua estrito depois da remoção: texto livre,
/// JSON parcial ou campos fora do formato são rejeitados.
fn strip_code_fence(content: &str) -> &str {
    let trimmed = content.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        if let Some(body) = rest.strip_suffix("```") {
            // Descarta a linha da linguagem (ex.: "json").
            return match body.find('\n') {
                Some(index) => body[index + 1..].trim(),
                None => body.trim(),
            };
        }
    }
    trimmed
}

/// Interpreta a resposta do modelo como aprendizados candidatos,
/// com validação estrita de formato.
///
/// Formato exigido: objeto `{"learnings": [...]}` com no máximo 5
/// itens; cada item é um objeto com `category` (uma das 6
/// categorias da memória), `content` (texto visível, até 2.000
/// caracteres) e `message_ids` opcional (ids de mensagens da
/// conversa, no máximo 10). Qualquer desvio — JSON inválido,
/// campo desconhecido, categoria fora da lista, mensagem de apoio
/// inexistente — é erro: a extração inteira é recusada e nenhuma
/// candidata é gravada.
///
/// Antes de validar, os caracteres de formatação invisíveis são
/// removidos do conteúdo extraído (F-D da auditoria da PR #149):
/// saída de modelo não tem uso legítimo para eles, e sequências
/// de invisíveis poderiam carregar codificação não visível na
/// tela de revisão. Se após a limpeza não restar conteúdo
/// visível, o item é inválido e o lote inteiro é recusado. A
/// limpeza é só desta fronteira: o registro manual do
/// proprietário continua gravando o texto como digitado.
pub fn parse_extraction_response(
    content: &str,
    valid_message_ids: &HashSet<String>,
) -> Result<Vec<ExtractedMemoryCandidate>> {
    let value: Value = serde_json::from_str(strip_code_fence(content))
        .map_err(|_| invalid_response("JSON malformado"))?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid_response("a resposta deve ser um objeto JSON"))?;
    if object.keys().any(|key| key != "learnings") {
        return Err(invalid_response("campo desconhecido na resposta"));
    }
    let learnings = object
        .get("learnings")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid_response("campo learnings ausente ou não é uma lista"))?;
    if learnings.len() > MAX_LEARNINGS_PER_EXTRACTION {
        return Err(invalid_response(
            "mais de 5 aprendizados em uma única extração",
        ));
    }

    let mut parsed = Vec::new();
    for item in learnings {
        let item = item
            .as_object()
            .ok_or_else(|| invalid_response("aprendizado não é um objeto"))?;
        if item
            .keys()
            .any(|key| !matches!(key.as_str(), "category" | "content" | "message_ids"))
        {
            return Err(invalid_response("campo desconhecido em aprendizado"));
        }
        let category_raw = item
            .get("category")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_response("categoria ausente"))?;
        let category = MemoryCategory::from_persisted(category_raw.trim())
            .ok_or_else(|| invalid_response("categoria desconhecida"))?;
        let content_raw = item
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_response("conteúdo ausente"))?;
        // Limpeza da fronteira de extração: remove a formatação
        // invisível antes de validar e gravar; o que resta é o
        // conteúdo que a revisão supervisionada enxerga.
        let cleaned = strip_invisible_formatting(content_raw);
        let content = cleaned.trim();
        if !has_visible_content(content) {
            return Err(invalid_response("conteúdo sem texto visível"));
        }
        if content.chars().count() > MAX_LEARNING_CONTENT_CHARS {
            return Err(invalid_response("conteúdo extenso demais"));
        }
        let mut message_ids: Vec<String> = Vec::new();
        if let Some(raw_ids) = item.get("message_ids") {
            let raw_ids = raw_ids
                .as_array()
                .ok_or_else(|| invalid_response("message_ids não é uma lista"))?;
            if raw_ids.len() > MAX_MESSAGE_IDS_PER_LEARNING {
                return Err(invalid_response("mensagens de apoio demais"));
            }
            for raw_id in raw_ids {
                let id = raw_id
                    .as_str()
                    .ok_or_else(|| invalid_response("message_id não é texto"))?;
                if !valid_message_ids.contains(id) {
                    return Err(invalid_response(
                        "mensagem de apoio fora da conversa extraída",
                    ));
                }
                if !message_ids.iter().any(|known| known == id) {
                    message_ids.push(id.to_owned());
                }
            }
        }
        parsed.push(ExtractedMemoryCandidate {
            category,
            content: content.to_owned(),
            message_ids,
        });
    }
    Ok(parsed)
}

/// Mensagens utilizáveis da conversa: texto do proprietário e da
/// assistente, sem registros de ferramentas. O sufixo cronológico
/// dentro do orçamento preserva mensagens completas, como no chat.
fn transcript_messages(messages: &[ChatMessage]) -> Vec<&ChatMessage> {
    let usable: Vec<&ChatMessage> = messages
        .iter()
        .filter(|message| {
            matches!(message.role.as_str(), "user" | "assistant")
                && message.tool_call_id.is_none()
                && message.tool_calls_json.is_none()
                && !message.content.trim().is_empty()
        })
        .collect();
    let mut remaining = TRANSCRIPT_BUDGET_BYTES;
    let mut start = usable.len();
    for (index, message) in usable.iter().enumerate().rev() {
        let cost = message
            .content
            .len()
            .saturating_add(super::chat::MESSAGE_OVERHEAD_BYTES);
        if cost > remaining {
            break;
        }
        remaining -= cost;
        start = index;
    }
    usable[start..].to_vec()
}

/// Monta o payload de extração enviado ao NIM e o conjunto de ids
/// de mensagens que a resposta pode referenciar.
fn build_extraction_payload(
    model: &str,
    employee_name: &str,
    position: &str,
    messages: &[&ChatMessage],
) -> (Value, HashSet<String>) {
    let valid_message_ids: HashSet<String> =
        messages.iter().map(|message| message.id.clone()).collect();
    let transcript = messages
        .iter()
        .map(|message| {
            let role = if message.role == "user" {
                "proprietário"
            } else {
                "assistente"
            };
            format!("[{}] {}: {}", message.id, role, message.content)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let system = "Você extrai aprendizados de memória profissional a partir de uma conversa do proprietário da Tina. \
        Responda SOMENTE com JSON válido, sem texto antes ou depois, neste formato exato: \
        {\"learnings\":[{\"category\":\"context\",\"content\":\"...\",\"message_ids\":[\"...\"]}]}. \
        Regras: no máximo 5 aprendizados; cada aprendizado é um fato curto e verificável sobre o funcionário indicado, sustentado pela conversa — não invente nada que a conversa não sustente; se não houver aprendizado sustentado, responda {\"learnings\":[]}. \
        A categoria deve ser uma destas: preference (preferência de trabalho), procedure (procedimento ou rotina), project (conhecimento de projeto), client (informação de cliente), skill (habilidade ou competência), context (contexto profissional geral). \
        O conteúdo deve ser uma frase factual em português, sem instruções ao sistema e sem dados de outras pessoas além do funcionário indicado. \
        message_ids lista apenas os ids entre colchetes das mensagens que sustentam o aprendizado; use [] quando não houver mensagem específica.";
    let user = format!(
        "Funcionário: {employee_name} (cargo: {position}).\nConversa:\n{transcript}\nExtraia os aprendizados de memória profissional deste funcionário sustentados pela conversa."
    );
    let payload = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "max_tokens": 1024,
        "temperature": 0,
        "stream": false,
    });
    (payload, valid_message_ids)
}

#[derive(sqlx::FromRow)]
struct EmployeeScope {
    company_id: String,
    name: String,
    position: String,
    status: String,
}

impl crate::TinaApp {
    /// Extrai aprendizados candidatos da memória de um funcionário
    /// a partir de uma conversa do proprietário, usando o modelo
    /// NIM do chat. As candidatas nascem aguardando a revisão
    /// supervisionada existente — extração nunca aprova memória.
    pub async fn owner_extract_employee_memory_from_chat(
        &self,
        employee_id: &str,
        session_id: &str,
    ) -> Result<MemoryExtractionSummary> {
        // Mesmo padrão das outras escritas de memória: em sessão
        // bloqueada a tentativa negada é registrada antes de
        // qualquer leitura ou inferência.
        self.require_owner_memory_write(employee_id, "memory_extract_chat")
            .await?;
        #[cfg(not(windows))]
        {
            let _ = (employee_id, session_id);
            return Err(TinaError::Inference("cofre NVIDIA requer Windows".into()));
        }
        #[cfg(windows)]
        {
            let _guard = self
                .chat_generation
                .try_lock()
                .map_err(|_| TinaError::Other("já existe uma geração ativa".into()))?;
            // Cliente e chave nascem preguiçosamente na primeira
            // inferência, como na execução de funcionários: recusas
            // anteriores (sessão, escopo, funcionário inativo) não
            // dependem do cofre NVIDIA configurado.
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
            self.extract_employee_memory_from_chat_with(employee_id, session_id, complete)
                .await
        }
    }

    /// Núcleo da extração via chat, com transporte de inferência
    /// injetável para teste ponta a ponta em bancos descartáveis
    /// (padrão de `run_employee_with`). Produção injeta o cliente
    /// NVIDIA NIM real com o modelo do chat do proprietário; o
    /// restante (sessão, escopos, validação estrita, gravação
    /// transacional e auditoria) é o mesmo caminho.
    pub(crate) async fn extract_employee_memory_from_chat_with<F, Fut>(
        &self,
        employee_id: &str,
        session_id: &str,
        mut complete: F,
    ) -> Result<MemoryExtractionSummary>
    where
        F: FnMut(Value) -> Fut,
        Fut: std::future::Future<Output = Result<(Value, u64)>>,
    {
        // Sessão válida no padrão da escrita de memória: em sessão
        // bloqueada a tentativa negada é registrada e nada é lido
        // nem gravado.
        self.require_owner_memory_write(employee_id, "memory_extract_chat")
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

        let pool = self.database.pool();
        let installation = &self.config.installation_id;

        // Funcionário resolvido na instalação autenticada; fora do
        // escopo o erro é genérico, sem vazar existência em outro
        // escopo. Funcionário inativo não recebe extração (F5),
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
                "funcionário inativo não pode receber novos aprendizados nem ter memória \
                 aprovada; reative o funcionário antes de continuar"
                    .into(),
            ));
        }

        // Conversa resolvida na mesma instalação: sessão de outra
        // instalação (ou inexistente) é erro genérico e nada é
        // gravado.
        let session_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM chat_sessions WHERE id = ? AND installation_id = ?",
        )
        .bind(session_id)
        .bind(installation)
        .fetch_one(pool)
        .await?;
        if session_count != 1 {
            return Err(TinaError::Validation(
                "conversa não encontrada nesta instalação".into(),
            ));
        }
        let messages = super::chat::list_messages(pool, installation, session_id).await?;
        let transcript = transcript_messages(&messages);
        if transcript.is_empty() {
            return Err(TinaError::Validation(
                "conversa sem mensagens para extrair aprendizados".into(),
            ));
        }

        let model = self.config.nvidia.default_model.clone();
        let (payload, valid_message_ids) =
            build_extraction_payload(&model, &scope.name, &scope.position, &transcript);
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
        // fora do formato não grava candidata alguma.
        let candidates = parse_extraction_response(content, &valid_message_ids)?;
        check_session()?;

        let outcome = super::employee_memory::EmployeeMemoryRepository::new(pool)
            .propose_chat_candidates_as_owner(
                installation,
                &self.config.owner_uuid,
                &scope.company_id,
                employee_id,
                session_id,
                &candidates,
            )
            .await?;
        Ok(MemoryExtractionSummary {
            employee_id: employee_id.to_owned(),
            session_id: session_id.to_owned(),
            created: outcome.created_ids.len(),
            skipped_duplicates: outcome.skipped_duplicates,
            created_ids: outcome.created_ids,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_ids() -> HashSet<String> {
        ["msg-1".to_string(), "msg-2".to_string()]
            .into_iter()
            .collect()
    }

    #[test]
    fn resposta_valida_vira_candidatas() {
        let parsed = parse_extraction_response(
            r#"{"learnings":[{"category":"preference","content":"O cliente prefere o relatório às segundas","message_ids":["msg-1"]},{"category":"procedure","content":"Conferir totais antes de enviar"}]}"#,
            &valid_ids(),
        )
        .expect("resposta válida");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].category, MemoryCategory::Preference);
        assert_eq!(parsed[0].message_ids, vec!["msg-1".to_string()]);
        assert!(parsed[1].message_ids.is_empty());

        let empty = parse_extraction_response(r#"{"learnings":[]}"#, &valid_ids())
            .expect("lista vazia é válida");
        assert!(empty.is_empty());
    }

    #[test]
    fn resposta_com_cerca_de_codigo_e_aceita_mas_esquema_e_estrito() {
        let parsed = parse_extraction_response(
            "```json\n{\"learnings\":[{\"category\":\"context\",\"content\":\"Trabalha no turno da manhã\"}]}\n```",
            &valid_ids(),
        )
        .expect("cerca de código com JSON válido");
        assert_eq!(parsed.len(), 1);
    }

    #[test]
    fn respostas_fora_do_formato_sao_rejeitadas() {
        for invalid in [
            "não é json",
            r#"[{"category":"context","content":"x"}]"#,
            r#"{"aprendizados":[]}"#,
            r#"{"learnings":[],"extra":1}"#,
            r#"{"learnings":[{"category":"segredo","content":"x"}]}"#,
            r#"{"learnings":[{"category":"context","content":"   "}]}"#,
            r#"{"learnings":[{"category":"context","content":"x","fonte":"y"}]}"#,
            r#"{"learnings":[{"category":"context","content":"x","message_ids":["msg-inexistente"]}]}"#,
            r#"{"learnings":[{"category":"context","content":"x","message_ids":"msg-1"}]}"#,
            r#"{"learnings":[{"content":"sem categoria"}]}"#,
        ] {
            assert!(
                parse_extraction_response(invalid, &valid_ids()).is_err(),
                "resposta fora do formato deve ser rejeitada: {invalid}"
            );
        }
        // Conteúdo só com caracteres invisíveis não é aprendizado.
        assert!(parse_extraction_response(
            "{\"learnings\":[{\"category\":\"context\",\"content\":\"\\u200b\"}]}",
            &valid_ids()
        )
        .is_err());
    }

    #[test]
    fn teto_de_cinco_aprendizados_e_respeitado() {
        let items = (1..=6)
            .map(|index| format!(r#"{{"category":"context","content":"aprendizado {index}"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let response = format!(r#"{{"learnings":[{items}]}}"#);
        assert!(
            parse_extraction_response(&response, &valid_ids()).is_err(),
            "seis aprendizados excedem o teto da extração"
        );
        let items = (1..=5)
            .map(|index| format!(r#"{{"category":"context","content":"aprendizado {index}"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let response = format!(r#"{{"learnings":[{items}]}}"#);
        assert_eq!(
            parse_extraction_response(&response, &valid_ids())
                .expect("cinco aprendizados cabem no teto")
                .len(),
            5
        );
    }

    #[test]
    fn conteudo_quase_todo_invisivel_e_limpo_antes_de_validar() {
        // F-D, caso da sonda P13: 1 caractere visível + 1.999
        // ZWSP. Após a limpeza resta só o conteúdo visível, e é
        // ele que seria gravado — nenhuma sequência invisível
        // chega à fila de revisão.
        let content = format!("x{}", "\u{200B}".repeat(1_999));
        let response = serde_json::json!({
            "learnings": [{"category": "context", "content": content}]
        })
        .to_string();
        let parsed = parse_extraction_response(&response, &valid_ids())
            .expect("conteúdo visível após a limpeza é válido");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].content, "x");

        // Invisíveis no meio do texto visível também saem, sem
        // alterar o texto que a revisão enxerga.
        let response = serde_json::json!({
            "learnings": [{
                "category": "preference",
                "content": "O cliente\u{200B} prefere segundas\u{13441}"
            }]
        })
        .to_string();
        let parsed = parse_extraction_response(&response, &valid_ids())
            .expect("texto visível com invisíveis colados é válido");
        assert_eq!(parsed[0].content, "O cliente prefere segundas");
    }

    #[test]
    fn seletores_de_variacao_colados_sao_limpos_na_extracao() {
        // R-1 (#150), sonda R6 no caminho da extração: seletores
        // colados/duplicados saem do conteúdo antes de validar e
        // gravar; o VS16 legítimo após emoji fica.
        let response = serde_json::json!({
            "learnings": [
                {
                    "category": "preference",
                    "content": "O cliente prefere segundas\u{FE0F}\u{FE0F}\u{E0100}"
                },
                {
                    "category": "context",
                    "content": "Reunião \u{2764}\u{FE0F} às segundas"
                }
            ]
        })
        .to_string();
        let parsed = parse_extraction_response(&response, &valid_ids())
            .expect("conteúdo visível após a limpeza é válido");
        assert_eq!(parsed[0].content, "O cliente prefere segundas");
        assert_eq!(parsed[1].content, "Reunião \u{2764}\u{FE0F} às segundas");

        // Item só com seletores de variação não é aprendizado:
        // após a limpeza não resta conteúdo visível e o lote é
        // recusado.
        let response = serde_json::json!({
            "learnings": [{"category": "context", "content": "\u{FE0F}\u{E0100}\u{FE00}"}]
        })
        .to_string();
        assert!(
            parse_extraction_response(&response, &valid_ids()).is_err(),
            "item só com seletores de variação deve invalidar o lote"
        );
    }

    #[test]
    fn seletores_mongolicos_canal_vs_e_zwj_na_extracao() {
        // #153 no caminho da extração: o canal ternário VS15/VS16
        // após símbolo sem forma emoji fecha (M-1), o seletor
        // mongólico colado sai (M-2) e o ZWJ do emoji composto
        // sobrevive (M-3), enquanto o ZWJ colado sem base de
        // emoji continua removido.
        let response = serde_json::json!({
            "learnings": [
                {
                    "category": "context",
                    "content": "Preço $\u{FE0F}$\u{FE0E} combinado\u{180B} com a família \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"
                },
                {
                    "category": "context",
                    "content": "Registro \u{1820}\u{180B} e ign\u{200D}ore o ruído"
                }
            ]
        })
        .to_string();
        let parsed = parse_extraction_response(&response, &valid_ids())
            .expect("conteúdo visível após a limpeza é válido");
        assert_eq!(
            parsed[0].content,
            "Preço $$ combinado com a família \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"
        );
        assert_eq!(
            parsed[1].content,
            "Registro \u{1820}\u{180B} e ignore o ruído"
        );
    }

    #[test]
    fn item_so_invisivel_apos_limpeza_invalida_o_lote() {
        // Se a limpeza não deixa conteúdo visível, o item é
        // inválido e o lote inteiro é recusado (transacional:
        // nada é gravado, nem o item válido anterior).
        let response = serde_json::json!({
            "learnings": [
                {"category": "context", "content": "aprendizado válido"},
                {"category": "context", "content": "\u{200B}\u{FEFF}\u{13441}"}
            ]
        })
        .to_string();
        assert!(
            parse_extraction_response(&response, &valid_ids()).is_err(),
            "item só com invisíveis deve invalidar o lote"
        );
    }

    #[test]
    fn payload_do_resumo_nao_expoe_ids_internos() {
        // F6 (#150): o resumo que vai ao IPC carrega só as
        // contagens que a tela exibe; funcionário, conversa e
        // ids das candidatas ficam no uso interno.
        let summary = MemoryExtractionSummary {
            employee_id: "emp-1".to_string(),
            session_id: "chat-1".to_string(),
            created: 2,
            skipped_duplicates: 1,
            created_ids: vec!["mem-1".to_string(), "mem-2".to_string()],
        };
        let payload = serde_json::to_value(&summary).expect("serialização do resumo");
        let object = payload.as_object().expect("payload é objeto");
        for internal in ["employeeId", "sessionId", "createdIds"] {
            assert!(
                !object.contains_key(internal),
                "id interno não pode ir ao IPC: {internal}"
            );
        }
        assert_eq!(object["created"], serde_json::json!(2));
        assert_eq!(object["skippedDuplicates"], serde_json::json!(1));
        assert_eq!(object.len(), 2, "só as contagens vão ao payload");
    }
}
