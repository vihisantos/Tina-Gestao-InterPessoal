-- Tina Platform — migration 040: requisição de contratação e
-- aprovação do proprietário (issue #31).
--
-- A partir de um reporte de incapacidade aberto e escalado
-- (migration 039), a Tina monta uma requisição de contratação com
-- candidato fictício brasileiro, currículo funcional fictício,
-- justificativa, competências propostas e modelo NVIDIA NIM
-- escolhido pelo perfil do cargo. A requisição nasce
-- `pending_owner`: até a aprovação explícita do proprietário,
-- nenhum funcionário, agente operacional, ferramenta ou custo é
-- criado. Só o proprietário decide, com exatamente três decisões:
-- aprovar (cria funcionário + perfil de modelo + currículo
-- persistido, em transação idempotente no backend), solicitar
-- ajustes ou não contratar (nenhum dos dois cria agente; o
-- reporte original fica preservado e aberto para nova proposta).
-- Erro transitório nunca fundamenta contratação: a requisição só
-- nasce de reporte escalado, imposto por trigger.
--
-- Migration aditiva: cria tabelas, índices e triggers; nenhum dado
-- existente é alterado. `installation_id` é snapshot de escopo sem
-- FK, no padrão das migrations 031/039; a validação é feita por
-- trigger contra a cadeia real do reporte e do cargo.

CREATE TABLE IF NOT EXISTS hiring_requests (
    id TEXT PRIMARY KEY NOT NULL,
    installation_id TEXT NOT NULL,
    company_id TEXT NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    department_id TEXT NOT NULL REFERENCES departments(id) ON DELETE RESTRICT,
    position_id TEXT NOT NULL REFERENCES positions(id) ON DELETE RESTRICT,
    supervisor_id TEXT REFERENCES employees(id) ON DELETE RESTRICT,
    originating_report_id TEXT NOT NULL
        REFERENCES agent_capacity_reports(id) ON DELETE RESTRICT,
    originating_task_id TEXT NOT NULL CHECK (
        length(trim(originating_task_id)) > 0
        AND length(originating_task_id) <= 128
    ),
    candidate_name TEXT NOT NULL CHECK (
        length(trim(candidate_name)) > 0 AND length(candidate_name) <= 120
    ),
    candidate_cv_json TEXT NOT NULL CHECK (
        json_valid(candidate_cv_json)
        AND json_type(candidate_cv_json) = 'object'
        AND length(candidate_cv_json) <= 16384
    ),
    business_justification TEXT NOT NULL CHECK (
        length(trim(business_justification)) > 0
        AND length(business_justification) <= 4000
    ),
    proposed_competencies_json TEXT NOT NULL CHECK (
        json_valid(proposed_competencies_json)
        AND json_type(proposed_competencies_json) = 'array'
        AND length(proposed_competencies_json) <= 8192
    ),
    proposed_model_id TEXT NOT NULL CHECK (
        length(trim(proposed_model_id)) > 0
        AND proposed_model_id = trim(proposed_model_id)
    ),
    model_justification TEXT NOT NULL CHECK (
        length(trim(model_justification)) > 0
        AND length(model_justification) <= 8000
    ),
    proposed_permissions_json TEXT NOT NULL CHECK (
        json_valid(proposed_permissions_json)
        AND json_type(proposed_permissions_json) = 'array'
        AND length(proposed_permissions_json) <= 8192
    ),
    status TEXT NOT NULL CHECK (status IN (
        'pending_owner', 'hired', 'rejected', 'adjustments_requested'
    )),
    idempotency_key TEXT NOT NULL UNIQUE CHECK (
        length(trim(idempotency_key)) > 0 AND length(idempotency_key) <= 200
    ),
    owner_decision_at TEXT,
    decision_note TEXT CHECK (
        decision_note IS NULL
        OR (length(trim(decision_note)) > 0 AND length(decision_note) <= 1000)
    ),
    hired_employee_id TEXT REFERENCES employees(id) ON DELETE RESTRICT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    -- Ciclo de decisão consistente: pendente não tem decisão nem
    -- funcionário; contratado tem funcionário e instante; recusado
    -- ou ajustes têm instante e nunca funcionário.
    CHECK (
        (status = 'pending_owner'
            AND owner_decision_at IS NULL
            AND decision_note IS NULL
            AND hired_employee_id IS NULL)
        OR (status = 'hired'
            AND owner_decision_at IS NOT NULL
            AND hired_employee_id IS NOT NULL)
        OR (status IN ('rejected', 'adjustments_requested')
            AND owner_decision_at IS NOT NULL
            AND hired_employee_id IS NULL)
    )
);

-- No máximo uma requisição pendente por reporte: a proposta
-- aguardando o proprietário não duplica.
CREATE UNIQUE INDEX IF NOT EXISTS idx_hiring_requests_one_pending_per_report
    ON hiring_requests(originating_report_id)
    WHERE status = 'pending_owner';

CREATE INDEX IF NOT EXISTS idx_hiring_requests_scope
    ON hiring_requests(installation_id, company_id, status, created_at);

CREATE INDEX IF NOT EXISTS idx_hiring_requests_report
    ON hiring_requests(originating_report_id, created_at);

-- Currículo fictício aprovado, persistido como parte do perfil do
-- funcionário contratado, na mesma transação da contratação.
CREATE TABLE IF NOT EXISTS employee_hiring_profiles (
    employee_id TEXT PRIMARY KEY NOT NULL
        REFERENCES employees(id) ON DELETE RESTRICT,
    hiring_request_id TEXT NOT NULL UNIQUE
        REFERENCES hiring_requests(id) ON DELETE RESTRICT,
    installation_id TEXT NOT NULL,
    company_id TEXT NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    candidate_name TEXT NOT NULL CHECK (length(trim(candidate_name)) > 0),
    candidate_cv_json TEXT NOT NULL CHECK (
        json_valid(candidate_cv_json)
        AND json_type(candidate_cv_json) = 'object'
        AND length(candidate_cv_json) <= 16384
    ),
    approved_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TRIGGER IF NOT EXISTS hiring_requests_no_replace
BEFORE INSERT ON hiring_requests
WHEN NEW.id IS NULL
  OR EXISTS (SELECT 1 FROM hiring_requests WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'hiring request identity conflict');
END;

-- Nascimento: só `pending_owner`, a partir de reporte aberto e
-- escalado da mesma instalação/empresa, com cargo/departamento/
-- empresa formando a cadeia real e supervisor (quando houver)
-- ativo, da mesma empresa. Reporte transitório não fundamenta
-- contratação também por esta trava.
CREATE TRIGGER IF NOT EXISTS hiring_requests_guard_insert
BEFORE INSERT ON hiring_requests
WHEN NEW.status <> 'pending_owner'
  OR NEW.owner_decision_at IS NOT NULL
  OR NEW.decision_note IS NOT NULL
  OR NEW.hired_employee_id IS NOT NULL
  OR NOT EXISTS (
        SELECT 1
        FROM agent_capacity_reports r
        JOIN positions p ON p.id = NEW.position_id
        JOIN departments d ON d.id = p.department_id
        JOIN companies c ON c.id = d.company_id
        WHERE r.id = NEW.originating_report_id
          AND r.installation_id = NEW.installation_id
          AND r.company_id = NEW.company_id
          AND r.state = 'open'
          AND r.handling = 'escalated_to_supervisor'
          AND r.task_id = NEW.originating_task_id
          AND p.department_id = NEW.department_id
          AND d.company_id = NEW.company_id
          AND c.installation_id = NEW.installation_id
          AND p.status = 'active' AND d.status = 'active'
          AND c.status = 'active'
     )
  OR (NEW.supervisor_id IS NOT NULL AND NOT EXISTS (
        SELECT 1
        FROM employees s
        JOIN positions sp ON sp.id = s.position_id
        JOIN departments sd ON sd.id = sp.department_id
        WHERE s.id = NEW.supervisor_id
          AND s.status = 'active'
          AND sd.company_id = NEW.company_id
     ))
BEGIN
    SELECT RAISE(ABORT, 'hiring request scope mismatch');
END;

-- Decisão: UPDATE só realiza `pending_owner` → decisão final, sem
-- alterar escopo, currículo, justificativas, modelo ou o vínculo
-- com o reporte. O nome do candidato só pode ser editado pelo
-- proprietário no ato da aprovação (mesma transação), nunca em
-- rejeição ou ajustes, e o instante da decisão é um datetime
-- canônico. A transição para `hired` revalida no banco o
-- fundamento e o contexto no ato da decisão: reporte de origem
-- ainda aberto e escalado no mesmo escopo, cargo/departamento/
-- empresa ativos na cadeia da requisição, supervisor (quando
-- houver) ativo na mesma empresa e funcionário contratado ativo,
-- do cargo, do supervisor, com o nome final da requisição e com
-- o modelo proposto nela — SQL cru não contrata funcionário de
-- outra empresa, com modelo divergente nem sobre fundamento já
-- resolvido.
CREATE TRIGGER IF NOT EXISTS hiring_requests_guard_update
BEFORE UPDATE ON hiring_requests
WHEN NEW.id IS NOT OLD.id
  OR NEW.installation_id IS NOT OLD.installation_id
  OR NEW.company_id IS NOT OLD.company_id
  OR NEW.department_id IS NOT OLD.department_id
  OR NEW.position_id IS NOT OLD.position_id
  OR NEW.supervisor_id IS NOT OLD.supervisor_id
  OR NEW.originating_report_id IS NOT OLD.originating_report_id
  OR NEW.originating_task_id IS NOT OLD.originating_task_id
  OR NEW.candidate_cv_json IS NOT OLD.candidate_cv_json
  OR NEW.business_justification IS NOT OLD.business_justification
  OR NEW.proposed_competencies_json IS NOT OLD.proposed_competencies_json
  OR NEW.proposed_model_id IS NOT OLD.proposed_model_id
  OR NEW.model_justification IS NOT OLD.model_justification
  OR NEW.proposed_permissions_json IS NOT OLD.proposed_permissions_json
  OR NEW.idempotency_key IS NOT OLD.idempotency_key
  OR NEW.created_at IS NOT OLD.created_at
  OR (NEW.status <> 'hired'
      AND NEW.candidate_name IS NOT OLD.candidate_name)
  OR NEW.owner_decision_at IS NULL
  OR strftime('%Y-%m-%d %H:%M:%S', NEW.owner_decision_at)
        IS NOT NEW.owner_decision_at
  OR NOT (
        OLD.status = 'pending_owner'
        AND NEW.status IN ('hired', 'rejected', 'adjustments_requested')
     )
  OR (NEW.status = 'hired' AND NOT EXISTS (
        SELECT 1
        FROM agent_capacity_reports r
        JOIN positions p ON p.id = NEW.position_id
        JOIN departments d ON d.id = p.department_id
        JOIN companies c ON c.id = d.company_id
        JOIN employees e ON e.id = NEW.hired_employee_id
        WHERE r.id = NEW.originating_report_id
          AND r.installation_id = NEW.installation_id
          AND r.company_id = NEW.company_id
          AND r.state = 'open'
          AND r.handling = 'escalated_to_supervisor'
          AND r.task_id = NEW.originating_task_id
          AND p.department_id = NEW.department_id
          AND d.company_id = NEW.company_id
          AND c.installation_id = NEW.installation_id
          AND p.status = 'active' AND d.status = 'active'
          AND c.status = 'active'
          AND e.position_id = NEW.position_id
          AND e.status = 'active'
          AND e.name = NEW.candidate_name
          AND e.supervisor_id IS NEW.supervisor_id
          AND e.model_config = NEW.proposed_model_id
     ))
  OR (NEW.status = 'hired' AND NEW.supervisor_id IS NOT NULL
      AND NOT EXISTS (
        SELECT 1
        FROM employees s
        JOIN positions sp ON sp.id = s.position_id
        JOIN departments sd ON sd.id = sp.department_id
        JOIN companies sc ON sc.id = sd.company_id
        WHERE s.id = NEW.supervisor_id
          AND s.status = 'active'
          AND sd.company_id = NEW.company_id
          AND sc.installation_id = NEW.installation_id
          AND sp.status = 'active' AND sd.status = 'active'
          AND sc.status = 'active'
     ))
BEGIN
    SELECT RAISE(ABORT, 'invalid hiring request transition');
END;

CREATE TRIGGER IF NOT EXISTS hiring_requests_reject_delete
BEFORE DELETE ON hiring_requests
BEGIN
    SELECT RAISE(ABORT, 'hiring_requests is append-only: DELETE rejected');
END;

CREATE TRIGGER IF NOT EXISTS employee_hiring_profiles_no_replace
BEFORE INSERT ON employee_hiring_profiles
WHEN EXISTS (
    SELECT 1 FROM employee_hiring_profiles WHERE employee_id = NEW.employee_id
)
BEGIN
    SELECT RAISE(ABORT, 'hiring profile identity conflict');
END;

-- Vínculo do currículo persistido: só nasce de requisição já
-- `hired`, para exatamente o funcionário contratado dela, com
-- instalação/empresa coincidentes, nome final da requisição e do
-- funcionário e o currículo aprovado nela (só o nome pode
-- refletir a edição do proprietário na aprovação). SQL cru não
-- anexa currículo a requisição pendente, a funcionário qualquer,
-- a empresa divergente nem com conteúdo diverso do aprovado.
CREATE TRIGGER IF NOT EXISTS employee_hiring_profiles_guard_insert
BEFORE INSERT ON employee_hiring_profiles
WHEN NOT EXISTS (
    SELECT 1
    FROM hiring_requests h
    JOIN employees e ON e.id = h.hired_employee_id
    WHERE h.id = NEW.hiring_request_id
      AND h.status = 'hired'
      AND h.hired_employee_id = NEW.employee_id
      AND h.installation_id = NEW.installation_id
      AND h.company_id = NEW.company_id
      AND h.candidate_name = NEW.candidate_name
      AND e.position_id = h.position_id
      AND e.name = NEW.candidate_name
      AND json_extract(NEW.candidate_cv_json, '$.fictitious') = 1
      AND json_extract(NEW.candidate_cv_json, '$.name')
          = NEW.candidate_name
      AND json_remove(NEW.candidate_cv_json, '$.name')
          = json_remove(h.candidate_cv_json, '$.name')
)
BEGIN
    SELECT RAISE(ABORT, 'hiring profile scope mismatch');
END;

CREATE TRIGGER IF NOT EXISTS employee_hiring_profiles_reject_update
BEFORE UPDATE ON employee_hiring_profiles
BEGIN
    SELECT RAISE(ABORT, 'employee_hiring_profiles is append-only: UPDATE rejected');
END;

CREATE TRIGGER IF NOT EXISTS employee_hiring_profiles_reject_delete
BEFORE DELETE ON employee_hiring_profiles
BEGIN
    SELECT RAISE(ABORT, 'employee_hiring_profiles is append-only: DELETE rejected');
END;

-- Trilha organizacional: proposta e decisão geram eventos na mesma
-- transação, sem copiar currículo nem justificativas.
CREATE TRIGGER IF NOT EXISTS audit_hiring_requests_insert
AFTER INSERT ON hiring_requests
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'hiring_request', NEW.id, 'hiring_request_created', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'report_id', NEW.originating_report_id,
        'task_id', NEW.originating_task_id,
        'position_id', NEW.position_id,
        'supervisor_id', NEW.supervisor_id,
        'proposed_model_id', NEW.proposed_model_id
      ));
END;

CREATE TRIGGER IF NOT EXISTS audit_hiring_requests_decided
AFTER UPDATE OF status ON hiring_requests
WHEN OLD.status = 'pending_owner' AND NEW.status <> OLD.status
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'hiring_request', NEW.id,
      CASE NEW.status
        WHEN 'hired' THEN 'hiring_approved'
        WHEN 'rejected' THEN 'hiring_rejected'
        ELSE 'hiring_adjustments_requested'
      END,
      'success',
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'report_id', NEW.originating_report_id,
        'task_id', NEW.originating_task_id,
        'hired_employee_id', NEW.hired_employee_id
      ));
END;
