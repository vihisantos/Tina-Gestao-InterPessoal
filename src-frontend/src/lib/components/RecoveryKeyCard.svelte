<script lang="ts">
  // Kit de recuperação: mostra a chave uma única vez, com copiar, baixar
  // arquivo, confirmação de que guardou e verificação de um trecho antes
  // de concluir. Usado no primeiro acesso, na recuperação e nos ajustes.
  import Button from './Button.svelte';
  import {
    recoveryGroupMatches,
    recoveryKeyGroups,
    recoveryKitFileText
  } from '$lib/owner-gate';

  let {
    recoveryKey,
    displayName = null,
    doneLabel = 'Concluir',
    busy = false,
    onDone
  }: {
    recoveryKey: string;
    displayName?: string | null;
    doneLabel?: string;
    busy?: boolean;
    onDone: () => void;
  } = $props();

  let copied = $state(false);
  let saved = $state(false);
  let typedGroup = $state('');
  let verifyError = $state('');

  const groups = $derived(recoveryKeyGroups(recoveryKey));
  // Trecho pedido: o terceiro grupo (índice 2), longe das bordas.
  const verifyIndex = 2;
  const ordinals = ['primeiro', 'segundo', 'terceiro', 'quarto', 'quinto', 'sexto', 'sétimo', 'oitavo'];
  const groupOk = $derived(recoveryGroupMatches(recoveryKey, verifyIndex, typedGroup));
  const ready = $derived(saved && groupOk && !busy);

  async function copyKey() {
    try {
      await navigator.clipboard.writeText(recoveryKey);
      copied = true;
    } catch {
      // Sem área de transferência: seleciona o texto para copiar na mão.
      const node = document.getElementById('recovery-key-text');
      if (node) {
        const range = document.createRange();
        range.selectNodeContents(node);
        const selection = window.getSelection();
        selection?.removeAllRanges();
        selection?.addRange(range);
      }
      copied = false;
    }
  }

  function downloadKey() {
    const blob = new Blob([recoveryKitFileText(recoveryKey, displayName)], {
      type: 'text/plain;charset=utf-8'
    });
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = 'tina-chave-de-recuperacao.txt';
    link.click();
    URL.revokeObjectURL(url);
  }

  function conclude() {
    if (!saved) {
      verifyError = 'Confirme que você guardou a chave antes de concluir.';
      return;
    }
    if (!groupOk) {
      verifyError = `O trecho não confere. Digite o ${ordinals[verifyIndex]} grupo exatamente como aparece acima.`;
      return;
    }
    verifyError = '';
    onDone();
  }
</script>

<div class="kit">
  <p class="kit-intro">
    Esta é a sua <strong>chave de recuperação</strong>. Se um dia esquecer a senha, é com ela que
    você volta. Ela aparece <strong>uma única vez</strong>: guarde fora deste computador, num
    lugar só seu.
  </p>

  <p class="key" id="recovery-key-text" aria-label="Chave de recuperação">
    {#each groups as group, index (index)}
      <span class="group">{group}</span>{#if index < groups.length - 1}<span class="dash">-</span>{/if}
    {/each}
  </p>

  <div class="actions">
    <Button variant="secondary" onclick={() => void copyKey()}>
      {copied ? 'Copiada' : 'Copiar chave'}
    </Button>
    <Button variant="secondary" onclick={downloadKey}>Baixar arquivo</Button>
  </div>

  <label class="saved">
    <input type="checkbox" bind:checked={saved} />
    <span>Já guardei minha chave de recuperação em lugar seguro.</span>
  </label>

  <div class="verify">
    <label for="recovery-verify">
      Para confirmar, digite o {ordinals[verifyIndex]} grupo da chave
    </label>
    <input
      id="recovery-verify"
      autocomplete="off"
      autocapitalize="characters"
      spellcheck="false"
      maxlength="8"
      placeholder="XXXX"
      bind:value={typedGroup}
      aria-describedby={verifyError ? 'recovery-verify-error' : undefined}
    />
  </div>

  {#if verifyError}
    <p class="error" id="recovery-verify-error" role="alert">{verifyError}</p>
  {/if}

  <div class="done">
    <Button disabled={!ready} onclick={conclude}>{busy ? 'Entrando…' : doneLabel}</Button>
  </div>
</div>

<style>
  .kit {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    text-align: left;
  }

  .kit-intro {
    margin: 0;
    color: var(--tina-text-muted);
    line-height: 1.6;
  }

  .key {
    margin: 0;
    padding: 1rem;
    border: 1px dashed var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-tint);
    font-family: var(--tina-font-mono);
    font-size: 0.98rem;
    font-weight: 700;
    letter-spacing: 0.03em;
    color: var(--tina-pink-deep);
    text-align: center;
    word-break: break-all;
    user-select: all;
  }

  .group {
    white-space: nowrap;
  }

  .dash {
    color: var(--tina-text-soft);
    margin: 0 0.15rem;
  }

  .actions {
    display: flex;
    gap: 0.6rem;
    flex-wrap: wrap;
  }

  .saved {
    display: flex;
    gap: 0.6rem;
    align-items: flex-start;
    color: var(--tina-text);
    line-height: 1.5;
    cursor: pointer;
  }

  .saved input {
    margin-top: 0.25rem;
    accent-color: var(--tina-pink-strong);
    width: 1.05rem;
    height: 1.05rem;
    flex: none;
  }

  .verify {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
  }

  .verify label {
    font-weight: 600;
    color: var(--tina-text);
    font-size: 0.92rem;
  }

  .verify input {
    padding: 0.8rem 0.9rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    color: var(--tina-text);
    font-family: var(--tina-font-mono);
    font-size: 1rem;
    letter-spacing: 0.2em;
    text-transform: uppercase;
  }

  .verify input:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .error {
    margin: 0;
    color: var(--tina-pink-deep);
    font-weight: 600;
  }

  .done {
    display: flex;
  }

  .done :global(button) {
    width: 100%;
    text-align: center;
    justify-content: center;
    padding: 0.85rem 1.1rem;
    font-size: 1rem;
  }
</style>
