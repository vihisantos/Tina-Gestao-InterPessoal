-- Currículo e prontuário profissional individual dos funcionários IA
-- (issue #57). Numeração canônica 028 definida na issue #87
-- (comentário 7259411829: 028 = PR #66).
--
-- O prontuário é vinculado à matrícula permanente do funcionário
-- (`employees.id`, identidade imutável da migration 024 / issue #54):
-- nome, cargo, departamento e estado são atributos mutáveis da mesma
-- matrícula, então transferências de departamento ou de cargo preservam
-- integralmente o prontuário. Desligamento é desativação, nunca exclusão
-- da identidade, e o histórico profissional permanece consultável.
--
-- Distinção evidência × declaração: todo registro nasce como declaração
-- (`evidence_status = 'claimed'`), isto é, uma alegação ainda não
-- comprovada. Um registro só pode ser marcado como evidência
-- (`'verified'`) quando referencia a comprovação em `evidence_ref`
-- (regra imposta por CHECK no banco, além da validação no repositório).
--
-- Versionamento append-only: o histórico nunca é editado nem apagado.
-- Correções e comprovações posteriores são novos registros que apontam
-- para o anterior via `supersedes_id` (mesmo funcionário, no máximo uma
-- correção por registro — a cadeia de versões é linear). Triggers
-- bloqueiam UPDATE e DELETE para que nenhum caminho apague ou reescreva
-- o histórico silenciosamente.
--
-- Migration aditiva e idempotente (`IF NOT EXISTS`): apenas cria a
-- tabela, índices e triggers novos; nenhuma tabela existente é
-- recriada e nenhum dado é alterado.

CREATE TABLE IF NOT EXISTS employee_professional_records (
    id TEXT PRIMARY KEY NOT NULL,
    -- Matrícula permanente do funcionário (migration 024).
    employee_id TEXT NOT NULL REFERENCES employees(id),
    category TEXT NOT NULL CHECK (category IN (
        'hiring',        -- contratação
        'qualification', -- formação
        'training',      -- capacitação/treinamento
        'specialty',     -- especialidade
        'skill',         -- habilidade
        'promotion',     -- promoção
        'transfer',      -- transferência
        'review',        -- avaliação
        'termination'    -- desligamento
    )),
    description TEXT NOT NULL CHECK (length(trim(description)) > 0),
    -- Referência à comprovação (documento, certificado, registro externo).
    evidence_ref TEXT,
    -- 'claimed' = declaração/alegação; 'verified' = evidência comprovada.
    evidence_status TEXT NOT NULL DEFAULT 'claimed'
        CHECK (evidence_status IN ('claimed', 'verified')),
    -- Versão anterior substituída por este registro (correção/comprovação).
    supersedes_id TEXT REFERENCES employee_professional_records(id),
    recorded_by TEXT NOT NULL CHECK (length(trim(recorded_by)) > 0),
    recorded_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    -- Evidência exige referência à comprovação; declaração não pode
    -- se apresentar como comprovada sem ela.
    CHECK (evidence_status <> 'verified' OR length(trim(coalesce(evidence_ref, ''))) > 0)
);

CREATE INDEX IF NOT EXISTS idx_professional_records_history
    ON employee_professional_records (employee_id, recorded_at);

-- No máximo uma correção por registro: a cadeia de versões é linear e
-- não bifurca, para que "a versão vigente" seja sempre inequívoca.
CREATE UNIQUE INDEX IF NOT EXISTS idx_professional_records_one_correction
    ON employee_professional_records (supersedes_id)
    WHERE supersedes_id IS NOT NULL;

-- Append-only: corrigir é acrescentar uma nova versão, nunca editar.
CREATE TRIGGER IF NOT EXISTS professional_record_no_update
BEFORE UPDATE ON employee_professional_records
BEGIN
    SELECT RAISE(ABORT, 'append a correction instead of updating professional history');
END;

-- Append-only: o histórico profissional nunca é apagado.
CREATE TRIGGER IF NOT EXISTS professional_record_no_delete
BEFORE DELETE ON employee_professional_records
BEGIN
    SELECT RAISE(ABORT, 'preserve professional history');
END;

-- Uma correção só pode substituir um registro do mesmo funcionário:
-- impede vincular versões entre prontuários (e, por consequência, entre
-- empresas) diferentes.
CREATE TRIGGER IF NOT EXISTS professional_record_same_employee
BEFORE INSERT ON employee_professional_records
WHEN NEW.supersedes_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM employee_professional_records
    WHERE id = NEW.supersedes_id AND employee_id = NEW.employee_id
)
BEGIN
    SELECT RAISE(ABORT, 'invalid correction scope');
END;
