# Instalação da Tina no Windows

Estado atual (Refs #187): o bundle NSIS está ativo em
`src-tauri/tauri.conf.json` e o workflow
`.github/workflows/instalador-windows.yml` gera o instalador em Windows e o
publica como **artifact da execução**, com um arquivo `.sha256` ao lado.
Isso ainda **não é uma release nem um alpha publicado**: instalação limpa,
upgrade e desinstalação em Windows real continuam pendentes de validação, e
o nome do publicador (`publisher`/`copyright`) segue como decisão do
proprietário antes de assinar ou publicar qualquer artefato.

## Formato escolhido: NSIS, usuário atual

- Alvo único nesta etapa: **NSIS** (`bundle.targets: ["nsis"]`), com
  `installMode: currentUser` — instala só para o usuário atual, sem exigir
  conta de administrador, em português do Brasil (`PortugueseBR`, sem
  seletor de idioma) e compressão `lzma`.
- O MSI (WiX) **não** é gerado nesta etapa: ele instalaria para a máquina e
  traria uma segunda superfície de validação (upgradeCode, escopo por
  máquina) antes de a primeira estar provada em Windows limpo. A
  configuração `windows.wix` (idioma `pt-BR` e `upgradeCode` fixo) fica
  preservada no `tauri.conf.json` para quando o MSI entrar, sem mudar o
  código de upgrade já versionado.
- `allowDowngrades: false`: o instalador não volta para uma versão anterior
  sobre um banco já migrado.
- O WebView2 é obtido pelo `downloadBootstrapper` silencioso quando falta
  na máquina; sem internet nessa primeira instalação, essa etapa pode
  falhar e a instalação deve ser refeita com conexão.

## Gerar e conferir o instalador (artifact)

1. No GitHub, abra **Actions → instalador-windows → Run workflow** (ou
   baixe o artifact de uma execução já concluída). O workflow também roda
   em PRs e pushes na `main` que alteram os insumos do bundle.
2. Baixe o artifact `tina-instalador-nsis-<sha>`: ele contém o
   `Tina_<versão>_x64-setup.exe` e o `Tina_<versão>_x64-setup.exe.sha256`.
3. Confira o checksum antes de executar, no PowerShell:

   ```powershell
   Get-FileHash .\Tina_<versão>_x64-setup.exe -Algorithm SHA256
   Get-Content .\Tina_<versão>_x64-setup.exe.sha256
   ```

   Os dois hashes precisam ser idênticos. Se divergirem, apague o arquivo e
   baixe de novo; nunca execute instalador com checksum divergente.
4. O artifact expira em 14 dias e não é uma release: ele serve para teste
   interno e para a validação em Windows limpo da #187.

## Aviso do Windows (SmartScreen) — limitação honesta

O instalador **não é assinado digitalmente** e ainda não tem publicador
definido. Por isso o Windows tende a mostrar o alerta do SmartScreen
("O Windows protegeu o computador" / editor desconhecido) ao executar. Isso
é esperado nesta etapa e não significa, por si só, que o arquivo esteja
adulterado — a conferência de integridade disponível hoje é o SHA256
acima, vindo da mesma execução do workflow. Assinatura com certificado e
nome de publicador são decisão pendente do proprietário (pessoa ou empresa)
antes de qualquer distribuição para terceiros; nenhum nome foi inventado
na configuração.

## Instalação limpa

1. Execute o `Tina_<versão>_x64-setup.exe` conferido. A instalação é para o
   usuário atual e não pede administrador.
2. Ao abrir a Tina pela primeira vez, ela cria os dados locais em
   `%APPDATA%\tina\` (banco `tina.db`, configuração `tina.toml` e logs) e
   guarda os segredos no **cofre do Windows** (Credential Manager), fora do
   banco e fora da pasta do programa.
3. Siga o primeiro uso guiado: conta do proprietário, chave NVIDIA e
   primeira organização/funcionário. A chave NVIDIA fica no cofre do
   Windows, nunca em texto puro no banco ou em arquivo de configuração.

## Upgrade (instalar versão nova sobre a atual)

- Feche a Tina e execute o instalador da versão nova por cima da instalação
  existente. O programa é substituído; os dados em `%APPDATA%\tina\`
  (banco, configuração e logs) e os segredos no cofre do Windows **não são
  tocados pelo instalador** e continuam valendo para a versão nova.
- Na primeira abertura, migrations novas são aplicadas de forma incremental
  sobre o banco existente. Migration publicada nunca é editada; em
  incompatibilidade, a Tina falha de forma segura e preserva o banco, sem
  apagar nem recriar dados automaticamente (ver `AGENTS.md`).
- Antes de um upgrade importante, exporte um backup completo em
  **Ajustes → Memória e dados** (ver `docs/integrity/BACKUP.md`). O backup
  não carrega os segredos do cofre: ao importar em outro PC, a chave NVIDIA
  é colada de novo.
- Downgrade não é suportado (`allowDowngrades: false`).

## Desinstalação e política de dados

**Política: desinstalar preserva os dados por padrão.**

- Desinstalar pelo Windows (Configurações → Aplicativos → Tina) remove o
  programa, mas **mantém** `%APPDATA%\tina\` (banco, configuração e logs) e
  os segredos no cofre do Windows. Reinstalar depois reencontra os dados.
- A única exceção é a caixa explícita **"Delete the application data"** do
  desinstalador NSIS (ou a flag `/DELETEAPPDATA`): só marcando essa caixa os
  dados do aplicativo são apagados na desinstalação. Sem a marcação, nada
  é apagado.
- Apagar tudo manualmente, se for a intenção: desinstale sem a caixa, depois
  apague a pasta `%APPDATA%\tina\` e remova as credenciais da Tina no
  Gerenciador de Credenciais do Windows. Faça isso só com backup exportado
  se houver qualquer chance de querer os dados de volta — não há lixeira
  nem recuperação depois.
- Esta política está definida na configuração e neste documento, mas a
  confirmação prática (instalar limpo, atualizar, desinstalar com e sem a
  caixa) ainda precisa acontecer em Windows real antes de publicar alpha,
  como pede a issue #187.

## O que falta para virar distribuição

- Validação em Windows limpo (instalação, primeira execução, upgrade com
  banco de teste, desinstalação) — CI verde não substitui.
- Decisão do proprietário sobre `publisher`/`copyright` e certificado de
  assinatura, para o SmartScreen parar de alertar.
- Só depois disso, publicar artefato versionado como alpha, com checksum,
  estas instruções e as limitações declaradas.
