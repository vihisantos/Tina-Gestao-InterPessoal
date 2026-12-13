-- Perfis NVIDIA aprovados são separados do valor provisório legado.
-- A aprovação é vinculada ao proprietário e ao contexto organizacional
-- observado no momento da aprovação. O executor deve negar por padrão se
-- não houver um registro compatível com o cargo atual.
--
-- Sequência canônica definida por Vitor na Issue #87: 013-021 pertencem à
-- pilha #73/#74, 022 ao #51, 023 à migration do #53 (mesma tabela, com
-- conteúdo idêntico a este) e 032 a esta migration do #96. As cláusulas
-- IF NOT EXISTS fazem desta definição uma guarda sem efeito quando a 023 já
-- foi aplicada; o SQL é mantido idêntico de propósito para que a ordem de
-- integração não altere o resultado.

CREATE TABLE IF NOT EXISTS agent_model_profiles (
    employee_id TEXT NOT NULL REFERENCES employees(id) ON DELETE CASCADE,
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
    -- A revisão é monotônica por contexto organizacional
    -- (employee_id, installation_id, owner_uuid): uma transferência do
    -- funcionário para outra instalação começa novamente em 1 sem colidir
    -- com o histórico da instalação anterior, e nenhum contexto pode
    -- sobrescrever a revisão de outro.
    UNIQUE(employee_id, installation_id, owner_uuid, revision)
);

-- A aprovação não pode capturar uma hierarquia forjada ou cruzar instalações.
-- As FKs individuais garantem existência, mas não garantem que os IDs formem
-- uma cadeia coerente; estes gatilhos tornam essa invariável explícita.
CREATE TRIGGER IF NOT EXISTS agent_model_profiles_validate_context_insert
BEFORE INSERT ON agent_model_profiles
BEGIN
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1
        FROM employees e
        JOIN positions p ON p.id = e.position_id
        JOIN departments d ON d.id = p.department_id
        JOIN companies c ON c.id = d.company_id
        JOIN installations i ON i.id = c.installation_id
        WHERE e.id = NEW.employee_id
          AND e.position_id = NEW.position_id_at_approval
          AND p.department_id = NEW.department_id_at_approval
          AND d.company_id = NEW.company_id_at_approval
          AND c.installation_id = NEW.installation_id
          AND i.owner_uuid = NEW.owner_uuid
    ) THEN RAISE(ABORT, 'perfil NVIDIA fora do contexto organizacional') END;
END;

CREATE TRIGGER IF NOT EXISTS agent_model_profiles_validate_context_update
BEFORE UPDATE OF employee_id, installation_id, company_id_at_approval,
    department_id_at_approval, position_id_at_approval, owner_uuid
ON agent_model_profiles
BEGIN
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1
        FROM employees e
        JOIN positions p ON p.id = e.position_id
        JOIN departments d ON d.id = p.department_id
        JOIN companies c ON c.id = d.company_id
        JOIN installations i ON i.id = c.installation_id
        WHERE e.id = NEW.employee_id
          AND e.position_id = NEW.position_id_at_approval
          AND p.department_id = NEW.department_id_at_approval
          AND d.company_id = NEW.company_id_at_approval
          AND c.installation_id = NEW.installation_id
          AND i.owner_uuid = NEW.owner_uuid
    ) THEN RAISE(ABORT, 'perfil NVIDIA fora do contexto organizacional') END;
END;

-- Auditoria organizacional: aprovação de modelo é concessão de permissão
-- (ManagePermissions) e deve gerar evento de sucesso na mesma transação,
-- seguindo o padrão das migrations 009/011/012. A autoria vem do contexto
-- transacional `organizational_audit_actor_context`, inserido pelo backend
-- autorizado; sem contexto, o evento é registrado sem atribuir autor.
-- Tentativas negadas (sessão bloqueada) são registradas pelo backend via
-- `record_denied_owner_audit_write`, fora da transação de negócio.
-- Gatilho idêntico ao da migration 023 (regra de simetria registrada em
-- docs/integrity/MIGRATION-023-032-AGENT-MODEL-PROFILES.md): um banco que
-- receba somente a 032 também registra o evento de aprovação.
CREATE TRIGGER IF NOT EXISTS audit_agent_model_profiles_insert
AFTER INSERT ON agent_model_profiles
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action, outcome, actor_type, actor_id)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id_at_approval, 'agent_model_profile', NEW.employee_id, 'approved', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context WHERE installation_id = NEW.installation_id));
END;

CREATE INDEX IF NOT EXISTS idx_agent_model_profiles_installation
    ON agent_model_profiles(installation_id);

CREATE INDEX IF NOT EXISTS idx_agent_model_profiles_context
    ON agent_model_profiles(company_id_at_approval, department_id_at_approval, position_id_at_approval);

CREATE UNIQUE INDEX IF NOT EXISTS ux_installations_id_owner_uuid
    ON installations(id, owner_uuid);

-- Sem perfil aprovado e compatível com o cargo atual, o agente não deve executar tarefas.
-- Uma transferência de cargo/departamento/empresa invalida o perfil até nova aprovação.
CREATE VIEW IF NOT EXISTS approved_active_agent_models AS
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
-- `employees.status` é a fonte de verdade desde a migration 004; `is_active`
-- é apenas um espelho sem trigger de sincronização.
WHERE e.status = 'active'
  AND a.revision = (
      SELECT MAX(b.revision)
      FROM agent_model_profiles b
      WHERE b.employee_id = a.employee_id
        AND b.installation_id = a.installation_id
        AND b.owner_uuid = a.owner_uuid
  )
  AND p.status = 'active'
  AND d.status = 'active'
  AND c.status = 'active';
