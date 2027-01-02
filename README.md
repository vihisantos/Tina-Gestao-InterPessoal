# Tina — Agência de Gestão

<p align="center">
  <img src="src-frontend/static/tina.png" alt="Mascote Tina" width="160" />
</p>

<p align="center">
  <strong>Uma agência de inteligência pessoal e operacional, local-first e sob autoridade do proprietário.</strong>
</p>

<p align="center">
  <img src="src-tauri/icons/icon.png" alt="Ícone da Tina" width="72" />
</p>

> **Estado do projeto (24/12/2026):** alpha técnico avançado em consolidação. A base desktop Tauri 2 + SvelteKit + Rust/SQLite já inclui chat principal com NVIDIA NIM, persistência e componentes do domínio organizacional/runtime de funcionários. Contratação, governança de ferramentas, workflows, navegação completa e Comando Central ainda estão em evolução. Não há instalador Windows de distribuição comprovado nesta revisão; consulte o [estado real](#estado-real-da-implementação) e o [roadmap](ROADMAP.md).

---

## Sumário

- [Visão do produto](#visão-do-produto)
- [Princípios fundamentais](#princípios-fundamentais)
- [Organização e autoridade](#organização-e-autoridade)
- [Estado real da implementação](#estado-real-da-implementação)
- [Arquitetura](#arquitetura)
- [Stack tecnológica](#stack-tecnológica)
- [Requisitos](#requisitos)
- [Instalação e desenvolvimento](#instalação-e-desenvolvimento)
- [Dados locais e segurança](#dados-locais-e-segurança)
- [Estrutura do repositório](#estrutura-do-repositório)
- [Testes e verificações](#testes-e-verificações)
- [Documentação do projeto](#documentação-do-projeto)
- [Governança e contribuição](#governança-e-contribuição)
- [Licença](#licença)

---

## Visão do produto

A **Tina** é uma agência de gestão interpessoal: uma plataforma desktop que organiza assistentes de IA como uma estrutura de trabalho, com responsabilidades, cargos, chefias, departamentos, empresas, memória e rastreabilidade.

Em vez de tratar cada agente como um chatbot isolado, a proposta é permitir que o proprietário construa uma organização que acompanhe suas necessidades. A estrutura pode crescer com a criação de novas empresas, departamentos, equipes e níveis de liderança.

A Tina Central atua como inteligência coordenadora. Ela recebe objetivos, ajuda a transformá-los em planos e coordena os agentes responsáveis pela execução. Os agentes têm funções delimitadas e devem operar de acordo com suas permissões.

A Tina é concebida para funcionar prioritariamente na máquina do proprietário, mantendo os dados e o controle operacional sob sua responsabilidade. Recursos que dependam de provedores externos — como inferência de modelos via NVIDIA NIM — devem ser identificados como dependências externas, sem confundir isso com a persistência local dos dados.

### O que a Tina pretende oferecer

- **Gestão de múltiplas organizações:** empresas e contextos de trabalho separados, sem misturar automaticamente dados ou operações.
- **Departamentos e equipes:** estruturas criadas conforme a necessidade de cada organização.
- **Hierarquia flexível:** funcionários, líderes, chefes e níveis de chefia adicionais.
- **Tina Central:** coordenação geral da operação e dos agentes.
- **Memória contextual:** informações pessoais, profissionais e organizacionais com escopos distintos.
- **Prontuário de funcionários:** histórico profissional e operacional rastreável, com contexto de origem.
- **Execução controlada:** ferramentas e ações limitadas por permissões.
- **Auditoria:** registro de ordens, delegações, atividades e resultados.
- **Comando Central:** visão administrativa para acompanhar a estrutura e acessar diretamente os agentes.

Esses itens descrevem a direção do produto. Consulte [Estado real da implementação](#estado-real-da-implementação) e o [ROADMAP](ROADMAP.md) para distinguir planejamento de código já disponível.

---

## Princípios fundamentais

### Autoridade do proprietário

O proprietário é a autoridade máxima da instalação. A hierarquia organiza o trabalho dos agentes, mas não pode bloquear o acesso administrativo do proprietário.

A visão de produto prevê que o proprietário possa consultar a estrutura, conversar diretamente com qualquer funcionário de IA, acompanhar tarefas e intervenções, e exercer controle administrativo sem depender da autorização de um chefe intermediário.

### Separação entre empresas

Cada organização deve manter seus próprios departamentos, responsáveis, permissões e contexto. A existência de um mesmo proprietário ou de um mesmo funcionário em mais de uma empresa não autoriza a mistura automática dos dados.

Compartilhamentos e acessos entre contextos precisam ser explícitos, autorizados e auditáveis.

### Local-first

A aplicação desktop mantém sua configuração e seus dados operacionais localmente. Serviços externos podem ser usados quando uma funcionalidade exigir — por exemplo, inferência de IA —, mas não devem ser apresentados como se fossem o armazenamento principal da instalação.

### Segurança e rastreabilidade

Ações relevantes precisam respeitar permissões e deixar evidências verificáveis. A interface não deve afirmar que um agente está executando uma tarefa sem que existam eventos reais que sustentem essa informação.

### Implementação incremental

A arquitetura e o roadmap descrevem o destino do produto. O README deve refletir o estado verificável do código e não transformar decisões futuras em funcionalidades supostamente disponíveis.

---

## Organização e autoridade

A estrutura conceitual da Tina é organizada em níveis. A quantidade de níveis intermediários pode variar conforme a empresa e a operação.

```text
Proprietário
└── Tina Central
    └── Organização / Empresa
        └── Diretoria
            └── Departamentos
                └── Chefias e lideranças
                    └── Funcionários de IA
```

- **Proprietário:** autoridade máxima da instalação e responsável pelas decisões administrativas.
- **Tina Central:** coordena a operação global e auxilia na distribuição de objetivos.
- **Diretoria:** responde pela organização ou empresa correspondente.
- **Chefias:** coordenam departamentos, equipes e agentes subordinados.
- **Funcionários de IA:** executam responsabilidades delimitadas por cargo, contexto e permissões.

A hierarquia é organizacional, não uma barreira de acesso para o proprietário. O modelo de permissões deve continuar protegendo dados entre empresas e instalações.

---

## Estado real da implementação

**Snapshot documental:** 24/12/2026, com base no código e no histórico da branch `main` até o commit `154e669`. Este resumo é uma fotografia auditável, não uma garantia de que cada fluxo foi validado manualmente em uma instalação limpa.

### Implementado e integrado na base atual

- Aplicativo desktop Tauri 2, frontend SvelteKit e núcleo Rust.
- Bootstrap local, autenticação do proprietário e persistência SQLite com migrations.
- Chat principal com NVIDIA NIM, streaming, histórico persistido, cancelamento e gestão da credencial.
- Tina uma só no centro: sessão única de 24h que arquiva sozinha e volta aos cumprimentos, histórico só dela no ícone do topo direito (arquivada em leitura ou continuação em sessão nova vinculada) e abertura proativa quando há pendência real e nenhuma sessão ativa, com a primeira mensagem montada só das contagens reais das filas.
- Empresas e setores reais na sidebar esquerda, em grupos com nome derivado do setor real, estado e membros reais; clicar num setor abre a conversa persistida do grupo, com respostas dos funcionários ativos pelo runtime existente e autoria real, e tocar num nome abre direto na conversa da pessoa, sem tela de boas-vindas e com histórico próprio.
- Contratação proposta aparece como cartão na sessão da Tina e só cria funcionário após aprovação do proprietário, pelo fluxo de requisição existente.
- Perfis de modelo NVIDIA aprovados por funcionário/cargo, conforme a decisão de produto da issue [#22](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/22).
- Fundação de organizações, departamentos, funcionários, competências e autorização no backend.
- Diretórios de organizações, pessoal e ferramentas, além de áreas de chat e Comando Central.
- Execução de funcionário e delegação controlada com registro e acompanhamento, cuja entrega recente está associada à [issue #24](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/24).

### Parcial, em evolução ou ainda sem aceite final

- Ciclo completo de especialistas, supervisores, delegação e contratação: issues [#24](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/24), [#31](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/31) e [#34](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/34).
- Aprovação humana e política de permissões por ferramenta: [#23](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/23).
- Workflows, agenda e execução proativa: [#30](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/30).
- Comando Central completo e supervisão operacional: [#35](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/35).
- Chats persistentes por funcionário, sessões e navegação organizacional: [#76](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/76), [#77](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/77) e [#81](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/81).
- Modo privado e continuidade avançada de contexto: [#36](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/36), [#78](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/78) e [#79](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/79).

Issues abertas representam trabalho pendente ou evolução planejada; não são prova de que nada foi implementado. Da mesma forma, fechar uma issue não substitui a verificação do comportamento integrado.

### Distribuição e limitações atuais

- O fluxo de desenvolvimento está documentado por `npm install` e `npm run dev`.
- A CI do repositório executa validações de governança, formatação Rust, compilação/testes Rust no Windows e verificações/build/testes do frontend.
- O bundle NSIS está ativo e o workflow `instalador-windows` gera o instalador como artifact da execução, com checksum SHA256 (ver [docs/INSTALACAO-WINDOWS.md](docs/INSTALACAO-WINDOWS.md)). Isso **não é distribuição pronta**: falta validar instalação limpa e upgrade em Windows real, e o instalador ainda não é assinado (o Windows alerta no SmartScreen).
- A execução da Tina e de seus agentes é local-first: depende do computador e dos serviços locais necessários estarem ativos. A Tina Cloud da issue [#154](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/154) é uma iniciativa futura, não infraestrutura operacional disponível.
- A dívida de compatibilidade da migration inicial descrita em [AGENTS.md](AGENTS.md) precisa de estratégia segura antes de distribuir atualizações a instalações com bancos legados.

Consulte [ROADMAP.md](ROADMAP.md) para o plano de consolidação do MVP e os critérios de saída. Não confunda build/teste de CI com teste manual de instalação, uso ponta a ponta ou distribuição.

---

## Arquitetura

A Tina utiliza uma aplicação desktop com frontend separado do núcleo Rust. A comunicação entre as duas partes ocorre pela ponte de IPC do Tauri.

```text
┌──────────────────────────────────────────────┐
│                 Aplicação Tina               │
├──────────────────────────────────────────────┤
│  Frontend — SvelteKit                        │
│  ├── Telas e componentes                     │
│  └── Estado e interação da interface         │
├──────────────────────────────────────────────┤
│  Tauri 2 — ponte desktop / IPC               │
│  ├── invoke: chamadas ao backend             │
│  └── events: notificações e eventos          │
├──────────────────────────────────────────────┤
│  Núcleo — Rust                               │
│  ├── Inicialização e configuração            │
│  ├── Regras de domínio                       │
│  ├── Persistência e migrations               │
│  └── Integrações autorizadas                 │
├──────────────────────────────────────────────┤
│  Dados locais                                │
│  ├── SQLite                                  │
│  ├── Configuração TOML                       │
│  └── Cofre de credenciais do sistema         │
└──────────────────────────────────────────────┘
```

### Comunicação

- O frontend chama operações Rust por meio de `invoke`.
- O backend pode emitir eventos Tauri para comunicar atualizações.
- O fluxo desktop não depende de um servidor HTTP ou WebSocket próprio para a comunicação normal entre as camadas.
- A lógica sensível e o acesso aos dados devem permanecer no backend, não em código de interface.

### Persistência

O bootstrap utiliza SQLite por meio de SQLx. O banco e a configuração são armazenados no diretório de dados da aplicação do usuário no Windows. A localização efetiva deve ser resolvida pelo código de configuração da instalação; em instalações Windows documentadas, o diretório usado é `%APPDATA%\tina\`.

### Integração com modelos

A direção tecnológica documentada prevê NVIDIA NIM como provedor autorizado de modelos. A integração efetivamente disponível deve ser conferida no código e na configuração da versão em uso. Uma chave de API não deve ser incluída no repositório.

---

## Stack tecnológica

| Camada | Tecnologia | Papel |
|---|---|---|
| Linguagem do núcleo | Rust 2021 | Regras de domínio e backend local |
| Runtime desktop | Tauri 2 | Aplicação desktop e ponte IPC |
| Interface | SvelteKit | Telas e componentes |
| Bundler / dev server | Vite | Desenvolvimento e build do frontend |
| Banco local | SQLite | Persistência embarcada |
| Acesso ao banco | SQLx | Consultas e migrations |
| Configuração | TOML | Configuração local |
| Serialização | Serde / JSON | Dados e comunicação |
| Assíncrono | Tokio | Execução assíncrona no Rust |
| Modelos de IA | NVIDIA NIM, conforme integração habilitada | Inferência externa autorizada |

As versões exatas das dependências são controladas pelos manifests e arquivos de lock do projeto. Este quadro descreve a stack, não substitui esses arquivos.

---

## Requisitos

### Ambiente de desenvolvimento

- **Windows 10 ou superior**.
- **Node.js** compatível com as dependências do workspace (Node.js 18 ou superior é a referência documentada).
- **npm**.
- **Rust** instalado pelo rustup, com toolchain estável.
- **Visual Studio Build Tools** com as ferramentas de C++ necessárias para compilar dependências Rust no Windows.
- **WebView2 Runtime**, normalmente já presente em versões atuais do Windows.

Para funcionalidades de inferência via NVIDIA NIM, também será necessária a credencial correspondente, configurada localmente e nunca versionada. Dentro do app, ela fica em **Ajustes → Chave NVIDIA e modelos**: a tela mostra se já existe chave salva, sem revelar o valor, e permite colar ou trocar a chave, salvar no cofre do Windows, testar a conexão com a NVIDIA e remover a chave.

### Primeiro uso

Numa instalação limpa, depois de criar a conta e guardar o kit de recuperação, a Tina abre um **primeiro uso guiado** num fluxo só: colar e testar a chave NVIDIA (o mesmo formulário de Ajustes), criar a primeira organização, criar o primeiro funcionário e aprovar o modelo recomendado para ele, terminando no chat. Cada etapa pode ser pulada para fazer depois, e fechar o app no meio retoma da etapa que falta, porque o ponto de retomada é derivado dos dados reais. Quem já tem conversa, organização ou funcionário nunca vê o fluxo.

O cartão de cada etapa cabe na janela: as ações da etapa (continuar, pular e equivalentes) ficam fixas no rodapé do cartão, sempre visíveis, e a rolagem é só do conteúdo da etapa, nunca da página. Em telas estreitas e baixas, como no celular (por exemplo 320x640), um campo da etapa pode ficar abaixo da dobra interna e exigir essa rolagem do conteúdo para ser alcançado, mas os botões de ação continuam à vista já no topo da rolagem, inclusive nas etapas com formulário (organização e funcionário). Nessas telas estreitas e baixas o cabeçalho e a barra de ações ficam mais compactos, para sobrar mais altura de conteúdo visível acima da barra sem esconder os botões. Quando ainda há conteúdo abaixo da dobra interna da etapa, um gradiente esmaece o corte logo acima da barra de ações e o aviso "Role para ver o restante" aparece na própria barra, ao lado dos botões; em largura muito estreita o aviso quebra para a própria linha dentro da barra, sem nunca cobrir botão ou texto das ações. Gradiente e aviso somem ao chegar ao fim da rolagem, para nenhum campo ficar cortado sem indicação.

---

## Instalação e desenvolvimento

Clone o repositório:

```bash
git clone https://github.com/vihisantos/Tina-Gestao-InterPessoal.git
cd Tina-Gestao-InterPessoal
```

Instale as dependências do workspace:

```bash
npm install
```

Inicie o aplicativo desktop em modo de desenvolvimento:

```bash
npm run dev
```

O comando inicia o fluxo de desenvolvimento do Tauri e do frontend. O frontend utiliza o servidor de desenvolvimento do Vite, com hot reload.

### Comandos disponíveis

| Comando | Finalidade |
|---|---|
| `npm run dev` | Inicia a aplicação Tauri em desenvolvimento |
| `npm run tauri:dev` | Alias para o desenvolvimento Tauri |
| `npm run tauri:info` | Exibe informações do ambiente Tauri |
| `npm run frontend:dev` | Inicia somente o frontend |
| `npm run frontend:check` | Executa a verificação estática do frontend |
| `npm run frontend:build` | Gera o build do frontend |
| `npm run frontend:test` | Executa os testes do frontend |

> **Desenvolvimento não é distribuição:** iniciar com `npm run dev` não gera, por si só, um instalador de produção. A configuração de empacotamento deve ser consultada antes de qualquer instrução de distribuição.

---

## Dados locais e segurança

A Tina lida com informações pessoais, profissionais e organizacionais. Por isso, segurança e privacidade são requisitos de arquitetura, não detalhes opcionais.

Diretrizes do projeto:

- Não versionar bancos de dados locais, arquivos de configuração com segredos, tokens ou chaves de API.
- Armazenar credenciais em mecanismo seguro do sistema operacional, conforme a implementação de credenciais do projeto.
- Aplicar permissões no backend, e não confiar somente em controles visuais do frontend.
- Manter os dados de empresas e departamentos isolados por contexto e autorização.
- Registrar ações administrativas e operacionais relevantes.
- Não inventar estado de execução: atividade exibida deve vir de eventos e registros reais.
- Preservar dados em falhas de inicialização ou incompatibilidades de schema.

### Migrations e preservação de dados

Migrations publicadas são imutáveis. Alterações de schema devem ser feitas por migrations incrementais novas, preferencialmente aditivas e forward-only.

Antes de distribuir uma versão que altere o banco:

1. Teste a atualização a partir de bancos de versões anteriores.
2. Preserve os dados existentes e mantenha estratégia de backup adequada.
3. Não apague ou recrie automaticamente um banco incompatível.
4. Em caso de incompatibilidade, interrompa com segurança e exija diagnóstico e decisão explícita.
5. Não altere checksums ou histórico de migrations silenciosamente.

Há uma dívida técnica de compatibilidade histórica registrada no [AGENTS.md](AGENTS.md), relacionada à migration inicial e a bancos legados. Ela precisa ser tratada antes de distribuir versões a instalações que possam conter esses bancos. Não interprete a presença deste aviso como autorização para executar reparos automáticos.

---

## Identidade visual

A Tina possui uma identidade visual própria: mascote rosa, corpo arredondado, dois olhos ovais pretos e ausência de boca. A interface segue uma direção clara, com fundo branco e detalhes em rosa.

| Token | Cor | Uso |
|---|---|---|
| Rosa Tina | `#ee6495` | Cor principal |
| Rosa forte | `#d94f80` | Ênfase e estados de interação |
| Rosa profundo | `#c9266b` | Texto de destaque |
| Rosa suave | `#f7a8c4` | Detalhes e bordas |
| Branco | `#ffffff` | Fundo |
| Rosa de fundo | `#fff7fa` | Superfícies suaves |

Os tokens de interface ficam em `src-frontend/src/theme.css`. Consulte [AGENTS.md](AGENTS.md) e o [guia de marca](docs/design/BRAND-GUIDE.md) antes de alterar componentes, cores, ícones ou assets.

---

## Estrutura do repositório

A estrutura abaixo é uma orientação dos principais diretórios. Consulte a árvore do código para os arquivos e módulos presentes na revisão atual.

```text
Tina-Gestao-InterPessoal/
├── src/                       # Núcleo Rust
├── src-frontend/              # Aplicação SvelteKit
│   └── src/
│       ├── lib/               # Componentes e código compartilhado
│       └── routes/            # Rotas e telas
├── src-tauri/                 # Runtime desktop Tauri
│   ├── src/
│   └── icons/
├── migration/                 # Migrations do banco local
├── tests/                     # Testes
├── docs/                      # Documentação complementar
├── AGENTS.md                  # Regras para agentes e desenvolvimento
├── ARCHITECTURE.md            # Arquitetura
├── ROADMAP.md                 # Plano por fases
├── TECHNOLOGY_DECISIONS.md    # Decisões tecnológicas
├── CONTRIBUTING.md            # Regras de contribuição
├── SECURITY.md                # Política de segurança
├── Cargo.toml                 # Workspace e dependências Rust
├── package.json               # Workspace e scripts npm
└── README.md
```

---

## Testes e verificações

Antes de concluir alterações no frontend, execute:

```bash
npm run frontend:check
npm run frontend:build
```

Para o núcleo Rust, execute os testes aplicáveis:

```bash
cargo test --workspace
```

Execute os testes no ambiente compatível com a plataforma e as dependências necessárias. Registre no Pull Request quais comandos foram executados e seus resultados. Não declare uma verificação como aprovada se ela não foi executada.

---

## Documentação do projeto

| Documento | Conteúdo |
|---|---|
| [AGENTS.md](AGENTS.md) | Regras operacionais para agentes, identidade visual e restrições de desenvolvimento |
| [docs/PLANO-MVP.md](docs/PLANO-MVP.md) | Plano de consolidação do MVP, primeiro instalador e validação de release |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Arquitetura e responsabilidades dos componentes |
| [ROADMAP.md](ROADMAP.md) | Fases, entregas e critérios de evolução |
| [TECHNOLOGY_DECISIONS.md](TECHNOLOGY_DECISIONS.md) | Decisões e justificativas tecnológicas |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Fluxo de contribuição, revisão e proveniência |
| [SECURITY.md](SECURITY.md) | Canal e orientações para reportar vulnerabilidades |
| [docs/design/BRAND-GUIDE.md](docs/design/BRAND-GUIDE.md) | Guia visual da marca |
| [docs/provenance/REGISTER.md](docs/provenance/REGISTER.md) | Registro de proveniência de componentes e ativos |

---

## Governança e contribuição

A Tina segue um processo de desenvolvimento **clean-room**: a origem de código, documentação, dependências e ativos deve ser verificável e registrada.

Regras essenciais:

1. Não introduza material de origem não aprovada.
2. Registre requisitos e decisões antes de transformar decisões de produto em implementação.
3. Crie uma branch específica para cada mudança; não faça commits diretamente em `main`.
4. Abra um Pull Request com escopo claro, justificativa e instruções de verificação.
5. Registre a proveniência de novos componentes, dependências e ativos conforme o processo do projeto.
6. Declare o uso de assistência de IA no PR e revise integralmente o resultado.
7. Aguarde a aprovação explícita do proprietário antes do merge.

Consulte [CONTRIBUTING.md](CONTRIBUTING.md) para o fluxo completo.

---

## Licença

**Software proprietário — todos os direitos reservados.**

A visibilidade pública do repositório não significa que o código esteja licenciado como software de código aberto. Consulte [LICENSE](LICENSE) e [LICENSING.md](LICENSING.md) para os termos aplicáveis.

---

<p align="center">
  <em>Tina — organização inteligente, autonomia operacional e controle nas mãos do proprietário.</em>
</p>
