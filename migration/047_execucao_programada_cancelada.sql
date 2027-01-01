-- Cancelamento de execução programada em andamento (issues #26 e #30).
--
-- A migration 046 é imutável e o CHECK de status dela não aceita
-- 'cancelled': sem um status próprio, cancelar uma execução em
-- andamento só poderia ser registrado como 'failed', confundindo no
-- histórico a decisão do proprietário com uma falha real. Esta
-- migration incremental reconstrói `scheduled_task_runs` com o
-- status 'cancelled' no CHECK, preservando integralmente as linhas,
-- índices e a trigger de escopo existentes. Nenhum dado é apagado,
-- copiado para outra instalação ou reinterpretado: execuções antigas
-- mantêm exatamente o status e o motivo que já tinham.

CREATE TABLE scheduled_task_runs_047 (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE RESTRICT,
    installation_id TEXT NOT NULL REFERENCES installations(id) ON DELETE RESTRICT,
    scheduled_for TEXT NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL
        CHECK (status IN ('queued', 'running', 'completed', 'failed', 'skipped', 'cancelled')),
    reason TEXT,
    claimed_at TEXT,
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL,
    UNIQUE(task_id, scheduled_for)
);

INSERT INTO scheduled_task_runs_047
    (id, task_id, installation_id, scheduled_for, idempotency_key,
     status, reason, claimed_at, started_at, finished_at, created_at)
SELECT id, task_id, installation_id, scheduled_for, idempotency_key,
       status, reason, claimed_at, started_at, finished_at, created_at
FROM scheduled_task_runs;

DROP TABLE scheduled_task_runs;

ALTER TABLE scheduled_task_runs_047 RENAME TO scheduled_task_runs;

CREATE INDEX idx_scheduled_task_runs_task
    ON scheduled_task_runs(task_id, scheduled_for DESC);
CREATE INDEX idx_scheduled_task_runs_installation
    ON scheduled_task_runs(installation_id, created_at DESC);

-- Execução só nasce na instalação da tarefa (mesma trigger da 046,
-- recriada porque ela pertencia à tabela reconstruída).
CREATE TRIGGER scheduled_task_runs_scope_insert
BEFORE INSERT ON scheduled_task_runs
WHEN NOT EXISTS (
    SELECT 1 FROM scheduled_tasks t
    WHERE t.id = NEW.task_id
      AND t.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'scheduled task run scope mismatch');
END;
