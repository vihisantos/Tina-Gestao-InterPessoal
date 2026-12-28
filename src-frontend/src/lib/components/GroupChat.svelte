<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  import ChatComposer from './ChatComposer.svelte';
  import MarkdownContent from './MarkdownContent.svelte';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import { formatMessageTime } from '$lib/session-24h';

  type GroupMessage = {
    id: string;
    role: string;
    content: string;
    createdAt: string;
    authorEmployeeId: string | null;
    authorName: string | null;
    authorPosition: string | null;
  };
  type RunOutcome =
    | { status: 'delivered'; run: { answer: string } }
    | { status: 'awaitingReview'; reviewId: string };

  let {
    companyName,
    departmentId,
    departmentName,
    prettyName,
    members,
    previewMessages = null,
    onOpenEmployee
  }: {
    companyName: string;
    departmentId: string;
    departmentName: string;
    prettyName: string;
    members: EmployeeDirectoryEntry[];
    /** Só em desenvolvimento, para screenshot conferido. */
    previewMessages?: GroupMessage[] | null;
    onOpenEmployee: (employee: EmployeeDirectoryEntry) => void;
  } = $props();

  let messages = $state<GroupMessage[]>([]);
  let draft = $state('');
  let loading = $state(true);
  let busy = $state(false);
  let stopRequested = $state(false);
  let workingName = $state('');
  let error = $state('');
  let notices = $state<string[]>([]);
  let epoch = 0;

  function friendlyError(cause: unknown): string {
    const message = cause instanceof Error ? cause.message : String(cause);
    return message.trim() || 'Não foi possível concluir a operação.';
  }

  async function load(department: string) {
    const current = ++epoch;
    loading = true;
    error = '';
    notices = [];
    messages = [];
    if (previewMessages) {
      messages = previewMessages;
      loading = false;
      return;
    }
    try {
      await invoke('group_chat_open', { departmentId: department });
      const history = await invoke<GroupMessage[]>('group_chat_history', {
        departmentId: department
      });
      if (current !== epoch) return;
      messages = history;
    } catch (cause) {
      if (current === epoch) error = friendlyError(cause);
    } finally {
      if (current === epoch) loading = false;
    }
  }

  $effect(() => {
    const department = departmentId;
    if (department) void load(department);
    return () => {
      epoch++;
    };
  });

  function groupTask(history: GroupMessage[]): string {
    const prefix =
      `Você está no grupo ${prettyName}, do setor ${departmentName} da empresa ${companyName}. ` +
      'Responda à última mensagem do proprietário como membro do grupo, de forma direta. ' +
      'Não invente ações, resultados ou presença de outras pessoas.\n\n';
    const lines: string[] = [];
    let used = new TextEncoder().encode(prefix).length;
    for (const message of [...history].reverse()) {
      const label =
        message.role === 'user' ? 'Proprietário' : (message.authorName ?? 'Funcionário');
      const line = `${label}: ${message.content}\n`;
      const bytes = new TextEncoder().encode(line).length;
      if (used + bytes > 3700) break;
      lines.push(line);
      used += bytes;
    }
    lines.reverse();
    return prefix + lines.join('');
  }

  async function send() {
    const content = draft.trim();
    if (!content || busy || loading || previewMessages) return;
    if (new TextEncoder().encode(content).length > 3000) {
      error = 'A mensagem ficou extensa demais. Reduza o texto e tente novamente.';
      return;
    }
    const current = epoch;
    busy = true;
    stopRequested = false;
    error = '';
    notices = [];
    draft = '';
    try {
      const mine = await invoke<GroupMessage>('group_chat_append', {
        departmentId,
        messageId: crypto.randomUUID(),
        content
      });
      // Sair da tela no meio não cancela o grupo: as respostas já
      // entregues continuam sendo gravadas no histórico do setor.
      // O epoch só protege o estado visual desta tela.
      const history = [...messages, mine];
      if (current === epoch) messages = history;

      const activeMembers = members.filter((member) => member.active);
      if (activeMembers.length === 0) {
        notices = [
          'Mensagem registrada no grupo. Este setor ainda não tem funcionário ativo para responder.'
        ];
        return;
      }
      // Cada funcionário ativo do setor responde pelo runtime real,
      // um de cada vez. Falha ou retenção para revisão é avisada com
      // o nome, sem fingir resposta no grupo. Interromper para de
      // chamar os próximos; quem já está respondendo termina e a
      // resposta entra no grupo, sem fingir cancelamento do runtime.
      const delivered: GroupMessage[] = [...history];
      for (const member of activeMembers) {
        if (stopRequested) {
          if (current === epoch) {
            notices = [
              ...notices,
              'Interrompido por você. Quem já tinha respondido ficou no grupo; os demais não foram chamados.'
            ];
          }
          break;
        }
        workingName = member.name;
        try {
          const outcome = await invoke<RunOutcome>('run_employee', {
            employeeId: member.id,
            task: groupTask(delivered),
            requireReview: false,
            requiredSkillIds: []
          });
          if (outcome.status === 'awaitingReview') {
            if (current === epoch) {
              notices = [
                ...notices,
                `A resposta de ${member.name} ficou aguardando revisão na tela de Supervisão.`
              ];
            }
            continue;
          }
          const reply = await invoke<GroupMessage>('group_chat_append_reply', {
            departmentId,
            employeeId: member.id,
            messageId: crypto.randomUUID(),
            content: outcome.run.answer
          });
          delivered.push(reply);
          if (current === epoch) messages = [...messages, reply];
        } catch (cause) {
          if (current === epoch) {
            notices = [
              ...notices,
              `${member.name} não conseguiu responder agora: ${friendlyError(cause)}`
            ];
          }
        }
      }
    } catch (cause) {
      if (current === epoch) error = friendlyError(cause);
    } finally {
      if (current === epoch) {
        busy = false;
        stopRequested = false;
        workingName = '';
      }
    }
  }

  function authorMember(message: GroupMessage) {
    return members.find((entry) => entry.id === message.authorEmployeeId) ?? null;
  }

  function interrupt() {
    if (busy) stopRequested = true;
  }
</script>

<section class="group-chat" aria-label={`Grupo ${prettyName}`}>
  <header class="group-pill">
    <span class="group-avatar" aria-hidden="true">
      {(departmentName.trim().slice(0, 1) || '?').toUpperCase()}
    </span>
    <strong>{prettyName}</strong>
    <span class="group-meta">
      {companyName} · setor {departmentName} · {members.filter((m) => m.active).length}
      {members.filter((m) => m.active).length === 1 ? 'pessoa no grupo' : 'pessoas no grupo'}
    </span>
  </header>

  <p class="group-note">
    Grupo de trabalho da {companyName}. Você pode falar com o grupo inteiro aqui.
  </p>

  <div class="messages" role="log" aria-label="Mensagens do grupo" aria-live="polite">
    {#if loading}
      <p class="note" role="status">Carregando o grupo…</p>
    {:else if messages.length === 0}
      <p class="note">
        Nenhuma mensagem neste grupo ainda. Mande a primeira para o setor inteiro.
      </p>
    {:else}
      {#each messages as message (message.id)}
        {#if message.role === 'user'}
          <article class="message owner">
            <p>{message.content}</p>
          </article>
        {:else}
          <article class="message">
            <span class="author-avatar" aria-hidden="true">
              {(message.authorName?.trim().slice(0, 1) || '?').toUpperCase()}
            </span>
            <div class="message-body">
              <p class="author-line">
                {#if authorMember(message)}
                  <button
                    class="author-name"
                    type="button"
                    onclick={() => {
                      const member = authorMember(message);
                      if (member) onOpenEmployee(member);
                    }}
                  >
                    {message.authorName ?? 'Funcionário'}
                  </button>
                {:else}
                  <span class="author-name-static" title="Não está mais entre os membros ativos deste setor">
                    {message.authorName ?? 'Funcionário'}
                  </span>
                {/if}
                {#if message.authorPosition}<span>{message.authorPosition}</span>{/if}
                <time>{formatMessageTime(message.createdAt)}</time>
              </p>
              <MarkdownContent content={message.content} />
            </div>
          </article>
        {/if}
      {/each}
    {/if}
    {#if busy && workingName}
      <p class="note working" role="status">{workingName} está respondendo no grupo…</p>
    {/if}
  </div>

  {#each notices as notice (notice)}
    <p class="notice" role="status">{notice}</p>
  {/each}
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <div class="composer-wrap">
    <ChatComposer
      bind:draft
      disabled={loading}
      {busy}
      generating={busy}
      cancelling={stopRequested}
      placeholder={`Mensagem para ${prettyName}…`}
      onSend={() => void send()}
      onCancel={interrupt}
    />
    <p class="composer-note">
      O grupo inteiro lê. Toque num nome para abrir direto na conversa da pessoa.
      {#if busy}Interromper para de chamar os próximos; quem já está respondendo termina e entra no grupo.{/if}
    </p>
  </div>
</section>

<style>
  .group-chat {
    flex: 1; min-height: 0; width: min(54rem, 100%); margin: 0 auto;
    display: flex; flex-direction: column; gap: .7rem;
    padding: .8rem 1.2rem 1rem;
  }
  .group-pill {
    align-self: center; display: flex; align-items: center; gap: .6rem;
    max-width: 100%; padding: .45rem 1rem .45rem .5rem;
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-pill);
    background: var(--tina-surface); box-shadow: var(--tina-shadow-card);
  }
  .group-avatar {
    flex: none; width: 1.9rem; height: 1.9rem; display: grid; place-items: center;
    border-radius: 50%; background: var(--tina-gradient-button);
    color: var(--tina-text-on-pink); font-weight: 800; font-size: .82rem;
  }
  .group-pill strong {
    color: var(--tina-title); white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
  }
  .group-meta { color: var(--tina-text-muted); font-size: .82rem; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .group-note { margin: .4rem 0 0; text-align: center; color: var(--tina-text-soft); font-size: .84rem; }
  .messages {
    flex: 1; min-height: 0; overflow: auto; display: flex; flex-direction: column;
    gap: 1.1rem; padding: .6rem .2rem 1rem;
  }
  .message { display: flex; gap: .75rem; align-items: flex-start; max-width: 46rem; }
  .message.owner {
    align-self: flex-end; padding: .7rem 1rem;
    border: 1px solid var(--tina-border-strong); border-radius: 1.2rem;
    background: var(--tina-surface-pink); color: var(--tina-text);
  }
  .message.owner p { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.5; }
  .author-avatar {
    flex: none; width: 2.3rem; height: 2.3rem; display: grid; place-items: center;
    border-radius: 50%; background: var(--tina-gradient-button);
    color: var(--tina-text-on-pink); font-weight: 800;
  }
  .message-body { min-width: 0; }
  .author-line { display: flex; align-items: baseline; gap: .5rem; margin: .1rem 0 .25rem; flex-wrap: wrap; }
  .author-name {
    border: 0; padding: 0; background: transparent; font: inherit;
    font-weight: 750; color: var(--tina-title); cursor: pointer;
  }
  .author-name:hover { color: var(--tina-pink-deep); text-decoration: underline; }
  .author-name-static { font-weight: 750; color: var(--tina-title); }
  .author-line span { color: var(--tina-text-muted); font-size: .8rem; }
  .author-line time { color: var(--tina-text-soft); font-size: .78rem; }
  .note { color: var(--tina-text-muted); text-align: center; }
  .note.working { color: var(--tina-pink-deep); text-align: left; }
  .notice { margin: 0; color: var(--tina-pink-deep); font-size: .86rem; }
  .error { margin: 0; color: var(--tina-pink-deep); font-size: .88rem; }
  .composer-wrap { display: flex; flex-direction: column; gap: .35rem; }
  .composer-note { margin: 0; text-align: center; color: var(--tina-text-soft); font-size: .78rem; }
  button:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  @media (max-width: 760px) {
    .group-chat { padding: .6rem .8rem .8rem; }
    .group-meta { display: none; }
  }
</style>
