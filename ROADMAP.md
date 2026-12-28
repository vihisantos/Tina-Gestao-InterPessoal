# Roadmap — Tina

**Atualizado em:** 24/12/2026  
**Base da auditoria:** branch `main`, commit `154e6697ce64bf7537fbecd452fe5e6bfb2d8e5d`.  
**Status geral:** alpha técnico avançado; MVP funcional em consolidação; distribuição Windows ainda não preparada.

Este documento acompanha o estado verificável do produto. Issues abertas podem conter partes já implementadas: o aceite depende dos critérios registrados em cada issue, da integração e dos testes, não apenas do estado do ticket.

## Princípios e decisões vigentes

- **Local-first:** a execução operacional depende do PC do proprietário e dos serviços locais necessários estarem ativos. Não prometer execução em nuvem ou trabalho com o computador desligado.
- **Autoridade máxima do proprietário:** hierarquia organiza a execução, mas não restringe o acesso do proprietário a qualquer funcionário.
- **Isolamento por instalação e empresa:** contexto, dados, credenciais e permissões não podem ser herdados implicitamente entre agentes ou organizações.
- **NVIDIA NIM:** modelo vinculado ao perfil/cargo do funcionário e administrado com aprovação do proprietário. Não implementar roteamento dinâmico por complexidade ou troca silenciosa de modelo; ver [issue #22](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/22).
- **Ações sensíveis:** autorização deve ser imposta no backend; aprovações precisam ser vinculadas à operação concreta e auditáveis.
- **Distribuição responsável:** nenhum instalador é considerado pronto antes de validar instalação limpa, atualização, persistência e preservação dos bancos existentes.
- **Tina Cloud:** é uma etapa posterior, organizada na [issue #154](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/154). Não faz parte do MVP local atual.

## Estado verificado

### Fundação implementada

- Desktop Tauri 2, frontend SvelteKit e núcleo Rust.
- Bootstrap, identidade/autenticação do proprietário e persistência SQLite/SQLx.
- Chat principal com NVIDIA NIM, streaming, histórico e cancelamento ([#21](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/21), fechada).
- Perfis de modelos por funcionário/cargo ([#22](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/22), fechada).
- Base de organizações, departamentos, funcionários, competências, ferramentas e autorização.
- Diretórios e telas iniciais de chat, pessoal, organizações, ferramentas e Comando Central.
- Execução e delegação controlada com registros recentes ([#24](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/24), ainda em evolução).

### Em andamento — não declarar concluído

| Área | Rastreamento | Resultado esperado |
|---|---|---|
| Aprovação e permissões por ferramenta | [#23](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/23) | Manifesto de ferramentas, política deny-by-default, aprovação específica e auditoria |
| Especialistas e delegação | [#24](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/24) | Tarefas delegadas, escopo autorizado, estados e retorno ao coordenador |
| Memória local | [#25](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/25) | Memória explícita, consultável, corrigível e revogável |
| Agenda e workflows | [#30](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/30) | Filas e tarefas agendadas por funcionário, com recuperação local |
| Contratação hierárquica | [#31](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/31) | Proposta, currículo, decisão do proprietário e criação idempotente |
| Organizações e departamentos | [#34](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/34) | Criação/alteração autorizada pela Tina Central, sem duplicidade |
| Comando Central | [#35](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/35) | Supervisão baseada em dados reais e acesso direto do proprietário |
| Modo privado | [#36](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/36) | Conversas e dados isolados do restante da agência |
| Chats e sessões por funcionário | [#76](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/76), [#77](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/77) | Identidade estável, sessões persistentes e histórico reabrível |
| Contexto e continuidade | [#78](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/78), [#79](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/79) | Medição honesta, snapshots com proveniência e retomada segura |
| Navegação organizacional | [#81](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/81) | Empresas → departamentos → funcionários, sem misturar contextos |
| Auditoria de PRs | [#87](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/87) | Integrar mudanças somente após revisão independente e CI |

## Plano de consolidação do MVP

O plano operacional detalhado e o checklist de execução estão em [docs/PLANO-MVP.md](docs/PLANO-MVP.md). A ordem de trabalho é:

1. **Baseline reproduzível:** sincronizar documentação com o código; executar CI e testes localmente; registrar o commit e os resultados.
2. **Fluxo mínimo utilizável:** proprietário → chat principal → NVIDIA NIM → resposta persistida → reinício → histórico recuperado.
3. **Governança mínima segura:** autorização no backend, aprovações de ferramentas e isolamento de contexto; não liberar execução autônoma sem esses controles.
4. **Ciclo organizacional demonstrável:** funcionário com cargo/competências/modelo aprovado, tarefa, delegação/escalonamento, resultado e acesso direto do proprietário.
5. **Experiência do proprietário:** navegação organizacional, sessões por funcionário e Comando Central com estados reais.
6. **Preparação de release:** resolver compatibilidade de migrations legadas, configurar bundle Windows, testar instalação/upgrade/desinstalação e preservar dados.
7. **Alpha instalável:** publicar artefato versionado somente após os gates anteriores e uma validação manual em Windows limpo.

### Bloqueadores conhecidos para distribuição

- O bundle NSIS está ativo e gera instalador como artifact de CI com checksum, mas ainda sem assinatura, sem publicador definido e sem validação em Windows limpo; portanto, ainda não há instalador distribuível publicado.
- [AGENTS.md](AGENTS.md) registra divergência histórica de checksum na migration inicial. É necessário desenhar e testar uma estratégia forward-only, com backup e decisão explícita; não editar migration publicada nem apagar/recriar banco.
- Testes de CI não substituem teste manual de instalação limpa, configuração de credenciais NVIDIA, primeira execução, reinício, atualização e recuperação.
- Não há evidência documental nesta revisão de um instalador publicado em GitHub Releases.

## Depois do MVP

- Planilhas, financeiro, briefings, reuniões, biblioteca de skills e caixa de entrada devem entrar em fases próprias, após estabilização do núcleo.
- Tina Cloud e operação de deployments pertencem à [issue #154](https://github.com/vihisantos/Tina-Gestao-InterPessoal) e devem começar com fundação local testável, sem confundir a nuvem futura com a execução local atual.

## Critério de conclusão do MVP

O MVP só pode ser anunciado como instalável quando, em um Windows limpo:

- O instalador assinado/empacotado conforme a estratégia definida instala e inicia a Tina.
- O proprietário consegue criar/desbloquear sua instalação.
- O chat conecta ao NVIDIA NIM usando credencial guardada com segurança.
- Mensagens e sessões persistem após fechar e reabrir o aplicativo.
- O fluxo organizacional mínimo funciona sem elevar privilégios de funcionários.
- Ações sensíveis são negadas por padrão ou exigem aprovação específica.
- Upgrade preserva o banco; falhas de schema interrompem com segurança.
- Desinstalação segue política explícita de preservação ou remoção dos dados.
- CI, smoke tests e checklist manual estão verdes e anexados à release.
