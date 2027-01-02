# Backup completo da instalação (issue #44)

Backup completo da instalação: exportar a instalação inteira, validar um
arquivo de backup e importar substituindo a instalação de destino, com tela
em Ajustes > Memória e dados sobre o núcleo (`src/infra/backup.rs`).
Sem migration nova.

## Formato (versão 1)

Arquivo `.tina-backup`, cifrado com senha própria do backup:

```text
[magic "TINABKP1"][u32 LE: tamanho do cabeçalho][cabeçalho JSON]
[AES-256-GCM( manifesto + itens )]
```

- **Cabeçalho em claro**: só parâmetros criptográficos (formato, KDF, cifra,
  salt, nonce, parâmetros do Argon2). Nenhum dado da instalação. O cabeçalho
  entra como dado associado (AAD) da cifra, então adulterar qualquer byte do
  arquivo — cabeçalho ou conteúdo — faz a leitura falhar.
- **Chave**: Argon2id a partir da senha do backup (12 a 256 caracteres), salt
  aleatório de 16 bytes, parâmetros padrão gravados no cabeçalho e validados
  com limites na leitura, teto de tamanho do cabeçalho e teto do trabalho
  combinado memória x passagens (cabeçalho forjado não trava a importação). Cifra AES-256-GCM com nonce aleatório de 12 bytes.
  Mesmas bibliotecas já usadas na recuperação de chave do proprietário.
- **Manifesto** (dentro da cifra): versão do formato, data/hora da exportação,
  versão do app, versão de schema (maior migration do banco), identidade da
  instalação e do proprietário, lista de segredos excluídos e, por item,
  nome, tamanho e SHA-256.
- **Itens**: `tina.db` — snapshot consistente via `VACUUM INTO` (WAL já
  integrado, nunca cópia de banco aberto) — e `config.json` — somente
  configurações não secretas (NVIDIA sem chave, segurança, funcionalidades),
  sem caminhos da máquina de origem.

## Segredos: o que fica fora, e por quê

Decisão registrada: **segredo nenhum vai em texto puro, e os segredos do
cofre do Windows ficam fora do backup** (não cifrados dentro dele):

| Segredo | Onde vive | No backup |
| --- | --- | --- |
| Chave NVIDIA | Cofre do Windows (`Tina.NVIDIA`) | Fora. Colar de novo após importar em outro PC |
| Chave do cofre do proprietário | Cofre do Windows | Fora. Restaurada no login a partir da cópia cifrada `owner_key_recovery` que já existe no banco |
| Chaves privadas de assinatura dos agentes | Cofre do Windows | Fora. O banco só tem chaves públicas; credenciais podem precisar de reemissão |
| Âncora externa da cadeia de auditoria | Cofre do Windows | Fora. A ausência é tratada na abertura; a âncora do PC novo nasce do uso local |
| Senha do proprietário / kit de recuperação | Hash Argon2id e cópia cifrada no banco | Viajam dentro do banco, que viaja cifrado |

Motivo: um arquivo de backup que carrega a chave NVIDIA e a chave do cofre
viraria a chave de tudo para quem obtiver o arquivo e a senha. Fora do
backup, o pior caso continua limitado aos dados da instalação, e reconectar
o provedor após a migração é o comportamento esperado. A senha do backup é
independente da senha do proprietário; **senha do backup perdida não tem
recuperação** — o arquivo é ilegível sem ela, sem falsa promessa.

## Exportar

`export_backup(pool, config, destino, senha)`:

1. Valida a senha, recusa diretório de dados vazio (sem snapshot em
   caminho relativo ou no temporário do sistema, igual à validação)
   e recusa destino já existente (nunca sobrescreve).
2. Gera snapshot consistente dentro do diretório de dados, confere
   integridade e que a identidade completa da configuração (instalação e
   proprietário) bate com o banco (configuração trocada não exporta).
3. Monta manifesto com SHA-256 por item, cifra e grava sem sobrescrever.
4. Relê e decifra o arquivo gravado em memória antes de declarar sucesso;
   se não conferir, remove o arquivo e falha.
5. Devolve manifesto, tamanho e SHA-256 do arquivo para conferência externa.

## Validar (sem importar)

`validate_backup(arquivo, senha, diretório de dados)` confere, sem
importar nada: senha e autenticidade (GCM), checksums dos itens,
integridade do SQLite (`integrity_check` e `foreign_key_check`) sobre o
banco candidato em staging dentro do diretório de dados da instalação
(`.tina-backup-validate-*.db`, nome oculto e único, escrita sem
sobrescrever, removido ao fim em sucesso ou erro — nunca no diretório
temporário do sistema),
compatibilidade de schema (backup de versão mais nova do app é recusado com
orientação de atualizar; backup antigo importa e as migrations avançam na
abertura normal), tabelas esperadas e identidade completa (instalação e
proprietário) batendo entre manifesto, configuração e banco — manifesto e
configuração coerentes entre si mas divergentes do banco são recusados. Devolve o manifesto para a tela mostrar o
que seria importado.

## Importar

`import_backup(arquivo, senha, diretório de destino, confirmação)`:

1. Exige a confirmação explícita digitada `IMPORTAR` antes de qualquer
   escrita.
2. Valida tudo (acima, numa leitura só do arquivo) e prepara banco e
   configuração em staging dentro do destino (mesmo volume, troca final
   por rename), conferindo de novo a identidade completa no staging.
3. **Backup prévio verificado do destino** em `backups/pre-import-*.db`
   (snapshot `VACUUM INTO` + integridade; se o banco atual estiver ilegível,
   cópia byte a byte de banco/WAL/SHM conferida por SHA-256, para nunca
   destruir a única cópia) e cópia do `tina.toml` anterior. Se preservar o
   destino falhar, nada é importado.
4. Troca banco e configuração por rename e verifica o banco já no lugar
   (identidade completa incluída). Banco, WAL e SHM anteriores são movidos
   para o staging, nunca apagados antes da verificação: falha em qualquer
   ponto devolve banco, WAL, SHM e configuração anteriores byte a byte
   (rollback) e propaga o erro. Se não havia `tina.toml` anterior, a
   configuração importada é removida no rollback, para não sobrar
   identidade importada sobre o banco antigo.
5. A identidade da instalação importada é preservada (organizações,
   funcionários, conversas e memória continuam dela); os caminhos da
   configuração passam a ser os do destino.

Quem chama deve garantir que o app não está com o banco do destino aberto
durante a importação — a tela fecha o acesso antes de chamar o núcleo (ver
"Tela" abaixo). Importar a mesma instalação em dois PCs ao mesmo tempo
continua sendo responsabilidade do proprietário: as duas cópias divergem a
partir daí.

## Tela (Ajustes > Memória e dados)

`BackupSettings.svelte` sobre comandos IPC em
`src-tauri/src/commands/backup.rs`, todos exigindo sessão do proprietário e
com erros humanizados sem detalhe interno:

- **Exportar**: diálogo nativo de salvar (`tauri-plugin-dialog` usado só
  pelo lado Rust, sem dependência JS nem capability nova; versão fixada na
  última compatível com o tauri do `Cargo.lock`), senha do backup com
  confirmação e aviso de que ela não tem recuperação. Destino ocupado nunca
  é sobrescrito: o nome ganha sufixo numerado e a tela mostra o caminho
  final real, tamanho e resumo do manifesto.
- **Importar**: diálogo nativo de abrir, senha e botão **Verificar backup**
  (validação completa sem tocar a instalação, mostrando data, itens,
  tamanhos e segredos excluídos). Só depois aparece o campo de confirmação
  digitada `IMPORTAR` e o botão de substituir.
- **Fechamento e reinício**: confirmação e validação acontecem antes de
  fechar o banco, então senha errada falha com o app vivo. Na troca, o pool
  é fechado (com recusa se houver conversa em andamento) e qualquer
  desfecho pede reinício pela própria tela, para reabrir o banco importado
  ou o anterior preservado. Após importar, a entrada é com a senha do
  proprietário da instalação restaurada e a chave NVIDIA é colada de novo.

## Limites honestos desta entrega

- Sem recorrência/agendamento de backup e sem nuvem.
- Arquivo limitado a 2 GiB na leitura; conteúdo é processado em memória.
- Banco SQLite em repouso continua sem cifra própria (decisão separada);
  o arquivo de backup, sim, é cifrado.
- Validação em Windows limpo (instalar, importar, entrar) entra com a tela
  e o instalador (#187); aqui os testes rodam só em bancos descartáveis.
- Os stagings em texto puro (validação `.tina-backup-validate-*.db`,
  snapshot da exportação e `.tina-import-*` da importação) vivem dentro
  do diretório de dados e são removidos ao fim de cada operação; um
  crash no meio ainda pode deixar esse resíduo dentro dos dados —
  apagável à mão, nunca confundido com o `tina.db` ativo —, mas não
  mais fora deles, como no temporário do sistema. Se a remoção do
  staging da validação ou do snapshot da exportação falhar sem crash,
  a operação falha nomeando o resíduo para remoção manual, em vez de
  declarar sucesso em silêncio; quando já havia um erro principal, os
  dois aparecem juntos — cada lado entra só pela forma segura de IPC
  (domínio limpo como está, orientação conhecida pela orientação,
  interno ou contaminado pela falha genérica do backup) e o nome do
  resíduo, só o nome base sem caminho nem extensão e só no formato
  gerado pelo staging (`.tina-backup-snapshot-<uuid>` ou
  `.tina-backup-validate-<uuid>`; nome fora desse formato não é
  exibido), aparece junto mesmo quando o texto de um dos lados é
  substituído, inclusive se a própria falha de limpeza for interna
  ou contaminada.
- A importação pela tela fecha o banco e exige reinício; se o proprietário
  não reiniciar, o app fica sem banco até fechar e reabrir.
- `installations.root_path` dentro do banco mantém o caminho da máquina de
  origem após importar (a configuração é reescrita para o destino, o banco
  não); hoje é só exibição, sem uso funcional.
- Crash exatamente entre mover o banco antigo e renomear o novo deixa o
  destino sem `tina.db` (antigo no staging, backup prévio íntegro em
  `backups/`); recuperável à mão, sem recuperação automática nesta entrega.
