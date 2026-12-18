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

## Revisão do responsável na execução (issue #158)

Quando uma execução exige revisão, o gateway do executor produz o
`awaiting_approval` de verdade: o trabalho bem-sucedido transiciona
`working` → `awaiting_approval` (origem `executor`) e o resultado
fica retido de forma durável em `employee_execution_reviews`
(migration 037) — sem evento assinado `executed` e sem entrega ao
chamador, que recebe apenas o recibo de aguardando revisão.

A decisão do responsável (proprietário, nesta camada) resolve a
revisão e a trilha na mesma operação:

- **Aprovação:** grava o evento assinado `executed` na decisão (com
  o digest antes/depois persistido na retenção), transiciona
  `awaiting_approval` → `working` (origem `owner`) → `available`
  (origem `executor`) e o conteúdo retido passa a entregável.
- **Recusa:** grava o evento assinado `denied` com o motivo da
  decisão (o trabalho executou bem; quem nega a entrega é a
  decisão), transiciona `awaiting_approval` → `available` e o
  conteúdo retido nunca é entregue.

A decisão revalida o estado cadastral e operacional: funcionário
suspenso, desligado ou inativo durante a espera encerra a revisão
pelo sistema (fail-closed, sem entrega, com evento `denied`
correspondente) — aprovação tardia não ressuscita o resultado. A
fila genérica de estados não fura a revisão: com revisão pendente,
sair de `awaiting_approval` para `working`/`available` é rejeitado
pelo backend e pelo banco; decidir pela fila resolve a revisão.

O vínculo entre o evento assinado e a revisão é conferido por
inteiro — tarefa, credencial do funcionário, desfecho e digest de
payload — na retomada da decisão, na conclusão e na entrega; a
migration 037 repete a conferência para o estado `approved`.
Evento de outra tarefa ou com digest divergente nunca entrega: a
revisão é encerrada pelo sistema, sem entrega. Se a delegação
vinculada não sustenta a conclusão da decisão — concluída ou
cancelada durante a espera, fora do escopo da empresa da revisão
ou não localizada —, a revisão também é encerrada pelo sistema,
com o motivo registrado nomeando a causa.

Transferência entre empresas durante a espera (issue #57) tira a
revisão de escopo: a revisão pertence à empresa de origem e o
resultado retido nunca é entregue na nova empresa. A transferência
não é bloqueada por uma revisão pendente: na própria transação,
as revisões ativas tiradas de escopo — a do funcionário
transferido e as delegadas por ele — são encerradas pelo sistema,
fail-closed e sem entrega, liberando cada funcionário revisado
na empresa atual. A liberação do encerramento não depende do elo
de delegação: quando a delegação não sustenta a saída ou saiu de
escopo, a transição de liberação é registrada sem vínculo, para
nenhum funcionário ficar preso em `awaiting_approval` sem saída
registrada. Estados fora de escopo preexistentes são curados da
mesma forma na decisão e na recuperação.

Na recuperação pós-reinício, funcionário com revisão pendente no
escopo permanece em `awaiting_approval`: a revisão continua
decidível e o resultado retido não é entregue nem apagado.
Decisão interrompida antes do evento assinado volta a pendente;
com o evento já gravado, a recuperação conclui a decisão
registrada nele, desde que o vínculo confira e a delegação
sustente a conclusão — caso contrário, encerra a revisão pelo
sistema. Revisão ativa fora de escopo é encerrada pelo sistema
com o funcionário liberado na empresa atual, inclusive quando o
encerramento aconteceu em uma recuperação anterior. Nenhuma
revisão aborta a inicialização, qualquer que seja o estado da
revisão, da delegação ou do escopo. Cadastro inativado com o
aplicativo fechado encerra a revisão pelo sistema e desliga o
funcionário.

## Bloqueio e recuperação

- `ensure_can_work` é o bloqueio aplicado antes de qualquer execução:
  suspenso, desligado, aguardando aprovação ou cadastralmente inativo
  não executam.
- Na inicialização da Tina, `recover_after_restart` encerra execuções
  interrompidas (`working`/`awaiting_approval` → `available`, origem
  `recovery`; → `terminated` se o cadastro foi inativado com o app
  fechado). Suspensos permanecem suspensos: a recuperação nunca
  desbloqueia quem estava bloqueado. A exceção é a revisão de
  execução pendente no escopo (issue #158): o funcionário
  permanece em `awaiting_approval` e a revisão continua decidível,
  conforme a seção acima. Revisão fora de escopo é encerrada pelo
  sistema com o funcionário liberado, sem abortar a inicialização.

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

- Decisão por superior autenticado (além do proprietário): a
  cadeia resolve o responsável, mas quem decide nesta camada é o
  proprietário na tela de supervisão.
- Presença em tempo real: o estado é persistido e derivado do
  histórico; indicadores "ao vivo" são camada de apresentação.
