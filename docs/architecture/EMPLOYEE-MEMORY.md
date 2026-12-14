# Memória profissional dos funcionários (issue #59)

## Visão geral

Cada funcionário IA tem uma **memória profissional individual**:
aprendizados explícitos, com origem registrada, que só passam a valer
depois de revisão do proprietário. A memória é auditável e revogável:
nada é editado nem apagado — correções são novas versões encadeadas e
revogações preservam o histórico completo.

O vínculo é com a matrícula permanente do funcionário
(`employees.id`, migration 024): transferências de cargo ou de
departamento dentro da empresa preservam a memória integralmente. Não
existe compartilhamento automático entre funcionários, empresas ou
instalações — toda leitura exige o escopo exato (instalação, empresa e
funcionário), resolvido no backend a partir da sessão do proprietário.

## Ciclo de aprendizado supervisionado

| Estado | Significado |
| --- | --- |
| `candidate` (aguardando revisão) | Aprendizado proposto, ainda **não** é memória vigente. |
| `approved` (vigente) | Aprovado na revisão; é a memória utilizável do funcionário. |
| `rejected` (rejeitada) | Rejeitado na revisão; nunca utilizável, permanece no histórico. |
| `revoked` (revogada) | Foi vigente e depois revogado, com motivo obrigatório. |
| `superseded` (substituída) | Substituído por uma versão mais nova aprovada. |

Regras do ciclo:

- Toda entrada nasce `candidate`, com **proveniência obrigatória**:
  categoria, conteúdo, tipo de origem, referência verificável à origem
  e, quando houver, contexto da origem. A proveniência só pode ser
  declarada por quem realmente a produziu: o registro manual do
  proprietário só aceita a origem `owner` — conversa, tarefa, sistema,
  importação e o próprio funcionário terão caminhos próprios de
  extração, com a referência real da origem.
- Conteúdo, referência de origem e motivo de revogação precisam de
  **texto visível**: é preciso ao menos um caractere que renderize um
  glifo (letra, número, pontuação ou símbolo, por categoria Unicode).
  Valores vazios, só com espaços, só com caracteres invisíveis (ex.:
  ZWSP, BOM, marcas direcionais, variation selectors), só com marcas
  combinantes sem base ou só com "brancos" desenhados vazios (ex.:
  braille em branco, hangul fillers) são rejeitados. Caracteres
  invisíveis no meio de texto visível (ex.: o ZWJ de um emoji
  composto) continuam aceitos. Notas opcionais (contexto da origem,
  observação de revisão) sem texto visível são gravadas como ausentes.
- Só a revisão supervisionada torna uma candidata vigente. Aprovar uma
  correção substitui a versão anterior na mesma transação — nunca
  existem duas vigentes da mesma cadeia.
- Correções são novas versões (`supersedes_id` → versão anterior). A
  versão atual continua vigente até a correção ser aprovada. Só pode
  existir uma correção viva por vez: propor outra enquanto já há uma
  aguardando revisão é rejeitado com mensagem clara (aprove ou rejeite
  a correção pendente antes de propor outra).
- Revogar exige motivo e tira a entrada da leitura corrente sem apagar
  o histórico.
- Conteúdo e proveniência são imutáveis após o registro (triggers e
  CHECKs da migration 029 impõem as transições também no banco).

Categorias: `preference` (preferência), `procedure` (procedimento),
`project` (projeto), `client` (cliente), `skill` (habilidade) e
`context` (contexto). Origens: `owner` (proprietário), `employee`
(funcionário), `chat` (conversa), `task` (tarefa), `system` (sistema) e
`import` (importação).

## Tela de memória

A camada de uso fica em **Administração → Memória profissional**
(`/admin/memory`), no tema branco + rosa e com os componentes
reutilizáveis do app (`Card`, `Badge`, `Button`, `Logo`):

1. **Funcionário** — seletor a partir do diretório de pessoal
   (`list_employee_directory`). Trocar o funcionário recarrega todas as
   seções; nada de um funcionário aparece na tela de outro.
2. **Aguardando revisão** — candidatas com categoria, conteúdo,
   proveniência (origem, referência e contexto), versão e indicação de
   correção. Botões **Aprovar** e **Rejeitar**, com campo opcional de
   observação da revisão.
3. **Memória vigente** — entradas aprovadas com proveniência e versão.
   **Corrigir** abre o formulário já ligado à versão atual (a correção
   nasce candidata); **Revogar** pede o motivo obrigatório antes de
   confirmar.
4. **Registrar aprendizado** — formulário manual do proprietário
   (categoria, conteúdo, referência da origem e contexto opcional;
   origem `owner`). A tela deixa claro que o registro entra como
   candidato e só vira memória após aprovação.
5. **Histórico** — todas as versões com estado, decisões da revisão e
   motivos de revogação. Nada é apagado.

Estados de carregando, vazio e erro são exibidos em pt-BR. Erros do
backend chegam à tela já sanitizados: mensagens de domínio passam como
estão; falhas técnicas (banco, I/O, migração) viram uma mensagem
genérica, sem detalhes internos.

## IPC (commands Tauri)

Os commands vivem em `src-tauri/src/commands/memory.rs` e são finos
sobre os métodos `owner_*` do `TinaApp`, que exigem sessão desbloqueada
e resolvem o escopo no backend. O frontend envia apenas seletores e o
conteúdo digitado — IDs nunca são tratados como autorização.

| Command | Uso |
| --- | --- |
| `list_employee_memories` | Memória vigente do funcionário. |
| `list_pending_employee_memories` | Candidatas aguardando revisão. |
| `employee_memory_history` | Histórico completo e auditável. |
| `propose_employee_memory` | Registra candidata do proprietário (origem restrita a `owner`). |
| `approve_employee_memory` | Aprova candidata (observação opcional). |
| `reject_employee_memory` | Rejeita candidata (observação opcional). |
| `revoke_employee_memory` | Revoga vigente (motivo obrigatório). |

A conversão do pedido textual em `NewMemoryCandidate` é a função pura
`owner_candidate_from_persisted` em `src/core/memory.rs` (testável sem
Tauri): categoria ou origem desconhecidas, origem diferente da do
proprietário, conteúdo sem texto visível e referência de origem sem
texto visível são rejeitados com mensagem clara em pt-BR; campos
opcionais sem texto visível viram `None`. O motivo de revogação passa
por `validate_revocation_reason`, também pura. O repositório repete as
validações de texto visível e de origem do proprietário (defesa em
profundidade) e pré-valida a sucessora viva das correções; as triggers
da migration 029 continuam como última defesa no banco.

## O que ainda não fecha a issue #59

Esta entrega cobre o backend (migration 029 + repositório) e a camada
de uso supervisionada (IPC + tela). Seguem como follow-up, fora desta
entrega:

- **Extração automática de aprendizados a partir do chat** — hoje o
  registro é manual pelo proprietário; propor candidatas a partir de
  conversas e tarefas ainda não está ligado.
- **Consumo da memória pelo runtime dos agentes** — a memória vigente
  ainda não é injetada na execução dos funcionários IA; a leitura
  corrente existe no backend, mas o executor não a consome.

Por isso a PR desta camada referencia a issue (`Refs #59`) sem fechá-la.
