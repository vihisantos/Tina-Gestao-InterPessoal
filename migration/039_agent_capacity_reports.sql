-- Tina Platform — migration 039: reporte de incapacidade e
-- escalonamento ao supervisor (issues #31 e #22).
--
-- Quando um funcionário não consegue concluir uma tarefa por falta de
-- competência, ferramenta, permissão de política ou capacidade, ele
-- registra um reporte de incapacidade ao supervisor hierárquico
-- preservando o contexto e o estado da tarefa: não improvisa
-- privilégio, não troca o modelo aprovado e não descarta o trabalho.
-- Indisponibilidade transitória do provedor (rede, limite de taxa,
-- tempo esgotado) é outra classe: vira nova tentativa com espera
-- (retry/backoff) e nunca fundamenta proposta de contratação.
--
-- Cada linha é um reporte:
-- - escopo completo no instante do registro (instalação, empresa,
--   funcionário, supervisor resolvido pela cadeia real quando houver
--   elo elegível — `NULL` significa que a responsabilidade recai
--   sobre o proprietário — e tarefa preservada);
-- - o motivo (`reason_code`) e a classe de tratamento derivada
--   (`handling`): `technical_failure` é transitório
--   (`transient_retry`); `missing_skill`, `missing_tool`,
--   `policy_denied` e `capacity` escalam ao supervisor
--   (`escalated_to_supervisor`). A correspondência é imposta por
--   CHECK: SQL cru não classifica falha transitória como
--   incapacidade nem o contrário;
-- - o resumo de contexto minimizado e as evidências curtas que o
--   funcionário apresentou, com tetos de tamanho;
-- - o ciclo de resolução: `open` → `resolved`, com código de
--   resolução, autor e instante. Resolução `hiring_requested`
--   (fundamento para a etapa seguinte de requisição de contratação
--   da #31) só existe para reporte escalado; reporte transitório
--   nunca fundamenta contratação, também por CHECK.
--
-- Regras impostas no banco (defesa em profundidade sobre o backend):
-- - o reporte só nasce `open`, sem campos de resolução, com o
--   funcionário cadastralmente ativo, operacionalmente apto a estar
--   trabalhando (`available`/`working`/`awaiting_approval`; sem
--   evento operacional, vale `available`, o estado inicial derivado
--   do cadastro) e com escopo conferido contra a cadeia real;
-- - o supervisor, quando presente, é funcionário ativo da mesma
--   empresa, nunca o próprio funcionário; a elegibilidade pela
--   cadeia (primeiro superior apto) é resolvida pelo backend na
--   mesma transação;
-- - no máximo um reporte aberto por funcionário e tarefa (índice
--   único parcial): a tarefa preservada não acumula reportes
--   duplicados enquanto aguarda resolução;
-- - escopo, motivo, classe, contexto e evidências são imutáveis;
--   UPDATE só realiza `open` → `resolved` pelo proprietário, com
--   código de resolução compatível com a classe; DELETE é
--   rejeitado; INSERT OR REPLACE sobre a PK é rejeitado;
-- - registro e resolução geram eventos na trilha organizacional
--   (migrations 009/011/012), sem copiar o resumo de contexto nem
--   as evidências para os metadados.
--
-- Migration aditiva: cria tabela, índices e triggers; nenhum dado
-- existente é alterado. `installation_id`/`company_id` são snapshots
-- de escopo sem FK, no padrão da migration 031; a validação é feita
-- por trigger contra a cadeia real do funcionário. A requisição de
-- contratação e o candidato da #31 são etapa seguinte e não fazem
-- parte desta migration.

CREATE TABLE IF NOT EXISTS agent_capacity_reports (
    id TEXT PRIMARY KEY NOT NULL,
    installation_id TEXT NOT NULL,
    company_id TEXT NOT NULL,
    employee_id TEXT NOT NULL REFERENCES employees(id) ON DELETE RESTRICT,
    supervisor_id TEXT REFERENCES employees(id) ON DELETE RESTRICT,
    task_id TEXT NOT NULL CHECK (
        length(trim(task_id)) > 0 AND length(task_id) <= 128
    ),
    reason_code TEXT NOT NULL CHECK (reason_code IN (
        'missing_skill', 'missing_tool', 'policy_denied',
        'technical_failure', 'capacity'
    )),
    handling TEXT NOT NULL CHECK (handling IN (
        'escalated_to_supervisor', 'transient_retry'
    )),
    context_summary TEXT NOT NULL CHECK (
        length(trim(context_summary)) > 0 AND length(context_summary) <= 2000
    ),
    evidence_json TEXT NOT NULL DEFAULT '[]' CHECK (
        json_valid(evidence_json)
        AND json_type(evidence_json) = 'array'
        AND length(evidence_json) <= 8192
    ),
    state TEXT NOT NULL CHECK (state IN ('open', 'resolved')),
    resolution_code TEXT CHECK (resolution_code IN (
        'reassigned', 'trained', 'tool_granted', 'policy_clarified',
        'hiring_requested', 'retry_succeeded', 'dismissed'
    )),
    resolution_note TEXT CHECK (
        resolution_note IS NULL
        OR (length(trim(resolution_note)) > 0 AND length(resolution_note) <= 1000)
    ),
    resolved_by TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    resolved_at TEXT,
    -- A classe de tratamento é função do motivo: falha técnica
    -- transitória nunca é incapacidade, e incapacidade nunca é
    -- tratada como transitória.
    CHECK (
        (reason_code = 'technical_failure' AND handling = 'transient_retry')
        OR (reason_code <> 'technical_failure'
            AND handling = 'escalated_to_supervisor')
    ),
    -- Ciclo de resolução consistente: aberto não tem resolução;
    -- resolvido tem código, autor e instante.
    CHECK (
        (state = 'open'
            AND resolution_code IS NULL
            AND resolution_note IS NULL
            AND resolved_by IS NULL
            AND resolved_at IS NULL)
        OR (state = 'resolved'
            AND resolution_code IS NOT NULL
            AND resolved_by IS NOT NULL
            AND resolved_at IS NOT NULL)
    ),
    -- Erro transitório não gera proposta de contratação e não é
    -- resolvido por medidas de incapacidade; incapacidade não é
    -- encerrada como se uma nova tentativa tivesse bastado.
    CHECK (
        (handling = 'transient_retry'
            AND (resolution_code IS NULL
                 OR resolution_code IN ('retry_succeeded', 'dismissed')))
        OR (handling = 'escalated_to_supervisor'
            AND (resolution_code IS NULL
                 OR resolution_code IN (
                     'reassigned', 'trained', 'tool_granted',
                     'policy_clarified', 'hiring_requested', 'dismissed'
                 )))
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_capacity_reports_one_open_per_task
    ON agent_capacity_reports(employee_id, task_id)
    WHERE state = 'open';

CREATE INDEX IF NOT EXISTS idx_capacity_reports_scope
    ON agent_capacity_reports(installation_id, company_id, state, created_at);

CREATE INDEX IF NOT EXISTS idx_capacity_reports_supervisor
    ON agent_capacity_reports(supervisor_id, state, created_at);

CREATE INDEX IF NOT EXISTS idx_capacity_reports_employee
    ON agent_capacity_reports(employee_id, created_at);

-- Fecha a substituição via INSERT OR REPLACE / upsert sobre a PK.
CREATE TRIGGER IF NOT EXISTS capacity_reports_no_replace
BEFORE INSERT ON agent_capacity_reports
WHEN NEW.id IS NULL
  OR EXISTS (SELECT 1 FROM agent_capacity_reports WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'capacity report identity conflict');
END;

-- Nascimento: o reporte só nasce aberto, com funcionário ativo e
-- operacionalmente apto, escopo batendo com a cadeia real e
-- supervisor (quando houver) ativo, da mesma empresa e distinto do
-- funcionário. Funcionário suspenso, desligado ou inativo não
-- reporta: quem não pode trabalhar não está executando a tarefa.
CREATE TRIGGER IF NOT EXISTS capacity_reports_guard_insert
BEFORE INSERT ON agent_capacity_reports
WHEN NEW.state <> 'open'
  OR NEW.resolution_code IS NOT NULL
  OR NEW.resolution_note IS NOT NULL
  OR NEW.resolved_by IS NOT NULL
  OR NEW.resolved_at IS NOT NULL
  OR NOT EXISTS (
        SELECT 1
        FROM employees e
        JOIN positions p ON p.id = e.position_id
        JOIN departments d ON d.id = p.department_id
        JOIN companies c ON c.id = d.company_id
        WHERE e.id = NEW.employee_id
          AND e.status = 'active'
          AND c.installation_id = NEW.installation_id
          AND c.id = NEW.company_id
          AND COALESCE((
                SELECT latest.new_state
                FROM employee_operational_events latest
                WHERE latest.employee_id = e.id
                ORDER BY latest.rowid DESC
                LIMIT 1
             ), 'available') IN ('available', 'working', 'awaiting_approval')
     )
  OR (NEW.supervisor_id IS NOT NULL AND (
        NEW.supervisor_id = NEW.employee_id
        OR NOT EXISTS (
            SELECT 1
            FROM employees s
            JOIN positions sp ON sp.id = s.position_id
            JOIN departments sd ON sd.id = sp.department_id
            WHERE s.id = NEW.supervisor_id
              AND s.status = 'active'
              AND sd.company_id = NEW.company_id
        )
     ))
BEGIN
    SELECT RAISE(ABORT, 'capacity report scope mismatch');
END;

-- Resolução: UPDATE só realiza `open` → `resolved` pelo
-- proprietário, com código compatível com a classe (os CHECKs da
-- tabela impõem a compatibilidade) e nunca altera escopo, motivo,
-- classe, contexto, evidências ou o instante do registro.
CREATE TRIGGER IF NOT EXISTS capacity_reports_guard_update
BEFORE UPDATE ON agent_capacity_reports
WHEN NEW.id IS NOT OLD.id
  OR NEW.installation_id IS NOT OLD.installation_id
  OR NEW.company_id IS NOT OLD.company_id
  OR NEW.employee_id IS NOT OLD.employee_id
  OR NEW.supervisor_id IS NOT OLD.supervisor_id
  OR NEW.task_id IS NOT OLD.task_id
  OR NEW.reason_code IS NOT OLD.reason_code
  OR NEW.handling IS NOT OLD.handling
  OR NEW.context_summary IS NOT OLD.context_summary
  OR NEW.evidence_json IS NOT OLD.evidence_json
  OR NEW.created_at IS NOT OLD.created_at
  OR NOT (
        OLD.state = 'open' AND NEW.state = 'resolved'
        AND NEW.resolved_by = 'owner'
        AND NEW.resolution_code IS NOT NULL
        AND NEW.resolved_at IS NOT NULL
     )
BEGIN
    SELECT RAISE(ABORT, 'invalid capacity report transition');
END;

CREATE TRIGGER IF NOT EXISTS capacity_reports_reject_delete
BEFORE DELETE ON agent_capacity_reports
BEGIN
    SELECT RAISE(ABORT, 'agent_capacity_reports is append-only: DELETE rejected');
END;

-- Trilha organizacional (migrations 009/011/012): registro e
-- resolução geram eventos na mesma transação, com autoria do
-- contexto transacional quando presente e metadados sem o resumo
-- de contexto nem as evidências.
CREATE TRIGGER IF NOT EXISTS audit_capacity_reports_insert
AFTER INSERT ON agent_capacity_reports
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'employee', NEW.employee_id, 'capacity_report_filed', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'report_id', NEW.id,
        'task_id', NEW.task_id,
        'supervisor_id', NEW.supervisor_id,
        'reason_code', NEW.reason_code,
        'handling', NEW.handling
      ));
END;

CREATE TRIGGER IF NOT EXISTS audit_capacity_reports_resolved
AFTER UPDATE OF state ON agent_capacity_reports
WHEN NEW.state = 'resolved' AND OLD.state <> NEW.state
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'employee', NEW.employee_id, 'capacity_report_resolved', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'report_id', NEW.id,
        'task_id', NEW.task_id,
        'supervisor_id', NEW.supervisor_id,
        'reason_code', NEW.reason_code,
        'handling', NEW.handling,
        'resolution_code', NEW.resolution_code,
        'resolved_by', NEW.resolved_by
      ));
END;
