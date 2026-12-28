-- Sessão única de 24h da Tina e conversa de grupo por setor (27/12/2026).
--
-- Tina central: employee_id NULL e department_id NULL. Só uma sessão
-- central ativa por instalação; ela arquiva 24h após a criação (a
-- expiração é aplicada pelo backend em toda leitura/escrita e o índice
-- único abaixo garante que nunca existam duas ativas). Sessões centrais
-- legadas: arquiva as vencidas (criadas há 24h ou mais) e, entre as
-- restantes, mantém ativa só a mais recente por instalação. Nada é
-- apagado: arquivadas seguem consultáveis no histórico da Tina.
--
-- Grupo do setor: department_id preenchido, employee_id NULL. Uma
-- sessão de grupo ativa por setor; mensagens de funcionários carregam
-- author_employee_id para a autoria real aparecer no grupo.
ALTER TABLE chat_sessions
    ADD COLUMN department_id TEXT REFERENCES departments(id) ON DELETE RESTRICT;
ALTER TABLE chat_messages
    ADD COLUMN author_employee_id TEXT REFERENCES employees(id) ON DELETE RESTRICT;

-- Normalização das sessões centrais legadas antes do índice único.
UPDATE chat_sessions
SET archived_at = COALESCE(archived_at, datetime('now'))
WHERE employee_id IS NULL
  AND department_id IS NULL
  AND archived_at IS NULL
  AND created_at <= datetime('now', '-24 hours');

WITH ranked AS (
    SELECT id, ROW_NUMBER() OVER (
        PARTITION BY installation_id
        ORDER BY created_at DESC, id DESC
    ) AS position
    FROM chat_sessions
    WHERE employee_id IS NULL AND department_id IS NULL AND archived_at IS NULL
)
UPDATE chat_sessions
SET archived_at = COALESCE(archived_at, datetime('now'))
WHERE id IN (SELECT id FROM ranked WHERE position > 1);

CREATE UNIQUE INDEX idx_chat_sessions_one_active_tina
    ON chat_sessions(installation_id)
    WHERE employee_id IS NULL AND department_id IS NULL AND archived_at IS NULL;

CREATE UNIQUE INDEX idx_chat_sessions_one_active_group
    ON chat_sessions(installation_id, department_id)
    WHERE department_id IS NOT NULL AND archived_at IS NULL;

CREATE INDEX idx_chat_sessions_tina_history
    ON chat_sessions(installation_id, archived_at, created_at DESC)
    WHERE employee_id IS NULL AND department_id IS NULL;

-- Uma sessão é de um dono só: Tina, funcionário ou grupo, nunca dois.
CREATE TRIGGER chat_sessions_single_owner_insert
BEFORE INSERT ON chat_sessions
WHEN NEW.employee_id IS NOT NULL AND NEW.department_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'chat session owner mismatch');
END;

-- Grupo só nasce para setor ativo de empresa ativa da instalação.
CREATE TRIGGER chat_sessions_group_scope_insert
BEFORE INSERT ON chat_sessions
WHEN NEW.department_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1
    FROM departments d
    JOIN companies c ON c.id = d.company_id
    WHERE d.id = NEW.department_id
      AND d.status = 'active'
      AND c.status = 'active'
      AND c.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'group chat scope mismatch');
END;

-- O vínculo com o setor é histórico e imutável, como o do funcionário.
CREATE TRIGGER chat_sessions_group_identity_immutable
BEFORE UPDATE OF department_id ON chat_sessions
WHEN NEW.department_id IS NOT OLD.department_id
BEGIN
    SELECT RAISE(ABORT, 'group chat identity is immutable');
END;

CREATE TRIGGER chat_sessions_group_installation_immutable
BEFORE UPDATE OF installation_id ON chat_sessions
WHEN OLD.department_id IS NOT NULL
 AND NEW.installation_id IS NOT OLD.installation_id
BEGIN
    SELECT RAISE(ABORT, 'group chat installation is immutable');
END;

-- Continuação: mesma identidade da origem. Vale para funcionário
-- (regra da 043), para a Tina central e para o grupo do setor.
DROP TRIGGER chat_sessions_continuation_scope_insert;
CREATE TRIGGER chat_sessions_continuation_scope_insert
BEFORE INSERT ON chat_sessions
WHEN NEW.continued_from_session_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM chat_sessions source
    WHERE source.id = NEW.continued_from_session_id
      AND source.installation_id = NEW.installation_id
      AND source.employee_id IS NEW.employee_id
      AND source.department_id IS NEW.department_id
      AND source.id <> NEW.id
 )
BEGIN
    SELECT RAISE(ABORT, 'chat continuation scope mismatch');
END;

-- Autoria de funcionário só em mensagem assistant de grupo, e só de
-- funcionário do próprio setor. Mensagem do proprietário e da Tina
-- nunca carregam author_employee_id.
CREATE TRIGGER chat_messages_author_scope_insert
BEFORE INSERT ON chat_messages
WHEN NEW.author_employee_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1
    FROM chat_sessions s
    JOIN employees e ON e.id = NEW.author_employee_id
    JOIN positions p ON p.id = e.position_id
    WHERE s.id = NEW.session_id
      AND s.installation_id = NEW.installation_id
      AND s.department_id IS NOT NULL
      AND p.department_id = s.department_id
      AND NEW.role = 'assistant'
 )
BEGIN
    SELECT RAISE(ABORT, 'group message author scope mismatch');
END;

CREATE TRIGGER chat_messages_author_immutable
BEFORE UPDATE OF author_employee_id ON chat_messages
WHEN NEW.author_employee_id IS NOT OLD.author_employee_id
BEGIN
    SELECT RAISE(ABORT, 'group message author is immutable');
END;
