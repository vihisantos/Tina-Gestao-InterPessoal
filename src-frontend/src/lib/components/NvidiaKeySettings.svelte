<script lang="ts">
  // Seção da chave NVIDIA em Ajustes: estado sem revelar o valor, campo
  // mascarado para colar/trocar, salvar no cofre do Windows, testar a
  // conexão de verdade (catálogo de modelos) e remover com confirmação.
  import { onMount, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import Badge from './Badge.svelte';
  import Card from './Card.svelte';
  import {
    normalizeNvidiaKey,
    nvidiaConnectionNotice,
    nvidiaKeyErrorMessage,
    nvidiaKeyProblem,
    nvidiaKeyStatusDetail,
    nvidiaKeyStatusLabel,
    type NvidiaKeyStatus
  } from '$lib/nvidia-key';

  let {
    onChanged,
    previewStatus
  }: {
    onChanged?: (configured: boolean) => void;
    /** Estado forçado só em desenvolvimento, para screenshot conferido. */
    previewStatus?: NvidiaKeyStatus;
  } = $props();

  let status = $state<NvidiaKeyStatus>(untrack(() => previewStatus) ?? 'loading');
  let draft = $state('');
  let visible = $state(false);
  let busy = $state<'save' | 'test' | 'remove' | null>(null);
  let confirmingRemove = $state(false);
  let error = $state('');
  let notice = $state('');

  async function refresh() {
    try {
      const configured = await invoke<boolean>('chat_has_key');
      status = configured ? 'configured' : 'missing';
    } catch {
      status = 'unknown';
    }
  }

  onMount(() => {
    if (!previewStatus) void refresh();
  });

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    const problem = nvidiaKeyProblem(draft);
    if (problem) {
      error = problem;
      notice = '';
      return;
    }
    const key = normalizeNvidiaKey(draft);
    draft = '';
    visible = false;
    busy = 'save';
    error = '';
    notice = '';
    try {
      await invoke('chat_set_key', { key });
      status = 'configured';
      confirmingRemove = false;
      notice = 'Chave salva no cofre do Windows. Agora teste a conexão para confirmar.';
      onChanged?.(true);
    } catch (cause) {
      error = nvidiaKeyErrorMessage(cause);
      await refresh();
    } finally {
      busy = null;
    }
  }

  async function testConnection() {
    if (busy) return;
    busy = 'test';
    error = '';
    notice = '';
    try {
      const models = await invoke<string[]>('nvidia_models');
      status = 'configured';
      notice = nvidiaConnectionNotice(models.length);
      onChanged?.(true);
    } catch (cause) {
      error = nvidiaKeyErrorMessage(cause);
      await refresh();
    } finally {
      busy = null;
    }
  }

  async function remove() {
    if (busy) return;
    busy = 'remove';
    error = '';
    notice = '';
    try {
      await invoke('chat_delete_key');
      status = 'missing';
      confirmingRemove = false;
      notice = 'Chave removida do cofre do Windows. A Tina não conversa até salvar outra.';
      onChanged?.(false);
    } catch (cause) {
      error = nvidiaKeyErrorMessage(cause);
      await refresh();
    } finally {
      busy = null;
    }
  }
</script>

<Card title="Chave da NVIDIA">
  {#snippet badge()}
    <Badge tone={status === 'configured' ? 'ok' : 'default'}>
      {nvidiaKeyStatusLabel(status)}
    </Badge>
  {/snippet}

  <p class="detail">
    É a chave que deixa a Tina conversar usando a NVIDIA. Ela fica guardada no cofre do
    Windows, só neste computador, e nunca aparece aqui depois de salva.
  </p>
  <p class="detail" role="status">{nvidiaKeyStatusDetail(status)}</p>

  <form onsubmit={save}>
    <label for="settings-nvidia-key">
      {status === 'configured' ? 'Cole uma chave nova para trocar' : 'Cole sua chave da NVIDIA'}
    </label>
    <div class="control">
      <input
        id="settings-nvidia-key"
        type={visible ? 'text' : 'password'}
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        placeholder="Cole a chave aqui"
        disabled={busy !== null}
        bind:value={draft}
      />
      <button
        type="button"
        class="toggle"
        aria-pressed={visible}
        aria-label={visible ? 'Ocultar chave' : 'Mostrar chave'}
        disabled={busy !== null}
        onclick={() => (visible = !visible)}
      >
        {visible ? 'Ocultar' : 'Mostrar'}
      </button>
    </div>
    <div class="actions">
      <button class="primary" type="submit" disabled={busy !== null || !draft.trim()}>
        {busy === 'save' ? 'Salvando…' : 'Salvar no cofre do Windows'}
      </button>
      <button
        class="secondary"
        type="button"
        disabled={busy !== null || status === 'missing'}
        onclick={() => void testConnection()}
      >
        {busy === 'test' ? 'Testando…' : 'Testar conexão'}
      </button>
      {#if status !== 'missing' && !confirmingRemove}
        <button
          class="secondary danger"
          type="button"
          disabled={busy !== null}
          onclick={() => (confirmingRemove = true)}
        >
          Remover chave
        </button>
      {/if}
    </div>
  </form>

  {#if confirmingRemove}
    <div class="confirm" role="alert">
      <p>Remover a chave salva? A Tina para de conversar até você salvar outra.</p>
      <div class="actions">
        <button class="primary" type="button" disabled={busy !== null} onclick={() => void remove()}>
          {busy === 'remove' ? 'Removendo…' : 'Sim, remover'}
        </button>
        <button
          class="secondary"
          type="button"
          disabled={busy !== null}
          onclick={() => (confirmingRemove = false)}
        >
          Cancelar
        </button>
      </div>
    </div>
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}
</Card>

<style>
  .detail {
    margin: 0;
    color: var(--tina-text-muted);
    line-height: 1.6;
  }

  form {
    display: flex;
    flex-direction: column;
    gap: 0.7rem;
    max-width: 34rem;
  }

  label {
    font-weight: 600;
    color: var(--tina-text);
    font-size: 0.92rem;
  }

  .control {
    display: flex;
    align-items: stretch;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    overflow: hidden;
  }

  .control:focus-within {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  input {
    flex: 1;
    min-width: 0;
    border: 0;
    padding: 0.8rem 0.9rem;
    font: inherit;
    color: var(--tina-text);
    background: transparent;
  }

  input:focus {
    outline: none;
  }

  .toggle {
    flex: none;
    border: 0;
    border-left: 1px solid var(--tina-border);
    background: var(--tina-surface-tint);
    color: var(--tina-pink-deep);
    font: inherit;
    font-size: 0.85rem;
    font-weight: 700;
    padding: 0 0.9rem;
    cursor: pointer;
  }

  .toggle:focus-visible,
  .primary:focus-visible,
  .secondary:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem;
  }

  .primary {
    padding: 0.7rem 1.3rem;
    border: 1px solid transparent;
    border-radius: var(--tina-radius-pill);
    background: var(--tina-gradient-button);
    color: var(--tina-text-on-pink);
    font: inherit;
    font-weight: 700;
    cursor: pointer;
    box-shadow: var(--tina-shadow-button);
  }

  .secondary {
    padding: 0.7rem 1.1rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-pill);
    background: var(--tina-surface);
    color: var(--tina-text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }

  .secondary.danger {
    color: var(--tina-pink-deep);
  }

  .primary:disabled,
  .secondary:disabled,
  .toggle:disabled {
    opacity: 0.55;
    cursor: not-allowed;
    box-shadow: none;
  }

  .confirm {
    display: flex;
    flex-direction: column;
    gap: 0.7rem;
    background: var(--tina-surface-pink);
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    padding: 0.9rem 1rem;
    max-width: 34rem;
  }

  .confirm p {
    margin: 0;
    color: var(--tina-text);
    line-height: 1.55;
  }

  .error {
    margin: 0;
    color: var(--tina-pink-deep);
    font-weight: 600;
    line-height: 1.55;
  }

  .notice {
    margin: 0;
    color: var(--tina-text);
    background: var(--tina-surface-pink);
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    padding: 0.8rem 1rem;
    line-height: 1.55;
  }
</style>
