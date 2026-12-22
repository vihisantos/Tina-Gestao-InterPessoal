-- Tina Platform — migration 041: delegação controlada (issue #24).
--
-- Estende a tabela `delegations` existente (migration 001, já usada
-- pelo estado operacional #61, pela revisão de execução #158 e pelas
-- avaliações #60) em vez de criar estrutura isolada: a delegação
-- controlada é a mesma linha, com escopo de instalação/empresa,
-- máquina de estados guardada (proposta → aguardando aprovação →
-- executando → aguardando → concluída/falha/cancelada), profundidade
-- máxima, teto de autoridade que nunca eleva privilégio, chaves de
-- idempotência de criação e de conclusão e trilha legível de eventos.
-- O `status` legado é mantido sincronizado por trigger para os
-- consumidores existentes. Linhas legadas (sem `controlled_state`)
-- não são alteradas e nunca viram controladas por UPDATE: a
-- conversão é recusada no banco (delegação controlada só nasce
-- pelo INSERT guardado abaixo), para nenhuma linha antiga pular
-- o nascimento validado nem a auditoria.
--
-- Migration aditiva: colunas novas anuláveis, tabela de eventos,
-- índices e triggers. Nenhum dado existente é alterado.

ALTER TABLE delegations ADD COLUMN installation_id TEXT;
ALTER TABLE delegations ADD COLUMN company_id TEXT
    REFERENCES companies(id) ON DELETE RESTRICT;
ALTER TABLE delegations ADD COLUMN controlled_state TEXT CHECK (
    controlled_state IS NULL OR controlled_state IN (
        'proposed', 'awaiting_approval', 'executing', 'awaiting',
        'completed', 'failed', 'cancelled'
    )
);
ALTER TABLE delegations ADD COLUMN origin_kind TEXT CHECK (
    origin_kind IS NULL OR origin_kind IN ('tina', 'supervisor')
);
ALTER TABLE delegations ADD COLUMN requires_approval INTEGER CHECK (
    requires_approval IS NULL OR requires_approval IN (0, 1)
);
ALTER TABLE delegations ADD COLUMN depth INTEGER CHECK (
    depth IS NULL OR (depth >= 1 AND depth <= 3)
);
ALTER TABLE delegations ADD COLUMN authority_ceiling INTEGER CHECK (
    authority_ceiling IS NULL OR authority_ceiling >= 0
);
ALTER TABLE delegations ADD COLUMN idempotency_key TEXT CHECK (
    idempotency_key IS NULL
    OR (length(trim(idempotency_key)) > 0 AND length(idempotency_key) <= 200)
);
ALTER TABLE delegations ADD COLUMN completion_key TEXT CHECK (
    completion_key IS NULL
    OR (length(trim(completion_key)) > 0 AND length(completion_key) <= 200)
);
ALTER TABLE delegations ADD COLUMN state_changed_at TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS idx_delegations_idempotency
    ON delegations(installation_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_delegations_controlled_scope
    ON delegations(installation_id, company_id, controlled_state, created_at)
    WHERE controlled_state IS NOT NULL;

-- Trilha legível por tarefa: um evento por transição, sem copiar o
-- conteúdo da tarefa nem o resultado. Append-only.
CREATE TABLE IF NOT EXISTS delegation_events (
    id TEXT PRIMARY KEY NOT NULL,
    delegation_id TEXT NOT NULL REFERENCES delegations(id) ON DELETE RESTRICT,
    installation_id TEXT NOT NULL,
    company_id TEXT NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    from_state TEXT CHECK (
        from_state IS NULL OR from_state IN (
            'proposed', 'awaiting_approval', 'executing', 'awaiting',
            'completed', 'failed', 'cancelled'
        )
    ),
    to_state TEXT NOT NULL CHECK (to_state IN (
        'proposed', 'awaiting_approval', 'executing', 'awaiting',
        'completed', 'failed', 'cancelled'
    )),
    -- Quem registrou a transição. O funcionário delegado nunca é
    -- registrado como proprietário: o contexto dele é sempre de
    -- funcionário da própria empresa.
    actor_kind TEXT NOT NULL CHECK (
        actor_kind IN ('owner', 'supervisor', 'tina', 'system')
    ),
    actor_employee_id TEXT REFERENCES employees(id) ON DELETE RESTRICT,
    note TEXT CHECK (
        note IS NULL OR (length(trim(note)) > 0 AND length(note) <= 500)
    ),
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_delegation_events_delegation
    ON delegation_events(delegation_id, created_at);

-- Nascimento guardado: delegação controlada só nasce `proposed`,
-- com delegante e delegado ativos, distintos e da mesma empresa da
-- instalação, teto de autoridade até o nível do delegante e, quando
-- há pai, pai controlado da mesma empresa em execução/aguardando,
-- delegado do pai como delegante do filho, profundidade do pai + 1
-- (máxima 3) e teto nunca acima do teto do pai. SQL cru não delega
-- entre empresas, para funcionário inativo nem elevando privilégio.
CREATE TRIGGER IF NOT EXISTS delegations_controlled_guard_insert
BEFORE INSERT ON delegations
WHEN NEW.controlled_state IS NOT NULL
  AND (
    NEW.controlled_state <> 'proposed'
    OR NEW.status <> 'pending'
    OR NEW.installation_id IS NULL
    OR NEW.company_id IS NULL
    OR NEW.origin_kind IS NULL
    OR NEW.requires_approval IS NULL
    OR NEW.depth IS NULL
    OR NEW.authority_ceiling IS NULL
    OR NEW.idempotency_key IS NULL
    OR NEW.completion_key IS NOT NULL
    OR NEW.result IS NOT NULL
    OR NEW.error_message IS NOT NULL
    OR NEW.completed_at IS NOT NULL
    OR NEW.delegante_id = NEW.delegado_id
    OR length(trim(NEW.task_description)) = 0
    OR length(NEW.task_description) > 2000
    OR NOT EXISTS (
        SELECT 1
        FROM employees delegator
        JOIN positions dp ON dp.id = delegator.position_id
        JOIN departments dd ON dd.id = dp.department_id
        JOIN employees assignee ON assignee.id = NEW.delegado_id
        JOIN positions ap ON ap.id = assignee.position_id
        JOIN departments ad ON ad.id = ap.department_id
        JOIN companies c ON c.id = NEW.company_id
        WHERE delegator.id = NEW.delegante_id
          AND delegator.status = 'active' AND assignee.status = 'active'
          AND dp.status = 'active' AND ap.status = 'active'
          AND dd.status = 'active' AND ad.status = 'active'
          AND dd.company_id = NEW.company_id
          AND ad.company_id = NEW.company_id
          AND c.installation_id = NEW.installation_id
          AND c.status = 'active'
          AND NEW.authority_ceiling <= dp.authority_level
    )
    OR (NEW.parent_delegation_id IS NULL AND NEW.depth <> 1)
    OR (NEW.parent_delegation_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM delegations parent
        WHERE parent.id = NEW.parent_delegation_id
          AND parent.controlled_state IN ('executing', 'awaiting')
          AND parent.installation_id = NEW.installation_id
          AND parent.company_id = NEW.company_id
          AND parent.delegado_id = NEW.delegante_id
          AND NEW.depth = parent.depth + 1
          AND NEW.authority_ceiling <= parent.authority_ceiling
    ))
  )
BEGIN
    SELECT RAISE(ABORT, 'controlled delegation scope mismatch');
END;

-- Transições guardadas: escopo e conteúdo imutáveis; só os passos
-- da máquina de estados, com o `status` legado sincronizado.
-- Conclusão exige resultado e chave de idempotência; falha exige
-- motivo; estados finais não transicionam. A atualização de
-- `updated_at` pelo trigger legado (mesmo estado, demais campos
-- iguais) continua permitida.
CREATE TRIGGER IF NOT EXISTS delegations_controlled_guard_update
BEFORE UPDATE ON delegations
WHEN OLD.controlled_state IS NOT NULL
  AND (
    NEW.id IS NOT OLD.id
    OR NEW.delegante_id IS NOT OLD.delegante_id
    OR NEW.delegado_id IS NOT OLD.delegado_id
    OR NEW.parent_delegation_id IS NOT OLD.parent_delegation_id
    OR NEW.task_description IS NOT OLD.task_description
    OR NEW.installation_id IS NOT OLD.installation_id
    OR NEW.company_id IS NOT OLD.company_id
    OR NEW.origin_kind IS NOT OLD.origin_kind
    OR NEW.requires_approval IS NOT OLD.requires_approval
    OR NEW.depth IS NOT OLD.depth
    OR NEW.authority_ceiling IS NOT OLD.authority_ceiling
    OR NEW.idempotency_key IS NOT OLD.idempotency_key
    OR NEW.created_at IS NOT OLD.created_at
    OR NOT (
        -- No-op do trigger legado de updated_at.
        (NEW.controlled_state IS OLD.controlled_state
            AND NEW.status IS OLD.status
            AND NEW.result IS OLD.result
            AND NEW.error_message IS OLD.error_message
            AND NEW.completion_key IS OLD.completion_key
            AND NEW.completed_at IS OLD.completed_at)
        OR (OLD.controlled_state = 'proposed'
            AND NEW.controlled_state = 'awaiting_approval'
            AND OLD.requires_approval = 1 AND NEW.status = 'pending')
        OR (OLD.controlled_state = 'proposed'
            AND NEW.controlled_state = 'executing'
            AND OLD.requires_approval = 0 AND NEW.status = 'in_progress')
        OR (OLD.controlled_state = 'awaiting_approval'
            AND NEW.controlled_state = 'executing'
            AND NEW.status = 'in_progress')
        OR (OLD.controlled_state = 'executing'
            AND NEW.controlled_state = 'awaiting'
            AND NEW.status = 'paused')
        OR (OLD.controlled_state = 'awaiting'
            AND NEW.controlled_state = 'executing'
            AND NEW.status = 'in_progress')
        OR (OLD.controlled_state IN ('executing', 'awaiting')
            AND NEW.controlled_state = 'completed'
            AND NEW.status = 'completed'
            AND NEW.result IS NOT NULL
            AND length(trim(NEW.result)) > 0 AND length(NEW.result) <= 4000
            AND NEW.completion_key IS NOT NULL
            AND NEW.completed_at IS NOT NULL)
        OR (OLD.controlled_state IN ('executing', 'awaiting')
            AND NEW.controlled_state = 'failed'
            AND NEW.status = 'failed'
            AND NEW.error_message IS NOT NULL
            AND length(trim(NEW.error_message)) > 0
            AND length(NEW.error_message) <= 1000
            AND NEW.completed_at IS NOT NULL)
        OR (OLD.controlled_state IN (
                'proposed', 'awaiting_approval', 'executing', 'awaiting')
            AND NEW.controlled_state = 'cancelled'
            AND NEW.status = 'cancelled'
            AND NEW.completed_at IS NOT NULL)
    )
    OR (NEW.controlled_state <> 'completed'
        AND NEW.completion_key IS NOT OLD.completion_key)
    OR (NEW.controlled_state NOT IN ('completed', 'failed', 'cancelled')
        AND NEW.completed_at IS NOT NULL)
    -- Resultado só nasce na conclusão e motivo só na falha:
    -- cancelar (ou qualquer outra transição) não grava nem altera
    -- `result`/`error_message`, e estado final não mistura os dois.
    OR (NEW.result IS NOT OLD.result
        AND NEW.controlled_state <> 'completed')
    OR (NEW.error_message IS NOT OLD.error_message
        AND NEW.controlled_state <> 'failed')
    OR (NEW.controlled_state = 'completed'
        AND NEW.error_message IS NOT NULL)
    OR (NEW.controlled_state = 'failed' AND NEW.result IS NOT NULL)
    OR (NEW.controlled_state = 'cancelled'
        AND (NEW.result IS NOT NULL OR NEW.error_message IS NOT NULL))
    -- `state_changed_at` só anda junto com a transição de estado;
    -- o no-op de `updated_at` não o move.
    OR (NEW.controlled_state IS OLD.controlled_state
        AND NEW.state_changed_at IS NOT OLD.state_changed_at)
  )
BEGIN
    SELECT RAISE(ABORT, 'invalid controlled delegation transition');
END;

-- Linha legada permanece legada: converter uma delegação antiga
-- (sem `controlled_state`) em controlada por UPDATE é recusado,
-- inclusive já em estado final e inclusive preparando os campos
-- controlados aos poucos. Sem isso, uma linha legada cruzando
-- empresas viraria `completed` com profundidade/teto/resultado
-- forjados, sem passar pelo nascimento guardado e sem evento de
-- auditoria. Delegação controlada só nasce pelo INSERT guardado.
CREATE TRIGGER IF NOT EXISTS delegations_legacy_reject_conversion
BEFORE UPDATE ON delegations
WHEN OLD.controlled_state IS NULL
  AND (
    NEW.controlled_state IS NOT NULL
    OR NEW.installation_id IS NOT OLD.installation_id
    OR NEW.company_id IS NOT OLD.company_id
    OR NEW.origin_kind IS NOT OLD.origin_kind
    OR NEW.requires_approval IS NOT OLD.requires_approval
    OR NEW.depth IS NOT OLD.depth
    OR NEW.authority_ceiling IS NOT OLD.authority_ceiling
    OR NEW.idempotency_key IS NOT OLD.idempotency_key
    OR NEW.completion_key IS NOT OLD.completion_key
    OR NEW.state_changed_at IS NOT OLD.state_changed_at
  )
BEGIN
    SELECT RAISE(ABORT, 'legacy delegation cannot become controlled');
END;

CREATE TRIGGER IF NOT EXISTS delegations_controlled_reject_delete
BEFORE DELETE ON delegations
WHEN OLD.controlled_state IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'controlled delegations are append-only: DELETE rejected');
END;

-- Evento só nasce coerente com a trilha já registrada: delegação
-- controlada do mesmo escopo, já no estado de destino (transição e
-- evento são a mesma transação no backend), `from_state` igual ao
-- `to_state` do último evento (ou nascimento `proposed` sem evento
-- anterior), passo válido da máquina de estados, ator supervisor
-- sempre identificado por funcionário da mesma empresa e nota
-- nunca copiando resultado/motivo de conclusão ou falha. Evento
-- duplicado ou com origem arbitrária é recusado.
--
-- Limite honesto: quem já tem escrita crua no banco ainda pode
-- executar uma transição válida e registrar o evento coerente
-- dela como `owner` — o banco não autentica o ator. A trilha é
-- coerente e append-only, não assinada; fechar esse resíduo pede
-- assinatura dos eventos ou o executor autenticado do chat por
-- funcionário (#76–#82), condição de reabertura registrada.
CREATE TRIGGER IF NOT EXISTS delegation_events_guard_insert
BEFORE INSERT ON delegation_events
WHEN NOT EXISTS (
    SELECT 1 FROM delegations d
    WHERE d.id = NEW.delegation_id
      AND d.controlled_state = NEW.to_state
      AND d.installation_id = NEW.installation_id
      AND d.company_id = NEW.company_id
      AND (
        (NEW.from_state IS NULL AND NEW.to_state = 'proposed'
          AND NOT EXISTS (
            SELECT 1 FROM delegation_events e
            WHERE e.delegation_id = NEW.delegation_id
          ))
        OR (NEW.from_state IS NOT NULL
          AND EXISTS (
            SELECT 1 FROM delegation_events last
            WHERE last.delegation_id = NEW.delegation_id
              AND last.to_state = NEW.from_state
              AND last.rowid = (
                SELECT MAX(rowid) FROM delegation_events
                WHERE delegation_id = NEW.delegation_id
              )
          )
          AND (
            (NEW.from_state = 'proposed'
              AND NEW.to_state = 'awaiting_approval'
              AND d.requires_approval = 1)
            OR (NEW.from_state = 'proposed'
              AND NEW.to_state = 'executing'
              AND d.requires_approval = 0)
            OR (NEW.from_state = 'awaiting_approval'
              AND NEW.to_state = 'executing')
            OR (NEW.from_state = 'executing'
              AND NEW.to_state = 'awaiting')
            OR (NEW.from_state = 'awaiting'
              AND NEW.to_state = 'executing')
            OR (NEW.from_state IN ('executing', 'awaiting')
              AND NEW.to_state IN ('completed', 'failed'))
            OR (NEW.from_state IN (
                  'proposed', 'awaiting_approval', 'executing', 'awaiting')
              AND NEW.to_state = 'cancelled')
          ))
      )
)
  OR (NEW.actor_kind = 'supervisor') <> (NEW.actor_employee_id IS NOT NULL)
  OR (NEW.actor_employee_id IS NOT NULL AND NOT EXISTS (
      SELECT 1 FROM employees actor
      JOIN positions ap ON ap.id = actor.position_id
      JOIN departments ad ON ad.id = ap.department_id
      WHERE actor.id = NEW.actor_employee_id
        AND ad.company_id = NEW.company_id
  ))
  OR (NEW.to_state IN ('completed', 'failed') AND NEW.note IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'delegation event scope mismatch');
END;

CREATE TRIGGER IF NOT EXISTS delegation_events_reject_update
BEFORE UPDATE ON delegation_events
BEGIN
    SELECT RAISE(ABORT, 'delegation_events is append-only: UPDATE rejected');
END;

CREATE TRIGGER IF NOT EXISTS delegation_events_reject_delete
BEFORE DELETE ON delegation_events
BEGIN
    SELECT RAISE(ABORT, 'delegation_events is append-only: DELETE rejected');
END;

-- Auditoria organizacional: criação e cada transição geram evento
-- na mesma transação, só com identificadores e estados — nunca o
-- conteúdo da tarefa, o resultado ou o motivo da falha.
CREATE TRIGGER IF NOT EXISTS audit_delegations_controlled_insert
AFTER INSERT ON delegations
WHEN NEW.controlled_state IS NOT NULL
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'delegation', NEW.id, 'delegation_proposed', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'delegator_id', NEW.delegante_id,
        'assignee_id', NEW.delegado_id,
        'parent_delegation_id', NEW.parent_delegation_id,
        'origin_kind', NEW.origin_kind,
        'depth', NEW.depth,
        'authority_ceiling', NEW.authority_ceiling,
        'requires_approval', NEW.requires_approval
      ));
END;

CREATE TRIGGER IF NOT EXISTS audit_delegations_controlled_transition
AFTER UPDATE OF controlled_state ON delegations
WHEN OLD.controlled_state IS NOT NULL
  AND NEW.controlled_state IS NOT OLD.controlled_state
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'delegation', NEW.id,
      'delegation_' || NEW.controlled_state, 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'from_state', OLD.controlled_state,
        'to_state', NEW.controlled_state,
        'assignee_id', NEW.delegado_id,
        'depth', NEW.depth
      ));
END;
