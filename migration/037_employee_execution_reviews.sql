-- Tina Platform — migration 037: revisão do responsável na execução
-- (issue #158).
--
-- O gate de revisão do executor retém o resultado de um trabalho
-- bem-sucedido de forma durável enquanto o funcionário aguarda a
-- decisão do responsável (`awaiting_approval`, migration 031). Sem
-- esta tabela, o resultado retido viveria só na memória do processo:
-- um reinício o perderia ou, pior, o entregaria sem decisão.
--
-- Cada linha é uma revisão de execução:
-- - escopo completo no instante da retenção (instalação, empresa,
--   funcionário, tarefa, delegação vinculada quando houver);
-- - o pedido de execução que produziu o resultado (solicitante,
--   delegante, ação, recurso, modelo e versão), para o evento
--   assinado da decisão ser reconstruído sem depender de memória;
-- - o conteúdo retido (JSON do resultado entregável) e dois digests:
--   `retained_digest` (SHA-256 do JSON retido, conferido pelo
--   backend a cada leitura de entrega) e `payload_digest` (digest
--   minimizado antes/depois, o mesmo que o evento assinado
--   `executed`/`denied` da decisão carrega);
-- - o ciclo de decisão: `pending` → `deciding` → `approved` |
--   `rejected`, com `deciding` → `pending` apenas como reversão de
--   uma decisão abortada antes do evento assinado. `pending` →
--   `rejected` é o encerramento pelo sistema (suspensão, desligamento
--   ou aprovação tardia com funcionário bloqueado): fail-closed,
--   sem entrega.
--
-- Regras impostas no banco (defesa em profundidade sobre o backend):
-- - no máximo uma revisão ativa (`pending`/`deciding`) por
--   funcionário e uma revisão por tarefa (índices únicos);
-- - a revisão só nasce com o funcionário em `awaiting_approval` e
--   com escopo/delegação conferidos contra a cadeia real;
-- - conteúdo, digests, escopo e pedido são imutáveis; UPDATE só
--   realiza as transições de decisão acima; DELETE é rejeitado;
--   INSERT OR REPLACE sobre a PK é rejeitado;
-- - sair de `awaiting_approval` para `working`/`available` com
--   revisão `pending` é rejeitado (trigger sobre
--   `employee_operational_events`): a fila de aprovação não fura a
--   decisão da revisão — decidir passa por `deciding`;
-- - criação e decisão geram eventos na trilha organizacional
--   (migrations 009/011/012), sem copiar o conteúdo retido para os
--   metadados.
--
-- Migration aditiva: cria tabela, índices e triggers; nenhum dado
-- existente é alterado. `installation_id`/`company_id` são snapshots
-- de escopo sem FK, no padrão da migration 031; a validação é feita
-- por trigger contra a cadeia real do funcionário.

CREATE TABLE IF NOT EXISTS employee_execution_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    installation_id TEXT NOT NULL,
    company_id TEXT NOT NULL,
    employee_id TEXT NOT NULL REFERENCES employees(id) ON DELETE RESTRICT,
    task_id TEXT NOT NULL,
    delegation_id TEXT REFERENCES delegations(id) ON DELETE RESTRICT,
    requester_id TEXT NOT NULL,
    delegator_id TEXT,
    action TEXT NOT NULL CHECK (length(trim(action)) > 0),
    resource_type TEXT NOT NULL CHECK (length(trim(resource_type)) > 0),
    resource_id TEXT NOT NULL CHECK (length(trim(resource_id)) > 0),
    model_id TEXT NOT NULL CHECK (length(trim(model_id)) > 0),
    model_version TEXT NOT NULL CHECK (length(trim(model_version)) > 0),
    retained_content_json TEXT NOT NULL CHECK (json_valid(retained_content_json)),
    retained_digest TEXT NOT NULL CHECK (length(retained_digest) = 64),
    payload_digest TEXT NOT NULL CHECK (length(payload_digest) = 64),
    state TEXT NOT NULL CHECK (state IN ('pending', 'deciding', 'approved', 'rejected')),
    decision_reason TEXT,
    decided_by TEXT,
    audit_event_id TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    decided_at TEXT,
    CHECK (
        state IN ('pending', 'deciding')
        OR (
            decision_reason IS NOT NULL
            AND length(trim(decision_reason)) > 0
            AND decided_by IS NOT NULL
            AND decided_at IS NOT NULL
        )
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_execution_reviews_task
    ON employee_execution_reviews(task_id);

CREATE UNIQUE INDEX IF NOT EXISTS idx_execution_reviews_one_active
    ON employee_execution_reviews(employee_id)
    WHERE state IN ('pending', 'deciding');

CREATE INDEX IF NOT EXISTS idx_execution_reviews_scope
    ON employee_execution_reviews(installation_id, company_id, state, created_at);

CREATE INDEX IF NOT EXISTS idx_execution_reviews_employee
    ON employee_execution_reviews(employee_id, created_at);

-- Fecha a substituição via INSERT OR REPLACE / upsert sobre a PK.
CREATE TRIGGER IF NOT EXISTS execution_reviews_no_replace
BEFORE INSERT ON employee_execution_reviews
WHEN NEW.id IS NULL
  OR EXISTS (SELECT 1 FROM employee_execution_reviews WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'execution review identity conflict');
END;

-- Escopo e nascimento: a revisão só nasce `pending`, com o funcionário
-- em `awaiting_approval`, escopo batendo com a cadeia real e delegação
-- (quando houver) executada por este funcionário na mesma empresa.
CREATE TRIGGER IF NOT EXISTS execution_reviews_guard_insert
BEFORE INSERT ON employee_execution_reviews
WHEN NEW.state <> 'pending'
  OR NEW.decision_reason IS NOT NULL
  OR NEW.decided_by IS NOT NULL
  OR NEW.decided_at IS NOT NULL
  OR NEW.audit_event_id IS NOT NULL
  OR NOT EXISTS (
        SELECT 1
        FROM employees e
        JOIN positions p ON p.id = e.position_id
        JOIN departments d ON d.id = p.department_id
        JOIN companies c ON c.id = d.company_id
        WHERE e.id = NEW.employee_id
          AND c.installation_id = NEW.installation_id
          AND c.id = NEW.company_id
     )
  OR (NEW.delegation_id IS NOT NULL AND NOT EXISTS (
        SELECT 1
        FROM delegations dg
        JOIN employees delegante ON delegante.id = dg.delegante_id
        JOIN positions dp ON dp.id = delegante.position_id
        JOIN departments dd ON dd.id = dp.department_id
        WHERE dg.id = NEW.delegation_id
          AND dg.delegado_id = NEW.employee_id
          AND dd.company_id = NEW.company_id
     ))
  OR COALESCE((
        SELECT latest.new_state
        FROM employee_operational_events latest
        WHERE latest.employee_id = NEW.employee_id
        ORDER BY latest.rowid DESC
        LIMIT 1
     ), '') <> 'awaiting_approval'
BEGIN
    SELECT RAISE(ABORT, 'execution review scope mismatch');
END;

-- Decisão: UPDATE só realiza as transições do ciclo de decisão e
-- nunca altera escopo, pedido, conteúdo ou digests.
-- - `pending` → `deciding`: abertura da decisão (sem campos de decisão);
-- - `deciding` → `deciding`: apenas gravar `audit_event_id` (uma vez);
-- - `deciding` → `pending`: reversão de decisão abortada antes do
--   evento assinado (exige `audit_event_id` ainda nulo);
-- - `deciding` → `approved`: decisão do proprietário, com motivo,
--   autor e instante, exigindo o evento assinado `executed` desta
--   revisão já vinculado e conferido por inteiro (tarefa, credencial
--   do funcionário e digest de payload) — aprovação sem evento, ou
--   com evento de outra tarefa, é rejeitada no banco;
-- - `deciding` → `rejected`: decisão do proprietário, com motivo,
--   autor e instante;
-- - `pending` → `rejected`: encerramento pelo sistema (fail-closed),
--   com motivo do sistema e sem evento de entrega.
CREATE TRIGGER IF NOT EXISTS execution_reviews_guard_update
BEFORE UPDATE ON employee_execution_reviews
WHEN NEW.id IS NOT OLD.id
  OR NEW.installation_id IS NOT OLD.installation_id
  OR NEW.company_id IS NOT OLD.company_id
  OR NEW.employee_id IS NOT OLD.employee_id
  OR NEW.task_id IS NOT OLD.task_id
  OR NEW.delegation_id IS NOT OLD.delegation_id
  OR NEW.requester_id IS NOT OLD.requester_id
  OR NEW.delegator_id IS NOT OLD.delegator_id
  OR NEW.action IS NOT OLD.action
  OR NEW.resource_type IS NOT OLD.resource_type
  OR NEW.resource_id IS NOT OLD.resource_id
  OR NEW.model_id IS NOT OLD.model_id
  OR NEW.model_version IS NOT OLD.model_version
  OR NEW.retained_content_json IS NOT OLD.retained_content_json
  OR NEW.retained_digest IS NOT OLD.retained_digest
  OR NEW.payload_digest IS NOT OLD.payload_digest
  OR NEW.created_at IS NOT OLD.created_at
  OR NOT (
        (OLD.state = 'pending' AND NEW.state = 'deciding'
            AND NEW.decision_reason IS NULL
            AND NEW.decided_by IS NULL
            AND NEW.decided_at IS NULL
            AND NEW.audit_event_id IS NULL)
        OR (OLD.state = 'deciding' AND NEW.state = 'deciding'
            AND OLD.audit_event_id IS NULL
            AND NEW.audit_event_id IS NOT NULL
            AND NEW.decision_reason IS NULL
            AND NEW.decided_by IS NULL
            AND NEW.decided_at IS NULL)
        OR (OLD.state = 'deciding' AND NEW.state = 'pending'
            AND OLD.audit_event_id IS NULL
            AND NEW.audit_event_id IS NULL
            AND NEW.decision_reason IS NULL
            AND NEW.decided_by IS NULL
            AND NEW.decided_at IS NULL)
        OR (OLD.state = 'deciding' AND NEW.state = 'approved'
            AND NEW.decided_by = 'owner'
            AND NEW.decision_reason IS NOT NULL
            AND length(trim(NEW.decision_reason)) > 0
            AND NEW.decided_at IS NOT NULL
            AND NEW.audit_event_id IS NOT NULL
            AND EXISTS (
                SELECT 1
                FROM agent_audit_events ev
                JOIN agent_credentials cred ON cred.id = ev.credential_id
                WHERE ev.id = NEW.audit_event_id
                  AND ev.task_id = NEW.task_id
                  AND ev.outcome = 'executed'
                  AND cred.employee_id = NEW.employee_id
                  AND lower(hex(ev.payload_digest)) = NEW.payload_digest
            ))
        OR (OLD.state = 'deciding' AND NEW.state = 'rejected'
            AND NEW.decided_by = 'owner'
            AND NEW.decision_reason IS NOT NULL
            AND length(trim(NEW.decision_reason)) > 0
            AND NEW.decided_at IS NOT NULL)
        OR (OLD.state = 'pending' AND NEW.state = 'rejected'
            AND NEW.decided_by = 'system'
            AND NEW.audit_event_id IS NULL
            AND NEW.decision_reason IS NOT NULL
            AND length(trim(NEW.decision_reason)) > 0
            AND NEW.decided_at IS NOT NULL)
        OR (OLD.state = 'deciding' AND NEW.state = 'rejected'
            AND NEW.decided_by = 'system'
            AND NEW.decision_reason IS NOT NULL
            AND length(trim(NEW.decision_reason)) > 0
            AND NEW.decided_at IS NOT NULL)
     )
BEGIN
    SELECT RAISE(ABORT, 'invalid execution review transition');
END;

CREATE TRIGGER IF NOT EXISTS execution_reviews_reject_delete
BEFORE DELETE ON employee_execution_reviews
BEGIN
    SELECT RAISE(ABORT, 'employee_execution_reviews is append-only: DELETE rejected');
END;

-- A fila de aprovação não fura a revisão: com revisão `pending`, o
-- funcionário não sai de `awaiting_approval` para `working` ou
-- `available`. A decisão passa por `deciding` (gravando o evento
-- assinado) antes das transições de aprovação/recusa. Suspensão e
-- desligamento seguem permitidos — e encerram a revisão pelo sistema
-- no backend, sem entrega.
CREATE TRIGGER IF NOT EXISTS operational_events_guard_pending_review
BEFORE INSERT ON employee_operational_events
WHEN NEW.previous_state = 'awaiting_approval'
  AND NEW.new_state IN ('working', 'available')
  AND EXISTS (
        SELECT 1 FROM employee_execution_reviews r
        WHERE r.employee_id = NEW.employee_id AND r.state = 'pending'
     )
BEGIN
    SELECT RAISE(ABORT, 'pending execution review must be decided first');
END;

-- Trilha organizacional (migrations 009/011/012): retenção e decisão
-- geram eventos na mesma transação, com autoria do contexto
-- transacional quando presente e metadados sem o conteúdo retido.
CREATE TRIGGER IF NOT EXISTS audit_execution_reviews_insert
AFTER INSERT ON employee_execution_reviews
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'employee', NEW.employee_id, 'execution_review_requested', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'review_id', NEW.id,
        'task_id', NEW.task_id,
        'delegation_id', NEW.delegation_id,
        'action', NEW.action,
        'resource_type', NEW.resource_type,
        'resource_id', NEW.resource_id,
        'model_id', NEW.model_id,
        'retained_digest', NEW.retained_digest
      ));
END;

CREATE TRIGGER IF NOT EXISTS audit_execution_reviews_decided
AFTER UPDATE OF state ON employee_execution_reviews
WHEN NEW.state IN ('approved', 'rejected') AND OLD.state <> NEW.state
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'employee', NEW.employee_id, 'execution_review_decided',
      CASE WHEN NEW.state = 'approved' THEN 'success' ELSE 'denied' END,
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'review_id', NEW.id,
        'task_id', NEW.task_id,
        'delegation_id', NEW.delegation_id,
        'action', NEW.action,
        'decision', NEW.state,
        'decided_by', NEW.decided_by,
        'decision_reason', NEW.decision_reason,
        'audit_event_id', NEW.audit_event_id
      ));
END;
