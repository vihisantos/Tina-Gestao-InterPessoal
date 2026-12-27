<script lang="ts">
  // Tela de portão da Tina: entrada limpa quando bloqueado ou sem conta.
  // Card central, mascote flutuando, um campo de senha, recuperação com
  // kit e reset honesto sem chave. Nada de diagnóstico aqui dentro.
  import { invoke } from '@tauri-apps/api/core';
  import PasswordField from './PasswordField.svelte';
  import RecoveryKeyCard from './RecoveryKeyCard.svelte';
  import {
    attemptsRemainingNotice,
    formatCountdown,
    gateStatusView,
    parseOwnerAuthError,
    passwordReady,
    passwordRequirements,
    passwordStrength,
    resolveGateModeSync,
    secondsUntil,
    type GateMode,
    type OwnerAuthError,
    type OwnerStatus
  } from '$lib/owner-gate';

  let {
    status,
    refreshStatus,
    onAuthenticated,
    entryNotice = null,
    preview
  }: {
    status: OwnerStatus | null;
    refreshStatus: () => Promise<void>;
    onAuthenticated: () => Promise<void>;
    /** Aviso vindo de fora (sessão expirada, por exemplo). */
    entryNotice?: string | null;
    /** Estado forçado só para screenshot em desenvolvimento (vite dev). */
    preview?: { mode: string; recoveryKey?: string };
  } = $props();

  type Mode = GateMode;
  let mode = $state<Mode>(
    preview?.mode === 'setup' || preview?.mode === 'kit'
      ? 'setup'
      : preview?.mode === 'recover'
        ? 'recover'
        : preview?.mode === 'reset'
          ? 'reset'
          : status && !status.configured
            ? 'setup'
            : 'login'
  );
  let setupStep = $state(preview?.mode === 'kit' ? 3 : 1);
  let busy = $state(false);
  let error = $state<OwnerAuthError | null>(null);
  let notice = $state('');

  let password = $state('');
  let name = $state(preview?.mode === 'kit' ? 'Vitor' : '');
  let newPassword = $state('');
  let confirmPassword = $state('');
  let recoveryKeyInput = $state('');
  let recoveryKeyShown = $state(preview?.recoveryKey ?? '');
  let resetConfirmation = $state('');
  let backupPath = $state('');

  let nowMs = $state(Date.now());
  $effect(() => {
    const interval = window.setInterval(() => (nowMs = Date.now()), 500);
    return () => window.clearInterval(interval);
  });

  const lockedSeconds = $derived(
    secondsUntil(error?.lockedUntil ?? status?.lockedUntil ?? null, nowMs)
  );
  const recoveryLockedSeconds = $derived(
    secondsUntil(
      mode === 'recover' ? (error?.lockedUntil ?? status?.recoveryLockedUntil ?? null) : null,
      nowMs
    )
  );
  // Tentativas restantes vêm do erro que o backend devolveu, sem presumir
  // o limite configurado (não é sempre 5).
  const attemptsNotice = $derived(
    error ? attemptsRemainingNotice(error.attemptsRemaining) : null
  );
  const statusView = $derived(gateStatusView(status, entryNotice));
  let retryingStatus = $state(false);

  async function retryStatus() {
    if (retryingStatus) return;
    retryingStatus = true;
    try {
      await refreshStatus();
    } finally {
      retryingStatus = false;
    }
  }
  const requirements = $derived(passwordRequirements(newPassword, confirmPassword));
  const strength = $derived(passwordStrength(newPassword));
  const greeting = $derived(
    status?.displayName?.trim() ? `Olá, ${status.displayName.trim()}` : 'Olá, eu sou a Tina'
  );

  let wasLocked = false;
  $effect(() => {
    if (lockedSeconds > 0) wasLocked = true;
    if (wasLocked && lockedSeconds === 0 && !preview) {
      wasLocked = false;
      error = null;
      void refreshStatus();
    }
  });

  function go(next: Mode) {
    mode = next;
    error = null;
    notice = '';
    password = '';
  }

  // O status chega depois da montagem (começa null), então o modo inicial
  // pode nascer errado. Sincroniza quando ele chega ou muda, sem atropelar
  // fluxo já iniciado (esqueci/recuperar/reset/kit, cadastro em andamento
  // ou operação em curso); a regra pura vive em owner-gate.ts.
  $effect(() => {
    const next = resolveGateModeSync(mode, status?.configured ?? null, {
      preview: Boolean(preview),
      busy,
      setupInProgress: setupStep > 1 || recoveryKeyShown !== ''
    });
    if (!next) return;
    if (next === 'setup') {
      setupStep = 1;
      newPassword = '';
      confirmPassword = '';
      recoveryKeyShown = '';
    }
    go(next);
  });

  async function submitLogin(event: SubmitEvent) {
    event.preventDefault();
    if (busy || lockedSeconds > 0) return;
    busy = true;
    error = null;
    try {
      await invoke('sign_in_owner', { password });
      password = '';
      await onAuthenticated();
    } catch (cause) {
      error = parseOwnerAuthError(cause);
      password = '';
      await refreshStatus();
    } finally {
      busy = false;
    }
  }

  function submitName(event: SubmitEvent) {
    event.preventDefault();
    if (name.trim().length < 2) {
      error = {
        code: 'validation',
        message: 'Me conta seu nome para eu te chamar do jeito certo.',
        attemptsRemaining: null,
        lockedUntil: null
      };
      return;
    }
    error = null;
    setupStep = 2;
  }

  async function submitSetupPassword(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !passwordReady(newPassword, confirmPassword)) return;
    busy = true;
    error = null;
    try {
      recoveryKeyShown = await invoke<string>('create_owner_account', {
        displayName: name.trim(),
        password: newPassword
      });
      setupStep = 3;
      await refreshStatus();
    } catch (cause) {
      error = parseOwnerAuthError(cause);
    } finally {
      busy = false;
    }
  }

  async function finishSetupKit() {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await invoke('sign_in_owner', { password: newPassword });
      newPassword = '';
      confirmPassword = '';
      recoveryKeyShown = '';
      await onAuthenticated();
    } catch (cause) {
      error = parseOwnerAuthError(cause);
      go('login');
      notice = 'Sua conta foi criada. Entre com a senha que você acabou de definir.';
    } finally {
      busy = false;
    }
  }

  async function submitRecover(event: SubmitEvent) {
    event.preventDefault();
    if (busy || recoveryLockedSeconds > 0 || !passwordReady(newPassword, confirmPassword)) return;
    busy = true;
    error = null;
    try {
      recoveryKeyShown = await invoke<string>('recover_owner_access', {
        recoveryKey: recoveryKeyInput,
        newPassword
      });
      recoveryKeyInput = '';
      newPassword = '';
      confirmPassword = '';
      mode = 'kit';
      await refreshStatus();
    } catch (cause) {
      error = parseOwnerAuthError(cause);
      await refreshStatus();
    } finally {
      busy = false;
    }
  }

  function finishRecoveredKit() {
    recoveryKeyShown = '';
    go('login');
    notice = 'Pronto, senha nova definida. Entre com ela para continuar.';
  }

  async function submitReset(event: SubmitEvent) {
    event.preventDefault();
    if (busy || resetConfirmation.trim().toUpperCase() !== 'REDEFINIR') return;
    busy = true;
    error = null;
    try {
      const outcome = await invoke<{ backupPath: string }>('reset_owner_access', {
        confirmation: resetConfirmation
      });
      backupPath = outcome.backupPath;
      resetConfirmation = '';
      mode = 'reset-done';
      await refreshStatus();
    } catch (cause) {
      error = parseOwnerAuthError(cause);
    } finally {
      busy = false;
    }
  }

  async function startFreshSetup() {
    setupStep = 1;
    name = '';
    newPassword = '';
    confirmPassword = '';
    go('setup');
    await refreshStatus();
  }
</script>

<main class="gate">
  <section class="card" aria-label="Entrada da Tina">
    <img class="mascot" src="/tina.png" alt="" aria-hidden="true" />

    {#if status === null && !preview && statusView === 'status-error'}
      <h1>Não consegui abrir sua casa</h1>
      <p class="subtitle">
        Não deu para ler o estado da sua conta neste computador. Seus dados continuam aqui,
        nada foi apagado. Tente de novo; se continuar assim, feche e abra a Tina outra vez.
      </p>
      <p class="error" role="alert">{entryNotice}</p>
      <button
        class="primary retry"
        type="button"
        disabled={retryingStatus}
        onclick={() => void retryStatus()}
      >
        {retryingStatus ? 'Tentando…' : 'Tentar de novo'}
      </button>
    {:else if status === null && !preview}
      <h1>Acordando a Tina…</h1>
      <p class="subtitle">Um instante, estou abrindo sua casa.</p>
    {:else if mode === 'login'}
      <h1>{greeting}</h1>
      <p class="subtitle">Que bom te ver. Digite sua senha para entrar.</p>

      <form onsubmit={submitLogin}>
        <PasswordField
          id="gate-password"
          label="Sua senha"
          bind:value={password}
          autocomplete="current-password"
          autofocus
          disabled={busy || lockedSeconds > 0}
        />

        <div aria-live="polite">
          {#if lockedSeconds > 0}
            <p class="error" role="alert">
              Muitas tentativas seguidas. Você pode tentar de novo em
              <strong>{formatCountdown(lockedSeconds)}</strong>.
            </p>
          {:else if error}
            <p class="error" role="alert">
              {error.message}
              {#if attemptsNotice}{attemptsNotice}{/if}
            </p>
          {/if}
          {#if notice || entryNotice}<p class="notice">{notice || entryNotice}</p>{/if}
        </div>

        <button class="primary" type="submit" disabled={busy || lockedSeconds > 0 || !password}>
          {busy ? 'Entrando…' : 'Entrar'}
        </button>
      </form>

      <button type="button" class="link" onclick={() => go('forgot')}>
        Esqueci minha senha
      </button>
    {:else if mode === 'setup'}
      {#if setupStep === 1}
        <h1>Oi, eu sou a Tina</h1>
        <p class="subtitle">
          Vou morar neste computador e cuidar da sua operação com você. Primeiro, como posso te
          chamar?
        </p>
        <form onsubmit={submitName}>
          <div class="field">
            <label for="gate-name">Seu nome</label>
            <input
              id="gate-name"
              autocomplete="name"
              minlength="2"
              maxlength="80"
              required
              autofocus
              bind:value={name}
            />
          </div>
          {#if error}<p class="error" role="alert">{error.message}</p>{/if}
          <button class="primary" type="submit" disabled={name.trim().length < 2}>Continuar</button>
        </form>
        <p class="steps" aria-label="Etapa 1 de 3">Etapa 1 de 3</p>
      {:else if setupStep === 2}
        <h1>Prazer, {name.trim()}</h1>
        <p class="subtitle">
          Crie uma senha só sua. É ela que abre a Tina neste computador, então escolha uma frase
          que você lembre e ninguém adivinhe.
        </p>
        <form onsubmit={submitSetupPassword}>
          <PasswordField
            id="gate-new-password"
            label="Crie sua senha"
            bind:value={newPassword}
            autocomplete="new-password"
            autofocus
            disabled={busy}
          />
          <PasswordField
            id="gate-confirm-password"
            label="Repita a senha"
            bind:value={confirmPassword}
            autocomplete="new-password"
            disabled={busy}
          />
          <ul class="requirements" aria-live="polite">
            {#each requirements as requirement (requirement.label)}
              <li class:met={requirement.met}>
                <span aria-hidden="true">{requirement.met ? '✓' : '○'}</span>
                {requirement.label}{requirement.required ? '' : ' (recomendado)'}
              </li>
            {/each}
          </ul>
          <div class="strength" aria-label={`Força da senha: ${strength.label}`}>
            <div class="strength-bar">
              {#each [1, 2, 3, 4] as step (step)}
                <span class:filled={strength.score >= step}></span>
              {/each}
            </div>
            <span>Força: {strength.label}</span>
          </div>
          {#if error}<p class="error" role="alert">{error.message}</p>{/if}
          <button
            class="primary"
            type="submit"
            disabled={busy || !passwordReady(newPassword, confirmPassword)}
          >
            {busy ? 'Criando sua conta…' : 'Criar minha conta'}
          </button>
        </form>
        <button type="button" class="link" onclick={() => (setupStep = 1)}>Voltar</button>
        <p class="steps" aria-label="Etapa 2 de 3">Etapa 2 de 3</p>
      {:else}
        <h1>Quase lá, {name.trim()}</h1>
        <p class="subtitle">Falta só guardar sua chave de recuperação.</p>
        <RecoveryKeyCard
          recoveryKey={recoveryKeyShown}
          displayName={name.trim()}
          doneLabel="Guardei, entrar na Tina"
          {busy}
          onDone={() => void finishSetupKit()}
        />
        {#if error}<p class="error" role="alert">{error.message}</p>{/if}
        <p class="steps" aria-label="Etapa 3 de 3">Etapa 3 de 3</p>
      {/if}
    {:else if mode === 'forgot'}
      <h1>Sem problema</h1>
      <p class="subtitle">Acontece. Como você quer voltar para dentro?</p>
      <div class="choices">
        <button type="button" class="choice" onclick={() => go('recover')}>
          <strong>Tenho minha chave de recuperação</strong>
          <span>Defino uma senha nova com a chave que guardei.</span>
        </button>
        <button type="button" class="choice" onclick={() => go('reset')}>
          <strong>Não tenho a chave</strong>
          <span>Entenda o que dá para fazer sem senha e sem chave.</span>
        </button>
      </div>
      <button type="button" class="link" onclick={() => go('login')}>Voltar para a entrada</button>
    {:else if mode === 'recover'}
      <h1>Vamos te colocar de volta</h1>
      <p class="subtitle">
        Digite sua chave de recuperação e escolha uma senha nova. Depois disso, gero uma chave
        nova para você guardar.
      </p>
      {#if status && !status.recoveryConfigured}
        <p class="notice">
          Esta conta foi criada antes do kit de recuperação e ainda não tem chave. Sem a senha, o
          caminho é redefinir o acesso.
        </p>
        <button type="button" class="link" onclick={() => go('reset')}>
          Ver como redefinir o acesso
        </button>
      {:else}
        <form onsubmit={submitRecover}>
          <div class="field">
            <label for="gate-recovery-key">Chave de recuperação</label>
            <input
              id="gate-recovery-key"
              class="mono"
              autocomplete="off"
              autocapitalize="characters"
              spellcheck="false"
              placeholder="XXXX-XXXX-…-XXXX"
              required
              autofocus
              bind:value={recoveryKeyInput}
            />
            <p class="hint">São 8 grupos de 4 caracteres, separados por hífen.</p>
          </div>
          <PasswordField
            id="gate-recover-password"
            label="Senha nova"
            bind:value={newPassword}
            autocomplete="new-password"
            disabled={busy}
          />
          <PasswordField
            id="gate-recover-confirm"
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
          <div aria-live="polite">
            {#if recoveryLockedSeconds > 0}
              <p class="error" role="alert">
                Muitas tentativas com a chave. Você pode tentar de novo em
                <strong>{formatCountdown(recoveryLockedSeconds)}</strong>.
              </p>
            {:else if error}
              <p class="error" role="alert">
                {error.message}
                {#if attemptsNotice}{attemptsNotice}{/if}
              </p>
            {/if}
          </div>
          <button
            class="primary"
            type="submit"
            disabled={busy ||
              recoveryLockedSeconds > 0 ||
              !recoveryKeyInput.trim() ||
              !passwordReady(newPassword, confirmPassword)}
          >
            {busy ? 'Conferindo…' : 'Definir senha nova'}
          </button>
        </form>
      {/if}
      <button type="button" class="link" onclick={() => go('forgot')}>Voltar</button>
    {:else if mode === 'kit'}
      <h1>Senha nova definida</h1>
      <p class="subtitle">Sua chave antiga não vale mais. Guarde a nova:</p>
      <RecoveryKeyCard
        recoveryKey={recoveryKeyShown}
        displayName={status?.displayName ?? null}
        doneLabel="Guardei, voltar para a entrada"
        onDone={finishRecoveredKit}
      />
    {:else if mode === 'reset'}
      <h1>Sem senha e sem chave</h1>
      <div class="honest">
        <p>
          Vou ser direta com você: sem a senha e sem a chave de recuperação, não existe um botão
          mágico que confirme que é você.
        </p>
        <p>
          O que dá para fazer é <strong>redefinir o acesso</strong>: apago só a conta, a senha e a
          chave, e você cria uma conta nova. Antes de apagar qualquer coisa, faço um
          <strong>backup automático</strong> dos seus dados e confiro se ele ficou íntegro.
        </p>
        <p>
          Hoje os dados da Tina neste computador <strong>não são cifrados</strong>, a senha é a
          trava do aplicativo. Por isso seus dados continuam aqui depois da redefinição. No
          futuro, quando os dados forem cifrados de verdade, redefinir sem a chave vai significar
          perder o que estiver cifrado. Guarde a chave nova com carinho.
        </p>
      </div>
      <form onsubmit={submitReset}>
        <div class="field">
          <label for="gate-reset-confirm">Digite REDEFINIR para confirmar</label>
          <input
            id="gate-reset-confirm"
            autocomplete="off"
            autocapitalize="characters"
            spellcheck="false"
            placeholder="REDEFINIR"
            required
            bind:value={resetConfirmation}
          />
        </div>
        {#if error}<p class="error" role="alert">{error.message}</p>{/if}
        <button
          class="primary danger"
          type="submit"
          disabled={busy || resetConfirmation.trim().toUpperCase() !== 'REDEFINIR'}
        >
          {busy ? 'Fazendo backup e redefinindo…' : 'Fazer backup e redefinir meu acesso'}
        </button>
      </form>
      <button type="button" class="link" onclick={() => go('forgot')}>Voltar</button>
    {:else if mode === 'reset-done'}
      <h1>Acesso redefinido</h1>
      <p class="subtitle">
        Seus dados continuam aqui e o backup de segurança ficou guardado neste computador:
      </p>
      <p class="backup-path">{backupPath}</p>
      <p class="notice">
        Esse backup é uma cópia completa dos seus dados e da conta antiga, então trate o arquivo
        como sensível: não compartilhe e guarde em lugar seguro. Depois de criar a conta nova e
        conferir que está tudo no lugar, apague o backup para ele não ficar esquecido no
        computador. Apagar o backup não afeta seus dados atuais.
      </p>
      <p class="subtitle">
        Agora crie sua conta de novo, com uma senha nova e uma chave de recuperação nova para
        guardar bem guardada.
      </p>
      <button class="primary" type="button" onclick={() => void startFreshSetup()}>
        Criar minha conta
      </button>
    {/if}
  </section>
</main>

<style>
  .gate {
    min-height: 100vh;
    display: grid;
    place-items: center;
    padding: 2rem 1rem;
    box-sizing: border-box;
  }

  .card {
    width: min(30rem, 100%);
    background: var(--tina-surface);
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg);
    box-shadow: var(--tina-shadow-card-hover);
    padding: 2.2rem 2rem 1.8rem;
    text-align: center;
    box-sizing: border-box;
  }

  .mascot {
    width: 7.5rem;
    height: auto;
    display: block;
    margin: 0 auto 0.6rem;
    filter: drop-shadow(0 14px 18px var(--tina-border-strong));
    animation: tina-float 6s ease-in-out infinite;
  }

  @keyframes tina-float {
    0%,
    100% {
      transform: translateY(0);
    }
    50% {
      transform: translateY(-7px);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .mascot {
      animation: none;
    }
  }

  h1 {
    margin: 0 0 0.4rem;
    font-size: 1.7rem;
    line-height: 1.2;
    color: var(--tina-title);
  }

  .subtitle {
    margin: 0 0 1.4rem;
    color: var(--tina-text-muted);
    line-height: 1.6;
  }

  form {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    text-align: left;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
  }

  .field label {
    font-weight: 600;
    color: var(--tina-text);
    font-size: 0.92rem;
  }

  .field input {
    padding: 0.8rem 0.9rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    color: var(--tina-text);
    font: inherit;
  }

  .field input:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .field input.mono {
    font-family: var(--tina-font-mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    font-size: 0.92rem;
  }

  .primary {
    width: 100%;
    padding: 0.85rem 1.1rem;
    border: 1px solid transparent;
    border-radius: var(--tina-radius-pill);
    background: var(--tina-gradient-button);
    color: var(--tina-text-on-pink);
    font: inherit;
    font-size: 1rem;
    font-weight: 700;
    cursor: pointer;
    box-shadow: var(--tina-shadow-button);
  }

  .primary:hover:not(:disabled) {
    filter: brightness(1.05);
  }

  .primary:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .primary:disabled {
    opacity: 0.55;
    cursor: not-allowed;
    box-shadow: none;
  }

  .primary.danger {
    background: var(--tina-pink-deep);
  }

  .primary.retry {
    margin-top: 1.2rem;
  }

  .field .hint {
    margin: 0;
    color: var(--tina-text-muted);
    font-size: 0.85rem;
    line-height: 1.5;
  }

  .link {
    margin-top: 1.1rem;
    border: 0;
    background: transparent;
    color: var(--tina-pink-deep);
    font: inherit;
    font-weight: 700;
    cursor: pointer;
    padding: 0.3rem 0.6rem;
  }

  .link:hover {
    text-decoration: underline;
  }

  .link:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
    border-radius: var(--tina-radius-sm);
  }

  .error {
    margin: 0;
    color: var(--tina-pink-deep);
    font-weight: 600;
    line-height: 1.55;
  }

  .notice {
    margin: 0 0 1rem;
    color: var(--tina-text);
    background: var(--tina-surface-pink);
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    padding: 0.8rem 1rem;
    line-height: 1.55;
    text-align: left;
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

  .strength {
    display: flex;
    align-items: center;
    gap: 0.7rem;
    color: var(--tina-text-muted);
    font-size: 0.88rem;
  }

  .strength-bar {
    display: flex;
    gap: 0.3rem;
    flex: 1;
  }

  .strength-bar span {
    height: 0.45rem;
    flex: 1;
    border-radius: var(--tina-radius-pill);
    background: var(--tina-surface-pink);
    border: 1px solid var(--tina-border);
  }

  .strength-bar span.filled {
    background: var(--tina-gradient-button);
    border-color: var(--tina-border-strong);
  }

  .steps {
    margin: 1.2rem 0 0;
    color: var(--tina-text-soft);
    font-size: 0.82rem;
    font-weight: 600;
    letter-spacing: 0.04em;
  }

  .choices {
    display: flex;
    flex-direction: column;
    gap: 0.8rem;
    text-align: left;
  }

  .choice {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    padding: 1rem 1.1rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-tint);
    color: var(--tina-text);
    font: inherit;
    cursor: pointer;
    text-align: left;
  }

  .choice span {
    color: var(--tina-text-muted);
    line-height: 1.5;
  }

  .choice:hover {
    background: var(--tina-surface-pink);
  }

  .choice:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .honest {
    text-align: left;
    color: var(--tina-text-muted);
    line-height: 1.65;
    margin-bottom: 1.2rem;
  }

  .honest p {
    margin: 0 0 0.8rem;
  }

  .backup-path {
    font-family: var(--tina-font-mono);
    font-size: 0.82rem;
    color: var(--tina-text-pink);
    background: var(--tina-surface-tint);
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    padding: 0.8rem 1rem;
    word-break: break-all;
    text-align: left;
  }

  @media (max-width: 640px) {
    .card {
      padding: 1.6rem 1.2rem 1.4rem;
    }
    .mascot {
      width: 5.5rem;
    }
  }
</style>
