# Estado operacional e cadeia de responsabilidade (issue #61)

## Visão geral

Cada funcionário IA tem um **estado operacional** — disponível,
trabalhando, aguardando aprovação, suspenso ou desligado — derivado de
um histórico append-only de transições (`employee_operational_events`,
migration 031). Não existe coluna de estado mutável: o estado atual é
sempre a transição mais recente, e toda transição registra estado
anterior e novo, origem, motivo, ator (quando houver identidade
confiável), delegação vinculada e o responsável resolvido no instante
da transição.

O estado **cadastral** (`employees.status`: `active` | `inactive`)
continua sendo uma camada distinta. Funcionário cadastralmente inativo
não entra em estados operacionais ativos; "desligado" é o estado
operacional de quem saiu de operação. Todo o histórico é chaveado pela
matrícula permanente (`employees.id`, migration 024): transferências
de cargo/departamento e trocas de supervisor não movem nem apagam
eventos.

## Estados e transições

| Estado | Significado |
| --- | --- |
| `available` (disponível) | Apto a receber trabalho. |
| `working` (trabalhando) | Executando uma tarefa/delegação. |
| `awaiting_approval` (aguardando aprovação) | Aguardando decisão do responsável. |
| `suspended` (suspenso) | Bloqueado para qualquer execução. |
| `terminated` (desligado) | Fora de operação; volta só via readmissão. |

Transições permitidas (validadas pelo backend em
`OperationalState::can_transition_to` e impostas no banco pelo guard
da migration 031, com os mesmos pares):

- disponível → trabalhando, suspenso, desligado
- trabalhando → disponível, aguardando aprovação, suspenso, desligado
- aguardando aprovação → trabalhando (aprovado), disponível
  (rejeitado/concluído), suspenso, desligado
- suspenso → disponível (reintegração), desligado
- desligado → disponível (readmissão; exige cadastro ativo)

Saltos proibidos incluem disponível → aguardando aprovação (é preciso
estar trabalhando para pedir aprovação) e suspenso → trabalhando (a
reintegração passa por disponível). Transição para o mesmo estado é
rejeitada. Transições rejeitadas não gravam evento.

## Cadeia de responsabilidade

Quem responde por um funcionário é derivado da hierarquia
(`employees.supervisor_id`): o superior mais próximo que esteja
cadastralmente ativo e operacionalmente apto (disponível ou
trabalhando). Superiores suspensos, desligados, inativos ou aguardando
a própria aprovação são pulados; sem superior apto, a responsabilidade
recai sobre o proprietário da instalação.

- `resolve_responsibility` devolve a cadeia completa com a
  elegibilidade de cada elo, explicando por que elos foram pulados.
- Ciclos de supervisão (dados legados ou escrita direta que contorne
  a prevenção da hierarquia) não geram auto-aprovação: a cadeia
  exclui o próprio funcionário e elos já visitados, resolvendo para
  o próximo responsável válido ou para o proprietário.
- Cada transição grava o snapshot do responsável resolvido naquele
  instante (`responsible_id`) — inclusive o registro inicial e o
  backfill da migration, que resolvem a cadeia em vez de gravar o
  supervisor bruto.
- As mudanças da cadeia em si já são registradas por
  `employee_supervisor_history` (migration 005).

## Vínculo com delegações

Transições podem vincular uma delegação (`delegation_id`), desde que o
funcionário seja o delegado/executor dela e a delegação pertença à
mesma empresa (delegante resolvido pela cadeia organizacional).
Assim, delegação, execução, revisão e aprovação formam uma trilha
única:

1. execução inicia: disponível → trabalhando (origem `executor`);
2. revisão pedida: trabalhando → aguardando aprovação (origem
   `employee`);
3. aprovação: aguardando aprovação → trabalhando (origem
   `supervisor`, ator = responsável);
4. conclusão: trabalhando → disponível.

`history_for_delegation` reconstrói essa sequência por delegação.

## Bloqueio e recuperação

- `ensure_can_work` é o bloqueio aplicado antes de qualquer execução:
  suspenso, desligado, aguardando aprovação ou cadastralmente inativo
  não executam.
- Na inicialização da Tina, `recover_after_restart` encerra execuções
  interrompidas (`working`/`awaiting_approval` → `available`, origem
  `recovery`; → `terminated` se o cadastro foi inativado com o app
  fechado). Suspensos permanecem suspensos: a recuperação nunca
  desbloqueia quem estava bloqueado.

## Integridade

- Histórico append-only: triggers rejeitam `UPDATE`, `DELETE` e
  `INSERT OR REPLACE` sobre a PK.
- Continuidade e matriz: trigger exige `previous_state` igual ao
  estado derivado atual, gate cadastral, saída única de `terminated`
  e o par (anterior, novo) dentro da matriz de transições permitidas
  — escrita direta não realiza saltos proibidos, como suspenso →
  trabalhando. Sem eventos prévios, o estado inicial precisa ser o
  derivado do cadastro.
- Escopo conferido no banco: os snapshots de instalação, empresa,
  cargo e departamento precisam bater com a cadeia organizacional
  real do funcionário, a delegação vinculada precisa ser da mesma
  empresa e `responsible_id` precisa ser o responsável resolvido
  pela cadeia naquele instante. Os snapshots seguem sem FK para
  preservar a cascata do guard de identidade da migration 024; a
  validação é feita por trigger, e a recuperação após reinício
  resolve empresa/instalação pela cadeia atual, não pelo snapshot.
- Toda transição gera evento na trilha organizacional
  (`operational_state_changed`, com metadados estruturados e autoria
  do contexto transacional quando presente).
- Escopo por instalação + empresa em todas as operações: funcionário
  de outra empresa/instalação é indistinguível de inexistente.

## Fora desta camada (dependências)

- Interface (Svelte) para exibir estados e aprovar/rejeitar.
- Executor de tarefas que chama `ensure_can_work` e transiciona com
  origem `executor` (issues do executor/delegações).
- Presença em tempo real: o estado é persistido e derivado do
  histórico; indicadores "ao vivo" são camada de apresentação.
