# ADR 0005 — RH e contratação de agentes de IA

**Estado:** implementação incremental, sujeita à aprovação do proprietário.
**Requisitos:** R-3, R-4, R-5.8, R-7.2, R-10.3 e R-11.
**Origem:** decisão do proprietário de que Tina identifique necessidades de contratação e utilize ferramentas de RH para o contrato e a escolha de IA.

## Decisão

A Tina deve tratar contratação como um processo, não como um cadastro isolado. Um agente é um funcionário de IA; o contrato é um documento operacional interno, não um vínculo trabalhista humano.

1. Identificar necessidade concreta e consultar agentes/cargos existentes antes de criar.
2. Propor cargo, organização, departamento, hierarquia, atribuições e justificativa. Aprovação cria o cargo, não o funcionário. Por padrão, um cargo novo não concede permissões extras.
3. Elaborar perfil e contrato operacional: identidade, especialidade, responsabilidades, objetivos verificáveis, supervisor, limites, ferramentas autorizadas, acesso a dados, modelo, orçamento e critérios de revisão.
4. Consultar o catálogo de modelos NVIDIA NIM autorizado pela instalação. Excluir modelos indisponíveis ou incompatíveis. Avaliar candidatos nas mesmas tarefas sintéticas, com critérios definidos antes do teste. Registrar resultados observados de qualidade, latência, capacidade de ferramentas e custo quando conhecido. Nunca tratar preço estimado ou pontuação inventada como medição.
5. Preparar proposta de contratação com evidências, alternativas, contrato e limites. Se nenhuma opção satisfizer os requisitos, registrar bloqueio; não contratar com modelo provisório.
6. Somente após autorização explícita, persistir funcionário, contrato versionado e configuração do modelo, com auditoria e isolamento. Permissões de ferramenta continuam aplicadas no backend; o contrato não concede acesso por si só.

## Estado após a integração das PRs #73 e #74

- Tools de RH e acesso no chat: `create_department`, `create_organization`, `create_position`, `generate_contract`, `assign_tool`, `revoke_tool`, `assign_app` e `revoke_app`. Todas passam por proposta persistida, autorização do proprietário, auditoria e revalidação de escopo.
- A criação de cargo não cria funcionário nem concede permissão; a minuta aprovada não contrata nem escolhe modelo. `lifecycle_status` é a fonte autoritativa e `status` permanece como espelho legado.
- Consulta ao catálogo NVIDIA e avaliação sintética existem no backend (`nvidia_models` e `nvidia_evaluate_model`) com chave do cofre, mas não possuem UI nem seleção automática de modelo; `lookup_demo` é simulada e `cost` é `None`.
- O executor experimental `run_employee` executa apenas leitura autorizada de cargos do próprio departamento; não há dispatcher de ações nem verificação de acesso por ferramenta em chamados futuros.
- Ainda pendem: contratação efetiva com persistência atômica, avaliação real de modelos com critérios prefixados e custo conhecido, UI para catálogo/avaliação e validação manual na janela Tauri.
- A integração original foi feita por merge sem rebase nem force push do head `9db4694` da PR #73 na branch da PR #74. Esse trabalho foi depois incorporado à PR #140 (`feat/pilha-b-contexto-rh-main`), que integra a pilha B sobre a `main` atual como etapa incremental (decisão D4); as PRs #73/#74 são substituídas por ela e fecham após o merge.

## Validação

Testar iniciativa sem comando literal, cargo sem aprovação, aprovação e recusa, repetição, duplicidade, escopo e departamento arquivado. Antes de liberar contratação, testar catálogo indisponível, ausência de evidências, modelos incompatíveis, custo desconhecido, persistência atômica e ausência de privilégios implícitos. Validação nativa Windows e NVIDIA permanece necessária.

## Aplicativos e ferramentas atribuíveis (decisão posterior)

A Skill ensina o procedimento de RH; ferramentas executam operações; aplicativos agrupam ferramentas disponíveis. Nesta etapa, RH inclui create_position. Ferramentas de criação de organização/departamento e administração de acessos permanecem centrais. Concessão de pacote é uma fotografia das ferramentas delegáveis no momento da autorização; revogar uma ferramenta remove seu acesso mesmo se recebida pelo pacote. Uma concessão é limitada ao funcionário, organização e departamento; mudança de escopo invalida o acesso anterior. A Tina pode iniciar propostas de atribuição ou revogação; nesta fase a confirmação é do proprietário. O backend nega por padrão e não concede autoridade administrativa. O executor experimental `run_employee` já está integrado apenas para leitura autorizada de cargos do próprio departamento, com perfil NVIDIA aprovado revalidado na execução; a concessão continua representando acesso configurado, não autoridade administrativa. Antes de habilitar execução ampla por funcionários, o dispatcher deve aplicar o verificador de acesso e a política específica da ação a cada chamada. Contrato e avaliação reais de modelos permanecem pendentes.
