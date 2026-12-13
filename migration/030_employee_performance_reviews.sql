-- Desempenho e avaliações profissionais com evidências (issue #60).
--
-- Cada avaliação é um registro versionado sobre a matrícula permanente do
-- funcionário (`employees.id`, migration 024): mudar de cargo ou de
-- departamento não apaga nem fragmenta o histórico. Nenhuma avaliação é
-- concluída sem lastro: a conclusão exige ao menos uma evidência
-- referenciada e ao menos um critério estruturado, e o resultado
-- (`outcome`) distingue sucesso, falha, retrabalho e recusa legítima.
--
-- Avaliação concluída é imutável. Correções acontecem por supersessão: uma
-- nova avaliação referencia a anterior (`supersedes_id`), com justificativa,
-- e a anterior passa a `superseded` sem perder o conteúdo. Não há edição
-- silenciosa de avaliação passada: UPDATE/DELETE/REPLACE sobre registros
-- concluídos são barrados por triggers, no padrão da migration 024.
--
-- As evidências são referências (`evidence_kind` + `evidence_ref`) para
-- registros de outras fontes (tarefas/delegações, eventos, prontuário),
-- sem duplicar a fonte de verdade. O prontuário (migration 028) ainda está
-- em integração; quando ele entrar na main, `evidence_kind =
-- 'prontuario_record'` passa a referenciar seus registros por ID, sem
-- mudança de schema aqui.
--
-- Migration aditiva e idempotente: apenas cria tabelas, índices e triggers
-- novos (`IF NOT EXISTS`). Nenhum dado existente é alterado.

-- AVALIAÇÕES -----------------------------------------------------------------
CREATE TABLE IF NOT EXISTS performance_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    installation_id TEXT NOT NULL REFERENCES installations(id),
    company_id TEXT NOT NULL REFERENCES companies(id),
    employee_id TEXT NOT NULL REFERENCES employees(id),
    period_start TEXT NOT NULL,
    period_end TEXT NOT NULL CHECK (period_end >= period_start),
    reviewer_type TEXT NOT NULL CHECK (reviewer_type IN ('owner', 'tina_central', 'supervisor')),
    reviewer_id TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('success', 'failure', 'rework', 'legitimate_refusal', 'mixed')),
    summary TEXT NOT NULL CHECK (length(trim(summary)) > 0),
    status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'completed', 'superseded')),
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    supersedes_id TEXT REFERENCES performance_reviews(id),
    supersession_reason TEXT,
    owner_reviewer_id TEXT,
    owner_reviewed_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    completed_at TEXT,
    CHECK (status = 'draft' OR completed_at IS NOT NULL),
    CHECK (status <> 'completed' OR (owner_reviewer_id IS NOT NULL AND owner_reviewed_at IS NOT NULL)),
    CHECK (supersedes_id IS NULL OR (supersession_reason IS NOT NULL AND length(trim(supersession_reason)) > 0))
);

CREATE INDEX IF NOT EXISTS idx_performance_reviews_employee
    ON performance_reviews (installation_id, employee_id, period_start, created_at);
CREATE INDEX IF NOT EXISTS idx_performance_reviews_company
    ON performance_reviews (installation_id, company_id, status);
CREATE INDEX IF NOT EXISTS idx_performance_reviews_supersedes
    ON performance_reviews (supersedes_id);

-- CRITÉRIOS ESTRUTURADOS ------------------------------------------------------
-- Veredito por critério, sempre justificado. Não há "nota" numérica solta:
-- métricas derivam da contagem de resultados e vereditos lastreados em
-- evidências, nunca de valores inventados.
CREATE TABLE IF NOT EXISTS performance_review_criteria (
    id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES performance_reviews(id),
    criterion_key TEXT NOT NULL CHECK (length(trim(criterion_key)) > 0),
    verdict TEXT NOT NULL CHECK (verdict IN ('met', 'partially_met', 'not_met', 'not_applicable')),
    justification TEXT NOT NULL CHECK (length(trim(justification)) > 0),
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (review_id, criterion_key)
);

CREATE INDEX IF NOT EXISTS idx_performance_review_criteria_review
    ON performance_review_criteria (review_id);

-- EVIDÊNCIAS REFERENCIADAS ----------------------------------------------------
CREATE TABLE IF NOT EXISTS performance_review_evidence (
    id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES performance_reviews(id),
    evidence_kind TEXT NOT NULL CHECK (evidence_kind IN ('task', 'delegation', 'event', 'prontuario_record', 'chat', 'other')),
    evidence_ref TEXT NOT NULL CHECK (length(trim(evidence_ref)) > 0),
    description TEXT NOT NULL CHECK (length(trim(description)) > 0),
    occurred_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_performance_review_evidence_review
    ON performance_review_evidence (review_id, created_at);

-- ESCOPO: a avaliação só existe para funcionário da empresa/instalação ------
CREATE TRIGGER IF NOT EXISTS performance_reviews_scope_guard
BEFORE INSERT ON performance_reviews
WHEN NOT EXISTS (
    SELECT 1
    FROM employees e
    JOIN positions p ON p.id = e.position_id
    JOIN departments d ON d.id = p.department_id
    JOIN companies c ON c.id = d.company_id
    WHERE e.id = NEW.employee_id
      AND c.id = NEW.company_id
      AND c.installation_id = NEW.installation_id
)
BEGIN
    SELECT RAISE(ABORT, 'performance review employee outside company/installation scope');
END;

-- SUPERSESSÃO: só sobre avaliação do mesmo funcionário, já concluída --------
CREATE TRIGGER IF NOT EXISTS performance_reviews_supersession_guard
BEFORE INSERT ON performance_reviews
WHEN NEW.supersedes_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id = NEW.supersedes_id
      AND employee_id = NEW.employee_id
      AND status = 'completed'
 )
BEGIN
    SELECT RAISE(ABORT, 'superseded review must be a completed review of the same employee');
END;

-- CONCLUSÃO EXIGE LASTRO: evidência + critério + revisão do proprietário ----
CREATE TRIGGER IF NOT EXISTS performance_reviews_completion_guard
BEFORE UPDATE OF status ON performance_reviews
WHEN NEW.status = 'completed'
 AND OLD.status = 'draft'
 AND (
    NOT EXISTS (SELECT 1 FROM performance_review_evidence WHERE review_id = NEW.id)
    OR NOT EXISTS (SELECT 1 FROM performance_review_criteria WHERE review_id = NEW.id)
 )
BEGIN
    SELECT RAISE(ABORT, 'performance review cannot be completed without evidence and criteria');
END;

-- IMUTABILIDADE: concluída/supersedida não muda, exceto completed->superseded
-- com todo o restante idêntico (transição da supersessão).
CREATE TRIGGER IF NOT EXISTS performance_reviews_immutable_update
BEFORE UPDATE ON performance_reviews
WHEN OLD.status IN ('completed', 'superseded')
 AND NOT (
    OLD.status = 'completed'
    AND NEW.status = 'superseded'
    AND NEW.id IS OLD.id
    AND NEW.installation_id IS OLD.installation_id
    AND NEW.company_id IS OLD.company_id
    AND NEW.employee_id IS OLD.employee_id
    AND NEW.period_start IS OLD.period_start
    AND NEW.period_end IS OLD.period_end
    AND NEW.reviewer_type IS OLD.reviewer_type
    AND NEW.reviewer_id IS OLD.reviewer_id
    AND NEW.outcome IS OLD.outcome
    AND NEW.summary IS OLD.summary
    AND NEW.version IS OLD.version
    AND NEW.supersedes_id IS OLD.supersedes_id
    AND NEW.supersession_reason IS OLD.supersession_reason
    AND NEW.owner_reviewer_id IS OLD.owner_reviewer_id
    AND NEW.owner_reviewed_at IS OLD.owner_reviewed_at
    AND NEW.created_at IS OLD.created_at
    AND NEW.completed_at IS OLD.completed_at
 )
BEGIN
    SELECT RAISE(ABORT, 'completed performance review is immutable; supersede it instead');
END;

CREATE TRIGGER IF NOT EXISTS performance_reviews_no_delete_completed
BEFORE DELETE ON performance_reviews
WHEN OLD.status IN ('completed', 'superseded')
BEGIN
    SELECT RAISE(ABORT, 'completed performance review cannot be deleted');
END;

-- Fecha a troca silenciosa via INSERT OR REPLACE sobre a chave primária.
CREATE TRIGGER IF NOT EXISTS performance_reviews_no_replace
BEFORE INSERT ON performance_reviews
WHEN EXISTS (SELECT 1 FROM performance_reviews WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'performance review identity conflict');
END;

-- Critérios e evidências de avaliação concluída/supersedida são imutáveis.
CREATE TRIGGER IF NOT EXISTS performance_review_criteria_immutable_insert
BEFORE INSERT ON performance_review_criteria
WHEN EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id = NEW.review_id AND status IN ('completed', 'superseded')
)
BEGIN
    SELECT RAISE(ABORT, 'criteria of a completed performance review are immutable');
END;

CREATE TRIGGER IF NOT EXISTS performance_review_criteria_immutable_update
BEFORE UPDATE ON performance_review_criteria
WHEN EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id = OLD.review_id AND status IN ('completed', 'superseded')
)
BEGIN
    SELECT RAISE(ABORT, 'criteria of a completed performance review are immutable');
END;

CREATE TRIGGER IF NOT EXISTS performance_review_criteria_immutable_delete
BEFORE DELETE ON performance_review_criteria
WHEN EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id = OLD.review_id AND status IN ('completed', 'superseded')
)
BEGIN
    SELECT RAISE(ABORT, 'criteria of a completed performance review are immutable');
END;

CREATE TRIGGER IF NOT EXISTS performance_review_evidence_immutable_insert
BEFORE INSERT ON performance_review_evidence
WHEN EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id = NEW.review_id AND status IN ('completed', 'superseded')
)
BEGIN
    SELECT RAISE(ABORT, 'evidence of a completed performance review is immutable');
END;

CREATE TRIGGER IF NOT EXISTS performance_review_evidence_immutable_update
BEFORE UPDATE ON performance_review_evidence
WHEN EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id = OLD.review_id AND status IN ('completed', 'superseded')
)
BEGIN
    SELECT RAISE(ABORT, 'evidence of a completed performance review is immutable');
END;

CREATE TRIGGER IF NOT EXISTS performance_review_evidence_immutable_delete
BEFORE DELETE ON performance_review_evidence
WHEN EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id = OLD.review_id AND status IN ('completed', 'superseded')
)
BEGIN
    SELECT RAISE(ABORT, 'evidence of a completed performance review is immutable');
END;

-- TRILHA DE AUDITORIA ORGANIZACIONAL (009/011/012) ---------------------------
CREATE TRIGGER IF NOT EXISTS audit_performance_reviews_insert
AFTER INSERT ON performance_reviews
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action, outcome)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
            'performance_review', NEW.id, 'created', 'success');
END;

CREATE TRIGGER IF NOT EXISTS audit_performance_reviews_completed
AFTER UPDATE OF status ON performance_reviews
WHEN OLD.status = 'draft' AND NEW.status = 'completed'
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action, outcome)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
            'performance_review', NEW.id, 'completed', 'success');
END;

CREATE TRIGGER IF NOT EXISTS audit_performance_reviews_superseded
AFTER UPDATE OF status ON performance_reviews
WHEN OLD.status = 'completed' AND NEW.status = 'superseded'
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action, outcome)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
            'performance_review', NEW.id, 'superseded', 'success');
END;
