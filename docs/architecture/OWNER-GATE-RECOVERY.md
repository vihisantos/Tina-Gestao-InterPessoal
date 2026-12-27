# Tela de portão, kit de recuperação e reset de acesso

Aprovado pelo proprietário em 27/12/2026. Este documento descreve o que a
entrada da Tina faz hoje, sem prometer o que ainda não existe.

## O que protege o quê

- **Senha mestra**: hash Argon2id em `owner_accounts` (migration 007),
  12 a 256 caracteres, bloqueio de 15 minutos após 5 tentativas erradas.
- **Chave do cofre**: 256 bits aleatórios no Windows Credential Manager
  (serviço `Tina/owner/database-key/v1`), reservada para criptografia
  futura do banco.
- **Cópia derivada da senha**: a chave do cofre cifrada com AES-256-GCM e
  chave derivada por Argon2id da senha (`owner_key_recovery`, migration
  008). Restaura a entrada do cofre se o perfil do Windows for perdido.
- **Kit de recuperação** (migration 044, aditiva): hash Argon2id da chave
  de recuperação e uma segunda cópia cifrada da chave do cofre, derivada
  da chave de recuperação. A chave legível (8 grupos de 4, alfabeto sem
  caracteres ambíguos, 160 bits) é mostrada **uma única vez** no primeiro
  acesso, numa recuperação e numa regeneração. Ela nunca é persistida.

**Limite honesto**: o SQLite ainda **não é cifrado**. Senha e kit são
travas do aplicativo e protegem a chave do cofre, não o arquivo do banco.

## Fluxos

1. **Primeiro acesso** em etapas: nome, senha com requisitos vivos e
   força, confirmação, kit com copiar/baixar arquivo, confirmação de que
   guardou e verificação de um trecho antes de concluir.
2. **Entrada**: card central com a mascote, saudação com nome, um campo
   de senha com mostrar/ocultar, Caps Lock, foco automático, Enter entra,
   erro humano com tentativas restantes e contagem regressiva no
   bloqueio. Diagnóstico (ambiente, banco, ponte) mora em **Ajustes**,
   dentro do app desbloqueado.
3. **Esqueci minha senha, com a chave**: define senha nova, recifra a
   cópia derivada da senha, gera chave de recuperação nova (a usada
   morre), encerra a sessão e registra auditoria. Rate-limit próprio do
   kit, independente do bloqueio da senha.
4. **Esqueci minha senha, sem a chave**: painel honesto e reset com
   confirmação digitada (`REDEFINIR`). Antes de apagar qualquer coisa,
   backup automático do banco ao lado do arquivo original, verificado
   por integridade e presença da instalação. Apaga só conta, cópia
   derivada da senha, kit e a entrada do cofre; os dados são preservados
   porque hoje o banco não é cifrado. **Quando houver criptografia em
   repouso, reset sem a chave significará perda dos dados cifrados.**
5. **Ajustes** (app desbloqueado): trocar senha com a senha atual,
   gerar/regenerar a chave de recuperação e bloquear a sessão. Contas
   anteriores ao kit geram a primeira chave aqui.

Recuperação, troca de senha, regeneração e reset registram evento na
trilha organizacional existente (`organizational_audit_events`,
append-only), sem nenhum segredo.

## Erros do portão

`sign_in_owner`, `recover_owner_access`, `change_owner_password` e
`regenerate_owner_recovery_key` devolvem erro estruturado
(`code`, `message`, `attemptsRemaining`, `lockedUntil`) com mensagem
humana em pt-BR. `owner_status` expõe `lockedUntil`,
`attemptsRemaining`, `recoveryConfigured` e o bloqueio do kit, sem
expor segredo.
