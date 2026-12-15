//! Validação pura da camada de uso do prontuário profissional
//! (issue #57, migrations 028 e 036).
//!
//! As funções deste módulo convertem os valores textuais recebidos da
//! camada de uso (IPC/UI) em entradas validadas e aparadas, sem
//! depender de Tauri: categorias e estados de evidência desconhecidos
//! e textos sem conteúdo visível (vazios, só com espaços ou só com
//! caracteres invisíveis) são rejeitados com mensagens claras em
//! pt-BR. A validação de escopo, origem e versionamento continua no
//! repositório (`src/infra/professional_records.rs`) e no banco.
//!
//! **Evidência × declaração:** um registro só pode ser validado como
//! evidência (`verified`) com a referência à comprovação; sem ela, o
//! registro é uma declaração (`claimed`) — a alegação nunca se
//! apresenta como comprovada. A mesma regra é imposta por CHECK na
//! migration 028.
//!
//! **Origem não forjável:** nenhum pedido desta camada carrega
//! empresa de origem, autor ou instante. A origem gravada é sempre a
//! empresa atual do funcionário resolvida pelo backend no momento do
//! registro (migration 036), e o autor é o contexto autenticado.

use crate::core::memory::has_visible_content;

/// Limite da descrição de um registro (bytes UTF-8).
const MAX_DESCRIPTION_BYTES: usize = 10_000;
/// Limite da referência à comprovação (bytes UTF-8).
const MAX_EVIDENCE_REF_BYTES: usize = 1_000;
/// Limite do motivo de transferência (bytes UTF-8).
const MAX_REASON_BYTES: usize = 2_000;

/// Categorias aceitas no prontuário (espelha o CHECK da migration
/// 028).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordCategory {
    /// Contratação.
    Hiring,
    /// Formação.
    Qualification,
    /// Capacitação/treinamento.
    Training,
    /// Especialidade.
    Specialty,
    /// Habilidade.
    Skill,
    /// Promoção.
    Promotion,
    /// Transferência.
    Transfer,
    /// Avaliação.
    Review,
    /// Desligamento.
    Termination,
}

impl RecordCategory {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Hiring => "hiring",
            Self::Qualification => "qualification",
            Self::Training => "training",
            Self::Specialty => "specialty",
            Self::Skill => "skill",
            Self::Promotion => "promotion",
            Self::Transfer => "transfer",
            Self::Review => "review",
            Self::Termination => "termination",
        }
    }

    /// Converte o valor persistido; `None` para categoria desconhecida.
    pub fn from_persisted(value: &str) -> Option<Self> {
        match value {
            "hiring" => Some(Self::Hiring),
            "qualification" => Some(Self::Qualification),
            "training" => Some(Self::Training),
            "specialty" => Some(Self::Specialty),
            "skill" => Some(Self::Skill),
            "promotion" => Some(Self::Promotion),
            "transfer" => Some(Self::Transfer),
            "review" => Some(Self::Review),
            "termination" => Some(Self::Termination),
            _ => None,
        }
    }
}

/// Estado de comprovação de um registro do prontuário.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceStatus {
    /// Declaração: alegação ainda não comprovada.
    Claimed,
    /// Evidência: fato com referência à comprovação.
    Verified,
}

impl EvidenceStatus {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Claimed => "claimed",
            Self::Verified => "verified",
        }
    }

    /// Converte o valor persistido; `None` para estado desconhecido.
    pub fn from_persisted(value: &str) -> Option<Self> {
        match value {
            "claimed" => Some(Self::Claimed),
            "verified" => Some(Self::Verified),
            _ => None,
        }
    }
}

/// Procedência da empresa de origem de um registro (migration 036).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginStatus {
    /// Origem registrada na criação do registro (pós-036).
    Recorded,
    /// Registro legado com origem comprovada no upgrade.
    LegacyProven,
    /// Registro legado sem origem comprovável (origem nula).
    LegacyUnproven,
}

impl OriginStatus {
    /// Valor persistido no banco.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::LegacyProven => "legacy_proven",
            Self::LegacyUnproven => "legacy_unproven",
        }
    }

    /// Converte o valor persistido; `None` para estado desconhecido.
    pub fn from_persisted(value: &str) -> Option<Self> {
        match value {
            "recorded" => Some(Self::Recorded),
            "legacy_proven" => Some(Self::LegacyProven),
            "legacy_unproven" => Some(Self::LegacyUnproven),
            _ => None,
        }
    }
}

/// Registro de prontuário validado a partir dos valores textuais do
/// IPC. Valores devolvidos aparados; evidência sempre com referência
/// à comprovação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedRecordDraft {
    /// Categoria do registro.
    pub category: RecordCategory,
    /// Descrição do fato profissional, com conteúdo visível.
    pub description: String,
    /// `claimed` (declaração) ou `verified` (evidência).
    pub evidence_status: EvidenceStatus,
    /// Referência à comprovação (obrigatória para evidências).
    pub evidence_ref: Option<String>,
    /// Versão anterior corrigida/comprovada, quando for correção.
    pub supersedes_id: Option<String>,
}

/// Valida e apara um texto obrigatório com conteúdo visível.
fn validate_visible_text(value: &str, label: &str, max_bytes: usize) -> Result<String, String> {
    if !has_visible_content(value) {
        return Err(format!(
            "{label} não pode ficar vazio nem conter apenas caracteres invisíveis."
        ));
    }
    let trimmed = value.trim();
    if trimmed.len() > max_bytes {
        return Err(format!("{label} excede o limite permitido."));
    }
    Ok(trimmed.to_string())
}

/// Converte os valores textuais do IPC em um [`ValidatedRecordDraft`].
///
/// Categoria e estado de evidência desconhecidos são rejeitados;
/// descrição e referência à comprovação precisam de conteúdo
/// visível; evidência (`verified`) sem referência à comprovação é
/// rejeitada — sem comprovação, o registro é uma declaração.
/// Referência e vínculo de correção sem conteúdo visível viram
/// ausentes. A validação de escopo (funcionário, empresa de origem e
/// versão anterior do mesmo funcionário) continua no repositório.
pub fn record_draft_from_persisted(
    category: &str,
    description: &str,
    evidence_status: &str,
    evidence_ref: Option<&str>,
    supersedes_id: Option<&str>,
) -> Result<ValidatedRecordDraft, String> {
    let category = RecordCategory::from_persisted(category.trim()).ok_or_else(|| {
        "Categoria de prontuário desconhecida. Use contratação, formação, capacitação, \
         especialidade, habilidade, promoção, transferência, avaliação ou desligamento."
            .to_string()
    })?;
    let evidence_status = EvidenceStatus::from_persisted(evidence_status.trim()).ok_or_else(|| {
        "Estado de comprovação desconhecido. Informe se o registro é uma declaração ou uma evidência."
            .to_string()
    })?;
    let description = validate_visible_text(
        description,
        "A descrição do registro",
        MAX_DESCRIPTION_BYTES,
    )?;
    let evidence_ref = match evidence_ref {
        Some(reference) if has_visible_content(reference) => Some(validate_visible_text(
            reference,
            "A referência à comprovação",
            MAX_EVIDENCE_REF_BYTES,
        )?),
        _ => None,
    };
    if evidence_status == EvidenceStatus::Verified && evidence_ref.is_none() {
        return Err(
            "Evidência exige a referência à comprovação (documento, certificado ou registro). \
             Sem comprovação, registre como declaração."
                .to_string(),
        );
    }
    let supersedes_id = supersedes_id
        .map(str::trim)
        .filter(|value| has_visible_content(value))
        .map(str::to_string);
    Ok(ValidatedRecordDraft {
        category,
        description,
        evidence_status,
        evidence_ref,
        supersedes_id,
    })
}

/// Valida o motivo de uma transferência entre empresas e devolve o
/// valor aparado. O motivo é obrigatório e fica registrado no
/// histórico da transferência e no registro do prontuário.
pub fn validate_transfer_reason(reason: &str) -> Result<String, String> {
    validate_visible_text(reason, "O motivo da transferência", MAX_REASON_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registro_valido_como_declaracao_e_evidencia() {
        let claimed = record_draft_from_persisted(
            "skill",
            "  Habilidade: planilhas  ",
            "claimed",
            None,
            None,
        )
        .expect("declaração válida");
        assert_eq!(claimed.category, RecordCategory::Skill);
        assert_eq!(claimed.description, "Habilidade: planilhas");
        assert_eq!(claimed.evidence_status, EvidenceStatus::Claimed);
        assert!(claimed.evidence_ref.is_none());

        let verified = record_draft_from_persisted(
            "qualification",
            "Formação em atendimento",
            "verified",
            Some(" certificado://formacao-2026 "),
            Some("registro-anterior"),
        )
        .expect("evidência válida");
        assert_eq!(verified.evidence_status, EvidenceStatus::Verified);
        assert_eq!(
            verified.evidence_ref.as_deref(),
            Some("certificado://formacao-2026")
        );
        assert_eq!(verified.supersedes_id.as_deref(), Some("registro-anterior"));
    }

    #[test]
    fn evidencia_sem_comprovacao_e_rejeitada() {
        let result = record_draft_from_persisted(
            "training",
            "Capacitação de integração",
            "verified",
            None,
            None,
        );
        assert!(result.is_err());
        let invisible_ref = record_draft_from_persisted(
            "training",
            "Capacitação de integração",
            "verified",
            Some(" \u{200B} "),
            None,
        );
        assert!(invisible_ref.is_err());
    }

    #[test]
    fn categoria_e_estado_desconhecidos_sao_rejeitados() {
        assert!(record_draft_from_persisted("bonus", "Texto", "claimed", None, None).is_err());
        assert!(record_draft_from_persisted("skill", "Texto", "aprovado", None, None).is_err());
        assert!(record_draft_from_persisted("skill", " \u{200B} ", "claimed", None, None).is_err());
    }

    #[test]
    fn motivo_de_transferencia_exige_conteudo_visivel() {
        assert_eq!(
            validate_transfer_reason("  Reorganização da equipe  ").expect("motivo válido"),
            "Reorganização da equipe"
        );
        assert!(validate_transfer_reason("   ").is_err());
        assert!(validate_transfer_reason("\u{200B}").is_err());
    }

    #[test]
    fn estados_de_origem_convertem_valores_persistidos() {
        assert_eq!(
            OriginStatus::from_persisted("recorded"),
            Some(OriginStatus::Recorded)
        );
        assert_eq!(
            OriginStatus::from_persisted("legacy_proven"),
            Some(OriginStatus::LegacyProven)
        );
        assert_eq!(
            OriginStatus::from_persisted("legacy_unproven"),
            Some(OriginStatus::LegacyUnproven)
        );
        assert_eq!(OriginStatus::from_persisted("atual"), None);
    }
}
