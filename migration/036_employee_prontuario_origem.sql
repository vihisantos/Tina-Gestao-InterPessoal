-- Currículo e prontuário profissional: empresa de origem por registro
-- e transferência entre empresas (issue #57, decisão F2 aprovada pelo
-- proprietário em 14/12/2026, opção C).
--
-- Regra de negócio: o prontuário pertence à pessoa; o histórico
-- pertence ao período e à empresa em que cada fato aconteceu.
--
-- - **Histórico permanente:** a transferência entre empresas não apaga,
--   copia nem reinicia o prontuário. Os registros continuam vinculados
--   à matrícula permanente (`employees.id`) e a transferência é um fato
--   novo no mesmo histórico.
-- - **Origem imutável:** cada registro guarda a empresa (e a
--   instalação) à qual pertencia quando foi criado
--   (`origin_company_id`/`origin_installation_id`). Registros novos
--   nascem com `origin_status = 'recorded'` e origem igual à empresa
--   atual do funcionário no momento do registro — imposto por trigger
--   no banco, além da validação no repositório. O prontuário continua
--   append-only (migration 028): origem não é editável.
-- - **Visibilidade controlada:** a leitura por escopo de empresa
--   enxerga os registros do período daquela empresa; o histórico
--   completo (todas as empresas) exige o caminho autorizado do
--   proprietário, com consulta auditada. A regra é aplicada no
--   repositório/serviço; o banco garante a origem que a sustenta.
-- - **Auditoria:** criação de registro e transferência geram eventos
--   em `organizational_audit_events` na mesma transação (padrão
--   009/011/012), com autoria apenas do contexto transacional
--   verificado e metadados sem o conteúdo do registro.
--
-- Registros antigos (anteriores a esta migration) recebem origem
-- histórica apenas quando ela é **comprovável** a partir dos dados
-- existentes: a linha do tempo de `employee_assignment_history`
-- precisa explicar a posição atual do funcionário (cadeia íntegra de
-- cargos, tempos monotônicos, última movimentação igual ao cargo
-- atual, tudo na mesma instalação) e o registro precisa ter sido
-- gravado após a criação do funcionário e fora do segundo exato de
-- uma movimentação que troca de empresa (nesse segundo a ordem entre
-- registro e movimentação não é comprovável). Comprovada a linha do
-- tempo, a origem é a empresa do cargo vigente em `recorded_at`
-- (`legacy_proven`). Sem comprovação, o registro fica
-- `legacy_unproven`, com origem nula: nenhuma empresa é atribuída por
-- suposição — em especial, nunca se chuta a empresa atual.
--
-- Migration aditiva: apenas acrescenta colunas, uma tabela nova,
-- índices e triggers; nenhuma tabela existente é recriada e nenhum
-- dado é apagado. O guard anti-UPDATE da migration 028 é suspenso
-- apenas durante o backfill de origem e recriado em seguida com o
-- mesmo nome e a mesma mensagem, de modo que o append-only vale
-- antes e depois do upgrade. As colunas novas entram com
-- `ALTER TABLE ... ADD COLUMN`, que o SQLite não aceita repetir: a
-- migration é aplicada uma única vez pelo journal do SQLx, como as
-- demais.

-- ---------------------------------------------------------------------------
-- Origem por registro
-- ---------------------------------------------------------------------------
ALTER TABLE employee_professional_records
    ADD COLUMN origin_company_id TEXT REFERENCES companies(id) ON DELETE RESTRICT;
ALTER TABLE employee_professional_records
    ADD COLUMN origin_installation_id TEXT REFERENCES installations(id) ON DELETE RESTRICT;
ALTER TABLE employee_professional_records
    ADD COLUMN origin_status TEXT NOT NULL DEFAULT 'legacy_unproven'
    CHECK (origin_status IN ('recorded', 'legacy_proven', 'legacy_unproven'));

-- ---------------------------------------------------------------------------
-- Backfill conservador das origens legadas (ver cabeçalho)
-- ---------------------------------------------------------------------------
DROP TRIGGER IF EXISTS professional_record_no_update;

WITH emp AS (
    SELECT e.id AS employee_id,
           e.position_id AS current_position_id,
           e.created_at AS emp_created_at,
           c.id AS current_company_id,
           c.installation_id AS installation_id
    FROM employees e
    JOIN positions p ON p.id = e.position_id
    JOIN departments d ON d.id = p.department_id
    JOIN companies c ON c.id = d.company_id
),
pos_company AS (
    SELECT p.id AS position_id, c.id AS company_id, c.installation_id AS installation_id
    FROM positions p
    JOIN departments d ON d.id = p.department_id
    JOIN companies c ON c.id = d.company_id
),
events AS (
    SELECT h.rowid AS seq,
           h.employee_id AS employee_id,
           h.previous_position_id AS previous_position_id,
           h.new_position_id AS new_position_id,
           h.created_at AS created_at,
           LAG(h.new_position_id) OVER (PARTITION BY h.employee_id ORDER BY h.rowid) AS lag_new,
           LAG(h.created_at) OVER (PARTITION BY h.employee_id ORDER BY h.rowid) AS lag_time
    FROM employee_assignment_history h
),
consistent AS (
    SELECT emp.employee_id AS employee_id,
           CASE WHEN
               NOT EXISTS (
                   SELECT 1 FROM events ev
                   WHERE ev.employee_id = emp.employee_id
                     AND ev.lag_new IS NOT NULL
                     AND ev.previous_position_id <> ev.lag_new
               )
               AND NOT EXISTS (
                   SELECT 1 FROM events ev
                   WHERE ev.employee_id = emp.employee_id
                     AND ev.lag_time IS NOT NULL
                     AND datetime(ev.created_at) < datetime(ev.lag_time)
               )
               AND NOT EXISTS (
                   SELECT 1 FROM events ev
                   WHERE ev.employee_id = emp.employee_id
                     AND ev.seq = (SELECT MAX(seq) FROM events WHERE employee_id = emp.employee_id)
                     AND ev.new_position_id <> emp.current_position_id
               )
               AND NOT EXISTS (
                   SELECT 1 FROM events ev
                   LEFT JOIN pos_company pc1 ON pc1.position_id = ev.previous_position_id
                   LEFT JOIN pos_company pc2 ON pc2.position_id = ev.new_position_id
                   WHERE ev.employee_id = emp.employee_id
                     AND (pc1.position_id IS NULL OR pc2.position_id IS NULL
                          OR pc1.installation_id <> emp.installation_id
                          OR pc2.installation_id <> emp.installation_id)
               )
               AND NOT EXISTS (
                   SELECT 1 FROM events ev
                   WHERE ev.employee_id = emp.employee_id
                     AND datetime(ev.created_at) < datetime(emp.emp_created_at)
               )
           THEN 1 ELSE 0 END AS ok
    FROM emp
),
resolved AS (
    SELECT r.id AS record_id,
           pc.company_id AS origin_company_id,
           pc.installation_id AS origin_installation_id
    FROM employee_professional_records r
    JOIN emp ON emp.employee_id = r.employee_id
    JOIN consistent ON consistent.employee_id = r.employee_id AND consistent.ok = 1
    JOIN pos_company pc ON pc.position_id = COALESCE(
        (SELECT ev.new_position_id FROM events ev
         WHERE ev.employee_id = r.employee_id
           AND datetime(ev.created_at) < datetime(r.recorded_at)
         ORDER BY ev.seq DESC LIMIT 1),
        (SELECT ev.previous_position_id FROM events ev
         WHERE ev.employee_id = r.employee_id
         ORDER BY ev.seq ASC LIMIT 1),
        emp.current_position_id
    )
    WHERE datetime(r.recorded_at) >= datetime(emp.emp_created_at)
      AND pc.installation_id = emp.installation_id
      AND NOT EXISTS (
          SELECT 1 FROM events ev
          JOIN pos_company ppc ON ppc.position_id = ev.previous_position_id
          JOIN pos_company npc ON npc.position_id = ev.new_position_id
          WHERE ev.employee_id = r.employee_id
            AND datetime(ev.created_at) = datetime(r.recorded_at)
            AND ppc.company_id <> npc.company_id
      )
)
UPDATE employee_professional_records
SET origin_company_id = resolved.origin_company_id,
    origin_installation_id = resolved.origin_installation_id,
    origin_status = 'legacy_proven'
FROM resolved
WHERE resolved.record_id = employee_professional_records.id;

-- Append-only restaurado: corrigir continua sendo acrescentar uma
-- nova versão, nunca editar — a origem gravada é imutável.
CREATE TRIGGER IF NOT EXISTS professional_record_no_update
BEFORE UPDATE ON employee_professional_records
BEGIN
    SELECT RAISE(ABORT, 'append a correction instead of updating professional history');
END;

CREATE INDEX IF NOT EXISTS idx_professional_records_origin
    ON employee_professional_records (employee_id, origin_company_id, recorded_at);

-- Registros novos nascem com origem registrada e comprovável: a
-- empresa de origem precisa ser a empresa atual do funcionário
-- (cadeia cargo → departamento → empresa → instalação) no momento do
-- registro. Colisões de identidade/correção ficam fora deste guard
-- para continuarem abortando pelo guard anti-REPLACE da migration
-- 028, com a mensagem dele.
CREATE TRIGGER IF NOT EXISTS professional_record_origin_recorded
BEFORE INSERT ON employee_professional_records
WHEN NOT EXISTS (
    SELECT 1 FROM employee_professional_records
    WHERE id = NEW.id
       OR (NEW.supersedes_id IS NOT NULL AND supersedes_id = NEW.supersedes_id)
)
AND (
    NEW.origin_status <> 'recorded'
    OR NEW.origin_company_id IS NULL
    OR NEW.origin_installation_id IS NULL
    OR NOT EXISTS (
        SELECT 1
        FROM employees e
        JOIN positions p ON p.id = e.position_id
        JOIN departments d ON d.id = p.department_id
        JOIN companies c ON c.id = d.company_id
        WHERE e.id = NEW.employee_id
          AND c.id = NEW.origin_company_id
          AND c.installation_id = NEW.origin_installation_id
    )
)
BEGIN
    SELECT RAISE(ABORT, 'professional record origin must match employee company at creation');
END;

-- Auditoria organizacional da criação de registro (padrão
-- 009/011/012): evento atômico na mesma transação, autoria apenas do
-- contexto transacional verificado e metadados sem a descrição do
-- registro.
CREATE TRIGGER IF NOT EXISTS audit_professional_record_insert
AFTER INSERT ON employee_professional_records
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action, outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.origin_installation_id, NEW.origin_company_id, 'professional_record', NEW.id, 'record_created', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context WHERE installation_id = NEW.origin_installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context WHERE installation_id = NEW.origin_installation_id),
      json_object('employee_id', NEW.employee_id, 'category', NEW.category, 'evidence_status', NEW.evidence_status, 'origin_status', NEW.origin_status));
END;

-- ---------------------------------------------------------------------------
-- Transferências entre empresas
-- ---------------------------------------------------------------------------
-- Registro append-only de cada transferência: quem, de onde para
-- onde, com motivo e autor autenticado. A posição atual continua em
-- `employees.position_id` e a movimentação de cargo continua em
-- `employee_assignment_history`; esta tabela é o fato de negócio da
-- transferência entre empresas e a referência de comprovação do
-- registro `transfer` criado no prontuário na mesma transação.
CREATE TABLE IF NOT EXISTS employee_company_transfers (
    id TEXT PRIMARY KEY NOT NULL,
    employee_id TEXT NOT NULL REFERENCES employees(id) ON DELETE RESTRICT,
    installation_id TEXT NOT NULL REFERENCES installations(id) ON DELETE RESTRICT,
    from_company_id TEXT NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    to_company_id TEXT NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    from_position_id TEXT NOT NULL REFERENCES positions(id) ON DELETE RESTRICT,
    to_position_id TEXT NOT NULL REFERENCES positions(id) ON DELETE RESTRICT,
    reason TEXT NOT NULL CHECK (length(trim(reason, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND reason = trim(reason, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))),
    transferred_by TEXT NOT NULL CHECK (length(trim(transferred_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND transferred_by = trim(transferred_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))),
    transferred_at TEXT NOT NULL DEFAULT (datetime('now')),
    CHECK (from_company_id <> to_company_id),
    CHECK (from_position_id <> to_position_id)
);

CREATE INDEX IF NOT EXISTS idx_employee_company_transfers_employee
    ON employee_company_transfers (employee_id, transferred_at);

-- Os cargos de origem e destino precisam pertencer às empresas
-- declaradas, na mesma instalação, e o fato precisa estar ligado ao
-- funcionário: no momento da inserção ele já ocupa o cargo destino
-- nessa instalação (o fluxo do app atualiza `employees.position_id`
-- antes de gravar o fato, na mesma transação). Um INSERT direto com
-- empresas trocadas, de outra instalação ou sem relação com o estado
-- atual do funcionário é rejeitado no banco.
CREATE TRIGGER IF NOT EXISTS employee_company_transfer_scope
BEFORE INSERT ON employee_company_transfers
WHEN NOT EXISTS (
    SELECT 1
    FROM positions p
    JOIN departments d ON d.id = p.department_id
    JOIN companies c ON c.id = d.company_id
    WHERE p.id = NEW.from_position_id
      AND c.id = NEW.from_company_id
      AND c.installation_id = NEW.installation_id
)
OR NOT EXISTS (
    SELECT 1
    FROM positions p
    JOIN departments d ON d.id = p.department_id
    JOIN companies c ON c.id = d.company_id
    WHERE p.id = NEW.to_position_id
      AND c.id = NEW.to_company_id
      AND c.installation_id = NEW.installation_id
)
OR NOT EXISTS (
    SELECT 1
    FROM employees e
    JOIN positions p ON p.id = e.position_id
    JOIN departments d ON d.id = p.department_id
    JOIN companies c ON c.id = d.company_id
    WHERE e.id = NEW.employee_id
      AND e.position_id = NEW.to_position_id
      AND c.id = NEW.to_company_id
      AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'company transfer scope does not match position chain');
END;

-- Fecha a troca silenciosa via INSERT OR REPLACE (padrão da
-- migration 024).
CREATE TRIGGER IF NOT EXISTS employee_company_transfer_no_replace
BEFORE INSERT ON employee_company_transfers
WHEN EXISTS (SELECT 1 FROM employee_company_transfers WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'company transfer identity conflict');
END;

-- O registro da transferência nunca é editado nem apagado.
CREATE TRIGGER IF NOT EXISTS employee_company_transfer_no_update
BEFORE UPDATE ON employee_company_transfers
BEGIN
    SELECT RAISE(ABORT, 'company transfer history is append-only');
END;

CREATE TRIGGER IF NOT EXISTS employee_company_transfer_no_delete
BEFORE DELETE ON employee_company_transfers
BEGIN
    SELECT RAISE(ABORT, 'company transfer history is append-only');
END;

-- Auditoria organizacional da transferência (padrão 009/011/012):
-- evento atômico na mesma transação, autoria apenas do contexto
-- transacional verificado e metadados sem o texto do motivo.
CREATE TRIGGER IF NOT EXISTS audit_employee_company_transfer_insert
AFTER INSERT ON employee_company_transfers
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action, outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.to_company_id, 'employee_company_transfer', NEW.id, 'company_transfer', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context WHERE installation_id = NEW.installation_id),
      json_object('employee_id', NEW.employee_id, 'from_company_id', NEW.from_company_id, 'to_company_id', NEW.to_company_id, 'from_position_id', NEW.from_position_id, 'to_position_id', NEW.to_position_id));
END;
