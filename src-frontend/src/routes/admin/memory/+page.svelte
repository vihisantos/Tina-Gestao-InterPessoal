<script lang="ts">
  import { onMount } from 'svelte';
  import Card from '$lib/components/Card.svelte';
  import Badge from '$lib/components/Badge.svelte';
  import Button from '$lib/components/Button.svelte';
  import Logo from '$lib/components/Logo.svelte';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import {
    CATEGORY_LABELS,
    SOURCE_KIND_LABELS,
    STATUS_LABELS,
    approveEmployeeMemory,
    employeeMemoryHistory,
    extractEmployeeMemoryFromChat,
    listChatSessions,
    listEmployeeMemories,
    listEmployees,
    listPendingEmployeeMemories,
    proposeEmployeeMemory,
    rejectEmployeeMemory,
    revokeEmployeeMemory,
    type ChatSessionOption,
    type EmployeeMemoryEntry,
    type MemoryCategory,
    type MemoryExtractionSummary
  } from '$lib/memory';

  let employees = $state<EmployeeDirectoryEntry[]>([]);
  let employeeId = $state('');
  let loadingEmployees = $state(true);

  let pending = $state<EmployeeMemoryEntry[]>([]);
  let current = $state<EmployeeMemoryEntry[]>([]);
  let history = $state<EmployeeMemoryEntry[]>([]);
  let loading = $state(false);
  let error = $state('');
  let notice = $state('');
  let busyId = $state('');

  let reviewNotes = $state<Record<string, string>>({});
  let revokeTargetId = $state('');
  let revokeReason = $state('');

  let formCategory = $state<MemoryCategory>('context');
  let formContent = $state('');
  let formSourceRef = $state('');
  let formSourceContext = $state('');
  let correctionTarget = $state<EmployeeMemoryEntry | null>(null);

  let chats = $state<ChatSessionOption[]>([]);
  let loadingChats = $state(true);
  let extractSessionId = $state('');
  let extracting = $state(false);
  let extractionResult = $state<MemoryExtractionSummary | null>(null);

  let epoch = 0;
  const chosen = $derived(employees.find((employee) => employee.id === employeeId));
  // Funcionário inativo não recebe proposta nova, aprovação nem
  // extração (F5); rejeição e revogação continuam disponíveis.
  const employeeActive = $derived(chosen?.active ?? false);
  const formValid = $derived(
    employeeActive && formContent.trim().length > 0 && formSourceRef.trim().length > 0
  );

  function formatDate(value: string | null): string {
    if (!value) return '';
    const date = new Date(value.replace(' ', 'T'));
    return Number.isNaN(date.getTime()) ? value : date.toLocaleString('pt-BR');
  }

  function friendlyError(cause: unknown): string {
    const message = cause instanceof Error ? cause.message : String(cause);
    return message.trim() || 'Algo deu errado. Tente novamente.';
  }

  async function loadEmployees() {
    loadingEmployees = true;
    try {
      employees = await listEmployees();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      loadingEmployees = false;
    }
  }

  async function loadChats() {
    loadingChats = true;
    try {
      chats = await listChatSessions();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      loadingChats = false;
    }
  }

  async function extractFromChat() {
    if (extracting || busyId || !employeeId || !extractSessionId || !employeeActive) return;
    const currentEpoch = epoch;
    extracting = true;
    error = '';
    notice = '';
    extractionResult = null;
    try {
      const summary = await extractEmployeeMemoryFromChat(employeeId, extractSessionId);
      if (currentEpoch !== epoch) return;
      extractionResult = summary;
      notice =
        summary.created > 0
          ? 'Extração concluída. As candidatas criadas aguardam a sua revisão abaixo.'
          : 'Extração concluída. Nenhuma candidata nova foi criada.';
      await loadMemories();
    } catch (cause) {
      if (currentEpoch === epoch) error = friendlyError(cause);
    } finally {
      // loadMemories avança o epoch ao recarregar as filas; a
      // extração terminou de qualquer forma, então o estado de
      // ocupado sempre é liberado.
      extracting = false;
    }
  }

  async function loadMemories() {
    const currentEpoch = ++epoch;
    pending = [];
    current = [];
    history = [];
    revokeTargetId = '';
    correctionTarget = null;
    if (!employeeId) return;
    loading = true;
    error = '';
    try {
      const [pendingRows, currentRows, historyRows] = await Promise.all([
        listPendingEmployeeMemories(employeeId),
        listEmployeeMemories(employeeId),
        employeeMemoryHistory(employeeId)
      ]);
      if (currentEpoch !== epoch) return;
      pending = pendingRows;
      current = currentRows;
      history = historyRows;
    } catch (cause) {
      if (currentEpoch === epoch) error = friendlyError(cause);
    } finally {
      if (currentEpoch === epoch) loading = false;
    }
  }

  async function runAction(id: string, action: () => Promise<void>, success: string) {
    if (busyId) return;
    busyId = id;
    error = '';
    notice = '';
    try {
      await action();
      notice = success;
      await loadMemories();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  function decide(entry: EmployeeMemoryEntry, approved: boolean) {
    const note = reviewNotes[entry.id] ?? '';
    void runAction(
      entry.id,
      () =>
        approved
          ? approveEmployeeMemory(employeeId, entry.id, note)
          : rejectEmployeeMemory(employeeId, entry.id, note),
      approved
        ? 'Aprendizado aprovado. Ele já faz parte da memória vigente.'
        : 'Aprendizado rejeitado. Ele fica registrado no histórico.'
    );
  }

  function confirmRevoke(entry: EmployeeMemoryEntry) {
    const reason = revokeReason.trim();
    if (!reason) return;
    void runAction(
      entry.id,
      () => revokeEmployeeMemory(employeeId, entry.id, reason),
      'Memória revogada. Ela saiu da memória vigente e permanece no histórico.'
    );
  }

  function startCorrection(entry: EmployeeMemoryEntry) {
    correctionTarget = entry;
    formCategory = entry.category;
    formContent = entry.content;
    formSourceRef = '';
    formSourceContext = '';
    notice = '';
    document.getElementById('memory-form')?.scrollIntoView({ behavior: 'smooth' });
  }

  function cancelCorrection() {
    correctionTarget = null;
    formContent = '';
  }

  function submitLearning() {
    if (!formValid || busyId) return;
    const correcting = correctionTarget;
    void runAction(
      'form',
      async () => {
        await proposeEmployeeMemory(employeeId, {
          category: formCategory,
          content: formContent,
          sourceKind: 'owner',
          sourceRef: formSourceRef,
          sourceContext: formSourceContext.trim() || null,
          supersedesId: correcting?.id ?? null
        });
        formContent = '';
        formSourceRef = '';
        formSourceContext = '';
        correctionTarget = null;
      },
      correcting
        ? 'Correção registrada. A versão atual continua valendo até você aprovar a nova.'
        : 'Aprendizado registrado. Ele aguarda a sua revisão antes de virar memória.'
    );
  }

  onMount(() => {
    void loadEmployees();
    void loadChats();
    return () => {
      epoch++;
    };
  });
</script>

{#snippet provenance(entry: EmployeeMemoryEntry)}
  <p class="meta">
    Origem: {SOURCE_KIND_LABELS[entry.sourceKind]} · {entry.sourceRef}
    {#if entry.sourceContext}· {entry.sourceContext}{/if}
  </p>
  <p class="meta">
    Versão {entry.version}
    {#if entry.isCorrection}· correção de uma versão anterior{/if}
    · registrado em {formatDate(entry.createdAt)}
  </p>
{/snippet}

{#snippet decisions(entry: EmployeeMemoryEntry)}
  {#if entry.reviewedAt}
    <p class="meta">
      Revisão em {formatDate(entry.reviewedAt)}
      {#if entry.reviewNote}· “{entry.reviewNote}”{/if}
    </p>
  {/if}
  {#if entry.status === 'revoked'}
    <p class="meta">
      Revogada em {formatDate(entry.revokedAt)}
      {#if entry.revocationReason}· motivo: {entry.revocationReason}{/if}
    </p>
  {/if}
  {#if entry.status === 'superseded'}
    <p class="meta">Substituída por uma versão mais nova aprovada.</p>
  {/if}
{/snippet}

<div class="page-head">
  <Logo size="3rem" />
  <div>
    <h1>Memória profissional</h1>
    <p class="subtitle">
      Aprendizados de cada funcionário, com origem registrada e revisão sua antes de valer.
    </p>
    <p class="back"><a href="/admin">← Voltar para a administração</a></p>
  </div>
</div>

<div class="stack">
<Card title="Funcionário">
  {#snippet badge()}
    {#if chosen && !employeeActive}<Badge>Funcionário inativo</Badge>{/if}
  {/snippet}
  <label for="memory-employee">Quem é o funcionário?</label>
  <select
    id="memory-employee"
    bind:value={employeeId}
    onchange={() => {
      extractionResult = null;
      extractSessionId = '';
      void loadMemories();
    }}
    disabled={loadingEmployees}
  >
    <option value="">Selecione um funcionário</option>
    {#each employees as employee (employee.id)}
      <option value={employee.id}>
        {employee.name} — {employee.company} / {employee.department}{employee.active
          ? ''
          : ' (inativo)'}
      </option>
    {/each}
  </select>
  {#if loadingEmployees}
    <p class="meta">Carregando funcionários…</p>
  {:else if employees.length === 0}
    <p class="meta">Nenhum funcionário cadastrado ainda.</p>
  {/if}
  {#if chosen && !employeeActive}
    <p class="meta" role="status">
      {chosen.name} está inativo: novos aprendizados, aprovações e extrações ficam
      bloqueados até a reativação. Rejeitar candidatas e revogar memórias continuam
      disponíveis.
    </p>
  {/if}
</Card>

{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if notice}<p class="notice" role="status">{notice}</p>{/if}

{#if chosen}
  <Card title="Extrair aprendizados de uma conversa">
    <p class="meta">
      A Tina lê a conversa escolhida e propõe aprendizados sobre {chosen.name} como
      candidatas, com a origem registrada. Nada vira memória sem a sua aprovação na
      fila de revisão. A conversa é enviada ao modelo NVIDIA para a extração.
    </p>
    <label for="memory-extract-session">Conversa de origem</label>
    <select
      id="memory-extract-session"
      bind:value={extractSessionId}
      disabled={loadingChats || extracting || !employeeActive}
    >
      <option value="">Selecione uma conversa</option>
      {#each chats as chat (chat.id)}
        <option value={chat.id}>{chat.title} · {formatDate(chat.created_at)}</option>
      {/each}
    </select>
    {#if loadingChats}
      <p class="meta">Carregando conversas…</p>
    {:else if chats.length === 0}
      <p class="meta">Nenhuma conversa registrada ainda.</p>
    {/if}
    <div class="actions">
      <Button
        onclick={() => void extractFromChat()}
        disabled={!employeeActive || extracting || busyId !== '' || !extractSessionId}
      >
        {extracting ? 'Extraindo…' : 'Extrair aprendizados'}
      </Button>
    </div>
    {#if extractionResult}
      <p class="meta" role="status">
        {extractionResult.created} candidata(s) criada(s) aguardando revisão ·
        {extractionResult.skippedDuplicates} ignorada(s) por já existir(em) como
        candidata ou memória vigente.
      </p>
    {/if}
  </Card>

  <Card title="Aguardando revisão">
    {#snippet badge()}
      <Badge tone={pending.length > 0 ? 'ok' : 'default'}>{pending.length}</Badge>
    {/snippet}
    <p class="meta">
      Aprendizados candidatos de {chosen.name}. Eles só viram memória depois da sua aprovação.
    </p>
    {#if loading}
      <p class="meta">Carregando…</p>
    {:else if pending.length === 0}
      <p class="empty">Nada aguardando revisão.</p>
    {:else}
      {#each pending as entry (entry.id)}
        <article class="entry">
          <div class="entry-head">
            <Badge>{CATEGORY_LABELS[entry.category]}</Badge>
            <Badge tone="ok">{STATUS_LABELS[entry.status]}</Badge>
          </div>
          <p class="content">{entry.content}</p>
          {@render provenance(entry)}
          <label for={`note-${entry.id}`}>Observação da revisão (opcional)</label>
          <input
            id={`note-${entry.id}`}
            type="text"
            bind:value={reviewNotes[entry.id]}
            placeholder="Ex.: confirmado com o cliente"
            disabled={busyId === entry.id}
          />
          <div class="actions">
            <Button
              onclick={() => decide(entry, true)}
              disabled={busyId !== '' || !employeeActive}
            >
              {busyId === entry.id ? 'Aprovando…' : 'Aprovar'}
            </Button>
            <Button
              variant="secondary"
              onclick={() => decide(entry, false)}
              disabled={busyId !== ''}
            >
              Rejeitar
            </Button>
          </div>
        </article>
      {/each}
    {/if}
  </Card>

  <Card title="Memória vigente">
    {#snippet badge()}
      <Badge tone={current.length > 0 ? 'ok' : 'default'}>{current.length}</Badge>
    {/snippet}
    <p class="meta">O que {chosen.name} pode usar hoje como memória aprovada.</p>
    {#if loading}
      <p class="meta">Carregando…</p>
    {:else if current.length === 0}
      <p class="empty">Nenhuma memória vigente ainda.</p>
    {:else}
      {#each current as entry (entry.id)}
        <article class="entry">
          <div class="entry-head">
            <Badge>{CATEGORY_LABELS[entry.category]}</Badge>
            <Badge tone="ok">{STATUS_LABELS[entry.status]}</Badge>
          </div>
          <p class="content">{entry.content}</p>
          {@render provenance(entry)}
          {@render decisions(entry)}
          {#if revokeTargetId === entry.id}
            <label for={`revoke-${entry.id}`}>Motivo da revogação (obrigatório)</label>
            <input
              id={`revoke-${entry.id}`}
              type="text"
              bind:value={revokeReason}
              placeholder="Ex.: procedimento mudou"
              disabled={busyId === entry.id}
            />
            <div class="actions">
              <Button
                onclick={() => confirmRevoke(entry)}
                disabled={busyId !== '' || revokeReason.trim().length === 0}
              >
                {busyId === entry.id ? 'Revogando…' : 'Confirmar revogação'}
              </Button>
              <Button
                variant="secondary"
                onclick={() => {
                  revokeTargetId = '';
                  revokeReason = '';
                }}
                disabled={busyId !== ''}
              >
                Cancelar
              </Button>
            </div>
          {:else}
            <div class="actions">
              <Button
                variant="secondary"
                onclick={() => startCorrection(entry)}
                disabled={busyId !== '' || !employeeActive}
              >
                Corrigir
              </Button>
              <Button
                variant="secondary"
                onclick={() => {
                  revokeTargetId = entry.id;
                  revokeReason = '';
                }}
                disabled={busyId !== ''}
              >
                Revogar
              </Button>
            </div>
          {/if}
        </article>
      {/each}
    {/if}
  </Card>

  <div id="memory-form">
    <Card title={correctionTarget ? 'Corrigir memória vigente' : 'Registrar aprendizado'}>
      {#if correctionTarget}
        <p class="meta">
          Você está corrigindo uma memória vigente. A versão atual continua valendo até a
          correção ser aprovada na revisão.
        </p>
      {:else}
        <p class="meta">
          O aprendizado entra como candidato e só vira memória após a sua aprovação.
        </p>
      {/if}
      <label for="memory-category">Categoria</label>
      <select id="memory-category" bind:value={formCategory} disabled={busyId === 'form' || !employeeActive}>
        {#each Object.entries(CATEGORY_LABELS) as [value, label] (value)}
          <option {value}>{label}</option>
        {/each}
      </select>
      <label for="memory-content">O que foi aprendido?</label>
      <textarea
        id="memory-content"
        bind:value={formContent}
        rows="3"
        placeholder="Ex.: o cliente prefere receber o relatório às segundas"
        disabled={busyId === 'form' || !employeeActive}
      ></textarea>
      <label for="memory-source-ref">Referência da origem</label>
      <input
        id="memory-source-ref"
        type="text"
        bind:value={formSourceRef}
        placeholder="Ex.: reunião semanal de 12/12, documento de onboarding"
        disabled={busyId === 'form' || !employeeActive}
      />
      <label for="memory-source-context">Contexto da origem (opcional)</label>
      <input
        id="memory-source-context"
        type="text"
        bind:value={formSourceContext}
        placeholder="Ex.: combinado com o cliente em conversa"
        disabled={busyId === 'form' || !employeeActive}
      />
      <div class="actions">
        <Button onclick={submitLearning} disabled={!formValid || busyId !== ''}>
          {busyId === 'form'
            ? 'Registrando…'
            : correctionTarget
              ? 'Registrar correção para revisão'
              : 'Registrar para revisão'}
        </Button>
        {#if correctionTarget}
          <Button variant="secondary" onclick={cancelCorrection} disabled={busyId !== ''}>
            Cancelar correção
          </Button>
        {/if}
      </div>
    </Card>
  </div>

  <Card title="Histórico">
    {#snippet badge()}
      <Badge>{history.length}</Badge>
    {/snippet}
    <p class="meta">
      Todas as versões de {chosen.name}, incluindo rejeitadas, revogadas e substituídas. Nada é
      apagado.
    </p>
    {#if loading}
      <p class="meta">Carregando…</p>
    {:else if history.length === 0}
      <p class="empty">Nenhum registro ainda.</p>
    {:else}
      {#each history as entry (entry.id)}
        <article class="entry">
          <div class="entry-head">
            <Badge>{CATEGORY_LABELS[entry.category]}</Badge>
            <Badge tone={entry.status === 'approved' ? 'ok' : 'default'}>
              {STATUS_LABELS[entry.status]}
            </Badge>
          </div>
          <p class="content">{entry.content}</p>
          {@render provenance(entry)}
          {@render decisions(entry)}
        </article>
      {/each}
    {/if}
  </Card>
{/if}
</div>

<style>
  .stack {
    display: flex;
    flex-direction: column;
    gap: 1.25rem;
  }

  .page-head {
    display: flex;
    gap: 1rem;
    align-items: flex-start;
    margin-bottom: 1.25rem;
  }

  .page-head h1 {
    margin: 0 0 0.25rem;
    color: var(--tina-title);
  }

  .subtitle {
    margin: 0;
    color: var(--tina-text-muted);
  }

  .back {
    margin: 0.5rem 0 0;
  }

  .back a {
    color: var(--tina-pink-deep);
    font-size: 0.85rem;
    font-weight: 600;
    text-decoration: none;
  }

  .back a:hover {
    text-decoration: underline;
  }

  .meta {
    margin: 0;
    font-size: 0.85rem;
    color: var(--tina-text-muted);
  }

  .empty {
    margin: 0;
    color: var(--tina-text-muted);
    font-style: italic;
  }

  .error {
    margin: 1rem 0 0;
    padding: 0.75rem 1rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-tint);
    color: var(--tina-pink-deep);
  }

  .notice {
    margin: 1rem 0 0;
    padding: 0.75rem 1rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-pink);
    color: var(--tina-text);
  }

  .entry {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    padding: 1rem 0;
    border-bottom: 1px solid var(--tina-border);
  }

  .entry:last-child {
    border-bottom: none;
    padding-bottom: 0;
  }

  .entry-head {
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .content {
    margin: 0;
    color: var(--tina-text);
    white-space: pre-wrap;
  }

  .actions {
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
    margin-top: 0.25rem;
  }

  label {
    font-size: 0.85rem;
    font-weight: 600;
    color: var(--tina-text);
  }

  select,
  input,
  textarea {
    width: 100%;
    box-sizing: border-box;
    padding: 0.6rem 0.75rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    color: var(--tina-text);
    font: inherit;
    font-size: 0.9rem;
  }

  select:focus-visible,
  input:focus-visible,
  textarea:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  select:disabled,
  input:disabled,
  textarea:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }

  textarea {
    resize: vertical;
  }
</style>
