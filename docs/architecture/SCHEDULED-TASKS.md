# Tarefas programadas (issues #26 e #30, etapa núcleo)

## O que foi entregue

A Tina ganhou uma agenda local persistente de tarefas programadas
(migration `046_tarefas_programadas.sql`, tabelas `scheduled_tasks` e
`scheduled_task_runs`), com tela própria ("Tarefas programadas", na
navegação principal), comandos IPC restritos à sessão do proprietário e
histórico de ocorrências consultável na própria tela.

Esta é a etapa núcleo: persistência, agendamento, reivindicação
(claim) idempotente das ocorrências vencidas e histórico. As issues
#26 e #30 seguem abertas (referência, sem fechamento): o disparo para
o agente é o próximo passo, descrito em "Limite honesto" abaixo.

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
6. "Verificar vencidas agora" força a verificação das ocorrências
   vencidas; com a tela aberta ela também roda automaticamente a
   cada minuto. O "Histórico de execuções" lista cada ocorrência
   reivindicada ou perdida, com horário previsto e motivo quando
   houver.

Somente o proprietário, com a sessão desbloqueada, cria, pausa,
retoma, remove e verifica tarefas. Tarefa programada não herda
privilégio de ninguém e não contorna aprovações nem permissões.

## Tipos de agendamento

- **Uma vez**: data e horário únicos. Depois de reivindicada (ou de
  perdida além da tolerância), a tarefa encerra como concluída.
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

## Ocorrência perdida vira `skipped`, sem catch-up

Com o app fechado ou o PC desligado, nada executa: não há serviço em
segundo plano nem execução retroativa. Ao reabrir, cada ocorrência
vencida há mais de 30 minutos é registrada no histórico como
`skipped` (perdida), com o motivo, e o agendamento avança para a
próxima ocorrência futura. Nada é declarado executado sem ter sido,
e não há catch-up silencioso do trabalho acumulado.

## Tarefa pausada não dispara

Tarefa pausada não é reivindicada nem gera registro de perda: o
horário passa em silêncio. Ao retomar, a próxima ocorrência é
recalculada a partir do momento da retomada.

## Limite honesto desta etapa

O disparo para o agente ainda não existe. Nesta etapa, a ocorrência
reivindicada fica `queued`, aguardando disparo: nenhuma conversa ou
execução do funcionário designado é criada, e nada é simulado como
concluído. O próximo passo é ligar a ocorrência `queued` ao executor
existente, respeitando aprovações e revalidando o funcionário
designado no momento do disparo. Até lá, a agenda serve para
programar, reivindicar e auditar ocorrências — não para executar o
trabalho sozinha.

## Follow-ups conhecidos

- Tick global de verificação com o app aberto em qualquer tela (hoje
  a verificação automática roda com a tela de tarefas aberta, além do
  botão manual); ele acompanha o passo do disparo.
- Revalidar funcionário ativo no disparo: funcionário desativado após
  a criação ainda recebe claim `queued` nesta etapa.
- Rotular o fuso do campo de data/hora da tarefa única, que usa o
  fuso do PC na entrada, enquanto diária/semanal são horário de
  parede de São Paulo.

Refs #26, Refs #30.
