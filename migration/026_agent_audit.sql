-- Tina Platform — migration 026: eventos de auditoria assinados por agente (#56)
--
-- Numeração canônica definida na issue #87 (comentário 7259411829):
-- 026 pertence à feature de auditoria assinada (PR #64 original,
-- renumerada de 017). Depende da 025 (credenciais de agentes, #55).
-- As migrations 001–012 e 024 já publicadas não são tocadas.
--
-- Segurança:
-- - Cada evento é assinado pela credencial do agente executor e encadeado
--   ao evento anterior da mesma credencial (cadeia de integridade): uma
--   única raiz e um único sucessor por elo, sem bifurcações.
-- - O evento só é aceito com credencial ativa de funcionário ativo e com
--   nonce previamente reservado na 025 (a reserva prova que a assinatura
--   ocorreu no período de validade da credencial).
-- - Append-only: UPDATE, DELETE e INSERT OR REPLACE são proibidos por
--   triggers; divergência de âncora externa bloqueia novas gravações sem
--   apagar o histórico.
-- - Minimização: o banco guarda apenas o digest (SHA-256) do payload
--   antes/depois já redigido — segredos e conteúdo bruto nunca são
--   persistidos nesta tabela.
-- - Recusas são eventos próprios (outcome='denied') com motivo obrigatório,
--   consultáveis separadamente das execuções.
-- - O isolamento por instalação/empresa é transitivo via credencial →
--   funcionário → cargo → departamento → empresa → instalação, conferido
--   na camada Rust em toda gravação e verificação.

CREATE TABLE IF NOT EXISTS agent_audit_events (
    id TEXT PRIMARY KEY NOT NULL,
    credential_id TEXT NOT NULL REFERENCES agent_credentials(id),
    task_id TEXT NOT NULL,
    requester_id TEXT NOT NULL,
    delegator_id TEXT,
    reviewer_id TEXT,
    action TEXT NOT NULL,
    resource_type TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('executed','denied','failed')),
    reason TEXT,
    model_id TEXT NOT NULL,
    model_version TEXT NOT NULL,
    occurred_at TEXT NOT NULL,
    nonce TEXT NOT NULL CHECK(length(nonce) = 36),
    payload_digest BLOB NOT NULL CHECK(length(payload_digest) = 32),
    content_digest BLOB NOT NULL CHECK(length(content_digest) = 32),
    event_digest BLOB NOT NULL UNIQUE CHECK(length(event_digest) = 32),
    previous_digest BLOB CHECK(previous_digest IS NULL OR length(previous_digest) = 32),
    signature BLOB NOT NULL CHECK(length(signature) = 64),
    UNIQUE(credential_id, nonce),
    CHECK(outcome = 'executed' OR (reason IS NOT NULL AND length(trim(reason)) > 0))
);

CREATE TRIGGER IF NOT EXISTS agent_audit_no_update
BEFORE UPDATE ON agent_audit_events
BEGIN SELECT RAISE(ABORT, 'audit events are append only'); END;

CREATE TRIGGER IF NOT EXISTS agent_audit_no_delete
BEFORE DELETE ON agent_audit_events
BEGIN SELECT RAISE(ABORT, 'audit events are append only'); END;

-- Fecha a reescrita do histórico via INSERT OR REPLACE: o delete interno
-- do REPLACE não aciona o trigger de DELETE (recursive_triggers desligado
-- é o padrão do SQLite), então um conflito em UNIQUE(credential_id, nonce)
-- ou no índice de sucessor único apagaria o evento conflitante em
-- silêncio. Mesmo padrão do employee_identity_no_replace da 024: qualquer
-- inserção que colida com um evento existente aborta antes de gravar.
CREATE TRIGGER IF NOT EXISTS agent_audit_no_replace
BEFORE INSERT ON agent_audit_events
WHEN EXISTS (
    SELECT 1 FROM agent_audit_events
    WHERE id = NEW.id
       OR event_digest = NEW.event_digest
       OR (credential_id = NEW.credential_id AND nonce = NEW.nonce)
       OR (credential_id = NEW.credential_id
           AND previous_digest IS NEW.previous_digest)
)
BEGIN SELECT RAISE(ABORT, 'audit event conflict'); END;

CREATE INDEX IF NOT EXISTS agent_audit_task
    ON agent_audit_events(task_id, occurred_at);

CREATE INDEX IF NOT EXISTS agent_audit_outcome
    ON agent_audit_events(credential_id, outcome, occurred_at);

-- Somente credencial ativa de funcionário ativo grava eventos novos.
-- Eventos históricos de credenciais revogadas permanecem verificáveis.
CREATE TRIGGER IF NOT EXISTS agent_audit_active_credential
BEFORE INSERT ON agent_audit_events
WHEN NOT EXISTS (
    SELECT 1 FROM agent_credentials c JOIN employees e ON e.id = c.employee_id
    WHERE c.id = NEW.credential_id AND c.revoked_at IS NULL AND e.status = 'active'
)
BEGIN SELECT RAISE(ABORT, 'inactive signing credential'); END;

-- O nonce do evento precisa ter sido reservado na 025 (anti-replay e
-- prova de assinatura dentro do período de validade da credencial).
CREATE TRIGGER IF NOT EXISTS agent_audit_reserved_nonce
BEFORE INSERT ON agent_audit_events
WHEN NOT EXISTS (
    SELECT 1 FROM agent_signing_nonces n
    WHERE n.credential_id = NEW.credential_id AND n.nonce = NEW.nonce
)
BEGIN SELECT RAISE(ABORT, 'audit nonce was not reserved'); END;

-- Uma cadeia por credencial; impede bifurcações e múltiplas raízes.
CREATE UNIQUE INDEX IF NOT EXISTS agent_audit_single_root
    ON agent_audit_events(credential_id)
    WHERE previous_digest IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS agent_audit_single_successor
    ON agent_audit_events(credential_id, previous_digest)
    WHERE previous_digest IS NOT NULL;

CREATE TRIGGER IF NOT EXISTS agent_audit_chain_guard
BEFORE INSERT ON agent_audit_events
BEGIN
    SELECT CASE WHEN NEW.previous_digest IS NULL AND EXISTS (
        SELECT 1 FROM agent_audit_events WHERE credential_id = NEW.credential_id
    ) THEN RAISE(ABORT, 'chain already initialized') END;
    SELECT CASE WHEN NEW.previous_digest IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM agent_audit_events p
        WHERE p.credential_id = NEW.credential_id
          AND p.event_digest = NEW.previous_digest
    ) THEN RAISE(ABORT, 'unknown chain predecessor') END;
END;
