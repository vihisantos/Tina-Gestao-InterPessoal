<script lang="ts">
  import { onMount } from 'svelte';
  import { chatPendingSummary, pendingItems, type ChatPendingSummary, EMPTY_PENDING_SUMMARY } from '../chat/pending';

  type Filter = 'all' | 'supervision' | 'chat' | 'reviews' | 'memory';
  let summary = $state<ChatPendingSummary | null>(null);
  let loading = $state(true);
  let error = $state('');
  let filter = $state<Filter>('all');
  let request = 0;

  const categories: Record<string, Filter> = {
    executionReviewsPending: 'supervision',
    employeesAwaitingApproval: 'supervision',
    employeesSuspended: 'supervision',
    chatProposalsPending: 'chat',
    chatPlansAwaitingAuthorization: 'chat',
    performanceDraftsPending: 'reviews',
    memoryCandidatesPending: 'memory'
  };

  let items = $derived(summary ? pendingItems(summary) : []);
  let visibleItems = $derived(items.filter(item => filter === 'all' || categories[item.key] === filter));
  let visibleTotal = $derived(visibleItems.reduce((total, item) => total + item.count, 0));

  async function refresh() {
    const current = ++request;
    loading = true;
    error = '';
    try {
      const result = await chatPendingSummary();
      if (current === request) summary = result;
    } catch {
      if (current === request) error = 'Não foi possível consultar as filas da instalação.';
    } finally {
      if (current === request) loading = false;
    }
  }

  onMount(() => {
    void refresh();
    return () => { request++; };
  });
</script>

<section class="inbox" aria-label="Caixa de entrada de atenção">
  <header>
    <div>
      <h1>Caixa de entrada</h1>
      <p>Reúna o que depende de uma decisão sua. Os números vêm das filas reais da instalação.</p>
    </div>
    <button type="button" onclick={refresh} disabled={loading}>Atualizar</button>
  </header>

  <div class="summary" aria-live="polite">
    {#if loading && !summary}
      <p role="status">Consultando pendências…</p>
    {:else if error && !summary}
      <p role="alert">{error}</p>
    {:else if summary}
      <strong>{summary.total}</strong>
      <span>{summary.total === 1 ? 'pendência aguardando você' : 'pendências aguardando você'}</span>
    {/if}
  </div>

  <label class="filter">Filtrar fila
    <select bind:value={filter}>
      <option value="all">Todas</option>
      <option value="supervision">Supervisão e aprovações</option>
      <option value="chat">Propostas e planos do chat</option>
      <option value="reviews">Avaliações profissionais</option>
      <option value="memory">Memórias</option>
    </select>
  </label>

  {#if error && summary}
    <p class="error" role="alert">{error}</p>
  {/if}
  {#if !loading && summary && visibleItems.length === 0}
    <p class="empty">{filter === 'all' ? 'Nenhuma pendência aguardando você agora.' : 'Nenhuma pendência nesta fila.'}</p>
  {:else if visibleItems.length > 0}
    <p class="count">{visibleTotal} {visibleTotal === 1 ? 'item' : 'itens'} nesta visão</p>
    <ul>
      {#each visibleItems as item (item.key)}
        <li>
          <div>
            <strong>{item.text}</strong>
            <small>{item.actionLabel}</small>
          </div>
          {#if item.href}
            <a href={item.href}>Abrir fila</a>
          {:else}
            <span class="hint">Abra a conversa correspondente no chat</span>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  <p class="privacy">Esta primeira etapa exibe apenas contagens agregadas e destinos autorizados. O conteúdo de revisões, propostas e memórias continua nas telas de origem; nenhum item, leitura ou alerta individual é inventado.</p>
</section>

<style>
  .inbox { display: grid; gap: 1rem; max-width: 58rem; }
  header { display: flex; align-items: flex-start; justify-content: space-between; gap: 1rem; }
  h1, p { margin: 0; }
  header p, .privacy, .hint, small { color: var(--tina-text-muted); font-size: .88rem; line-height: 1.5; }
  button, select { font: inherit; padding: .6rem .75rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-md); background: var(--tina-surface); color: inherit; }
  button { cursor: pointer; }
  button:focus-visible, select:focus-visible, a:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  .summary { display: flex; align-items: baseline; gap: .5rem; padding: 1rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-md); background: var(--tina-surface); }
  .summary strong { font-size: 2rem; color: var(--tina-pink-deep); }
  .filter { display: grid; gap: .35rem; max-width: 24rem; font-weight: 600; font-size: .88rem; }
  ul { list-style: none; margin: 0; padding: 0; display: grid; gap: .6rem; }
  li { display: flex; justify-content: space-between; align-items: center; gap: .8rem; padding: .85rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-md); background: var(--tina-surface); }
  li div { display: grid; gap: .25rem; }
  a { color: var(--tina-pink-deep); font-weight: 700; text-decoration: none; white-space: nowrap; }
  a:hover { text-decoration: underline; }
  .empty { padding: 1rem; color: var(--tina-text-muted); border: 1px dashed var(--tina-border-strong); border-radius: var(--tina-radius-md); }
  .count { color: var(--tina-text-muted); font-size: .85rem; }
  .error { color: var(--tina-pink-deep); font-weight: 600; }
  .privacy { border-top: 1px solid var(--tina-border); padding-top: .8rem; }
  @media (max-width: 600px) { header, li { align-items: flex-start; flex-direction: column; } }
</style>
