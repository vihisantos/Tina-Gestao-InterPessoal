<script lang="ts">
  import Badge from './Badge.svelte';
  import Button from './Button.svelte';
  import Card from './Card.svelte';
  import {
    pendingBadgeLabel,
    pendingHeadline,
    pendingItems,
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
</script>

<Card title="Pendências aguardando você">
  {#snippet badge()}
    <Badge tone={summary && summary.total > 0 ? 'ok' : 'default'}>
      {summary ? pendingBadgeLabel(summary) : '…'}
    </Badge>
  {/snippet}
  {#if loading && !summary}
    <p class="detail" role="status">Verificando suas pendências…</p>
  {:else if error && !summary}
    <p class="error" role="alert">Não foi possível verificar suas pendências: {error}</p>
    {#if onRetry}
      <Button onclick={onRetry}>Tentar novamente</Button>
    {/if}
  {:else if summary}
    <p class="headline">{pendingHeadline(summary)}</p>
    {#if items.length > 0}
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
    {#if error}
      <p class="error" role="alert">Não foi possível atualizar as pendências: {error}</p>
      {#if onRetry}
        <Button onclick={onRetry}>Tentar novamente</Button>
      {/if}
    {/if}
  {/if}
</Card>

<style>
  .headline {
    margin: 0;
    color: var(--tina-text);
    font-weight: 600;
    line-height: 1.5;
  }

  .detail {
    margin: 0;
    color: var(--tina-text-muted);
    font-size: 0.85rem;
    line-height: 1.55;
  }

  .error {
    margin: 0;
    color: var(--tina-pink-deep);
    font-weight: 600;
    font-size: 0.85rem;
    line-height: 1.55;
  }

  .pending-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }

  .pending-list li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.25rem 0.75rem;
    padding: 0.55rem 0;
    border-bottom: 1px solid var(--tina-border);
  }

  .pending-list li:last-child {
    border-bottom: none;
  }

  .pending-text {
    color: var(--tina-text);
    font-weight: 600;
  }

  .pending-link {
    color: var(--tina-pink-deep);
    font-weight: 600;
    text-decoration: none;
  }

  .pending-link:hover {
    text-decoration: underline;
  }

  .pending-link:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .pending-hint {
    color: var(--tina-text-muted);
    font-size: 0.85rem;
  }
</style>
