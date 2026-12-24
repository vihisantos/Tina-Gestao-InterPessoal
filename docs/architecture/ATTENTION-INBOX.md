# Caixa de entrada unificada de atenção — etapa inicial

A issue #50 ganha uma área própria de consulta das pendências do proprietário.

## Fonte e comportamento

- Consulta o comando autenticado `chat_pending_summary`, que resolve instalação e escopo no backend.
- Apresenta as sete filas agregadas existentes: revisões de execução, funcionários aguardando aprovação, funcionários suspensos, propostas do chat, planos aguardando autorização, rascunhos de avaliação e candidatos de memória.
- O total é o total disjunto calculado pelo backend; a UI não deduplica registros por conta própria.
- Filtros são apenas agrupamentos de apresentação das filas já existentes.
- Links levam às telas canônicas de decisão; a caixa não aprova, rejeita, marca como lido ou altera registros.
- Falhas de consulta são explícitas; não substitui falha por zero.

## Limites deliberados desta etapa

O IPC atual retorna somente contagens, não itens individuais nem conteúdo de mensagens/alertas. Portanto esta etapa não simula autor, horário, texto, estado de leitura, deduplicação por item ou histórico. Aprovações e conteúdo privado permanecem nas telas de origem, protegidas pelos comandos existentes. A expansão para itens individuais exige DTOs e consultas backend específicas, autorização por fila e semântica de leitura/deduplicação antes de ser implementada.
