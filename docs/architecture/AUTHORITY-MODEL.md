# Modelo de Autoridade — Tina Platform

**Status:** Implementado | **Fase:** 2 — Fundação Organizacional  
**Issue:** #1 — Auditoria técnica e arquitetura do domínio organizacional

> **Estado real da implementação:** login local do proprietário, sessão autenticada e autorização central **estão implementados** (desde a PR #16 e evoluções posteriores). O login vive em `src/core/owner_auth.rs` (conta local com senha protegida por Argon2id, sessão apenas em memória com expiração e chave de 256 bits no cofre do Windows). A autorização vive na política central de `src/core/authorization.rs`, que nega por padrão e é aplicada pelo backend em toda ação administrativa. O banco e o arquivo local de configuração também mantêm `installation_id` e `owner_uuid`, e a inicialização confere se ambos correspondem. Este documento descreve o comportamento entregue; limites restantes estão nomeados na seção 7.

---

## 1. Princípio Fundamental

**O proprietário (owner) é a autoridade máxima absoluta da instalação.**

Nenhum outro ator — nem mesmo Tina Central, Diretores ou Gerentes — pode:
- Revogar a autoridade do proprietário
- Bloquear o acesso do proprietário a qualquer funcionário
- Impedir que o proprietário consulte informações autorizadas
- Alterar permissões para ultrapassar o proprietário
- Criar hierarquia superior ao proprietário

---

## 2. Identidade, Autenticação e Autorização do Proprietário

### 2.1 Identidade

O proprietário é identificado por `installations.owner_uuid` (coluna TEXT).

**Decisão Arquitetural:** Não há tabela `owners` separada. O proprietário é:
- Representado por um UUID único
- Persistido na tabela `installations`
- Mantido também na configuração local para identificar a instalação
- Comparado com o registro persistido durante a inicialização; divergências interrompem o bootstrap
- **Não é uma credencial e, isoladamente, não prova que a pessoa usando o aplicativo é o proprietário**

### 2.2 Autenticação — implementada (`src/core/owner_auth.rs`)

O frontend **não envia** o UUID do proprietário como prova de autenticação. A autenticação é local e resolvida no backend:

1. No primeiro acesso, o proprietário cria a conta local: a senha é protegida com **Argon2id** (hash em `owner_accounts.password_hash`, migration 007) e uma chave aleatória de 256 bits é guardada no **cofre do Windows**, com backup de recuperação cifrado pela senha (`owner_key_recovery`, migration 008).
2. O login verifica a senha contra o hash Argon2id, com bloqueio temporário após tentativas falhas repetidas, e confere a chave do cofre contra o backup autenticado.
3. A sessão desbloqueada vive **apenas em memória**, com expiração configurável; bloquear ou expirar a sessão nega toda ação administrativa seguinte. Não há token persistente de proprietário.
4. A revalidação de sessão imediatamente antes do commit (`commit_owner_write_checked` com `SessionGuard`, em `src/infra/audit.rs`) existe nos fluxos de chat/planos (`src/infra/chat_tools.rs`): se a sessão expirou ou mudou durante a transação, nada é confirmado. As escritas organizacionais genéricas (empresa, departamento, cargo, funcionário) conferem a sessão desbloqueada e a política central na entrada da operação e abrem a transação com `begin_owner_write` (que valida instalação e proprietário no contexto de autoria), sem marcador de frescor de sessão pré-commit.

A presença de `owner_uuid` na configuração e no banco, isoladamente, continua não autenticando ninguém — quem autentica é a sessão desbloqueada pelo login.

### 2.3 Autorização — política central implementada (`src/core/authorization.rs`)

A autorização é determinada pelo backend **com base em quem está executando a operação**, não por IDs passivamente recebidos do frontend.

**Regra crítica:** IDs recebidos do frontend são **seletores** que precisam ser validados contra o escopo resolvido no backend.

A política central (`AuthorizationPolicy::authorize`) nega por padrão e decide assim:

- **Escopo de instalação primeiro:** contexto e recurso precisam pertencer à mesma instalação; divergência ou instalação vazia nega, mesmo para o proprietário.
- **Proprietário autenticado:** pode ler, escrever, administrar hierarquia e permissões em qualquer empresa da própria instalação. A troca de proprietário (`ChangeOwner`) é negada pela política comum e exige o fluxo de recuperação dedicado.
- **Funcionário autenticado:** pode apenas **ler** recursos da própria empresa. Escritas e execuções de ferramentas de funcionários exigem, além desta política, uma concessão individual explícita e ativa verificada em `infra::agent_permissions` (migration 027); sem concessão correspondente, são negadas — e a negação de ferramenta gera evento `denied` na trilha.
- **Contexto verificado:** `ActorContext` só é construído por um resolvedor autenticado no backend (`ActorContext::verified`, crate-private); nunca é desserializado do IPC.

Os comandos organizacionais aplicam essa política via `TinaApp::require_owner` (sessão desbloqueada + política central) e validam o escopo de instalação/empresa nos repositórios antes de gravar. Escritas organizacionais negadas — por sessão bloqueada, por escopo ou por validação de autoridade — registram evento `denied` na trilha de auditoria organizacional, sem vazar detalhe interno; falhas de negócio não geram evento.

## 3. Proprietário vs Funcionário

### 3.1 O Proprietário NÃO é um funcionário

O proprietário:
- **Não está na tabela `employees`**
- **Não tem `position_id`**
- **Não pode ser "desativado"**
- **Não faz parte de relações hierárquicas**
- **Não é identificado por `employee_id`**

### 3.2 Diferenciação Clara

| Aspecto | Proprietário | Funcionário |
|---------|--------------|------------- |
| Identificador | `owner_uuid` em `installations` | `id` em `employees` |
| Tabela | `installations` | `employees` |
| Busca no DB | `SELECT ... FROM installations WHERE owner_uuid = ?` | `SELECT ... FROM employees WHERE id = ?` |
| Acesso total | Sim (hardcodeado) | Condicional (hierarquia + authority_level) |

### 3.3 Como a implementação decide (resumo do código)

```rust
// src/core/authorization.rs — política central, nega por padrão
AuthorizationPolicy::authorize(&context, operation, resource_scope)?;
// - instalação do contexto != instalação do recurso  => negado
// - Actor::Owner + ChangeOwner                      => negado (fluxo dedicado)
// - Actor::Owner + demais operações                  => permitido
// - Actor::Employee + Read na própria empresa        => permitido
// - Actor::Employee + qualquer outra operação        => negado
//   (escrita/ferramenta de funcionário ainda exige concessão
//    ativa em infra::agent_permissions)

// src/lib.rs — porta das ações administrativas
TinaApp::require_owner(operation)?;
// exige sessão desbloqueada (owner_auth) e aplica a política
// central com Actor::Owner resolvido no backend
```

A empresa de um funcionário é resolvida no backend pela cadeia funcionário → cargo → departamento → empresa, sempre escopada à instalação autenticada; funcionário de outra instalação não resolve empresa e a escrita é negada por escopo.

---

## 4. Hierarquia de Autoridade

```
┌─────────────────────────────────────────────────────────┐
│                    PROPRIETÁRIO (Owner)                 │
│  - UUID da instalação                                   │
│  - ACESSO TOTAL: qualquer funcionário via employee_id    │
│  - Pode criar/alterar/excluir empresas, depts, cargos   │
│  - Não é funcionário (não está em employees table)       │
└────────────────────────┬────────────────────────────────┘
                         │
            ┌────────────┴────────────┐
            ▼                         ▼
┌───────────────────────┐   ┌───────────────────────┐
│   TINA CENTRAL        │   │     DIRETOR(S)        │
│ (Coordenador)         │   │ (authority_level > 0) │
│ - Coordena agentes    │   │ - Pode gerenciar      │
│ - NÃO pode            │   │   departamentos/cargos│
│   ultrapassar owner   │   │ - Limites definidos   │
└───────────────────────┘   └───────────────────────┘
            │                         │
            ▼                         ▼
┌───────────────────────────────────────────────────────┐
│              CHEFE(S) → ANALISTA(S)                   │
│              (Nível hierárquico variável)             │
│  - Supervisionam analistas menores                    │
│  - Reportam a Diretores ou Chefe                      │
└───────────────────────────────────────────────────────┘
```

---

## 5. `authority_override` NÃO é Acesso Ilimitar

### 5.1 Declaração

**O campo `authority_override INTEGER` em `employees` NÃO concede acesso ilimitado automaticamente.**

### 5.2 Política Explícita

Toda verificação de permissão passa pela política explícita do backend (`AuthorizationPolicy` em `src/core/authorization.rs`), sem privilégio implícito por cargo, nível de autoridade ou `authority_override`. Concessões de ferramentas a funcionários são individuais, explícitas e revogáveis (`infra::agent_permissions`, migration 027), com concessão, revogação e negação auditadas.

### 5.3 Importância

- `authority_override = 1` indica **elegibilidade** a certas operações
- A **autorização real** depende de regras de negócio
- Nenhum funcionário pode ultrapassar o proprietário

---

## 6. Testes de Autoridade (implementados)

A política central tem testes unitários em `src/core/authorization.rs`, e os caminhos do proprietário têm testes de integração em `src/tests/audit.rs`, `src/tests/owner_auth.rs` e `src/tests/ipc_organizacional.rs`:

| Teste | Descrição | Resultado |
|-------|-----------|-----------|
| T1 | Proprietário administra várias empresas da própria instalação | ✅ permitido (`owner_can_manage_multiple_companies`) |
| T2 | Proprietário tenta cruzar instalações | ❌ negado (`owner_cannot_cross_installations`) |
| T3 | Funcionário lê apenas a própria empresa | ✅/❌ conforme o escopo (`employee_reads_only_own_company`) |
| T4 | Funcionário tenta escrever, gerir hierarquia/permissões ou trocar o proprietário | ❌ negado (`employee_cannot_escalate_permissions`) |
| T5 | Funcionário sem empresa no recurso (acesso global) | ❌ negado (`no_global_access_for_employee`) |
| T6 | Troca de proprietário pela política comum | ❌ negado, exige fluxo dedicado (`owner_change_requires_dedicated_flow`) |
| T7 | Escrita organizacional com sessão bloqueada ou alvo fora de escopo | ❌ negado e registrado como `denied` na trilha (`generic_org_writes_denied_by_session_scope_and_authority_are_recorded`) |

---

## 7. Decisão Final e estado de entrega

- **owner_uuid** identifica o proprietário declarado no registro da instalação; não é credencial de autenticação
- A conferência entre configuração e banco detecta divergência de identidade e interrompe a inicialização
- **Autenticação local implementada**: conta com senha Argon2id, sessão em memória com expiração, chave no cofre do Windows com backup de recuperação (`src/core/owner_auth.rs`)
- **Autorização por identidade implementada**: política central que nega por padrão (`src/core/authorization.rs`), aplicada pelo backend com escopo de instalação e empresa, e concessões individuais de ferramentas para funcionários (`infra::agent_permissions`)
- O **frontend não envia credenciais nem IDs de autorização**; IDs recebidos são seletores validados no backend
- **authority_override** é um atributo, não uma permissão automática
- O **proprietário não é funcionário** — são identidades distintas
- Limites conhecidos: o SQLite ainda não é criptografado pela chave do cofre (a chave está reservada para uso futuro no banco); a autenticação de funcionários como atores de sessão própria segue o modelo de concessão por ferramenta, sem login de funcionário no aplicativo
