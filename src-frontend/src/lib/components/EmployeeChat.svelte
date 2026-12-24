<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';

  type EmployeeChatSession = {
    id: string;
    employeeId: string;
    title: string;
    createdAt: string;
    updatedAt: string;
    archivedAt: string | null;
    continuedFromSessionId: string | null;
  };
  type ChatMessage = {
    id: string;
    role: 'user' | 'assistant';
    content: string;
    created_at: string;
  };
  type RunOutcome =
    | { status: 'delivered'; run: { answer: string } }
    | { status: 'awaitingReview'; reviewId: string };

  let {
    employeeId,
    employeeName,
    active
  }: { employeeId: string; employeeName: string; active: boolean } = $props();

  let sessions = $state<EmployeeChatSession[]>([]);
  let selectedSessionId = $state('');
  let messages = $state<ChatMessage[]>([]);
  let continuationContext = $state<ChatMessage[]>([]);
  let draft = $state('');
  let loading = $state(true);
  let busy = $state(false);
  let error = $state('');
  let notice = $state('');
  let editingTitle = $state(false);
  let titleDraft = $state('');
  let epoch = 0;

  function friendlyError(cause: unknown) {
    const message = cause instanceof Error ? cause.message : String(cause);
    return message.trim() || 'Não foi possível concluir a operação.';
  }

  async function loadHistory(sessionId: string, employee: string, current: number) {
    const history = await invoke<ChatMessage[]>('employee_chat_history', {
      employeeId: employee,
      sessionId
    });
    if (current !== epoch) return;
    const sourceId = sessions.find((session) => session.id === sessionId)?.continuedFromSessionId;
    continuationContext = sourceId
      ? await invoke<ChatMessage[]>('employee_chat_history', { employeeId: employee, sessionId: sourceId })
      : [];
    if (current !== epoch) return;
    messages = history;
  }

  async function refreshSessions(employee: string) {
    const current = ++epoch;
    loading = true;
    error = '';
    notice = '';
    sessions = [];
    selectedSessionId = '';
    messages = [];
    continuationContext = [];
    try {
      let rows = await invoke<EmployeeChatSession[]>('list_employee_chats', {
        employeeId: employee
      });
      if (current !== epoch) return;
      if (rows.length === 0 && active) {
        const first = await invoke<EmployeeChatSession>('create_employee_chat', {
          employeeId: employee,
          title: 'Conversa inicial'
        });
        if (current !== epoch) return;
        rows = [first];
      }
      sessions = rows;
      selectedSessionId = rows[0]?.id ?? '';
      if (selectedSessionId) await loadHistory(selectedSessionId, employee, current);
    } catch (cause) {
      if (current === epoch) error = friendlyError(cause);
    } finally {
      if (current === epoch) loading = false;
    }
  }

  $effect(() => {
    const employee = employeeId;
    if (employee) void refreshSessions(employee);
    return () => { epoch++; };
  });

  async function openSession(sessionId: string) {
    if (!sessionId || busy || loading) return;
    const current = ++epoch;
    selectedSessionId = sessionId;
    messages = [];
    continuationContext = [];
    error = '';
    notice = '';
    loading = true;
    try {
      await loadHistory(sessionId, employeeId, current);
    } catch (cause) {
      if (current === epoch) error = friendlyError(cause);
    } finally {
      if (current === epoch) loading = false;
    }
  }

  async function newSession() {
    if (!active || busy || loading) return;
    const current = ++epoch; loading = true; error = '';
    try {
      const next = await invoke<EmployeeChatSession>('start_employee_chat', { employeeId, currentSessionId: selectedSessionId || null });
      if (current !== epoch) return;
      sessions = await invoke<EmployeeChatSession[]>('list_employee_chats', { employeeId });
      selectedSessionId = next.id; messages = []; continuationContext = [];
    } catch (cause) { if (current === epoch) error = friendlyError(cause); }
    finally { if (current === epoch) loading = false; }
  }

  async function lifecycle(command: 'archive_employee_chat' | 'reopen_employee_chat' | 'continue_employee_chat') {
    if (!selectedSessionId || busy || loading || (command !== 'archive_employee_chat' && !active)) return;
    const current = ++epoch; loading = true; error = '';
    try {
      const oldId = selectedSessionId;
      const result = command === 'continue_employee_chat'
        ? await invoke<EmployeeChatSession>(command, { employeeId, sourceSessionId: oldId })
        : await invoke<EmployeeChatSession>(command, { employeeId, sessionId: oldId });
      if (current !== epoch) return;
      sessions = await invoke<EmployeeChatSession[]>('list_employee_chats', { employeeId });
      if (command === 'continue_employee_chat') { selectedSessionId = result.id; messages = []; continuationContext = await invoke<ChatMessage[]>('employee_chat_history', { employeeId, sessionId: oldId }); }
    } catch (cause) { if (current === epoch) error = friendlyError(cause); }
    finally { if (current === epoch) loading = false; }
  }

  async function renameSelected() {
    if (!selectedSessionId || !titleDraft.trim() || busy || loading) return;
    const current = ++epoch; loading = true; error = '';
    try { const result = await invoke<EmployeeChatSession>('rename_employee_chat', { employeeId, sessionId: selectedSessionId, title: titleDraft });
      if (current !== epoch) return; sessions = sessions.map((s) => s.id === result.id ? result : s); editingTitle = false;
    } catch (cause) { if (current === epoch) error = friendlyError(cause); }
    finally { if (current === epoch) loading = false; }
  }
  function conversationTask(history: ChatMessage[]) {
    const prefix =
      'Continue a conversa com o proprietário. Use o histórico recente como contexto e responda à última mensagem. Não invente ações ou resultados.\n\n';
    const selected: string[] = [];
    let used = new TextEncoder().encode(prefix).length;
    for (const message of [...history].reverse()) {
      const label = message.role === 'user' ? 'Proprietário' : employeeName;
      const line = `${label}: ${message.content}\n`;
      const bytes = new TextEncoder().encode(line).length;
      if (used + bytes > 3700) break;
      selected.push(line);
      used += bytes;
    }
    selected.reverse();
    return prefix + selected.join('');
  }

  async function send() {
    const content = draft.trim();
    if (!content || !selectedSessionId || busy || loading || !active) return;
    if (new TextEncoder().encode(content).length > 3000) {
      error = 'A mensagem ficou extensa demais. Reduza o texto e tente novamente.';
      return;
    }

    const current = epoch;
    const sessionId = selectedSessionId;
    busy = true;
    error = '';
    notice = '';
    draft = '';

    try {
      const userMessage = await invoke<ChatMessage>('employee_chat_append', {
        employeeId,
        sessionId,
        messageId: crypto.randomUUID(),
        content
      });
      if (current !== epoch) return;
      const nextHistory = [...messages, userMessage];
      messages = nextHistory;

      const outcome = await invoke<RunOutcome>('run_employee', {
        employeeId,
        task: conversationTask([...continuationContext, ...nextHistory]),
        requireReview: false,
        requiredSkillIds: []
      });
      if (outcome.status === 'awaitingReview') {
        if (current === epoch) notice = 'A resposta ficou aguardando revisão na tela de Supervisão.';
        return;
      }

      const reply = await invoke<ChatMessage>('employee_chat_append_reply', {
        employeeId,
        sessionId,
        messageId: crypto.randomUUID(),
        content: outcome.run.answer
      });
      if (current === epoch) messages = [...messages, reply];
    } catch (cause) {
      if (current === epoch) {
        error = `A mensagem foi mantida no histórico, mas a resposta não foi concluída: ${friendlyError(cause)}`;
      }
    } finally {
      if (current === epoch) busy = false;
    }
  }
</script>

<section class="employee-chat" aria-label={`Chat de ${employeeName}`}>
  <header class="chat-header">
    <div><h3>Chat individual</h3><p>Conversa vinculada à identidade permanente de {employeeName}. As respostas usam o modelo aprovado e as permissões atuais.</p></div>
    <div class="session-actions">
      <label><span class="sr-only">Sessão</span><select value={selectedSessionId} onchange={(event) => openSession(event.currentTarget.value)} disabled={loading || busy || sessions.length === 0}>
        {#each sessions as session (session.id)}<option value={session.id}>{session.title}{session.archivedAt ? " · Arquivada" : " · Ativa"}</option>{/each}
      </select></label>
      <button type="button" onclick={newSession} disabled={!active || loading || busy}>Novo chat</button>
    </div>
  </header>
  {#if selectedSessionId}
    {@const selected = sessions.find((s) => s.id === selectedSessionId)}
    <div class="session-meta"><span>{selected?.archivedAt ? "Arquivada" : "Ativa"} · Criada: {selected?.createdAt} · Última atividade: {selected?.updatedAt}</span>
      {#if selected?.continuedFromSessionId}<span>Continuação da sessão {selected.continuedFromSessionId}</span>{/if}
      <div class="session-tools">
        {#if editingTitle}<input aria-label="Título da sessão" bind:value={titleDraft} maxlength="120" /><button type="button" onclick={renameSelected}>Salvar</button><button type="button" onclick={() => editingTitle = false}>Cancelar</button>
        {:else}<button type="button" onclick={() => { titleDraft = selected?.title ?? ""; editingTitle = true; }}>Renomear</button>{/if}
        {#if selected?.archivedAt}<button type="button" onclick={() => lifecycle("reopen_employee_chat")} disabled={!active}>Reabrir</button><button type="button" onclick={() => lifecycle("continue_employee_chat")} disabled={!active}>Continuar conversa</button>
        {:else}<button type="button" onclick={() => lifecycle("archive_employee_chat")} disabled={loading || busy}>Arquivar</button>{/if}
      </div>
    </div>
  {/if}

  {#if loading}
    <p role="status">Carregando conversa…</p>
  {:else if error && sessions.length === 0}
    <p role="alert">{error}</p>
  {:else if !selectedSessionId}
    <p>Nenhuma conversa registrada para este funcionário.</p>
  {:else}
    <div class="messages" aria-live="polite">
      {#if messages.length === 0}
        <p class="empty">Esta conversa ainda não tem mensagens. Envie a primeira mensagem diretamente para {employeeName}.</p>
      {:else}
        {#each messages as message (message.id)}
          <article class:owner={message.role === 'user'} class="message">
            <span class="speaker">{message.role === 'user' ? 'Você' : employeeName}</span>
            <p>{message.content}</p>
          </article>
        {/each}
      {/if}
      {#if busy}
        <p class="working" role="status">{employeeName} está preparando uma resposta…</p>
      {/if}
    </div>
    {#if notice}<p class="notice" role="status">{notice}</p>{/if}
    {#if error}<p role="alert">{error}</p>{/if}
    {#if active && !sessions.find((s) => s.id === selectedSessionId)?.archivedAt}
      <form onsubmit={(event) => { event.preventDefault(); void send(); }}>
        <textarea bind:value={draft} maxlength="750" rows="3" placeholder={`Enviar mensagem para ${employeeName}…`} disabled={busy || loading}></textarea>
        <div class="composer-footer">
          <span>O histórico recente acompanha a conversa.</span>
          <button type="submit" disabled={busy || loading || !draft.trim()}>{busy ? 'Enviando…' : 'Enviar'}</button>
        </div>
      </form>
    {:else}
      <p class="inactive">{#if sessions.find((s) => s.id === selectedSessionId)?.archivedAt}Sessão arquivada: histórico preservado. Reabra para enviar novas mensagens ou crie uma continuação vinculada.{:else}Funcionário inativo: o histórico pode ser consultado, mas não é possível iniciar uma nova execução.{/if}</p>
    {/if}
  {/if}
</section>

<style>
  .employee-chat { display: grid; gap: .8rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-lg); padding: 1rem; background: var(--tina-surface); }
  .chat-header, .session-actions, .composer-footer { display: flex; align-items: center; justify-content: space-between; gap: .75rem; }
  .chat-header h3, .chat-header p { margin: 0; }
  .chat-header p, .composer-footer span, .inactive { color: var(--tina-text-muted); font-size: .85rem; }
  .session-actions { flex-wrap: wrap; }
  .session-meta { display: grid; gap: .5rem; color: var(--tina-text-muted); font-size: .8rem; }
  .session-tools { display: flex; gap: .4rem; flex-wrap: wrap; }
  .session-tools button, .session-tools input { font: inherit; padding: .5rem; }
  .session-actions select { max-width: 14rem; }
  .messages { display: grid; gap: .7rem; max-height: 26rem; overflow: auto; padding: .25rem; }
  .message { justify-self: start; max-width: min(90%, 48rem); border: 1px solid var(--tina-border); border-radius: var(--tina-radius-lg); padding: .65rem .8rem; background: var(--tina-surface-raised, var(--tina-surface)); }
  .message.owner { justify-self: end; border-color: var(--tina-pink); }
  .message p { margin: .25rem 0 0; white-space: pre-wrap; overflow-wrap: anywhere; }
  .speaker { font-size: .75rem; font-weight: 700; color: var(--tina-text-muted); }
  .empty { color: var(--tina-text-muted); text-align: center; padding: 1rem; }
  .working, .notice { color: var(--tina-pink-deep); }
  form { display: grid; gap: .5rem; }
  textarea, select, button { font: inherit; color: inherit; background: var(--tina-surface); border: 1px solid var(--tina-border); border-radius: var(--tina-radius-sm); padding: .65rem; }
  textarea { width: 100%; resize: vertical; box-sizing: border-box; }
  button { cursor: pointer; }
  button:disabled { opacity: .55; cursor: not-allowed; }
  button:focus-visible, textarea:focus-visible, select:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0,0,0,0); white-space: nowrap; border: 0; }
  @media (max-width: 42rem) { .chat-header { align-items: flex-start; flex-direction: column; } .session-actions { width: 100%; } .session-actions label, .session-actions select { flex: 1; min-width: 0; max-width: 100%; } }
</style>
