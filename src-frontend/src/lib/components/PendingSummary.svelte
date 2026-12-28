<script lang="ts">
  import Badge from './Badge.svelte';
  import Button from './Button.svelte';
  import {
    pendingBadgeLabel,
    pendingHeadline,
    pendingItems,
    pendingTotal,
    type ChatPendingSummary
  } from '../chat/pending';

  let {
    summary = null,
    loading = false,
    error = '',
    onRetry
  }: {
    summary?: ChatPendingSummary | null;
    loading?: boolean;
    error?: string;
    onRetry?: () => void;
  } = $props();

  let items = $derived(summary ? pendingItems(summary) : []);
  // Ponto e tom seguem a mesma soma das filas que o número do selo
  // mostra, nunca o campo total solto do resumo.
  let hasPending = $derived(!!summary && pendingTotal(summary) > 0);
</script>

<section class="pending-bar" aria-label="Pendências aguardando você">
  <div class="bar-line">
    <span class="dot" class:active={hasPending} aria-hidden="true"></span>
    {#if loading && !summary}
      <p class="headline" role="status">Verificando suas pendências…</p>
    {:else if error && !summary}
      <p class="headline error" role="alert">Não foi possível verificar suas pendências: {error}</p>
      {#if onRetry}
        <Button onclick={onRetry}>Tentar novamente</Button>
      {/if}
    {:else if summary}
      <p class="headline">{pendingHeadline(summary)}</p>
      <span class="badge">
        <Badge tone={hasPending ? 'ok' : 'default'}>{pendingBadgeLabel(summary)}</Badge>
      </span>
    {/if}
  </div>
  {#if summary && items.length > 0}
    <ul class="pending-list">
      {#each items as item (item.key)}
        <li>
          <span class="pending-text">{item.text}</span>
          {#if item.href}
            <a class="pending-link" href={item.href}>{item.actionLabel}</a>
          {:else}
            <span class="pending-hint">{item.actionLabel}</span>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if summary && error}
    <div class="bar-line">
      <p class="headline error" role="alert">Não foi possível atualizar as pendências: {error}</p>
      {#if onRetry}
        <Button onclick={onRetry}>Tentar novamente</Button>
      {/if}
    </div>
  {/if}
</section>

<style>
  .pending-bar {
    width: 100%;
    padding: .55rem .9rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-pill);
    background: var(--tina-surface-tint);
  }
  .pending-bar:has(.pending-list) { border-radius: 1.1rem; }
  .bar-line { display: flex; align-items: center; gap: .55rem; min-width: 0; }
  .dot { width: .5rem; height: .5rem; border-radius: 50%; background: var(--tina-pink-soft); flex: none; }
  .dot.active { background: var(--tina-pink); }
  .headline { margin: 0; flex: 1; min-width: 0; color: var(--tina-text); font-size: .88rem; font-weight: 600; line-height: 1.45; }
  .headline.error { color: var(--tina-pink-deep); }
  .badge { flex: none; text-transform: uppercase; }
  .pending-list { list-style: none; margin: .35rem 0 0; padding: 0; display: flex; flex-direction: column; }
  .pending-list li {
    display: flex; flex-wrap: wrap; align-items: baseline;
    gap: .15rem .75rem; padding: .45rem 0 .45rem 1.05rem;
    border-top: 1px solid var(--tina-border); font-size: .88rem;
  }
  .pending-text { color: var(--tina-text); font-weight: 600; }
  .pending-link { color: var(--tina-pink-deep); font-weight: 600; text-decoration: none; }
  .pending-link:hover { text-decoration: underline; }
  .pending-link:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  .pending-hint { color: var(--tina-text-muted); font-size: .85rem; }
</style>
