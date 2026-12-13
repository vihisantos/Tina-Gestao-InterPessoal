-- Tina Platform — migration 031: estado operacional dos funcionários IA
-- (issue #61).
--
-- Estados operacionais: 'available' (disponível), 'working' (trabalhando),
-- 'awaiting_approval' (aguardando aprovação), 'suspended' (suspenso) e
-- 'terminated' (desligado).
--
-- Fonte de verdade: o estado atual NÃO é uma coluna mutável. Ele é derivado
-- do evento mais recente de `employee_operational_events`, um log
-- append-only de transições. Cada transição registra estado anterior e
-- novo, origem, motivo, ator (quando houver identidade confiável),
-- delegação vinculada (quando houver) e o responsável resolvido pela
-- cadeia de supervisão no instante da transição. Não existe estado
-- "mágico" sem lastro: todo estado atual aponta para a transição que o
-- produziu.
--
-- Relação com o cadastro: `employees.status` ('active' | 'inactive')
-- continua sendo o estado cadastral. O estado operacional é uma camada
-- distinta: funcionário cadastralmente inativo não pode entrar em estados
-- operacionais ativos; 'terminated' é o estado operacional do desligado.
-- A matrícula permanente (`employees.id`, migration 024) é a chave de
-- todo o histórico — transferências de cargo/departamento e trocas de
-- supervisor não movem nem apagam eventos.
--
-- Cadeia de responsabilidade: o responsável por um funcionário é derivado
-- da hierarquia (`employees.supervisor_id`): o superior mais próximo que
-- esteja cadastralmente ativo e operacionalmente apto a responder
-- ('available' ou 'working'). Superiores suspensos, desligados ou
-- inativos são pulados; sem superior apto, a responsabilidade recai sobre
-- o proprietário da instalação (`responsible_id` NULL). Cada transição
-- guarda o snapshot do responsável resolvido naquele instante, e as
-- mudanças da cadeia em si já são registradas por
-- `employee_supervisor_history` (migration 005).
--
-- Regras de imutabilidade (mesmo padrão das migrations 005/006/024):
-- - UPDATE e DELETE são rejeitados por trigger.
-- - INSERT OR REPLACE sobre um `id` existente é rejeitado por trigger
--   BEFORE INSERT (REPLACE apagaria a linha sem passar pelo fluxo normal).
-- - Continuidade: `previous_state` precisa ser o estado derivado atual
--   (NULL apenas no registro inicial, quando ainda não há eventos).
-- - Gate cadastral: estados operacionais ativos exigem
--   `employees.status = 'active'`; de 'terminated' só se sai para
--   'available' (readmissão após reativação cadastral).
-- A matriz completa de transições permitidas é validada pelo backend
-- (Rust); os triggers são defesa em profundidade contra escrita direta.
--
-- Migration aditiva: cria tabela, índices, view e triggers e registra o
-- estado inicial dos funcionários existentes a partir do cadastro
-- ('active' → 'available'; 'inactive' → 'terminated'). Nenhum dado
-- existente é alterado. `IF NOT EXISTS` e o guard `NOT EXISTS` do
-- backfill tornam a reaplicação manual segura.

-- `installation_id`, `company_id`, `position_id` e `department_id` são
-- snapshots de escopo/organização no instante da transição, sem FK —
-- mesmo padrão da trilha de auditoria (migration 009). Com FK RESTRICT,
-- excluir cargo/departamento/empresa seria bloqueado por esta tabela
-- antes da cascata alcançar o guard de identidade da migration 024,
-- mudando a semântica de exclusão já estabelecida; como snapshot
-- histórico, o registro também deve sobreviver à reorganização.
CREATE TABLE IF NOT EXISTS employee_operational_events (
    id TEXT PRIMARY KEY NOT NULL,
    employee_id TEXT NOT NULL REFERENCES employees(id) ON DELETE RESTRICT,
    installation_id TEXT NOT NULL,
    company_id TEXT NOT NULL,
    previous_state TEXT CHECK (previous_state IN
        ('available', 'working', 'awaiting_approval', 'suspended', 'terminated')),
    new_state TEXT NOT NULL CHECK (new_state IN
        ('available', 'working', 'awaiting_approval', 'suspended', 'terminated')),
    origin TEXT NOT NULL CHECK (origin IN
        ('system', 'owner', 'supervisor', 'employee', 'executor', 'recovery')),
    reason TEXT NOT NULL CHECK (length(trim(reason)) > 0),
    actor_id TEXT,
    delegation_id TEXT REFERENCES delegations(id) ON DELETE RESTRICT,
    responsible_id TEXT REFERENCES employees(id) ON DELETE RESTRICT,
    position_id TEXT,
    department_id TEXT,
    occurred_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_employee_operational_events_employee
    ON employee_operational_events(employee_id, occurred_at);

CREATE INDEX IF NOT EXISTS idx_employee_operational_events_scope
    ON employee_operational_events(installation_id, company_id, occurred_at);

CREATE INDEX IF NOT EXISTS idx_employee_operational_events_delegation
    ON employee_operational_events(delegation_id);

-- Estado inicial dos funcionários já cadastrados, derivado do cadastro.
-- `occurred_at` usa a criação do funcionário: o estado inicial vigora
-- desde então; o registro em si é feito agora, por esta migration.
INSERT INTO employee_operational_events
    (id, employee_id, installation_id, company_id, previous_state, new_state,
     origin, reason, actor_id, delegation_id, responsible_id, position_id,
     department_id, occurred_at)
SELECT
    lower(hex(randomblob(16))),
    e.id,
    c.installation_id,
    c.id,
    NULL,
    CASE WHEN e.status = 'active' THEN 'available' ELSE 'terminated' END,
    'system',
    'Estado operacional inicial derivado do cadastro (migration 031)',
    NULL,
    NULL,
    e.supervisor_id,
    e.position_id,
    d.id,
    e.created_at
FROM employees e
JOIN positions p ON p.id = e.position_id
JOIN departments d ON d.id = p.department_id
JOIN companies c ON c.id = d.company_id
WHERE NOT EXISTS (
    SELECT 1 FROM employee_operational_events ev WHERE ev.employee_id = e.id
);

-- Estado atual derivado: o evento mais recente de cada funcionário.
-- A ordem de inserção (rowid) desempata eventos no mesmo segundo, como
-- nas consultas da trilha de auditoria (migration 009).
CREATE VIEW IF NOT EXISTS employee_current_operational_state AS
SELECT
    ev.employee_id AS employee_id,
    ev.new_state AS state,
    ev.id AS last_transition_id,
    ev.previous_state AS previous_state,
    ev.origin AS origin,
    ev.reason AS reason,
    ev.actor_id AS actor_id,
    ev.delegation_id AS delegation_id,
    ev.responsible_id AS responsible_id,
    ev.installation_id AS installation_id,
    ev.company_id AS company_id,
    ev.occurred_at AS since
FROM employee_operational_events ev
WHERE ev.id = (
    SELECT latest.id
    FROM employee_operational_events latest
    WHERE latest.employee_id = ev.employee_id
    ORDER BY latest.rowid DESC
    LIMIT 1
);

-- Imutabilidade: o histórico operacional é append-only.
CREATE TRIGGER IF NOT EXISTS employee_operational_events_reject_update
BEFORE UPDATE ON employee_operational_events
BEGIN
    SELECT RAISE(ABORT, 'employee_operational_events is append-only: UPDATE rejected');
END;

CREATE TRIGGER IF NOT EXISTS employee_operational_events_reject_delete
BEFORE DELETE ON employee_operational_events
BEGIN
    SELECT RAISE(ABORT, 'employee_operational_events is append-only: DELETE rejected');
END;

-- Fecha a substituição via INSERT OR REPLACE / upsert sobre a PK: sem
-- este trigger, um REPLACE com o mesmo `id` apagaria a transição
-- anterior. Também exige `id` presente.
CREATE TRIGGER IF NOT EXISTS employee_operational_events_no_replace
BEFORE INSERT ON employee_operational_events
WHEN NEW.id IS NULL
  OR EXISTS (SELECT 1 FROM employee_operational_events WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'operational event identity conflict');
END;

-- Continuidade e gate cadastral, defesa em profundidade sobre a
-- validação do backend:
-- - `previous_state` é o estado derivado atual (NULL só sem eventos);
-- - transição para o mesmo estado é rejeitada;
-- - funcionário cadastralmente inativo só pode ir para 'terminated';
-- - de 'terminated' só se sai para 'available'.
CREATE TRIGGER IF NOT EXISTS employee_operational_events_guard_transition
BEFORE INSERT ON employee_operational_events
WHEN NEW.previous_state IS NOT (
        SELECT latest.new_state
        FROM employee_operational_events latest
        WHERE latest.employee_id = NEW.employee_id
        ORDER BY latest.rowid DESC
        LIMIT 1
     )
  OR NEW.new_state IS NEW.previous_state
  OR (NEW.new_state <> 'terminated' AND EXISTS (
        SELECT 1 FROM employees e
        WHERE e.id = NEW.employee_id AND e.status <> 'active'
     ))
  OR (NEW.previous_state = 'terminated' AND NEW.new_state <> 'available')
BEGIN
    SELECT RAISE(ABORT, 'invalid operational transition');
END;

-- Registro inicial automático: todo funcionário criado a partir desta
-- migration nasce com o estado operacional derivado do cadastro, na
-- mesma transação da criação. Sem isso, o estado inicial dependeria de
-- cada chamador lembrar de registrá-lo.
CREATE TRIGGER IF NOT EXISTS employee_operational_events_initial
AFTER INSERT ON employees
BEGIN
    INSERT INTO employee_operational_events
        (id, employee_id, installation_id, company_id, previous_state,
         new_state, origin, reason, actor_id, delegation_id,
         responsible_id, position_id, department_id, occurred_at)
    VALUES (
        lower(hex(randomblob(16))),
        NEW.id,
        (SELECT c.installation_id FROM positions p
           JOIN departments d ON d.id = p.department_id
           JOIN companies c ON c.id = d.company_id
          WHERE p.id = NEW.position_id),
        (SELECT d.company_id FROM positions p
           JOIN departments d ON d.id = p.department_id
          WHERE p.id = NEW.position_id),
        NULL,
        CASE WHEN NEW.status = 'active' THEN 'available' ELSE 'terminated' END,
        'system',
        'Estado operacional inicial derivado do cadastro',
        NULL,
        NULL,
        NEW.supervisor_id,
        NEW.position_id,
        (SELECT department_id FROM positions WHERE id = NEW.position_id),
        NEW.created_at
    );
END;

-- Trilha organizacional (migrations 009/011/012): cada transição gera um
-- evento de auditoria na mesma transação, com autoria do contexto
-- transacional quando presente e metadados estruturados da transição.
CREATE TRIGGER IF NOT EXISTS audit_employee_operational_events_insert
AFTER INSERT ON employee_operational_events
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'employee', NEW.employee_id, 'operational_state_changed', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'previous_state', NEW.previous_state,
        'new_state', NEW.new_state,
        'origin', NEW.origin,
        'reason', NEW.reason,
        'delegation_id', NEW.delegation_id,
        'responsible_id', NEW.responsible_id,
        'transition_id', NEW.id
      ));
END;
