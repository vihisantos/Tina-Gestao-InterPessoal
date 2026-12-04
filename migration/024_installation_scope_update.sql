-- Fecha a lacuna de UPDATE dos triggers de escopo introduzidos na migration 023.
--
-- Migration aditiva e forward-only: nenhuma migration publicada é alterada.
-- A migration 023 protege INSERTs; esta protege especificamente as colunas de
-- escopo em UPDATEs diretos. Colunas de estado (status, lifecycle_status,
-- decided_at, etc.) continuam atualizáveis normalmente pela aplicação.
-- A autenticação/autorização continua sendo responsabilidade da aplicação:
-- estas constraints são apenas defesa em profundidade.

CREATE TRIGGER IF NOT EXISTS employee_supervisor_history_scope_update
BEFORE UPDATE OF installation_id, employee_id, previous_supervisor_id, new_supervisor_id
ON employee_supervisor_history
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

CREATE TRIGGER IF NOT EXISTS employee_assignment_history_scope_update
BEFORE UPDATE OF installation_id, employee_id, previous_position_id, previous_department_id,
                  new_position_id, new_department_id
ON employee_assignment_history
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

CREATE TRIGGER IF NOT EXISTS chat_department_proposals_scope_update
BEFORE UPDATE OF installation_id, company_id
ON chat_department_proposals
WHEN NOT EXISTS (
    SELECT 1 FROM companies c
    WHERE c.id = NEW.company_id AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'proposta de departamento fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_position_proposals_scope_update
BEFORE UPDATE OF installation_id, company_id, department_id
ON chat_position_proposals
WHEN NOT EXISTS (
    SELECT 1 FROM departments d JOIN companies c ON d.company_id = c.id
    WHERE d.id = NEW.department_id AND c.id = NEW.company_id
      AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'proposta de cargo fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_contract_drafts_scope_update
BEFORE UPDATE OF installation_id, company_id, department_id, position_id
ON chat_contract_drafts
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

CREATE TRIGGER IF NOT EXISTS chat_tool_access_proposals_scope_update
BEFORE UPDATE OF installation_id, employee_id, company_id, department_id
ON chat_tool_access_proposals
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

CREATE TRIGGER IF NOT EXISTS employee_tool_grants_scope_update
BEFORE UPDATE OF installation_id, employee_id, company_id, department_id
ON employee_tool_grants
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

CREATE TRIGGER IF NOT EXISTS chat_tool_plan_steps_scope_update
BEFORE UPDATE OF installation_id, plan_id, session_id
ON chat_tool_plan_steps
WHEN NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
      AND p.session_id = NEW.session_id
)
BEGIN
    SELECT RAISE(ABORT, 'etapa de plano fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_tool_plan_events_scope_update
BEFORE UPDATE OF installation_id, plan_id
ON chat_tool_plan_events
WHEN NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'evento de plano fora da instalação');
END;

-- Vínculo plan_id das propostas também precisa permanecer na mesma instalação.
CREATE TRIGGER IF NOT EXISTS chat_proposal_plan_scope_update
BEFORE UPDATE OF installation_id, plan_id
ON chat_department_proposals
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da proposta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_organization_proposal_plan_scope_update
BEFORE UPDATE OF installation_id, plan_id
ON chat_organization_proposals
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da proposta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_position_proposal_plan_scope_update
BEFORE UPDATE OF installation_id, plan_id
ON chat_position_proposals
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da proposta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_tool_access_proposal_plan_scope_update
BEFORE UPDATE OF installation_id, plan_id
ON chat_tool_access_proposals
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da proposta fora da instalação');
END;

CREATE TRIGGER IF NOT EXISTS chat_contract_draft_plan_scope_update
BEFORE UPDATE OF installation_id, plan_id
ON chat_contract_drafts
WHEN NEW.plan_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'plano da minuta fora da instalação');
END;
