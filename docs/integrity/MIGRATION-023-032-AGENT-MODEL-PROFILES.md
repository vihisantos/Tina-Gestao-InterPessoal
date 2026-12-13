# Migrations 023 e 032 — `agent_model_profiles` (duplicação por design)

**Escopo:** `migration/023_agent_model_profiles.sql` (PR #53, branch `agent/fix-pr-53-complete`) e
`migration/032_agent_model_profiles.sql` (PR #96, base `feat/R-5-rh-agent-hiring`; também presente no
PR #98, ainda aberto e não mergeado).

## Estado

As duas migrations definem a **mesma tabela** `agent_model_profiles` com **DDL idêntico** — inclusive a
constraint `UNIQUE(employee_id, installation_id, owner_uuid, revision)` introduzida pela auditoria
(commits `c1e906e` no #99, `55fca89` no #98 e `9f6f080` no #96). A diferença entre os arquivos está
nos comentários de cabeçalho, que descrevem o papel de cada arquivo na sequência canônica, e — desde a
correção dos findings da auditoria do PR #99 — no gatilho `audit_agent_model_profiles_insert`, que a
023 define para registrar a aprovação na trilha organizacional (`organizational_audit_events`). A 032
deve incluir o mesmo gatilho, com `IF NOT EXISTS`, ao integrar (regra 1 abaixo); até lá, um banco que
receba somente a 032 não registra esse evento, e um banco com a 023 aplicada já o registra.

## Por que as duas existem

A numeração canônica definida pelo proprietário na Issue #87 reserva **023 para o #53** e **032 para o
perfil do executor do #96**. Como as pilhas seguem em branches paralelas, cada uma carrega sua própria
cópia do schema. As cláusulas `CREATE TABLE IF NOT EXISTS` / `CREATE ... IF NOT EXISTS` tornam a
aplicação **idempotente**: a primeira das duas a ser aplicada cria a tabela; a segunda se torna guarda
sem efeito. Como o SQL é idêntico de propósito, **a ordem de integração não altera o resultado**.

## Regras de manutenção

1. Qualquer alteração futura nesta tabela deve ser aplicada **simetricamente nos dois arquivos**
   (ou consolidada em um único número, se o proprietário decidir), para que a guarda inativa nunca
   diverja do schema real.
2. Nenhum banco em produção aplicou as duas em estados diferentes: enquanto o DDL da tabela permanecer
   idêntico, não há risco de drift de schema. O gatilho de auditoria presente só na 023 é a única
   divergência atual e está registrada na seção "Estado" até a inclusão simétrica na 032.
3. Esta nota existe para auditoria futura: a duplicação é **intencional e temporária**, não um
   esquecimento. A decisão final de consolidar (e qual número sobrevive) é do proprietário, registrada
   na Issue #87.

## Limitação conhecida

A 023 entrega persistência, aprovação fail-closed e auditoria da aprovação. Nenhum caminho de execução
consome ainda a leitura fail-closed (`find_executable_for_employee` só é alcançado pelo comando Tauri de
leitura; o chat principal usa `settings.default_model`) e o frontend ainda não chama os comandos de
aprovação/leitura. O enforcement em execução depende da integração do executor (#96) e da UI de
contratação/recomendação (#31); a Issue #22 permanece aberta com esses itens.
