-- Defesa em profundidade do isolamento entre instalações.
--
-- Migration aditiva e forward-only: nenhuma migration publicada é alterada.
-- Não há apagamento, recriação ou "reparo" automático de banco incompatível.
-- O preenchimento de `installation_id` no histórico é apenas o backfill
-- determinístico da instalação já derivada da cadeia funcionário → cargo →
-- departamento → empresa; linhas órfãs permanecem com valor vazio e falham
-- fechado em qualquer leitura/escrita autorizada.
--
-- O aplicativo continua sendo a autoridade de autenticação: estas constraints
-- apenas impedem que um ID de outra instalação seja gravado ou associado a uma
-- sessão de outra instalação, mesmo via chamada indireta.

-- Permite FKs compostas futuras sem depender apenas do ID global da empresa.
CREATE UNIQUE INDEX IF NOT EXISTS uq_companies_id_installation
    ON companies(id, installation_id);

-- Histórico de supervisão passa a registrar explicitamente a instalação.
ALTER TABLE employee_supervisor_history
    ADD COLUMN installation_id TEXT NOT NULL DEFAULT '';

UPDATE employee_supervisor_history
SET installation_id = COALESCE((
    SELECT c.installation_id
    FROM employees e
    JOIN positions p ON e.position_id = p.id
    JOIN departments d ON p.department_id = d.id
    JOIN companies c ON d.company_id = c.id
    WHERE e.id = employee_supervisor_history.employee_id
), '')
WHERE installation_id = '';

CREATE INDEX IF NOT EXISTS idx_employee_supervisor_history_installation
    ON employee_supervisor_history(installation_id, employee_id, created_at);

CREATE TRIGGER IF NOT EXISTS employee_supervisor_history_scope_insert
BEFORE INSERT ON employee_supervisor_history
WHEN NEW.installation_id IS NULL
  OR NEW.installation_id = ''
  OR NOT EXISTS (
      SELECT 1
      FROM employees e
      JOIN positions p ON e.position_id = p.id
      JOIN departments d ON p.department_id = d.id
      JOIN companies c ON d.company_id = c.id
      WHERE e.id = NEW.employee_id AND c.installation_id = NEW.installation_id
  )
  OR (NEW.previous_supervisor_id IS NOT NULL AND NOT EXISTS (
      SELECT 1
      FROM employees e
      JOIN positions p ON e.position_id = p.id
      JOIN departments d ON p.department_id = d.id
      JOIN companies c ON d.company_id = c.id
      WHERE e.id = NEW.previous_supervisor_id AND c.installation_id = NEW.installation_id
  ))
  OR (NEW.new_supervisor_id IS NOT NULL AND NOT EXISTS (
      SELECT 1
      FROM employees e
      JOIN positions p ON e.position_id = p.id
      JOIN departments d ON p.department_id = d.id
      JOIN companies c ON d.company_id = c.id
      WHERE e.id = NEW.new_supervisor_id AND c.installation_id = NEW.installation_id
  ))
BEGIN
    SELECT RAISE(ABORT, 'employee_supervisor_history fora da instalação');
END;

-- Histórico de movimentação passa a registrar explicitamente a instalação.
ALTER TABLE employee_assignment_history
    ADD COLUMN installation_id TEXT NOT NULL DEFAULT '';

UPDATE employee_assignment_history
SET installation_id = COALESCE((
    SELECT c.installation_id
    FROM employees e
    JOIN positions p ON e.position_id = p.id
    JOIN departments d ON p.department_id = d.id
    JOIN companies c ON d.company_id = c.id
    WHERE e.id = employee_assignment_history.employee_id
), '')
WHERE installation_id = '';

CREATE INDEX IF NOT EXISTS idx_employee_assignment_history_installation
    ON employee_assignment_history(installation_id, employee_id, created_at);

CREATE TRIGGER IF NOT EXISTS employee_assignment_history_scope_insert
BEFORE INSERT ON employee_assignment_history
WHEN NEW.installation_id IS NULL
  OR NEW.installation_id = ''
  OR NOT EXISTS (
      SELECT 1
      FROM employees e
      JOIN positions p ON e.position_id = p.id
      JOIN departments d ON p.department_id = d.id
      JOIN companies c ON d.company_id = c.id
      WHERE e.id = NEW.employee_id AND c.installation_id = NEW.installation_id
  )
  OR NOT EXISTS (
      SELECT 1
      FROM positions p
      JOIN departments d ON p.department_id = d.id
      JOIN companies c ON d.company_id = c.id
      WHERE p.id = NEW.previous_position_id
        AND d.id = NEW.previous_department_id
        AND c.installation_id = NEW.installation_id
  )
  OR NOT EXISTS (
      SELECT 1
      FROM positions p
      JOIN departments d ON p.department_id = d.id
      JOIN companies c ON d.company_id = c.id
      WHERE p.id = NEW.new_position_id
        AND d.id = NEW.new_department_id
        AND c.installation_id = NEW.installation_id
  )
BEGIN
    SELECT RAISE(ABORT, 'employee_assignment_history fora da instalação');
END;

-- Propostas e concessões já possuem `installation_id`; o trigger impede que
-- entidades de RH de outra instalação sejam associadas à sessão atual.
CREATE TRIGGER IF NOT EXISTS chat_department_proposals_scope_insert
BEFORE INSERT ON chat_department_proposals
WHEN NOT EXISTS (
    SELECT 1 FROM companies c
    WHERE c.id = NEW.company_id AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'proposta de departamento fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_position_proposals_scope_insert
BEFORE INSERT ON chat_position_proposals
WHEN NOT EXISTS (
    SELECT 1 FROM departments d JOIN companies c ON d.company_id = c.id
    WHERE d.id = NEW.department_id AND c.id = NEW.company_id
      AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'proposta de cargo fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_contract_drafts_scope_insert
BEFORE INSERT ON chat_contract_drafts
WHEN NOT EXISTS (
    SELECT 1 FROM positions p
    JOIN departments d ON p.department_id = d.id
    JOIN companies c ON d.company_id = c.id
    WHERE p.id = NEW.position_id AND d.id = NEW.department_id
      AND c.id = NEW.company_id AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'minuta de contrato fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_tool_access_proposals_scope_insert
BEFORE INSERT ON chat_tool_access_proposals
WHEN NOT EXISTS (
    SELECT 1 FROM employees e
    JOIN positions p ON e.position_id = p.id
    JOIN departments d ON p.department_id = d.id
    JOIN companies c ON d.company_id = c.id
    WHERE e.id = NEW.employee_id AND d.id = NEW.department_id
      AND c.id = NEW.company_id AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'proposta de acesso fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS employee_tool_grants_scope_insert
BEFORE INSERT ON employee_tool_grants
WHEN NOT EXISTS (
    SELECT 1 FROM employees e
    JOIN positions p ON e.position_id = p.id
    JOIN departments d ON p.department_id = d.id
    JOIN companies c ON d.company_id = c.id
    WHERE e.id = NEW.employee_id AND d.id = NEW.department_id
      AND c.id = NEW.company_id AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'concessão de ferramenta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_tool_plan_steps_scope_insert
BEFORE INSERT ON chat_tool_plan_steps
WHEN NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
      AND p.session_id = NEW.session_id
)
BEGIN
    SELECT RAISE(ABORT, 'etapa de plano fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_tool_plan_events_scope_insert
BEFORE INSERT ON chat_tool_plan_events
WHEN NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'evento de plano fora da instalação');
END;

-- `plan_id` nas propostas (migration 022) também precisa pertencer à mesma
-- instalação da proposta, sem editar a migration publicada anteriormente.
CREATE TRIGGER IF NOT EXISTS chat_proposal_plan_scope_insert
BEFORE INSERT ON chat_department_proposals
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da proposta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_organization_proposal_plan_scope_insert
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da proposta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_position_proposal_plan_scope_insert
BEFORE INSERT ON chat_position_proposals
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da proposta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_tool_access_proposal_plan_scope_insert
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da proposta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_contract_draft_plan_scope_insert
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da minuta fora da instalação');
END;
