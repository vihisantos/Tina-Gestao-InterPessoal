-- Forward-fix dos elos `superseded_by` gravados pelo backfill da migration
-- 020 (decisão D3, opção B: a 020 é mantida byte a byte como na cadeia
-- original das PRs #73/#74 e a correção entra somente nesta migration nova,
-- forward-only; nenhum banco real é reescrito fora do caminho normal de
-- upgrade do migrator).
--
-- Problemas do backfill original da 020, corrigidos aqui:
--   1. `chat_position_proposals`: as propostas substituídas no backfill
--      ficaram com `superseded_by = NULL`, sem elo para a vencedora.
--   2. `chat_tool_access_proposals` e `chat_contract_drafts`: a subconsulta
--      `(SELECT r.proposal_id FROM ranked r WHERE r.rn = 1)` não era
--      correlacionada com instalação/sessão e podia gravar o id da vencedora
--      de outra sessão (ou de outra instalação).
-- O backfill da migration 019 (departamento/organização) já era
-- correlacionado e não precisa de saneamento; departamento e organização
-- formam uma família única (decisão D2) e o elo pode cruzar as duas
-- tabelas.
--
-- Saneamento (idempotente): em cada família de RH, uma proposta com
-- `lifecycle_status = 'superseded'` cujo elo é inválido — NULL,
-- autorreferência, alvo inexistente, alvo de outra instalação/sessão ou
-- alvo que não é sucessor da própria proposta — passa a apontar para a
-- proposta sucessora imediata da mesma instalação, sessão e família
-- (menor `(rowid da mensagem da proposta, id)` maior que o da proposta),
-- a mesma semântica de cadeia aplicada pelos gatilhos de supersessão das
-- migrations 019/020. Se não houver sucessora, o elo inválido vira NULL em
-- vez de continuar apontando para outra sessão. Elos já válidos não são
-- tocados. Elos residuais em propostas não substituídas são limpos.
--
-- Os gatilhos de validação ao final impedem que novos elos inválidos sejam
-- gravados: quando o alvo já existe, ele precisa ser da mesma instalação e
-- sessão, diferente da própria proposta e posterior a ela. O alvo pode
-- ainda não existir no instante da gravação (os gatilhos BEFORE INSERT das
-- migrations 019/020 marcam a proposta anterior com `superseded_by =
-- NEW.id` antes de a nova linha ser inserida); nesse caso a inserção
-- completa o elo na mesma instrução e uma falha posterior desfaz tudo.

-- ---------------------------------------------------------------------------
-- Saneamento: chat_position_proposals
-- ---------------------------------------------------------------------------
UPDATE chat_position_proposals
SET superseded_by = (
        SELECT s.id
        FROM chat_position_proposals s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_position_proposals.proposal_message_id
        WHERE s.installation_id = chat_position_proposals.installation_id
          AND s.session_id = chat_position_proposals.session_id
          AND (sm.rowid > om.rowid
               OR (sm.rowid = om.rowid AND s.id > chat_position_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ),
    updated_at = datetime('now')
WHERE lifecycle_status = 'superseded'
  AND (
        superseded_by IS NULL
        OR superseded_by = id
        OR NOT EXISTS (
            SELECT 1
            FROM chat_position_proposals t
            JOIN chat_messages tm ON tm.id = t.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_position_proposals.proposal_message_id
            WHERE t.id = chat_position_proposals.superseded_by
              AND t.installation_id = chat_position_proposals.installation_id
              AND t.session_id = chat_position_proposals.session_id
              AND (tm.rowid > om2.rowid
                   OR (tm.rowid = om2.rowid AND t.id > chat_position_proposals.id))
        )
  );

UPDATE chat_position_proposals
SET superseded_by = NULL, updated_at = datetime('now')
WHERE lifecycle_status <> 'superseded' AND superseded_by IS NOT NULL;

-- ---------------------------------------------------------------------------
-- Saneamento: chat_tool_access_proposals
-- ---------------------------------------------------------------------------
UPDATE chat_tool_access_proposals
SET superseded_by = (
        SELECT s.id
        FROM chat_tool_access_proposals s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_tool_access_proposals.proposal_message_id
        WHERE s.installation_id = chat_tool_access_proposals.installation_id
          AND s.session_id = chat_tool_access_proposals.session_id
          AND (sm.rowid > om.rowid
               OR (sm.rowid = om.rowid AND s.id > chat_tool_access_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ),
    updated_at = datetime('now')
WHERE lifecycle_status = 'superseded'
  AND (
        superseded_by IS NULL
        OR superseded_by = id
        OR NOT EXISTS (
            SELECT 1
            FROM chat_tool_access_proposals t
            JOIN chat_messages tm ON tm.id = t.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_tool_access_proposals.proposal_message_id
            WHERE t.id = chat_tool_access_proposals.superseded_by
              AND t.installation_id = chat_tool_access_proposals.installation_id
              AND t.session_id = chat_tool_access_proposals.session_id
              AND (tm.rowid > om2.rowid
                   OR (tm.rowid = om2.rowid AND t.id > chat_tool_access_proposals.id))
        )
  );

UPDATE chat_tool_access_proposals
SET superseded_by = NULL, updated_at = datetime('now')
WHERE lifecycle_status <> 'superseded' AND superseded_by IS NOT NULL;

-- ---------------------------------------------------------------------------
-- Saneamento: chat_contract_drafts
-- ---------------------------------------------------------------------------
UPDATE chat_contract_drafts
SET superseded_by = (
        SELECT s.id
        FROM chat_contract_drafts s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_contract_drafts.proposal_message_id
        WHERE s.installation_id = chat_contract_drafts.installation_id
          AND s.session_id = chat_contract_drafts.session_id
          AND (sm.rowid > om.rowid
               OR (sm.rowid = om.rowid AND s.id > chat_contract_drafts.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ),
    updated_at = datetime('now')
WHERE lifecycle_status = 'superseded'
  AND (
        superseded_by IS NULL
        OR superseded_by = id
        OR NOT EXISTS (
            SELECT 1
            FROM chat_contract_drafts t
            JOIN chat_messages tm ON tm.id = t.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_contract_drafts.proposal_message_id
            WHERE t.id = chat_contract_drafts.superseded_by
              AND t.installation_id = chat_contract_drafts.installation_id
              AND t.session_id = chat_contract_drafts.session_id
              AND (tm.rowid > om2.rowid
                   OR (tm.rowid = om2.rowid AND t.id > chat_contract_drafts.id))
        )
  );

UPDATE chat_contract_drafts
SET superseded_by = NULL, updated_at = datetime('now')
WHERE lifecycle_status <> 'superseded' AND superseded_by IS NOT NULL;

-- ---------------------------------------------------------------------------
-- Validação permanente dos elos (famílias de RH: alvo na mesma tabela)
-- ---------------------------------------------------------------------------
CREATE TRIGGER IF NOT EXISTS trg_chat_position_superseded_by_valid_insert
BEFORE INSERT ON chat_position_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM chat_position_proposals t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_chat_position_superseded_by_valid_update
BEFORE UPDATE OF superseded_by ON chat_position_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM chat_position_proposals t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_chat_tool_access_superseded_by_valid_insert
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM chat_tool_access_proposals t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_chat_tool_access_superseded_by_valid_update
BEFORE UPDATE OF superseded_by ON chat_tool_access_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM chat_tool_access_proposals t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_chat_contract_superseded_by_valid_insert
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM chat_contract_drafts t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_chat_contract_superseded_by_valid_update
BEFORE UPDATE OF superseded_by ON chat_contract_drafts
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM chat_contract_drafts t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

-- ---------------------------------------------------------------------------
-- Validação permanente dos elos (família única departamento/organização:
-- o alvo pode estar em qualquer uma das duas tabelas — decisão D2)
-- ---------------------------------------------------------------------------
CREATE TRIGGER IF NOT EXISTS trg_chat_department_superseded_by_valid_insert
BEFORE INSERT ON chat_department_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM (
            SELECT id, installation_id, session_id, proposal_message_id
            FROM chat_department_proposals
            UNION ALL
            SELECT id, installation_id, session_id, proposal_message_id
            FROM chat_organization_proposals
        ) t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_chat_department_superseded_by_valid_update
BEFORE UPDATE OF superseded_by ON chat_department_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM (
            SELECT id, installation_id, session_id, proposal_message_id
            FROM chat_department_proposals
            UNION ALL
            SELECT id, installation_id, session_id, proposal_message_id
            FROM chat_organization_proposals
        ) t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_chat_organization_superseded_by_valid_insert
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM (
            SELECT id, installation_id, session_id, proposal_message_id
            FROM chat_department_proposals
            UNION ALL
            SELECT id, installation_id, session_id, proposal_message_id
            FROM chat_organization_proposals
        ) t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

CREATE TRIGGER IF NOT EXISTS trg_chat_organization_superseded_by_valid_update
BEFORE UPDATE OF superseded_by ON chat_organization_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1
        FROM (
            SELECT id, installation_id, session_id, proposal_message_id
            FROM chat_department_proposals
            UNION ALL
            SELECT id, installation_id, session_id, proposal_message_id
            FROM chat_organization_proposals
        ) t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id
               OR t.session_id <> NEW.session_id
               OR tm.rowid < om.rowid
               OR (tm.rowid = om.rowid AND t.id < NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
