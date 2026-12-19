-- Tina Platform — migration 038: rodadas de validação de versões de
-- habilidade (issue #39).
--
-- A publicação de uma versão passa a exigir evidência de validação:
-- cada rodada registra o digest do conteúdo validado (nome + objetivo
-- + manifesto, o mesmo digest que a leitura de execução usa), o
-- resultado (`pass`/`fail`) e o detalhe minimizado das checagens.
-- O gate de publicação do backend só aceita uma rodada `pass` cujo
-- digest corresponda ao conteúdo atual da versão; conteúdo alterado
-- depois da validação exige nova rodada (replay determinístico: o
-- mesmo conteúdo produz o mesmo digest e o mesmo resultado).
--
-- Regras impostas no banco (defesa em profundidade sobre o backend):
-- - a rodada só nasce para versão candidata (`draft`/`validated`) da
--   empresa indicada, na instalação indicada — versão publicada ou
--   descontinuada não recebe rodada nova;
-- - avançar para `validated`/`published` exige evidência no banco:
--   a rodada mais recente da versão precisa ser `pass` (existe
--   `pass` sem `fail` posterior). SQL cru sem rodada, ou com
--   reprovação posterior à aprovação, não avança a versão. O
--   digest continua conferido no backend (o banco não recalcula
--   digest): uma rodada `pass` forjada com digest errado entra,
--   mas não publica pelo caminho do proprietário;
-- - `content_digest` é hex minúsculo de 64 caracteres e
--   `checks_json` é um array JSON curto e minimizado (nomes de
--   checagem, resultado e códigos de detalhe; nunca o texto do
--   procedimento);
-- - a tabela é append-only: UPDATE e DELETE são rejeitados e a
--   substituição via INSERT OR REPLACE sobre a PK é rejeitada;
-- - cada rodada gera evento na trilha organizacional (migrations
--   009/011/012), sem copiar o conteúdo validado para os metadados.
--
-- Compatibilidade: versões publicadas antes desta migration não são
-- despublicadas; o gate vale para novas publicações pelo caminho do
-- proprietário. Migration aditiva: cria tabela, índices e triggers;
-- nenhum dado existente é alterado. `installation_id`/`company_id`
-- são snapshots de escopo sem FK, no padrão da migration 031; a
-- validação é feita por trigger contra a cadeia real da habilidade.

CREATE TABLE IF NOT EXISTS skill_validation_runs (
    id TEXT PRIMARY KEY NOT NULL,
    installation_id TEXT NOT NULL,
    company_id TEXT NOT NULL,
    skill_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    content_digest TEXT NOT NULL CHECK (
        length(content_digest) = 64
        AND content_digest NOT GLOB '*[^0-9a-f]*'
    ),
    result TEXT NOT NULL CHECK (result IN ('pass', 'fail')),
    checks_json TEXT NOT NULL CHECK (
        json_valid(checks_json)
        AND json_type(checks_json) = 'array'
        AND length(checks_json) <= 8192
    ),
    validator_id TEXT NOT NULL CHECK (length(trim(validator_id)) > 0),
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    FOREIGN KEY (skill_id, version) REFERENCES skill_versions(skill_id, version)
        ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS idx_skill_validation_runs_version
    ON skill_validation_runs(skill_id, version, created_at);

CREATE INDEX IF NOT EXISTS idx_skill_validation_runs_scope
    ON skill_validation_runs(installation_id, company_id, result, created_at);

-- Fecha a substituição via INSERT OR REPLACE / upsert sobre a PK.
CREATE TRIGGER IF NOT EXISTS skill_validation_runs_no_replace
BEFORE INSERT ON skill_validation_runs
WHEN NEW.id IS NULL
  OR EXISTS (SELECT 1 FROM skill_validation_runs WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'skill validation run identity conflict');
END;

-- Nascimento: a rodada só existe para versão candidata da empresa e
-- da instalação declaradas. Versão publicada não é revalidada (o
-- conteúdo publicado é imutável e a evidência já existe) e versão
-- descontinuada não volta a validar nem a publicar.
CREATE TRIGGER IF NOT EXISTS skill_validation_runs_guard_insert
BEFORE INSERT ON skill_validation_runs
WHEN NOT EXISTS (
        SELECT 1
        FROM skill_versions v
        JOIN skills s ON s.id = v.skill_id
        JOIN companies c ON c.id = s.company_id
        WHERE v.skill_id = NEW.skill_id
          AND v.version = NEW.version
          AND v.status IN ('draft', 'validated')
          AND s.company_id = NEW.company_id
          AND c.installation_id = NEW.installation_id
     )
BEGIN
    SELECT RAISE(ABORT, 'skill validation run scope mismatch');
END;

-- Gate de evidência no banco: as transições para `validated` e
-- `published` (ciclo de vida da 022) exigem que a rodada mais
-- recente da versão seja `pass` — existe um `pass` sem nenhum
-- `fail` posterior a ele (ordem de inserção, `rowid`, a mesma que
-- o backend usa para a rodada mais recente). Sem rodada, ou com
-- reprovação posterior à aprovação, o UPDATE é rejeitado também
-- por SQL cru. Descontinuar (`retired`) nunca exige evidência, e
-- versões publicadas antes desta migration não são afetadas (o
-- trigger só age sobre transições novas). O digest do conteúdo
-- continua conferido no backend antes do UPDATE; o caminho
-- normal (`validate_skill_version`) insere a rodada `pass` e
-- avança o estado na mesma transação, então o trigger enxerga a
-- evidência recém-registrada.
CREATE TRIGGER IF NOT EXISTS skill_versions_require_validation_evidence
BEFORE UPDATE OF status ON skill_versions
WHEN NEW.status IN ('validated', 'published')
 AND OLD.status <> NEW.status
 AND NOT EXISTS (
        SELECT 1
        FROM skill_validation_runs r
        WHERE r.skill_id = NEW.skill_id
          AND r.version = NEW.version
          AND r.result = 'pass'
          AND NOT EXISTS (
                SELECT 1
                FROM skill_validation_runs f
                WHERE f.skill_id = r.skill_id
                  AND f.version = r.version
                  AND f.result = 'fail'
                  AND f.rowid > r.rowid
             )
     )
BEGIN
    SELECT RAISE(ABORT, 'skill version transition requires a current passing validation run');
END;

CREATE TRIGGER IF NOT EXISTS skill_validation_runs_reject_update
BEFORE UPDATE ON skill_validation_runs
BEGIN
    SELECT RAISE(ABORT, 'skill_validation_runs is append-only: UPDATE rejected');
END;

CREATE TRIGGER IF NOT EXISTS skill_validation_runs_reject_delete
BEFORE DELETE ON skill_validation_runs
BEGIN
    SELECT RAISE(ABORT, 'skill_validation_runs is append-only: DELETE rejected');
END;

-- Trilha organizacional (migrations 009/011/012): cada rodada gera
-- evento na mesma transação, com autoria do contexto transacional
-- quando presente e metadados sem o conteúdo validado.
CREATE TRIGGER IF NOT EXISTS audit_skill_validation_runs_insert
AFTER INSERT ON skill_validation_runs
BEGIN
    INSERT INTO organizational_audit_events
      (id, installation_id, company_id, entity_type, entity_id, action,
       outcome, actor_type, actor_id, metadata_json)
    VALUES (lower(hex(randomblob(16))), NEW.installation_id, NEW.company_id,
      'skill', NEW.skill_id, 'skill_version_validated',
      CASE WHEN NEW.result = 'pass' THEN 'success' ELSE 'denied' END,
      (SELECT 'owner' FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      (SELECT actor_id FROM organizational_audit_actor_context
        WHERE installation_id = NEW.installation_id),
      json_object(
        'version', NEW.version,
        'result', NEW.result,
        'content_digest', NEW.content_digest,
        'validation_run_id', NEW.id
      ));
END;
