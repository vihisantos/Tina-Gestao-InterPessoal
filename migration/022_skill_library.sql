-- Migration 022: biblioteca de habilidades reutilizáveis (issue #39).
-- Renumerada de 013 (PR #51) para 022 conforme a sequência canônica da issue #87.
-- Biblioteca local; nenhuma atribuição concede permissões de ferramentas.
CREATE TABLE IF NOT EXISTS skills (
 id TEXT PRIMARY KEY NOT NULL,
 company_id TEXT NOT NULL REFERENCES companies(id),
 name TEXT NOT NULL CHECK(length(trim(name)) > 0),
 objective TEXT NOT NULL,
 UNIQUE(id, company_id)
);
CREATE TABLE IF NOT EXISTS skill_versions (
 skill_id TEXT NOT NULL REFERENCES skills(id),
 version INTEGER NOT NULL CHECK(version > 0),
 manifest TEXT NOT NULL CHECK(json_valid(manifest)),
 status TEXT NOT NULL DEFAULT 'draft' CHECK(status IN ('draft','validated','published','retired')),
 PRIMARY KEY(skill_id, version)
);
CREATE TABLE IF NOT EXISTS position_skills (
 position_id TEXT NOT NULL REFERENCES positions(id),
 skill_id TEXT NOT NULL,
 version INTEGER NOT NULL,
 PRIMARY KEY(position_id, skill_id),
 FOREIGN KEY(skill_id, version) REFERENCES skill_versions(skill_id, version)
);
CREATE TABLE IF NOT EXISTS skill_assignments (
 employee_id TEXT NOT NULL REFERENCES employees(id),
 skill_id TEXT NOT NULL,
 version INTEGER NOT NULL,
 origin TEXT NOT NULL CHECK(origin IN ('hiring','training')),
 justification TEXT NOT NULL CHECK(length(trim(justification)) > 0),
 assigned_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
 PRIMARY KEY(employee_id, skill_id),
 FOREIGN KEY(skill_id, version) REFERENCES skill_versions(skill_id, version)
);
-- Ciclo de vida da versão: draft -> validated -> published -> retired.
-- Sem saltos nem retorno: falha de validação bloqueia a publicação já no banco.
-- O manifesto só pode mudar em draft; conteúdo novo exige nova versão.
DROP TRIGGER IF EXISTS skill_version_insert_guard;
CREATE TRIGGER skill_version_insert_guard BEFORE INSERT ON skill_versions
BEGIN
 -- INSERT OR REPLACE é delete+insert e não dispara o guard de UPDATE:
 -- sem esta rejeição, ele resetaria uma versão publicada vinculada para
 -- draft com manifesto novo, furando o ciclo de vida. PK existente nunca
 -- é recriada; conteúdo novo exige nova versão.
 SELECT CASE WHEN EXISTS (
 SELECT 1 FROM skill_versions v WHERE v.skill_id = NEW.skill_id AND v.version = NEW.version
 ) THEN RAISE(ABORT,'skill version already exists; create a new version') END;
 SELECT CASE WHEN NEW.status <> 'draft'
 THEN RAISE(ABORT,'skill version must start as draft') END;
END;
-- Apagar e recriar uma versão já validada/publicada reutilizaria o número
-- para conteúdo diferente; só rascunhos podem ser descartados.
DROP TRIGGER IF EXISTS skill_version_delete_guard;
CREATE TRIGGER skill_version_delete_guard BEFORE DELETE ON skill_versions
BEGIN
 SELECT CASE WHEN OLD.status <> 'draft'
 THEN RAISE(ABORT,'only draft skill versions can be deleted') END;
END;
DROP TRIGGER IF EXISTS skill_version_lifecycle_guard;
CREATE TRIGGER skill_version_lifecycle_guard BEFORE UPDATE ON skill_versions
BEGIN
 SELECT CASE WHEN NEW.skill_id <> OLD.skill_id OR NEW.version <> OLD.version
 THEN RAISE(ABORT,'skill version identity is immutable') END;
 SELECT CASE WHEN NEW.manifest <> OLD.manifest
 AND NOT (OLD.status = 'draft' AND NEW.status = 'draft')
 THEN RAISE(ABORT,'skill manifest is immutable outside draft') END;
 SELECT CASE WHEN NEW.status <> OLD.status AND NOT (
 (OLD.status = 'draft' AND NEW.status = 'validated')
 OR (OLD.status = 'validated' AND NEW.status = 'published')
 OR (OLD.status = 'published' AND NEW.status = 'retired')
 ) THEN RAISE(ABORT,'invalid skill version transition') END;
END;
-- Trocar a empresa de uma habilidade com vínculos criaria vínculo cross-company;
-- com vínculos existentes a empresa é imutável (remova os vínculos antes).
DROP TRIGGER IF EXISTS skill_company_guard;
CREATE TRIGGER skill_company_guard BEFORE UPDATE OF company_id ON skills
BEGIN
 SELECT CASE WHEN NEW.company_id <> OLD.company_id AND (
 EXISTS (SELECT 1 FROM position_skills ps WHERE ps.skill_id = OLD.id)
 OR EXISTS (SELECT 1 FROM skill_assignments sa WHERE sa.skill_id = OLD.id)
 ) THEN RAISE(ABORT,'skill company is immutable while linked') END;
END;
-- INSERT OR REPLACE não dispara o guard de UPDATE acima e trocaria a
-- empresa mesmo com vínculos; id existente nunca é recriado por INSERT
-- (nome/objetivo se editam por UPDATE, que passa pelos guards).
DROP TRIGGER IF EXISTS skill_no_replace;
CREATE TRIGGER skill_no_replace BEFORE INSERT ON skills
BEGIN
 SELECT CASE WHEN EXISTS (SELECT 1 FROM skills s WHERE s.id = NEW.id)
 THEN RAISE(ABORT,'skill already exists; update it instead of replacing') END;
END;
-- DELETE + reinsert com FK diferida (PRAGMA defer_foreign_keys) contornaria
-- o guard acima: o INSERT veria o id livre e a habilidade voltaria com outra
-- empresa mantendo versões e vínculos. Habilidade com versões ou vínculos
-- não é excluível; remova vínculos e versões (draft) antes.
DROP TRIGGER IF EXISTS skill_delete_guard;
CREATE TRIGGER skill_delete_guard BEFORE DELETE ON skills
BEGIN
 SELECT CASE WHEN EXISTS (SELECT 1 FROM skill_versions v WHERE v.skill_id = OLD.id)
 OR EXISTS (SELECT 1 FROM position_skills ps WHERE ps.skill_id = OLD.id)
 OR EXISTS (SELECT 1 FROM skill_assignments sa WHERE sa.skill_id = OLD.id)
 THEN RAISE(ABORT,'skill with versions or links cannot be deleted') END;
END;
DROP TRIGGER IF EXISTS position_skill_guard;
CREATE TRIGGER position_skill_guard BEFORE INSERT ON position_skills
BEGIN
 SELECT CASE WHEN NOT EXISTS (
 SELECT 1 FROM positions p JOIN departments d ON d.id=p.department_id
 JOIN skills s ON s.company_id=d.company_id
 JOIN skill_versions v ON v.skill_id=s.id
 WHERE p.id=NEW.position_id AND s.id=NEW.skill_id AND v.version=NEW.version AND v.status='published'
 AND p.status='active' AND d.status='active'
 ) THEN RAISE(ABORT,'invalid position skill') END;
END;
DROP TRIGGER IF EXISTS employee_skill_guard;
CREATE TRIGGER employee_skill_guard BEFORE INSERT ON skill_assignments
BEGIN
 SELECT CASE WHEN NOT EXISTS (
 SELECT 1 FROM employees e JOIN positions p ON p.id=e.position_id JOIN departments d ON d.id=p.department_id
 JOIN skills s ON s.company_id=d.company_id JOIN skill_versions v ON v.skill_id=s.id
 WHERE e.id=NEW.employee_id AND e.status='active' AND s.id=NEW.skill_id AND v.version=NEW.version AND v.status='published'
 AND p.status='active' AND d.status='active'
 ) THEN RAISE(ABORT,'invalid employee skill') END;
END;
-- Alterações devem remover e recriar vínculos, passando novamente pelos guards.
DROP TRIGGER IF EXISTS position_skill_no_update;
CREATE TRIGGER position_skill_no_update BEFORE UPDATE ON position_skills BEGIN SELECT RAISE(ABORT,'replace position skill'); END;
DROP TRIGGER IF EXISTS employee_skill_no_update;
CREATE TRIGGER employee_skill_no_update BEFORE UPDATE ON skill_assignments BEGIN SELECT RAISE(ABORT,'replace employee skill'); END;
-- A contratação herda apenas versões publicadas do cargo na mesma empresa e na
-- mesma transação. Vínculos que se tornaram cross-company (ex.: mudança de
-- empresa do departamento) são pulados, nunca abortam a contratação.
DROP TRIGGER IF EXISTS employee_hiring_skills;
CREATE TRIGGER employee_hiring_skills AFTER INSERT ON employees
WHEN NEW.status='active'
BEGIN
 INSERT INTO skill_assignments(employee_id,skill_id,version,origin,justification)
 SELECT NEW.id, ps.skill_id, ps.version,'hiring','Habilidade publicada recomendada para o cargo'
 FROM position_skills ps JOIN skill_versions v ON v.skill_id=ps.skill_id AND v.version=ps.version
 JOIN positions p ON p.id=ps.position_id JOIN departments d ON d.id=p.department_id
 JOIN skills s ON s.id=ps.skill_id AND s.company_id=d.company_id
 WHERE ps.position_id=NEW.position_id AND v.status='published'
 AND p.status='active' AND d.status='active';
END;
-- Funcionário criado inativo herda as habilidades do cargo ao ser ativado.
-- A troca de cargo (transferência) não reavalia atribuições nesta migration;
-- a semântica de transferência fica para o fluxo de contratação (#31).
DROP TRIGGER IF EXISTS employee_activation_skills;
CREATE TRIGGER employee_activation_skills AFTER UPDATE OF status ON employees
WHEN OLD.status <> 'active' AND NEW.status = 'active'
BEGIN
 INSERT INTO skill_assignments(employee_id,skill_id,version,origin,justification)
 SELECT NEW.id, ps.skill_id, ps.version,'hiring','Habilidade publicada recomendada para o cargo'
 FROM position_skills ps JOIN skill_versions v ON v.skill_id=ps.skill_id AND v.version=ps.version
 JOIN positions p ON p.id=ps.position_id JOIN departments d ON d.id=p.department_id
 JOIN skills s ON s.id=ps.skill_id AND s.company_id=d.company_id
 WHERE ps.position_id=NEW.position_id AND v.status='published'
 AND p.status='active' AND d.status='active'
 AND NOT EXISTS (SELECT 1 FROM skill_assignments a WHERE a.employee_id=NEW.id AND a.skill_id=ps.skill_id);
END;
-- Consultas de execução devem usar esta visão, além da autorização de ferramentas.
DROP VIEW IF EXISTS active_employee_skills;
CREATE VIEW active_employee_skills AS
 SELECT a.* FROM skill_assignments a JOIN skill_versions v ON v.skill_id=a.skill_id AND v.version=a.version
 JOIN employees e ON e.id=a.employee_id JOIN positions p ON p.id=e.position_id
 JOIN departments d ON d.id=p.department_id JOIN skills s ON s.id=a.skill_id AND s.company_id=d.company_id
 WHERE v.status='published' AND e.status='active' AND p.status='active' AND d.status='active';
