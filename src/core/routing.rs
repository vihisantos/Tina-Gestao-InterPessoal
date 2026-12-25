//! Domínio puro do roteamento de demanda (issue #34).
//!
//! Consulta determinística e somente leitura: dada uma empresa, as
//! habilidades requeridas e, opcionalmente, um departamento, quem
//! pode receber a demanda agora. Aptidão integra o que já existe,
//! sem estrutura nova nem migration:
//!
//! - habilidade publicada vinculada ao funcionário
//!   (`skill_assignments` + `skill_versions.status = 'published'`,
//!   migration 022), na mesma empresa;
//! - funcionário, cargo, departamento e empresa ativos;
//! - estado operacional que permite execução
//!   ([`OperationalState::allows_execution`], issue #61): disponível
//!   ou trabalhando. Suspenso, desligado e aguardando aprovação são
//!   impeditivos.
//!
//! Ordenação determinística dos aptos, nesta ordem: disponível
//! antes de trabalhando; menor carga atual (delegações controladas
//! não finais da issue #24 em que o funcionário é o delegado) como
//! desempate; nome; identificador. A carga nunca exclui ninguém —
//! ela só desempata. O primeiro da lista é o recomendado.
//!
//! Sem candidato, o resultado diz isso explicitamente com o motivo
//! (habilidade não publicada na empresa, ninguém com todas as
//! habilidades, ou quem tem as habilidades está impedido), em vez
//! de uma lista vazia muda. A consulta não cria delegação, não muda
//! estado e não concede permissão: delegar continua sendo o fluxo
//! da delegação controlada (#24), com autorização própria.
//! Persistência e escopo vivem em `src/infra/routing.rs`.

use crate::core::memory::has_visible_content;
use crate::core::operational_state::OperationalState;
use crate::error::{Result as TinaResult, TinaError};

/// Teto de habilidades requeridas numa consulta de rota (mesmo teto
/// de habilidades por execução da biblioteca, issue #39).
pub const MAX_REQUIRED_SKILLS: usize = 20;
/// Teto de caracteres de um identificador recebido na consulta.
pub const MAX_ROUTING_ID_CHARS: usize = 200;

/// Habilidade requerida que o candidato tem publicada e vinculada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedSkill {
    /// Identificador da habilidade.
    pub skill_id: String,
    /// Nome da habilidade.
    pub name: String,
    /// Versão publicada vinculada.
    pub version: i64,
}

/// Funcionário apto a receber a demanda, com os sinais da rota.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteCandidate {
    /// Identificador do funcionário.
    pub employee_id: String,
    /// Nome do funcionário.
    pub employee_name: String,
    /// Cargo atual.
    pub position_id: String,
    /// Nome do cargo atual.
    pub position_name: String,
    /// Departamento atual.
    pub department_id: String,
    /// Nome do departamento atual.
    pub department_name: String,
    /// Supervisor direto, quando houver na mesma empresa.
    pub supervisor_id: Option<String>,
    /// Nome do supervisor direto, quando houver na mesma empresa.
    pub supervisor_name: Option<String>,
    /// Estado operacional atual (disponível ou trabalhando).
    pub operational_state: OperationalState,
    /// Habilidades requeridas que ele tem publicadas e vinculadas,
    /// na ordem pedida na consulta.
    pub matched_skills: Vec<MatchedSkill>,
    /// Carga atual: delegações controladas não finais em que ele é
    /// o delegado, nesta empresa e instalação.
    pub open_delegations: i64,
}

/// Resultado da consulta de rota.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteOutcome {
    /// Empresa consultada.
    pub company_id: String,
    /// Departamento filtrado, quando pedido.
    pub department_id: Option<String>,
    /// Habilidades requeridas já validadas e sem duplicidade, na
    /// ordem pedida.
    pub required_skill_ids: Vec<String>,
    /// Aptos em ordem determinística (ver módulo); vazio quando
    /// não há candidato.
    pub candidates: Vec<RouteCandidate>,
    /// Primeiro apto, para pré-seleção no formulário de delegação;
    /// `None` quando não há candidato.
    pub recommended_employee_id: Option<String>,
    /// Motivo explícito de não haver candidato; `None` quando há
    /// pelo menos um apto.
    pub no_candidate_reason: Option<String>,
}

fn validate_id(value: &str, empty_message: &str) -> TinaResult<String> {
    let trimmed = value.trim();
    if !has_visible_content(trimmed) {
        return Err(TinaError::Validation(empty_message.into()));
    }
    if trimmed.chars().count() > MAX_ROUTING_ID_CHARS {
        return Err(TinaError::Validation(
            "identificador da consulta de rota longo demais".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Valida as habilidades requeridas: pelo menos uma, sem
/// duplicidade (a primeira ocorrência manda na ordem) e dentro do
/// teto. Roteamento sem competência declarada não escolhe ninguém
/// no escuro — quem chama declara o que a demanda exige.
pub fn validate_required_skill_ids(values: &[String]) -> TinaResult<Vec<String>> {
    let mut validated: Vec<String> = Vec::new();
    for value in values {
        let id = validate_id(value, "informe as habilidades requeridas da demanda")?;
        if !validated.contains(&id) {
            validated.push(id);
        }
    }
    if validated.is_empty() {
        return Err(TinaError::Validation(
            "informe pelo menos uma habilidade requerida para consultar a rota".into(),
        ));
    }
    if validated.len() > MAX_REQUIRED_SKILLS {
        return Err(TinaError::Validation(format!(
            "consulta de rota aceita no máximo {MAX_REQUIRED_SKILLS} habilidades requeridas"
        )));
    }
    Ok(validated)
}

/// Normaliza o departamento opcional: ausente ou vazio vira `None`;
/// texto sem conteúdo visível é rejeitado, não tratado como filtro.
pub fn validate_optional_department_id(value: Option<&str>) -> TinaResult<Option<String>> {
    match value {
        None => Ok(None),
        Some(raw) if raw.trim().is_empty() => Ok(None),
        Some(raw) => Ok(Some(validate_id(
            raw,
            "departamento da consulta de rota inválido",
        )?)),
    }
}

/// Ordena os aptos pela regra determinística do módulo e devolve o
/// recomendado (o primeiro), quando houver.
pub fn order_candidates(candidates: &mut [RouteCandidate]) -> Option<String> {
    fn presence_rank(state: OperationalState) -> u8 {
        match state {
            OperationalState::Available => 0,
            OperationalState::Working => 1,
            // Impeditivos não chegam aqui; o posto só mantém a
            // ordem total determinística se um dia chegarem.
            OperationalState::AwaitingApproval => 2,
            OperationalState::Suspended => 3,
            OperationalState::Terminated => 4,
        }
    }
    candidates.sort_by(|a, b| {
        presence_rank(a.operational_state)
            .cmp(&presence_rank(b.operational_state))
            .then_with(|| a.open_delegations.cmp(&b.open_delegations))
            .then_with(|| a.employee_name.cmp(&b.employee_name))
            .then_with(|| a.employee_id.cmp(&b.employee_id))
    });
    candidates.first().map(|first| first.employee_id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, name: &str, state: OperationalState, load: i64) -> RouteCandidate {
        RouteCandidate {
            employee_id: id.into(),
            employee_name: name.into(),
            position_id: "cargo".into(),
            position_name: "Especialista".into(),
            department_id: "dept".into(),
            department_name: "Operações".into(),
            supervisor_id: None,
            supervisor_name: None,
            operational_state: state,
            matched_skills: Vec::new(),
            open_delegations: load,
        }
    }

    #[test]
    fn ordenacao_presenca_carga_nome_e_id() {
        let mut candidates = vec![
            candidate("b", "Beatriz", OperationalState::Working, 0),
            candidate("a", "Ana", OperationalState::Available, 2),
            candidate("c", "Caio", OperationalState::Available, 1),
            candidate("d", "Ana", OperationalState::Available, 1),
        ];
        let recommended = order_candidates(&mut candidates);
        let ids: Vec<&str> = candidates
            .iter()
            .map(|candidate| candidate.employee_id.as_str())
            .collect();
        // Disponível antes de trabalhando; entre disponíveis, menor
        // carga desempata; depois nome e identificador.
        assert_eq!(ids, ["d", "c", "a", "b"]);
        assert_eq!(recommended.as_deref(), Some("d"));
    }

    #[test]
    fn validacao_das_habilidades_requeridas() {
        assert!(validate_required_skill_ids(&[]).is_err());
        assert!(validate_required_skill_ids(&["  ".into()]).is_err());
        let deduped =
            validate_required_skill_ids(&[" fiscal ".into(), "fiscal".into(), "dados".into()])
                .expect("ids válidos");
        assert_eq!(deduped, ["fiscal", "dados"]);
        let many: Vec<String> = (0..=MAX_REQUIRED_SKILLS)
            .map(|index| format!("skill-{index}"))
            .collect();
        assert!(validate_required_skill_ids(&many).is_err());
    }

    #[test]
    fn departamento_opcional_normalizado() {
        assert_eq!(validate_optional_department_id(None).unwrap(), None);
        assert_eq!(validate_optional_department_id(Some("  ")).unwrap(), None);
        assert_eq!(
            validate_optional_department_id(Some(" dept-1 ")).unwrap(),
            Some("dept-1".to_string())
        );
    }
}
