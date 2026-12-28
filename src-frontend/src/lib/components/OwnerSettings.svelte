<script lang="ts">
  // Ajustes dentro do app desbloqueado: chave da NVIDIA, trocar senha,
  // gerar chave de recuperação nova e bloquear a sessão.
  import { invoke } from '@tauri-apps/api/core';
  import Button from './Button.svelte';
  import Card from './Card.svelte';
  import NvidiaKeySettings from './NvidiaKeySettings.svelte';
  import PasswordField from './PasswordField.svelte';
  import RecoveryKeyCard from './RecoveryKeyCard.svelte';
  import {
    parseOwnerAuthError,
    passwordReady,
    passwordRequirements,
    type OwnerStatus
  } from '$lib/owner-gate';

  let {
    status,
    refreshStatus,
    onLock,
    onNvidiaKeyChanged
  }: {
    status: OwnerStatus;
    refreshStatus: () => Promise<void>;
    onLock: () => Promise<void>;
    onNvidiaKeyChanged?: (configured: boolean) => void;
  } = $props();

  let busy = $state(false);
  let error = $state('');
  let notice = $state('');

  let currentPassword = $state('');
  let newPassword = $state('');
  let confirmPassword = $state('');

  let kitPassword = $state('');
  let newRecoveryKey = $state('');

  const requirements = $derived(passwordRequirements(newPassword, confirmPassword));

  async function submitChange(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !passwordReady(newPassword, confirmPassword)) return;
    busy = true;
    error = '';
    notice = '';
    try {
      await invoke('change_owner_password', { currentPassword, newPassword });
      currentPassword = '';
      newPassword = '';
      confirmPassword = '';
      notice = 'Senha trocada. Da próxima vez que entrar, use a senha nova.';
      await refreshStatus();
    } catch (cause) {
      error = parseOwnerAuthError(cause).message;
    } finally {
      busy = false;
    }
  }

  async function submitRegenerate(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !kitPassword) return;
    busy = true;
    error = '';
    notice = '';
    try {
      newRecoveryKey = await invoke<string>('regenerate_owner_recovery_key', {
        currentPassword: kitPassword
      });
      kitPassword = '';
      await refreshStatus();
    } catch (cause) {
      error = parseOwnerAuthError(cause).message;
    } finally {
      busy = false;
    }
  }
</script>

<section class="settings" aria-label="Ajustes">
  <NvidiaKeySettings onChanged={onNvidiaKeyChanged} />

  <Card title="Sua conta">
    <p class="detail">
      Você está dentro como <strong>{status.displayName ?? 'proprietário'}</strong>. A senha é a
      trava da Tina neste computador e a chave de recuperação é o seu plano B se esquecer a
      senha.
    </p>
    <div class="lock-row">
      <Button onclick={() => void onLock()}>Bloquear a Tina agora</Button>
    </div>
  </Card>

  <Card title="Trocar senha">
    <form onsubmit={submitChange}>
      <PasswordField
        id="settings-current-password"
        label="Senha atual"
        bind:value={currentPassword}
        autocomplete="current-password"
        disabled={busy}
      />
      <PasswordField
        id="settings-new-password"
        label="Senha nova"
        bind:value={newPassword}
        autocomplete="new-password"
        disabled={busy}
      />
      <PasswordField
        id="settings-confirm-password"
        label="Repita a senha nova"
        bind:value={confirmPassword}
        autocomplete="new-password"
        disabled={busy}
      />
      <ul class="requirements" aria-live="polite">
        {#each requirements.filter((r) => r.required) as requirement (requirement.label)}
          <li class:met={requirement.met}>
            <span aria-hidden="true">{requirement.met ? '✓' : '○'}</span>
            {requirement.label}
          </li>
        {/each}
      </ul>
      <button
        class="primary"
        type="submit"
        disabled={busy || !currentPassword || !passwordReady(newPassword, confirmPassword)}
      >
        {busy ? 'Trocando…' : 'Trocar senha'}
      </button>
    </form>
  </Card>

  <Card title="Chave de recuperação">
    {#if newRecoveryKey}
      <RecoveryKeyCard
        recoveryKey={newRecoveryKey}
        displayName={status.displayName}
        doneLabel="Guardei a chave nova"
        onDone={() => {
          newRecoveryKey = '';
          notice = 'Chave nova guardada. A anterior não vale mais.';
        }}
      />
    {:else}
      <p class="detail">
        {#if status.recoveryConfigured}
          Você já tem uma chave de recuperação. Gerar uma nova aposenta a anterior na hora, útil
          se você perdeu o papel ou desconfia que alguém viu.
        {:else}
          Sua conta foi criada antes do kit e ainda não tem chave de recuperação. Gere a sua
          agora para não depender só da memória.
        {/if}
      </p>
      <form onsubmit={submitRegenerate}>
        <PasswordField
          id="settings-kit-password"
          label="Sua senha atual"
          bind:value={kitPassword}
          autocomplete="current-password"
          disabled={busy}
        />
        <button class="primary" type="submit" disabled={busy || !kitPassword}>
          {busy
            ? 'Gerando…'
            : status.recoveryConfigured
              ? 'Gerar chave nova'
              : 'Gerar minha chave de recuperação'}
        </button>
      </form>
    {/if}
  </Card>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}
</section>

<style>
  .settings {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    max-width: 52rem;
  }

  .detail {
    margin: 0;
    color: var(--tina-text-muted);
    line-height: 1.6;
  }

  .lock-row {
    display: flex;
  }

  form {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    max-width: 26rem;
  }

  .requirements {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    color: var(--tina-text-muted);
    font-size: 0.9rem;
  }

  .requirements li.met {
    color: var(--tina-pink-deep);
    font-weight: 600;
  }

  .primary {
    align-self: flex-start;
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

  .primary:disabled {
    opacity: 0.55;
    cursor: not-allowed;
    box-shadow: none;
  }

  .primary:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .error {
    margin: 0;
    color: var(--tina-pink-deep);
    font-weight: 600;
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
