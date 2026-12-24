# Comando Central — visão por organização

A primeira entrega da issue #35 acrescenta ao Comando Central uma tabela de supervisão por organização. O chat principal continua sendo a tela inicial; o Comando Central é uma área separada.

## Fonte dos dados

A tabela é montada no frontend a partir dos comandos Tauri já autorizados:

- `list_companies`: organizações da instalação autenticada e seus estados cadastrais.
- `list_employee_directory`: funcionários e seus vínculos organizacionais, incluindo nome do superior direto e estado cadastral ativo/inativo.
- `list_company_operational_states`: estado operacional persistido de cada funcionário, por organização, incluindo a elegibilidade cadastral do snapshot.

A UI não cria nem altera organizações, departamentos ou funcionários. A autorização e o isolamento continuam no backend, que deriva a instalação da sessão do proprietário.

## Semântica exibida

- **Organização:** nome persistido da empresa.
- **Diretor IA:** funcionário sem superior direto na hierarquia persistida, quando há exatamente um. Se houver mais de um, a tabela informa a quantidade de responsáveis; se não houver, informa que não foi identificado. A interface não escolhe arbitrariamente um diretor.
- **Crítico:** empresa suspensa.
- **Atenção:** empresa inativa; funcionário cadastralmente ativo sem snapshot operacional; divergência entre cadastro ativo e snapshot; equipe sem nenhum funcionário cadastral e operacionalmente ativo; ou funcionário ativo aguardando aprovação, suspenso ou em estado desconhecido.
- **OK:** empresa ativa, com ao menos um funcionário cadastral e operacionalmente ativo, e todos os funcionários ativos têm estado operacional conhecido como disponível ou trabalhando. Funcionários inativos ou desligados não são contados como equipe ativa; um desligado não gera alerta isoladamente quando ainda existe equipe ativa.
- **Sem equipe:** organização sem funcionários cadastrados. Se há cadastros, mas nenhum funcionário ativo em operação, o status é Atenção.
- **Última atualização:** maior instante `stateSince` retornado pelo backend para os funcionários daquela organização. Sem evento retornado, a UI mostra `Sem registro`.

Os rótulos são um resumo operacional inicial, não um diagnóstico de saúde da empresa.

## Limites desta etapa

Esta entrega não implementa filtros, gráficos, árvore organizacional completa, tarefas, delegações ou atividade em tempo real. Também não cria indicadores sintéticos nem inventa atualização quando o backend não fornece um registro. A navegação direta para chats individuais e a árvore multinível permanecem no escopo das etapas relacionadas (#76, #77 e #81).
