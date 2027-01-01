# Referências de Produto — Tina

**Status:** pesquisa das 5 referências concluída (com pendências e hipóteses explicitamente marcadas)  
**Última atualização:** 2027-01-01  
**Issue:** [#83](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/83)  
**Objetivo:** registrar produtos usados como referência de experiência, capacidades e padrões arquiteturais para orientar decisões próprias da Tina, distinguindo **recursos confirmados por fonte primária**, **hipóteses / pontos não verificados** e **decisões de adaptação da Tina**.  
**Regra:** referência não significa autorização para copiar código, assets, textos, marcas, documentação proprietária ou desenho protegido. A Tina mantém implementação *clean-room*, conforme `CONTRIBUTING.md`, `docs/decisions/0001-clean-room.md` e `docs/provenance/POLICY.md`.

## Como usar este catálogo

Cada referência registra:
- **Proprietário / produto correto:** entidade responsável e nome oficial.
- **Fonte primária:** URL oficial e, quando disponível, repositório e arquivo `LICENSE`.
- **O que foi observado:** somente capacidades confirmadas pela fonte consultada.
- **Não verificado / hipóteses:** pontos sem evidência primária suficiente nesta rodada.
- **Adaptação proposta para a Tina:** como a ideia se encaixa na arquitetura local-first, Windows-only, SQLite e NVIDIA NIM, e quais diferenças/riscos existem.
- **Licença e limites comerciais:** licença vigente na data verificada e restrições relevantes.
- **Issues da Tina:** vínculo direto com issues implementáveis.
- **Estado:** `a pesquisar`, `pesquisado`, `proposta`, `aprovado`, `implementado` ou `descartado`.
- **Data da verificação:** licenças e produtos mudam; revalidar antes de qualquer incorporação.

Nenhuma referência autoriza reutilização de código nesta entrega documental. Qualquer dependência, código de terceiro ou asset exige análise de licença, aprovação explícita e registro próprio em `docs/provenance/REGISTER.md`.

---

## Quadro-resumo de verificação (2027-01-01)

| Referência | Proprietário | Tipo / Execução | Fonte primária | Licença vigente | Limite comercial | Data |
|---|---|---|---|---|---|---|
| **OpenBot** | `openbot-hub` (antes `nightly-labs`) | Desktop *local-first* | https://github.com/openbot-hub/openbot | **PolyForm Noncommercial 1.0.0** (`0.1.11` e anteriores: Apache-2.0) | Uso comercial exige licença separada do titular | 2027-01-01 |
| **Grok Bot / Team Bots** | xAI | SaaS / computador em nuvem | [Grok Bot 1.0](https://x.ai/news/grok-bot-1-0), [Team Bots (docs)](https://docs.grok.com/grok-bot/team-bots), [Enterprise](https://x.ai/news/grok-bot-for-enterprise) | **Proprietária** (produto comercial) | Código fechado; sem direito de cópia ou redistribuição | 2027-01-01 |
| **Muse** | Meta | SaaS / *Secure VM* em nuvem | [Introducing Muse](https://about.fb.com/news/2026/09/introducing-muse-personal-ai-agent/) (Meta Newsroom) | **Proprietária** (produto comercial) | Código fechado; sem direito de cópia ou redistribuição | 2027-01-01 |
| **Dots** | OpenAI | SaaS / computador em nuvem no ChatGPT | [Getting started with your dot](https://help.openai.com/en/articles/20001530-getting-started-with-your-dot) (OpenAI Help Center) e https://chatgpt.com/dots/ | **Proprietária** (produto comercial) | Código fechado; vinculado a planos elegíveis do ChatGPT | 2027-01-01 |
| **Nod** | `n8n-io` (n8n Labs) | Desktop *local-first* (Windows/macOS/Linux) | https://github.com/n8n-io/nod | **Apache-2.0** (componentes bundled mantêm termos próprios) | Permissiva com preservação de avisos; não confundir com `n8n-io/n8n` (*Sustainable Use License*) | 2027-01-01 |

---

## 1. OpenBot — `openbot-hub` (anteriormente `nightly-labs`)

- **Projeto:** OpenBot
- **Proprietário atual:** `openbot-hub` *(observação de 2027-01-01: o repositório `https://github.com/nightly-labs/openbot` redireciona para `https://github.com/openbot-hub/openbot`)*
- **Repositório:** https://github.com/openbot-hub/openbot
- **Licença consultada:** https://github.com/openbot-hub/openbot/blob/main/LICENSE
- **Site / status:** https://openbot.run/ e https://status.openbot.run/
- **Estado:** pesquisado — referência prioritária (arquitetura *local-first*)
- **Data da verificação:** 2027-01-01 *(pesquisa inicial em 2026-11-28)*

### O que a fonte confirma

O repositório descreve o OpenBot como um workspace desktop *local-first* para colegas/agentes de IA persistentes. Na verificação inicial (README de 2026-11-28) e metadados atuais (2027-01-01), foram confirmados:
- conversa local estável por agente ao alternar entre provedores, mantendo identificadores nativos de sessão do provedor como detalhe interno;
- separação entre conversa principal do agente e threads/tarefas laterais, com fila e controles próprios sem criar outra identidade de agente;
- criação de thread derivada a partir de mensagem/turno anterior, preservando trecho e relação de origem;
- monitoramento de uso de contexto por thread e compactação com estados, limiares, tentativas e tratamento de falhas;
- fila de mensagens com opções de reordenar, editar, excluir, direcionar (*steer*) quando suportado, interromper para enviar agora ou executar em nova thread;
- workspaces e dados locais associados aos agentes, além de transferência de arquivos e entregas;
- canais e colaboração entre agentes;
- navegador embutido em sessão isolada;
- acesso remoto opcional com serviço de conta configurável, transporte WebRTC e API local autenticada;
- rotinas/webhooks e detalhes operacionais de distribuição.

Esses itens descrevem o produto OpenBot; não afirmam que a Tina já os implemente.

### Não verificado / hipóteses

- Detalhes internos do protocolo de compactação e do transporte WebRTC após a migração do repositório de `nightly-labs/openbot` para `openbot-hub/openbot` não foram auditados nesta rodada.
- Compatibilidade prática do modelo de filas do OpenBot com chamadas **NVIDIA NIM** não foi testada.

### Adaptação para a Tina, diferenças e riscos

- **Adaptação proposta:**
  - Navegação pela árvore **Organizações → Departamentos → Funcionários**, com conversa e histórico dentro da identidade do funcionário ([#76](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/76), [#81](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/81)).
  - Workspace individual e isolado por funcionário ([#82](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/82)).
  - Threads paralelas e ramificações com vínculo à mensagem de origem, sem duplicar identidade ([#80](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/80)).
  - Medição real de contexto com tokenizer/limites do modelo (bytes apenas como fallback explicitado) e snapshots/compactação sem apagar histórico bruto ([#78](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/78), [#79](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/79)).
  - Fila controlável, presença/estado de execução e delegação auditável ([#24](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/24), [#26](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/26), [#49](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/49), [#104](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/104)).
- **Diferenças de arquitetura:** a Tina é *Windows-only*, usa SQLite local com isolamento por `installation_id`/empresa e restringe provedores ao **NVIDIA NIM**; não adota acesso remoto obrigatório nem conta em nuvem no MVP.
- **Riscos:** vazamento de contexto entre empresas se threads ou workspaces ignorarem escopo backend; perda de rastreabilidade se compactação substituir histórico bruto; contaminação de licença se código da versão atual (PolyForm Noncommercial) for copiado.

### Licença e limites

Verificado diretamente em `LICENSE` (`2027-01-01`): **`PolyForm Noncommercial License 1.0.0`** (`https://polyformproject.org/licenses/noncommercial/1.0.0`). Versões até e incluindo **`0.1.11`** permanecem sob **Apache-2.0** (conforme documentado no README). Uso comercial da versão atual exige licença separada do titular.

**Decisão atual:** usar **exclusivamente como referência de produto e arquitetura** (*clean-room*). Não copiar código, documentação extensa, assets ou interface.

---

## 2. Grok Bot e Team Bots — xAI

- **Projeto:** Grok Bot e Team Bots (marcos com fonte primária verificada nesta rodada: *Grok Bot for Enterprise* em 2026-09-03 e Grok Bot 1.0 em 2026-11-11; datas iniciais do beta e dos Team Bots marcadas como não verificadas abaixo)
- **Proprietário:** xAI
- **Fontes primárias oficiais (links profundos abertos e conferidos em 2027-01-01):**
  - Anúncio da versão 1.0 (2026-11-11): https://x.ai/news/grok-bot-1-0
  - Anúncio *Grok Bot for Enterprise* (2026-09-03): https://x.ai/news/grok-bot-for-enterprise
  - Documentação oficial dos Team Bots (atualizada em 2026-11-23): https://docs.grok.com/grok-bot/team-bots
  - Portal do produto: https://grok.com/ *(HTTP 200 verificado em 2027-01-01)*
- **Estado:** pesquisado
- **Data da verificação:** 2027-01-01

### O que a fonte confirma

Conforme os comunicados e a documentação oficiais da xAI linkados acima (cada item cita a página que o sustenta):
- **Colegas autônomos (*always-on*):** agentes que rodam em computador próprio na nuvem e trabalham de forma contínua, acionando humanos quando precisam de decisão ([Enterprise](https://x.ai/news/grok-bot-for-enterprise); a 1.0 reforça o acionamento quando uma decisão exige julgamento humano: [Grok Bot 1.0](https://x.ai/news/grok-bot-1-0)).
- **Rotinas ensináveis:** um fluxo demonstrado uma vez pode ser salvo como rotina, receber correções e ser reexecutado pelo Bot ([Enterprise](https://x.ai/news/grok-bot-for-enterprise)).
- **Team Bots (compartilhados):** um mesmo Bot compartilhado com o time, com um único conjunto de apps, segredos, skills e arquivos e memória de time, enquanto **a conversa de cada pessoa permanece privada**, inclusive para proprietário e *Managers* ([Team Bots, docs](https://docs.grok.com/grok-bot/team-bots); compartilhamento com pessoas/grupos específicos em [Grok Bot 1.0](https://x.ai/news/grok-bot-1-0)).
- **Controle por papel:** apenas o proprietário e *Managers* designados podem alterar as configurações de um Team Bot e revisar o que ele aprende para o time ([Team Bots, docs](https://docs.grok.com/grok-bot/team-bots)).
- **Integração com canais de colaboração:** uso em Slack (menção em canal/thread ou DM) e Microsoft Teams (menção, grupo ou mensagem), além de participação em chamadas ([Team Bots, docs](https://docs.grok.com/grok-bot/team-bots); [Grok Bot 1.0](https://x.ai/news/grok-bot-1-0)); Bots também trocam mensagens e compartilham contexto entre si ([Enterprise](https://x.ai/news/grok-bot-for-enterprise)).
- **Foco corporativo:** o anúncio *Grok Bot for Enterprise* (2026-09-03) descreve controles de acesso, rede e auditoria para governar Bots em escala organizacional ([Enterprise](https://x.ai/news/grok-bot-for-enterprise)); Team Bots exigem plano Team ou Enterprise ([Team Bots, docs](https://docs.grok.com/grok-bot/team-bots)).

### Não verificado / hipóteses

- Tabela de preços atual, SLAs, política exata de retenção de dados e detalhes técnicos internos do isolamento da VM em nuvem **não foram verificados** nesta rodada.
- Comportamento offline/local não existe documentado — a arquitetura confirmada depende da nuvem da xAI.
- **Datas iniciais não verificadas por fonte primária nesta rodada:** o lançamento beta inicial do Grok Bot e a data de estreia dos Team Bots não foram confirmados em página oficial aberta em 2027-01-01 (a 1.0 apenas indica que os Team Bots já existiam antes de 2026-11-11). Não citar mês de lançamento inicial sem nova verificação primária.

### Adaptação para a Tina, diferenças e riscos

- **O que interessa adaptar (clean-room):**
  - **Contexto compartilhado + conversa/memória privada por pessoa** em agentes de time ([#108](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/108)).
  - **Governança por papel** (apenas proprietário/autoridade designada altera configuração central de funcionário IA) ([#23](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/23), [#34](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/34)).
  - **Transformar fluxo repetido em rotina/procedimento revisável** ([#26](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/26), [#30](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/30), [#39](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/39), [#105](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/105)).
  - **Salas de coordenação entre agentes** com passagem de trabalho rastreável ([#41](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/41), [#109](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/109)).
  - **Aprovação humana remota opcional** como possibilidade futura ([#110](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/110)).
- **Diferenças de arquitetura:** Grok Bot depende de computador em nuvem 24/7; a Tina é *local-first*, Windows-only e **não promete** execução com o PC desligado no MVP (computador em nuvem está explicitamente fora do escopo atual, reservado à [#116](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/116)).
- **Riscos:** prometer disponibilidade 24/7 sem infraestrutura de nuvem; misturar memória compartilhada do time com dados privados de uma pessoa; ampliar autonomia sem aprovações explícitas e auditoria.

### Licença e limites

Produto comercial de **licença proprietária** (xAI). Não há licença open-source aplicável ao Grok Bot ou Team Bots. Uso estritamente como referência conceitual e de experiência de usuário.

**Decisão atual:** adaptar somente conceitos de governança, rotinas e agente compartilhado com memória privada; descartar dependência de nuvem obrigatória no MVP.

---

## 3. Muse — Meta

- **Projeto correto identificado:** **Meta Muse** (agente pessoal de IA anunciado pela Meta em setembro/2026)  
  *(Nota de desambiguação: existem projetos comunitários homônimos no GitHub — como `Atlas-Agents-Hub/muse-hub`, `EtienneLescot/muse-desktop`, `fuzionix/muse-os` e `nano-muse/nanoMuse` — que **não** são o produto oficial da Meta. **Fora de referência:** esses quatro repositórios não foram auditados em licença ou segurança, não são linkados aqui de propósito para não promovê-los e não devem virar referência da Tina sem auditoria própria registrada; servem só como alerta de homônimo.)*
- **Proprietário:** Meta
- **Fontes primárias oficiais (links profundos do Meta Newsroom abertos e conferidos em 2027-01-01):**
  - Lançamento e *Muse Secure VM* (2026-09-08): https://about.fb.com/news/2026/09/introducing-muse-personal-ai-agent/
  - Voz e avatar em tempo real (2026-11-05): https://about.fb.com/news/2026/11/introducing-muse-ai-voice-expressive-avatars/
  - Imagem e vídeo (2026-12-16): https://about.fb.com/news/2026/12/introducing-muse-image-2-muse-video-2-new-ai-features/
  - *Muse Network* (2026-12-21): https://about.fb.com/news/2026/12/muse-network-connect-your-muses-and-get-more-done-together/
  - Portal Meta AI: https://www.meta.ai/ *(HEAD automatizado encerrou TLS em 2027-01-01; mantido apenas como portal, sem sustentar afirmação específica)*
- **Estado:** pesquisado
- **Data da verificação:** 2027-01-01

### O que a fonte confirma

Conforme os comunicados oficiais da Meta linkados acima (cada item cita a página que o sustenta):
- **Execução de tarefas multi-etapas:** vai além de responder perguntas, transformando objetivos em plano e coordenando tempo e recursos, com exemplos oficiais como enviar e-mail, reservar viagem e comprar com **aprovação prévia** antes de ações sensíveis ([Introducing Muse](https://about.fb.com/news/2026/09/introducing-muse-personal-ai-agent/)).
- **Muse Secure VM:** máquina virtual dedicada em nuvem que abriga o agente e os dados da pessoa, contida para que o agente de outra pessoa não a alcance, com credenciais em armazenamento seguro ([Introducing Muse](https://about.fb.com/news/2026/09/introducing-muse-personal-ai-agent/)).
- **Conectores:** a pessoa escolhe quais apps o Muse conecta e quanto acesso cada um recebe, podendo alterar ou desconectar quando quiser ([Introducing Muse](https://about.fb.com/news/2026/09/introducing-muse-personal-ai-agent/)).
- **Mídia:** criação e edição de imagem e vídeo dentro do Muse, com os modelos anunciados como *Muse Image 2* e *Muse Video 2* ([Muse Image/Video](https://about.fb.com/news/2026/12/introducing-muse-image-2-muse-video-2-new-ai-features/)).
- **Voz e avatar em tempo real:** conversa falada contínua com as tecnologias nomeadas *Muse Realtime Voice* e *Muse Realtime Avatar*, com avatar expressivo opcional ([Give Your Muse a Voice](https://about.fb.com/news/2026/11/introducing-muse-ai-voice-expressive-avatars/)).
- **Muse Network:** conexão opcional entre os Muses de pessoas de confiança (parceiro, família, amigos próximos e colegas) para coordenar planos, com controle sobre quem conectar e o que compartilhar ([Muse Network](https://about.fb.com/news/2026/12/muse-network-connect-your-muses-and-get-more-done-together/)).

### Não verificado / hipóteses

- Termos completos de licença/uso por região, política detalhada de treinamento com dados e especificação técnica de auditoria do *Secure VM* **não foram verificados** nesta rodada.
- Disponibilidade exata no Brasil e suporte a Windows nativo fora do navegador/app **não foram confirmados**.
- Os repositórios comunitários citados na desambiguação **não foram auditados** em licença ou segurança, estão **fora de referência** e não são linkados nem usados como referência (ver nota de desambiguação). Qualquer uso futuro exigiria auditoria própria de licença/segurança e registro de proveniência.
- **Artefatos documentais não verificados nesta rodada:** leitura/edição de documentos, PDFs e planilhas pelo Muse não foi confirmada nas páginas oficiais abertas em 2027-01-01; tratar como hipótese até fonte primária específica, sem citar como recurso confirmado.

### Adaptação para a Tina, diferenças e riscos

- **O que interessa adaptar (clean-room):**
  - **Isolamento por ambiente/sandbox opcional por funcionário** equivalente conceitual local ao *Secure VM* ([#29](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/29), [#82](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/82)).
  - **Aprovação obrigatória antes de ações com efeito real** (gastos, envios, mutações) ([#23](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/23), [#107](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/107)).
  - **Conectores com credenciais segregadas** ([#27](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/27)).
  - **Artefatos editáveis e planilhas nativas** dentro do fluxo de trabalho ([#28](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/28), [#37](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/37), [#38](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/38)).
  - **Metas e acompanhamento de longo prazo** ([#114](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/114)).
- **Diferenças de arquitetura:** o *Secure VM* da Meta roda em nuvem; na Tina, o isolamento é local no Windows, com banco SQLite e cofre de credenciais local. Recursos de voz/vídeo/geração de mídia ficam fora do MVP.
- **Riscos:** complexidade de manter VMs locais por agente no Windows; escopo inflado se voz/mídia entrarem antes de fechar governança e fluxo principal; confusão entre o produto oficial da Meta e wrappers comunitários.

### Licença e limites

Produto comercial de **licença proprietária** (Meta). Sem código open-source oficial para reutilização.

**Decisão atual:** usar apenas como referência de isolamento, aprovações pré-ação, conectores e artefatos; **não** adotar voz/mídia/rede externa de agentes no MVP.

---

## 4. Dots — OpenAI

- **Projeto:** ChatGPT **dots** (agente pessoal individual chamado *dot*)
- **Proprietário:** OpenAI
- **Fontes primárias oficiais (link profundo aberto e conferido em 2027-01-01):**
  - Guia oficial *Getting started with your dot* (OpenAI Help Center): https://help.openai.com/en/articles/20001530-getting-started-with-your-dot
  - Página do produto: https://chatgpt.com/dots/ *(HTTP 200 verificado em 2027-01-01)*
- **Estado:** pesquisado
- **Data da verificação:** 2027-01-01

### O que a fonte confirma

Conforme o guia oficial da OpenAI linkado acima (cada item cita essa página):
- **Execução contínua em segundo plano:** cada *dot* tem computador próprio em nuvem, mantém progresso entre conversas e pode pesquisar em segundo plano e sugerir ajuda sem nova mensagem ([Getting started with your dot](https://help.openai.com/en/articles/20001530-getting-started-with-your-dot)).
- **Identidade personalizável:** nome próprio, *handle* no padrão `@yourname-dot` (que muda ao nomear o *dot*), avatar/personagem e instruções personalizadas de quando agir sozinho ou pedir aprovação ([Getting started with your dot](https://help.openai.com/en/articles/20001530-getting-started-with-your-dot)).
- **Memória e preferências:** parte da memória do ChatGPT e cria memórias próprias, inclusive a partir de apps conectados, para usar contexto no trabalho em andamento ([Getting started with your dot](https://help.openai.com/en/articles/20001530-getting-started-with-your-dot)).
- **Integrações externas:** apps conectados via plugins, com permissões revisáveis antes de conectar; o guia cita explicitamente Slack e e-mail como canais conectáveis ([Getting started with your dot](https://help.openai.com/en/articles/20001530-getting-started-with-your-dot)). A lista completa de integrações segue não verificada abaixo.
- **Postura proativa:** pode revisar informações conectadas de forma proativa, rodar lembretes/tarefas recorrentes agendadas e voltar ao usuário para decisões que exigem julgamento ([Getting started with your dot](https://help.openai.com/en/articles/20001530-getting-started-with-your-dot)).
- **Disponibilidade anunciada:** ChatGPT Plus e Pro (18+, regiões suportadas), Business em assentos Standard e Premium e workspaces elegíveis Enterprise, Edu e Healthcare, sempre sujeitos a região, elegibilidade e administração do workspace ([Getting started with your dot](https://help.openai.com/en/articles/20001530-getting-started-with-your-dot)).

### Não verificado / hipóteses

- Quotas exatas de computação em segundo plano por plano, política de retenção detalhada e lista oficial completa de integrações **não foram verificadas** nesta rodada.
- Restrições regionais específicas para o Brasil e detalhes de SLA empresarial não foram auditados.
- Modelos internos citados em cobertura de terceiros não são tratados como especificação contratual sem confirmação na documentação técnica oficial da OpenAI.

### Adaptação para a Tina, diferenças e riscos

- **O que interessa adaptar (clean-room):**
  - **Identidade visual e personalidade persistente** (a Tina já tem mascote e identidade própria em `docs/design/BRAND-GUIDE.md`, e funcionários têm identidade permanente) ([#76](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/76)).
  - **Memória auditável e revogável** com preferências explícitas do proprietário ([#25](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/25)).
  - **Proatividade configurável e briefing diário** (com controle do usuário sobre quanto e quando cada agente interrompe) ([#30](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/30), [#40](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/40), [#106](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/106)).
  - **Aprovação humana antes de decisões sensíveis** ([#23](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/23), [#110](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/110)).
- **Diferenças de arquitetura:** Dots depende de nuvem OpenAI e modelos proprietários OpenAI; a Tina é *local-first* e usa exclusivamente **NVIDIA NIM** como provedor autorizado (`docs/decisions/0003-local-first-nvidia.md`). Execução com PC desligado pertence ao horizonte futuro ([#116](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/116)).
- **Riscos:** proatividade excessiva virar ruído para o usuário; custo inesperado de chamadas NVIDIA NIM em tarefas de fundo (endereçado em [#111](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/111)); memória implícita opaca sem proveniência ou revogação.

### Licença e limites

Produto comercial de **licença proprietária** (OpenAI), vinculado à assinatura e termos de uso do ChatGPT. Sem licença para reutilização de código, assets ou branding.

**Decisão atual:** adaptar apenas padrões de continuidade, memória revogável e proatividade controlada; manter arquitetura *local-first* e provedor NVIDIA NIM.

---

## 5. Nod — `n8n-io` (n8n Labs)

- **Projeto correto identificado:** **Nod** (agente pessoal open-source da n8n Labs)
- **Proprietário:** `n8n-io` (n8n Labs)
- **Fontes primárias oficiais:**
  - Site e documentação: https://nod.n8n.io/ *(HTTP 200 verificado em 2027-01-01)*
  - Repositório oficial: https://github.com/n8n-io/nod
  - Licença consultada: https://github.com/n8n-io/nod/blob/main/LICENSE
- **Estado:** pesquisado — referência prioritária complementar (arquitetura *local-first* e licença permissiva)
- **Data da verificação:** 2027-01-01

### O que a fonte confirma

Conforme repositório oficial `n8n-io/nod` e site `nod.n8n.io` (push mais recente observado em `2026-12-31`):
- **Agente pessoal *local-first* standalone:** roda localmente em macOS, Windows ou Linux.
- **Ambiente próprio de computador e navegador:** interage com aplicativos nativos e navega em sites reais para executar fluxos multi-etapas.
- **Memória persistente:** lembra contexto, preferências do usuário e interações entre sessões.
- **Traga seu próprio modelo (*Bring Your Own Model*):** suporta múltiplos provedores de IA e setups locais.
- **Segurança *human-in-the-loop*:** opera sob regras explícitas do usuário e solicita permissão antes de ações críticas ou que alteram estado.

### Não verificado / hipóteses

- Os termos individuais dos componentes de terceiros listados em `licenses/COMPONENTS.md` do repositório **não foram auditados arquivo por arquivo** nesta rodada (obrigatório antes de qualquer eventual reúso de código).
- Robustez específica no Windows (permissões, sandbox de navegador e isolamento de credenciais) **não foi testada** em runtime nesta pesquisa.
- O modelo de organização multi-empresa/hierarquia da Tina não está confirmado no escopo do Nod (que é focado em agente pessoal único).

### Adaptação para a Tina, diferenças e riscos

- **O que interessa adaptar (clean-room):**
  - **Regras persistentes de aprovação por ação** com modos claros de permissão ([#23](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/23), [#107](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/107)).
  - **Ponte de automação do computador local com sessão visível e PC ligado** ([#115](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/115)) — alinhada diretamente ao princípio *local-first*.
  - **Memória persistente com proveniência e revogação** ([#25](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/25)).
  - **Isolamento de ambiente/navegador por agente** ([#29](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/29), [#82](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/82)).
- **Diferenças de arquitetura:** Nod é multi-provedor e multi-OS, focado em agente pessoal único; a Tina é *Windows-only*, tem **apenas NVIDIA NIM** como provedor autorizado e modela uma **organização hierárquica completa** (instalações, empresas, departamentos, cargos, funcionários e Tina Central).
- **Riscos:** confusão de licença entre `n8n-io/nod` (**Apache-2.0**) e `n8n-io/n8n` (**Sustainable Use License**); automação local de computador sem confirmação explícita pode gerar ações irreversíveis na máquina do usuário.

### Licença e limites

Verificado diretamente em `LICENSE` (`2027-01-01`): **`Apache License 2.0`** (permissiva para uso comercial, modificação e distribuição, preservando avisos de copyright e licença). O próprio repositório ressalva que componentes de terceiros embutidos mantêm licenças próprias (`licenses/COMPONENTS.md`).

> **Atenção:** o repositório principal **`n8n-io/n8n`** usa *Sustainable Use License* (fair-code), **não** Apache-2.0. Nunca misturar licenças dos dois repositórios.

**Decisão atual:** nenhum código é incorporado nesta entrega documental; qualquer eventual reúso futuro exigirá revisão de `licenses/COMPONENTS.md` e registro em `docs/provenance/REGISTER.md`.

---

## Matriz comparativa: padrões observados → decisões da Tina

| Padrão | Referências onde foi observado | Decisão na Tina | Issue(s) responsável(is) |
|---|---|---|---|
| Identidade persistente por agente/funcionário | OpenBot, Dots, Nod | **Adotar** (cada funcionário mantém identidade própria e histórico separado) | [#76](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/76), [#81](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/81) |
| Workspace e isolamento por agente | OpenBot, Muse (*Secure VM*), Nod | **Adotar (local)** sem exigir VM em nuvem no MVP | [#29](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/29), [#82](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/82) |
| Threads laterais, ramificações e fila controlável | OpenBot | **Adotar** com origem explícita e estados/idempotência | [#26](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/26), [#80](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/80), [#104](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/104) |
| Medição real de contexto e compactação com proveniência | OpenBot | **Adotar** sem apagar histórico bruto | [#78](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/78), [#79](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/79) |
| Aprovações humanas pré-ação e regras por modo | Grok Bot, Muse, Dots, Nod | **Adotar** (*deny-by-default*, trilha auditável) | [#23](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/23), [#107](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/107) |
| Agente de time compartilhado com memória privada por pessoa | Grok Bot (Team Bots) | **Avaliar em P2** respeitando isolamento por empresa | [#108](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/108) |
| Memória persistente explícita, auditável e revogável | Dots, Muse, Nod | **Adotar** com proveniência e revogação | [#25](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/25) |
| Rotinas ensináveis / procedimentos reutilizáveis | Grok Bot, OpenBot | **Adotar** com aprovação do proprietário | [#30](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/30), [#39](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/39), [#105](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/105) |
| Proatividade configurável e briefing diário | Dots, Grok Bot | **Adotar com limites** para evitar ruído e custo excessivo | [#40](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/40), [#106](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/106), [#111](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/111) |
| Salas entre agentes com passagem de trabalho rastreável | OpenBot, Grok Bot, Muse Network | **Avaliar em P2** com escopo de empresa e auditoria | [#41](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/41), [#109](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/109) |
| Conectores e credenciais segregadas | OpenBot, Grok Bot, Muse, Dots | **Adotar** sem herdar `Actor::Owner` | [#27](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/27), [#24](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/24) |
| Automação local do computador com sessão visível (PC ligado) | Nod | **Planejar em P2** (alinhado ao *local-first*) | [#115](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/115) |
| Computador em nuvem 24/7 com PC desligado | Grok Bot, Muse, Dots | **Fora do MVP** — pesquisa futura | [#116](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/116) |
| Aprovação remota por canal externo (Slack/Teams etc.) | Grok Bot, Dots, Muse | **Opcional em P2** — não obrigatório no MVP | [#110](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/110) |
| Voz/avatar em tempo real e geração de vídeo | Muse | **Fora do MVP** | — |
| Multi-provedor aberto no runtime | OpenBot, Nod | **Descartado** — Tina adota exclusivamente NVIDIA NIM | `docs/decisions/0003-local-first-nvidia.md` |

---

# Auditoria inicial (registro histórico de 2026-11-28)

> **Nota de atualização (2027-01-01):** a seção abaixo preserva o retrato estático levantado em **2026-11-28** na PR #75. Desde então, a `main` já avançou com migrations até `046` (incluindo chat por funcionário, autenticação do proprietário com kit de recuperação, sessão de 24h, backup cifrado e tarefas programadas). Consulte `docs/PLANO-MVP.md` e `ROADMAP.md` para o estado atual de implementação.

## Organização e hierarquia (2026-11-28)

- O domínio já possui instalações, empresas, departamentos, cargos e funcionários.
- O funcionário está ligado ao cargo; a empresa é obtida pela relação cargo → departamento → empresa.
- `employees.supervisor_id` é a relação atual de superior direto e aceita profundidade variável; há histórico append-only de alterações hierárquicas.
- O isolamento entre empresas deve ser validado no backend Rust; IDs recebidos da interface são seletores, não prova de autorização.
- O modelo documentado determina o proprietário como autoridade máxima, mas os próprios documentos daquela data alertavam que autenticação/autorização completa do proprietário ainda não estava implementada.

Fontes internas:
- `docs/architecture/ORGANIZATIONAL-DOMAIN.md`
- `docs/architecture/COMPANY-ISOLATION.md`
- `docs/architecture/AUTHORITY-MODEL.md`

## Chat e contexto (2026-11-28)

- A migration `010_chat_sessions.sql` cria `chat_sessions` e `chat_messages`, ambas isoladas por `installation_id`.
- Naquele retrato, a estrutura ainda não associava sessões a `employee_id`.
- `src/infra/chat.rs` oferecia criação, renomeação e listagem de sessões, persistência de mensagens e seleção de uma janela cronológica recente limitada por bytes.
- A seleção daquele retrato era uma janela de sufixo do histórico: não era compactação semântica, não criava pacote de continuidade e não calculava utilização real de tokens do modelo.
- `src/context/selector.rs`, `distributor.rs` e `consolidator.rs` continham estruturas iniciais e trechos marcados como TODO.

Fontes internas:
- `migration/010_chat_sessions.sql`
- `src/infra/chat.rs`
- `src/context/selector.rs`
- `src/context/distributor.rs`
- `src/context/consolidator.rs`
- `src-frontend/src/lib/components/ChatHistory.svelte`
- `src-frontend/src/lib/components/EmployeeSpace.svelte`

## Implicações arquiteturais preservadas

1. Preservar as entidades organizacionais existentes; não duplicar empresa em `employees` sem ADR e justificativa.
2. Manter isolamento por instalação e escopo empresarial no backend Rust.
3. Tratar Tina Central como identidade de agente distinta dos funcionários, subordinada à autoridade do proprietário.
4. Não confundir sessão, memória permanente, workspace, fila de tarefas e log de auditoria.
5. Nenhuma mudança de schema deve editar migrations publicadas; adicionar migrations novas e testes de instalação/isolamento/recuperação.
6. Validar todas as mudanças com branch e PR; nunca escrever diretamente em `main`.

---

## Histórico de decisões

| Data | Decisão | Estado |
|---|---|---|
| 2026-11-28 | Adotar este arquivo como catálogo central de referências de produto; referências não autorizam cópia de implementação | Registrado |
| 2026-11-28 | Corrigir OpenBot para `nightly-labs/openbot` | Substituído em 2027-01-01 |
| 2026-11-28 | Usar OpenBot como referência prioritária para estudar workspace, filas, colaboração e continuidade | Confirmado |
| 2027-01-01 | Atualizar OpenBot para o repositório atual `openbot-hub/openbot` (redirecionamento oficial de `nightly-labs/openbot`) e reconfirmar licença `PolyForm Noncommercial 1.0.0` | Confirmado |
| 2027-01-01 | Identificar formalmente Grok Bot / Team Bots (xAI), Meta Muse (com desambiguação de projetos comunitários), ChatGPT dots (OpenAI) e Nod (`n8n-io/nod`, `Apache-2.0`) | Registrado |
| 2027-01-01 | Manter nuvem 24/7 fora do MVP ([#116](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/116)), descartar multi-provedor (NVIDIA NIM exclusivo) e não adotar voz/vídeo no MVP | Registrado |
| 2027-01-01 | Ligar cada padrão adaptado às issues implementáveis da Tina e marcar explicitamente itens não verificados | Registrado |
| 2027-01-01 | Adicionar links profundos de fonte primária por afirmação (Grok Bot/Team Bots, Muse, dots), rebaixar datas iniciais do Grok e artefatos documentais do Muse para não verificados e manter os 4 repositórios homônimos do Muse fora de referência sem link | Registrado |
