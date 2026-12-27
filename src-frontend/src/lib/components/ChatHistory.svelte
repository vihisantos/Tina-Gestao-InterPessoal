<script lang="ts">
  import { onMount } from 'svelte';
  import ChatMessage from './ChatMessage.svelte';
  import { isNearBottom } from '../chat/scroll';

  type Message = {
    id: string;
    role: string;
    content: string;
    tool_call_id?: string | null;
    tool_calls_json?: string | null;
  };
  let { messages, partial = '', loading = false, generating = false, cancelling = false, greeting = 'Olá! O que vamos fazer hoje?' }: {
    messages: Message[]; partial?: string; loading?: boolean; generating?: boolean; cancelling?: boolean; greeting?: string;
  } = $props();

  let viewport: HTMLDivElement;
  let content: HTMLDivElement;
  let following = $state(true);

  function jumpToLatest() {
    following = true;
    viewport.scrollTop = viewport.scrollHeight;
  }

  function onScroll() {
    following = isNearBottom(viewport);
  }

  onMount(() => {
    jumpToLatest();
    // Observe content, including diagrams that finish rendering asynchronously,
    // and viewport resizing. Never move a reader who has scrolled upward.
    const observer = new ResizeObserver(() => {
      if (following) jumpToLatest();
    });
    observer.observe(content);
    observer.observe(viewport);
    return () => observer.disconnect();
  });
</script>

<div class="history-shell">
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (histórico rolável acessível por teclado) -->
  <div class="chat-history" role="log" aria-label="Histórico da conversa" aria-live="polite" aria-busy={loading} bind:this={viewport} onscroll={onScroll} tabindex="0">
    <div class="history-content" bind:this={content}>
      {#if !messages.length && !partial && !generating}
        <p class="greeting" role="status">{greeting}</p>
      {/if}
      {#each messages as message (message.id)}
        {#if message.tool_calls_json}
          <div class="tool-note" role="note">A Tina solicitou ações com ferramentas. Revise o plano antes de autorizar.</div>
        {:else if message.tool_call_id}
          <div class="tool-note" role="note">Resultado de ferramenta registrado no plano.</div>
        {:else}
          <ChatMessage role={message.role} content={message.content} />
        {/if}
      {/each}
      {#if partial}<ChatMessage role="assistant" content={partial} streaming />{/if}
      {#if generating}<p class="generation" role="status">{cancelling ? 'Interrompendo resposta…' : partial ? 'Tina está respondendo…' : 'Tina está preparando a resposta…'}</p>{/if}
    </div>
  </div>
  {#if !following}
    <button class="latest" type="button" onclick={jumpToLatest}>Ir para a última mensagem ↓</button>
  {/if}
</div>

<style>
  .generation { color: var(--tina-text-muted); font-size: .85rem; margin: .25rem 0 .25rem 2.4rem; }
  .tool-note { align-self: flex-start; max-width: 42rem; padding: .45rem .7rem; border: 1px dashed var(--tina-border-strong); border-radius: var(--tina-radius-md); background: var(--tina-surface-tint); color: var(--tina-text-muted); font-size: .8rem; }
  .history-shell { position: relative; min-width: 0; flex: 1; min-height: 0; display: flex; flex-direction: column; width: 100%; }
  .chat-history { flex: 1; min-height: 0; overflow: auto; overflow-anchor: none; scrollbar-width: thin; }
  .history-content { display: flex; flex-direction: column; gap: 1.1rem; min-width: 0; padding: .5rem 0 1rem; }
  .greeting { margin: 0; color: var(--tina-text-muted); line-height: 1.55; }
  .latest { position: absolute; left: 50%; transform: translateX(-50%); bottom: .5rem; padding: .4rem .75rem; color: var(--tina-pink-deep); background: var(--tina-surface); border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-pill); font: inherit; cursor: pointer; box-shadow: var(--tina-shadow-card); }
  .latest:focus-visible, .chat-history:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
</style>
