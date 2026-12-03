# Migrations 023 e 032 — `agent_model_profiles` (duplicação por design)

**Escopo:** `migration/023_agent_model_profiles.sql` (PR #53, branch `agent/fix-pr-53-complete`) e
`migration/032_agent_model_profiles.sql` (PR #96, base `feat/R-5-rh-agent-hiring`; integrada no PR #98).

## Estado

As duas migrations definem a **mesma tabela** `agent_model_profiles` com **DDL idêntico** — inclusive a
constraint `UNIQUE(employee_id, installation_id, owner_uuid, revision)` introduzida pela auditoria
(commits `c1e906e` no #99, `55fca89` no #98 e `9f6f080` no #96). A diferença entre os arquivos está
apenas nos comentários de cabeçalho, que descrevem o papel de cada arquivo na sequência canônica.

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
2. Nenhum banco em produção aplicou as duas em estados diferentes: enquanto os arquivos permanecerem
   idênticos, não há risco de drift de schema.
3. Esta nota existe para auditoria futura: a duplicação é **intencional e temporária**, não um
   esquecimento. A decisão final de consolidar (e qual número sobrevive) é do proprietário, registrada
   na Issue #87.
