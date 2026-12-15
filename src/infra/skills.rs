//! Biblioteca de habilidades reutilizáveis (issue #39, migration 022) e
//! sua ligação com o executor real de funcionários.
//!
//! Uma habilidade é **orientação de procedimento, nunca autorização**:
//! ela entra no contexto da execução como texto de orientação e não
//! concede ferramentas, permissões nem autoridade. As concessões de
//! ferramentas continuam sendo a única fonte de acesso
//! ([`super::tool_access`]) e são revalidadas em cada execução: uma
//! habilidade publicada que declara uma ferramenta requerida sem
//! concessão vigente impede a execução (critério da #39: "ferramenta
//! revogada impede execução mesmo com habilidade aprovada").
//!
//! ## Herança por cargo
//!
//! `position_skills` é o conjunto **recomendado** do cargo. A herança
//! já se materializa em `skill_assignments` na contratação e na
//! ativação (triggers `employee_hiring_skills` e
//! `employee_activation_skills` da migration 022), com origem
//! `hiring`. Por isso a leitura de execução consulta somente
//! `skill_assignments` — a mesma semântica da view
//! `active_employee_skills`, acrescida do escopo de instalação — e
//! não relê `position_skills` ao vivo: um vínculo de cargo criado
//! depois da contratação não entra na execução até ser atribuído ao
//! funcionário (origem `training`), o que mantém a atribuição
//! explícita, auditável e revogável por funcionário.
//!
//! ## Manifesto
//!
//! O manifesto da versão é JSON livre no banco. A leitura de execução
//! reconhece, de forma tolerante e fail-closed:
//!
//! - `required_tools`: lista de chaves de ferramentas do catálogo
//!   ([`super::tool_access::catalog`]) de que o procedimento depende.
//!   Ausente significa nenhuma ferramenta requerida. Valor presente
//!   mas malformado (não é lista de textos) torna o manifesto
//!   ilegível: a execução é recusada de forma fail-closed (o gateway
//!   registra o `denied` assinado), nunca aplicada sem a exigência
//!   declarada nem excluída em silêncio.
//! - `steps`: lista de textos com os passos do procedimento; ou
//!   `procedure`/`instructions`: texto único. Sem nenhum dos dois, a
//!   orientação usa o objetivo da habilidade. `steps` com item
//!   não-texto também torna o manifesto ilegível (a leitura segue a
//!   mesma regra da escrita, sem filtrar passos em silêncio).
//!
//! O texto do procedimento nunca é persistido na auditoria: o evento
//! assinado registra apenas ids e versões das habilidades aplicadas
//! (minimização do gateway, [`super::agent_execution`]).

use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{Sqlite, SqlitePool, Transaction};
use uuid::Uuid;

use super::audit::{begin_owner_write, commit_owner_write_checked, SessionGuard};
use crate::error::{Result, TinaError};

/// Máximo de habilidades exibidas no texto de orientação de uma
/// execução. O teto vale **somente** para o texto mostrado ao
/// modelo: a cobrança de ferramentas requeridas e a revalidação
/// operam sobre o conjunto vigente completo, sem limite.
const MAX_SKILLS_PER_RUN: usize = 20;
/// Teto de caracteres do procedimento de uma habilidade no prompt.
const MAX_PROCEDURE_CHARS: usize = 2_000;
/// Teto de caracteres do bloco de orientação inteiro no prompt.
pub(crate) const MAX_GUIDANCE_CHARS: usize = 8_000;
/// Teto de ferramentas requeridas declaradas por habilidade.
const MAX_REQUIRED_TOOLS: usize = 16;

/// Referência minimizada de uma habilidade aplicada: id + versão.
/// É o que a auditoria registra — nunca o conteúdo do procedimento.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillRef {
    /// Identificador da habilidade.
    pub skill_id: String,
    /// Versão publicada aplicada.
    pub version: i64,
}

/// Habilidade vigente de um funcionário, pronta para orientar a
/// execução: versão `published`, vínculo ativo e cadeia
/// organizacional ativa no escopo instalação + empresa.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveSkill {
    /// Identificador da habilidade.
    pub skill_id: String,
    /// Versão publicada vigente.
    pub version: i64,
    /// Nome da habilidade.
    pub name: String,
    /// Objetivo declarado.
    pub objective: String,
    /// Texto de procedimento extraído do manifesto (com teto).
    pub procedure: String,
    /// Ferramentas requeridas declaradas no manifesto.
    pub required_tools: Vec<String>,
    /// Digest de nome + objetivo + manifesto, para detectar
    /// qualquer mudança do conteúdo aplicado (inclusive nome e
    /// objetivo exibidos na orientação) entre a leitura inicial e a
    /// revalidação anterior à entrega.
    pub content_digest: String,
}

impl ActiveSkill {
    /// Referência minimizada para auditoria e revalidação.
    pub fn reference(&self) -> SkillRef {
        SkillRef {
            skill_id: self.skill_id.clone(),
            version: self.version,
        }
    }
}

/// Extrai ferramentas requeridas e procedimento do manifesto.
///
/// Retorna `None` quando o manifesto é ilegível (`required_tools`
/// malformado ou `steps` com item não-texto, as mesmas regras da
/// escrita): no caminho de execução isso recusa a execução de forma
/// fail-closed, em vez de aplicar a habilidade sem a exigência que
/// declarou ou com procedimento parcial silencioso.
fn parse_manifest(manifest: &str, objective: &str) -> Option<(Vec<String>, String)> {
    let value: Value = serde_json::from_str(manifest).ok()?;
    let object = value.as_object()?;
    let required_tools = match object.get("required_tools") {
        None => Vec::new(),
        Some(Value::Array(items)) => {
            if items.len() > MAX_REQUIRED_TOOLS {
                return None;
            }
            let mut tools = Vec::new();
            for item in items {
                let key = item.as_str()?.trim();
                if key.is_empty() || key.len() > 128 {
                    return None;
                }
                if !tools.iter().any(|tool: &String| tool == key) {
                    tools.push(key.to_owned());
                }
            }
            tools
        }
        Some(_) => return None,
    };
    let procedure = if let Some(Value::Array(steps)) = object.get("steps") {
        // Item não-texto torna o manifesto ilegível, como na escrita:
        // filtrar em silêncio aplicaria um procedimento parcial.
        let mut lines: Vec<String> = Vec::new();
        for step in steps {
            let step = step.as_str()?.trim();
            if !step.is_empty() {
                lines.push(format!("{}. {step}", lines.len() + 1));
            }
        }
        if lines.is_empty() {
            objective.to_owned()
        } else {
            lines.join("\n")
        }
    } else if let Some(text) = object
        .get("procedure")
        .or_else(|| object.get("instructions"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        text.to_owned()
    } else {
        objective.to_owned()
    };
    let procedure: String = procedure.chars().take(MAX_PROCEDURE_CHARS).collect();
    Some((required_tools, procedure))
}

#[derive(sqlx::FromRow)]
struct ActiveSkillRow {
    skill_id: String,
    version: i64,
    name: String,
    objective: String,
    manifest: String,
}

/// Habilidades vigentes do funcionário no escopo instalação + empresa.
///
/// Somente versões `published` vinculadas por `skill_assignments`, com
/// funcionário, cargo, departamento e empresa ativos e a habilidade
/// pertencente à mesma empresa — a semântica da view
/// `active_employee_skills` com o escopo de instalação conferido na
/// própria consulta. Versões `draft`/`validated`/`retired` nunca
/// entram; habilidade de outra empresa ou instalação não vaza.
///
/// O conjunto retornado é o vigente **completo**, sem limite: é
/// sobre ele que a cobrança de ferramentas requeridas e a
/// revalidação operam (o teto de exibição vale só para o texto de
/// orientação, em [`build_guidance`]). Manifesto vigente ilegível
/// recusa a execução de forma fail-closed — nunca exclui a
/// habilidade em silêncio enquanto ela consta vigente.
pub async fn active_skills_for_employee(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
) -> Result<Vec<ActiveSkill>> {
    let rows: Vec<ActiveSkillRow> = sqlx::query_as(
        "SELECT a.skill_id, a.version, s.name, s.objective, v.manifest \
         FROM skill_assignments a \
         JOIN skill_versions v ON v.skill_id = a.skill_id AND v.version = a.version \
         JOIN skills s ON s.id = a.skill_id \
         JOIN employees e ON e.id = a.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE a.employee_id = ? AND c.installation_id = ? AND s.company_id = c.id \
           AND v.status = 'published' \
           AND e.status = 'active' AND p.status = 'active' \
           AND d.status = 'active' AND c.status = 'active' \
         ORDER BY s.name, a.skill_id, a.version",
    )
    .bind(employee_id)
    .bind(installation_id)
    .fetch_all(pool)
    .await?;
    let mut skills = Vec::new();
    for row in rows {
        // Manifesto vigente ilegível (required_tools malformado ou
        // steps não-texto): a execução é recusada, como acontece com
        // ferramenta fora do catálogo — a habilidade nunca some em
        // silêncio com a tela marcando vigente.
        let Some((required_tools, procedure)) = parse_manifest(&row.manifest, &row.objective)
        else {
            return Err(TinaError::PermissionDenied(format!(
                "habilidade '{}' (versão {}) tem manifesto ilegível; execução recusada",
                row.name, row.version
            )));
        };
        // O digest cobre nome, objetivo e manifesto: qualquer
        // mudança do conteúdo aplicado durante a execução é
        // detectada na revalidação anterior à entrega.
        let mut digest_input = Vec::new();
        digest_input.extend_from_slice(row.name.as_bytes());
        digest_input.push(0);
        digest_input.extend_from_slice(row.objective.as_bytes());
        digest_input.push(0);
        digest_input.extend_from_slice(row.manifest.as_bytes());
        skills.push(ActiveSkill {
            content_digest: super::agent_audit_chain::digest_payload(&digest_input)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            skill_id: row.skill_id,
            version: row.version,
            name: row.name,
            objective: row.objective,
            procedure,
            required_tools,
        });
    }
    Ok(skills)
}

/// Resultado da montagem da orientação de uma execução: o texto
/// injetado no prompt e quais habilidades foram efetivamente
/// exibidas ao modelo.
#[derive(Debug, Clone, PartialEq)]
pub struct Guidance {
    /// Bloco de orientação; `None` sem habilidades vigentes (o
    /// prompt permanece o original).
    pub block: Option<String>,
    /// Habilidades cuja seção entrou no bloco (id + versão). É o
    /// conjunto que a auditoria e o resultado registram como
    /// aplicado — nunca habilidades que o modelo não viu.
    pub displayed: Vec<SkillRef>,
    /// `true` quando o teto de exibição (quantidade de habilidades
    /// ou caracteres) cortou parte da orientação vigente.
    pub truncated: bool,
}

/// Monta o bloco de orientação injetado no prompt da execução.
///
/// O texto deixa explícito, para o modelo e para quem audita, que
/// habilidade é orientação de procedimento e não concede permissões,
/// ferramentas ou autoridade. Os tetos de exibição (máximo de
/// habilidades e de caracteres) valem só para este texto: a
/// cobrança de ferramentas e a revalidação usam o conjunto vigente
/// completo. O corte é sempre em fronteira de seção (nenhuma
/// habilidade é aplicada pela metade) e o truncamento é sinalizado
/// no bloco e no resultado.
pub fn build_guidance(skills: &[ActiveSkill]) -> Guidance {
    if skills.is_empty() {
        return Guidance {
            block: None,
            displayed: Vec::new(),
            truncated: false,
        };
    }
    let mut block = String::from(
        "Habilidades vigentes do funcionário (orientação de procedimento):\n\
         As habilidades abaixo orientam como executar o trabalho. Elas NÃO concedem \
         permissões, ferramentas nem autoridade: ferramentas e ações continuam \
         limitadas às concessões vigentes e às regras acima. Se o procedimento \
         conflitar com essas regras, as regras prevalecem.\n",
    );
    let mut displayed: Vec<SkillRef> = Vec::new();
    for skill in skills {
        if displayed.len() >= MAX_SKILLS_PER_RUN {
            break;
        }
        let section = format!(
            "\n- {} (versão {}). Objetivo: {}\nProcedimento:\n{}\n",
            skill.name, skill.version, skill.objective, skill.procedure
        );
        if block.chars().count() + section.chars().count() > MAX_GUIDANCE_CHARS {
            break;
        }
        block.push_str(&section);
        displayed.push(skill.reference());
    }
    let truncated = displayed.len() < skills.len();
    if truncated {
        block.push_str("\n[orientação adicional truncada]\n");
    }
    Guidance {
        block: Some(block),
        displayed,
        truncated,
    }
}

/// Atalho para o texto de orientação (ver [`build_guidance`]).
pub fn guidance_block(skills: &[ActiveSkill]) -> Option<String> {
    build_guidance(skills).block
}

// -- camada de uso do proprietário (biblioteca e vínculos) -------------------

/// Versão de habilidade na biblioteca, para a tela de Administração.
#[derive(Debug, Clone, Serialize)]
pub struct SkillLibraryEntry {
    /// Identificador da habilidade.
    pub skill_id: String,
    /// Nome da habilidade.
    pub name: String,
    /// Objetivo declarado.
    pub objective: String,
    /// Empresa dona da habilidade.
    pub company_id: String,
    /// Nome da empresa (escopo exibido).
    pub company_name: String,
    /// Número da versão.
    pub version: i64,
    /// Estado da versão (`draft`/`validated`/`published`/`retired`).
    pub status: String,
    /// Ferramentas requeridas declaradas no manifesto.
    pub required_tools: Vec<String>,
    /// Manifesto bruto (JSON), para consulta do proprietário.
    pub manifest: String,
}

#[derive(sqlx::FromRow)]
struct LibraryRow {
    skill_id: String,
    name: String,
    objective: String,
    company_id: String,
    company_name: String,
    version: i64,
    status: String,
    manifest: String,
}

/// Lista a biblioteca da instalação: habilidades e versões das
/// empresas da instalação autenticada, em ordem determinística.
pub async fn list_skill_library(
    pool: &SqlitePool,
    installation_id: &str,
) -> Result<Vec<SkillLibraryEntry>> {
    let rows: Vec<LibraryRow> = sqlx::query_as(
        "SELECT s.id AS skill_id, s.name, s.objective, s.company_id, c.name AS company_name, \
                v.version, v.status, v.manifest \
         FROM skills s \
         JOIN companies c ON c.id = s.company_id \
         JOIN skill_versions v ON v.skill_id = s.id \
         WHERE c.installation_id = ? \
         ORDER BY c.name, s.name, v.version",
    )
    .bind(installation_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let required_tools = parse_manifest(&row.manifest, &row.objective)
                .map(|(tools, _)| tools)
                .unwrap_or_default();
            SkillLibraryEntry {
                skill_id: row.skill_id,
                name: row.name,
                objective: row.objective,
                company_id: row.company_id,
                company_name: row.company_name,
                version: row.version,
                status: row.status,
                required_tools,
                manifest: row.manifest,
            }
        })
        .collect())
}

/// Vínculo de habilidade de um funcionário, para a tela de Administração.
#[derive(Debug, Clone, Serialize)]
pub struct EmployeeSkillAssignment {
    /// Identificador da habilidade.
    pub skill_id: String,
    /// Nome da habilidade.
    pub name: String,
    /// Objetivo declarado.
    pub objective: String,
    /// Versão vinculada.
    pub version: i64,
    /// Estado atual da versão vinculada.
    pub status: String,
    /// Origem do vínculo (`hiring` ou `training`).
    pub origin: String,
    /// Justificativa registrada no vínculo.
    pub justification: String,
    /// Instante da atribuição.
    pub assigned_at: String,
    /// `true` quando a versão está publicada e a cadeia está ativa:
    /// é o vínculo que a execução realmente aplica.
    pub active: bool,
}

#[derive(sqlx::FromRow)]
struct AssignmentRow {
    skill_id: String,
    name: String,
    objective: String,
    version: i64,
    status: String,
    origin: String,
    justification: String,
    assigned_at: String,
    active: bool,
}

/// Lista os vínculos de um funcionário no escopo instalação + empresa.
///
/// Funcionário fora da instalação (ou inexistente) retorna erro
/// genérico de validação, sem vazar existência em outro escopo.
pub async fn list_employee_skills(
    pool: &SqlitePool,
    installation_id: &str,
    employee_id: &str,
) -> Result<Vec<EmployeeSkillAssignment>> {
    let in_scope: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE e.id = ? AND c.installation_id = ?",
    )
    .bind(employee_id)
    .bind(installation_id)
    .fetch_one(pool)
    .await?;
    if in_scope != 1 {
        return Err(TinaError::Validation(
            "funcionário não encontrado nesta instalação".into(),
        ));
    }
    let rows: Vec<AssignmentRow> = sqlx::query_as(
        "SELECT a.skill_id, s.name, s.objective, a.version, v.status, a.origin, \
                a.justification, a.assigned_at, \
                (v.status = 'published' AND e.status = 'active' AND p.status = 'active' \
                 AND d.status = 'active' AND c.status = 'active' AND s.company_id = c.id) AS active \
         FROM skill_assignments a \
         JOIN skills s ON s.id = a.skill_id \
         JOIN skill_versions v ON v.skill_id = a.skill_id AND v.version = a.version \
         JOIN employees e ON e.id = a.employee_id \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE a.employee_id = ? AND c.installation_id = ? \
         ORDER BY s.name, a.skill_id",
    )
    .bind(employee_id)
    .bind(installation_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| EmployeeSkillAssignment {
            skill_id: row.skill_id,
            name: row.name,
            objective: row.objective,
            version: row.version,
            status: row.status,
            origin: row.origin,
            justification: row.justification,
            assigned_at: row.assigned_at,
            active: row.active,
        })
        .collect())
}

fn validate_text(value: &str, label: &str, max_chars: usize) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        return Err(TinaError::Validation(format!(
            "{label} inválido: informe um texto de até {max_chars} caracteres"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Valida o manifesto declarado pelo proprietário antes da escrita:
/// JSON objeto, `required_tools` (quando presente) só com ferramentas
/// delegáveis do catálogo, e texto de procedimento com teto. O banco
/// revalida `json_valid`; aqui a validação é semântica e fail-closed.
fn validate_manifest(manifest: &str) -> Result<String> {
    if manifest.len() > 32_768 {
        return Err(TinaError::Validation("manifesto extenso demais".into()));
    }
    let value: Value = serde_json::from_str(manifest)
        .map_err(|_| TinaError::Validation("manifesto deve ser JSON válido".into()))?;
    let object = value
        .as_object()
        .ok_or_else(|| TinaError::Validation("manifesto deve ser um objeto JSON".into()))?;
    if let Some(tools) = object.get("required_tools") {
        let items = tools.as_array().ok_or_else(|| {
            TinaError::Validation("required_tools deve ser uma lista de ferramentas".into())
        })?;
        if items.len() > MAX_REQUIRED_TOOLS {
            return Err(TinaError::Validation(
                "required_tools excede o limite de ferramentas".into(),
            ));
        }
        for item in items {
            let key = item.as_str().ok_or_else(|| {
                TinaError::Validation("required_tools deve listar nomes de ferramentas".into())
            })?;
            if !super::tool_access::is_assignable_tool(key) {
                return Err(TinaError::Validation(format!(
                    "ferramenta requerida fora do catálogo delegável: {key}"
                )));
            }
        }
    }
    if let Some(steps) = object.get("steps") {
        let items = steps
            .as_array()
            .ok_or_else(|| TinaError::Validation("steps deve ser uma lista de passos".into()))?;
        if items.len() > 64 || items.iter().any(|step| step.as_str().is_none()) {
            return Err(TinaError::Validation(
                "steps deve listar até 64 passos em texto".into(),
            ));
        }
    }
    Ok(serde_json::to_string(&value).expect("JSON validado serializa"))
}

/// Registra o evento organizacional de uma escrita de habilidades na
/// mesma transação da escrita (padrão de `tool_access`).
async fn audit_skill_write(
    tx: &mut Transaction<'_, Sqlite>,
    installation_id: &str,
    company_id: &str,
    entity_id: &str,
    action: &str,
    owner_id: &str,
    metadata: Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO organizational_audit_events(id,installation_id,company_id,entity_type,entity_id,action,outcome,actor_type,actor_id,metadata_json) \
         VALUES (?,?,?,'skill',?,?, 'success','owner',?,?)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(installation_id)
    .bind(company_id)
    .bind(entity_id)
    .bind(action)
    .bind(owner_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Empresa ativa da instalação, para escritas da biblioteca.
async fn company_in_scope(
    tx: &mut Transaction<'_, Sqlite>,
    installation_id: &str,
    company_id: &str,
) -> Result<()> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM companies WHERE id = ? AND installation_id = ? AND status = 'active'",
    )
    .bind(company_id)
    .bind(installation_id)
    .fetch_one(&mut **tx)
    .await?;
    if count != 1 {
        return Err(TinaError::Validation(
            "empresa não encontrada nesta instalação".into(),
        ));
    }
    Ok(())
}

/// Cria uma habilidade (sem versões) na empresa indicada.
#[allow(clippy::too_many_arguments)]
pub async fn create_skill(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    company_id: &str,
    name: &str,
    objective: &str,
    session_guard: SessionGuard<'_>,
) -> Result<String> {
    let name = validate_text(name, "nome da habilidade", 200)?;
    let objective = validate_text(objective, "objetivo da habilidade", 1_000)?;
    let skill_id = Uuid::new_v4().to_string();
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    company_in_scope(&mut tx, installation_id, company_id).await?;
    sqlx::query("INSERT INTO skills (id, company_id, name, objective) VALUES (?,?,?,?)")
        .bind(&skill_id)
        .bind(company_id)
        .bind(&name)
        .bind(&objective)
        .execute(&mut *tx)
        .await?;
    audit_skill_write(
        &mut tx,
        installation_id,
        company_id,
        &skill_id,
        "skill_create",
        owner_id,
        json!({"name": name}),
    )
    .await?;
    commit_owner_write_checked(tx, installation_id, session_guard).await?;
    Ok(skill_id)
}

/// Cria a próxima versão de uma habilidade, sempre em `draft`
/// (o ciclo de vida do banco impõe o nascimento em rascunho).
pub async fn create_skill_version(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    skill_id: &str,
    manifest: &str,
    session_guard: SessionGuard<'_>,
) -> Result<i64> {
    let manifest = validate_manifest(manifest)?;
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    let company_id: Option<String> = sqlx::query_scalar(
        "SELECT s.company_id FROM skills s JOIN companies c ON c.id = s.company_id \
         WHERE s.id = ? AND c.installation_id = ? AND c.status = 'active'",
    )
    .bind(skill_id)
    .bind(installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let company_id = company_id.ok_or_else(|| {
        TinaError::Validation("habilidade não encontrada nesta instalação".into())
    })?;
    let version: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(version), 0) + 1 FROM skill_versions WHERE skill_id = ?",
    )
    .bind(skill_id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO skill_versions (skill_id, version, manifest, status) VALUES (?,?,?,'draft')",
    )
    .bind(skill_id)
    .bind(version)
    .bind(&manifest)
    .execute(&mut *tx)
    .await?;
    audit_skill_write(
        &mut tx,
        installation_id,
        &company_id,
        skill_id,
        "skill_version_create",
        owner_id,
        json!({"version": version}),
    )
    .await?;
    commit_owner_write_checked(tx, installation_id, session_guard).await?;
    Ok(version)
}

/// Avança o ciclo de vida de uma versão (`draft` → `validated` →
/// `published` → `retired`). Transições inválidas são rejeitadas
/// pelos triggers do banco e traduzidas em erro de validação.
pub async fn transition_skill_version(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    skill_id: &str,
    version: i64,
    target_status: &str,
    session_guard: SessionGuard<'_>,
) -> Result<()> {
    if !matches!(target_status, "validated" | "published" | "retired") {
        return Err(TinaError::Validation(
            "estado de destino inválido para a versão".into(),
        ));
    }
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT s.company_id, v.status FROM skill_versions v \
         JOIN skills s ON s.id = v.skill_id \
         JOIN companies c ON c.id = s.company_id \
         WHERE v.skill_id = ? AND v.version = ? AND c.installation_id = ?",
    )
    .bind(skill_id)
    .bind(version)
    .bind(installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (company_id, current) = row.ok_or_else(|| {
        TinaError::Validation("versão de habilidade não encontrada nesta instalação".into())
    })?;
    let valid = matches!(
        (current.as_str(), target_status),
        ("draft", "validated") | ("validated", "published") | ("published", "retired")
    );
    if !valid {
        return Err(TinaError::Validation(format!(
            "transição inválida: versão {current} não pode virar {target_status}"
        )));
    }
    let updated = sqlx::query(
        "UPDATE skill_versions SET status = ? WHERE skill_id = ? AND version = ? AND status = ?",
    )
    .bind(target_status)
    .bind(skill_id)
    .bind(version)
    .bind(&current)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(TinaError::Validation(
            "versão alterada concorrentemente; tente novamente".into(),
        ));
    }
    audit_skill_write(
        &mut tx,
        installation_id,
        &company_id,
        skill_id,
        "skill_version_transition",
        owner_id,
        json!({"version": version, "from": current, "to": target_status}),
    )
    .await?;
    commit_owner_write_checked(tx, installation_id, session_guard).await
}

/// Vincula uma versão **publicada** a um funcionário (origem
/// `training`). Escopo, publicação e cadeia ativa são conferidos na
/// consulta e de novo pelos triggers do banco; divergência retorna
/// erro de validação genérico, sem vazar outro escopo.
#[allow(clippy::too_many_arguments)]
pub async fn assign_employee_skill(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    employee_id: &str,
    skill_id: &str,
    version: i64,
    justification: &str,
    session_guard: SessionGuard<'_>,
) -> Result<()> {
    let justification = validate_text(justification, "justificativa do vínculo", 1_000)?;
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    let company_id: Option<String> = sqlx::query_scalar(
        "SELECT c.id FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         JOIN skills s ON s.company_id = c.id \
         JOIN skill_versions v ON v.skill_id = s.id \
         WHERE e.id = ? AND c.installation_id = ? AND s.id = ? AND v.version = ? \
           AND v.status = 'published' \
           AND e.status = 'active' AND p.status = 'active' \
           AND d.status = 'active' AND c.status = 'active'",
    )
    .bind(employee_id)
    .bind(installation_id)
    .bind(skill_id)
    .bind(version)
    .fetch_optional(&mut *tx)
    .await?;
    let company_id = company_id.ok_or_else(|| {
        TinaError::Validation(
            "vínculo inválido: confira funcionário ativo, versão publicada e mesma empresa".into(),
        )
    })?;
    // Troca de versão é remover e recriar (o banco proíbe UPDATE no
    // vínculo): a remoção e a nova atribuição acontecem na mesma
    // transação, passando novamente pelos guards de INSERT.
    sqlx::query("DELETE FROM skill_assignments WHERE employee_id = ? AND skill_id = ?")
        .bind(employee_id)
        .bind(skill_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO skill_assignments (employee_id, skill_id, version, origin, justification) \
         VALUES (?,?,?,'training',?)",
    )
    .bind(employee_id)
    .bind(skill_id)
    .bind(version)
    .bind(&justification)
    .execute(&mut *tx)
    .await?;
    audit_skill_write(
        &mut tx,
        installation_id,
        &company_id,
        employee_id,
        "skill_assign",
        owner_id,
        json!({"skill_id": skill_id, "version": version}),
    )
    .await?;
    commit_owner_write_checked(tx, installation_id, session_guard).await
}

/// Remove o vínculo de uma habilidade do funcionário. A remoção é
/// imediata: a próxima execução (e a revalidação de uma execução em
/// andamento) já não aplica a habilidade.
pub async fn unassign_employee_skill(
    pool: &SqlitePool,
    installation_id: &str,
    owner_id: &str,
    employee_id: &str,
    skill_id: &str,
    session_guard: SessionGuard<'_>,
) -> Result<()> {
    let mut tx = begin_owner_write(pool, installation_id, owner_id).await?;
    let company_id: Option<String> = sqlx::query_scalar(
        "SELECT c.id FROM employees e \
         JOIN positions p ON p.id = e.position_id \
         JOIN departments d ON d.id = p.department_id \
         JOIN companies c ON c.id = d.company_id \
         WHERE e.id = ? AND c.installation_id = ?",
    )
    .bind(employee_id)
    .bind(installation_id)
    .fetch_optional(&mut *tx)
    .await?;
    let company_id = company_id.ok_or_else(|| {
        TinaError::Validation("funcionário não encontrado nesta instalação".into())
    })?;
    let removed =
        sqlx::query("DELETE FROM skill_assignments WHERE employee_id = ? AND skill_id = ?")
            .bind(employee_id)
            .bind(skill_id)
            .execute(&mut *tx)
            .await?;
    if removed.rows_affected() != 1 {
        return Err(TinaError::Validation(
            "vínculo de habilidade não encontrado para este funcionário".into(),
        ));
    }
    audit_skill_write(
        &mut tx,
        installation_id,
        &company_id,
        employee_id,
        "skill_unassign",
        owner_id,
        json!({"skill_id": skill_id}),
    )
    .await?;
    commit_owner_write_checked(tx, installation_id, session_guard).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_steps_and_required_tools_are_parsed() {
        let (tools, procedure) = parse_manifest(
            r#"{"steps":["abrir relatório","conferir totais"],"required_tools":["list_positions"]}"#,
            "Objetivo",
        )
        .unwrap();
        assert_eq!(tools, vec!["list_positions".to_string()]);
        assert_eq!(procedure, "1. abrir relatório\n2. conferir totais");
    }

    #[test]
    fn malformed_required_tools_makes_skill_unusable() {
        assert!(parse_manifest(r#"{"required_tools":"list_positions"}"#, "Obj").is_none());
        assert!(parse_manifest(r#"{"required_tools":[42]}"#, "Obj").is_none());
        assert!(parse_manifest("não é json", "Obj").is_none());
        assert!(parse_manifest("[1,2]", "Obj").is_none());
    }

    #[test]
    fn non_text_steps_make_manifest_unreadable() {
        // A leitura segue a regra da escrita: passo não-texto não é
        // filtrado em silêncio (procedimento parcial silencioso).
        assert!(parse_manifest(r#"{"steps":["ok",42]}"#, "Obj").is_none());
        assert!(parse_manifest(r#"{"steps":[null]}"#, "Obj").is_none());
        assert!(parse_manifest(r#"{"steps":[{"passo":"x"}]}"#, "Obj").is_none());
        let (_, procedure) = parse_manifest(r#"{"steps":[" um ","","dois"]}"#, "Obj").unwrap();
        assert_eq!(procedure, "1. um\n2. dois");
    }

    #[test]
    fn manifest_without_procedure_falls_back_to_objective() {
        let (tools, procedure) = parse_manifest("{}", "Atender clientes").unwrap();
        assert!(tools.is_empty());
        assert_eq!(procedure, "Atender clientes");
    }

    #[test]
    fn guidance_states_skills_do_not_grant_permissions() {
        let skill = ActiveSkill {
            skill_id: "s1".into(),
            version: 2,
            name: "Atendimento".into(),
            objective: "Atender".into(),
            procedure: "1. cumprimentar".into(),
            required_tools: vec![],
            content_digest: "d".into(),
        };
        let block = guidance_block(&[skill]).unwrap();
        assert!(block.contains("NÃO concedem"));
        assert!(block.contains("Atendimento (versão 2)"));
        assert!(guidance_block(&[]).is_none());
    }

    #[test]
    fn guidance_truncation_reports_only_displayed_skills() {
        let make = |index: usize, procedure: String| ActiveSkill {
            skill_id: format!("s{index}"),
            version: 1,
            name: format!("Habilidade {index:02}"),
            objective: "Objetivo".into(),
            procedure,
            required_tools: vec![],
            content_digest: "d".into(),
        };
        // Teto de caracteres: só as exibidas são reportadas.
        let skills: Vec<ActiveSkill> = (1..=5)
            .map(|index| make(index, "x".repeat(1_800)))
            .collect();
        let guidance = build_guidance(&skills);
        assert!(guidance.truncated);
        assert_eq!(guidance.displayed.len(), 4);
        assert!(guidance
            .displayed
            .iter()
            .all(|reference| reference.skill_id != "s5"));
        assert!(guidance.block.unwrap().contains("truncada"));
        // Teto de quantidade: 21 vigentes exibem 20.
        let many: Vec<ActiveSkill> = (1..=21).map(|index| make(index, "passo".into())).collect();
        let guidance = build_guidance(&many);
        assert!(guidance.truncated);
        assert_eq!(guidance.displayed.len(), MAX_SKILLS_PER_RUN);
        // Sem corte: tudo exibido, sem truncamento.
        let guidance = build_guidance(&many[..3]);
        assert!(!guidance.truncated);
        assert_eq!(guidance.displayed.len(), 3);
    }

    #[test]
    fn owner_manifest_validation_rejects_unknown_tools() {
        assert!(validate_manifest(r#"{"required_tools":["list_positions"]}"#).is_ok());
        assert!(validate_manifest(r#"{"required_tools":["shell"]}"#).is_err());
        assert!(validate_manifest(r#"{"required_tools":["assign_tool"]}"#).is_err());
        assert!(validate_manifest("[]").is_err());
    }
}
