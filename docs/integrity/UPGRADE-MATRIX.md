# Matriz de upgrade e isolamento (001 → 024)

Este documento registra o comportamento esperado do journal de migrations, a
matriz de upgrades validada com bancos temporários e as decisões referentes ao
isolamento entre instalações.

**Nenhum banco real foi lido, modificado, reparado ou apagado nesta auditoria.**

## 1. Journal esperado

O journal `_sqlx_migrations` de um banco atualizado contém exatamente as
versões `1, 2, …, 24`:

| Faixa | Arquivos | Comportamento |
|---|---|---|
| 1–4 | `001_initial.sql` … `004_employee_status_sync.sql` | schema base, `employees.status` e sincronização com `is_active` |
| 5–6 | `005_employee_supervisor_history.sql`, `006_employee_assignment_history.sql` | histórico append-only com triggers `reject_update`/`reject_delete` |
| 7–11 | `007_owner_account.sql` … `011_audit_owner_context.sql` | proprietário, recuperação de chave, auditoria, chat |
| 12–13 | `012_audit_extended_owner_context.sql`, `013_company_kind.sql` | contexto estendido, `companies.kind` e organização pessoal única |
| 14–18 | `014_chat_department_proposals.sql` … `018_chat_contract_drafts.sql` | propostas administrativas, concessões de ferramentas, minutas |
| 19–20 | `019_proposal_lifecycle.sql`, `020_proposal_lifecycle_rh.sql` | `lifecycle_status` como fonte autoritativa; `status` permanece como espelho |
| 21 | `021_tool_orchestration.sql` | planos, etapas, eventos e histórico de ferramentas |
| 22 | `022_plan_proposal_link.sql` | `plan_id` nas cinco famílias de propostas/minutas |
| 23 | `023_installation_scope.sql` | `installation_id` no histórico, índice composto e triggers `BEFORE INSERT` |
| 24 | `024_installation_scope_update.sql` | triggers `BEFORE UPDATE` para colunas de escopo (nova, aditiva) |

Migrations 001–023 são publicadas e imutáveis. A 024 é nova e não altera
nenhuma migration anterior. Nenhuma _down migration_ é usada.

## 2. Defeito encontrado: 023 × triggers da 006

A migration 006 cria:

```sql
CREATE TRIGGER employee_supervisor_history_reject_update
BEFORE UPDATE ON employee_supervisor_history ...
CREATE TRIGGER employee_assignment_history_reject_update
BEFORE UPDATE ON employee_assignment_history ...
```

A migration 023 precisa executar:

```sql
UPDATE employee_supervisor_history SET installation_id = ... WHERE installation_id = '';
UPDATE employee_assignment_history SET installation_id = ... WHERE installation_id = '';
```

Com linhas históricas presentes, o SQLite aborta a 023:

```text
SqliteError { code: 1811, message:
  "employee_supervisor_history is append-only: UPDATE rejected" }
```

Em bancos com histórico vazio o `UPDATE` não dispara o trigger e o upgrade
funciona — por isso o defeito passou despercebido em testes com banco novo.
Não é possível corrigir editando 006 ou 023 (são publicadas), nem inserindo
uma migration entre 22 e 23 (não existe versão inteira disponível).

### Procedimento explícito (não automático)

`src/infra/upgrade_preflight.rs` implementa a ferramenta. Ela **nunca** é
chamada pelo startup:

1. diagnóstico somente leitura: versão do journal, contagem de histórico,
   presença dos triggers e `integrity_check`;
2. recusa: journal sujo, versão < 6, versão ≥ 23, triggers ausentes, histórico
   vazio, confirmação literal incorreta;
3. backup verificado `migration-023-preflight-<nanos>.db` (`VACUUM INTO` +
   validação de integridade, contadores e journal);
4. grava, com `fsync`, o marcador atômico
   `.tina.db.preflight-023.inprogress.json` contendo token, backup, journal e
   contadores anteriores;
5. `BEGIN IMMEDIATE`, revalida `data_version`, remove **somente** os dois
   triggers `reject_update`, `COMMIT`;
6. aplica as migrations pendentes com o `Migrator` embutido;
7. **sempre** recria os dois triggers (mesmo se as migrations falharem) e grava
   `tina_upgrade_preflight_audit`, append-only, na mesma transação;
8. valida journal `1..24`, integridade e presença dos triggers;
9. remove o marcador somente depois da validação final.

Confirmação literal: `PREPARAR-HISTORICO-023-COM-BACKUP-VERIFICADO`.

Ferramenta operacional:

```powershell
# Diagnóstico (somente leitura)
cargo run --example upgrade_history_preflight -- "C:\caminho\para\tina.db"

# Aplicação (somente após backup externo e decisão do operador)
cargo run --example upgrade_history_preflight -- "C:\caminho\para\tina.db" `
  --apply `
  --operator "nome-do-operador" `
  --reason "TICKET-123" `
  --confirm "PREPARAR-HISTORICO-023-COM-BACKUP-VERIFICADO"
```

### Interrupção do preflight

Se o processo for encerrado depois da gravação do marcador, o startup
`Database::open` **falha fechado** e não reaplica migrations nem recupera o
banco sozinho. A proteção append-only é restaurada por ferramenta explícita:

```powershell
cargo run --example recover_history_preflight -- "C:\caminho\para\tina.db" `
  --operator "nome-do-operador" `
  --reason "TICKET-123" `
  --confirm "RECUPERAR-PREFLIGHT-023-COM-BACKUP-VERIFICADO"
```

A recuperação valida o backup contra o marcador (integridade, contadores e
journal), restaura os dois triggers na mesma transação em que grava auditoria
com o mesmo token e consome o marcador. Se o journal ficou incompleto, ela
restaura a proteção, grava auditoria e ainda falha fechado para decisão manual;
nunca declara sucesso de upgrade parcial. A auditoria é idempotente por token.

O startup normal continua falhando fechado e **não** prepara o histórico sozinho.

## 3. Matriz validada

Todos os testes usam `std::env::temp_dir()` com diretórios únicos e removem
apenas os próprios arquivos temporários.

| Cenário | Resultado |
|---|---|
| Banco vazio → 24 | journal `1..24`, tabelas esperadas, sem tabela de auditoria de compatibilidade, `integrity_check=ok` |
| `1 → 24` com dados legados | `employees.status`, `is_active` e nomes preservados |
| `21 → 22` | `plan_id` nulo em proposta legada, índice `idx_chat_department_proposals_plan` criado |
| `22 → 23` com histórico | sem preflight: falha `append-only`; com preflight explícito: backfill determinístico `inst-a`, índice `uq_companies_id_installation`, triggers de UPDATE e append-only restaurados, auditoria única |
| `22 → 23` com órfão | `installation_id = ''`; leitura escopada não retorna a linha; UPDATE direto negado |
| Interrupção do preflight antes do marcador | backup íntegro, triggers intactos, journal `1..22`, nenhuma auditoria; startup não é bloqueado por marcador |
| Interrupção do preflight após o marcador | startup falha fechado; recuperação explícita restaura triggers e consome marcador; auditoria única por token; journal completo só é declarado quando `1..24` |
| Backup do preflight corrompido/diferente do marcador | recuperação abortada, marcado preservado, triggers e auditoria inalterados |
| Compatibilidade 001 interrompida antes do `COMMIT` | nenhum DDL/checksum/auditoria confirmados; backup íntegro |
| `journal 22` sem `plan_id` | validação no startup falha fechado antes de aplicar 23/24; nenhum backup criado |
| `plan_id` pré-existente na 022 | migrations não idempotentes falham fechadas; journal permanece `1..21` |
| Índice parcial correto na 022 | `IF NOT EXISTS` permite retomada segura até `1..24` |
| Índice com nome correto e definição errada | validação estrutural falha fechado antes de 23/24 |
| Interrupção antes do commit | linha `success=0` na 023 → startup falha fechado, sem backup; retomada explícita remove somente a linha suja e completa `1..24` |
| Integridade incremental | `integrity_check=ok` após cada versão de 1 a 24 |
| Upgrade real `d42d7e1` → 24 | diagnóstico elegível, backup verificado, DDL fixo, auditoria, dados preservados |
| Checksum desconhecido / schema inconsistente / journal ausente | falha fechada antes de qualquer backup ou escrita |
| Isolamento A/B | leituras e escritas de A sobre B negadas pela aplicação |
| Duas empresas na mesma instalação | regras de mesma empresa permanecem válidas |
| INSERT/UPDATE entre instalações | triggers bloqueiam escopo **incoerente**; ver limitação abaixo |
| Configuração sem `installation_id` com duas instalações | `ambiguidade de identidade`, TOML não sobrescrito, nenhuma instalação apagada |

## 4. FKs compostas — avaliação (sem implementação)

A migration 023 cria:

```sql
CREATE UNIQUE INDEX uq_companies_id_installation ON companies(id, installation_id);
```

Avaliação:

- o índice existe e contém exatamente `id, installation_id` (validado por
  `pragma_index_info` em teste);
- `id` já é `PRIMARY KEY`, então o índice é relevante apenas como preparação
  para uma FK composta `(company_id, installation_id)`;
- as FKs atuais, inclusive em `employee_tool_grants`, continuam sendo de
  **coluna única** (`pragma_foreign_key_list`), o que é consistente com o
  schema legado e com todas as operações existentes;
- SQLite não permite `ALTER TABLE ... ADD CONSTRAINT FOREIGN KEY`; trocar FKs
  existentes por compostas exigiria **reconstruir tabelas legadas**, com risco
  de perda de dados, quebra de triggers e incompatibilidade com bancos antigos;
- migrations publicadas não podem ser reescritas.

**Decisão:** não implementar FKs compostas nesta revisão. O índice é mantido
como garantia de unicidade e ponto de preparação; a autoridade de isolamento
continua sendo o filtro `installation_id = ?` da aplicação, com triggers como
defesa em profundidade. Qualquer mudança referencial futura exige novas
migrations aditivas e testes de regressão completos.

## 5. Limitação de segurança dos triggers

Os triggers das migrations 023/024 validam **consistência interna da tupla**
(employee → position → department → company → installation). Eles **não**
autenticam o chamador: um processo com acesso direto ao arquivo SQLite e que
conheça todos os IDs pode gravar uma tupla completa de outra instalação. Isso
foi verificado explicitamente em teste e está registrado como risco residual.

Consequência: não afirme que o banco impede isolamento sozinho. A aplicação
deve continuar filtrando todas as leituras e escritas por `installation_id`.

## 6. Riscos residuais

- Bancos `d42d7e1` ainda exigem decisão explícita e backup; ver
  [`MIGRATION-001-COMPATIBILITY.md`](MIGRATION-001-COMPATIBILITY.md).
- Upgrade com histórico exige o preflight explícito; sem ele, a 023 falha.
- O validador de startup cobre estruturas críticas de 006, 22, 23 e 24, mas
  não é um reparador geral. Outras migrations aditivas interrompidas podem
  exigir recuperação manual do journal; o procedimento é backup, diagnóstico e
  decisão explícita — nunca apagar o banco.
- Um marcador de preflight deixado por encerramento anormal bloqueia o startup
  até a recuperação explícita. Isso é intencional: o banco não fica exposto sem
  os triggers append-only.
- Existem helpers `pub(crate)` sem filtro por `installation_id` em repositórios
  (`*_unrestricted`, `find_by_id`, variantes não escopadas) e um helper órfão em
  `src-tauri/src/commands/employee.rs`. Eles não são alcançáveis pelos comandos
  Tauri atuais, mas exigem atenção em revisões futuras: apenas as variantes
  `*_in_installation`, `*_with_scope` e `*_as_owner` devem ser usadas em rotas.
- Nenhum teste cobre concurrent writes multi-processo além do
  `PRAGMA data_version` usado nos reparos.
- Nenhuma validação foi feita contra o banco real; esta é uma auditoria de
  código e de bancos temporários.
