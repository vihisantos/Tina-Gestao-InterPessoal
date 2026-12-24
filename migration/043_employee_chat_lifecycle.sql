-- Ciclo de vida das sessões de chat por funcionário (#77).
-- Arquivamento preserva mensagens e referências; continuação aponta para a origem.
ALTER TABLE chat_sessions ADD COLUMN archived_at TEXT;
ALTER TABLE chat_sessions ADD COLUMN continued_from_session_id TEXT
    REFERENCES chat_sessions(id) ON DELETE RESTRICT;

-- Normaliza instalações já existentes: mantém ativa apenas a sessão mais recente
-- de cada funcionário; as demais continuam integralmente consultáveis.
WITH ranked AS (
    SELECT id, ROW_NUMBER() OVER (
        PARTITION BY installation_id, employee_id
        ORDER BY updated_at DESC, id DESC
    ) AS position
    FROM chat_sessions
    WHERE employee_id IS NOT NULL AND archived_at IS NULL
)
UPDATE chat_sessions
SET archived_at = COALESCE(archived_at, datetime('now'))
WHERE id IN (SELECT id FROM ranked WHERE position > 1);

CREATE UNIQUE INDEX idx_chat_sessions_one_active_employee
    ON chat_sessions(installation_id, employee_id)
    WHERE employee_id IS NOT NULL AND archived_at IS NULL;

CREATE INDEX idx_chat_sessions_employee_lifecycle
    ON chat_sessions(installation_id, employee_id, archived_at, updated_at DESC)
    WHERE employee_id IS NOT NULL;

CREATE TRIGGER chat_sessions_continuation_scope_insert
BEFORE INSERT ON chat_sessions
WHEN NEW.continued_from_session_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM chat_sessions source
    WHERE source.id = NEW.continued_from_session_id
      AND source.installation_id = NEW.installation_id
      AND source.employee_id = NEW.employee_id
      AND source.employee_id IS NOT NULL
      AND source.id <> NEW.id
 )
BEGIN
    SELECT RAISE(ABORT, 'employee chat continuation scope mismatch');
END;

CREATE TRIGGER chat_sessions_continuation_immutable
BEFORE UPDATE OF continued_from_session_id ON chat_sessions
WHEN NEW.continued_from_session_id IS NOT OLD.continued_from_session_id
BEGIN
    SELECT RAISE(ABORT, 'employee chat continuation is immutable');
END;
