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
    active,
    position = '',
    company = '',
    previewSessions = null,
    previewMessages = null,
    historyInitiallyOpen = false
  }: {
    employeeId: string;
    employeeName: string;
    active: boolean;
    position?: string;
    company?: string;
    /** Só em desenvolvimento, para screenshot conferido. */
    previewSessions?: EmployeeChatSession[] | null;
    previewMessages?: ChatMessage[] | null;
    historyInitiallyOpen?: boolean;
  } = $props();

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
  // svelte-ignore state_referenced_locally (só o valor inicial importa)
  let historyOpen = $state(historyInitiallyOpen);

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
    if (previewSessions) {
      sessions = previewSessions;
      selectedSessionId = previewSessions[0]?.id ?? '';
      messages = previewMessages ?? [];
      loading = false;
      return;
    }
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
    if (!content || !selectedSessionId || busy || loading || !active || previewSessions) return;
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
  <header class="chat-pill">
    <span class="avatar" aria-hidden="true">{(employeeName.trim().slice(0, 1) || '?').toUpperCase()}</span>
    <div class="pill-text">
      <strong>{employeeName}</strong>
      {#if position || company}<span>{[position, company].filter(Boolean).join(' · ')}</span>{/if}
    </div>
    <button class="history-btn" type="button" aria-haspopup="dialog" onclick={() => (historyOpen = true)}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 12a9 9 0 1 0 3-6.7L3 8" /><path d="M3 3v5h5M12 7v5l3 2" /></svg>
      Histórico
    </button>
  </header>

  {#if historyOpen}
    <button class="scrim" type="button" aria-label="Fechar histórico" onclick={() => (historyOpen = false)}></button>
    <div class="history-panel" role="dialog" aria-modal="true" aria-label={`Histórico de ${employeeName}`}>
      <header>
        <div>
          <h3>Histórico de {employeeName}</h3>
          <p>Só as conversas suas com ela, separadas do histórico da Tina.</p>
        </div>
        <button class="close" type="button" aria-label="Fechar" onclick={() => (historyOpen = false)}>
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18" /></svg>
        </button>
      </header>
      <button class="new-session" type="button" onclick={() => { historyOpen = false; void newSession(); }} disabled={!active || loading || busy || !!previewSessions}>
        Nova conversa com {employeeName}
      </button>
      <div class="session-list">
        {#each sessions as session (session.id)}
          <article class="session" class:current={session.id === selectedSessionId}>
            <p class="session-title">{session.title}</p>
            <p class="session-meta">
              {session.archivedAt ? 'Arquivada' : 'Ativa'} · criada em {session.createdAt.slice(0, 10)}
              {#if session.continuedFromSessionId}· continuação{/if}
            </p>
            <div class="session-actions">
              <button type="button" disabled={loading || busy} onclick={() => { historyOpen = false; void openSession(session.id); }}>
                {session.archivedAt ? 'Ler' : 'Abrir'}
              </button>
              {#if session.id === selectedSessionId}
                {#if editingTitle}
                  <input aria-label="Título da sessão" bind:value={titleDraft} maxlength="120" />
                  <button type="button" onclick={renameSelected}>Salvar</button>
                  <button type="button" onclick={() => (editingTitle = false)}>Cancelar</button>
                {:else}
                  <button type="button" disabled={!!previewSessions} onclick={() => { titleDraft = session.title; editingTitle = true; }}>Renomear</button>
                {/if}
                {#if session.archivedAt}
                  <button type="button" disabled={!active || !!previewSessions} onclick={() => { historyOpen = false; void lifecycle('reopen_employee_chat'); }}>Reabrir</button>
                  <button type="button" disabled={!active || !!previewSessions} onclick={() => { historyOpen = false; void lifecycle('continue_employee_chat'); }}>Continuar conversa</button>
                {:else}
                  <button type="button" disabled={loading || busy || !!previewSessions} onclick={() => void lifecycle('archive_employee_chat')}>Arquivar</button>
                {/if}
              {/if}
            </div>
          </article>
        {/each}
        {#if sessions.length === 0}<p class="empty">Nenhuma conversa registrada ainda.</p>{/if}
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
        <p class="empty">Sem mensagens ainda. Escreva direto para {employeeName} aqui embaixo.</p>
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
  .employee-chat {
    flex: 1; min-height: 0; width: min(54rem, 100%); margin: 0 auto;
    display: flex; flex-direction: column; gap: .8rem; padding: .8rem 1.2rem 1rem;
  }
  .chat-pill {
    align-self: center; display: flex; align-items: center; gap: .65rem;
    max-width: 100%; padding: .45rem .55rem .45rem .5rem;
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-pill);
    background: var(--tina-surface); box-shadow: var(--tina-shadow-card);
  }
  .avatar {
    flex: none; width: 2rem; height: 2rem; display: grid; place-items: center;
    border-radius: 50%; background: var(--tina-gradient-button);
    color: var(--tina-text-on-pink); font-weight: 800; font-size: .85rem;
  }
  .pill-text { min-width: 0; display: flex; flex-direction: column; line-height: 1.2; }
  .pill-text strong { color: var(--tina-title); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .pill-text span { color: var(--tina-text-muted); font-size: .78rem; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .history-btn {
    flex: none; display: inline-flex; align-items: center; gap: .4rem;
    padding: .45rem .8rem; border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-pill); background: var(--tina-surface-tint);
    color: var(--tina-pink-deep); font: inherit; font-size: .82rem; font-weight: 650; cursor: pointer;
  }
  .scrim {
    position: fixed; inset: 0; z-index: 40; border: 0; padding: 0;
    background: color-mix(in srgb, var(--tina-pink-soft) 18%, transparent);
    backdrop-filter: blur(2px); cursor: pointer;
  }
  .history-panel {
    position: fixed; z-index: 41; top: 4.2rem; right: 1rem;
    width: min(24rem, calc(100vw - 2rem)); max-height: calc(100dvh - 5.5rem); overflow: auto;
    padding: 1.1rem; border-radius: 1.4rem; border: 1px solid var(--tina-border-strong);
    background: color-mix(in srgb, var(--tina-surface) 72%, transparent);
    backdrop-filter: blur(18px) saturate(1.4); box-shadow: var(--tina-shadow-card-hover);
  }
  .history-panel header { display: flex; justify-content: space-between; gap: 1rem; align-items: flex-start; }
  .history-panel h3 { margin: 0; font-size: 1rem; color: var(--tina-title); }
  .history-panel header p { margin: .25rem 0 0; color: var(--tina-text-muted); font-size: .82rem; line-height: 1.4; }
  .close {
    flex: none; width: 2rem; height: 2rem; display: grid; place-items: center;
    border: 1px solid var(--tina-border); border-radius: 50%;
    background: var(--tina-surface); color: var(--tina-text-muted); cursor: pointer;
  }
  .new-session {
    width: 100%; margin-top: .9rem; padding: .55rem .9rem;
    border: 0; border-radius: var(--tina-radius-pill);
    background: var(--tina-gradient-button); color: var(--tina-text-on-pink);
    font: inherit; font-weight: 700; cursor: pointer;
  }
  .new-session:disabled { opacity: .55; cursor: default; }
  .session-list { display: flex; flex-direction: column; gap: .55rem; margin-top: .8rem; }
  .session {
    padding: .75rem .85rem; border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg);
    background: color-mix(in srgb, var(--tina-surface) 82%, transparent);
  }
  .session.current { border-color: var(--tina-pink); }
  .session-title { margin: 0; font-weight: 700; color: var(--tina-title); overflow-wrap: anywhere; }
  .session-meta { margin: .3rem 0 0; color: var(--tina-text-soft); font-size: .76rem; }
  .session-actions { display: flex; flex-wrap: wrap; gap: .4rem; margin-top: .55rem; }
  .session-actions button {
    padding: .38rem .7rem; border-radius: var(--tina-radius-pill);
    border: 1px solid var(--tina-border-strong); background: var(--tina-surface);
    color: var(--tina-pink-deep); font: inherit; font-size: .78rem; font-weight: 650; cursor: pointer;
  }
  .session-actions input {
    font: inherit; padding: .38rem .6rem; border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-pill); background: var(--tina-surface); color: var(--tina-text);
  }
  .messages {
    flex: 1; min-height: 0; overflow: auto; display: flex; flex-direction: column;
    gap: .8rem; padding: .6rem .2rem 1rem;
  }
  .message {
    align-self: flex-start; max-width: min(88%, 44rem);
    border: 1px solid var(--tina-border); border-radius: 1.2rem;
    padding: .7rem 1rem; background: var(--tina-surface);
  }
  .message.owner { align-self: flex-end; border-color: var(--tina-border-strong); background: var(--tina-surface-pink); }
  .message p { margin: .25rem 0 0; white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.55; }
  .speaker { font-size: .75rem; font-weight: 700; color: var(--tina-pink-deep); }
  .empty { color: var(--tina-text-muted); text-align: center; padding: 1rem; }
  .working, .notice { color: var(--tina-pink-deep); margin: 0; }
  form { display: grid; gap: .5rem; }
  textarea {
    width: 100%; box-sizing: border-box; resize: vertical; font: inherit; color: inherit;
    background: var(--tina-surface); border: 1px solid var(--tina-border-strong);
    border-radius: 1.4rem; padding: .85rem 1.1rem;
  }
  .composer-footer { display: flex; align-items: center; justify-content: space-between; gap: .75rem; }
  .composer-footer span, .inactive { color: var(--tina-text-muted); font-size: .82rem; }
  .composer-footer button {
    padding: .55rem 1.1rem; border: 0; border-radius: var(--tina-radius-pill);
    background: var(--tina-gradient-button); color: var(--tina-text-on-pink);
    font: inherit; font-weight: 700; cursor: pointer;
  }
  button:disabled { opacity: .55; cursor: default; }
  button:focus-visible, textarea:focus-visible, input:focus-visible {
    outline: 2px solid var(--tina-pink); outline-offset: 2px;
  }
  @media (max-width: 760px) {
    .employee-chat { padding: .6rem .8rem .8rem; }
    .history-panel { top: auto; bottom: .8rem; right: .8rem; left: .8rem; width: auto; max-height: 78dvh; }
    .pill-text span { display: none; }
  }
</style>
