<script lang="ts">
  import {
    pendingItems,
    pendingTotal,
    type ChatPendingSummary,
    type PendingCategory
  } from '../chat/pending';

  // Fonte única: a Caixa não busca o resumo por conta própria. Ela
  // recebe o mesmo estado que alimenta o contador do menu e o resumo
  // do chat (na tela principal), e o botão Atualizar chama a mesma
  // reconferência dessa fonte. Assim menu e Caixa nunca mostram
  // números de leituras diferentes. Se uma leitura falhar, os dois
  // seguem com o último resumo conhecido, cada um do seu jeito: o
  // menu só preserva o contador, sem aviso; a Caixa mostra um aviso
  // próprio, sem o detalhe do erro (o detalhe aparece no chat).
  let {
    summary = null,
    loading = false,
    failed = false,
    onRefresh
  }: {
    summary?: ChatPendingSummary | null;
    loading?: boolean;
    failed?: boolean;
    onRefresh?: () => void;
  } = $props();

  type Filter = 'all' | PendingCategory;
  let filter = $state<Filter>('all');

  let items = $derived(summary ? pendingItems(summary) : []);
  let total = $derived(summary ? pendingTotal(summary) : 0);
  let visibleItems = $derived(items.filter(item => filter === 'all' || item.category === filter));
  let visibleTotal = $derived(visibleItems.reduce((total, item) => total + item.count, 0));
  const error = 'Não foi possível consultar suas pendências.';
</script>

<section class="inbox" aria-label="Caixa de entrada de atenção">
  <header>
    <div>
      <h1>Caixa de entrada</h1>
      <p>
        Tudo que depende de uma decisão sua, num lugar só. O número conta todas as filas
        abaixo, incluindo propostas, planos e contratações que você decide no chat.
      </p>
    </div>
    <button type="button" onclick={onRefresh} disabled={loading}>Atualizar</button>
  </header>

  <div class="summary" aria-live="polite">
    {#if !summary && !failed && loading}
      <p role="status">Consultando pendências…</p>
    {:else if !summary && !failed}
      <p role="status">Pendências ainda não consultadas. Use Atualizar para consultar agora.</p>
    {:else if failed && !summary}
      <p role="alert">{error}</p>
    {:else if summary}
      <strong>{total}</strong>
      <span>{total === 1 ? 'pendência aguardando você, somando todas as filas' : 'pendências aguardando você, somando todas as filas'}</span>
    {/if}
  </div>

  <label class="filter">Filtrar fila
    <select bind:value={filter}>
      <option value="all">Todas</option>
      <option value="supervision">Supervisão e aprovações</option>
      <option value="chat">Propostas, planos e contratações do chat</option>
      <option value="reviews">Avaliações profissionais</option>
      <option value="memory">Memórias</option>
    </select>
  </label>

  {#if failed && summary}
    <p class="error" role="alert">{error}</p>
  {/if}
  {#if !loading && summary && visibleItems.length === 0}
    <p class="empty">{filter === 'all' ? 'Nenhuma pendência aguardando você agora.' : 'Nenhuma pendência nesta fila.'}</p>
  {:else if visibleItems.length > 0}
    <p class="count">
      {visibleTotal} {visibleTotal === 1 ? 'item' : 'itens'} nesta visão{filter === 'all'
        ? ''
        : `, de ${total} no total`}
    </p>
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

  <p class="privacy">Aqui você vê só quantos itens esperam em cada fila e onde decidir. O conteúdo de cada revisão, proposta e memória continua na tela de origem.</p>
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
