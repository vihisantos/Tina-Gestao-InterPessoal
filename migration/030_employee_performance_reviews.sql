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
-- Invariantes fechados no banco (não só no repositório):
-- - avaliação só nasce como rascunho (`draft`); INSERT direto como
--   `completed`/`superseded` é barrado, porque evidência e critério não
--   podem existir antes da avaliação;
-- - escopo (instalação, empresa, funcionário), identidade, cadeia de
--   supersessão e versão são imutáveis após a criação, e a conclusão
--   revalida o escopo do funcionário;
-- - critérios e evidências nunca entram nem saem de avaliação
--   concluída/supersedida (os triggers olham `OLD` e `NEW`, e `review_id`
--   não muda);
-- - cada avaliação tem no máximo um sucessor concluído, e a conclusão do
--   sucessor supersede a anterior na mesma operação (vigente único por
--   cadeia); `completed -> superseded` sem sucessor concluído é barrado;
-- - revisão do proprietário exige identidade não vazia, e a versão é
--   derivada da cadeia (1 na original, anterior + 1 nas supersessões).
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
    reviewer_id TEXT NOT NULL CHECK (length(trim(reviewer_id, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND reviewer_id = trim(reviewer_id, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))),
    outcome TEXT NOT NULL CHECK (outcome IN ('success', 'failure', 'rework', 'legitimate_refusal', 'mixed')),
    summary TEXT NOT NULL CHECK (length(trim(summary, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND summary = trim(summary, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))),
    status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'completed', 'superseded')),
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    supersedes_id TEXT REFERENCES performance_reviews(id),
    supersession_reason TEXT,
    owner_reviewer_id TEXT,
    owner_reviewed_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    completed_at TEXT,
    -- Rascunho ainda não tem conclusão nem revisão do proprietário.
    CHECK (status <> 'draft' OR (completed_at IS NULL AND owner_reviewer_id IS NULL AND owner_reviewed_at IS NULL)),
    -- Concluída/supersedida só existe com conclusão e revisão do
    -- proprietário registradas e não vazias.
    CHECK (status = 'draft' OR (completed_at IS NOT NULL AND length(trim(completed_at, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND completed_at = trim(completed_at, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)))),
    CHECK (status = 'draft' OR (
        owner_reviewer_id IS NOT NULL AND length(trim(owner_reviewer_id, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND owner_reviewer_id = trim(owner_reviewer_id, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
        AND owner_reviewed_at IS NOT NULL AND length(trim(owner_reviewed_at, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND owner_reviewed_at = trim(owner_reviewed_at, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
    )),
    CHECK (supersedes_id IS NULL OR (supersession_reason IS NOT NULL AND length(trim(supersession_reason, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND supersession_reason = trim(supersession_reason, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))))
);

CREATE INDEX IF NOT EXISTS idx_performance_reviews_employee
    ON performance_reviews (installation_id, employee_id, period_start, created_at);
CREATE INDEX IF NOT EXISTS idx_performance_reviews_company
    ON performance_reviews (installation_id, company_id, status);
CREATE INDEX IF NOT EXISTS idx_performance_reviews_supersedes
    ON performance_reviews (supersedes_id);
-- Sucessor concluído único por avaliação supersedida.
CREATE UNIQUE INDEX IF NOT EXISTS idx_performance_reviews_unique_successor
    ON performance_reviews (supersedes_id)
    WHERE status = 'completed' AND supersedes_id IS NOT NULL;

-- CRITÉRIOS ESTRUTURADOS ------------------------------------------------------
-- Veredito por critério, sempre justificado. Não há "nota" numérica solta:
-- métricas derivam da contagem de resultados e vereditos lastreados em
-- evidências, nunca de valores inventados.
CREATE TABLE IF NOT EXISTS performance_review_criteria (
    id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES performance_reviews(id),
    criterion_key TEXT NOT NULL CHECK (length(trim(criterion_key, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND criterion_key = trim(criterion_key, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))),
    verdict TEXT NOT NULL CHECK (verdict IN ('met', 'partially_met', 'not_met', 'not_applicable')),
    justification TEXT NOT NULL CHECK (length(trim(justification, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND justification = trim(justification, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))),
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
    evidence_ref TEXT NOT NULL CHECK (length(trim(evidence_ref, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND evidence_ref = trim(evidence_ref, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))),
    description TEXT NOT NULL CHECK (length(trim(description, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0 AND description = trim(description, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))),
    occurred_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_performance_review_evidence_review
    ON performance_review_evidence (review_id, created_at);

-- NASCIMENTO: avaliação só nasce como rascunho --------------------------------
-- Evidência e critério não podem existir antes da avaliação, então nenhuma
-- avaliação pode nascer concluída ou supersedida: a conclusão é sempre a
-- transição draft -> completed, guardada abaixo.
CREATE TRIGGER IF NOT EXISTS performance_reviews_insert_draft_only
BEFORE INSERT ON performance_reviews
WHEN NEW.status <> 'draft'
BEGIN
    SELECT RAISE(ABORT, 'performance review must be created as draft');
END;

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

-- ESCOPO IMUTÁVEL: identidade, instalação, empresa, funcionário, cadeia de
-- supersessão e versão não mudam depois da criação (nem em rascunho).
CREATE TRIGGER IF NOT EXISTS performance_reviews_scope_immutable
BEFORE UPDATE ON performance_reviews
WHEN NEW.id IS NOT OLD.id
  OR NEW.installation_id IS NOT OLD.installation_id
  OR NEW.company_id IS NOT OLD.company_id
  OR NEW.employee_id IS NOT OLD.employee_id
  OR NEW.supersedes_id IS NOT OLD.supersedes_id
  OR NEW.version IS NOT OLD.version
BEGIN
    SELECT RAISE(ABORT, 'performance review scope is immutable after creation');
END;

-- SUPERSESSÃO: só sobre avaliação concluída do mesmo funcionário, na mesma
-- instalação e empresa.
CREATE TRIGGER IF NOT EXISTS performance_reviews_supersession_guard
BEFORE INSERT ON performance_reviews
WHEN NEW.supersedes_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id = NEW.supersedes_id
      AND employee_id = NEW.employee_id
      AND installation_id = NEW.installation_id
      AND company_id = NEW.company_id
      AND status = 'completed'
 )
BEGIN
    SELECT RAISE(ABORT, 'superseded review must be a completed review of the same employee');
END;

-- VERSÃO DERIVADA DA CADEIA: 1 na avaliação original, anterior + 1 na
-- supersessão. Versão arbitrária via SQL é barrada.
CREATE TRIGGER IF NOT EXISTS performance_reviews_version_guard
BEFORE INSERT ON performance_reviews
WHEN (NEW.supersedes_id IS NULL AND NEW.version <> 1)
  OR (NEW.supersedes_id IS NOT NULL AND NEW.version <> COALESCE(
        (SELECT version + 1 FROM performance_reviews WHERE id = NEW.supersedes_id), -1))
BEGIN
    SELECT RAISE(ABORT, 'performance review version must follow the supersession chain');
END;

-- CONCLUSÃO EXIGE LASTRO: evidência + critério + revisão do proprietário ----
-- A conclusão também revalida o escopo (o funcionário precisa continuar na
-- empresa/instalação da avaliação) e, em supersessão, exige a anterior
-- ainda vigente e nenhum outro sucessor já concluído.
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

CREATE TRIGGER IF NOT EXISTS performance_reviews_completion_scope_guard
BEFORE UPDATE OF status ON performance_reviews
WHEN NEW.status = 'completed'
 AND OLD.status = 'draft'
 AND NOT EXISTS (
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

CREATE TRIGGER IF NOT EXISTS performance_reviews_completion_supersession_guard
BEFORE UPDATE OF status ON performance_reviews
WHEN NEW.status = 'completed'
 AND OLD.status = 'draft'
 AND NEW.supersedes_id IS NOT NULL
 AND (
    NOT EXISTS (
        SELECT 1 FROM performance_reviews
        WHERE id = NEW.supersedes_id
          AND employee_id = NEW.employee_id
          AND installation_id = NEW.installation_id
          AND company_id = NEW.company_id
          AND status = 'completed'
    )
    OR EXISTS (
        SELECT 1 FROM performance_reviews
        WHERE supersedes_id = NEW.supersedes_id
          AND status = 'completed'
          AND id <> NEW.id
    )
 )
BEGIN
    SELECT RAISE(ABORT, 'supersession predecessor is not the current completed review');
END;

-- TRANSIÇÕES VÁLIDAS: draft -> completed e completed -> superseded (esta
-- última só com sucessor concluído). Rascunho não vira superseded e
-- avaliação concluída não some das vigentes sem sucessor.
CREATE TRIGGER IF NOT EXISTS performance_reviews_transition_guard
BEFORE UPDATE OF status ON performance_reviews
WHEN OLD.status = 'draft' AND NEW.status = 'superseded'
BEGIN
    SELECT RAISE(ABORT, 'draft performance review cannot become superseded');
END;

CREATE TRIGGER IF NOT EXISTS performance_reviews_superseded_requires_successor
BEFORE UPDATE OF status ON performance_reviews
WHEN OLD.status = 'completed'
 AND NEW.status = 'superseded'
 AND NOT EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE supersedes_id = OLD.id AND status = 'completed'
 )
BEGIN
    SELECT RAISE(ABORT, 'performance review cannot be superseded without a completed successor');
END;

-- VIGENTE ÚNICO POR CADEIA: concluir o sucessor supersede a anterior na
-- mesma operação, qualquer que seja o caminho (repositório ou SQL direto).
CREATE TRIGGER IF NOT EXISTS performance_reviews_supersede_predecessor
AFTER UPDATE OF status ON performance_reviews
WHEN OLD.status = 'draft'
 AND NEW.status = 'completed'
 AND NEW.supersedes_id IS NOT NULL
BEGIN
    UPDATE performance_reviews
    SET status = 'superseded'
    WHERE id = NEW.supersedes_id AND status = 'completed';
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
-- Os triggers de UPDATE olham OLD e NEW: nada entra nem sai de avaliação
-- concluída, e `review_id` (e a identidade) não muda depois da criação.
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
WHEN NEW.id IS NOT OLD.id
  OR NEW.review_id IS NOT OLD.review_id
  OR EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id IN (OLD.review_id, NEW.review_id) AND status IN ('completed', 'superseded')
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

-- Fecha a troca silenciosa via INSERT OR REPLACE sobre a chave primária.
CREATE TRIGGER IF NOT EXISTS performance_review_criteria_no_replace
BEFORE INSERT ON performance_review_criteria
WHEN EXISTS (SELECT 1 FROM performance_review_criteria WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'performance review criterion identity conflict');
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
WHEN NEW.id IS NOT OLD.id
  OR NEW.review_id IS NOT OLD.review_id
  OR EXISTS (
    SELECT 1 FROM performance_reviews
    WHERE id IN (OLD.review_id, NEW.review_id) AND status IN ('completed', 'superseded')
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

-- Fecha a troca silenciosa via INSERT OR REPLACE sobre a chave primária.
CREATE TRIGGER IF NOT EXISTS performance_review_evidence_no_replace
BEFORE INSERT ON performance_review_evidence
WHEN EXISTS (SELECT 1 FROM performance_review_evidence WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'performance review evidence identity conflict');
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
