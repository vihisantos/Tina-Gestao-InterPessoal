<script lang="ts">
  // Campo de senha do portão e dos ajustes: mostrar/ocultar acessível,
  // aviso de Caps Lock e foco automático opcional.
  let {
    id,
    label,
    value = $bindable(''),
    autocomplete = 'current-password',
    disabled = false,
    autofocus = false,
    // O limite da senha é 256 caracteres (code points) no backend, mas o
    // maxlength do HTML conta unidades UTF-16: 512 garante que uma senha
    // válida de 256 caracteres, mesmo só com emoji, caiba no campo. Quem
    // barra o excesso é a regra de requisitos, contada por code points.
    maxlength = 512
  }: {
    id: string;
    label: string;
    value?: string;
    autocomplete?: 'current-password' | 'new-password' | 'off';
    disabled?: boolean;
    autofocus?: boolean;
    maxlength?: number;
  } = $props();

  let visible = $state(false);
  let capsLock = $state(false);
  let input = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (autofocus && input) input.focus();
  });

  function trackCaps(event: KeyboardEvent) {
    capsLock = event.getModifierState?.('CapsLock') ?? false;
  }
</script>

<div class="field">
  <label for={id}>{label}</label>
  <div class="control">
    <input
      bind:this={input}
      {id}
      type={visible ? 'text' : 'password'}
      {autocomplete}
      {disabled}
      {maxlength}
      required
      bind:value
      onkeydown={trackCaps}
      onkeyup={trackCaps}
      onblur={() => (capsLock = false)}
    />
    <button
      type="button"
      class="toggle"
      aria-pressed={visible}
      aria-label={visible ? 'Ocultar senha' : 'Mostrar senha'}
      onclick={() => {
        visible = !visible;
        input?.focus();
      }}
    >
      {visible ? 'Ocultar' : 'Mostrar'}
    </button>
  </div>
  {#if capsLock}
    <p class="caps" role="status">Caps Lock está ligado. Confira as maiúsculas.</p>
  {/if}
</div>

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    text-align: left;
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

  .toggle:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: -2px;
  }

  .caps {
    margin: 0;
    color: var(--tina-pink-deep);
    font-size: 0.85rem;
    font-weight: 600;
  }
</style>
