-- Migration 035 — fecha os furos de invariantes de banco da pilha B
-- (auditoria independente da PR #140, findings F1-F8). Forward-only:
-- nenhuma migration publicada (013-021, 032, 034 e as da main) é alterada;
-- os gatilhos fracos da 034 e os gatilhos de supersessão de 019/020 são
-- substituídos por versões estritas criadas aqui (DROP + CREATE de objetos
-- de banco não reescreve bytes de migration já aplicada em bancos novos,
-- pois a sequência 019/020/034 roda antes desta em qualquer upgrade).
--
-- Correções:
--   F1: `superseded_by` só é gravado se o alvo existir na família correta
--       (união departamento/organização na D2), na mesma instalação/sessão
--       e for posterior à proposta. Alvo inexistente, futuro ou de família
--       errada aborta. A gravação interna da supersessão muda de fase: o
--       BEFORE INSERT apenas vira o ciclo de vida da pendente anterior
--       (liberando o índice parcial) e o AFTER INSERT grava o elo já com
--       o alvo existente. Um gatilho AFTER INSERT adicional valida elos
--       de entrada apontando para a nova linha.
--   F2: escopo e identidade das propostas (id, instalação, sessão,
--       mensagens e conteúdo da proposta) são imutáveis após a criação;
--       mover sessão/mensagem/id não lava mais elos inválidos.
--   F3: D2 no banco também em UPDATE — transições de ciclo de vida só
--       saem de 'pending' e uma segunda pendente dept+org na sessão aborta.
--   F4: propostas não são apagáveis nem substituíveis (guardas de
--       identidade anti-REPLACE e anti-DELETE nas 5 famílias).
--   F5: `organizational_audit_events` ganha guarda anti-REPLACE.
--   F6: planos/etapas/eventos de orquestração ganham imutabilidade por
--       estado, guardas anti-REPLACE, append-only de eventos, validação
--       de `superseded_by` de planos e coerência etapa↔plano.
--   F7: saneamento estendido a departamento/organização (união D2) e
--       refeito nas famílias de RH para dano gravado pelos furos F1/F2.
--   F8: `superseded_by` só existe com `lifecycle_status = 'superseded'`
--       e `status` legado fica sincronizado com o ciclo de vida.
--
-- Residuais da reauditoria da PR #140 (mesma migration, ainda não
-- publicada na main; journal inalterado 1..=32 + 34 + 35):
--   N1: etapa só pode ser inserida com o plano em estado
--       pré-autorização ('draft','awaiting_authorization'); etapa
--       inserida pós-autorização executaria fora do fingerprint
--       autorizado pelo proprietário.
--   N2: `superseded_by` de plano com alvo futuro é validado na
--       entrada — criar o plano alvo em outra instalação/sessão
--       aborta, preservando o placeholder do `supersede_plan`.
--   N2b: INSERT de plano ativo com outro plano ativo na sessão
--       aborta (fecha o REPLACE via índice parcial de plano ativo).
--   F8 (residual): apagar o elo de uma proposta superseded
--       (`superseded_by` -> NULL) aborta nas 5 famílias; o
--       saneamento acima roda antes da criação destes gatilhos e
--       continua reparando dano pré-035 em upgrade.
--   Baixos: `result_message_id` só aceita mensagem da mesma
--       instalação/sessão (propostas e etapas) e `decided_at` é
--       imutável após a decisão (e não pode vir pré-preenchido em
--       proposta pendente).
--
-- Saneamento: idempotente e sem apagar linhas. Elo inválido vira a
-- sucessora imediata da mesma instalação/sessão/família (união na D2) ou
-- NULL quando não há sucessora; pendentes duplicadas dept+org mantêm só
-- a mais recente; planos com elo cruzado perdem o elo; fingerprint
-- divergente do autorizado é restaurado a partir do autorizado (o valor
-- fixado na decisão do proprietário); etapas/eventos com escopo
-- divergente do plano são realinhados ao plano.


-- ---------------------------------------------------------------------------
-- Saneamento 1: D2 — no máximo uma pendente dept+org por sessão
-- ---------------------------------------------------------------------------
UPDATE chat_department_proposals
SET status = 'rejected', lifecycle_status = 'superseded',
    superseded_by = (
        SELECT s.id FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_department_proposals.proposal_message_id
        WHERE s.installation_id = chat_department_proposals.installation_id
          AND s.session_id = chat_department_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_department_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ),
    decided_at = COALESCE(decided_at, datetime('now')),
    updated_at = datetime('now')
WHERE lifecycle_status = 'pending'
  AND EXISTS (
        SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) u
        JOIN chat_messages um ON um.id = u.proposal_message_id
        JOIN chat_messages om ON om.id = chat_department_proposals.proposal_message_id
        WHERE u.installation_id = chat_department_proposals.installation_id
          AND u.session_id = chat_department_proposals.session_id
          AND u.id <> chat_department_proposals.id
          AND EXISTS (SELECT 1 FROM chat_department_proposals p WHERE p.id = u.id AND p.lifecycle_status = 'pending'
                      UNION ALL SELECT 1 FROM chat_organization_proposals p WHERE p.id = u.id AND p.lifecycle_status = 'pending')
          AND (um.rowid > om.rowid OR (um.rowid = om.rowid AND u.id > chat_department_proposals.id))
  );
UPDATE chat_organization_proposals
SET status = 'rejected', lifecycle_status = 'superseded',
    superseded_by = (
        SELECT s.id FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_organization_proposals.proposal_message_id
        WHERE s.installation_id = chat_organization_proposals.installation_id
          AND s.session_id = chat_organization_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_organization_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ),
    decided_at = COALESCE(decided_at, datetime('now')),
    updated_at = datetime('now')
WHERE lifecycle_status = 'pending'
  AND EXISTS (
        SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) u
        JOIN chat_messages um ON um.id = u.proposal_message_id
        JOIN chat_messages om ON om.id = chat_organization_proposals.proposal_message_id
        WHERE u.installation_id = chat_organization_proposals.installation_id
          AND u.session_id = chat_organization_proposals.session_id
          AND u.id <> chat_organization_proposals.id
          AND EXISTS (SELECT 1 FROM chat_organization_proposals p WHERE p.id = u.id AND p.lifecycle_status = 'pending'
                      UNION ALL SELECT 1 FROM chat_department_proposals p WHERE p.id = u.id AND p.lifecycle_status = 'pending')
          AND (um.rowid > om.rowid OR (um.rowid = om.rowid AND u.id > chat_organization_proposals.id))
  );

-- ---------------------------------------------------------------------------
-- Saneamento 2: elos inválidos nas 5 famílias (F7 + dano F1/F2)
-- ---------------------------------------------------------------------------
UPDATE chat_department_proposals
SET superseded_by = (
        SELECT s.id FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_department_proposals.proposal_message_id
        WHERE s.installation_id = chat_department_proposals.installation_id
          AND s.session_id = chat_department_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_department_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ), updated_at = datetime('now')
WHERE lifecycle_status = 'superseded'
  AND (superseded_by IS NULL OR superseded_by = id OR NOT (EXISTS (
            SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) t2
            JOIN chat_messages tm ON tm.id = t2.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_department_proposals.proposal_message_id
            WHERE t2.id = chat_department_proposals.superseded_by
              AND t2.installation_id = chat_department_proposals.installation_id
              AND t2.session_id = chat_department_proposals.session_id
              AND (tm.rowid > om2.rowid OR (tm.rowid = om2.rowid AND t2.id > chat_department_proposals.id))
        ) AND NOT (EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = chat_department_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = chat_department_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = chat_department_proposals.superseded_by))))
  AND (superseded_by IS NOT NULL OR (
        SELECT s.id FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_department_proposals.proposal_message_id
        WHERE s.installation_id = chat_department_proposals.installation_id
          AND s.session_id = chat_department_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_department_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ) IS NOT NULL);
UPDATE chat_department_proposals
SET superseded_by = NULL, updated_at = datetime('now')
WHERE lifecycle_status <> 'superseded' AND superseded_by IS NOT NULL;
UPDATE chat_department_proposals
SET status = CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END,
    updated_at = datetime('now')
WHERE status <> CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END;
UPDATE chat_organization_proposals
SET superseded_by = (
        SELECT s.id FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_organization_proposals.proposal_message_id
        WHERE s.installation_id = chat_organization_proposals.installation_id
          AND s.session_id = chat_organization_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_organization_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ), updated_at = datetime('now')
WHERE lifecycle_status = 'superseded'
  AND (superseded_by IS NULL OR superseded_by = id OR NOT (EXISTS (
            SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) t2
            JOIN chat_messages tm ON tm.id = t2.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_organization_proposals.proposal_message_id
            WHERE t2.id = chat_organization_proposals.superseded_by
              AND t2.installation_id = chat_organization_proposals.installation_id
              AND t2.session_id = chat_organization_proposals.session_id
              AND (tm.rowid > om2.rowid OR (tm.rowid = om2.rowid AND t2.id > chat_organization_proposals.id))
        ) AND NOT (EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = chat_organization_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = chat_organization_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = chat_organization_proposals.superseded_by))))
  AND (superseded_by IS NOT NULL OR (
        SELECT s.id FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_organization_proposals.proposal_message_id
        WHERE s.installation_id = chat_organization_proposals.installation_id
          AND s.session_id = chat_organization_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_organization_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ) IS NOT NULL);
UPDATE chat_organization_proposals
SET superseded_by = NULL, updated_at = datetime('now')
WHERE lifecycle_status <> 'superseded' AND superseded_by IS NOT NULL;
UPDATE chat_organization_proposals
SET status = CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END,
    updated_at = datetime('now')
WHERE status <> CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END;
UPDATE chat_position_proposals
SET superseded_by = (
        SELECT s.id FROM chat_position_proposals s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_position_proposals.proposal_message_id
        WHERE s.installation_id = chat_position_proposals.installation_id
          AND s.session_id = chat_position_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_position_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ), updated_at = datetime('now')
WHERE lifecycle_status = 'superseded'
  AND (superseded_by IS NULL OR superseded_by = id OR NOT (EXISTS (
            SELECT 1 FROM chat_position_proposals t2
            JOIN chat_messages tm ON tm.id = t2.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_position_proposals.proposal_message_id
            WHERE t2.id = chat_position_proposals.superseded_by
              AND t2.installation_id = chat_position_proposals.installation_id
              AND t2.session_id = chat_position_proposals.session_id
              AND (tm.rowid > om2.rowid OR (tm.rowid = om2.rowid AND t2.id > chat_position_proposals.id))
        ) AND NOT (EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = chat_position_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = chat_position_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = chat_position_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = chat_position_proposals.superseded_by))))
  AND (superseded_by IS NOT NULL OR (
        SELECT s.id FROM chat_position_proposals s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_position_proposals.proposal_message_id
        WHERE s.installation_id = chat_position_proposals.installation_id
          AND s.session_id = chat_position_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_position_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ) IS NOT NULL);
UPDATE chat_position_proposals
SET superseded_by = NULL, updated_at = datetime('now')
WHERE lifecycle_status <> 'superseded' AND superseded_by IS NOT NULL;
UPDATE chat_position_proposals
SET status = CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END,
    updated_at = datetime('now')
WHERE status <> CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END;
UPDATE chat_tool_access_proposals
SET superseded_by = (
        SELECT s.id FROM chat_tool_access_proposals s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_tool_access_proposals.proposal_message_id
        WHERE s.installation_id = chat_tool_access_proposals.installation_id
          AND s.session_id = chat_tool_access_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_tool_access_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ), updated_at = datetime('now')
WHERE lifecycle_status = 'superseded'
  AND (superseded_by IS NULL OR superseded_by = id OR NOT (EXISTS (
            SELECT 1 FROM chat_tool_access_proposals t2
            JOIN chat_messages tm ON tm.id = t2.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_tool_access_proposals.proposal_message_id
            WHERE t2.id = chat_tool_access_proposals.superseded_by
              AND t2.installation_id = chat_tool_access_proposals.installation_id
              AND t2.session_id = chat_tool_access_proposals.session_id
              AND (tm.rowid > om2.rowid OR (tm.rowid = om2.rowid AND t2.id > chat_tool_access_proposals.id))
        ) AND NOT (EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = chat_tool_access_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = chat_tool_access_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = chat_tool_access_proposals.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = chat_tool_access_proposals.superseded_by))))
  AND (superseded_by IS NOT NULL OR (
        SELECT s.id FROM chat_tool_access_proposals s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_tool_access_proposals.proposal_message_id
        WHERE s.installation_id = chat_tool_access_proposals.installation_id
          AND s.session_id = chat_tool_access_proposals.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_tool_access_proposals.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ) IS NOT NULL);
UPDATE chat_tool_access_proposals
SET superseded_by = NULL, updated_at = datetime('now')
WHERE lifecycle_status <> 'superseded' AND superseded_by IS NOT NULL;
UPDATE chat_tool_access_proposals
SET status = CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END,
    updated_at = datetime('now')
WHERE status <> CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END;
UPDATE chat_contract_drafts
SET superseded_by = (
        SELECT s.id FROM chat_contract_drafts s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_contract_drafts.proposal_message_id
        WHERE s.installation_id = chat_contract_drafts.installation_id
          AND s.session_id = chat_contract_drafts.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_contract_drafts.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ), updated_at = datetime('now')
WHERE lifecycle_status = 'superseded'
  AND (superseded_by IS NULL OR superseded_by = id OR NOT (EXISTS (
            SELECT 1 FROM chat_contract_drafts t2
            JOIN chat_messages tm ON tm.id = t2.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_contract_drafts.proposal_message_id
            WHERE t2.id = chat_contract_drafts.superseded_by
              AND t2.installation_id = chat_contract_drafts.installation_id
              AND t2.session_id = chat_contract_drafts.session_id
              AND (tm.rowid > om2.rowid OR (tm.rowid = om2.rowid AND t2.id > chat_contract_drafts.id))
        ) AND NOT (EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = chat_contract_drafts.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = chat_contract_drafts.superseded_by) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = chat_contract_drafts.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = chat_contract_drafts.superseded_by))))
  AND (superseded_by IS NOT NULL OR (
        SELECT s.id FROM chat_contract_drafts s
        JOIN chat_messages sm ON sm.id = s.proposal_message_id
        JOIN chat_messages om ON om.id = chat_contract_drafts.proposal_message_id
        WHERE s.installation_id = chat_contract_drafts.installation_id
          AND s.session_id = chat_contract_drafts.session_id
          AND (sm.rowid > om.rowid OR (sm.rowid = om.rowid AND s.id > chat_contract_drafts.id))
        ORDER BY sm.rowid ASC, s.id ASC
        LIMIT 1
    ) IS NOT NULL);
UPDATE chat_contract_drafts
SET superseded_by = NULL, updated_at = datetime('now')
WHERE lifecycle_status <> 'superseded' AND superseded_by IS NOT NULL;
UPDATE chat_contract_drafts
SET status = CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END,
    updated_at = datetime('now')
WHERE status <> CASE lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END;

-- ---------------------------------------------------------------------------
-- Saneamento 3: orquestração (F6)
-- ---------------------------------------------------------------------------
UPDATE chat_tool_plans
SET superseded_by = NULL, updated_at = datetime('now')
WHERE superseded_by IS NOT NULL
  AND (state <> 'superseded' OR superseded_by = id OR EXISTS (
        SELECT 1 FROM chat_tool_plans t
        WHERE t.id = chat_tool_plans.superseded_by
          AND (t.installation_id <> chat_tool_plans.installation_id
               OR t.session_id <> chat_tool_plans.session_id)
  ));
UPDATE chat_tool_plans
SET fingerprint = authorized_fingerprint, updated_at = datetime('now')
WHERE authorized_fingerprint IS NOT NULL AND fingerprint <> authorized_fingerprint;
UPDATE chat_tool_plan_steps
SET installation_id = (SELECT p.installation_id FROM chat_tool_plans p WHERE p.id = chat_tool_plan_steps.plan_id),
    session_id = (SELECT p.session_id FROM chat_tool_plans p WHERE p.id = chat_tool_plan_steps.plan_id)
WHERE EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = chat_tool_plan_steps.plan_id
      AND (p.installation_id <> chat_tool_plan_steps.installation_id
           OR p.session_id <> chat_tool_plan_steps.session_id)
);
UPDATE chat_tool_plan_events
SET installation_id = (SELECT p.installation_id FROM chat_tool_plans p WHERE p.id = chat_tool_plan_events.plan_id)
WHERE EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = chat_tool_plan_events.plan_id
      AND p.installation_id <> chat_tool_plan_events.installation_id
);


-- ---------------------------------------------------------------------------
-- Substituição dos gatilhos fracos (034) e de supersessão (019/020)
-- ---------------------------------------------------------------------------
DROP TRIGGER IF EXISTS trg_chat_department_superseded_by_valid_insert;
DROP TRIGGER IF EXISTS trg_chat_department_superseded_by_valid_update;
DROP TRIGGER IF EXISTS trg_chat_organization_superseded_by_valid_insert;
DROP TRIGGER IF EXISTS trg_chat_organization_superseded_by_valid_update;
DROP TRIGGER IF EXISTS trg_chat_position_superseded_by_valid_insert;
DROP TRIGGER IF EXISTS trg_chat_position_superseded_by_valid_update;
DROP TRIGGER IF EXISTS trg_chat_tool_access_superseded_by_valid_insert;
DROP TRIGGER IF EXISTS trg_chat_tool_access_superseded_by_valid_update;
DROP TRIGGER IF EXISTS trg_chat_contract_superseded_by_valid_insert;
DROP TRIGGER IF EXISTS trg_chat_contract_superseded_by_valid_update;
DROP TRIGGER IF EXISTS trg_chat_department_supersede_pending;
DROP TRIGGER IF EXISTS trg_chat_organization_supersede_pending;
DROP TRIGGER IF EXISTS trg_chat_position_supersede_same_family;
DROP TRIGGER IF EXISTS trg_chat_tool_access_supersede_same_family;
DROP TRIGGER IF EXISTS trg_chat_contract_supersede_same_family;


-- ===== Família: chat_department_proposals =====
CREATE TRIGGER IF NOT EXISTS trg035_department_no_replace
BEFORE INSERT ON chat_department_proposals
WHEN EXISTS (SELECT 1 FROM chat_department_proposals WHERE id = NEW.id OR user_message_id = NEW.user_message_id OR proposal_message_id = NEW.proposal_message_id)
  OR EXISTS (SELECT 1 FROM chat_organization_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_position_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_contract_drafts WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'proposal identity conflict');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_no_delete
BEFORE DELETE ON chat_department_proposals
BEGIN
    SELECT RAISE(ABORT, 'proposals cannot be deleted; cancel instead');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_scope_immutable
BEFORE UPDATE ON chat_department_proposals
WHEN NEW.id IS NOT OLD.id OR NEW.installation_id IS NOT OLD.installation_id OR NEW.session_id IS NOT OLD.session_id OR NEW.user_message_id IS NOT OLD.user_message_id OR NEW.proposal_message_id IS NOT OLD.proposal_message_id OR NEW.company_id IS NOT OLD.company_id OR NEW.company_name IS NOT OLD.company_name OR NEW.organization_kind IS NOT OLD.organization_kind OR NEW.name IS NOT OLD.name OR NEW.code IS NOT OLD.code OR NEW.description IS NOT OLD.description OR NEW.reason IS NOT OLD.reason
  OR (OLD.result_message_id IS NOT NULL AND NEW.result_message_id IS NOT OLD.result_message_id)
BEGIN
    SELECT RAISE(ABORT, 'proposal scope is immutable after creation');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_lifecycle_transition
BEFORE UPDATE OF lifecycle_status ON chat_department_proposals
WHEN NEW.lifecycle_status <> OLD.lifecycle_status
 AND NOT (OLD.lifecycle_status = 'pending' AND NEW.lifecycle_status IN ('approved','rejected','cancelled','superseded'))
BEGIN
    SELECT RAISE(ABORT, 'invalid proposal lifecycle transition');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_status_sync_insert
BEFORE INSERT ON chat_department_proposals
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_status_sync_update
BEFORE UPDATE ON chat_department_proposals
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_elo_lifecycle_insert
BEFORE INSERT ON chat_department_proposals
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_elo_lifecycle_update
BEFORE UPDATE ON chat_department_proposals
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_superseded_by_valid_insert
BEFORE INSERT ON chat_department_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_superseded_by_valid_update
BEFORE UPDATE ON chat_department_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_supersede_pending
BEFORE INSERT ON chat_department_proposals
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_department_proposals
       SET status = 'rejected', lifecycle_status = 'superseded',
           decided_at = datetime('now'), updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
    UPDATE chat_organization_proposals
       SET status = 'rejected', lifecycle_status = 'superseded',
           decided_at = datetime('now'), updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_supersede_elo
AFTER INSERT ON chat_department_proposals
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_department_proposals
       SET superseded_by = NEW.id, updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'superseded' AND superseded_by IS NULL AND id <> NEW.id
       AND EXISTS (
            SELECT 1 FROM chat_messages om JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
            WHERE om.id = chat_department_proposals.proposal_message_id
              AND (om.rowid < nm.rowid OR (om.rowid = nm.rowid AND chat_department_proposals.id < NEW.id))
       )
       AND NOT EXISTS (
            SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) f
            JOIN chat_messages fm ON fm.id = f.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_department_proposals.proposal_message_id
            JOIN chat_messages nm2 ON nm2.id = NEW.proposal_message_id
            WHERE f.installation_id = NEW.installation_id AND f.session_id = NEW.session_id
              AND f.id <> chat_department_proposals.id AND f.id <> NEW.id
              AND (fm.rowid > om2.rowid OR (fm.rowid = om2.rowid AND f.id > chat_department_proposals.id))
              AND (fm.rowid < nm2.rowid OR (fm.rowid = nm2.rowid AND f.id < NEW.id))
       );
    UPDATE chat_organization_proposals
       SET superseded_by = NEW.id, updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'superseded' AND superseded_by IS NULL AND id <> NEW.id
       AND EXISTS (
            SELECT 1 FROM chat_messages om JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
            WHERE om.id = chat_organization_proposals.proposal_message_id
              AND (om.rowid < nm.rowid OR (om.rowid = nm.rowid AND chat_organization_proposals.id < NEW.id))
       )
       AND NOT EXISTS (
            SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) f
            JOIN chat_messages fm ON fm.id = f.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_organization_proposals.proposal_message_id
            JOIN chat_messages nm2 ON nm2.id = NEW.proposal_message_id
            WHERE f.installation_id = NEW.installation_id AND f.session_id = NEW.session_id
              AND f.id <> chat_organization_proposals.id AND f.id <> NEW.id
              AND (fm.rowid > om2.rowid OR (fm.rowid = om2.rowid AND f.id > chat_organization_proposals.id))
              AND (fm.rowid < nm2.rowid OR (fm.rowid = nm2.rowid AND f.id < NEW.id))
       );
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_incoming_elo_valid
AFTER INSERT ON chat_department_proposals
BEGIN
    SELECT CASE WHEN EXISTS (SELECT 1 FROM chat_position_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_contract_drafts WHERE superseded_by = NEW.id) OR EXISTS (
        SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) i
        JOIN chat_messages im ON im.id = i.proposal_message_id
        JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
        WHERE i.superseded_by = NEW.id
          AND (i.installation_id <> NEW.installation_id OR i.session_id <> NEW.session_id
               OR im.rowid > nm.rowid OR (im.rowid = nm.rowid AND i.id > NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_d2_single_pending
BEFORE UPDATE ON chat_department_proposals
WHEN NEW.lifecycle_status = 'pending'
 AND EXISTS (SELECT 1 FROM chat_organization_proposals o WHERE o.installation_id = NEW.installation_id AND o.session_id = NEW.session_id AND o.lifecycle_status = 'pending' AND o.id <> NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'departamento e organização formam uma família única: já existe proposta pendente na sessão');
END;

-- ===== Família: chat_organization_proposals =====
CREATE TRIGGER IF NOT EXISTS trg035_organization_no_replace
BEFORE INSERT ON chat_organization_proposals
WHEN EXISTS (SELECT 1 FROM chat_organization_proposals WHERE id = NEW.id OR user_message_id = NEW.user_message_id OR proposal_message_id = NEW.proposal_message_id)
  OR EXISTS (SELECT 1 FROM chat_department_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_position_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_contract_drafts WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'proposal identity conflict');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_no_delete
BEFORE DELETE ON chat_organization_proposals
BEGIN
    SELECT RAISE(ABORT, 'proposals cannot be deleted; cancel instead');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_scope_immutable
BEFORE UPDATE ON chat_organization_proposals
WHEN NEW.id IS NOT OLD.id OR NEW.installation_id IS NOT OLD.installation_id OR NEW.session_id IS NOT OLD.session_id OR NEW.user_message_id IS NOT OLD.user_message_id OR NEW.proposal_message_id IS NOT OLD.proposal_message_id OR NEW.name IS NOT OLD.name OR NEW.organization_kind IS NOT OLD.organization_kind OR NEW.reason IS NOT OLD.reason
  OR (OLD.result_message_id IS NOT NULL AND NEW.result_message_id IS NOT OLD.result_message_id)
BEGIN
    SELECT RAISE(ABORT, 'proposal scope is immutable after creation');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_lifecycle_transition
BEFORE UPDATE OF lifecycle_status ON chat_organization_proposals
WHEN NEW.lifecycle_status <> OLD.lifecycle_status
 AND NOT (OLD.lifecycle_status = 'pending' AND NEW.lifecycle_status IN ('approved','rejected','cancelled','superseded'))
BEGIN
    SELECT RAISE(ABORT, 'invalid proposal lifecycle transition');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_status_sync_insert
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_status_sync_update
BEFORE UPDATE ON chat_organization_proposals
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_elo_lifecycle_insert
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_elo_lifecycle_update
BEFORE UPDATE ON chat_organization_proposals
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_superseded_by_valid_insert
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_superseded_by_valid_update
BEFORE UPDATE ON chat_organization_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_supersede_pending
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_organization_proposals
       SET status = 'rejected', lifecycle_status = 'superseded',
           decided_at = datetime('now'), updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
    UPDATE chat_department_proposals
       SET status = 'rejected', lifecycle_status = 'superseded',
           decided_at = datetime('now'), updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_supersede_elo
AFTER INSERT ON chat_organization_proposals
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_organization_proposals
       SET superseded_by = NEW.id, updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'superseded' AND superseded_by IS NULL AND id <> NEW.id
       AND EXISTS (
            SELECT 1 FROM chat_messages om JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
            WHERE om.id = chat_organization_proposals.proposal_message_id
              AND (om.rowid < nm.rowid OR (om.rowid = nm.rowid AND chat_organization_proposals.id < NEW.id))
       )
       AND NOT EXISTS (
            SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) f
            JOIN chat_messages fm ON fm.id = f.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_organization_proposals.proposal_message_id
            JOIN chat_messages nm2 ON nm2.id = NEW.proposal_message_id
            WHERE f.installation_id = NEW.installation_id AND f.session_id = NEW.session_id
              AND f.id <> chat_organization_proposals.id AND f.id <> NEW.id
              AND (fm.rowid > om2.rowid OR (fm.rowid = om2.rowid AND f.id > chat_organization_proposals.id))
              AND (fm.rowid < nm2.rowid OR (fm.rowid = nm2.rowid AND f.id < NEW.id))
       );
    UPDATE chat_department_proposals
       SET superseded_by = NEW.id, updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'superseded' AND superseded_by IS NULL AND id <> NEW.id
       AND EXISTS (
            SELECT 1 FROM chat_messages om JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
            WHERE om.id = chat_department_proposals.proposal_message_id
              AND (om.rowid < nm.rowid OR (om.rowid = nm.rowid AND chat_department_proposals.id < NEW.id))
       )
       AND NOT EXISTS (
            SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) f
            JOIN chat_messages fm ON fm.id = f.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_department_proposals.proposal_message_id
            JOIN chat_messages nm2 ON nm2.id = NEW.proposal_message_id
            WHERE f.installation_id = NEW.installation_id AND f.session_id = NEW.session_id
              AND f.id <> chat_department_proposals.id AND f.id <> NEW.id
              AND (fm.rowid > om2.rowid OR (fm.rowid = om2.rowid AND f.id > chat_department_proposals.id))
              AND (fm.rowid < nm2.rowid OR (fm.rowid = nm2.rowid AND f.id < NEW.id))
       );
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_incoming_elo_valid
AFTER INSERT ON chat_organization_proposals
BEGIN
    SELECT CASE WHEN EXISTS (SELECT 1 FROM chat_position_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_contract_drafts WHERE superseded_by = NEW.id) OR EXISTS (
        SELECT 1 FROM (SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_department_proposals UNION ALL SELECT id, installation_id, session_id, proposal_message_id, superseded_by FROM chat_organization_proposals) i
        JOIN chat_messages im ON im.id = i.proposal_message_id
        JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
        WHERE i.superseded_by = NEW.id
          AND (i.installation_id <> NEW.installation_id OR i.session_id <> NEW.session_id
               OR im.rowid > nm.rowid OR (im.rowid = nm.rowid AND i.id > NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_d2_single_pending
BEFORE UPDATE ON chat_organization_proposals
WHEN NEW.lifecycle_status = 'pending'
 AND EXISTS (SELECT 1 FROM chat_department_proposals o WHERE o.installation_id = NEW.installation_id AND o.session_id = NEW.session_id AND o.lifecycle_status = 'pending' AND o.id <> NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'departamento e organização formam uma família única: já existe proposta pendente na sessão');
END;

-- ===== Família: chat_position_proposals =====
CREATE TRIGGER IF NOT EXISTS trg035_position_no_replace
BEFORE INSERT ON chat_position_proposals
WHEN EXISTS (SELECT 1 FROM chat_position_proposals WHERE id = NEW.id OR user_message_id = NEW.user_message_id OR proposal_message_id = NEW.proposal_message_id)
  OR EXISTS (SELECT 1 FROM chat_department_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_organization_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_contract_drafts WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'proposal identity conflict');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_no_delete
BEFORE DELETE ON chat_position_proposals
BEGIN
    SELECT RAISE(ABORT, 'proposals cannot be deleted; cancel instead');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_scope_immutable
BEFORE UPDATE ON chat_position_proposals
WHEN NEW.id IS NOT OLD.id OR NEW.installation_id IS NOT OLD.installation_id OR NEW.session_id IS NOT OLD.session_id OR NEW.user_message_id IS NOT OLD.user_message_id OR NEW.proposal_message_id IS NOT OLD.proposal_message_id OR NEW.company_id IS NOT OLD.company_id OR NEW.company_name IS NOT OLD.company_name OR NEW.organization_kind IS NOT OLD.organization_kind OR NEW.department_id IS NOT OLD.department_id OR NEW.department_name IS NOT OLD.department_name OR NEW.name IS NOT OLD.name OR NEW.level IS NOT OLD.level OR NEW.description IS NOT OLD.description OR NEW.reason IS NOT OLD.reason
  OR (OLD.result_message_id IS NOT NULL AND NEW.result_message_id IS NOT OLD.result_message_id)
BEGIN
    SELECT RAISE(ABORT, 'proposal scope is immutable after creation');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_lifecycle_transition
BEFORE UPDATE OF lifecycle_status ON chat_position_proposals
WHEN NEW.lifecycle_status <> OLD.lifecycle_status
 AND NOT (OLD.lifecycle_status = 'pending' AND NEW.lifecycle_status IN ('approved','rejected','cancelled','superseded'))
BEGIN
    SELECT RAISE(ABORT, 'invalid proposal lifecycle transition');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_status_sync_insert
BEFORE INSERT ON chat_position_proposals
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_status_sync_update
BEFORE UPDATE ON chat_position_proposals
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_elo_lifecycle_insert
BEFORE INSERT ON chat_position_proposals
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_elo_lifecycle_update
BEFORE UPDATE ON chat_position_proposals
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_superseded_by_valid_insert
BEFORE INSERT ON chat_position_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM chat_position_proposals t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_superseded_by_valid_update
BEFORE UPDATE ON chat_position_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM chat_position_proposals t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_supersede_pending
BEFORE INSERT ON chat_position_proposals
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_position_proposals
       SET status = 'rejected', lifecycle_status = 'superseded',
           decided_at = datetime('now'), updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_supersede_elo
AFTER INSERT ON chat_position_proposals
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_position_proposals
       SET superseded_by = NEW.id, updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'superseded' AND superseded_by IS NULL AND id <> NEW.id
       AND EXISTS (
            SELECT 1 FROM chat_messages om JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
            WHERE om.id = chat_position_proposals.proposal_message_id
              AND (om.rowid < nm.rowid OR (om.rowid = nm.rowid AND chat_position_proposals.id < NEW.id))
       )
       AND NOT EXISTS (
            SELECT 1 FROM chat_position_proposals f
            JOIN chat_messages fm ON fm.id = f.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_position_proposals.proposal_message_id
            JOIN chat_messages nm2 ON nm2.id = NEW.proposal_message_id
            WHERE f.installation_id = NEW.installation_id AND f.session_id = NEW.session_id
              AND f.id <> chat_position_proposals.id AND f.id <> NEW.id
              AND (fm.rowid > om2.rowid OR (fm.rowid = om2.rowid AND f.id > chat_position_proposals.id))
              AND (fm.rowid < nm2.rowid OR (fm.rowid = nm2.rowid AND f.id < NEW.id))
       );
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_incoming_elo_valid
AFTER INSERT ON chat_position_proposals
BEGIN
    SELECT CASE WHEN EXISTS (SELECT 1 FROM chat_department_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_organization_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_contract_drafts WHERE superseded_by = NEW.id) OR EXISTS (
        SELECT 1 FROM chat_position_proposals i
        JOIN chat_messages im ON im.id = i.proposal_message_id
        JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
        WHERE i.superseded_by = NEW.id
          AND (i.installation_id <> NEW.installation_id OR i.session_id <> NEW.session_id
               OR im.rowid > nm.rowid OR (im.rowid = nm.rowid AND i.id > NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

-- ===== Família: chat_tool_access_proposals =====
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_no_replace
BEFORE INSERT ON chat_tool_access_proposals
WHEN EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE id = NEW.id OR user_message_id = NEW.user_message_id OR proposal_message_id = NEW.proposal_message_id)
  OR EXISTS (SELECT 1 FROM chat_department_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_organization_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_position_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_contract_drafts WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'proposal identity conflict');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_no_delete
BEFORE DELETE ON chat_tool_access_proposals
BEGIN
    SELECT RAISE(ABORT, 'proposals cannot be deleted; cancel instead');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_scope_immutable
BEFORE UPDATE ON chat_tool_access_proposals
WHEN NEW.id IS NOT OLD.id OR NEW.installation_id IS NOT OLD.installation_id OR NEW.session_id IS NOT OLD.session_id OR NEW.user_message_id IS NOT OLD.user_message_id OR NEW.proposal_message_id IS NOT OLD.proposal_message_id OR NEW.employee_id IS NOT OLD.employee_id OR NEW.employee_name IS NOT OLD.employee_name OR NEW.company_id IS NOT OLD.company_id OR NEW.company_name IS NOT OLD.company_name OR NEW.organization_kind IS NOT OLD.organization_kind OR NEW.department_id IS NOT OLD.department_id OR NEW.department_name IS NOT OLD.department_name OR NEW.action IS NOT OLD.action OR NEW.tool_keys IS NOT OLD.tool_keys OR NEW.reason IS NOT OLD.reason
  OR (OLD.result_message_id IS NOT NULL AND NEW.result_message_id IS NOT OLD.result_message_id)
BEGIN
    SELECT RAISE(ABORT, 'proposal scope is immutable after creation');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_lifecycle_transition
BEFORE UPDATE OF lifecycle_status ON chat_tool_access_proposals
WHEN NEW.lifecycle_status <> OLD.lifecycle_status
 AND NOT (OLD.lifecycle_status = 'pending' AND NEW.lifecycle_status IN ('approved','rejected','cancelled','superseded'))
BEGIN
    SELECT RAISE(ABORT, 'invalid proposal lifecycle transition');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_status_sync_insert
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_status_sync_update
BEFORE UPDATE ON chat_tool_access_proposals
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_elo_lifecycle_insert
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_elo_lifecycle_update
BEFORE UPDATE ON chat_tool_access_proposals
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_superseded_by_valid_insert
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM chat_tool_access_proposals t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_superseded_by_valid_update
BEFORE UPDATE ON chat_tool_access_proposals
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM chat_tool_access_proposals t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_contract_drafts w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_supersede_pending
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_tool_access_proposals
       SET status = 'rejected', lifecycle_status = 'superseded',
           decided_at = datetime('now'), updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_supersede_elo
AFTER INSERT ON chat_tool_access_proposals
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_tool_access_proposals
       SET superseded_by = NEW.id, updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'superseded' AND superseded_by IS NULL AND id <> NEW.id
       AND EXISTS (
            SELECT 1 FROM chat_messages om JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
            WHERE om.id = chat_tool_access_proposals.proposal_message_id
              AND (om.rowid < nm.rowid OR (om.rowid = nm.rowid AND chat_tool_access_proposals.id < NEW.id))
       )
       AND NOT EXISTS (
            SELECT 1 FROM chat_tool_access_proposals f
            JOIN chat_messages fm ON fm.id = f.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_tool_access_proposals.proposal_message_id
            JOIN chat_messages nm2 ON nm2.id = NEW.proposal_message_id
            WHERE f.installation_id = NEW.installation_id AND f.session_id = NEW.session_id
              AND f.id <> chat_tool_access_proposals.id AND f.id <> NEW.id
              AND (fm.rowid > om2.rowid OR (fm.rowid = om2.rowid AND f.id > chat_tool_access_proposals.id))
              AND (fm.rowid < nm2.rowid OR (fm.rowid = nm2.rowid AND f.id < NEW.id))
       );
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_incoming_elo_valid
AFTER INSERT ON chat_tool_access_proposals
BEGIN
    SELECT CASE WHEN EXISTS (SELECT 1 FROM chat_department_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_organization_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_position_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_contract_drafts WHERE superseded_by = NEW.id) OR EXISTS (
        SELECT 1 FROM chat_tool_access_proposals i
        JOIN chat_messages im ON im.id = i.proposal_message_id
        JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
        WHERE i.superseded_by = NEW.id
          AND (i.installation_id <> NEW.installation_id OR i.session_id <> NEW.session_id
               OR im.rowid > nm.rowid OR (im.rowid = nm.rowid AND i.id > NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

-- ===== Família: chat_contract_drafts =====
CREATE TRIGGER IF NOT EXISTS trg035_contract_no_replace
BEFORE INSERT ON chat_contract_drafts
WHEN EXISTS (SELECT 1 FROM chat_contract_drafts WHERE id = NEW.id OR user_message_id = NEW.user_message_id OR proposal_message_id = NEW.proposal_message_id)
  OR EXISTS (SELECT 1 FROM chat_department_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_organization_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_position_proposals WHERE id = NEW.id) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'proposal identity conflict');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_no_delete
BEFORE DELETE ON chat_contract_drafts
BEGIN
    SELECT RAISE(ABORT, 'proposals cannot be deleted; cancel instead');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_scope_immutable
BEFORE UPDATE ON chat_contract_drafts
WHEN NEW.id IS NOT OLD.id OR NEW.installation_id IS NOT OLD.installation_id OR NEW.session_id IS NOT OLD.session_id OR NEW.user_message_id IS NOT OLD.user_message_id OR NEW.proposal_message_id IS NOT OLD.proposal_message_id OR NEW.company_id IS NOT OLD.company_id OR NEW.company_name IS NOT OLD.company_name OR NEW.organization_kind IS NOT OLD.organization_kind OR NEW.department_id IS NOT OLD.department_id OR NEW.department_name IS NOT OLD.department_name OR NEW.position_id IS NOT OLD.position_id OR NEW.position_name IS NOT OLD.position_name OR NEW.name IS NOT OLD.name OR NEW.description IS NOT OLD.description OR NEW.reason IS NOT OLD.reason OR NEW.created_at IS NOT OLD.created_at
  OR (OLD.result_message_id IS NOT NULL AND NEW.result_message_id IS NOT OLD.result_message_id)
BEGIN
    SELECT RAISE(ABORT, 'proposal scope is immutable after creation');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_lifecycle_transition
BEFORE UPDATE OF lifecycle_status ON chat_contract_drafts
WHEN NEW.lifecycle_status <> OLD.lifecycle_status
 AND NOT (OLD.lifecycle_status = 'pending' AND NEW.lifecycle_status IN ('approved','rejected','cancelled','superseded'))
BEGIN
    SELECT RAISE(ABORT, 'invalid proposal lifecycle transition');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_status_sync_insert
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_status_sync_update
BEFORE UPDATE ON chat_contract_drafts
WHEN NEW.status <> CASE NEW.lifecycle_status WHEN 'pending' THEN 'pending' WHEN 'approved' THEN 'approved' ELSE 'rejected' END
BEGIN
    SELECT RAISE(ABORT, 'proposal status out of sync with lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_elo_lifecycle_insert
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_elo_lifecycle_update
BEFORE UPDATE ON chat_contract_drafts
WHEN NEW.lifecycle_status <> 'superseded' AND NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by requires superseded lifecycle');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_superseded_by_valid_insert
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM chat_contract_drafts t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_superseded_by_valid_update
BEFORE UPDATE ON chat_contract_drafts
WHEN NEW.superseded_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.superseded_by = NEW.id OR NOT EXISTS (
        SELECT 1 FROM chat_contract_drafts t
        JOIN chat_messages tm ON tm.id = t.proposal_message_id
        JOIN chat_messages om ON om.id = NEW.proposal_message_id
        WHERE t.id = NEW.superseded_by
          AND t.installation_id = NEW.installation_id
          AND t.session_id = NEW.session_id
          AND (tm.rowid > om.rowid OR (tm.rowid = om.rowid AND t.id > NEW.id))
    ) OR EXISTS (SELECT 1 FROM chat_department_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_organization_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_position_proposals w WHERE w.id = NEW.superseded_by) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals w WHERE w.id = NEW.superseded_by)
    THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_supersede_pending
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_contract_drafts
       SET status = 'rejected', lifecycle_status = 'superseded',
           decided_at = datetime('now'), updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'pending';
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_supersede_elo
AFTER INSERT ON chat_contract_drafts
WHEN NEW.lifecycle_status = 'pending'
BEGIN
    UPDATE chat_contract_drafts
       SET superseded_by = NEW.id, updated_at = datetime('now')
     WHERE installation_id = NEW.installation_id AND session_id = NEW.session_id
       AND lifecycle_status = 'superseded' AND superseded_by IS NULL AND id <> NEW.id
       AND EXISTS (
            SELECT 1 FROM chat_messages om JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
            WHERE om.id = chat_contract_drafts.proposal_message_id
              AND (om.rowid < nm.rowid OR (om.rowid = nm.rowid AND chat_contract_drafts.id < NEW.id))
       )
       AND NOT EXISTS (
            SELECT 1 FROM chat_contract_drafts f
            JOIN chat_messages fm ON fm.id = f.proposal_message_id
            JOIN chat_messages om2 ON om2.id = chat_contract_drafts.proposal_message_id
            JOIN chat_messages nm2 ON nm2.id = NEW.proposal_message_id
            WHERE f.installation_id = NEW.installation_id AND f.session_id = NEW.session_id
              AND f.id <> chat_contract_drafts.id AND f.id <> NEW.id
              AND (fm.rowid > om2.rowid OR (fm.rowid = om2.rowid AND f.id > chat_contract_drafts.id))
              AND (fm.rowid < nm2.rowid OR (fm.rowid = nm2.rowid AND f.id < NEW.id))
       );
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_incoming_elo_valid
AFTER INSERT ON chat_contract_drafts
BEGIN
    SELECT CASE WHEN EXISTS (SELECT 1 FROM chat_department_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_organization_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_position_proposals WHERE superseded_by = NEW.id) OR EXISTS (SELECT 1 FROM chat_tool_access_proposals WHERE superseded_by = NEW.id) OR EXISTS (
        SELECT 1 FROM chat_contract_drafts i
        JOIN chat_messages im ON im.id = i.proposal_message_id
        JOIN chat_messages nm ON nm.id = NEW.proposal_message_id
        WHERE i.superseded_by = NEW.id
          AND (i.installation_id <> NEW.installation_id OR i.session_id <> NEW.session_id
               OR im.rowid > nm.rowid OR (im.rowid = nm.rowid AND i.id > NEW.id))
    ) THEN RAISE(ABORT, 'superseded_by fora da mesma instalação e sessão') END;
END;

-- ---------------------------------------------------------------------------
-- F5: append-only de organizational_audit_events contra REPLACE
-- ---------------------------------------------------------------------------
CREATE TRIGGER IF NOT EXISTS trg035_organizational_audit_no_replace
BEFORE INSERT ON organizational_audit_events
WHEN EXISTS (SELECT 1 FROM organizational_audit_events WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'audit event identity conflict');
END;


-- ---------------------------------------------------------------------------
-- F6: orquestração — planos, etapas e eventos
-- ---------------------------------------------------------------------------
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_no_replace
BEFORE INSERT ON chat_tool_plans
WHEN EXISTS (SELECT 1 FROM chat_tool_plans WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'tool plan identity conflict');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_no_delete
BEFORE DELETE ON chat_tool_plans
BEGIN
    SELECT RAISE(ABORT, 'tool plans cannot be deleted; cancel instead');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_scope_immutable
BEFORE UPDATE ON chat_tool_plans
WHEN NEW.id IS NOT OLD.id
  OR NEW.installation_id IS NOT OLD.installation_id
  OR NEW.session_id IS NOT OLD.session_id
  OR NEW.user_message_id IS NOT OLD.user_message_id
  OR NEW.fingerprint IS NOT OLD.fingerprint
  OR NEW.calls_json IS NOT OLD.calls_json
  OR NEW.steps_count IS NOT OLD.steps_count
  OR NEW.max_calls IS NOT OLD.max_calls
  OR NEW.max_rounds IS NOT OLD.max_rounds
  OR NEW.max_tokens_estimate IS NOT OLD.max_tokens_estimate
BEGIN
    SELECT RAISE(ABORT, 'tool plan scope is immutable after creation');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_authorized_fingerprint_insert
BEFORE INSERT ON chat_tool_plans
WHEN NEW.authorized_fingerprint IS NOT NULL AND NEW.authorized_fingerprint <> NEW.fingerprint
BEGIN
    SELECT RAISE(ABORT, 'authorized fingerprint must match plan fingerprint');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_authorized_fingerprint_update
BEFORE UPDATE ON chat_tool_plans
WHEN (OLD.authorized_fingerprint IS NOT NULL AND NEW.authorized_fingerprint IS NOT OLD.authorized_fingerprint)
  OR (NEW.authorized_fingerprint IS NOT NULL AND NEW.authorized_fingerprint <> NEW.fingerprint)
BEGIN
    SELECT RAISE(ABORT, 'authorized fingerprint is immutable');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_terminal_immutable
BEFORE UPDATE ON chat_tool_plans
WHEN OLD.state IN ('completed','failed','cancelled','superseded')
BEGIN
    SELECT RAISE(ABORT, 'finished tool plan is immutable');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_state_transition
BEFORE UPDATE OF state ON chat_tool_plans
WHEN NEW.state <> OLD.state
 AND NOT (
    (OLD.state = 'draft' AND NEW.state IN ('awaiting_authorization','authorized','cancelled','superseded'))
    OR (OLD.state = 'awaiting_authorization' AND NEW.state IN ('authorized','cancelled','superseded'))
    OR (OLD.state = 'authorized' AND NEW.state IN ('running','cancelled','superseded'))
    OR (OLD.state = 'running' AND NEW.state IN ('authorized','completed','failed','cancelled','superseded'))
 )
BEGIN
    SELECT RAISE(ABORT, 'invalid tool plan state transition');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_superseded_by_insert
BEFORE INSERT ON chat_tool_plans
WHEN NEW.superseded_by IS NOT NULL
 AND (NEW.state <> 'superseded' OR NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1 FROM chat_tool_plans t
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id OR t.session_id <> NEW.session_id)
 ))
BEGIN
    SELECT RAISE(ABORT, 'plan superseded_by fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_superseded_by_update
BEFORE UPDATE ON chat_tool_plans
WHEN NEW.superseded_by IS NOT NULL
 AND (NEW.state <> 'superseded' OR NEW.superseded_by = NEW.id OR EXISTS (
        SELECT 1 FROM chat_tool_plans t
        WHERE t.id = NEW.superseded_by
          AND (t.installation_id <> NEW.installation_id OR t.session_id <> NEW.session_id)
 ))
BEGIN
    SELECT RAISE(ABORT, 'plan superseded_by fora da mesma instalação e sessão');
END;

CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_coherence
BEFORE INSERT ON chat_tool_plan_steps
WHEN NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id AND p.session_id = NEW.session_id
)
BEGIN
    SELECT RAISE(ABORT, 'tool plan step outside plan scope');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_no_replace
BEFORE INSERT ON chat_tool_plan_steps
WHEN EXISTS (
    SELECT 1 FROM chat_tool_plan_steps
    WHERE id = NEW.id
       OR (plan_id = NEW.plan_id AND step_index = NEW.step_index)
       OR (plan_id = NEW.plan_id AND idempotency_key = NEW.idempotency_key)
       OR (plan_id = NEW.plan_id AND tool_call_id = NEW.tool_call_id)
)
BEGIN
    SELECT RAISE(ABORT, 'tool plan step identity conflict');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_no_delete
BEFORE DELETE ON chat_tool_plan_steps
BEGIN
    SELECT RAISE(ABORT, 'tool plan steps cannot be deleted');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_scope_immutable
BEFORE UPDATE ON chat_tool_plan_steps
WHEN NEW.id IS NOT OLD.id
  OR NEW.plan_id IS NOT OLD.plan_id
  OR NEW.installation_id IS NOT OLD.installation_id
  OR NEW.session_id IS NOT OLD.session_id
  OR NEW.step_index IS NOT OLD.step_index
  OR NEW.tool_call_id IS NOT OLD.tool_call_id
  OR NEW.tool_name IS NOT OLD.tool_name
  OR NEW.arguments_json IS NOT OLD.arguments_json
  OR NEW.depends_on_json IS NOT OLD.depends_on_json
  OR NEW.effects_json IS NOT OLD.effects_json
  OR NEW.idempotency_key IS NOT OLD.idempotency_key
  OR (OLD.proposal_message_id IS NOT NULL AND NEW.proposal_message_id IS NOT OLD.proposal_message_id)
BEGIN
    SELECT RAISE(ABORT, 'tool plan step scope is immutable after creation');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_terminal_immutable
BEFORE UPDATE ON chat_tool_plan_steps
WHEN OLD.state IN ('executed','failed','skipped','cancelled')
BEGIN
    SELECT RAISE(ABORT, 'finished tool plan step is immutable');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_state_transition
BEFORE UPDATE OF state ON chat_tool_plan_steps
WHEN NEW.state <> OLD.state
 AND NOT (
    (OLD.state = 'planned' AND NEW.state IN ('authorized','cancelled','skipped'))
    OR (OLD.state = 'authorized' AND NEW.state IN ('running','executed','failed','cancelled','skipped'))
    OR (OLD.state = 'running' AND NEW.state IN ('executed','failed','authorized','cancelled','skipped'))
 )
BEGIN
    SELECT RAISE(ABORT, 'invalid tool plan step state transition');
END;

CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_event_coherence
BEFORE INSERT ON chat_tool_plan_events
WHEN NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id AND p.installation_id = NEW.installation_id
) OR EXISTS (SELECT 1 FROM chat_tool_plan_events WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'tool plan event outside plan scope');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_event_no_update
BEFORE UPDATE ON chat_tool_plan_events
BEGIN
    SELECT RAISE(ABORT, 'chat_tool_plan_events is append-only');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_event_no_delete
BEFORE DELETE ON chat_tool_plan_events
BEGIN
    SELECT RAISE(ABORT, 'chat_tool_plan_events is append-only');
END;

-- ---------------------------------------------------------------------------
-- Residuais da reauditoria da PR #140: N1, N2, N2b, F8 e baixos
-- (gatilhos criados depois do saneamento acima, que continua válido
-- para upgrade com dano pré-035)
-- ---------------------------------------------------------------------------

-- ===== Família: chat_department_proposals (residuais) =====
CREATE TRIGGER IF NOT EXISTS trg035_department_elo_no_erase
BEFORE UPDATE ON chat_department_proposals
WHEN OLD.lifecycle_status = 'superseded'
 AND OLD.superseded_by IS NOT NULL AND NEW.superseded_by IS NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by cannot be erased while a successor exists');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_result_message_valid_insert
BEFORE INSERT ON chat_department_proposals
WHEN NEW.result_message_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_result_message_valid_update
BEFORE UPDATE ON chat_department_proposals
WHEN NEW.result_message_id IS NOT NULL
 AND NEW.result_message_id IS NOT OLD.result_message_id
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_decided_at_no_preset
BEFORE INSERT ON chat_department_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_decided_at_immutable
BEFORE UPDATE ON chat_department_proposals
WHEN OLD.decided_at IS NOT NULL AND NEW.decided_at IS NOT OLD.decided_at
BEGIN
    SELECT RAISE(ABORT, 'decided_at is immutable after decision');
END;

-- ===== Família: chat_organization_proposals (residuais) =====
CREATE TRIGGER IF NOT EXISTS trg035_organization_elo_no_erase
BEFORE UPDATE ON chat_organization_proposals
WHEN OLD.lifecycle_status = 'superseded'
 AND OLD.superseded_by IS NOT NULL AND NEW.superseded_by IS NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by cannot be erased while a successor exists');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_result_message_valid_insert
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.result_message_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_result_message_valid_update
BEFORE UPDATE ON chat_organization_proposals
WHEN NEW.result_message_id IS NOT NULL
 AND NEW.result_message_id IS NOT OLD.result_message_id
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_decided_at_no_preset
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_decided_at_immutable
BEFORE UPDATE ON chat_organization_proposals
WHEN OLD.decided_at IS NOT NULL AND NEW.decided_at IS NOT OLD.decided_at
BEGIN
    SELECT RAISE(ABORT, 'decided_at is immutable after decision');
END;

-- ===== Família: chat_position_proposals (residuais) =====
CREATE TRIGGER IF NOT EXISTS trg035_position_elo_no_erase
BEFORE UPDATE ON chat_position_proposals
WHEN OLD.lifecycle_status = 'superseded'
 AND OLD.superseded_by IS NOT NULL AND NEW.superseded_by IS NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by cannot be erased while a successor exists');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_result_message_valid_insert
BEFORE INSERT ON chat_position_proposals
WHEN NEW.result_message_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_result_message_valid_update
BEFORE UPDATE ON chat_position_proposals
WHEN NEW.result_message_id IS NOT NULL
 AND NEW.result_message_id IS NOT OLD.result_message_id
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_decided_at_no_preset
BEFORE INSERT ON chat_position_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_decided_at_immutable
BEFORE UPDATE ON chat_position_proposals
WHEN OLD.decided_at IS NOT NULL AND NEW.decided_at IS NOT OLD.decided_at
BEGIN
    SELECT RAISE(ABORT, 'decided_at is immutable after decision');
END;

-- ===== Família: chat_tool_access_proposals (residuais) =====
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_elo_no_erase
BEFORE UPDATE ON chat_tool_access_proposals
WHEN OLD.lifecycle_status = 'superseded'
 AND OLD.superseded_by IS NOT NULL AND NEW.superseded_by IS NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by cannot be erased while a successor exists');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_result_message_valid_insert
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.result_message_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_result_message_valid_update
BEFORE UPDATE ON chat_tool_access_proposals
WHEN NEW.result_message_id IS NOT NULL
 AND NEW.result_message_id IS NOT OLD.result_message_id
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_decided_at_no_preset
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_decided_at_immutable
BEFORE UPDATE ON chat_tool_access_proposals
WHEN OLD.decided_at IS NOT NULL AND NEW.decided_at IS NOT OLD.decided_at
BEGIN
    SELECT RAISE(ABORT, 'decided_at is immutable after decision');
END;

-- ===== Família: chat_contract_drafts (residuais) =====
CREATE TRIGGER IF NOT EXISTS trg035_contract_elo_no_erase
BEFORE UPDATE ON chat_contract_drafts
WHEN OLD.lifecycle_status = 'superseded'
 AND OLD.superseded_by IS NOT NULL AND NEW.superseded_by IS NULL
BEGIN
    SELECT RAISE(ABORT, 'superseded_by cannot be erased while a successor exists');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_result_message_valid_insert
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.result_message_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_result_message_valid_update
BEFORE UPDATE ON chat_contract_drafts
WHEN NEW.result_message_id IS NOT NULL
 AND NEW.result_message_id IS NOT OLD.result_message_id
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_decided_at_no_preset
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_decided_at_immutable
BEFORE UPDATE ON chat_contract_drafts
WHEN OLD.decided_at IS NOT NULL AND NEW.decided_at IS NOT OLD.decided_at
BEGIN
    SELECT RAISE(ABORT, 'decided_at is immutable after decision');
END;

-- ===== Planos e etapas (N1, N2, N2b e baixos) =====
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_single_active
BEFORE INSERT ON chat_tool_plans
WHEN NEW.state IN ('draft','awaiting_authorization','authorized','running')
 AND EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.installation_id = NEW.installation_id
      AND p.session_id = NEW.session_id
      AND p.state IN ('draft','awaiting_authorization','authorized','running')
      AND p.id <> NEW.id
 )
BEGIN
    SELECT RAISE(ABORT, 'an active tool plan already exists in this session');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_incoming_elo_valid
AFTER INSERT ON chat_tool_plans
BEGIN
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM chat_tool_plans i
        WHERE i.superseded_by = NEW.id
          AND (i.installation_id <> NEW.installation_id OR i.session_id <> NEW.session_id)
    ) THEN RAISE(ABORT, 'plan superseded_by fora da mesma instalação e sessão') END;
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_decided_at_immutable
BEFORE UPDATE ON chat_tool_plans
WHEN OLD.decided_at IS NOT NULL AND NEW.decided_at IS NOT OLD.decided_at
BEGIN
    SELECT RAISE(ABORT, 'decided_at is immutable after decision');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_plan_state
BEFORE INSERT ON chat_tool_plan_steps
WHEN NOT EXISTS (
    SELECT 1 FROM chat_tool_plans p
    WHERE p.id = NEW.plan_id
      AND p.state IN ('draft','awaiting_authorization')
 )
BEGIN
    SELECT RAISE(ABORT, 'tool plan steps can only be inserted before authorization');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_result_message_valid_insert
BEFORE INSERT ON chat_tool_plan_steps
WHEN NEW.result_message_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_step_result_message_valid_update
BEFORE UPDATE ON chat_tool_plan_steps
WHEN NEW.result_message_id IS NOT NULL
 AND NEW.result_message_id IS NOT OLD.result_message_id
 AND NOT EXISTS (
    SELECT 1 FROM chat_messages m
    WHERE m.id = NEW.result_message_id
      AND m.session_id = NEW.session_id
      AND m.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'result_message_id fora da mesma instalação e sessão');
END;

-- Campos de decisão não podem ser pré-preenchidos em proposta pendente
-- (a decisão grava lifecycle + decided_at + result_message_id juntos).

CREATE TRIGGER IF NOT EXISTS trg035_department_decided_at_no_preset_update
BEFORE UPDATE ON chat_department_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_result_message_no_preset_insert
BEFORE INSERT ON chat_department_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_department_result_message_no_preset_update
BEFORE UPDATE ON chat_department_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;

CREATE TRIGGER IF NOT EXISTS trg035_organization_decided_at_no_preset_update
BEFORE UPDATE ON chat_organization_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_result_message_no_preset_insert
BEFORE INSERT ON chat_organization_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_organization_result_message_no_preset_update
BEFORE UPDATE ON chat_organization_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;

CREATE TRIGGER IF NOT EXISTS trg035_position_decided_at_no_preset_update
BEFORE UPDATE ON chat_position_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_result_message_no_preset_insert
BEFORE INSERT ON chat_position_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_position_result_message_no_preset_update
BEFORE UPDATE ON chat_position_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;

CREATE TRIGGER IF NOT EXISTS trg035_tool_access_decided_at_no_preset_update
BEFORE UPDATE ON chat_tool_access_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_result_message_no_preset_insert
BEFORE INSERT ON chat_tool_access_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_access_result_message_no_preset_update
BEFORE UPDATE ON chat_tool_access_proposals
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;

CREATE TRIGGER IF NOT EXISTS trg035_contract_decided_at_no_preset_update
BEFORE UPDATE ON chat_contract_drafts
WHEN NEW.lifecycle_status = 'pending' AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_result_message_no_preset_insert
BEFORE INSERT ON chat_contract_drafts
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;
CREATE TRIGGER IF NOT EXISTS trg035_contract_result_message_no_preset_update
BEFORE UPDATE ON chat_contract_drafts
WHEN NEW.lifecycle_status = 'pending' AND NEW.result_message_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'result_message_id requires a decided proposal');
END;

CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_decided_at_no_preset_insert
BEFORE INSERT ON chat_tool_plans
WHEN NEW.state IN ('draft','awaiting_authorization') AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided plan');
END;
CREATE TRIGGER IF NOT EXISTS trg035_tool_plan_decided_at_no_preset_update
BEFORE UPDATE ON chat_tool_plans
WHEN NEW.state IN ('draft','awaiting_authorization') AND NEW.decided_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'decided_at requires a decided plan');
END;
