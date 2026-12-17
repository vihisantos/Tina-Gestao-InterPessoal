//! Validação pura da camada de uso das avaliações profissionais
//! (issue #60, migration 030).
//!
//! As funções deste módulo convertem os valores textuais recebidos da
//! camada de uso (IPC/UI) em entradas validadas e aparadas, sem
//! depender de Tauri: resultados, vereditos e tipos de evidência
//! desconhecidos, datas fora do formato ISO ou inexistentes no
//! calendário e textos sem conteúdo visível (vazios, só com espaços
//! ou só com caracteres invisíveis) são rejeitados com mensagens
//! claras em pt-BR. A validação de escopo, estado e lastro continua
//! no repositório (`src/infra/performance.rs`).
//!
//! **Proveniência não forjável:** nenhum pedido desta camada carrega
//! tipo ou identidade do avaliador. O caminho do proprietário grava
//! sempre `ReviewerType::Owner` com o `owner_uuid` da configuração.
//! Rascunhos da Tina Central têm caminho próprio supervisionado
//! (fontes vivas + NVIDIA NIM, em `src/infra/performance_draft.rs`),
//! com ator e referências reais — nunca declarados pela UI.
//! Rascunhos de superior direto virão com a supervisão.

use crate::core::memory::{has_visible_content, is_visible_base_char};
use crate::infra::{
    CriterionVerdict, EvidenceKind, PerformanceReview, ReviewCriterion, ReviewEvidence,
    ReviewOutcome,
};

/// Detalhe completo de uma avaliação para a camada de uso: a
/// avaliação com seus critérios estruturados e evidências
/// referenciadas.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceReviewDetail {
    /// Avaliação (rascunho, vigente ou substituída).
    pub review: PerformanceReview,
    /// Critérios estruturados da avaliação.
    pub criteria: Vec<ReviewCriterion>,
    /// Evidências referenciadas da avaliação.
    pub evidence: Vec<ReviewEvidence>,
}

/// Rascunho de avaliação validado a partir dos valores textuais do
/// IPC. Valores devolvidos aparados; datas no formato `AAAA-MM-DD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedReviewDraft {
    /// Início do período avaliado (`AAAA-MM-DD`).
    pub period_start: String,
    /// Fim do período avaliado (`AAAA-MM-DD`, não anterior ao início).
    pub period_end: String,
    /// Resultado profissional do período.
    pub outcome: ReviewOutcome,
    /// Síntese contextualizada, com conteúdo visível.
    pub summary: String,
}

/// Critério estruturado validado a partir dos valores textuais do IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCriterion {
    /// Chave estável do critério (sem espaços nem caracteres
    /// invisíveis).
    pub criterion_key: String,
    /// Veredito do critério.
    pub verdict: CriterionVerdict,
    /// Justificativa do veredito, com conteúdo visível.
    pub justification: String,
}

/// Evidência referenciada validada a partir dos valores textuais do
/// IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedEvidence {
    /// Tipo da fonte referenciada.
    pub evidence_kind: EvidenceKind,
    /// Referência (ID) do registro na fonte, com conteúdo visível.
    pub evidence_ref: String,
    /// Descrição do que a evidência comprova, com conteúdo visível.
    pub description: String,
    /// Data do fato evidenciado (`AAAA-MM-DD` ou datetime ISO com
    /// `T`), quando informada.
    pub occurred_at: Option<String>,
}

/// Valida uma data ISO no formato `AAAA-MM-DD` com data real de
/// calendário e devolve o valor aparado.
///
/// Rejeita textos livres ("ontem"), datas inexistentes
/// ("2026-13-40", "2026-02-30") e datetimes com hora: período de
/// avaliação é sempre uma data simples.
pub fn validate_iso_date(value: &str) -> Result<&str, String> {
    let value = value.trim();
    if !is_real_iso_date(value) {
        return Err(
            "Informe uma data válida no formato AAAA-MM-DD (por exemplo, 2026-11-30).".to_string(),
        );
    }
    Ok(value)
}

/// Valida uma data ISO simples (`AAAA-MM-DD`) ou um datetime ISO com
/// `T` (`AAAA-MM-DDTHH:MM[:SS[.fração]][Z|±HH:MM]`) e devolve o
/// valor aparado.
pub fn validate_iso_date_or_datetime(value: &str) -> Result<&str, String> {
    let value = value.trim();
    if is_real_iso_date(value) || is_real_iso_datetime(value) {
        return Ok(value);
    }
    Err("Informe uma data válida no formato AAAA-MM-DD (por exemplo, 2026-11-30).".to_string())
}

/// `true` se o valor é exatamente `AAAA-MM-DD` com data real de
/// calendário (mês 1–12, dia válido para o mês, anos bissextos
/// incluídos).
fn is_real_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> { value[range].parse().ok() };
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= days_in_month
}

/// `true` se o valor é um datetime ISO com `T`: data real, hora
/// `HH:MM` válida, segundos/fração opcionais e fuso opcional (`Z` ou
/// `±HH:MM`).
fn is_real_iso_datetime(value: &str) -> bool {
    let Some((date, time)) = value.split_once('T') else {
        return false;
    };
    if !is_real_iso_date(date) {
        return false;
    }
    let time = time.strip_suffix('Z').unwrap_or(time);
    // Fuso explícito ±HH:MM no fim (o sinal não pode ser o da data,
    // já separada pelo `T`).
    let time = match time.rfind(['+', '-']) {
        Some(index) if index > 0 => {
            let offset = &time[index + 1..];
            let offset_ok = offset.len() == 5
                && offset.as_bytes()[2] == b':'
                && offset[..2].parse::<u32>().is_ok_and(|hours| hours <= 23)
                && offset[3..]
                    .parse::<u32>()
                    .is_ok_and(|minutes| minutes <= 59);
            if !offset_ok {
                return false;
            }
            &time[..index]
        }
        _ => time,
    };
    let (time, fraction_ok) = match time.split_once('.') {
        Some((before, fraction)) => (
            before,
            !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit()),
        ),
        None => (time, true),
    };
    if !fraction_ok {
        return false;
    }
    let parts: Vec<&str> = time.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return false;
    }
    let valid_part = |part: &str, max: u32| -> bool {
        part.len() == 2
            && part.bytes().all(|byte| byte.is_ascii_digit())
            && part.parse::<u32>().is_ok_and(|number| number <= max)
    };
    valid_part(parts[0], 23)
        && valid_part(parts[1], 59)
        && (parts.len() == 2 || valid_part(parts[2], 59))
}

/// Valida a chave estável de um critério e devolve o valor aparado.
///
/// A chave é um identificador estável (ex.: `qualidade_entrega`):
/// precisa ter conteúdo visível e não pode conter espaços, quebras,
/// controles nem caracteres invisíveis — nem nas bordas (aparadas)
/// nem no meio. Marcas combinantes só valem sobre um caractere-base
/// (ex.: "ação" decomposto continua aceito; uma marca solta, não).
pub fn validate_criterion_key(key: &str) -> Result<&str, String> {
    validate_stable_identifier(
        key,
        "Informe a chave do critério.",
        "A chave do critério deve ser um identificador estável, sem espaços nem caracteres invisíveis (por exemplo, qualidade_entrega).",
    )
}

/// Valida a identidade de um avaliador (`reviewer_id` /
/// `owner_reviewer_id`) com o mesmo padrão da chave de critério: um
/// identificador estável, sem whitespace nem caracteres invisíveis
/// internos. Um identificador só com caracteres invisíveis não é
/// identidade (M2 da auditoria da PR #142) — antes, o repositório
/// rejeitava apenas o vazio após o corte.
pub fn validate_reviewer_id(reviewer_id: &str) -> Result<&str, String> {
    validate_stable_identifier(
        reviewer_id,
        "Informe a identidade do avaliador.",
        "A identidade do avaliador deve ser um identificador estável, sem espaços nem caracteres invisíveis.",
    )
}

/// Identificador estável: aparado, com ao menos um caractere base
/// visível e nenhum whitespace, formatação invisível ou controle no
/// meio. Marcas combinantes só são aceitas após uma base (acentos
/// legítimos). É a regra compartilhada da chave de critério e da
/// identidade do avaliador.
fn validate_stable_identifier<'a>(
    value: &'a str,
    empty_message: &str,
    invalid_message: &str,
) -> Result<&'a str, String> {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

    let value = value.trim();
    let mut has_base = false;
    for character in value.chars() {
        // Mesma classificação de caractere-base de
        // `has_visible_content` (inclui as exceções desenhadas como
        // branco, como U+13441/U+13442): reutilizada, não duplicada,
        // para as duas regras nunca divergirem.
        let is_base = is_visible_base_char(character);
        if is_base {
            has_base = true;
            continue;
        }
        if has_base && character.general_category_group() == GeneralCategoryGroup::Mark {
            continue;
        }
        return Err(invalid_message.to_string());
    }
    if !has_base {
        return Err(empty_message.to_string());
    }
    Ok(value)
}

/// Valida o motivo obrigatório de uma supersessão (correção de uma
/// avaliação concluída) e devolve o valor aparado.
///
/// Motivo sem conteúdo visível (vazio, só com espaços ou só com
/// caracteres invisíveis) é rejeitado.
pub fn validate_supersession_reason(reason: &str) -> Result<&str, String> {
    let reason = reason.trim();
    if !has_visible_content(reason) {
        return Err(
            "Informe o motivo da correção: por que a nova versão substitui a avaliação atual?"
                .to_string(),
        );
    }
    Ok(reason)
}

/// Converte os valores textuais do IPC em um rascunho de avaliação
/// validado.
///
/// Função pura e testável sem Tauri: resultado desconhecido, datas
/// inválidas, período invertido e síntese sem conteúdo visível são
/// rejeitados com mensagem clara em pt-BR. O pedido não carrega
/// avaliador: a proveniência é gravada pelo caminho do proprietário.
pub fn review_draft_from_persisted(
    period_start: &str,
    period_end: &str,
    outcome: &str,
    summary: &str,
) -> Result<ValidatedReviewDraft, String> {
    let outcome = ReviewOutcome::from_str(outcome.trim()).map_err(|_| {
        "Resultado de avaliação desconhecido. Use sucesso, falha, retrabalho, recusa legítima ou misto."
            .to_string()
    })?;
    let period_start = validate_iso_date(period_start).map_err(|_| {
        "Informe a data inicial do período avaliado no formato AAAA-MM-DD.".to_string()
    })?;
    let period_end = validate_iso_date(period_end).map_err(|_| {
        "Informe a data final do período avaliado no formato AAAA-MM-DD.".to_string()
    })?;
    if period_end < period_start {
        return Err(
            "O período avaliado termina antes de começar. Confira as datas inicial e final."
                .to_string(),
        );
    }
    if !has_visible_content(summary) {
        return Err(
            "A síntese da avaliação não pode ficar vazia nem conter apenas caracteres invisíveis."
                .to_string(),
        );
    }
    Ok(ValidatedReviewDraft {
        period_start: period_start.to_string(),
        period_end: period_end.to_string(),
        outcome,
        summary: summary.trim().to_string(),
    })
}

/// Converte os valores textuais do IPC em um critério estruturado
/// validado.
///
/// Veredito desconhecido, chave instável (com espaços ou caracteres
/// invisíveis) e justificativa sem conteúdo visível são rejeitados.
pub fn criterion_from_persisted(
    criterion_key: &str,
    verdict: &str,
    justification: &str,
) -> Result<ValidatedCriterion, String> {
    let verdict = CriterionVerdict::from_str(verdict.trim()).map_err(|_| {
        "Veredito de critério desconhecido. Use atendido, parcialmente atendido, não atendido ou não se aplica."
            .to_string()
    })?;
    let criterion_key = validate_criterion_key(criterion_key)?;
    if !has_visible_content(justification) {
        return Err(
            "A justificativa do critério não pode ficar vazia nem conter apenas caracteres invisíveis."
                .to_string(),
        );
    }
    Ok(ValidatedCriterion {
        criterion_key: criterion_key.to_string(),
        verdict,
        justification: justification.trim().to_string(),
    })
}

/// Converte os valores textuais do IPC em uma evidência referenciada
/// validada.
///
/// Tipo de evidência desconhecido, referência ou descrição sem
/// conteúdo visível e data do fato inválida são rejeitados. Data
/// vazia ou só com caracteres invisíveis vira `None`.
pub fn evidence_from_persisted(
    evidence_kind: &str,
    evidence_ref: &str,
    description: &str,
    occurred_at: Option<&str>,
) -> Result<ValidatedEvidence, String> {
    let evidence_kind = EvidenceKind::from_str(evidence_kind.trim()).map_err(|_| {
        "Tipo de evidência desconhecido. Use tarefa, delegação, evento, registro do prontuário, conversa ou outra fonte."
            .to_string()
    })?;
    if !has_visible_content(evidence_ref) {
        return Err(
            "Informe a referência da evidência (o identificador do registro na fonte).".to_string(),
        );
    }
    if !has_visible_content(description) {
        return Err(
            "A descrição da evidência não pode ficar vazia nem conter apenas caracteres invisíveis."
                .to_string(),
        );
    }
    let occurred_at = match occurred_at
        .map(str::trim)
        .filter(|text| has_visible_content(text))
    {
        Some(value) => Some(
            validate_iso_date_or_datetime(value)
                .map_err(|_| {
                    "Informe a data do fato evidenciado no formato AAAA-MM-DD.".to_string()
                })?
                .to_string(),
        ),
        None => None,
    };
    Ok(ValidatedEvidence {
        evidence_kind,
        evidence_ref: evidence_ref.trim().to_string(),
        description: description.trim().to_string(),
        occurred_at,
    })
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn review_draft_accepts_known_values_and_trims() {
        let draft = review_draft_from_persisted(
            " 2026-11-01 ",
            "2026-11-30",
            " legitimate_refusal ",
            "  Recusa aderente ao escopo aprovado.  ",
        )
        .expect("valores conhecidos devem ser aceitos");
        assert_eq!(draft.period_start, "2026-11-01");
        assert_eq!(draft.period_end, "2026-11-30");
        assert_eq!(draft.outcome, ReviewOutcome::LegitimateRefusal);
        assert_eq!(draft.summary, "Recusa aderente ao escopo aprovado.");
    }

    #[test]
    fn review_draft_rejects_unknown_outcome() {
        let error =
            review_draft_from_persisted("2026-11-01", "2026-11-30", "nota_10", "Síntese válida.")
                .expect_err("resultado desconhecido deve ser rejeitado");
        assert!(error.contains("Resultado de avaliação desconhecido"));
    }

    #[test]
    fn review_draft_rejects_invalid_period_dates() {
        for invalid in [
            "ontem",
            "2026-13-40",
            "2026-02-30",
            "2026-11-01T08:00:00",
            "01/11/2026",
            "2026-1-01",
            "",
        ] {
            assert!(
                review_draft_from_persisted(invalid, "2026-11-30", "success", "Síntese.").is_err(),
                "data inicial inválida deve ser rejeitada: {invalid:?}"
            );
            assert!(
                review_draft_from_persisted("2026-11-01", invalid, "success", "Síntese.").is_err(),
                "data final inválida deve ser rejeitada: {invalid:?}"
            );
        }
        // Período invertido e bissexto real.
        assert!(
            review_draft_from_persisted("2026-11-30", "2026-11-01", "success", "Síntese.").is_err()
        );
        assert!(
            review_draft_from_persisted("2024-02-29", "2024-02-29", "success", "Síntese.").is_ok()
        );
        assert!(
            review_draft_from_persisted("2026-02-29", "2026-03-01", "success", "Síntese.").is_err()
        );
    }

    #[test]
    fn review_draft_rejects_invisible_summary() {
        for invisible in [
            "",
            "   ",
            "\u{200B}\u{200B}",
            "\u{FEFF}",
            "\u{061C}",
            "\u{2800}",
        ] {
            assert!(
                review_draft_from_persisted("2026-11-01", "2026-11-30", "success", invisible)
                    .is_err(),
                "síntese só invisível deve ser rejeitada: {invisible:?}"
            );
        }
    }

    #[test]
    fn criterion_accepts_stable_key_and_trims() {
        let criterion = criterion_from_persisted(
            " qualidade_entrega ",
            " partially_met ",
            " Entrega parcial conferida na evidência. ",
        )
        .expect("critério válido");
        assert_eq!(criterion.criterion_key, "qualidade_entrega");
        assert_eq!(criterion.verdict, CriterionVerdict::PartiallyMet);
        assert_eq!(
            criterion.justification,
            "Entrega parcial conferida na evidência."
        );
    }

    #[test]
    fn criterion_rejects_unknown_verdict_and_invisible_justification() {
        let error = criterion_from_persisted("prazo", "mais_ou_menos", "Justificativa.")
            .expect_err("veredito desconhecido deve ser rejeitado");
        assert!(error.contains("Veredito de critério desconhecido"));
        assert!(criterion_from_persisted("prazo", "met", "\u{200D}\u{2060}").is_err());
        assert!(criterion_from_persisted("prazo", "met", "   ").is_err());
    }

    #[test]
    fn criterion_key_rejects_internal_whitespace_and_invisible_chars() {
        for invalid in [
            "qualidade entrega",
            "qualidade\tentrega",
            "qualidade\u{00A0}entrega",
            "qualidade\u{200B}entrega",
            "qualidade\nentrega",
            "\u{0301}prazo",
            "\u{200B}",
            "  ",
            "",
        ] {
            assert!(
                criterion_from_persisted(invalid, "met", "Justificativa.").is_err(),
                "chave instável deve ser rejeitada: {invalid:?}"
            );
        }
        // Chaves estáveis legítimas continuam aceitas, inclusive com
        // acento decomposto sobre uma base.
        for valid in [
            "qualidade_entrega",
            "prazo",
            "aderencia-escopo",
            "ac\u{0301}a\u{0303}o",
        ] {
            assert!(
                criterion_from_persisted(valid, "met", "Justificativa.").is_ok(),
                "chave estável deve ser aceita: {valid:?}"
            );
        }
    }

    #[test]
    fn evidence_accepts_known_values_and_normalizes_date() {
        let evidence = evidence_from_persisted(
            " prontuario_record ",
            " prontuario-42 ",
            " Registro do atendimento no período. ",
            Some(" 2026-11-15 "),
        )
        .expect("evidência válida");
        assert_eq!(evidence.evidence_kind, EvidenceKind::ProntuarioRecord);
        assert_eq!(evidence.evidence_ref, "prontuario-42");
        assert_eq!(evidence.occurred_at.as_deref(), Some("2026-11-15"));

        let without_date = evidence_from_persisted("task", "task-1", "Descrição.", Some("  "))
            .expect("data vazia vira None");
        assert_eq!(without_date.occurred_at, None);
        let invisible_date =
            evidence_from_persisted("task", "task-1", "Descrição.", Some("\u{FEFF}"))
                .expect("data só invisível vira None");
        assert_eq!(invisible_date.occurred_at, None);

        let with_datetime = evidence_from_persisted(
            "event",
            "event-1",
            "Descrição.",
            Some("2026-11-15T14:30:00-03:00"),
        )
        .expect("datetime ISO deve ser aceito");
        assert_eq!(
            with_datetime.occurred_at.as_deref(),
            Some("2026-11-15T14:30:00-03:00")
        );
    }

    #[test]
    fn evidence_rejects_unknown_kind_invisible_text_and_invalid_date() {
        let error = evidence_from_persisted("boato", "ref-1", "Descrição.", None)
            .expect_err("tipo desconhecido deve ser rejeitado");
        assert!(error.contains("Tipo de evidência desconhecido"));
        assert!(evidence_from_persisted("task", "\u{200B}", "Descrição.", None).is_err());
        assert!(evidence_from_persisted("task", "ref-1", "\u{061C}", None).is_err());
        for invalid in [
            "ontem",
            "2026-13-40",
            "2026-11-15T25:00",
            "2026-11-15 14:30",
        ] {
            assert!(
                evidence_from_persisted("task", "ref-1", "Descrição.", Some(invalid)).is_err(),
                "data inválida deve ser rejeitada: {invalid:?}"
            );
        }
    }

    #[test]
    fn supersession_reason_must_have_visible_content() {
        assert!(validate_supersession_reason("").is_err());
        assert!(validate_supersession_reason("   ").is_err());
        assert!(validate_supersession_reason("\u{200B}\u{FEFF}").is_err());
        assert_eq!(
            validate_supersession_reason("  evidência nova do escopo  ").expect("motivo válido"),
            "evidência nova do escopo"
        );
    }

    #[test]
    fn iso_date_validation_covers_calendar_edges() {
        assert!(validate_iso_date("2026-12-31").is_ok());
        assert!(validate_iso_date("2000-02-29").is_ok());
        assert!(validate_iso_date("1900-02-29").is_err());
        assert!(validate_iso_date("2026-04-31").is_err());
        assert!(validate_iso_date("2026-00-10").is_err());
        assert!(validate_iso_date("2026-01-00").is_err());
        assert!(validate_iso_date_or_datetime("2026-01-01T00:00Z").is_ok());
        assert!(validate_iso_date_or_datetime("2026-01-01T23:59:59.5+03:00").is_ok());
        assert!(validate_iso_date_or_datetime("2026-01-01T24:00").is_err());
        assert!(validate_iso_date_or_datetime("2026-01-01T12:60").is_err());
    }
}
