-- Memória profissional individual e aprendizado supervisionado dos
-- funcionários IA (issue #59). Numeração canônica 029 definida na
-- issue #87 (comentário 7259411829: 029 = PR #67).
--
-- Substitui o esboço da PR #67 (migration 020 antiga, nunca publicada
-- na main): a tabela de candidatos ganha escopo organizacional,
-- proveniência obrigatória, versionamento e trilha de auditoria.
--
-- Modelo de governança (memória explícita, auditável e revogável):
--
-- - **Nada de memória oculta:** toda entrada nasce como candidata
--   (`status = 'candidate'`) com proveniência obrigatória — tipo de
--   origem (`source_kind`), referência à origem (`source_ref`: sessão
--   de chat, tarefa, documento etc.) e autor do registro
--   (`created_by`). Sem origem, o banco rejeita a escrita.
-- - **Aprendizado supervisionado:** candidata não é memória vigente.
--   Só vira memória utilizável (`'approved'`) após revisão explícita
--   com revisor e instante registrados (`reviewed_by`/`reviewed_at`).
--   Candidatas rejeitadas (`'rejected'`) nunca são lidas como memória.
-- - **Versionamento:** corrigir uma memória aprovada é propor uma nova
--   candidata com `supersedes_id` apontando para a versão vigente do
--   mesmo funcionário; ao ser aprovada, a versão anterior passa a
--   `'superseded'` na mesma transação. O conteúdo original nunca é
--   editado.
-- - **Revogação registrada:** revogar (`'revoked'`) exige autor,
--   instante e motivo. A entrada sai da leitura corrente, mas o
--   histórico permanece integral e auditável — nada é apagado
--   silenciosamente.
-- - **Escopo estrito:** cada entrada pertence a um único funcionário
--   (matrícula permanente da migration 024 / issue #54), uma empresa e
--   uma instalação, resolvidos pela cadeia cargo → departamento →
--   empresa → instalação no momento do registro. Não existe
--   compartilhamento automático entre funcionários: dados privados de
--   um funcionário nunca são lidos no escopo de outro. Transferência
--   de departamento/cargo dentro da empresa preserva a memória,
--   porque o vínculo é com a matrícula, não com o cargo.
-- - **Auditoria:** criação, aprovação, rejeição, revogação e
--   substituição geram eventos em `organizational_audit_events`
--   (padrão das migrations 009/011/012), com autoria apenas do
--   contexto transacional verificado. O conteúdo da memória nunca é
--   copiado para os metadados de auditoria.
--
-- Imutabilidade (padrão da migration 024): conteúdo, categoria,
-- proveniência e escopo não mudam após o registro; transições de
-- estado são validadas por trigger; DELETE e INSERT OR REPLACE são
-- bloqueados. Migration aditiva e idempotente (`IF NOT EXISTS`):
-- apenas cria tabela, índices e triggers novos; nenhuma tabela
-- existente é recriada e nenhum dado é alterado. A tabela legada
-- `memories` (migration 001) não é tocada: ela pertence ao sistema
-- de memória antigo e sua eventual consolidação é decisão separada.

CREATE TABLE IF NOT EXISTS employee_memory_entries (
    id TEXT PRIMARY KEY NOT NULL,
    -- Matrícula permanente do funcionário dono da memória (migration 024).
    employee_id TEXT NOT NULL REFERENCES employees(id) ON DELETE RESTRICT,
    -- Escopo organizacional resolvido no registro (cadeia completa).
    installation_id TEXT NOT NULL REFERENCES installations(id) ON DELETE RESTRICT,
    company_id TEXT NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    category TEXT NOT NULL CHECK (category IN (
        'preference', -- preferência de trabalho
        'procedure',  -- procedimento/rotina aprendida
        'project',    -- conhecimento de projeto
        'client',     -- informação de cliente
        'skill',      -- habilidade/competência
        'context'     -- contexto profissional geral
    )),
    content TEXT NOT NULL CHECK (length(trim(content, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0),
    -- Proveniência obrigatória: de onde veio este aprendizado.
    source_kind TEXT NOT NULL CHECK (source_kind IN (
        'owner',    -- registro manual do proprietário
        'employee', -- proposto pelo próprio funcionário IA
        'chat',     -- extraído de conversa
        'task',     -- resultado de tarefa/delegação
        'system',   -- gerado pelo sistema
        'import'    -- importado de fonte externa registrada
    )),
    -- Referência verificável à origem (id de sessão, tarefa, documento…).
    source_ref TEXT NOT NULL CHECK (length(trim(source_ref, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0),
    -- Contexto adicional da origem (opcional, nunca substitui source_ref).
    source_context TEXT,
    status TEXT NOT NULL DEFAULT 'candidate' CHECK (status IN (
        'candidate',  -- aguardando revisão; NÃO é memória vigente
        'approved',   -- memória vigente, utilizável
        'rejected',   -- rejeitada na revisão; nunca utilizável
        'revoked',    -- aprovada e depois revogada, com motivo
        'superseded'  -- substituída por versão mais nova aprovada
    )),
    -- Versão anterior que esta entrada corrige (mesmo funcionário).
    supersedes_id TEXT REFERENCES employee_memory_entries(id) ON DELETE RESTRICT,
    -- Versão mais nova que substituiu esta entrada, quando houver.
    superseded_by TEXT REFERENCES employee_memory_entries(id) ON DELETE RESTRICT,
    -- Número da versão na cadeia (1 = registro original).
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    created_by TEXT NOT NULL CHECK (length(trim(created_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0),
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    -- Revisão (aprovação ou rejeição) exige revisor e instante.
    reviewed_by TEXT,
    reviewed_at TEXT,
    review_note TEXT,
    -- Revogação exige autor, instante e motivo.
    revoked_by TEXT,
    revoked_at TEXT,
    revocation_reason TEXT,
    -- Candidata nasce sem nenhuma decisão pré-preenchida (F4): revisão,
    -- revogação e substituição só existem após a transição de estado.
    CHECK (status <> 'candidate' OR (
        reviewed_by IS NULL AND reviewed_at IS NULL AND review_note IS NULL
        AND revoked_by IS NULL AND revoked_at IS NULL AND revocation_reason IS NULL
        AND superseded_by IS NULL
    )),
    -- Autoria de decisão nunca é vazia nem só whitespace Unicode (F3),
    -- espelhando `validate_actor` do repositório (trim Unicode do Rust,
    -- mesmo conjunto White_Space da migration 027) e sem preenchimento
    -- nas bordas, para o ator registrado ser exatamente o autenticado.
    CHECK (status = 'candidate' OR (
        length(trim(reviewed_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        AND reviewed_by = trim(reviewed_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
        AND length(trim(reviewed_at, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
    )),
    CHECK (status <> 'revoked' OR (
        length(trim(revoked_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        AND revoked_by = trim(revoked_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
        AND length(trim(revoked_at, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        AND length(trim(coalesce(revocation_reason, ''), char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
    )),
    -- Campos de revogação só existem na entrada revogada.
    CHECK (status = 'revoked' OR (
        revoked_by IS NULL AND revoked_at IS NULL AND revocation_reason IS NULL
    )),
    CHECK (status <> 'superseded' OR superseded_by IS NOT NULL),
    CHECK (superseded_by IS NULL OR status = 'superseded'),
    CHECK (superseded_by IS NULL OR superseded_by <> id)
);

CREATE INDEX IF NOT EXISTS idx_employee_memory_scope
    ON employee_memory_entries (installation_id, company_id, employee_id, status);

CREATE INDEX IF NOT EXISTS idx_employee_memory_employee
    ON employee_memory_entries (employee_id, status, created_at);

-- No máximo uma sucessora viva (candidata ou aprovada) por entrada:
-- a cadeia de versões é linear. Rejeitar/revogar libera o lugar para
-- uma nova proposta de correção.
CREATE UNIQUE INDEX IF NOT EXISTS idx_employee_memory_one_live_successor
    ON employee_memory_entries (supersedes_id)
    WHERE supersedes_id IS NOT NULL AND status IN ('candidate', 'approved');

-- Toda entrada nasce candidata: memória vigente exige revisão.
CREATE TRIGGER IF NOT EXISTS employee_memory_born_candidate
BEFORE INSERT ON employee_memory_entries
WHEN NEW.status <> 'candidate'
   OR NEW.reviewed_by IS NOT NULL OR NEW.reviewed_at IS NOT NULL
   OR NEW.review_note IS NOT NULL OR NEW.revoked_by IS NOT NULL
   OR NEW.revoked_at IS NOT NULL OR NEW.revocation_reason IS NOT NULL
   OR NEW.superseded_by IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'memory entries must start as candidates');
END;

-- Fecha a troca silenciosa via INSERT OR REPLACE / upsert: um id já
-- existente nunca é sobrescrito (padrão da migration 024).
CREATE TRIGGER IF NOT EXISTS employee_memory_no_replace
BEFORE INSERT ON employee_memory_entries
WHEN EXISTS (SELECT 1 FROM employee_memory_entries WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'employee memory identity conflict');
END;

-- Uma correção só pode substituir uma entrada do mesmo funcionário e
-- do mesmo escopo: impede vincular versões entre memórias (e, por
-- consequência, entre empresas/instalações) diferentes.
CREATE TRIGGER IF NOT EXISTS employee_memory_same_scope_successor
BEFORE INSERT ON employee_memory_entries
WHEN NEW.supersedes_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM employee_memory_entries
    WHERE id = NEW.supersedes_id
      AND employee_id = NEW.employee_id
      AND installation_id = NEW.installation_id
      AND company_id = NEW.company_id
      AND status = 'approved'
)
BEGIN
    SELECT RAISE(ABORT, 'invalid memory version scope');
END;

-- O escopo gravado precisa ser o da cadeia real do funcionário
-- (cargo → departamento → empresa → instalação): um INSERT direto com
-- funcionário de uma empresa e empresa/instalação de outra é rejeitado
-- no banco, não apenas filtrado nas leituras.
CREATE TRIGGER IF NOT EXISTS employee_memory_scope_chain
BEFORE INSERT ON employee_memory_entries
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
    SELECT RAISE(ABORT, 'memory scope does not match employee chain');
END;

-- A numeração da cadeia é imposta no banco: registro novo é versão 1 e
-- correção é exatamente a versão da antecessora + 1.
CREATE TRIGGER IF NOT EXISTS employee_memory_version_chain
BEFORE INSERT ON employee_memory_entries
WHEN (NEW.supersedes_id IS NULL AND NEW.version <> 1)
   OR (NEW.supersedes_id IS NOT NULL AND NOT EXISTS (
       SELECT 1 FROM employee_memory_entries
       WHERE id = NEW.supersedes_id AND version = NEW.version - 1
   ))
BEGIN
    SELECT RAISE(ABORT, 'invalid memory version number');
END;

-- Fecha o INSERT OR REPLACE com id novo colidindo na sucessora viva:
-- sem este guard, a resolução de conflito do REPLACE apagaria a
-- sucessora existente para gravar a nova. Com ele, a escrita aborta
-- antes de tocar qualquer linha.
CREATE TRIGGER IF NOT EXISTS employee_memory_no_replace_successor
BEFORE INSERT ON employee_memory_entries
WHEN NEW.supersedes_id IS NOT NULL AND EXISTS (
    SELECT 1 FROM employee_memory_entries
    WHERE supersedes_id = NEW.supersedes_id
      AND status IN ('candidate', 'approved')
      AND id <> NEW.id
)
BEGIN
    SELECT RAISE(ABORT, 'memory already has a live successor');
END;

-- Conteúdo, categoria, proveniência, escopo e vínculo de versão são
-- imutáveis: corrigir é propor uma nova versão, nunca editar.
CREATE TRIGGER IF NOT EXISTS employee_memory_immutable_fields
BEFORE UPDATE OF id, employee_id, installation_id, company_id, category,
    content, source_kind, source_ref, source_context, supersedes_id,
    version, created_by, created_at
ON employee_memory_entries
BEGIN
    SELECT RAISE(ABORT, 'employee memory entry is immutable');
END;

-- Transições de estado permitidas, com os campos exigidos de cada uma:
-- candidate → approved/rejected (com revisor), approved → revoked
-- (com autor e motivo), approved → superseded (com sucessora).
-- Estados finais (rejected, revoked, superseded) não mudam mais.
-- A supersessão é bidirecional e imposta no banco (F1/F2):
-- - aprovar uma correção exige que a antecessora já esteja
--   'superseded' apontando para ela (a substituição acontece antes,
--   na mesma transação) — nunca existem duas vigentes da mesma cadeia;
-- - marcar 'superseded' exige sucessora válida: mesma linhagem
--   (supersedes_id = antecessora), mesmo funcionário e escopo, ainda
--   candidata ou aprovada, nunca a própria entrada.
CREATE TRIGGER IF NOT EXISTS employee_memory_status_transitions
BEFORE UPDATE OF status ON employee_memory_entries
WHEN NOT (
    (OLD.status = 'candidate' AND NEW.status = 'approved'
        AND length(trim(coalesce(NEW.reviewed_by, ''), char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        AND NEW.reviewed_by = trim(NEW.reviewed_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
        AND length(trim(coalesce(NEW.reviewed_at, ''), char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        AND (NEW.supersedes_id IS NULL OR EXISTS (
            SELECT 1 FROM employee_memory_entries prev
            WHERE prev.id = NEW.supersedes_id
              AND prev.status = 'superseded'
              AND prev.superseded_by = NEW.id
        )))
    OR (OLD.status = 'candidate' AND NEW.status = 'rejected'
        AND length(trim(coalesce(NEW.reviewed_by, ''), char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        AND NEW.reviewed_by = trim(NEW.reviewed_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
        AND length(trim(coalesce(NEW.reviewed_at, ''), char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        -- Candidata já designada sucessora de uma antecessora substituída
        -- não pode ser rejeitada: a antecessora ficaria 'superseded'
        -- apontando para uma rejeitada e a cadeia morreria sem recuperação
        -- (R1). O caminho auditável é aprovar e, se for o caso, revogar.
        AND NOT EXISTS (
            SELECT 1 FROM employee_memory_entries prev
            WHERE prev.superseded_by = OLD.id
        ))
    OR (OLD.status = 'approved' AND NEW.status = 'revoked'
        AND length(trim(coalesce(NEW.revoked_by, ''), char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        AND NEW.revoked_by = trim(NEW.revoked_by, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))
        AND length(trim(coalesce(NEW.revoked_at, ''), char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0
        AND length(trim(coalesce(NEW.revocation_reason, ''), char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) > 0)
    OR (OLD.status = 'approved' AND NEW.status = 'superseded'
        AND NEW.superseded_by IS NOT NULL
        AND NEW.superseded_by <> OLD.id
        AND EXISTS (
            SELECT 1 FROM employee_memory_entries succ
            WHERE succ.id = NEW.superseded_by
              AND succ.supersedes_id = OLD.id
              AND succ.employee_id = OLD.employee_id
              AND succ.installation_id = OLD.installation_id
              AND succ.company_id = OLD.company_id
              AND succ.status IN ('candidate', 'approved')
        ))
)
BEGIN
    SELECT RAISE(ABORT, 'invalid memory status transition');
END;

-- Revisão, revogação e substituição são registradas uma única vez:
-- os campos de cada decisão não podem ser reescritos depois.
CREATE TRIGGER IF NOT EXISTS employee_memory_decision_once
BEFORE UPDATE OF reviewed_by, reviewed_at, review_note, revoked_by, revoked_at,
    revocation_reason, superseded_by
ON employee_memory_entries
WHEN (OLD.status <> 'candidate' AND NEW.review_note IS NOT OLD.review_note)
   OR (OLD.reviewed_by IS NOT NULL AND NEW.reviewed_by IS NOT OLD.reviewed_by)
   OR (OLD.reviewed_at IS NOT NULL AND NEW.reviewed_at IS NOT OLD.reviewed_at)
   OR (OLD.revoked_by IS NOT NULL AND NEW.revoked_by IS NOT OLD.revoked_by)
   OR (OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS NOT OLD.revoked_at)
   OR (OLD.revocation_reason IS NOT NULL
       AND NEW.revocation_reason IS NOT OLD.revocation_reason)
   OR (OLD.superseded_by IS NOT NULL AND NEW.superseded_by IS NOT OLD.superseded_by)
BEGIN
    SELECT RAISE(ABORT, 'memory decision is immutable');
END;

-- O histórico de memória nunca é apagado: revogar é o caminho.
CREATE TRIGGER IF NOT EXISTS employee_memory_no_delete
BEFORE DELETE ON employee_memory_entries
BEGIN
    SELECT RAISE(ABORT, 'revoke memory instead of deleting history');
END;

-- Auditoria organizacional (padrão 009/011/012): eventos atômicos na
-- mesma transação, autoria apenas do contexto transacional
-- verificado e metadados sem o conteúdo da memória.
CREATE TRIGGER IF NOT EXISTS audit_employee_memory_insert
AFTER INSERT ON employee_memory_entries
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action, outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id, 'employee_memory', NEW.id, 'memory_candidate_created', 'success',
      (SELECT 'owner' FROM organizational_audit_actor_context WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context WHERE installation_id = NEW.installation_id),
      json_object('employee_id', NEW.employee_id, 'category', NEW.category, 'source_kind', NEW.source_kind, 'status', NEW.status));
END;

CREATE TRIGGER IF NOT EXISTS audit_employee_memory_status
AFTER UPDATE OF status ON employee_memory_entries
WHEN NEW.status IS NOT OLD.status
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action, outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id, 'employee_memory', NEW.id,
      CASE NEW.status
        WHEN 'approved' THEN 'memory_approved'
        WHEN 'rejected' THEN 'memory_rejected'
        WHEN 'revoked' THEN 'memory_revoked'
        WHEN 'superseded' THEN 'memory_superseded'
        ELSE 'memory_updated'
      END,
      'success',
      (SELECT 'owner' FROM organizational_audit_actor_context WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context WHERE installation_id = NEW.installation_id),
      json_object('employee_id', NEW.employee_id, 'category', NEW.category, 'status', NEW.status));
END;
