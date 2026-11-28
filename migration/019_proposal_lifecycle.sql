-- Ciclo de vida explícito das propostas do chat.
-- 016-018 estão reservadas para a PR empilhada de RH; esta migration é aditiva.
-- `status` permanece como coluna legada (pending/approved/rejected) para leitores
-- antigos; `lifecycle_status` é a fonte autoritativa a partir de agora.
ALTER TABLE chat_department_proposals
    ADD COLUMN lifecycle_status TEXT NOT NULL DEFAULT 'pending'
        CHECK (lifecycle_status IN ('pending','approved','rejected','superseded','cancelled'));
ALTER TABLE chat_department_proposals ADD COLUMN superseded_by TEXT;
ALTER TABLE chat_department_proposals ADD COLUMN decided_at TEXT;
ALTER TABLE chat_department_proposals ADD COLUMN cancelled_at TEXT;
ALTER TABLE chat_department_proposals ADD COLUMN cancel_reason TEXT;
ALTER TABLE chat_department_proposals ADD COLUMN updated_at TEXT;

ALTER TABLE chat_organization_proposals
    ADD COLUMN lifecycle_status TEXT NOT NULL DEFAULT 'pending'
        CHECK (lifecycle_status IN ('pending','approved','rejected','superseded','cancelled'));
ALTER TABLE chat_organization_proposals ADD COLUMN superseded_by TEXT;
ALTER TABLE chat_organization_proposals ADD COLUMN decided_at TEXT;
ALTER TABLE chat_organization_proposals ADD COLUMN cancelled_at TEXT;
ALTER TABLE chat_organization_proposals ADD COLUMN cancel_reason TEXT;
ALTER TABLE chat_organization_proposals ADD COLUMN updated_at TEXT;

-- Backfill: decisões já persistidas conservam o mesmo significado.
UPDATE chat_department_proposals SET lifecycle_status = status;
UPDATE chat_organization_proposals SET lifecycle_status = status;

-- Bancos legados podem ter mais de uma proposta pendente na mesma família e sessão.
-- A mais recente (pelo rowid da mensagem da proposta) continua pendente;
-- propostas de famílias diferentes permanecem independentes.
WITH ranked AS (
    SELECT p.id AS proposal_id, m.rowid AS ord
      FROM chat_department_proposals p
      JOIN chat_messages m ON m.id = p.proposal_message_id
     WHERE p.lifecycle_status = 'pending'
), winner AS (
    SELECT proposal_id FROM ranked ORDER BY ord DESC, proposal_id DESC LIMIT 1
)
UPDATE chat_department_proposals
   SET status = 'rejected',
       lifecycle_status = 'superseded',
       superseded_by = (SELECT proposal_id FROM winner),
       decided_at = datetime('now'),
       updated_at = datetime('now')
 WHERE lifecycle_status = 'pending'
   AND id NOT IN (SELECT proposal_id FROM winner);

WITH ranked AS (
    SELECT p.id AS proposal_id, m.rowid AS ord
      FROM chat_organization_proposals p
      JOIN chat_messages m ON m.id = p.proposal_message_id
     WHERE p.lifecycle_status = 'pending'
), winner AS (
    SELECT proposal_id FROM ranked ORDER BY ord DESC, proposal_id DESC LIMIT 1
)
UPDATE chat_organization_proposals
   SET status = 'rejected',
       lifecycle_status = 'superseded',
       superseded_by = (SELECT proposal_id FROM winner),
       decided_at = datetime('now'),
       updated_at = datetime('now')
 WHERE lifecycle_status = 'pending'
   AND id NOT IN (SELECT proposal_id FROM winner);

CREATE UNIQUE INDEX uq_chat_department_one_pending
    ON chat_department_proposals(installation_id, session_id)
    WHERE lifecycle_status = 'pending';
CREATE UNIQUE INDEX uq_chat_organization_one_pending
    ON chat_organization_proposals(installation_id, session_id)
    WHERE lifecycle_status = 'pending';

-- Rede de segurança: uma nova proposta substitui somente a anterior
-- da mesma família, preservando decisões independentes no mesmo chat.
CREATE TRIGGER trg_chat_department_supersede_pending
BEFORE INSERT ON chat_department_proposals
BEGIN
    UPDATE chat_department_proposals
       SET status = 'rejected', lifecycle_status = 'superseded',
           superseded_by = NEW.id, decided_at = datetime('now'),
           updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id
       AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
END;

CREATE TRIGGER trg_chat_organization_supersede_pending
BEFORE INSERT ON chat_organization_proposals
BEFORE INSERT ON chat_organization_proposals
BEGIN
    UPDATE chat_organization_proposals
       SET status = 'rejected', lifecycle_status = 'superseded',
           superseded_by = NEW.id, decided_at = datetime('now'),
           updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id
       AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
END;
