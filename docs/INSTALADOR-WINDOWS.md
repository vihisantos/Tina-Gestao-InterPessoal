# Instalador Windows da Tina — validação (Refs #187)

Este documento acompanha o instalador NSIS gerado pela CI
(`.github/workflows/installer.yml`) como **artefato de validação**.
Ele não é uma release nem um alpha publicado: serve para testar
instalação limpa e upgrade em Windows real antes de qualquer
distribuição. O bundle continua inativo em
`src-tauri/tauri.conf.json`; a CI ativa o empacotamento só naquela
execução, via `--config`.

## O que o artefato contém

- `Tina_<versão>_x64-setup.exe` — instalador NSIS para o usuário
  atual (sem exigir administrador), em português do Brasil.
- `Tina_<versão>_x64-setup.exe.sha256` — checksum SHA-256 do
  instalador, no formato `<hash>  <nome do arquivo>`.
- Este documento.

O artefato fica disponível por 14 dias na execução do workflow
`installer-windows` (disparo manual ou PR que mexe no instalador).
Ele não é publicado em releases do GitHub.

## Antes de instalar: confira o checksum

No PowerShell, na pasta onde baixou os arquivos:

```powershell
Get-FileHash .\Tina_0.1.0_x64-setup.exe -Algorithm SHA256
Get-Content .\Tina_0.1.0_x64-setup.exe.sha256
```

Os dois hashes precisam ser idênticos. Se diferirem, apague o
arquivo e baixe de novo; não instale um instalador que não confere.

## Aviso honesto: sem assinatura de código

O instalador **não é assinado** (publisher e certificado são decisão
do proprietário, ainda pendente na #187). Por isso o Windows
SmartScreen mostra um alerta de aplicativo desconhecido. Isso é
esperado neste estágio de validação e não deve ser contornado em
máquina de outra pessoa sem ela saber exatamente o que está
instalando e de onde veio o arquivo (artefato da CI deste
repositório, com checksum conferido).

## Instalar

1. Execute o instalador e siga o assistente em português.
2. A Tina instala para o usuário atual; não pede administrador.
3. Se o Microsoft Edge WebView2 não estiver presente, o instalador
   baixa e instala o runtime silenciosamente (é o único download
   do processo; os dados da Tina ficam na máquina, local-first).
4. Na primeira abertura, o fluxo de primeiro uso guia a criação da
   conta do proprietário, a chave NVIDIA NIM e a primeira
   organização/funcionário.

Os dados ficam em `%APPDATA%\tina\` (banco `tina.db` e arquivos do
app). A chave NVIDIA fica no cofre de credenciais do Windows, fora
do banco.

## Atualizar (upgrade)

Execute o instalador da versão nova por cima da instalação atual.
A atualização preserva `%APPDATA%\tina\` e o cofre; o banco é
migrado na abertura, de forma forward-only. Downgrade é bloqueado
(`allowDowngrades: false`): voltar para uma versão anterior sobre
um banco já migrado não é suportado. Antes de atualizar uma
instalação com dados reais, exporte um backup em
**Ajustes > Memória e dados**.

## Desinstalar e os dados

Desinstalar pelo Windows remove o programa e, **por padrão,
preserva os dados** em `%APPDATA%\tina\` e as credenciais do
cofre. Os dados só são apagados se a caixa de remover os dados do
aplicativo for marcada explicitamente no desinstalador. Reinstalar
depois reencontra os dados preservados.

## Checklist de validação em Windows limpo

Registrar resultado de cada item (passou/falhou, versão do Windows,
commit do artefato) antes de declarar qualquer alpha:

- [ ] Checksum do instalador conferido.
- [ ] Instalação limpa sem toolchain de desenvolvimento.
- [ ] Primeira abertura: criar conta, colar e testar a chave
      NVIDIA, criar organização e funcionário, primeiro chat.
- [ ] Fechar e reabrir: sessão, histórico e dados persistem.
- [ ] Upgrade por cima de instalação com banco de teste: dados e
      cofre preservados, sem perda.
- [ ] Desinstalação sem marcar remover dados: programa some,
      `%APPDATA%\tina\` permanece; reinstalação reencontra os dados.
- [ ] Desinstalação marcando remover dados: dados apagados de
      verdade.

## Limitações deste estágio

- Sem assinatura: SmartScreen alerta (acima).
- Só NSIS neste artefato; o MSI (WiX) segue configurado mas não é
  gerado pela CI de validação.
- CI verde e instalador gerado **não** equivalem a instalador
  validado: falta o checklist acima em Windows real/limpo e a
  decisão de publisher/copyright do proprietário.
