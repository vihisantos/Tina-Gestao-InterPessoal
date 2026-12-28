# Plano de consolidação do MVP e primeiro instalador

**Data de planejamento:** 24/12/2026  
**Objetivo:** sair da sessão com uma decisão objetiva sobre o que já pode ser testado, uma execução local reproduzível e um caminho seguro até o primeiro instalador experimental.

> **Escopo honesto:** não é responsável prometer concluir todas as issues de autonomia, hierarquia, workflows, memória e Tina Cloud em um único dia. A meta de hoje é validar a base, encontrar bloqueadores reais, fechar o fluxo principal e preparar ou iniciar a distribuição experimental sem comprometer dados.

## Resultado esperado da sessão

1. Estado do repositório e do ambiente local documentado.
2. Frontend, backend e testes executados com resultados registrados.
3. Fluxo mínimo do proprietário e chat principal validado manualmente.
4. Bloqueadores de segurança, migrações e UX priorizados.
5. Decisão baseada em evidências: gerar instalador experimental hoje ou bloquear a distribuição e abrir tarefas específicas.
6. Issues e próximos passos organizados, sem declarar funcionalidades incompletas como prontas.

## Roteiro de trabalho para hoje

### Etapa 0 — Congelar o ponto de partida

- [ ] Confirmar branch, commit e árvore de trabalho local.
- [ ] Atualizar a cópia local a partir da branch aprovada, sem sobrescrever alterações não commitadas.
- [ ] Confirmar que não há migrations ou alterações locais não registradas.
- [ ] Salvar o SHA inicial e os resultados de CI como baseline.

**Gate:** não iniciar alterações de produto se houver mudanças locais desconhecidas ou divergência de branch sem diagnóstico.

**Baseline automatizado (Refs #187):** `npm run baseline` (ou
`node scripts/baseline-inventario.mjs`, com `--out <arquivo>` para salvar em
vez de imprimir) emite um relatório Markdown determinístico, sem segredos e
sem caminhos absolutos, com branch/SHA, árvore limpa ou suja (contagem e
nomes relativos, nomes sensíveis omitidos), versões de Node/npm/Rust quando
detectáveis (ausência registrada como ausente, sem falhar o relatório),
inventário das migrations versionadas (número, arquivo e SHA-256 dos bytes,
com lacunas e duplicidades da sequência), estado do bundle lido de
`src-tauri/tauri.conf.json` e alinhamento de versão entre manifestos. A
ferramenta não lê banco de dados, credenciais nem dados do usuário e não
escreve nada além da saída pedida. Ela cobre a parte mecânica desta etapa e
o inventário de arquivos da Etapa 5, mas **não** marca nenhum checkbox
manual acima como feito: atualizar a cópia local, conferir o Windows real e
inventariar instalações de verdade continuam sendo trabalho manual pendente.

### Etapa 1 — Reproduzir a validação técnica

Executar na máquina Windows de desenvolvimento:

```powershell
npm ci
npm run frontend:check
npm run frontend:build
npm run frontend:test
cargo +stable fmt --all -- --check
cargo +stable check --workspace --locked
cargo +stable test --workspace --locked
```

- [ ] Registrar versão de Windows, Node/npm, Rust e WebView2 (Node/npm/Rust saem no `npm run baseline` da Etapa 0 quando detectáveis; versão do Windows e do WebView2 seguem registro manual na máquina real).
- [ ] Comparar resultados com a CI do GitHub.
- [ ] Corrigir somente falhas reproduzíveis e manter cada correção em branch/PR própria.
- [ ] Não considerar testes de CI equivalentes a teste manual de instalação.

**Gate:** todos os comandos aplicáveis passam ou cada falha vira bloqueador rastreado, com log sem segredos.

### Etapa 2 — Validar o fluxo principal da Tina

Em execução de desenvolvimento:

- [ ] Abrir a aplicação e confirmar bootstrap.
- [ ] Criar/desbloquear o proprietário.
- [ ] Configurar credencial NVIDIA NIM pelo fluxo da aplicação.
- [ ] Criar uma conversa e enviar uma mensagem simples.
- [ ] Confirmar streaming, resposta final e tratamento de erro.
- [ ] Fechar e reabrir a aplicação; confirmar que sessão e mensagens persistiram.
- [ ] Confirmar que a chave não aparece em logs, banco, frontend ou arquivos versionados.
- [ ] Testar cancelamento de geração e recuperação de falha.

**Gate:** o chat só é considerado demonstrado quando a resposta real do provedor e a persistência após reinício forem observadas.

### Etapa 3 — Validar governança antes de ampliar autonomia

- [ ] Revisar autorização no backend para ações de funcionário.
- [ ] Verificar que funcionário não herda `Actor::Owner` nem credenciais do proprietário.
- [ ] Testar isolamento entre duas empresas/escopos.
- [ ] Confirmar que ações sensíveis são negadas por padrão ou exigem aprovação específica.
- [ ] Testar aprovação repetida, cancelamento, falha e idempotência.
- [ ] Confirmar trilha de auditoria para solicitação, aprovador, executor e resultado.

**Gate:** se algum teste negativo permitir escalada de privilégio ou acesso cruzado, bloquear a liberação de execução autônoma.

Issues principais: [#23](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/23), [#24](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/24), [#31](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/31) e [#34](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/34).

### Etapa 4 — Validar a experiência mínima de gestão

- [ ] Criar ou consultar uma organização.
- [ ] Confirmar departamentos e funcionários vinculados ao escopo correto.
- [ ] Confirmar cargo, superior, competências e modelo aprovado.
- [ ] Executar uma tarefa simples autorizada e observar o resultado.
- [ ] Confirmar que o proprietário consegue acessar diretamente o funcionário.
- [ ] Registrar lacunas de navegação, chat individual, sessões e Comando Central.

Issues relacionadas: [#30](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/30), [#35](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/35), [#76](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/76), [#77](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/77) e [#81](https://github.com/vihisantos/Tina-Gestao-InterPessoal/issues/81).

### Etapa 5 — Resolver a segurança de atualização do banco

- [x] Reproduzir a divergência histórica de checksum da migration inicial em cópia descartável de banco representativo (testes de `src/tests/migration_repair.rs` constroem o banco legado só com a 001 de `d42d7e1`).
- [ ] Inventariar quais versões/bancos podem ser afetados (conhecido até aqui: somente o checksum histórico de `d42d7e1`, LF/CRLF; instalações reais ainda não inventariadas). O `npm run baseline` da Etapa 0 inventaria as migrations versionadas do repositório (número, arquivo, SHA-256 dos bytes) para conferência de upgrade, mas inventário de arquivos do repo não é inventário de instalações reais, que segue pendente.
- [x] Desenhar estratégia forward-only com backup verificável e confirmação explícita (reparo histórico da 001 em `docs/integrity/MIGRATION-CHECKSUM-REPAIR.md`).
- [x] Criar testes de upgrade e falha segura do reparo histórico (LF/CRLF, schema divergente abortando sem escrever, schema já completo); rollback operacional/recuperação de instalação real segue pendente.
- [x] Não editar migration publicada, alterar checksum silenciosamente ou apagar banco para fazer o teste passar.

**Gate:** não distribuir atualização para instalações existentes enquanto a estratégia não preservar dados comprovadamente. O reparo histórico da 001 avança esta etapa (Refs #187), mas não a fecha: faltam inventário de instalações reais, teste de upgrade em Windows limpo e o instalador da Etapa 6.

### Etapa 6 — Preparar o instalador Windows

Somente após os gates anteriores:

- [x] Definir formato de distribuição (MSI/NSIS) e metadados.
- [x] Revisar `bundle.active`, ícones, identificador e configuração Tauri.
- [ ] Gerar bundle de release em ambiente Windows.
- [ ] Instalar em máquina/VM limpa sem toolchain de desenvolvimento.
- [ ] Testar primeira inicialização, criação do proprietário e configuração NVIDIA.
- [ ] Testar fechar/reabrir e persistência.
- [ ] Testar upgrade de uma versão anterior com banco de teste.
- [ ] Definir claramente se desinstalação preserva ou remove os dados (política definida abaixo; fechar só após confirmação prática em Windows limpo).
- [ ] Publicar artefato somente como alpha, com checksum, instruções e limitações.

**Metadados definidos (Refs #187, sem ativar distribuição):** em
`src-tauri/tauri.conf.json`, `bundle.active` continua `false` e nenhum
instalador foi gerado. O que ficou definido para quando os gates acima
permitirem ativar: alvos somente `nsis` e `msi` (Windows-only), categoria
`Business`, descrições curta e longa em pt-BR, `licenseFile` apontando para o
`LICENSE` proprietário da raiz e a lista completa de ícones existentes em
`src-tauri/icons/` (tamanhos PNG de 16 a 256, `128x128@2x`, `icon.png` e o
`icon.ico` obrigatório do Windows). No NSIS: instalação para o usuário atual
(`currentUser`, sem exigir administrador), idioma `PortugueseBR` sem seletor,
compressão `lzma` e ícones de instalador/desinstalador da Tina. No MSI (WiX):
idioma `pt-BR` e `upgradeCode` fixo versionado, para o Windows reconhecer
atualizações como o mesmo aplicativo. `allowDowngrades: false` evita voltar
para uma versão anterior sobre um banco já migrado. Uma guarda automatizada
(`src-frontend/tests/bundle-metadata.test.ts`, roda no `frontend:test` da CI)
falha se o bundle for ativado fora de hora, se a lista completa de ícones
mudar ou um ícone listado sumir, se o `upgradeCode` literal mudar, se
categoria, compressão, seletor de idioma ou modo de instalação do WebView2
divergirem do definido, se a versão divergir entre `tauri.conf.json`,
`Cargo.toml` e `package.json`, ou se o identificador desaparecer.

**Política de desinstalação:** os dados do usuário são preservados por padrão.
O schema Tauri 2 não tem campo para forçar ou proibir a remoção de dados no
NSIS (não existe `deleteAppDataOnUninstall` no `NsisConfig`); o desinstalador
padrão do Tauri só apaga os dados do aplicativo se o usuário marcar
explicitamente a caixa "Delete the application data" (ou passar
`/DELETEAPPDATA`). Sem essa marcação, `%APPDATA%\tina\tina.db` e as
credenciais permanecem após desinstalar. Essa política precisa ser confirmada
na prática no teste de instalação limpa/upgrade antes do alpha.

**Instalador de validação em CI (Refs #187):** o workflow
`.github/workflows/installer.yml` gera o instalador NSIS em runner Windows
(disparo manual, ou PR que mexe no instalador) ativando o bundle só naquela
execução via `--config`, e publica o resultado **somente como artefato da
execução** (14 dias), com checksum SHA-256 e as instruções de
[INSTALADOR-WINDOWS.md](INSTALADOR-WINDOWS.md) — nunca como release. O
`bundle.active` versionado continua `false` e o instalador não é assinado,
então o SmartScreen alerta; isso está dito nas instruções. O artefato
existe para rodar o checklist de instalação limpa/upgrade em Windows real.

**O que segue pendente nesta etapa:** `publisher` e `copyright` não foram
preenchidos porque o repositório não nomeia um titular (o `LICENSE` reserva
direitos sem identificar o titular e nenhuma razão social é citada); definir
esses campos é decisão do proprietário antes do alpha. Também seguem
pendentes: ativar `bundle.active` no arquivo versionado, gerar o MSI,
instalar em máquina/VM limpa a partir do artefato de CI, validar primeira
execução e persistência, testar upgrade com banco de teste e só então
publicar o alpha com checksum, instruções e limitações. Instalador gerado
em CI não é instalador validado.

**Gate:** bundle compilado não equivale a instalador validado. Se instalação limpa ou upgrade falhar, não publicar release.

## Ordem de prioridade após a sessão

### P0 — necessário para um alpha seguro

- Fluxo proprietário + chat principal persistente.
- Segurança de credenciais e isolamento.
- Aprovação e autorização de ações sensíveis.
- Estratégia de compatibilidade de migrations.
- Bundle e instalação/upgrade Windows.
- Backup, recuperação e política de desinstalação.

### P1 — consolidar a agência utilizável

- Ciclo completo de contratação, competências e escalonamento.
- Chats/sessões por funcionário.
- Navegação organizacional e Comando Central com dados reais.
- Agenda/workflows e recuperação de tarefas locais.
- Memória privada e continuidade de contexto conforme os requisitos aprovados.

### P2 — depois do MVP

- Planilhas, financeiro, briefing, reuniões, inbox e biblioteca de skills.
- Tina Cloud e operação de deployments, em trilha separada e sem antecipar execução remota.

## Critérios para declarar o primeiro alpha instalável

- Instalação limpa em Windows sem ambiente de desenvolvimento.
- Primeiro bootstrap e autenticação do proprietário.
- Chat NVIDIA NIM real com credencial protegida.
- Histórico preservado após reinicialização.
- Sem falhas críticas de autorização ou isolamento.
- Upgrade testado sem perda de dados.
- Desinstalação com política de dados explícita.
- CI e checklist manual verdes.
- Release identificada como alpha, com limitações e instruções.

## Registro da sessão

Preencher ao final:

- Commit/branch testados:
- Ambiente Windows:
- Resultados dos comandos:
- Resultado do fluxo manual:
- Resultado dos testes de segurança:
- Estado da migration legada:
- Bundle gerado:
- Instalação limpa validada:
- Decisão: **publicar alpha / bloquear publicação**:
- Issues criadas ou atualizadas:
