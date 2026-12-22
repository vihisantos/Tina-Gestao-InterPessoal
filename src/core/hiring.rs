//! Domínio puro da contratação por aprovação do proprietário
//! (issue #31, migration 040).
//!
//! A partir de um reporte de incapacidade escalado, a Tina monta um
//! candidato fictício brasileiro com currículo funcional fictício e
//! transparente: personagem de IA, nunca pessoa real, sem formação
//! ou experiência humana fabricada. Este módulo gera o candidato de
//! forma determinística (mesmo reporte, mesmo candidato), deriva as
//! competências propostas do motivo do reporte e valida a decisão
//! do proprietário. Persistência, escopo e transação vivem no
//! repositório (`src/infra/hiring.rs`).

use serde_json::{json, Value};

use crate::core::capacity_report::CapacityReason;
use crate::core::memory::has_visible_content;
use crate::error::{Result as TinaResult, TinaError};

/// Teto de caracteres do nome do candidato.
pub const MAX_CANDIDATE_NAME_CHARS: usize = 120;
/// Teto de caracteres da nota de decisão do proprietário.
pub const MAX_DECISION_NOTE_CHARS: usize = 1000;

/// Estado de uma requisição de contratação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HiringStatus {
    /// Aguardando a decisão explícita do proprietário. Nenhum
    /// agente operacional existe neste estado.
    PendingOwner,
    /// Aprovada: funcionário, perfil de modelo e currículo
    /// persistidos na mesma transação.
    Hired,
    /// Não contratar: encerrada sem criar agente.
    Rejected,
    /// Ajustes solicitados: encerrada sem criar agente; uma nova
    /// proposta pode nascer do mesmo reporte ainda aberto.
    AdjustmentsRequested,
}

impl HiringStatus {
    /// As str.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PendingOwner => "pending_owner",
            Self::Hired => "hired",
            Self::Rejected => "rejected",
            Self::AdjustmentsRequested => "adjustments_requested",
        }
    }

    /// From db.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "pending_owner" => Some(Self::PendingOwner),
            "hired" => Some(Self::Hired),
            "rejected" => Some(Self::Rejected),
            "adjustments_requested" => Some(Self::AdjustmentsRequested),
            _ => None,
        }
    }

    /// Label pt.
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::PendingOwner => "aguardando decisão do proprietário",
            Self::Hired => "contratação aprovada",
            Self::Rejected => "não contratar",
            Self::AdjustmentsRequested => "ajustes solicitados",
        }
    }
}

/// As três decisões do proprietário sobre o cartão de contratação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HiringDecision {
    /// Approve.
    Approve,
    /// Requestadjustments.
    RequestAdjustments,
    /// Reject.
    Reject,
}

impl HiringDecision {
    /// From str.
    pub fn from_str(value: &str) -> TinaResult<Self> {
        match value.trim() {
            "approve" => Ok(Self::Approve),
            "request_adjustments" => Ok(Self::RequestAdjustments),
            "reject" => Ok(Self::Reject),
            // Não ecoar a entrada desconhecida na mensagem que
            // atravessa o IPC (sanitização uniforme).
            _ => Err(TinaError::Validation(
                "decisão de contratação desconhecida".into(),
            )),
        }
    }

    /// Resulting status.
    pub fn resulting_status(self) -> HiringStatus {
        match self {
            Self::Approve => HiringStatus::Hired,
            Self::RequestAdjustments => HiringStatus::AdjustmentsRequested,
            Self::Reject => HiringStatus::Rejected,
        }
    }
}

/// Nomes brasileiros naturais para o candidato fictício. A escolha
/// é determinística pelo reporte e pula nomes já usados no cargo.
const CANDIDATE_NAMES: &[&str] = &[
    "Lucas Almeida",
    "Mariana Costa",
    "Rafael Oliveira",
    "Beatriz Santos",
    "Gabriel Ferreira",
    "Larissa Rodrigues",
    "Thiago Martins",
    "Camila Ribeiro",
    "Bruno Carvalho",
    "Fernanda Gomes",
    "Diego Barbosa",
    "Aline Cardoso",
    "Rodrigo Teixeira",
    "Juliana Moreira",
    "Felipe Correia",
    "Patrícia Araújo",
    "André Nascimento",
    "Vanessa Freitas",
    "Marcos Vinícius Pinto",
    "Tatiane Monteiro",
];

fn stable_hash(text: &str) -> usize {
    // FNV-1a: determinístico entre execuções, sem dependência nova.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash as usize
}

/// Escolhe o nome do candidato fictício para o reporte, evitando
/// nomes já usados por funcionários do cargo ou por propostas
/// anteriores do mesmo reporte.
pub fn candidate_name_for(report_id: &str, taken_names: &[String]) -> String {
    let start = stable_hash(report_id) % CANDIDATE_NAMES.len();
    for offset in 0..CANDIDATE_NAMES.len() {
        let name = CANDIDATE_NAMES[(start + offset) % CANDIDATE_NAMES.len()];
        if !taken_names.iter().any(|taken| taken == name) {
            return name.to_string();
        }
    }
    // Todos os nomes da lista em uso: sufixo numerado mantém a
    // unicidade amigável sem inventar pessoa real.
    format!("{} {}", CANDIDATE_NAMES[start], taken_names.len() + 1)
}

/// Competências propostas a partir do motivo do reporte.
pub fn proposed_competencies(reason: CapacityReason, position_name: &str) -> Vec<String> {
    let base = match reason {
        CapacityReason::MissingSkill => vec![
            "habilidade especializada da tarefa que originou o reporte".to_string(),
            "execução supervisionada com registro de evidências".to_string(),
        ],
        CapacityReason::MissingTool => vec![
            "operação da ferramenta faltante dentro das permissões concedidas".to_string(),
            "execução supervisionada com registro de evidências".to_string(),
        ],
        CapacityReason::PolicyDenied => vec![
            "atuação estritamente dentro da política vigente".to_string(),
            "escalonamento ao supervisor diante de negação de política".to_string(),
        ],
        CapacityReason::Capacity => vec![
            "absorção de carga adicional do cargo".to_string(),
            "priorização de tarefas com o supervisor".to_string(),
        ],
        // Transitório nunca chega aqui: o repositório rejeita antes.
        CapacityReason::TechnicalFailure => vec![],
    };
    let mut competencies = vec![format!("atribuições do cargo {position_name}")];
    competencies.extend(base);
    competencies
}

/// Currículo funcional fictício do candidato, transparente quanto
/// à natureza de personagem de IA.
pub fn candidate_cv(
    candidate_name: &str,
    position_name: &str,
    department_name: &str,
    company_name: &str,
    competencies: &[String],
    responsibilities: &str,
) -> Value {
    json!({
        "fictitious": true,
        "nature": "personagem de IA criado pela Tina; não é uma pessoa real",
        "name": candidate_name,
        "position": position_name,
        "department": department_name,
        "company": company_name,
        "competencies": competencies,
        "responsibilities": responsibilities,
        "experience": "experiência simulada descrita apenas como ficha funcional fictícia; nenhuma formação ou experiência humana real é alegada",
    })
}

/// Responsabilidades propostas para o novo funcionário.
pub fn proposed_responsibilities(
    reason: CapacityReason,
    position_name: &str,
    task_id: &str,
) -> String {
    format!(
        "Assumir tarefas do cargo {position_name} relacionadas ao motivo do reporte \
         ({}) e apoiar a tarefa preservada {task_id} após nova delegação do supervisor, \
         sempre dentro das permissões mínimas concedidas.",
        reason.label_pt()
    )
}

/// Valida o nome editado pelo proprietário no ato da aprovação.
pub fn validate_candidate_name(raw: &str) -> TinaResult<String> {
    let name = raw.trim();
    if !has_visible_content(name)
        || name.chars().count() < 3
        || name.chars().count() > MAX_CANDIDATE_NAME_CHARS
        || !name.contains(char::is_whitespace)
    {
        return Err(TinaError::Validation(
            "informe o nome completo do candidato (nome e sobrenome)".into(),
        ));
    }
    Ok(name.to_string())
}

/// Valida a nota opcional da decisão do proprietário.
pub fn validate_decision_note(raw: Option<&str>) -> TinaResult<Option<String>> {
    match raw {
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > MAX_DECISION_NOTE_CHARS {
                Err(TinaError::Validation(
                    "a nota da decisão deve ter no máximo 1000 caracteres".into(),
                ))
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        None => Ok(None),
    }
}

/// Requisição de contratação persistida (migration 040).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiringRequest {
    /// Id.
    pub id: String,
    /// Installation id.
    pub installation_id: String,
    /// Company id.
    pub company_id: String,
    /// Department id.
    pub department_id: String,
    /// Position id.
    pub position_id: String,
    /// Supervisor id.
    pub supervisor_id: Option<String>,
    /// Originating report id.
    pub originating_report_id: String,
    /// Originating task id.
    pub originating_task_id: String,
    /// Candidate name.
    pub candidate_name: String,
    /// Candidate cv.
    pub candidate_cv: Value,
    /// Business justification.
    pub business_justification: String,
    /// Proposed competencies.
    pub proposed_competencies: Vec<String>,
    /// Proposed model id.
    pub proposed_model_id: String,
    /// Model justification.
    pub model_justification: String,
    /// Proposed permissions.
    pub proposed_permissions: Vec<String>,
    /// Status.
    pub status: HiringStatus,
    /// Owner decision at.
    pub owner_decision_at: Option<String>,
    /// Decision note.
    pub decision_note: Option<String>,
    /// Hired employee id.
    pub hired_employee_id: Option<String>,
    /// Created at.
    pub created_at: String,
}

/// Linha da fila de contratação, com nomes resolvidos para a tela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiringQueueEntry {
    /// Request.
    pub request: HiringRequest,
    /// Company name.
    pub company_name: String,
    /// Department name.
    pub department_name: String,
    /// Position name.
    pub position_name: String,
    /// Supervisor name.
    pub supervisor_name: Option<String>,
    /// Reporter name.
    pub reporter_name: String,
    /// Hired employee name.
    pub hired_employee_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidato_e_deterministico_e_evita_nomes_em_uso() {
        let first = candidate_name_for("reporte-1", &[]);
        assert_eq!(first, candidate_name_for("reporte-1", &[]));
        assert!(first.contains(' '));
        let second = candidate_name_for("reporte-1", &[first.clone()]);
        assert_ne!(first, second);
    }

    #[test]
    fn curriculo_declara_personagem_ficticio() {
        let cv = candidate_cv(
            "Lucas Almeida",
            "Analista",
            "Operações",
            "Empresa",
            &["análise".to_string()],
            "apoiar tarefas",
        );
        assert_eq!(cv["fictitious"], json!(true));
        assert!(cv["nature"]
            .as_str()
            .unwrap()
            .contains("não é uma pessoa real"));
        assert!(cv["experience"].as_str().unwrap().contains("fictícia"));
    }

    #[test]
    fn competencias_derivam_do_motivo() {
        let missing = proposed_competencies(CapacityReason::MissingSkill, "Analista");
        assert!(missing.iter().any(|item| item.contains("habilidade")));
        assert!(
            proposed_competencies(CapacityReason::TechnicalFailure, "Analista")
                .iter()
                .all(|item| !item.contains("habilidade especializada"))
        );
    }

    #[test]
    fn decisoes_e_validacoes() {
        assert_eq!(
            HiringDecision::from_str("approve")
                .unwrap()
                .resulting_status(),
            HiringStatus::Hired
        );
        assert!(HiringDecision::from_str("talvez").is_err());
        assert!(validate_candidate_name("Lucas").is_err());
        assert_eq!(
            validate_candidate_name("  Lucas Almeida  ").unwrap(),
            "Lucas Almeida"
        );
        assert_eq!(validate_decision_note(Some("  ")).unwrap(), None);
        assert!(validate_decision_note(Some(&"a".repeat(1001))).is_err());
    }
}
