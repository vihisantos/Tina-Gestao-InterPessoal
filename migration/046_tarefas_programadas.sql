-- Tarefas programadas persistentes (issues #26 e #30, etapa núcleo).
--
-- Agenda local do proprietário: tarefa única, diária ou semanal para a
-- Tina (employee_id NULL) ou para um funcionário designado. Horários
-- são registrados em America/Sao_Paulo (UTC-3 fixo, sem horário de
-- verão desde 2019); next_run_at/scheduled_for guardam o instante UTC
-- correspondente em RFC 3339.
--
-- Execuções têm chave de idempotência única por tarefa + horário
-- previsto: o claim atômico de uma ocorrência vencida nunca gera duas
-- execuções para o mesmo horário, mesmo com verificações concorrentes.
-- Ocorrência perdida (app fechado/PC desligado além da tolerância)
-- vira 'skipped' com motivo — nunca é declarada executada.
--
-- Remoção é lógica (state='removed'): o histórico de execuções
-- permanece auditável. Nada aqui amplia autonomia: tarefa programada
-- não contorna aprovações nem permissões.

CREATE TABLE scheduled_tasks (
    id TEXT PRIMARY KEY,
    installation_id TEXT NOT NULL REFERENCES installations(id) ON DELETE RESTRICT,
    employee_id TEXT REFERENCES employees(id) ON DELETE RESTRICT,
    title TEXT NOT NULL CHECK (length(trim(title)) BETWEEN 1 AND 120),
    instruction TEXT NOT NULL CHECK (length(trim(instruction)) BETWEEN 1 AND 2000),
    schedule_kind TEXT NOT NULL CHECK (schedule_kind IN ('once', 'daily', 'weekly')),
    time_of_day TEXT CHECK (
        time_of_day IS NULL
        OR time_of_day GLOB '[0-1][0-9]:[0-5][0-9]'
        OR time_of_day GLOB '2[0-3]:[0-5][0-9]'
    ),
    weekday INTEGER CHECK (weekday IS NULL OR weekday BETWEEN 0 AND 6),
    timezone TEXT NOT NULL DEFAULT 'America/Sao_Paulo'
        CHECK (timezone = 'America/Sao_Paulo'),
    state TEXT NOT NULL DEFAULT 'active'
        CHECK (state IN ('active', 'paused', 'completed', 'removed')),
    next_run_at TEXT,
    last_run_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK (
        (schedule_kind = 'once' AND time_of_day IS NULL AND weekday IS NULL)
        OR (schedule_kind = 'daily' AND time_of_day IS NOT NULL AND weekday IS NULL)
        OR (schedule_kind = 'weekly' AND time_of_day IS NOT NULL AND weekday IS NOT NULL)
    ),
    CHECK (state <> 'active' OR next_run_at IS NOT NULL)
);

CREATE INDEX idx_scheduled_tasks_due
    ON scheduled_tasks(installation_id, state, next_run_at);
CREATE INDEX idx_scheduled_tasks_employee
    ON scheduled_tasks(employee_id);

CREATE TABLE scheduled_task_runs (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE RESTRICT,
    installation_id TEXT NOT NULL REFERENCES installations(id) ON DELETE RESTRICT,
    scheduled_for TEXT NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL
        CHECK (status IN ('queued', 'running', 'completed', 'failed', 'skipped')),
    reason TEXT,
    claimed_at TEXT,
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL,
    UNIQUE(task_id, scheduled_for)
);

CREATE INDEX idx_scheduled_task_runs_task
    ON scheduled_task_runs(task_id, scheduled_for DESC);
CREATE INDEX idx_scheduled_task_runs_installation
    ON scheduled_task_runs(installation_id, created_at DESC);

-- A tarefa só nasce para funcionário ativo da própria instalação.
CREATE TRIGGER scheduled_tasks_employee_scope_insert
BEFORE INSERT ON scheduled_tasks
WHEN NEW.employee_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1
    FROM employees e
    JOIN positions p ON p.id = e.position_id
    JOIN departments d ON d.id = p.department_id
    JOIN companies c ON c.id = d.company_id
    WHERE e.id = NEW.employee_id
      AND e.is_active = 1
      AND c.installation_id = NEW.installation_id
 )
BEGIN
    SELECT RAISE(ABORT, 'scheduled task employee scope mismatch');
END;

-- Identidade e escopo da tarefa são imutáveis após a criação.
CREATE TRIGGER scheduled_tasks_identity_immutable
BEFORE UPDATE OF installation_id, employee_id ON scheduled_tasks
WHEN NEW.installation_id IS NOT OLD.installation_id
  OR NEW.employee_id IS NOT OLD.employee_id
BEGIN
    SELECT RAISE(ABORT, 'scheduled task identity is immutable');
END;

-- Execução só nasce na instalação da tarefa.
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
