-- Tina Platform — migration 027: permissões individuais de agentes (#58)
--
-- Origem: PR #65 (migration 018 na história antiga), renumerada para 027
-- conforme a sequência canônica da issue #87 (comentário 7259411829:
-- 027 = #65). Migration nova e aditiva: não altera 001–012.
--
-- Modelo de segurança:
-- - Concessão explícita por funcionário, ferramenta e escopo de recurso.
--   A correspondência é exata: sem curingas, prefixos ou herança por cargo,
--   habilidade ou modelo. Sem concessão ativa, o acesso é negado.
-- - Uma concessão só é utilizável com a cadeia organizacional ativa
--   (funcionário, cargo, departamento e empresa). Suspensão de qualquer
--   elo bloqueia o uso sem apagar o histórico.
-- - Desligamento (employees.status = 'inactive') revoga todas as concessões
--   ativas na mesma transação.
-- - Concessões são imutáveis e revogações são permanentes: correções exigem
--   revogar e conceder de novo, preservando a trilha.
-- - Concessões e revogações geram eventos em organizational_audit_events
--   (padrão das migrations 009/011/012), com autoria apenas do contexto
--   transacional verificado; sem contexto, o autor permanece NULL.

CREATE TABLE IF NOT EXISTS agent_permission_grants (
    id TEXT PRIMARY KEY NOT NULL,
    employee_id TEXT NOT NULL REFERENCES employees(id),
    tool TEXT NOT NULL
        CHECK (length(trim(tool, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
               AND tool = trim(tool, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
               AND tool <> '*'),
    resource_scope TEXT NOT NULL
        CHECK (length(trim(resource_scope, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
               AND resource_scope = trim(resource_scope, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
               AND resource_scope <> '*'),
    approved_by TEXT NOT NULL
        CHECK (length(trim(approved_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
               AND approved_by = trim(approved_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
               AND approved_by <> '*'),
    granted_at TEXT NOT NULL DEFAULT (datetime('now')),
    revoked_at TEXT,
    CHECK (revoked_at IS NULL OR revoked_at >= granted_at)
);

-- No máximo uma concessão ativa por (funcionário, ferramenta, escopo).
CREATE UNIQUE INDEX IF NOT EXISTS agent_permission_active
    ON agent_permission_grants (employee_id, tool, resource_scope)
    WHERE revoked_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_agent_permission_grants_employee
    ON agent_permission_grants (employee_id, granted_at);

-- Desligamento revoga imediatamente todas as concessões ativas.
CREATE TRIGGER IF NOT EXISTS agent_permissions_revoke
AFTER UPDATE OF status ON employees
WHEN NEW.status = 'inactive'
BEGIN
    UPDATE agent_permission_grants
    SET revoked_at = datetime('now')
    WHERE employee_id = NEW.id AND revoked_at IS NULL;
END;

-- Concessão exige a cadeia organizacional completa ativa.
CREATE TRIGGER IF NOT EXISTS agent_permission_active_chain
BEFORE INSERT ON agent_permission_grants
WHEN NOT EXISTS (
    SELECT 1
    FROM employees e
    JOIN positions p ON p.id = e.position_id
    JOIN departments d ON d.id = p.department_id
    JOIN companies c ON c.id = d.company_id
    WHERE e.id = NEW.employee_id
      AND e.status = 'active'
      AND p.status = 'active'
      AND d.status = 'active'
      AND c.status = 'active'
)
BEGIN
    SELECT RAISE(ABORT, 'inactive organizational chain');
END;

-- Concessão é imutável: apenas revoked_at pode mudar, uma única vez.
CREATE TRIGGER IF NOT EXISTS agent_permission_immutable
BEFORE UPDATE OF id, employee_id, tool, resource_scope, approved_by, granted_at
    ON agent_permission_grants
BEGIN
    SELECT RAISE(ABORT, 'grant is immutable');
END;

CREATE TRIGGER IF NOT EXISTS agent_permission_no_reactivate
BEFORE UPDATE OF revoked_at ON agent_permission_grants
WHEN OLD.revoked_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'revocation is permanent');
END;

CREATE TRIGGER IF NOT EXISTS agent_permission_preserve
BEFORE DELETE ON agent_permission_grants
BEGIN
    SELECT RAISE(ABORT, 'preserve grant history');
END;

-- Visão de autorização: somente concessões ativas de cadeias ativas,
-- isoladas por instalação através da empresa do funcionário.
CREATE VIEW IF NOT EXISTS active_agent_permissions AS
SELECT
    g.id,
    g.employee_id,
    g.tool,
    g.resource_scope,
    g.approved_by,
    g.granted_at,
    g.revoked_at,
    c.installation_id,
    c.id AS company_id
FROM agent_permission_grants g
JOIN employees e ON e.id = g.employee_id
JOIN positions p ON p.id = e.position_id
JOIN departments d ON d.id = p.department_id
JOIN companies c ON c.id = d.company_id
WHERE g.revoked_at IS NULL
  AND e.status = 'active'
  AND p.status = 'active'
  AND d.status = 'active'
  AND c.status = 'active';

-- Auditoria de concessões (padrão 009/011/012): evento atômico na mesma
-- transação, autor somente do contexto transacional verificado.
CREATE TRIGGER IF NOT EXISTS audit_agent_permission_granted
AFTER INSERT ON agent_permission_grants
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (
      lower(hex(randomblob(16))),
      (SELECT c.installation_id FROM employees e
         JOIN positions p ON p.id = e.position_id
         JOIN departments d ON d.id = p.department_id
         JOIN companies c ON c.id = d.company_id
        WHERE e.id = NEW.employee_id),
      (SELECT d.company_id FROM employees e
         JOIN positions p ON p.id = e.position_id
         JOIN departments d ON d.id = p.department_id
        WHERE e.id = NEW.employee_id),
      'agent_permission_grant', NEW.id, 'granted', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = (SELECT c.installation_id FROM employees e
           JOIN positions p ON p.id = e.position_id
           JOIN departments d ON d.id = p.department_id
           JOIN companies c ON c.id = d.company_id
          WHERE e.id = NEW.employee_id)),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = (SELECT c.installation_id FROM employees e
           JOIN positions p ON p.id = e.position_id
           JOIN departments d ON d.id = p.department_id
           JOIN companies c ON c.id = d.company_id
          WHERE e.id = NEW.employee_id)),
      json_object('employee_id', NEW.employee_id, 'tool', NEW.tool,
                  'resource_scope', NEW.resource_scope,
                  'approved_by', NEW.approved_by));
END;

-- Auditoria de revogações, incluindo as disparadas pelo desligamento.
CREATE TRIGGER IF NOT EXISTS audit_agent_permission_revoked
AFTER UPDATE OF revoked_at ON agent_permission_grants
WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (
      lower(hex(randomblob(16))),
      (SELECT c.installation_id FROM employees e
         JOIN positions p ON p.id = e.position_id
         JOIN departments d ON d.id = p.department_id
         JOIN companies c ON c.id = d.company_id
        WHERE e.id = NEW.employee_id),
      (SELECT d.company_id FROM employees e
         JOIN positions p ON p.id = e.position_id
         JOIN departments d ON d.id = p.department_id
        WHERE e.id = NEW.employee_id),
      'agent_permission_grant', NEW.id, 'revoked', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = (SELECT c.installation_id FROM employees e
           JOIN positions p ON p.id = e.position_id
           JOIN departments d ON d.id = p.department_id
           JOIN companies c ON c.id = d.company_id
          WHERE e.id = NEW.employee_id)),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = (SELECT c.installation_id FROM employees e
           JOIN positions p ON p.id = e.position_id
           JOIN departments d ON d.id = p.department_id
           JOIN companies c ON c.id = d.company_id
          WHERE e.id = NEW.employee_id)),
      json_object('employee_id', NEW.employee_id, 'tool', NEW.tool,
                  'resource_scope', NEW.resource_scope,
                  'approved_by', NEW.approved_by));
END;
