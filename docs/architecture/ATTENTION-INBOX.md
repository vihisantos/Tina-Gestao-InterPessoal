# Caixa de entrada unificada de atenção — etapa inicial

A issue #50 ganha uma área própria de consulta das pendências do proprietário.

## Fonte e comportamento

- Consulta o comando autenticado `chat_pending_summary`, que resolve instalação e escopo no backend. Há uma única leitura desse resumo na tela principal: o mesmo estado alimenta o contador do menu, a Caixa e o resumo do chat, e abrir a Caixa (ou o botão Atualizar dela) reconfere por essa mesma fonte. A Caixa não busca o resumo por conta própria, então menu e Caixa nunca mostram números de consultas diferentes; se a reconferência falhar, os dois seguem com o último resumo conhecido e o aviso de falha.
- Apresenta as oito filas agregadas existentes: revisões de execução, funcionários aguardando aprovação, funcionários suspensos, propostas do chat, planos aguardando autorização, rascunhos de avaliação, contratações propostas e candidatos de memória.
- O contador (menu, Caixa e resumo do chat) é a soma de todas essas filas, incluindo as que se decidem no chat; a UI calcula o total exibido a partir das filas listadas (`pendingTotal`), para nunca contar algo que a Caixa não lista nem esconder fila listada. O rótulo acessível diz isso: "pendências aguardando sua decisão em todas as filas". No resumo do chat, o ponto ativo e o tom do selo seguem a mesma soma (`pendingTotal(summary) > 0`), nunca o campo `total` solto do resumo.
- Filtros são apenas agrupamentos de apresentação das filas já existentes, com a categoria declarada junto de cada fila em `pending.ts`; contratações propostas ficam no filtro do chat, onde o cartão de decisão mora. Nenhuma fila some em filtro nenhum sem entrar na conta da visão.
- Links levam às telas canônicas de decisão; a caixa não aprova, rejeita, marca como lido ou altera registros.
- Falhas de consulta são explícitas; não substitui falha por zero.

## Limites deliberados desta etapa

O IPC atual retorna somente contagens, não itens individuais nem conteúdo de mensagens/alertas. Portanto esta etapa não simula autor, horário, texto, estado de leitura, deduplicação por item ou histórico. Aprovações e conteúdo privado permanecem nas telas de origem, protegidas pelos comandos existentes. A expansão para itens individuais exige DTOs e consultas backend específicas, autorização por fila e semântica de leitura/deduplicação antes de ser implementada.
