# Reparo auditável de checksums de migrations

## Quando usar

Use este procedimento **somente** quando a inicialização falhar com:

```text
migration N was previously applied but has been modified
```

e o diagnóstico mostrar que a diferença é **exclusivamente** de quebra de linha
(`LF` ↔ `CRLF`) nos arquivos de `migration/*.sql`. O SQLx 0.8.6 calcula o
checksum com `SHA-384` sobre os bytes exatos do SQL; por isso o mesmo arquivo
com `CRLF` e com `LF` produz hashes diferentes.

O banco ativo da instalação atual (`%APPDATA%\tina\tina.db`) foi reparado
anteriormente, com autorização explícita, para as versões `[1, 7, 8, 9, 10, 11]`.
**Nenhum banco real foi lido, gravado ou reparado durante esta auditoria.**
Ao distribuir esta revisão, o journal esperado é `1..24`; o upgrade de bancos
em `1..11`, `1..15` ou `1..21` deve acontecer pela inicialização normal, com
backup e com atenção ao procedimento de histórico descrito em
[`UPGRADE-MATRIX.md`](UPGRADE-MATRIX.md). Não execute a ferramenta “por
precaução”.

Este reparo **não resolve** a divergência semântica histórica da migration 001
(checksum `131f65b5…`). Para esse caso, consulte
[`MIGRATION-001-COMPATIBILITY.md`](MIGRATION-001-COMPATIBILITY.md).

## O que a inicialização faz

A inicialização normal (`TinaApp::initialize()` → `Database::open()`) é
rigorosa:

- não repara nada automaticamente;
- não cria backup automaticamente;
- não há variável de ambiente para autorizar reparo no startup;
- ao detectar divergência apenas de `LF/CRLF`, aborta e informa o comando da
  ferramenta explícita;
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
   exatas, `LF`, `CRLF` ou a forma já embutida;
3. rejeita qualquer SQL realmente alterado, sem criar backup e sem gravar;
4. cria `<pasta-do-banco>\backups\migration-checksum-<nanos>.db` com
   `VACUUM INTO`, validando `PRAGMA integrity_check`, contadores de todas as
   tabelas e o próprio journal de migrations;
5. abre `BEGIN IMMEDIATE`, confirma que `PRAGMA data_version`, os contadores e
   o journal não mudaram desde o backup e atualiza somente
   `_sqlx_migrations.checksum` em uma transação atômica;
6. grava, na mesma transação, uma linha em `tina_migration_repair_audit`
   (tabela append-only, com triggers que proíbem `UPDATE`/`DELETE`) contendo
   versões, checksums antigo e novo, caminho do backup, `integrity_check`,
   contadores e journal anteriores, operador e motivo;
7. valida novamente todos os checksums aplicados e confirma que o SQLx aceita
   as migrations.

A tabela de auditoria não é criada no startup normal: ela só existe quando um
reparo explícito foi realmente executado. Isso evita "marcação" de reparo que
não ocorreu.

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

- SQL com conteúdo diferente de uma troca `LF`/`CRLF`;
- migration marcada como falha (`success = 0`) no journal;
- versões presentes no banco que não existem no binário atual;
- banco modificado por outro processo entre o backup e a transação.

Nesses casos, o backup não é apagado e a decisão continua sendo manual. Um
exemplo real é o backup legado `001_initial.sql` com checksum `131f65b5…`:
isso não é variante de quebra de linha do arquivo atual e, portanto, é
rejeitado pela ferramenta. Esse caso tem estratégia própria, documentada em
[`MIGRATION-001-COMPATIBILITY.md`](MIGRATION-001-COMPATIBILITY.md).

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
| 22 | `022_plan_proposal_link.sql` |
| 23 | `023_installation_scope.sql` |
| 24 | `024_installation_scope_update.sql` |

As versões 16, 17 e 18 vêm da PR #74; a 19 foi reservada pela PR #73 para não
colidir com essa numeração. A 20 unifica o ciclo de vida das cinco famílias de
propostas (departamento, organização, cargo, acesso a ferramentas e minuta).
A 21 adiciona planos, etapas, dependências, resultados e o histórico de
chamadas de ferramentas sem alterar tabelas já publicadas. A 22 vincula
propostas ao plano de origem; a 23 registra `installation_id` no histórico e
cria triggers `BEFORE INSERT`; a 24 acrescenta triggers `BEFORE UPDATE` para as
colunas de escopo. Nenhuma migration publicada foi editada nesta auditoria:
001–023 permanecem com seus bytes e checksums originais, e 024 é uma migration
nova, aditiva e forward-only. As migrations 019 e 020 preservam a coluna legada
`status` como espelho e tornam `lifecycle_status` a fonte autoritativa das
propostas.

A migration 023 tem uma interação crítica com a 006: o `UPDATE` de backfill nas
tabelas de histórico é bloqueado pelos triggers append-only da 006 quando
existem linhas. O procedimento explícito está em
[`UPGRADE-MATRIX.md`](UPGRADE-MATRIX.md).

## Cobertura automatizada de upgrade

`src/tests/legacy_upgrade.rs` constrói bancos legados com as próprias SQLs
incorporadas, limitando o `Migrator` até a versão desejada. Os testes cobrem:

- upgrade de v1 preservando `employees.status`, `is_active`, tabelas de
  histórico e integridade do banco;
- upgrade de v12 com backfill de `companies.kind` e unicidade de organização
  pessoal por instalação;
- upgrade de v15 preservando apenas a proposta pendente mais recente como ativa
  e marcando a anterior como `superseded`;
- upgrade de v19 com backfill de `lifecycle_status` nas propostas de cargo,
  acesso e minuta da PR #74, mantendo uma única proposta ativa por sessão e
  aplicando as migrations 16 a 18 em bancos que já tinham a 19;
- upgrade de v20 com criação aditiva das tabelas de plano e das colunas de
  histórico `tool_call_id`/`tool_calls_json`, preservando conversas antigas;
- divergência apenas LF/CRLF: startup falha sem tocar no banco; a ferramenta
  explícita cria backup verificado e repara somente o checksum;
- divergência real de SQL: nem a inicialização nem a ferramenta explícita
  reparam, e os dados permanecem intactos;
- versão futura no journal e migration com `success = 0`: falha fechada, sem
  backup e sem alteração;
- auditoria append-only do reparo LF/CRLF e ausência dessa tabela no startup
  normal.

`src/tests/upgrade_matrix.rs`, `src/tests/legacy_001_compat.rs` e os testes em
`src/infra/upgrade_preflight.rs` complementam a cobertura com banco vazio,
`1→24`, `21→22`, `22→23`, interrupção/retomada, `integrity_check` incremental,
órfãos de `installation_id`, FKs compostas e a compatibilidade explícita da 001.

Nenhum teste apaga `tina.db`, WAL/SHM, TOML ou credenciais reais.

## Verificação rápida

```powershell
python -c "import os,sqlite3; p=os.path.join(os.environ['APPDATA'],'tina','tina.db'); c=sqlite3.connect('file:'+p.replace('\\\\','/')+'?mode=ro',uri=True); print(c.execute('PRAGMA integrity_check').fetchone()[0]); print(c.execute('SELECT version FROM _sqlx_migrations ORDER BY version').fetchall())"
```

Nesta revisão o journal esperado é `1..24`. Se retornar `ok` com esse conjunto,
o banco está consistente e não deve ser modificado. Bancos que ainda estão em
`1..11`, `1..15`, `1..21` ou `1..22` devem ser atualizados pela inicialização
normal, com backup e com o procedimento de histórico de
[`UPGRADE-MATRIX.md`](UPGRADE-MATRIX.md). Um journal em `1..15` ou `1..15,19`
recebe as migrations restantes de forma aditiva, sem apagar dados. A
recuperação do checksum histórico da `001_initial.sql` exige autorização
explícita, diagnóstico separado e o procedimento de
[`MIGRATION-001-COMPATIBILITY.md`](MIGRATION-001-COMPATIBILITY.md); ela **não**
acontece no startup.

O comando acima é apenas ilustrativo e **não foi executado** nesta auditoria:
a política deste trabalho é não ler nem modificar o banco real.
