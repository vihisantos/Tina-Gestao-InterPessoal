-- Identidade permanente dos funcionários IA (issue #54).
--
-- A matrícula canônica de cada funcionário é o `employees.id` (UUID gerado na
-- criação). Não existe identidade paralela: nome, cargo, departamento,
-- supervisor e estado (ativo/inativo) são atributos mutáveis da mesma
-- matrícula. A identidade da Tina Central e do proprietário vive fora de
-- `employees` (instalação/configuração) e não é afetada por esta migration.
--
-- Migration aditiva: apenas cria triggers de proteção. Nenhuma tabela é
-- recriada e nenhum dado existente é alterado; funcionários já cadastrados
-- mantêm exatamente o `id` que já possuem. `IF NOT EXISTS` torna a
-- reaplicação manual segura (o migrador executa cada versão uma única vez).
--
-- Desligamento continua sendo desativação (`status`/`is_active`), nunca
-- exclusão física da identidade. Como os triggers de DELETE também são
-- acionados por cascatas de chave estrangeira, excluir cargo, departamento,
-- empresa ou instalação que ainda possua funcionários é bloqueado enquanto
-- as identidades existirem.

-- A matrícula nunca muda: bloqueia qualquer UPDATE que troque o `id`,
-- incluindo a troca para NULL (`IS NOT` trata NULL, ao contrário de `<>`).
CREATE TRIGGER IF NOT EXISTS employee_identity_immutable
BEFORE UPDATE OF id ON employees
WHEN NEW.id IS NOT OLD.id
BEGIN
    SELECT RAISE(ABORT, 'employee identity is immutable');
END;

-- A identidade nunca é apagada: desligar é desativar, preservando histórico.
CREATE TRIGGER IF NOT EXISTS employee_identity_preserve
BEFORE DELETE ON employees
BEGIN
    SELECT RAISE(ABORT, 'deactivate employee instead of deleting identity');
END;

-- Fecha a troca de identidade via INSERT OR REPLACE / upsert sobre o índice
-- único (position_id, name): sem este trigger, um REPLACE com outro `id`
-- apagaria a identidade anterior sem acionar o trigger de DELETE. Também
-- exige matrícula presente: funcionário sem `id` não tem identidade.
CREATE TRIGGER IF NOT EXISTS employee_identity_no_replace
BEFORE INSERT ON employees
WHEN NEW.id IS NULL
  OR EXISTS (
      SELECT 1 FROM employees
      WHERE position_id = NEW.position_id
        AND name = NEW.name
        AND id IS NOT NEW.id
  )
BEGIN
    SELECT RAISE(ABORT, 'employee identity conflict');
END;
