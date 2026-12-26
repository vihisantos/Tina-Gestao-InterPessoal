# Reparo auditável de checksums de migrations

## Quando usar

Use este procedimento **somente** quando a inicialização falhar com:

```text
migration N was previously applied but has been modified
```

e o diagnóstico mostrar uma destas duas causas conhecidas:

1. diferença **exclusivamente** de quebra de linha (`LF` ↔ `CRLF`) nos
   arquivos de `migration/*.sql`; ou
2. a divergência histórica da `001_initial.sql`: banco criado com a 001 de
   `d42d7e1`, cujo checksum difere do atual (`e5c070c`/HEAD) porque a 001
   ganhou depois as colunas `departments.status` e `positions.status` e os
   índices `idx_departments_status`/`idx_positions_status`.

O SQLx 0.8.6 calcula o checksum com `SHA-384` sobre os bytes exatos do SQL;
por isso o mesmo arquivo com `CRLF` e com `LF` produz hashes diferentes.

O banco ativo da instalação atual (`%APPDATA%\tina\tina.db`) foi reparado
anteriormente, com autorização explícita, para as versões `[1, 7, 8, 9, 10, 11]`.
Ele **não precisa de novo reparo de checksum nesta etapa** e não foi alterado.
Ao distribuir esta branch, ele precisará receber as migrations pendentes até
o journal final 1..=32 + 34..=42 pela inicialização normal; faça backup
antes. Não execute a ferramenta “por precaução”.

## O que a inicialização faz

A inicialização normal (`TinaApp::initialize()` → `Database::open()`) é
rigorosa:

- não repara nada automaticamente;
- não cria backup automaticamente;
- não há variável de ambiente para autorizar reparo no startup;
- ao detectar divergência apenas de `LF/CRLF` ou a divergência histórica
  conhecida da 001, aborta e informa o comando da ferramenta explícita;
- ao detectar qualquer outra divergência, aborta sem tocar no banco.

## Como reparar

Execute no raiz do repositório, com a Tina **fechada**:

```powershell
cargo run --example repair_migration_checksums -- "$env:APPDATA\tina\tina.db"
```

Para outro banco:

```powershell
cargo run --example repair_migration_checksums -- "C:\caminho\para\tina.db"
```

A ferramenta:

1. lê `_sqlx_migrations` e os SQLs embutidos em `migration/`;
2. aceita somente checksums que são o SHA-384 do mesmo SQL nas variantes
   exatas, `LF`, `CRLF` ou a forma já embutida — e, somente na versão 1, os
   dois checksums históricos conhecidos da 001 de `d42d7e1` (`131f65b5…` em
   LF e `f8629ed1…` em CRLF);
3. rejeita qualquer outro SQL realmente alterado, sem criar backup e sem
   gravar; no caso histórico, também rejeita schema inesperado antes do
   backup (tabela ausente, coluna `status` presente com tipo/nulidade/
   default/CHECK divergentes — CHECK citado em literal ou comentário não
   conta como constraint —, valores fora de `active/inactive/suspended`,
   índice homônimo divergente em colunas, unicidade, parcialidade,
   collation ou ordem, ou nome do índice ocupado por tabela/view);
4. cria `<pasta-do-banco>\backups\migration-checksum-<nanos>.db` com
   `VACUUM INTO`, validando `PRAGMA integrity_check`, contadores de todas as
   tabelas e o próprio journal de migrations;
5. abre `BEGIN IMMEDIATE`, confirma que `PRAGMA data_version`, os contadores e
   o journal não mudaram desde o backup e, em uma única transação atômica,
   aplica o delta histórico ainda ausente (`departments.status`/
   `positions.status` como `TEXT NOT NULL DEFAULT 'active'` com CHECK
   `active/inactive/suspended`, mais os dois índices de status, só onde
   faltarem) e atualiza `_sqlx_migrations.checksum`;
6. valida novamente todos os checksums aplicados e confirma que o SQLx aceita
   as migrations, que então aplica as versões pendentes sobre o banco
   reparado.

Saída esperada quando há reparo:

```text
Versões reparadas: [2, 3, 4, 5, 6]
Backup verificado: C:\Users\...\tina\backups\migration-checksum-....db
Inicialização validada: SQLx aceitou todas as migrations.
```

Códigos de saída:

- `0`: reparo concluído (ou nada a reparar) e validação final OK;
- `2`: divergência não reparável ou escrita concorrente — nenhuma alteração;
- `3`: reparo aplicado, mas a validação final falhou — investigar o backup.

## O que nunca é reparado

- SQL com conteúdo diferente de uma troca `LF`/`CRLF`, exceto o checksum
  histórico exato da 001 de `d42d7e1` (LF/CRLF) na versão 1;
- no caso histórico, schema inesperado: tabela `departments`/`positions`
  ausente, coluna `status` divergente ou índice de status divergente;
- migration marcada como falha (`success = 0`) no journal;
- versões presentes no banco que não existem no binário atual;
- banco modificado por outro processo entre o backup e a transação.

Nesses casos, o backup não é apagado e a decisão continua sendo manual. O
exemplo real do backup legado `001_initial.sql` com checksum `131f65b5…` é
exatamente o caso histórico conhecido: ele não é variante de quebra de linha
do arquivo atual, mas é aceito pela ferramenta explícita porque o delta de
conteúdo é conhecido e aplicado junto, na mesma transação, após backup
verificado. Um checksum quase igual (um byte diferente) continua rejeitado.

## Prevenção

`.gitattributes` força `/migration/*.sql` a serem checkoutados com `LF`:

```gitattributes
/migration/*.sql text eol=lf
```

Isso impede novo drift em checkouts do Windows. Para bancos já gravados com
`CRLF`, a ferramenta continua sendo necessária.

## Banco e migrations usados pelo executável final

- O caminho vem de `database_path` em `%APPDATA%\tina\tina.toml`.
  Na instalação atual: `C:\Users\MedRoom3\AppData\Roaming\tina\tina.db`.
- Se `database_path` ausente, o padrão é `%APPDATA%\tina\tina.db`.
- As migrations são incorporadas em tempo de compilação por
  `sqlx::migrate!("./migration")`; o executável não lê `.sql` do disco.

Migrations embutidas na versão final:

| Versão | Arquivo |
|---:|---|
| 1 | `001_initial.sql` |
| 2 | `002_employee_deactivated_at.sql` |
| 3 | `003_employee_status_column.sql` |
| 4 | `004_employee_status_sync.sql` |
| 5 | `005_employee_supervisor_history.sql` |
| 6 | `006_employee_assignment_history.sql` |
| 7 | `007_owner_account.sql` |
| 8 | `008_owner_key_recovery.sql` |
| 9 | `009_organizational_audit_events.sql` |
| 10 | `010_chat_sessions.sql` |
| 11 | `011_audit_owner_context.sql` |
| 12 | `012_audit_extended_owner_context.sql` |
| 13 | `013_company_kind.sql` |
| 14 | `014_chat_department_proposals.sql` |
| 15 | `015_proactive_organization_proposals.sql` |
| 16 | `016_chat_position_proposals.sql` |
| 17 | `017_tool_app_grants.sql` |
| 18 | `018_chat_contract_drafts.sql` |
| 19 | `019_proposal_lifecycle.sql` |
| 20 | `020_proposal_lifecycle_rh.sql` |
| 21 | `021_tool_orchestration.sql` |
| 22 | `022_skill_library.sql` |
| 23 | `023_agent_model_profiles.sql` |
| 24 | `024_employee_identity.sql` |
| 25 | `025_agent_credentials.sql` |
| 26 | `026_agent_audit.sql` |
| 27 | `027_employee_permissoes.sql` |
| 28 | `028_employee_prontuario.sql` |
| 29 | `029_employee_memoria.sql` |
| 30 | `030_employee_performance_reviews.sql` |
| 31 | `031_employee_operational_state.sql` |
| 32 | `032_agent_model_profiles.sql` |
| 34 | `034_proposal_superseded_by_forward_fix.sql` |
| 35 | `035_pilha_b_invariant_guards.sql` |
| 36 | `036_employee_prontuario_origem.sql` |
| 37 | `037_employee_execution_reviews.sql` |
| 38 | `038_skill_validation_runs.sql` |
| 39 | `039_agent_capacity_reports.sql` |
| 40 | `040_hiring_requests.sql` |
| 41 | `041_controlled_delegations.sql` |
| 42 | `042_employee_chat_sessions.sql` |
| 43 | `043_employee_chat_lifecycle.sql` |

As versões 16, 17 e 18 vêm da PR #74; a 19 foi reservada pela PR #73 para não
colidir com essa numeração. A 20 unifica o ciclo de vida das cinco famílias de
propostas (departamento, organização, cargo, acesso a ferramentas e minuta).
A 21 adiciona planos, etapas, dependências, resultados e o histórico de
chamadas de ferramentas sem alterar tabelas já publicadas. As versões 22 a 31
vêm das frentes já integradas na main (habilidades, perfis NVIDIA e
funcionários) e a 32 é a guarda simétrica da 023 para o executor (ver
`MIGRATION-023-032-AGENT-MODEL-PROFILES.md`). Nenhuma migration já publicada
foi editada: todas são aditivas e forward-only. As migrations 019 e 020
preservam a coluna legada `status` como espelho e tornam `lifecycle_status`
a fonte autoritativa das propostas.

A versão 33 fica vaga de propósito. A 034 é o forward-fix da decisão D3
(opção B): a 020 foi mantida byte a byte como na cadeia original das PRs
#73/#74 — cujo backfill gravava `superseded_by` nulo em cargo e, por uma
subconsulta sem correlação, podia gravar a vencedora de outra sessão em
acesso a ferramentas e minutas — e a correção entra somente na 034, que
saneia os elos inválidos para a sucessora imediata da mesma instalação e
sessão e instala gatilhos de validação permanentes. As versões 035–041
acrescentam guardas de invariantes, origem do prontuário, revisão de execução,
validação de skills, reportes de capacidade, contratação e delegação
controlada. A 042 vincula sessões de chat à identidade estável do funcionário,
mantendo sessões legadas da Tina Central com `employee_id` nulo e impedindo
reatribuição. A 043 adiciona arquivamento sem exclusão, continuação com vínculo
imutável à origem, reabertura controlada e unicidade de uma sessão ativa por
funcionário; sessões anteriores são preservadas e normalizadas como arquivadas.
Bancos com journals parciais recebem as versões ausentes por
gap-fill do migrator, sem troca de bytes de migration aplicada.

## Cobertura automatizada de upgrade

`src/tests/legacy_upgrade.rs` constrói bancos legados com as próprias SQLs
incorporadas, limitando o `Migrator` até a versão desejada. Os testes cobrem:

- upgrade de v1 preservando `employees.status`, `is_active`, tabelas de
  histórico e integridade do banco;
- upgrade de v12 com backfill de `companies.kind` e unicidade de organização
  pessoal por instalação;
- upgrade de v25 preservando apenas a proposta pendente mais recente como ativa
  e marcando a anterior como `superseded`;
- upgrade de v29 com backfill de `lifecycle_status` nas propostas de cargo,
  acesso e minuta da PR #74, mantendo uma única proposta ativa por sessão e
  aplicando as migrations 26 a 28 em bancos que já tinham a 29;
- upgrade de v30 com criação aditiva das tabelas de plano e das colunas de
  histórico `tool_call_id`/`tool_calls_json`, preservando conversas antigas;
- backfill da 020 em múltiplas sessões sem elo `superseded_by` entre sessões;
- forward-fix 034 reparando os elos quebrados gravados pela 020 original
  (NULL e elos cruzados) e barrando novos elos inválidos por gatilho;
- migration 043 arquivando sessões ativas excedentes por funcionário, mantendo
  mensagens e referências, e instalando a unicidade de sessão ativa;
- gap-fill a partir do journal da main (001–012 + 022–031) aplicando
  013–021, 032 e 034–043 abaixo do máximo já aplicado, preservando os dados;
- divergência apenas LF/CRLF: startup falha sem tocar no banco; a ferramenta
  explícita cria backup verificado e repara somente o checksum;
- divergência real de SQL: nem a inicialização nem a ferramenta explícita
  reparam, e os dados permanecem intactos;
- divergência histórica da 001 (`src/tests/migration_repair.rs`): banco
  legado construído só com a 001 de `d42d7e1` (checksum LF e CRLF) falha na
  inicialização normal sem escrever; o reparo explícito cria backup
  verificado, aplica colunas/índices de `status` preservando os dados,
  troca o checksum e o migrator sobe as migrations restantes; schema
  divergente aborta antes do backup, sem delta parcial; banco com schema já
  completo só troca o checksum;
- versão futura no journal e migration com `success = 0`: falha fechada, sem
  backup e sem alteração.

Nenhum teste apaga `tina.db`, WAL/SHM, TOML ou credenciais reais.

## Verificação rápida

```powershell
python -c "import os,sqlite3; p=os.path.join(os.environ['APPDATA'],'tina','tina.db'); c=sqlite3.connect('file:'+p.replace('\\\\','/')+'?mode=ro',uri=True); print(c.execute('PRAGMA integrity_check').fetchone()[0]); print(c.execute('SELECT version FROM _sqlx_migrations ORDER BY version').fetchall())"
```

Uma instalação atualizada nesta linha deve conter as versões `1..32, 34..43`
(a 33 permanece reservada). Bancos legados podem ter journals parciais; o SQLx
aplica somente as versões ausentes por gap-fill, sem apagar dados. Faça backup
antes de qualquer atualização. A recuperação do checksum histórico da
`001_initial.sql` faz parte do reparo explícito descrito acima (Refs #187):
ela exige rodar a ferramenta com autorização, nunca acontece no startup e
não fecha a #187 — instalador, teste em Windows limpo e upgrade de instalação
real seguem abertos.
