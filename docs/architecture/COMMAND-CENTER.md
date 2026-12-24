# Comando Central — visão por organização

A primeira entrega da issue #35 acrescenta ao Comando Central uma tabela de supervisão por organização. O chat principal continua sendo a tela inicial; o Comando Central é uma área separada.

## Fonte dos dados

A tabela é montada no frontend a partir dos comandos Tauri já autorizados:

- `list_companies`: organizações da instalação autenticada e seus estados cadastrais.
- `list_employee_directory`: funcionários e seus vínculos organizacionais, incluindo o nome do superior direto.
- `list_company_operational_states`: estado operacional persistido de cada funcionário, por organização.

A UI não cria nem altera organizações, departamentos ou funcionários. A autorização e o isolamento continuam no backend, que deriva a instalação da sessão do proprietário.

## Semântica exibida

- **Organização:** nome persistido da empresa.
- **Diretor IA:** funcionário sem superior direto na hierarquia persistida, quando há exatamente um. Se houver mais de um, a tabela informa a quantidade de responsáveis; se não houver, informa que não foi identificado. A interface não escolhe arbitrariamente um diretor.
- **Status:** `Crítico` quando a empresa está suspensa; `Atenção` quando a empresa está inativa, falta estado operacional de algum funcionário ou há funcionário aguardando aprovação/suspenso; `OK` quando há equipe e todos os estados registrados estão disponíveis/trabalhando; `Sem equipe` quando a organização não possui funcionários.
- **Última atualização:** maior instante `stateSince` retornado pelo backend para os funcionários daquela organização. Sem evento retornado, a UI mostra `Sem registro`.

Os rótulos são um resumo operacional inicial, não um diagnóstico de saúde da empresa. Funcionários desligados não geram alerta por si só: desligamento concluído é um estado cadastral/operacional legítimo.

## Limites desta etapa

Esta entrega não implementa filtros, gráficos, árvore organizacional completa, tarefas, delegações ou atividade em tempo real. Também não cria indicadores sintéticos nem inventa atualização quando o backend não fornece um registro. A navegação direta para chats individuais e a árvore multinível permanecem no escopo das etapas relacionadas (#76, #77 e #81).
