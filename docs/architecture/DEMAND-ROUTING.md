# Roteamento de demanda — consulta de funcionário apto (issue #34, etapa inicial)

Dada uma demanda com habilidades requeridas declaradas, a Tina responde
quem pode recebê-la agora naquela empresa. É uma **consulta somente
leitura**: ela não cria delegação, não muda estado operacional e não
concede permissão. Delegar continua sendo o fluxo da delegação
controlada (issue #24), com autorização própria; na tela de supervisão,
o resultado apenas pré-seleciona o recomendado no formulário, e a
delegação só acontece pela confirmação desse formulário.

Esta etapa é um recorte da issue #34 (**Refs #34**, sem fechar a
issue): entrega a consulta de rota com competências e carga. Criação
dinâmica de funcionários, catálogo de modelos, contratação e
desligamento automáticos e roteamento automático sem confirmação do
proprietário **não** fazem parte desta etapa.

## Quem pode chamar

- A consulta é **somente do proprietário** da instalação
  (`owner_route_demand`, operação de leitura): a sessão do
  proprietário é exigida antes e depois da consulta, e com a sessão
  trancada a consulta é recusada.
- Funcionários e diretores não têm acesso a esta consulta nesta etapa;
  não há comando para eles.
- Erros chegam à tela sanitizados, sem detalhe interno de banco ou de
  arquivos.

## O que a consulta recebe e devolve

Entrada: a empresa, um departamento opcional e as habilidades
requeridas (pelo menos uma, no máximo 20, sem duplicidade — a
primeira ocorrência manda na ordem). Roteamento sem competência
declarada não escolhe ninguém no escuro: quem chama declara o que a
demanda exige.

Saída: a lista de funcionários aptos em ordem determinística (abaixo),
com cargo, departamento, supervisor direto (quando houver na mesma
empresa), estado operacional, habilidades casadas com a versão
publicada vinculada e carga atual; o primeiro da lista é o
recomendado. Sem nenhum apto, a resposta diz isso explicitamente, com
o motivo: habilidade requerida não publicada nesta empresa, ninguém
com todas as habilidades requeridas publicadas e vinculadas, ou quem
tem as habilidades está impedido (com os impedimentos nomeados). Não
existe lista vazia muda.

## Quem é considerado apto

A aptidão integra o que já existe, sem estrutura nova nem migration:

- **Competência comprovada**: habilidade publicada (biblioteca da
  issue #39) e vinculada ao funcionário, na mesma empresa. Habilidade
  descontinuada ou só publicada em outra empresa não conta.
- **Cadeia ativa**: funcionário, cargo, departamento e empresa ativos.
  Com o filtro de departamento, só entra quem está naquele
  departamento.
- **Estado operacional que permite execução** (issue #61): disponível
  ou trabalhando. Suspenso, desligado e aguardando aprovação são
  impeditivos.

## Ordenação determinística

Os aptos são ordenados sempre pela mesma regra, sem aleatoriedade:

1. disponível antes de trabalhando;
2. menor carga atual — delegações controladas não finais (issue #24)
   em que o funcionário é o delegado, nesta empresa e instalação;
3. nome;
4. identificador.

A carga nunca exclui ninguém; ela só desempata. A mesma consulta sobre
os mesmos dados devolve sempre a mesma ordem e o mesmo recomendado.

## Isolamento entre empresas

- A empresa consultada precisa pertencer à instalação; empresa fora
  da instalação (ou inexistente) é recusada como não autorizada, sem
  revelar o que existe fora.
- Funcionário, habilidade e carga são filtrados pela empresa
  consultada (e a carga também pela instalação): habilidade publicada
  só em outra empresa volta como "não publicada nesta empresa", sem
  vazar vínculo, e funcionário de outra empresa nunca aparece.
- O supervisor exibido é apenas informação da lista, quando ele está
  na mesma empresa; a exibição não checa se o supervisor está ativo e
  não afeta a aptidão de ninguém.

## Decisões conscientes desta etapa

- **Leitura sem registro de auditoria**: por ser uma consulta somente
  leitura do proprietário, coerente com as demais leituras dele, ela
  não grava evento de auditoria. A auditoria prevista na issue #34
  diz respeito a criação, aprovação e desligamento, que estão fora
  deste recorte.
- **Estado operacional desconhecido**: se o último estado persistido
  de um funcionário não for um valor reconhecido, a consulta o trata
  como disponível quando o cadastro está ativo. Na prática o guard da
  migration 031 restringe os valores gravados, então esse caminho é
  apenas defensivo para dado legado ou escrita direta no banco.
- **Opções de habilidade na tela**: o painel monta as opções a partir
  da biblioteca de habilidades filtrada na interface, mas o backend
  revalida publicação e empresa na consulta; a interface não é a
  autoridade sobre competência.

## Limites do recorte (o que ainda falta na #34)

- Nenhuma ação automática a partir da consulta: sem criação dinâmica
  de funcionário quando não há candidato, sem contratação ou
  desligamento, sem delegação automática.
- Sem catálogo de modelos nem escolha de modelo por demanda nesta
  etapa.
- Sem acesso de funcionários ou diretores à consulta; só o
  proprietário.
- A carga considera apenas delegações controladas não finais; não é
  uma medida geral de ocupação ou de custo.
