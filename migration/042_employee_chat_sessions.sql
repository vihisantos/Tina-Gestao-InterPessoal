-- Tina Chat: associação de sessões à identidade estável do funcionário (#76).
-- Sessões antigas da Tina Central permanecem com employee_id NULL.
-- A identidade é imutável depois da criação; renomear/transferir o funcionário
-- não reatribui nem mistura o histórico.
ALTER TABLE chat_sessions
    ADD COLUMN employee_id TEXT REFERENCES employees(id) ON DELETE RESTRICT;

CREATE INDEX idx_chat_sessions_employee
    ON chat_sessions(installation_id, employee_id, updated_at DESC)
    WHERE employee_id IS NOT NULL;

-- Uma sessão individual só pode nascer para funcionário ativo cuja cadeia
-- organizacional pertença à instalação da sessão.
CREATE TRIGGER chat_sessions_employee_scope_insert
BEFORE INSERT ON chat_sessions
WHEN NEW.employee_id IS NOT NULL
 AND NOT EXISTS (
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
      AND c.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'employee chat scope mismatch');
END;

-- O vínculo é histórico: uma sessão não pode ser convertida entre chat
-- central e chat de funcionário, nem transferida para outra instalação.
CREATE TRIGGER chat_sessions_employee_identity_immutable
BEFORE UPDATE OF employee_id ON chat_sessions
WHEN NEW.employee_id IS NOT OLD.employee_id
BEGIN
    SELECT RAISE(ABORT, 'employee chat identity is immutable');
END;

CREATE TRIGGER chat_sessions_employee_installation_immutable
BEFORE UPDATE OF installation_id ON chat_sessions
WHEN OLD.employee_id IS NOT NULL
 AND NEW.installation_id IS NOT OLD.installation_id
BEGIN
    SELECT RAISE(ABORT, 'employee chat installation is immutable');
END;
