# Compatibilidade explícita com a `001_initial.sql` histórica

## 1. O que aconteceu

Existem duas versões publicadas da migration `001_initial.sql`:

| Versão | Origem | Diferença real |
|---|---|---|
| `d42d7e1` | banco legado real | **sem** `departments.status`, `idx_departments_status`, `positions.status`, `idx_positions_status` |
| `e5c070c` (`HEAD`/`origin/main`) | código atual | **com** as quatro estruturas acima |

`HEAD` e `origin/main` já contêm a versão `e5c070c`. Não existe divergência
`origin/main` × `main` a ser resolvida; a divergência é histórica, entre o SQL
que foi aplicado em bancos antigos e o SQL incorporado no binário atual.

Nenhuma migration posterior (002–024) readiciona essas colunas/índices. Um
banco `d42d7e1` que apenas tenta iniciar com o binário atual falha com
`VersionMismatch(1)` — corretamente, porque o schema e o checksum não batem.

## 2. Checksums

O SQLx 0.8.6 calcula SHA-384 **somente sobre os bytes exatos da SQL**
(`Migration::new(...).checksum`). Versão, descrição e tipo não entram no
digest. Por isso `LF` e `CRLF` produzem hashes diferentes mesmo com o mesmo
conteúdo lógico.

| SQL | Checksum SHA-384 |
|---|---|
| `d42d7e1` em LF (fixture) | `131f65b5c370e596b42c3e6d3a2ce14ae3b611dce158a2591f56a5aaac14df7efb8d52303839a686b0b8b214d32bc93d` |
| `d42d7e1` em CRLF | `f8629ed15f252dad17be2e14ff87dceda767bfa5cb3598abeb47ce070f76e9359b3de2dba88253c4e368bfd3df1ed860` |
| `e5c070c` em LF | `98375c33…` |
| `e5c070c` em CRLF (disco Windows) | `c11488aa…` |

Os bytes exatos do legado estão preservados em
`src/tests/fixtures/001_initial_d42d7e1.sql` (10.822 bytes, 258 `\n`, 0
`\r\n`). A fixture é usada por `include_str!` na biblioteca de compatibilidade
e validada por teste com SHA-384.

### Drift de EOL × divergência semântica

- **Drift de EOL (`LF` ↔ `CRLF`)**: o conteúdo SQL é o mesmo; a ferramenta
  `repair_migration_checksums` pode normalizar o checksum, com backup e
  auditoria.
- **Divergência semântica (`d42d7e1` → `e5c070c`)**: colunas e índices foram
  acrescentados. O checksum `131f65b5…` **não** é variante de EOL do SQL atual.
  O reparo LF/CRLF recusa essa diferença antes de criar backup ou gravar.

## 3. Estratégia adotada

A migração de um banco `d42d7e1` é **explícita, auditável e forward-only**:

1. **Não editar** `migration/001_initial.sql` nem qualquer migration 002–023.
   Changelog de migrations publicadas é imutável.
2. **Não normalizar checksum automaticamente** no startup. O caminho normal
   continua rigoroso e falha fechado.
3. **Diagnóstico somente leitura** (`diagnose`) classifica o banco em:
   `Current`, `SemanticDivergenceEligible`, `SchemaAlreadyCompatible`,
   `SchemaInconsistent`, `UnknownChecksum`, `MissingJournal`,
   `MissingVersion1`. Somente os dois estados elegíveis prosseguem.
4. **Confirmação literal** do operador:
   `APLICAR-COMPATIBILIDADE-001-COM-BACKUP-VERIFICADO`.
5. **Backup verificado** com `VACUUM INTO` em
   `<pasta-do-banco>/backups/migration-001-compat-<nanos>.db`, validando
   `integrity_check`, contadores de todas as tabelas e o journal antes da
   escrita.
6. **DDL fixo e revisado** (`compat-001-status-columns-v1`), nunca aceito do
   operador:
   - `ALTER TABLE departments ADD COLUMN status TEXT NOT NULL DEFAULT 'active' CHECK (...)`;
   - `CREATE INDEX IF NOT EXISTS idx_departments_status ON departments(status)`;
   - `ALTER TABLE positions ADD COLUMN status TEXT NOT NULL DEFAULT 'active' CHECK (...)`;
   - `CREATE INDEX IF NOT EXISTS idx_positions_status ON positions(status)`.
7. **Transação única `BEGIN IMMEDIATE`**: revalida `data_version`, contadores,
   journal e classificação; aplica somente o DDL ausente; grava a attestation;
   normaliza o checksum da versão 1 para o valor incorporado; `COMMIT`.
8. **Validação pós-commit**: `diagnose` precisa retornar `Current`, com o
   checksum esperado, e exatamente uma linha de auditoria.
9. O upgrade das migrations 2→24 continua sendo feito pela inicialização
   normal, sem intervenção extra.

## 4. Auditoria

`tina_legacy_001_compatibility_audit` é append-only (triggers proibem
`UPDATE`/`DELETE`). Cada linha registra: checksum antigo e novo, identificador
do DDL, estruturas aplicadas, caminho do backup, `integrity_check` antes da
mutação, contadores e journal anteriores, operador, motivo/ticket e a
confirmação literal.

A tabela não é criada no startup normal: ela só aparece quando a
compatibilidade explícita foi executada. Isso evita registrar "reparo" que não
aconteceu.

## 5. Ferramenta

Diagnóstico (somente leitura):

```powershell
cargo run --example upgrade_legacy_001 -- "C:\caminho\para\tina.db"
```

Aplicação (somente após backup externo e decisão do operador):

```powershell
cargo run --example upgrade_legacy_001 -- "C:\caminho\para\tina.db" `
  --apply `
  --operator "nome-do-operador" `
  --reason "TICKET-123" `
  --confirm "APLICAR-COMPATIBILIDADE-001-COM-BACKUP-VERIFICADO"
```

A ferramenta nunca é chamada por `Database::open`. Ela não aceita SQL
fornecido pelo operador, não apaga tabelas, não recria o banco e não mexe em
`tina.toml`, WAL/SHM ou cofre de credenciais.

## 6. Evidências automatizadas

`src/tests/legacy_001_compat.rs` usa a fixture byte-exata e cobre:

- SHA-384 publicado da fixture e não equivalência com o checksum atual;
- startup rigoroso rejeitando o legado sem criar backup nem gravar auditoria;
- recusa de confirmação literal incorreta sem efeitos;
- aplicação completa com backup verificado, DDL aplicado, checksum normalizado,
  dados preservados (`installations`, `employees`, `departments.status`,
  `positions.status`) e journal `1..24`;
- `SchemaAlreadyCompatible`: somente normalização de checksum, sem DDL
  duplicado;
- `UnknownChecksum` e `SchemaInconsistent`: falha fechada antes do backup;
- `MissingJournal`: falha fechada, sem escrita;
- auditoria append-only e `integrity_check` do banco e do backup;
- interrupções simuladas após backup, antes do `COMMIT` e após o `COMMIT`:
  a transação é atômica — DDL, normalização de checksum e auditoria aparecem
  juntos ou não aparecem; o backup permanece íntegro.

## 7. Limitações e riscos residuais

- A compatibilidade cobre **somente** o par de checksums conhecidos
  (`d42d7e1` LF/CRLF). Qualquer outro valor é rejeitado e exige diagnóstico
  manual.
- Se o schema já foi parcialmente alterado por terceiros, o estado
  `SchemaInconsistent`/`SchemaAlreadyCompatible` exige decisão humana; o
  código não "adivinha" DDL ausente.
- A normalização do checksum é uma decisão explícita: ela afirma que o schema
  agora corresponde ao SQL `e5c070c`. Isso é auditado, mas continua sendo uma
  mutação do journal — por isso depende de backup verificado e attestation.
- **Nenhum banco real foi lido ou alterado** nesta auditoria. A ferramenta foi
  validada apenas em diretórios temporários. A aplicação em produção depende
  de autorização explícita posterior.
- A dívida original permanece registrada: migrations publicadas não podem ser
  reescritas; estratégias futuras devem continuar forward-only e auditáveis.
