# Tarefas programadas (issues #26 e #30)

## O que foi entregue

A Tina ganhou uma agenda local persistente de tarefas programadas
(migration `046_tarefas_programadas.sql`, tabelas `scheduled_tasks` e
`scheduled_task_runs`), com tela própria ("Tarefas programadas", na
navegação principal), comandos IPC restritos à sessão do proprietário e
histórico de ocorrências consultável na própria tela.

Além da persistência e do claim idempotente, a ocorrência vencida é
disparada pelo caminho real existente (ver "Disparo" abaixo) e uma
execução em andamento pode ser cancelada pela tela (ver
"Cancelamento" abaixo). As issues #26 e #30 seguem abertas
(referência, sem fechamento).

## Como usar a tela

Na tela "Tarefas programadas":

1. Em "Nova tarefa", informe título e instrução (o que deve ser feito
   quando o horário chegar).
2. Em "Para quem", escolha a Tina ou um funcionário ativo da
   instalação. Funcionário de outra instalação é recusado.
3. Em "Repetição", escolha o tipo de agendamento (abaixo) e o
   horário.
4. Clique em "Criar tarefa". A tarefa aparece na "Agenda" com o
   estado e a próxima ocorrência prevista.
5. Na agenda, "Pausar" suspende os disparos e "Retomar" reativa a
   partir do momento da retomada (sem recuperar o período pausado).
   "Remover" é remoção lógica: a tarefa some da agenda, mas o
   histórico de ocorrências permanece consultável.
6. "Verificar vencidas agora" força a verificação e o disparo das
   ocorrências vencidas. Com o app aberto e a sessão desbloqueada, a
   verificação também roda sozinha a cada minuto em qualquer tela
   (tick global). Se já houver uma verificação em andamento, o botão
   avisa isso na tela em vez de dizer que nada venceu — a verificação
   em curso cobre as vencidas, sem disparar em dobro. O "Histórico
   de execuções" lista cada ocorrência com horário previsto, estado
   e motivo/resumo quando houver. Ocorrência em execução mostra
   "Cancelar execução" (ver "Cancelamento" abaixo).

Somente o proprietário, com a sessão desbloqueada, cria, pausa,
retoma, remove, verifica e cancela execução em andamento. Tarefa programada não herda
privilégio de ninguém e não contorna aprovações nem permissões.

## Limites de tamanho na criação

O backend valida o tamanho já na criação, para a tarefa não nascer
condenada a falhar no disparo:

- Título de até 120 caracteres, o mesmo teto de título de conversa
  do chat, porque o título vira nome da conversa no disparo.
- Instrução de até 2000 caracteres, o mesmo teto de tarefa da
  delegação e o limite que a tela já declara nos campos.
- Título e instrução juntos precisam caber na mensagem que o disparo
  entrega à conversa da Tina ou do funcionário, cujo limite é de
  4032 bytes (`MAX_USER_MESSAGE_BYTES`, o limite de mensagem do
  usuário do chat, derivado do orçamento de contexto). Os tetos em
  caracteres sozinhos não garantem isso com texto acentuado ou
  emoji, que ocupam mais de um byte por caractere; nesse caso a
  criação é recusada com aviso para encurtar a instrução, e nada é
  gravado. Tarefa criada antes desta validação que já esteja acima
  do limite combinado continua falhando no disparo com o motivo no
  histórico; removê-la e recriar mais curta resolve.

## Tipos de agendamento

- **Uma vez**: data e horário únicos, digitados como horário de
  parede de America/Sao_Paulo (UTC-3 fixo, sem horário de verão) —
  o campo é rotulado "Data e horário (São Paulo)" e a conversão não
  usa o fuso do PC, então 09:00 digitado é 09:00 em São Paulo
  (12:00 UTC) mesmo em um PC em outro fuso, igual à diária/semanal.
  Depois de reivindicada (ou de perdida além da tolerância), a
  tarefa encerra como concluída.
- **Todo dia**: horário do dia em America/Sao_Paulo (UTC-3 fixo, sem
  horário de verão). A próxima ocorrência é sempre o próximo dia
  nesse horário após o claim.
- **Toda semana**: dia da semana (domingo a sábado) e horário em
  America/Sao_Paulo.

Os instantes são guardados em UTC (RFC 3339) e exibidos de volta no
fuso registrado da tarefa.

## Claim idempotente

Quando a verificação encontra uma ocorrência vencida dentro da
tolerância de 30 minutos, ela é reivindicada uma única vez: a
execução nasce com estado `queued` ("aguardando disparo") e chave de
idempotência única por tarefa + horário previsto, dentro de uma
transação imediata. Repetir a verificação, ou verificações
concorrentes, nunca geram duas execuções para o mesmo horário.

## Disparo pelo caminho real

Na mesma verificação, cada ocorrência `queued` é despachada uma por
vez, desde que ainda esteja dentro da tolerância de 30 minutos a
partir do horário previsto (inclusive uma reivindicada antes de o
app fechar ou adiada porque outra conversa estava em andamento).
Além da tolerância, ela vira `skipped` com motivo em vez de executar
instrução velha muito depois do horário — a mesma política de perda
vale para ocorrência não reivindicada e para `queued`/`deferred`:

1. **Revalidação no disparo**: tarefa pausada ou removida depois do
   claim não executa; funcionário designado precisa continuar ativo
   em toda a cadeia (funcionário, cargo, departamento e empresa, na
   mesma instalação). Inválido vira `skipped` com motivo, sem
   executar nada.
2. **Transição `queued` → `running`** com `started_at`, numa
   transação imediata. Só depois dessa transição o indicador
   "Tarefa programada em execução" aparece na barra superior — nunca
   por agendamento futuro nem antes de o trabalho começar.
3. **Execução real, sem estrutura paralela**: para funcionário, a
   instrução entra como mensagem no chat dele e roda no executor
   auditado (perfil de modelo aprovado, permissões e aprovações
   valem igual); a resposta é registrada na conversa. Para a Tina, a
   instrução abre uma conversa nomeada "Tarefa programada: …" no chat
   principal; se o modelo pedir ferramenta, vira proposta/plano
   aguardando aprovação do proprietário, como numa conversa manual.
   Tarefa programada **não amplia autonomia**. Se outra conversa da
   Tina estiver em andamento, nenhuma conversa nova é criada: a
   ocorrência volta para a fila e, quando disparar, conversa e
   instrução nascem juntas, uma única vez. Se ela virar `skipped`
   sem executar, não resta conversa vazia no histórico.
4. **Desfecho no histórico**: `completed` com resumo de onde o
   resultado ficou, ou `failed` com motivo sanitizado. Se outra
   conversa estiver em andamento (a geração é uma por vez), a
   ocorrência volta para `queued` e a próxima verificação tenta de
   novo — não é falha da tarefa. Execução interrompida por
   fechamento do app vira `failed` com motivo na verificação
   seguinte, sem fingir conclusão.

O mesmo cadeado protege as decisões manuais do chat (aprovar ou
recusar proposta de departamento/organização, cancelar proposta,
aprovar ou recusar plano e retomar plano): com uma geração em
andamento, elas recusam na hora com o mesmo erro tipado de geração
ocupada e a mesma mensagem exibida, "já existe uma geração ativa",
sem decidir nada. A importação de backup é a exceção deliberada:
ela recusa com orientação própria de esperar a conversa terminar
antes de substituir a instalação.

Com a sessão do proprietário bloqueada nada dispara: o disparo exige
a mesma sessão do uso manual. Bloquear a sessão no meio de um disparo
já começado não o cancela (como numa conversa manual em andamento);
só as verificações seguintes deixam de disparar. Verificações
simultâneas (tick global e botão manual) nunca rodam ao mesmo tempo:
a segunda retorna sem despachar, marcada como "já em andamento"
para a tela avisar o proprietário, porque a primeira já cobre as
vencidas — assim nenhuma verificação marca como interrompida uma
execução longa ainda em andamento da outra.

## Ocorrência perdida vira `skipped`, sem catch-up

Com o app fechado ou o PC desligado, nada executa: não há serviço em
segundo plano nem execução retroativa. Ao reabrir, cada ocorrência
vencida há mais de 30 minutos é registrada no histórico como
`skipped` (perdida), com o motivo, e o agendamento avança para a
próxima ocorrência futura. Nada é declarado executado sem ter sido,
e não há catch-up silencioso do trabalho acumulado. O mesmo limite
vale para a ocorrência já reivindicada (`queued`) que aguardou além
dos 30 minutos, por exemplo adiada por conversa ocupada ou
reivindicada antes de o app fechar: ela também vira `skipped` com
motivo, sem executar fora do horário.

## Tarefa pausada não dispara

Tarefa pausada não é reivindicada nem gera registro de perda: o
horário passa em silêncio. Ao retomar, a próxima ocorrência é
recalculada a partir do momento da retomada.

## Limite honesto

Não há serviço em segundo plano: app fechado, PC desligado ou sessão
bloqueada significam nenhuma execução, e a ocorrência perdida além
da tolerância vira `skipped` ao reabrir. O disparo roda na janela do
app (tick global a cada minuto); ele não acorda o PC nem roda com a
Tina fechada.

## Cancelamento de execução em andamento

No "Histórico de execuções", uma ocorrência em execução (`running`)
mostra o botão "Cancelar execução" — só ela: ocorrência na fila,
concluída, falhada, perdida ou já cancelada não tem botão, e o
backend recusa cancelar qualquer uma delas sem fingir sucesso e sem
tocar o histórico. Somente o proprietário, com a sessão
desbloqueada, cancela; execução inexistente ou de outra instalação
recebe a mesma resposta de "não encontrada", sem vazar existência
nem estado.

O cancelamento usa o mesmo sinal do botão de parar do chat manual,
sem estrutura paralela:

- **Tina**: o sinal interrompe o stream da geração. A instrução fica
  registrada na conversa nomeada, sem resposta parcial fingindo
  completa e sem proposta/plano criado a partir de uma geração
  interrompida.
- **Funcionário**: o sinal interrompe a espera da inferência no
  executor auditado e barra a entrega nos pontos de controle
  seguintes. Ferramenta de leitura já em execução conclui aquele
  passo e o controle seguinte encerra; nenhuma resposta parcial é
  entregue no chat dele. O funcionário volta a disponível pelo
  gateway de sempre e o evento de auditoria registra o
  encerramento com o motivo, sem reporte de incapacidade —
  cancelar é decisão do proprietário, não falha do funcionário.

Ao clicar, o botão vira "Cancelando…" e nada é declarado cancelado
antes da confirmação: quem registra o desfecho é o disparo, quando
a geração para de verdade. O histórico ganha o estado próprio
`cancelled` ("cancelada", migration
`047_execucao_programada_cancelada.sql`, que reconstrói a tabela de
execuções preservando o histórico e amplia o `CHECK` de status da
046, imutável) — distinguível de falha comum, com o motivo
"Cancelada pelo proprietário durante a execução". Corrida com a
conclusão natural: quem termina primeiro vence. Se o trabalho
concluir antes de a geração observar o sinal, o histórico registra
`completed` e o cancelamento posterior é recusado; nenhum desfecho
já registrado é sobrescrito, e o cadeado de geração é liberado para
a próxima conversa começar.

Limite honesto: execução marcada `running` sem trabalho ativo neste
processo (por exemplo, interrompida pelo fechamento do app e ainda
aguardando a recuperação da próxima verificação) não pode ser
cancelada pela tela, porque não há geração aqui para interromper;
o backend recusa com esse motivo em vez de declarar cancelada, e a
recuperação registra o desfecho como antes.

Refs #26, Refs #30.
