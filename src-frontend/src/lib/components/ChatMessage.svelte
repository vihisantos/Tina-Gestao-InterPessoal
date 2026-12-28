<script lang="ts">
  import MarkdownContent from './MarkdownContent.svelte';

  let {
    role,
    content,
    streaming = false
  }: {
    role: string;
    content: string;
    streaming?: boolean;
  } = $props();

  const label = $derived(role === 'user' ? 'Você' : 'Tina');
  let copyStatus = $state('');

  async function copyResponse() {
    try {
      await navigator.clipboard.writeText(content);
      copyStatus = 'Resposta copiada.';
    } catch {
      copyStatus = 'Não foi possível copiar a resposta.';
    }
  }
</script>

{#if role === 'user'}
  <article class="chat-message user" data-role="user" aria-label={label}>
    <MarkdownContent {content} {streaming} />
  </article>
{:else}
  <article class="chat-message assistant" data-role="assistant" aria-label={label}>
    <img class="mascot" src="/tina.png" alt="" aria-hidden="true" />
    <div class="body">
      <MarkdownContent {content} {streaming} />
      {#if !streaming && content}
        <div class="response-actions">
          <button type="button" onclick={copyResponse} title="Copiar resposta">
            <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="12" height="12" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" /></svg>
            Copiar resposta
          </button>
          <span role="status">{copyStatus}</span>
        </div>
      {/if}
    </div>
  </article>
{/if}

<style>
  .chat-message { min-width: 0; line-height: 1.6; color: var(--tina-text); }
  .chat-message.user {
    align-self: flex-end;
    max-width: min(78%, 34rem);
    padding: .8rem 1.1rem;
    border-radius: 1.25rem;
    background: var(--tina-surface-pink);
  }
  .chat-message.assistant {
    align-self: stretch;
    display: flex; gap: .7rem; align-items: flex-start;
    padding: .25rem 0;
  }
  .mascot { width: 1.7rem; height: 1.7rem; object-fit: contain; flex: none; margin-top: .15rem; }
  .body { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: .35rem; }
  .response-actions { display: flex; align-items: center; gap: .5rem; font-size: .75rem; color: var(--tina-text-muted); }
  .response-actions button {
    display: inline-flex; align-items: center; gap: .35rem;
    border: 0; border-radius: var(--tina-radius-pill); padding: .3rem .55rem;
    background: transparent; color: var(--tina-text-muted); font: inherit; cursor: pointer;
  }
  .response-actions button:hover { background: var(--tina-surface-tint); color: var(--tina-pink-deep); }
  .response-actions button:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  @media (max-width: 640px) {
    .chat-message.user { max-width: 92%; }
  }
</style>
