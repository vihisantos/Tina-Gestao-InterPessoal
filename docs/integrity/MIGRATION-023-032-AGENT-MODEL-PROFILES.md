# Migrations 023 e 032 — `agent_model_profiles` (duplicação por design)

**Escopo:** `migration/023_agent_model_profiles.sql` (PR #53, integrada na main pelo PR #128) e
`migration/032_agent_model_profiles.sql` (PR #96, base `feat/R-5-rh-agent-hiring`; integrada pela
pilha B de contexto/RH).

## Estado

As duas migrations definem a **mesma tabela** `agent_model_profiles` com **DDL idêntico** — inclusive a
constraint `UNIQUE(employee_id, installation_id, owner_uuid, revision)` introduzida pela auditoria
(commits `c1e906e` no #99, `55fca89` no #98 e `9f6f080` no #96) e o gatilho
`audit_agent_model_profiles_insert`, que registra a aprovação na trilha organizacional
(`organizational_audit_events`). A diferença entre os arquivos está apenas nos comentários de
cabeçalho, que descrevem o papel de cada arquivo na sequência canônica. A simetria foi completada na
integração da pilha B sobre a main atual: a 023 publicada na main foi mantida byte a byte e a 032
recebeu o mesmo gatilho, com `IF NOT EXISTS` (regra 1 abaixo), de modo que um banco que receba
somente a 032 também registra o evento de aprovação.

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
2. Nenhum banco em produção aplicou as duas em estados diferentes: enquanto o DDL permanecer
   idêntico (tabela, gatilhos, índices e view), não há risco de drift de schema.
3. Esta nota existe para auditoria futura: a duplicação é **intencional e temporária**, não um
   esquecimento. A decisão final de consolidar (e qual número sobrevive) é do proprietário, registrada
   na Issue #87.

## Limitação conhecida

A 023 entrega persistência, aprovação fail-closed e auditoria da aprovação. Com a pilha B, o executor
experimental de funcionários (`run_employee`) consome a leitura fail-closed
(`find_executable_for_employee`) e nega a execução sem perfil aprovado compatível com o cargo atual;
o chat principal continua usando `settings.default_model` e o frontend ainda não chama os comandos de
aprovação/leitura de perfil. A UI de contratação/recomendação (#31) e a contratação atômica completa
seguem como follow-up (ADR 0005); a Issue #22 permanece aberta com esses itens.
