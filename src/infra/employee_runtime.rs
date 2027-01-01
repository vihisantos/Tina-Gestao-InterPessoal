//! Execução experimental de um funcionário, iniciada diretamente pelo proprietário.
//! As ferramentas executáveis são somente de leitura, cada uma
//! mediante concessão vigente conferida no escopo empresa +
//! departamento do funcionário: cargos e colegas do próprio
//! departamento, a própria empresa, os departamentos da própria
//! empresa e as tarefas delegadas ao próprio funcionário. Nenhuma
//! escrita, arquivo, web ou mensagem externa é executável aqui;
//! caixa de entrada ainda não é ferramenta (não há entidade de
//! caixa do funcionário) e não é simulada.
//!
//! Toda execução passa pelo gateway auditado
//! ([`super::agent_execution`]): gate de estado operacional (#61),
//! credencial de assinatura ativa (#55), transição do executor e
//! evento assinado `executed`/`denied`/`failed` (#56). Funcionário
//! suspenso ou sem credencial não executa nada.
//!
//! **Reporte automático de incapacidade (#22/#31):** quando um
//! ponto estruturado deste runtime detecta incapacidade real —
//! habilidade vigente requerendo ferramenta sem concessão, política
//! negando a leitura, limite de saída do modelo (`length`) ou
//! filtro de conteúdo do provedor (`content_filter`) — o sinal é
//! registrado e, encerrada a execução com erro, vira reporte ao
//! supervisor hierárquico pela infra da migration 039, preservando
//! a tarefa, sem trocar modelo e sem conceder permissão. Falha de
//! inferência (conexão, limite de taxa, tempo esgotado, resposta
//! inválida, chave ausente) é técnica/transitória neste caminho:
//! nunca gera reporte nem fundamenta contratação.
//!
//! **Competência declarada da tarefa (#22):** a requisição de
//! execução aceita a declaração estruturada de habilidades
//! requeridas (ids da biblioteca), vinda do chamador — tela/IPC do
//! proprietário — nunca do texto livre do modelo, que não é
//! interpretado como declaração de incapacidade. Antes de qualquer
//! inferência, cada habilidade declarada precisa estar atribuída
//! ao funcionário com versão publicada vigente no escopo
//! instalação + empresa. Faltando alguma cuja versão publicada
//! existe na empresa (competência existente e atribuível), a
//! execução é recusada e nasce o reporte automático
//! `missing_skill` ao supervisor, sem trocar modelo nem conceder
//! permissão. Habilidade declarada inexistente na empresa do
//! funcionário (inclui habilidade de outra empresa/instalação,
//! indistinguível por desenho) ou sem versão publicada recusa a
//! execução de forma fail-closed com erro sanitizado e **sem**
//! reporte: não há competência atribuível a reportar, é erro de
//! declaração/biblioteca, e reportar inventaria uma competência.
//! Sem declaração, o comportamento é o de sempre: nenhum reporte
//! novo. Limite honesto restante: ferramenta que o modelo tenta
//! chamar fora do conjunto habilitado não gera reporte automático
//! (pode ser alucinação); o registro segue pela tela de supervisão.

use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::core::authorization::{
    Actor, ActorContext, AuthorizationPolicy, Operation, ResourceScope,
};
use crate::core::capacity_report::{DetectedExecutionFailure, ExecutionFailureKind};
use crate::error::{Result, TinaError};
use serde_json::{json, Value};
use sqlx::SqlitePool;

/// Ferramentas de leitura executáveis, com a descrição exibida ao
/// modelo. O conjunto precisa coincidir com o catálogo delegável
/// executável de `tool_access` (teste permanente confere): o
/// runtime nunca oferece ferramenta fora do catálogo, e o
/// catálogo nunca marca como executável o que o runtime não roda.
const READ_TOOLS: &[(&str, &str)] = &[
    (
        "list_positions",
        "Consulta até 50 cargos ativos do próprio departamento.",
    ),
    (
        "get_company",
        "Consulta nome e tipo da própria empresa do funcionário.",
    ),
    (
        "list_departments",
        "Consulta até 50 departamentos ativos da própria empresa, marcando o próprio departamento.",
    ),
    (
        "list_colleagues",
        "Consulta até 50 colegas ativos do próprio departamento, só nome e cargo.",
    ),
    (
        "list_tasks",
        "Consulta até 50 tarefas de delegação controlada abertas delegadas ao próprio funcionário.",
    ),
];

fn is_read_tool(key: &str) -> bool {
    READ_TOOLS.iter().any(|(name, _)| *name == key)
}

/// Chaves que o runtime realmente executa, para o teste
/// permanente de igualdade com o conjunto executável do catálogo
/// de `tool_access` (M1 da auditoria da PR #223): a tela deriva
/// "executa" do catálogo, então os dois conjuntos não podem
/// divergir em silêncio.
pub(crate) fn read_tool_keys() -> Vec<&'static str> {
    READ_TOOLS.iter().map(|(name, _)| *name).collect()
}

/// Sinal de falha detectado durante o trabalho, lido pelo núcleo
/// após o gateway encerrar a execução. Só a primeira detecção
/// conta: ela é a causa raiz; revalidações posteriores da mesma
/// execução não sobrescrevem o motivo.
type FailureSignal = Mutex<Option<DetectedExecutionFailure>>;

fn record_failure_signal(
    signal: &FailureSignal,
    kind: ExecutionFailureKind,
    context_summary: String,
    evidence: Vec<String>,
) {
    if let Ok(mut slot) = signal.lock() {
        if slot.is_none() {
            *slot = Some(DetectedExecutionFailure {
                kind,
                context_summary,
                evidence,
            });
        }
    }
}

/// Apara um nome interno para evidência curta, sem estourar o teto
/// de evidência do domínio.
fn short_label(value: &str) -> String {
    value.chars().take(120).collect()
}

/// Confere a concessão de uma ferramenta e, se ela faltar,
/// registra o sinal estruturado de `missing_tool` para o reporte
/// automático. Erro técnico da conferência (banco) não vira sinal:
/// só a negação de concessão detectada no backend conta.
async fn check_tool_or_signal(
    pool: &SqlitePool,
    actor: &ActorContext,
    scope: &Scope,
    tool: &str,
    signal: &FailureSignal,
) -> Result<()> {
    match super::tool_access::check_employee_tool(
        pool,
        actor,
        &scope.company_id,
        &scope.department_id,
        tool,
    )
    .await
    {
        Ok(()) => Ok(()),
        Err(error) => {
            if matches!(error, TinaError::PermissionDenied(_)) {
                record_failure_signal(
                    signal,
                    ExecutionFailureKind::MissingTool,
                    "A ferramenta requerida não tinha concessão vigente no momento \
                     da execução; a tarefa foi preservada sem a ferramenta."
                        .into(),
                    vec![format!(
                        "ferramenta sem concessão vigente: {}",
                        short_label(tool)
                    )],
                );
            }
            Err(error)
        }
    }
}

/// Identidade estável da tarefa preservada para o reporte
/// automático, derivada de instalação + funcionário + texto da
/// tarefa normalizado. O motivo da falha **não** entra na
/// identidade: a mesma tarefa que falha por motivos diferentes
/// (ex.: falta de ferramenta numa tentativa, limite de
/// capacidade noutra) é a mesma tarefa e mantém um único reporte
/// aberto — a primeira detecção vence e as seguintes devolvem a
/// ocorrência existente, sem nova linha nem novo evento.
///
/// A execução experimental não tem entidade de tarefa persistida
/// (cada tentativa ganha um UUID novo no gateway), então sem uma
/// identidade estável um retry da mesma tarefa duplicaria a
/// ocorrência. Com ela, repetir a mesma tarefa devolve o reporte
/// aberto existente; resolvido o reporte, uma nova tentativa pode
/// registrar outro. Tarefa com redação diferente é outra tarefa —
/// não há deduplicação semântica. O texto da tarefa não entra no
/// identificador, só o digest.
fn automatic_task_id(installation_id: &str, employee_id: &str, task: &str) -> String {
    let normalized = task.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut hash = Sha256::new();
    hash.update(b"tina/capacity-report/runtime-task/v2\0");
    hash.update(installation_id.as_bytes());
    hash.update(b"\0");
    hash.update(employee_id.as_bytes());
    hash.update(b"\0");
    hash.update(normalized.as_bytes());
    let digest = hash.finalize();
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("runtime-{hex}")
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Scope {
    company_id: String,
    department_id: String,
    name: String,
    position: String,
}

async fn scope(pool: &SqlitePool, installation: &str, employee: &str) -> Result<Scope> {
    sqlx::query_as("SELECT c.id AS company_id,d.id AS department_id,e.name,p.name AS position FROM employees e JOIN positions p ON p.id=e.position_id JOIN departments d ON d.id=p.department_id JOIN companies c ON c.id=d.company_id WHERE c.installation_id=? AND e.id=? AND e.status='active' AND p.status='active' AND d.status='active' AND c.status='active'")
        .bind(installation).bind(employee).fetch_optional(pool).await?
        .ok_or_else(|| TinaError::Unauthorized("funcionário ativo não encontrado nesta instalação".into()))
}

fn context(installation: &str, employee: &str, scope: &Scope) -> ActorContext {
    ActorContext::verified(
        installation.to_owned(),
        Actor::Employee {
            employee_id: employee.to_owned(),
            company_id: scope.company_id.clone(),
        },
    )
}

/// Condição de concessão vigente embutida na própria consulta que
/// lê os dados: instalação + empresa + departamento da concessão
/// precisam coincidir com o escopo conferido, com a cadeia do
/// funcionário ativa e o cargo no departamento concedido.
/// Parâmetros, na ordem real dos binds: instalação, empresa,
/// departamento, funcionário, ferramenta. Revogação entre a
/// habilitação e a leitura esvazia
/// o resultado em vez de vazar dado fora do escopo.
const GRANT_EXISTS: &str = "EXISTS(SELECT 1 FROM employee_tool_grants g \
    JOIN employees ge ON ge.id=g.employee_id \
    JOIN positions gp ON gp.id=ge.position_id \
    JOIN departments gd ON gd.id=gp.department_id \
    JOIN companies gc ON gc.id=gd.company_id \
    WHERE g.installation_id=? AND g.company_id=? AND g.department_id=? \
      AND g.employee_id=? AND g.tool_key=? \
      AND gc.installation_id=g.installation_id AND gc.id=g.company_id \
      AND gd.id=g.department_id AND ge.status='active' \
      AND gp.status='active' AND gd.status='active' AND gc.status='active' \
      AND gp.department_id=g.department_id)";

/// Executa uma ferramenta de leitura concedida, presa ao escopo.
///
/// Sem parâmetros do modelo: o escopo vem só do contexto
/// autenticado do funcionário, nunca de argumentos, então não há
/// como pedir outra empresa ou outro departamento. A concessão é
/// conferida antes, dentro da consulta (via [`GRANT_EXISTS`]) e
/// depois da leitura. Concessão revogada no meio do caminho —
/// inclusive depois de a ferramenta já ter sido oferecida ao
/// modelo — recebe exatamente a mesma recusa sanitizada de
/// ferramenta inexistente ou nunca concedida ("ferramenta não
/// habilitada"), e o erro de parâmetro também não nomeia a
/// ferramenta: existência fora do escopo não vaza e nenhum
/// detalhe interno aparece no erro. A visibilidade segue a F2 do
/// prontuário (#57): uma terceira empresa nunca enxerga dados da
/// empresa do funcionário, e colegas são só do próprio
/// departamento, só nome e cargo, sem prontuário nem descrição.
async fn execute_read_tool(
    pool: &SqlitePool,
    actor: &ActorContext,
    scope: &Scope,
    tool: &str,
    args: &Value,
    signal: &FailureSignal,
) -> Result<Value> {
    if !is_read_tool(tool) || !super::tool_access::is_executable_tool(tool) {
        return Err(TinaError::PermissionDenied(
            "ferramenta não habilitada".into(),
        ));
    }
    if args != &json!({}) {
        // Sem nomear a ferramenta: o erro de parâmetro não vira
        // oráculo de existência nem confirma o que foi oferecido.
        return Err(TinaError::ToolError(
            "ferramenta não recebe parâmetros".into(),
        ));
    }
    // Concessão revogada entre a habilitação e a leitura é falta
    // real da ferramenta requerida, detectada no backend.
    check_tool_or_signal(pool, actor, scope, tool, signal).await?;
    if let Err(error) = AuthorizationPolicy::authorize(
        actor,
        Operation::Read,
        ResourceScope {
            installation_id: actor.installation_id(),
            company_id: Some(&scope.company_id),
        },
    ) {
        record_failure_signal(
            signal,
            ExecutionFailureKind::PolicyDenied,
            "A política de autorização negou a leitura no escopo do funcionário; \
             a tarefa foi preservada sem a leitura."
                .into(),
            vec![format!("operação de leitura negada para: {tool}")],
        );
        return Err(error);
    }
    let Actor::Employee { employee_id, .. } = actor.actor() else {
        return Err(TinaError::Unauthorized("funcionário necessário".into()));
    };
    let installation = actor.installation_id();
    let denied = || TinaError::PermissionDenied("ferramenta não habilitada".into());
    let result = match tool {
        "list_positions" => {
            let rows: Vec<String> = sqlx::query_scalar(&format!(
                "SELECT p.name FROM positions p \
                 JOIN departments d ON d.id=p.department_id \
                 JOIN companies c ON c.id=d.company_id \
                 WHERE c.installation_id=? AND c.id=? AND d.id=? \
                   AND c.status='active' AND d.status='active' AND p.status='active' \
                   AND {GRANT_EXISTS} ORDER BY p.name LIMIT 50"
            ))
            .bind(installation)
            .bind(&scope.company_id)
            .bind(&scope.department_id)
            .bind(installation)
            .bind(&scope.company_id)
            .bind(&scope.department_id)
            .bind(employee_id)
            .bind(tool)
            .fetch_all(pool)
            .await?;
            if rows.is_empty() {
                return Err(denied());
            }
            json!({"positions": rows, "limit": 50})
        }
        "get_company" => {
            let row: Option<(String, String)> = sqlx::query_as(&format!(
                "SELECT c.name, c.kind FROM companies c \
                 WHERE c.installation_id=? AND c.id=? AND c.status='active' \
                   AND {GRANT_EXISTS}"
            ))
            .bind(installation)
            .bind(&scope.company_id)
            .bind(installation)
            .bind(&scope.company_id)
            .bind(&scope.department_id)
            .bind(employee_id)
            .bind(tool)
            .fetch_optional(pool)
            .await?;
            let (name, kind) = row.ok_or_else(denied)?;
            json!({"company": {"name": name, "kind": kind}})
        }
        "list_departments" => {
            let rows: Vec<(String, String, bool)> = sqlx::query_as(&format!(
                "SELECT d.name, d.code, (d.id=?) FROM departments d \
                 JOIN companies c ON c.id=d.company_id \
                 WHERE c.installation_id=? AND c.id=? \
                   AND c.status='active' AND d.status='active' \
                   AND {GRANT_EXISTS} ORDER BY d.name LIMIT 50"
            ))
            .bind(&scope.department_id)
            .bind(installation)
            .bind(&scope.company_id)
            .bind(installation)
            .bind(&scope.company_id)
            .bind(&scope.department_id)
            .bind(employee_id)
            .bind(tool)
            .fetch_all(pool)
            .await?;
            if rows.is_empty() {
                return Err(denied());
            }
            let departments: Vec<Value> = rows
                .into_iter()
                .map(|(name, code, own)| json!({"name": name, "code": code, "own_department": own}))
                .collect();
            json!({"departments": departments, "limit": 50})
        }
        "list_colleagues" => {
            let rows: Vec<(String, String)> = sqlx::query_as(&format!(
                "SELECT e.name, p.name FROM employees e \
                 JOIN positions p ON p.id=e.position_id \
                 JOIN departments d ON d.id=p.department_id \
                 JOIN companies c ON c.id=d.company_id \
                 WHERE c.installation_id=? AND c.id=? AND d.id=? AND e.id<>? \
                   AND c.status='active' AND d.status='active' \
                   AND p.status='active' AND e.status='active' \
                   AND {GRANT_EXISTS} ORDER BY e.name LIMIT 50"
            ))
            .bind(installation)
            .bind(&scope.company_id)
            .bind(&scope.department_id)
            .bind(employee_id)
            .bind(installation)
            .bind(&scope.company_id)
            .bind(&scope.department_id)
            .bind(employee_id)
            .bind(tool)
            .fetch_all(pool)
            .await?;
            // Departamento sem colegas é resultado legítimo, não
            // negação: a concessão já foi conferida antes e volta
            // a ser conferida depois da leitura.
            let colleagues: Vec<Value> = rows
                .into_iter()
                .map(|(name, position)| json!({"name": name, "position": position}))
                .collect();
            json!({"colleagues": colleagues, "limit": 50})
        }
        "list_tasks" => {
            let rows: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(&format!(
                "SELECT dg.task_description, dg.controlled_state, dg.priority, dg.due_at \
                     FROM delegations dg \
                     WHERE dg.installation_id=? AND dg.company_id=? AND dg.delegado_id=? \
                       AND dg.controlled_state IN \
                         ('proposed','awaiting_approval','executing','awaiting') \
                       AND {GRANT_EXISTS} \
                     ORDER BY dg.due_at IS NULL, dg.due_at, dg.created_at LIMIT 50"
            ))
            .bind(installation)
            .bind(&scope.company_id)
            .bind(employee_id)
            .bind(installation)
            .bind(&scope.company_id)
            .bind(&scope.department_id)
            .bind(employee_id)
            .bind(tool)
            .fetch_all(pool)
            .await?;
            // Sem tarefas abertas também é resultado legítimo.
            let tasks: Vec<Value> = rows
                .into_iter()
                .map(|(description, state, priority, due_at)| {
                    json!({
                        "description": description.chars().take(500).collect::<String>(),
                        "state": state,
                        "priority": priority,
                        "due_at": due_at,
                    })
                })
                .collect();
            json!({"tasks": tasks, "limit": 50})
        }
        _ => return Err(denied()),
    };
    check_tool_or_signal(pool, actor, scope, tool, signal).await?;
    Ok(result)
}

/// Resposta real de uma execução experimental individual.
#[derive(Debug, serde::Serialize)]
pub struct EmployeeRun {
    /// Texto retornado pelo modelo.
    pub answer: String,
    /// Modelo cadastrado utilizado; não implica certificação de contratação.
    pub model: String,
    /// Ferramenta realmente executada, quando aplicável.
    pub tool: Option<String>,
    /// Tempo total da inferência, em milissegundos.
    pub inference_ms: u64,
    /// Habilidades cuja orientação foi efetivamente exibida ao
    /// modelo nesta execução (id + versão; o conteúdo do
    /// procedimento não é exposto nem persistido na auditoria).
    pub skills: Vec<super::skills::SkillRef>,
    /// `true` quando o teto de exibição cortou parte da orientação
    /// vigente (a cobrança de ferramentas e a revalidação cobrem o
    /// conjunto completo mesmo assim).
    pub skills_truncated: bool,
    /// Total de habilidades vigentes do funcionário na execução
    /// (exibidas + cortadas pelo teto de orientação).
    pub skills_total: usize,
    /// Memórias profissionais cuja seção foi efetivamente exibida
    /// ao modelo nesta execução (id + versão + categoria; o
    /// conteúdo aprendido não é exposto nem persistido na
    /// auditoria).
    pub memories: Vec<super::employee_memory::MemoryRef>,
    /// `true` quando o teto de exibição cortou parte da memória
    /// vigente (a revalidação cobre o conjunto completo mesmo
    /// assim).
    pub memories_truncated: bool,
    /// Total de memórias vigentes do funcionário na execução
    /// (exibidas + cortadas pelo teto de exibição).
    pub memories_total: usize,
}

/// Desfecho de uma execução experimental (issue #158).
#[derive(Debug)]
pub enum EmployeeRunOutcome {
    /// Resultado entregue ao proprietário.
    Delivered(EmployeeRun),
    /// Resultado retido aguardando a revisão do responsável: a
    /// resposta só é entregue após a aprovação na tela de
    /// supervisão.
    AwaitingReview {
        /// Revisão pendente criada para esta execução.
        review_id: String,
    },
}

/// Confere as ferramentas requeridas pelas habilidades vigentes.
///
/// Habilidade é orientação, não autorização (#39): se o procedimento
/// depende de uma ferramenta sem concessão vigente — revogada ou
/// nunca concedida — a execução é recusada antes de qualquer
/// inferência, e o gateway registra a recusa. A concessão continua
/// sendo a única fonte de acesso; a habilidade nunca a substitui.
async fn ensure_skill_tools(
    pool: &SqlitePool,
    actor: &ActorContext,
    scope: &Scope,
    skills: &[super::skills::ActiveSkill],
    signal: &FailureSignal,
) -> Result<()> {
    for skill in skills {
        for tool in &skill.required_tools {
            match super::tool_access::check_employee_tool(
                pool,
                actor,
                &scope.company_id,
                &scope.department_id,
                tool,
            )
            .await
            {
                Ok(()) => {}
                Err(TinaError::PermissionDenied(_)) => {
                    // Requisito declarado da habilidade vigente sem
                    // concessão: sinal estruturado de falta de
                    // ferramenta para o reporte automático (#22).
                    record_failure_signal(
                        signal,
                        ExecutionFailureKind::MissingTool,
                        "Uma habilidade vigente requer uma ferramenta sem concessão \
                         vigente para o funcionário; a tarefa foi preservada sem execução."
                            .into(),
                        vec![
                            format!(
                                "habilidade {} (versão {}) requer a ferramenta {}",
                                short_label(&skill.name),
                                skill.version,
                                short_label(tool)
                            ),
                            format!("ferramenta sem concessão vigente: {}", short_label(tool)),
                        ],
                    );
                    return Err(TinaError::PermissionDenied(format!(
                        "habilidade '{}' (versão {}) requer a ferramenta '{}', sem concessão vigente para o funcionário; execução recusada",
                        skill.name, skill.version, tool
                    )));
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

/// Normaliza a declaração estruturada de habilidades requeridas
/// da tarefa: apara, descarta duplicatas preservando a ordem e
/// recusa declaração malformada (id vazio/extenso ou lista longa)
/// como erro do chamador, antes de qualquer execução ou reporte.
fn normalize_required_skill_ids(required: &[String]) -> Result<Vec<String>> {
    if required.len() > 20 {
        return Err(TinaError::Validation(
            "declaração de habilidades requeridas extensa demais".into(),
        ));
    }
    let mut normalized: Vec<String> = Vec::new();
    for id in required {
        let id = id.trim();
        if id.is_empty() || id.chars().count() > 128 {
            return Err(TinaError::Validation(
                "identificador de habilidade requerida inválido".into(),
            ));
        }
        if !normalized.iter().any(|seen| seen == id) {
            normalized.push(id.to_owned());
        }
    }
    Ok(normalized)
}

/// Payload de auditoria da requisição: sem declaração, o formato
/// histórico `{"task": ...}` fica intacto (digest e minimização
/// existentes não mudam); com declaração, os ids requeridos entram
/// ao lado da tarefa — só ids, nada novo da tarefa vaza.
fn declared_payload_before(task: &str, required_skill_ids: &[String]) -> Value {
    if required_skill_ids.is_empty() {
        json!({"task": task})
    } else {
        json!({"task": task, "required_skill_ids": required_skill_ids})
    }
}

/// Confere a competência declarada da tarefa antes da inferência.
///
/// Cada habilidade requerida precisa estar no conjunto vigente do
/// funcionário (atribuída, versão publicada, escopo instalação +
/// empresa — o mesmo conjunto de `active_skills_for_employee`).
/// Faltando uma com versão publicada na empresa do funcionário, a
/// competência existe e é atribuível: registra o sinal
/// estruturado de `missing_skill` para o reporte automático ao
/// supervisor e recusa a execução, sem conceder nada. Habilidade
/// fora do escopo da empresa (inexistente ou de outra
/// empresa/instalação) ou sem versão publicada recusa com erro
/// sanitizado idêntico nos dois casos e sem sinal: não há
/// competência atribuível a reportar e a existência em outro
/// escopo não vaza. Erro técnico da conferência (banco) não vira
/// sinal.
async fn ensure_required_skills(
    pool: &SqlitePool,
    installation: &str,
    scope: &Scope,
    required_skill_ids: &[String],
    active: &[super::skills::ActiveSkill],
    signal: &FailureSignal,
) -> Result<()> {
    for required_id in required_skill_ids {
        if active.iter().any(|skill| &skill.skill_id == required_id) {
            continue;
        }
        // Escopo estrito: só a empresa do funcionário nesta
        // instalação. Nome e existência fora dela não aparecem.
        let declared: Option<(String, bool)> = sqlx::query_as(
            "SELECT s.name, EXISTS(SELECT 1 FROM skill_versions v              WHERE v.skill_id = s.id AND v.status = 'published')              FROM skills s JOIN companies c ON c.id = s.company_id              WHERE s.id = ? AND s.company_id = ? AND c.installation_id = ?                AND c.status = 'active'",
        )
        .bind(required_id)
        .bind(&scope.company_id)
        .bind(installation)
        .fetch_optional(pool)
        .await?;
        match declared {
            Some((name, true)) => {
                record_failure_signal(
                    signal,
                    ExecutionFailureKind::MissingSkill,
                    "A tarefa declarou uma habilidade requerida que o funcionário                      não tem atribuída com versão publicada vigente; a tarefa foi                      preservada sem execução."
                        .into(),
                    vec![format!(
                        "habilidade requerida declarada sem vínculo vigente: {} ({})",
                        short_label(&name),
                        short_label(required_id)
                    )],
                );
                return Err(TinaError::PermissionDenied(format!(
                    "a tarefa requer a habilidade '{}', sem vínculo vigente para o funcionário; execução recusada e reporte registrado ao supervisor",
                    name
                )));
            }
            // Inexistente neste escopo ou sem versão publicada:
            // mesma recusa sanitizada, sem reporte — reportar
            // inventaria uma competência que não é atribuível.
            _ => {
                return Err(TinaError::PermissionDenied(
                    "habilidade requerida declarada indisponível para esta tarefa; execução recusada"
                        .into(),
                ));
            }
        }
    }
    Ok(())
}

/// Revalida as habilidades vigentes, no padrão de `ensure_profile`:
/// retirada de versão, remoção de vínculo, nova atribuição ou
/// mudança de nome, objetivo ou manifesto durante a execução
/// abortam a entrega, e as ferramentas requeridas do conjunto
/// completo são conferidas de novo (revogação durante a execução
/// também bloqueia). Manifesto que se torne ilegível no meio da
/// execução recusa a entrega pela mesma leitura fail-closed.
async fn ensure_skills_current(
    pool: &SqlitePool,
    installation: &str,
    employee: &str,
    actor: &ActorContext,
    scope: &Scope,
    expected: &[super::skills::ActiveSkill],
    required_skill_ids: &[String],
    signal: &FailureSignal,
) -> Result<()> {
    let current = super::skills::active_skills_for_employee(pool, installation, employee).await?;
    // Competência declarada retirada durante a execução (vínculo
    // removido ou versão descontinuada) é a mesma falta detectada
    // antes da inferência: sinal de `missing_skill` e entrega
    // recusada, sem entregar resultado produzido sem a competência
    // que a tarefa declarou exigir.
    ensure_required_skills(
        pool,
        installation,
        scope,
        required_skill_ids,
        &current,
        signal,
    )
    .await?;
    let unchanged = current.len() == expected.len()
        && current.iter().zip(expected.iter()).all(|(now, before)| {
            now.skill_id == before.skill_id
                && now.version == before.version
                && now.content_digest == before.content_digest
        });
    if !unchanged {
        return Err(TinaError::Unauthorized(
            "habilidades do funcionário alteradas durante a execução".into(),
        ));
    }
    ensure_skill_tools(pool, actor, scope, &current, signal).await
}

/// Carrega a memória vigente do funcionário para a execução, no
/// escopo instalação + empresa do funcionário.
///
/// Somente entradas aprovadas entram ([`list_current`]): candidatas,
/// rejeitadas, revogadas e substituídas nunca orientam a execução —
/// aprendizado candidato não vira instrução até validação (#59).
/// Memória persistida ilegível (categoria, origem ou estado
/// desconhecido) recusa a execução antes de qualquer inferência,
/// de forma fail-closed como o manifesto ilegível das habilidades:
/// a memória nunca some em silêncio enquanto consta vigente.
///
/// [`list_current`]: super::employee_memory::EmployeeMemoryRepository::list_current
async fn load_memories(
    pool: &SqlitePool,
    installation: &str,
    company_id: &str,
    employee: &str,
) -> Result<Vec<crate::core::memory::EmployeeMemoryEntry>> {
    match super::employee_memory::EmployeeMemoryRepository::new(pool)
        .list_current(installation, company_id, employee)
        .await
    {
        Ok(memories) => Ok(memories),
        Err(TinaError::Other(message)) => Err(TinaError::PermissionDenied(format!(
            "memória profissional ilegível; execução recusada ({message})"
        ))),
        Err(error) => Err(error),
    }
}

/// Revalida a memória vigente, no padrão de `ensure_skills_current`:
/// revogação, supersessão ou nova aprovação durante a execução
/// abortam a entrega — o resultado produzido com um conjunto de
/// aprendizados que já não é o vigente é descartado, e o gateway
/// registra a recusa.
async fn ensure_memories_current(
    pool: &SqlitePool,
    installation: &str,
    company_id: &str,
    employee: &str,
    expected: &[crate::core::memory::EmployeeMemoryEntry],
) -> Result<()> {
    let current = load_memories(pool, installation, company_id, employee).await?;
    if !super::employee_memory::memories_unchanged(expected, &current) {
        return Err(TinaError::Unauthorized(
            "memória profissional do funcionário alterada durante a execução".into(),
        ));
    }
    Ok(())
}

/// Inferência com classificação do erro para o reporte automático.
///
/// Toda falha do transporte de inferência é técnica/transitória
/// neste caminho (conexão, limite de taxa, tempo esgotado, resposta
/// inválida ou interrompida, chave ausente): o sinal registrado é
/// `ProviderTransient`, que nunca gera reporte automático nem
/// fundamenta contratação. A classe `Inference` não é subdividida
/// hoje, então a direção segura é não reportar nenhuma delas como
/// incapacidade.
async fn complete_or_signal<F, Fut>(
    complete: &mut F,
    payload: Value,
    signal: &FailureSignal,
    cancelled: &Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<(Value, u64)>
where
    F: FnMut(Value) -> Fut,
    Fut: std::future::Future<Output = Result<(Value, u64)>>,
{
    // Cancelamento a pedido do proprietário interrompe a espera da
    // inferência na hora (mesmo sinal do chat manual), sem registrar
    // sinal de incapacidade: não é falha do provedor nem do
    // funcionário. Sem sinal, a espera é a de sempre.
    let result = match cancelled {
        Some(receiver) => {
            let mut receiver = receiver.clone();
            tokio::select! {
                biased;
                _ = async {
                    loop {
                        if *receiver.borrow() || receiver.changed().await.is_err() {
                            break;
                        }
                    }
                } => return Err(TinaError::GenerationCancelled),
                result = complete(payload) => result,
            }
        }
        None => complete(payload).await,
    };
    match result {
        Ok(done) => Ok(done),
        Err(error) => {
            record_failure_signal(
                signal,
                ExecutionFailureKind::ProviderTransient,
                "A inferência falhou por indisponibilidade técnica do provedor; \
                 a tarefa aguarda nova tentativa, sem reporte de incapacidade."
                    .into(),
                vec!["falha técnica de inferência, sem classificação de incapacidade".into()],
            );
            Err(error)
        }
    }
}

/// Trabalho da execução experimental: inferência NIM e as
/// ferramentas de leitura concedidas, com as revalidações de escopo, sessão e
/// perfil do caminho original. Só roda dentro do gateway auditado:
/// o futuro é preguiçoso e nenhum efeito acontece antes do gate.
#[allow(clippy::too_many_arguments)]
async fn run_work<F, Fut>(
    app: &crate::TinaApp,
    employee: &str,
    task: &str,
    required_skill_ids: &[String],
    profile: &super::ApprovedAgentModelProfile,
    marker: Option<std::time::Instant>,
    require_review: bool,
    signal: &FailureSignal,
    cancelled: &Option<tokio::sync::watch::Receiver<bool>>,
    complete: &mut F,
) -> Result<super::agent_execution::WorkOutput<EmployeeRun>>
where
    F: FnMut(Value) -> Fut,
    Fut: std::future::Future<Output = Result<(Value, u64)>>,
{
    let pool = app.database.pool();
    let installation = &app.config.installation_id;
    let model = profile.nvidia_model_id.clone();
    // Pontos de controle do trabalho: sessão válida e, quando há
    // sinal de cancelamento (execução programada), pedido do
    // proprietário ainda não feito. Cancelar entre a inferência e
    // a entrega impede a entrega; ferramenta já em execução
    // conclui aquele passo e o controle seguinte barra o restante.
    let check_session = || {
        app.require_owner(Operation::Write)?;
        if marker != app.owner_access.session_marker()? {
            return Err(TinaError::Unauthorized("sessão alterada".into()));
        }
        if cancelled
            .as_ref()
            .is_some_and(|receiver| *receiver.borrow())
        {
            return Err(TinaError::GenerationCancelled);
        }
        Ok(())
    };
    check_session()?;
    // F12: o perfil é re-resolvido antes da ferramenta e antes da
    // entrega; uma nova aprovação concorrente (revisão/modelo
    // diferentes) aborta a execução em vez de concluir com o modelo
    // antigo.
    let ensure_profile = |current: Option<super::ApprovedAgentModelProfile>| {
        if current.as_ref() != Some(profile) {
            return Err(TinaError::Unauthorized(
                "perfil NVIDIA alterado durante a execução".into(),
            ));
        }
        Ok(())
    };

    let initial = scope(pool, installation, employee).await?;
    let actor = context(installation, employee, &initial);
    // Habilidades vigentes (#39): somente versões publicadas
    // vinculadas ao funcionário no escopo instalação + empresa, no
    // conjunto completo (sem teto de exibição). Ferramenta
    // requerida sem concessão — ou manifesto vigente ilegível —
    // recusa a execução aqui, antes de qualquer inferência: o
    // gateway registra o `denied`.
    let skills = super::skills::active_skills_for_employee(pool, installation, employee).await?;
    // Competência declarada (#22): conferida antes das ferramentas
    // e de qualquer inferência. Falta de habilidade requerida é a
    // causa raiz quando ela e uma ferramenta faltam ao mesmo tempo.
    ensure_required_skills(
        pool,
        installation,
        &initial,
        required_skill_ids,
        &skills,
        signal,
    )
    .await?;
    ensure_skill_tools(pool, &actor, &initial, &skills, signal).await?;
    let skills_total = skills.len();
    // O teto de exibição vale só para o texto de orientação: a
    // auditoria e o resultado registram as habilidades exibidas ao
    // modelo, com o truncamento sinalizado.
    let guidance = super::skills::build_guidance(&skills);
    let skill_refs: Vec<super::skills::SkillRef> = guidance.displayed.clone();
    let skills_truncated = guidance.truncated;
    // Memória profissional vigente (#59): somente aprendizados
    // aprovados do funcionário no escopo instalação + empresa, no
    // conjunto completo (sem teto de exibição). Memória ilegível
    // recusa a execução aqui, antes de qualquer inferência: o
    // gateway registra o `denied`. Sem memória vigente, nenhum
    // bloco é injetado e o comportamento atual não muda.
    let memories = load_memories(pool, installation, &initial.company_id, employee).await?;
    let memory_context = super::employee_memory::build_memory_context(&memories);
    let memory_refs: Vec<super::employee_memory::MemoryRef> = memory_context.displayed.clone();
    let memories_truncated = memory_context.truncated;
    let memories_total = memory_context.total;
    // Só ferramentas de leitura com concessão vigente neste
    // escopo são oferecidas ao modelo, uma a uma: concessão de
    // uma não habilita outra, e revogar desliga a execução real.
    let mut enabled_tools: Vec<(&str, &str)> = Vec::new();
    for (name, description) in READ_TOOLS {
        match super::tool_access::check_employee_tool(
            pool,
            &actor,
            &initial.company_id,
            &initial.department_id,
            name,
        )
        .await
        {
            Ok(()) => enabled_tools.push((name, description)),
            Err(TinaError::PermissionDenied(_)) => {}
            Err(error) => return Err(error),
        }
    }
    // As habilidades entram como orientação de procedimento no
    // contexto — nunca como autorização (o próprio bloco declara
    // isso ao modelo; as concessões seguem sendo conferidas no
    // backend em cada ferramenta).
    let mut system_prompt = String::from("Você é um funcionário IA da Tina executando uma tarefa pontual do proprietário. Responda no seu papel e não invente ferramentas ou resultados. Não possui autoridade administrativa. Não execute ações externas. Se não houver dados, informe.");
    if let Some(block) = &guidance.block {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(block);
    }
    // A memória aprovada entra como contexto de aprendizados do
    // funcionário — orientação, nunca autorização (o próprio bloco
    // declara isso ao modelo; as concessões seguem sendo
    // conferidas no backend em cada ferramenta).
    if let Some(block) = &memory_context.block {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(block);
    }
    let mut messages = vec![
        json!({"role":"system","content":system_prompt}),
        json!({"role":"user","content":format!("Nome cadastrado: {}. Cargo: {}. Tarefa do proprietário: {}",initial.name,initial.position,task)}),
    ];
    let mut payload =
        json!({"model":model.clone(),"messages":messages,"max_tokens":1024,"stream":false});
    if !enabled_tools.is_empty() {
        payload["tools"] = Value::Array(
            enabled_tools
                .iter()
                .map(|(name, description)| {
                    json!({"type":"function","function":{"name":name,"description":description,"parameters":{"type":"object","properties":{},"additionalProperties":false}}})
                })
                .collect(),
        );
        payload["tool_choice"] = json!("auto");
    }
    check_session()?;
    let (mut output, mut inference_ms) =
        complete_or_signal(complete, payload, signal, cancelled).await?;
    check_session()?;
    if scope(pool, installation, employee).await? != initial {
        return Err(TinaError::Unauthorized(
            "escopo do funcionário alterado".into(),
        ));
    }
    ensure_profile(app.approved_agent_model_for_employee(employee).await?)?;
    ensure_skills_current(
        pool,
        installation,
        employee,
        &actor,
        &initial,
        &skills,
        required_skill_ids,
        signal,
    )
    .await?;
    ensure_memories_current(pool, installation, &initial.company_id, employee, &memories).await?;
    let mut used = None;
    if output
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("tool_calls")
    {
        let calls = output
            .pointer("/choices/0/message/tool_calls")
            .and_then(Value::as_array)
            .ok_or_else(|| TinaError::ToolError("chamada inválida".into()))?;
        // Nome fora do conjunto habilitado — inexistente, sem
        // concessão ou de outro escopo — recebe a mesma recusa
        // sanitizada, sem revelar o que existe fora do escopo.
        let tool = calls
            .first()
            .and_then(|call| call.pointer("/function/name"))
            .and_then(Value::as_str)
            .filter(|name| enabled_tools.iter().any(|(enabled, _)| enabled == name))
            .map(str::to_owned);
        if calls.len() != 1 || tool.is_none() {
            return Err(TinaError::PermissionDenied(
                "ferramenta não habilitada".into(),
            ));
        }
        let tool = tool.expect("ferramenta habilitada conferida");
        let id = calls[0]["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .ok_or_else(|| TinaError::ToolError("identificador inválido".into()))?;
        let args = calls[0]
            .pointer("/function/arguments")
            .and_then(Value::as_str)
            .filter(|s| s.len() <= 128)
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .ok_or_else(|| TinaError::ToolError("argumentos inválidos".into()))?;
        let result = execute_read_tool(pool, &actor, &initial, &tool, &args, signal).await?;
        check_session()?;
        sqlx::query("INSERT INTO organizational_audit_events(id,installation_id,company_id,entity_type,entity_id,action,outcome,actor_type,actor_id,metadata_json) VALUES (?,?,?,'tool',?,?,'success','employee',?,?)")
            .bind(uuid::Uuid::new_v4().to_string()).bind(installation).bind(&initial.company_id)
            .bind(employee).bind(&tool).bind(employee).bind(json!({"initiated_by":app.config.owner_uuid,"arguments":args,"result":result}).to_string())
            .execute(pool).await?;
        messages.push(json!({"role":"assistant","content":null,"tool_calls":[{"id":id,"type":"function","function":{"name":tool,"arguments":"{}"}}]}));
        messages.push(json!({"role":"tool","tool_call_id":id,"content":result.to_string()}));
        check_tool_or_signal(pool, &actor, &initial, &tool, signal).await?;
        check_session()?;
        ensure_profile(app.approved_agent_model_for_employee(employee).await?)?;
        ensure_skills_current(
            pool,
            installation,
            employee,
            &actor,
            &initial,
            &skills,
            required_skill_ids,
            signal,
        )
        .await?;
        ensure_memories_current(pool, installation, &initial.company_id, employee, &memories)
            .await?;
        let (final_output, elapsed) = complete_or_signal(
            complete,
            json!({"model":model.clone(),"messages":messages,"max_tokens":1024,"stream":false}),
            signal,
            cancelled,
        )
        .await?;
        output = final_output;
        inference_ms = inference_ms.saturating_add(elapsed);
        used = Some(tool);
    }
    check_session()?;
    if scope(pool, installation, employee).await? != initial {
        return Err(TinaError::Unauthorized(
            "escopo do funcionário alterado".into(),
        ));
    }
    ensure_profile(app.approved_agent_model_for_employee(employee).await?)?;
    // Revalidação final antes da entrega: retirada de versão,
    // remoção de vínculo ou revogação de ferramenta requerida
    // durante a execução descartam o resultado (gateway registra
    // a recusa), como o perfil e o escopo. O mesmo vale para a
    // memória: revogação, supersessão ou nova aprovação durante a
    // execução descartam o resultado.
    ensure_skills_current(
        pool,
        installation,
        employee,
        &actor,
        &initial,
        &skills,
        required_skill_ids,
        signal,
    )
    .await?;
    ensure_memories_current(pool, installation, &initial.company_id, employee, &memories).await?;
    if let Some(tool) = &used {
        check_tool_or_signal(pool, &actor, &initial, tool, signal).await?;
    }
    let finish_reason = output
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str);
    if finish_reason != Some("stop") {
        // Sinais estruturados do provedor, sem ler o conteúdo:
        // `length` é limite de capacidade da execução e
        // `content_filter` é negação de política do provedor.
        // Qualquer outro desfecho incompleto segue técnico, sem
        // reporte automático.
        match finish_reason {
            Some("length") => record_failure_signal(
                signal,
                ExecutionFailureKind::CapacityLimit,
                "A resposta atingiu o limite de saída da execução antes de concluir \
                 a tarefa; a tarefa foi preservada para o supervisor decidir o destino."
                    .into(),
                vec!["finish_reason do provedor: length".into()],
            ),
            Some("content_filter") => record_failure_signal(
                signal,
                ExecutionFailureKind::PolicyDenied,
                "O filtro de conteúdo do provedor negou a conclusão da tarefa; \
                 a tarefa foi preservada sem a resposta."
                    .into(),
                vec!["finish_reason do provedor: content_filter".into()],
            ),
            _ => {}
        }
        return Err(TinaError::Inference(
            "resposta do funcionário incompleta".into(),
        ));
    }
    let answer = output
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && s.len() <= 32_768)
        .ok_or_else(|| TinaError::Inference("resposta inválida".into()))?
        .to_owned();
    // Trilha organizacional da execução (issue #160, item m4):
    // sem revisão, o sucesso é gravado aqui, como sempre. Com
    // revisão, nenhum `experimental_run` de sucesso nasce antes
    // da decisão — o evento é gravado na decisão (sucesso na
    // aprovação, negado na recusa) a partir do conteúdo retido,
    // e a retenção já deixa o seu rastro pelo trigger da
    // migration 037. O evento da ferramenta de leitura
    // acima permanece: a ferramenta de leitura de fato executou,
    // com ou sem revisão do resultado final.
    if !require_review {
        sqlx::query("INSERT INTO organizational_audit_events(id,installation_id,company_id,entity_type,entity_id,action,outcome,actor_type,actor_id,metadata_json) VALUES (?,?,?,'employee',?,'experimental_run','success','owner',?,?)")
            .bind(uuid::Uuid::new_v4().to_string()).bind(installation).bind(&initial.company_id)
            .bind(employee).bind(&app.config.owner_uuid)
            .bind(json!({"model":model.clone(),"tool":used,"inference_ms":inference_ms,"skills":skill_refs,"skills_truncated":skills_truncated,"skills_total":skills_total,"memories":memory_refs,"memories_truncated":memories_truncated,"memories_total":memories_total}).to_string())
            .execute(pool).await?;
    }
    let run = EmployeeRun {
        answer: answer.clone(),
        model: model.clone(),
        tool: used.clone(),
        inference_ms,
        skills: skill_refs.clone(),
        skills_truncated,
        skills_total,
        memories: memory_refs.clone(),
        memories_truncated,
        memories_total,
    };
    // Conteúdo entregável da revisão (issue #158): o resultado
    // completo serializado, retido de forma durável quando a
    // execução exige revisão e entregue na aprovação.
    let retained_content = serde_json::to_value(&run).ok();
    Ok(super::agent_execution::WorkOutput {
        value: run,
        retained_content,
        // O payload posterior entra no digest minimizado do evento
        // assinado: ids + versões das habilidades exibidas, ids +
        // versões + categorias das memórias exibidas, as flags de
        // truncamento e as contagens de vigentes — sem o conteúdo
        // do procedimento nem dos aprendizados.
        payload_after: Some(json!({
            "answer": answer,
            "tool": used,
            "inference_ms": inference_ms,
            "skills": skill_refs,
            "skills_truncated": skills_truncated,
            "skills_total": skills_total,
            "memories": memory_refs,
            "memories_truncated": memories_truncated,
            "memories_total": memories_total,
        })),
    })
}

impl crate::TinaApp {
    /// Executa uma tarefa isolada para funcionário ativo, mediante ação do proprietário.
    /// Não concede acesso, não contrata e não permite ferramentas administrativas.
    ///
    /// A execução passa pelo gateway auditado (#56 + #61): gate de
    /// estado operacional, credencial de assinatura ativa, transição
    /// do executor e evento assinado `executed`/`denied`/`failed`.
    /// Funcionário suspenso, sem credencial ou sem perfil aprovado
    /// não executa nada — a recusa fica registrada.
    pub async fn owner_run_employee(&self, employee: &str, task: &str) -> Result<EmployeeRun> {
        match self
            .owner_run_employee_with_review(employee, task, false)
            .await?
        {
            EmployeeRunOutcome::Delivered(run) => Ok(run),
            EmployeeRunOutcome::AwaitingReview { .. } => Err(TinaError::Other(
                "execução sem revisão retornou aguardando revisão".into(),
            )),
        }
    }

    /// Executa uma tarefa experimental podendo exigir a revisão do
    /// responsável antes da entrega (issue #158).
    ///
    /// Com `require_review`, o resultado bem-sucedido fica retido e
    /// o retorno é apenas o recibo de aguardando revisão — a
    /// resposta é entregue na aprovação, na tela de supervisão.
    pub async fn owner_run_employee_with_review(
        &self,
        employee: &str,
        task: &str,
        require_review: bool,
    ) -> Result<EmployeeRunOutcome> {
        self.owner_run_employee_declared(employee, task, &[], require_review)
            .await
    }

    /// Executa uma tarefa experimental com a declaração estruturada
    /// de habilidades requeridas (competência declarada, #22).
    ///
    /// A declaração vem do chamador (tela/IPC do proprietário) como
    /// ids da biblioteca de habilidades — nunca do texto do
    /// modelo. Habilidade requerida sem vínculo vigente recusa a
    /// execução antes da inferência e registra o reporte
    /// automático `missing_skill` ao supervisor; declaração vazia
    /// mantém o comportamento atual, sem reporte novo.
    pub async fn owner_run_employee_declared(
        &self,
        employee: &str,
        task: &str,
        required_skill_ids: &[String],
        require_review: bool,
    ) -> Result<EmployeeRunOutcome> {
        self.owner_run_employee_declared_cancellable(
            employee,
            task,
            required_skill_ids,
            require_review,
            None,
        )
        .await
    }

    /// Mesma execução declarada, com o sinal de cancelamento do
    /// proprietário (execução programada em andamento, #26/#30): o
    /// sinal interrompe a inferência e barra a entrega nos pontos
    /// de controle, pelo gateway auditado de sempre — o funcionário
    /// volta a `available` e o evento registra o encerramento, sem
    /// resposta parcial entregue como completa.
    pub async fn owner_run_employee_declared_cancellable(
        &self,
        employee: &str,
        task: &str,
        required_skill_ids: &[String],
        require_review: bool,
        cancelled: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<EmployeeRunOutcome> {
        self.require_owner(Operation::Write)?;
        if task.trim().is_empty() || task.len() > 4000 {
            return Err(TinaError::Validation("tarefa vazia ou extensa".into()));
        }
        let required_skill_ids = normalize_required_skill_ids(required_skill_ids)?;
        #[cfg(not(windows))]
        {
            let _ = (employee, require_review, &required_skill_ids, &cancelled);
            return Err(TinaError::Inference("cofre NVIDIA requer Windows".into()));
        }
        #[cfg(windows)]
        {
            let _guard = self
                .chat_generation
                .try_lock()
                .map_err(|_| TinaError::GenerationBusy)?;
            // Cliente e chave nascem preguiçosamente na primeira
            // inferência: recusas anteriores (perfil, estado,
            // credencial) não dependem do cofre NVIDIA configurado.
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
            self.run_employee_declared_cancellable(
                employee,
                task,
                &required_skill_ids,
                require_review,
                &super::agent_execution::VaultAuditRecorder,
                cancelled,
                complete,
            )
            .await
        }
    }

    /// Núcleo da execução experimental, com transporte de inferência
    /// e registrador de auditoria injetáveis para teste ponta a
    /// ponta em bancos descartáveis. Produção injeta o cliente
    /// NVIDIA NIM real e o registrador do cofre Windows; o restante
    /// (perfil aprovado, gateway auditado, ferramenta, escopos) é o
    /// mesmo caminho.
    pub(crate) async fn run_employee_with<F, Fut>(
        &self,
        employee: &str,
        task: &str,
        recorder: &dyn super::agent_execution::AuditEventRecorder,
        complete: F,
    ) -> Result<EmployeeRun>
    where
        F: FnMut(Value) -> Fut,
        Fut: std::future::Future<Output = Result<(Value, u64)>>,
    {
        match self
            .run_employee_with_review(employee, task, false, recorder, complete)
            .await?
        {
            EmployeeRunOutcome::Delivered(run) => Ok(run),
            EmployeeRunOutcome::AwaitingReview { .. } => Err(TinaError::Other(
                "execução sem revisão retornou aguardando revisão".into(),
            )),
        }
    }

    /// Núcleo com o gate de revisão do responsável (issue #158):
    /// com `require_review`, o sucesso retorna o recibo de
    /// aguardando revisão e a resposta fica retida até a decisão.
    pub(crate) async fn run_employee_with_review<F, Fut>(
        &self,
        employee: &str,
        task: &str,
        require_review: bool,
        recorder: &dyn super::agent_execution::AuditEventRecorder,
        complete: F,
    ) -> Result<EmployeeRunOutcome>
    where
        F: FnMut(Value) -> Fut,
        Fut: std::future::Future<Output = Result<(Value, u64)>>,
    {
        self.run_employee_declared(employee, task, &[], require_review, recorder, complete)
            .await
    }

    /// Núcleo com a competência declarada da tarefa (#22): ids de
    /// habilidade requeridos declarados pelo chamador, conferidos
    /// antes da inferência (ver `ensure_required_skills`).
    pub(crate) async fn run_employee_declared<F, Fut>(
        &self,
        employee: &str,
        task: &str,
        required_skill_ids: &[String],
        require_review: bool,
        recorder: &dyn super::agent_execution::AuditEventRecorder,
        complete: F,
    ) -> Result<EmployeeRunOutcome>
    where
        F: FnMut(Value) -> Fut,
        Fut: std::future::Future<Output = Result<(Value, u64)>>,
    {
        self.run_employee_declared_cancellable(
            employee,
            task,
            required_skill_ids,
            require_review,
            recorder,
            None,
            complete,
        )
        .await
    }

    /// Núcleo declarado com sinal de cancelamento opcional do
    /// proprietário; `None` mantém o comportamento de sempre.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_employee_declared_cancellable<F, Fut>(
        &self,
        employee: &str,
        task: &str,
        required_skill_ids: &[String],
        require_review: bool,
        recorder: &dyn super::agent_execution::AuditEventRecorder,
        cancelled: Option<tokio::sync::watch::Receiver<bool>>,
        mut complete: F,
    ) -> Result<EmployeeRunOutcome>
    where
        F: FnMut(Value) -> Fut,
        Fut: std::future::Future<Output = Result<(Value, u64)>>,
    {
        use super::agent_execution::{
            execute_employee_work, record_execution_denial, ExecutionOutcome, ExecutionRequest,
            WorkOutput,
        };

        let marker = self.owner_access.session_marker()?;
        let check_session = || {
            self.require_owner(Operation::Write)?;
            if marker != self.owner_access.session_marker()? {
                return Err(TinaError::Unauthorized("sessão alterada".into()));
            }
            Ok(())
        };
        check_session()?;
        let required_skill_ids = normalize_required_skill_ids(required_skill_ids)?;
        let pool = self.database.pool();
        let installation = &self.config.installation_id;
        let owner_id = &self.config.owner_uuid;

        // O modelo executável vem somente do perfil aprovado no escopo
        // autenticado (instalação + owner), nunca de `employees.model_config`.
        // Sem perfil, a recusa é registrada antes de retornar o erro
        // (evento assinado quando há credencial; trilha organizacional
        // caso contrário), com modelo sentinela explícito.
        let profile = match self.approved_agent_model_for_employee(employee).await? {
            Some(profile) => profile,
            None => {
                // Falha fechada com diagnóstico: sem nenhum perfil no
                // contexto, o funcionário nunca foi aprovado; com perfil
                // existente fora da view, transferência ou mudança
                // organizacional invalidou a aprovação anterior e uma
                // nova aprovação é exigida.
                let reapprovable = super::AgentModelProfileRepository::new(pool)
                    .has_any_profile_for_employee(installation, owner_id, employee)
                    .await?;
                let error = TinaError::Unauthorized(if reapprovable {
                    "perfil NVIDIA aprovado anteriormente não é mais compatível com o cargo ou a organização atual do funcionário; requer nova aprovação do proprietário".into()
                } else {
                    "nenhum perfil NVIDIA aprovado para o funcionário nesta instalação; requer aprovação do proprietário".into()
                });
                let denial_request = ExecutionRequest {
                    task_id: uuid::Uuid::new_v4().to_string(),
                    delegation_id: None,
                    requester_id: owner_id.clone(),
                    delegator_id: Some(owner_id.clone()),
                    action: "experimental_run".into(),
                    resource_type: "employee".into(),
                    resource_id: employee.to_string(),
                    model_id: "sem-modelo-aprovado".into(),
                    model_version: "0".into(),
                    payload_before: Some(declared_payload_before(task, &required_skill_ids)),
                    require_review,
                };
                record_execution_denial(
                    pool,
                    installation,
                    owner_id,
                    employee,
                    &denial_request,
                    &error.to_string(),
                    recorder,
                )
                .await;
                return Err(error);
            }
        };
        let model = profile.nvidia_model_id.clone();
        let request = ExecutionRequest {
            task_id: uuid::Uuid::new_v4().to_string(),
            delegation_id: None,
            requester_id: owner_id.clone(),
            delegator_id: Some(owner_id.clone()),
            action: "experimental_run".into(),
            resource_type: "employee".into(),
            resource_id: employee.to_string(),
            model_id: model.clone(),
            model_version: profile.revision.to_string(),
            payload_before: Some(declared_payload_before(task, &required_skill_ids)),
            require_review,
        };

        // Sinal estruturado de incapacidade detectado dentro do
        // trabalho (#22/#31), lido depois que o gateway encerra a
        // execução e devolve o funcionário ao estado disponível.
        let signal: FailureSignal = Mutex::new(None);
        let request_for_trace = request.clone();
        let outcome = execute_employee_work(
            pool,
            installation,
            owner_id,
            employee,
            request,
            recorder,
            run_work(
                self,
                employee,
                task,
                &required_skill_ids,
                &profile,
                marker,
                require_review,
                &signal,
                &cancelled,
                &mut complete,
            ),
        )
        .await;
        if outcome.is_err() && !matches!(outcome, Err(TinaError::GenerationCancelled)) {
            let detected = signal.lock().ok().and_then(|mut slot| slot.take());
            if let Some(mut failure) = detected {
                // A tarefa preservada entra minimizada/redigida no
                // contexto (mesma redação do motivo de auditoria);
                // evidências são só os códigos estruturados da
                // detecção, sem saída do modelo nem payload.
                failure.context_summary = format!(
                    "{} Tarefa preservada: {}",
                    failure.context_summary,
                    super::agent_execution::minimize_reason(task)
                );
                let task_id = automatic_task_id(installation, employee, task);
                // Falha transitória retorna `Ok(None)` aqui: nenhum
                // reporte nasce. Incapacidade real grava (ou devolve
                // a ocorrência aberta do retry). Se o registro em si
                // falhar — ex.: funcionário suspenso durante a
                // execução, que não pode reportar — o erro original
                // da execução continua sendo o resultado e fica um
                // rastro organizacional sem contexto/evidências para
                // o registro manual na tela de supervisão.
                if super::capacity_report::file_automatic_capacity_report(
                    pool,
                    installation,
                    employee,
                    &task_id,
                    &failure,
                )
                .await
                .is_err()
                {
                    super::agent_execution::record_execution_organizational(
                        pool,
                        installation,
                        employee,
                        &request_for_trace,
                        "failed",
                        "reporte automático de incapacidade não foi registrado; \
                         tarefa preservada para registro manual na supervisão",
                    )
                    .await;
                }
            }
        }
        let outcome = outcome?;
        Ok(match outcome {
            ExecutionOutcome::Delivered { value, .. } => EmployeeRunOutcome::Delivered(value),
            ExecutionOutcome::AwaitingReview { review_id, .. } => {
                EmployeeRunOutcome::AwaitingReview { review_id }
            }
        })
    }
}
