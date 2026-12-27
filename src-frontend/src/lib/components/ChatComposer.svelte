<script lang="ts">
  let { draft = $bindable(''), disabled = false, busy = false, readOnly = false, generating = false, cancelling = false, placeholder = 'Mensagem para a Tina…', onSend, onCancel }: {
    draft?: string; disabled?: boolean; busy?: boolean; readOnly?: boolean; generating?: boolean; cancelling?: boolean;
    placeholder?: string;
    onSend: () => void; onCancel: () => void;
  } = $props();
  let textarea: HTMLTextAreaElement | undefined = $state();

  function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!disabled && !busy && draft.trim()) onSend();
  }

  function keydown(event: KeyboardEvent) {
    if (event.key !== 'Enter' || event.shiftKey || event.ctrlKey || event.altKey || event.metaKey || event.isComposing || event.keyCode === 229) return;
    event.preventDefault();
    if (!event.repeat && !disabled && !busy && draft.trim()) onSend();
  }

  $effect(() => {
    void draft;
    if (textarea) {
      textarea.style.height = 'auto';
      textarea.style.height = Math.min(180, Math.max(52, textarea.scrollHeight)) + 'px';
    }
  });
</script>

<form class="composer" onsubmit={submit}>
  <label class="sr-only" for="chat-draft">Mensagem</label>
  <div class="pill">
    <textarea id="chat-draft" bind:this={textarea} bind:value={draft} disabled={disabled || busy} readonly={readOnly} rows="1" onkeydown={keydown} aria-describedby="composer-help" {placeholder}></textarea>
    <div class="actions">
      {#if busy}
        <button class="cancel" type="button" disabled={!generating || cancelling} onclick={onCancel}>{cancelling ? 'Interrompendo…' : 'Interromper'}</button>
      {:else}
        <button class="send" type="submit" disabled={disabled || !draft.trim()} aria-label="Enviar" title="Enviar">
          <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5 12l7-7 7 7" /></svg>
        </button>
      {/if}
    </div>
  </div>
  <small id="composer-help">Enter para enviar · Shift+Enter para nova linha</small>
</form>

<style>
  .composer { display: flex; flex-direction: column; gap: .45rem; width: 100%; }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
  .pill {
    display: flex; align-items: flex-end; gap: .5rem;
    padding: .65rem .65rem .65rem 1.25rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: 1.75rem;
    background: var(--tina-surface);
    box-shadow: var(--tina-shadow-card);
  }
  .pill:focus-within { border-color: var(--tina-pink); box-shadow: var(--tina-shadow-card-hover); }
  textarea {
    flex: 1; min-width: 0; min-height: 52px; max-height: 180px;
    overflow-y: auto; resize: none; padding: .8rem 0 .2rem;
    border: 0; font: inherit; font-size: 1rem; line-height: 1.45;
    background: transparent; color: var(--tina-text);
  }
  textarea::placeholder { color: var(--tina-text-soft); }
  textarea:focus { outline: none; }
  .actions { display: flex; align-items: center; flex: none; padding-bottom: .15rem; }
  small { color: var(--tina-text-soft); font-size: .75rem; text-align: center; }
  .send {
    display: grid; place-items: center;
    width: 2.6rem; height: 2.6rem; border: 0; border-radius: 50%;
    background: var(--tina-gradient-button); color: var(--tina-text-on-pink);
    box-shadow: var(--tina-shadow-button); cursor: pointer;
  }
  .send:hover:not(:disabled) { filter: brightness(1.05); }
  .cancel {
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-pill);
    padding: .55rem 1rem; font: inherit; font-weight: 600;
    color: var(--tina-pink-deep); background: var(--tina-surface); cursor: pointer;
  }
  button:disabled { opacity: .45; cursor: default; box-shadow: none; }
  button:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
</style>
