-- Perfis aprovados são separados do valor provisório legado.
-- A aprovação é vinculada ao proprietário e ao contexto organizacional
-- observado no momento da aprovação. O dispatcher deve negar por padrão se
-- não houver um registro compatível com a posição atual do funcionário.

CREATE TABLE agent_model_profiles (
    employee_id TEXT PRIMARY KEY NOT NULL REFERENCES employees(id) ON DELETE CASCADE,
    installation_id TEXT NOT NULL REFERENCES installations(id) ON DELETE CASCADE,
    company_id_at_approval TEXT NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    department_id_at_approval TEXT NOT NULL REFERENCES departments(id) ON DELETE RESTRICT,
    position_id_at_approval TEXT NOT NULL REFERENCES positions(id) ON DELETE RESTRICT,
    nvidia_model_id TEXT NOT NULL
        CHECK(length(trim(nvidia_model_id)) > 0 AND nvidia_model_id = trim(nvidia_model_id)),
    approved_by TEXT NOT NULL
        CHECK(approved_by = 'owner'),
    owner_uuid TEXT NOT NULL,
    justification TEXT NOT NULL
        CHECK(length(trim(justification)) > 0),
    approved_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    FOREIGN KEY (installation_id, owner_uuid)
        REFERENCES installations(id, owner_uuid),
    UNIQUE(employee_id, revision)
);

CREATE INDEX idx_agent_model_profiles_installation
    ON agent_model_profiles(installation_id);

CREATE INDEX idx_agent_model_profiles_context
    ON agent_model_profiles(company_id_at_approval, department_id_at_approval, position_id_at_approval);

CREATE UNIQUE INDEX IF NOT EXISTS ux_installations_id_owner_uuid
    ON installations(id, owner_uuid);

-- Sem perfil aprovado e compatível com o cargo atual, o agente não deve executar tarefas.
-- Uma transferência de cargo/departamento/empresa invalida o perfil até nova aprovação.
CREATE VIEW approved_active_agent_models AS
SELECT
    a.employee_id,
    a.nvidia_model_id,
    a.revision,
    a.installation_id,
    a.company_id_at_approval,
    a.department_id_at_approval,
    a.position_id_at_approval,
    a.owner_uuid,
    a.approved_at
FROM agent_model_profiles a
JOIN employees e
  ON e.id = a.employee_id
 AND e.position_id = a.position_id_at_approval
JOIN positions p
  ON p.id = a.position_id_at_approval
 AND p.department_id = a.department_id_at_approval
JOIN departments d
  ON d.id = a.department_id_at_approval
 AND d.company_id = a.company_id_at_approval
JOIN companies c
  ON c.id = a.company_id_at_approval
 AND c.installation_id = a.installation_id
JOIN installations i
  ON i.id = a.installation_id
 AND i.owner_uuid = a.owner_uuid
WHERE e.is_active = 1
  AND p.status = 'active'
  AND d.status = 'active'
  AND c.status = 'active';