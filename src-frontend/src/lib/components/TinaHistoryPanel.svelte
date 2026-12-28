<script lang="ts">
  import {
    formatSessionDate,
    timeUntilArchive,
    type TinaSession
  } from '$lib/session-24h';

  let {
    open,
    active,
    archived,
    busy = false,
    activeSelected = true,
    onClose,
    onOpenActive,
    onOpenArchived,
    onContinue
  }: {
    open: boolean;
    active: TinaSession | null;
    archived: TinaSession[];
    busy?: boolean;
    /** A tela já está na sessão ativa; sem isso, oferece voltar para ela. */
    activeSelected?: boolean;
    onClose: () => void;
    onOpenActive?: () => void;
    onOpenArchived: (session: TinaSession) => void;
    onContinue: (session: TinaSession) => void;
  } = $props();

  function keydown(event: KeyboardEvent) {
    if (open && event.key === 'Escape') onClose();
  }
</script>

<svelte:window onkeydown={keydown} />

{#if open}
  <button class="scrim" type="button" aria-label="Fechar histórico da Tina" onclick={onClose}></button>
  <div class="panel" role="dialog" aria-modal="true" aria-label="Histórico da Tina">
    <header>
      <div>
        <h2>Histórico da Tina</h2>
        <p>Só as suas sessões com ela. Cada sessão dura 24h e arquiva sozinha.</p>
      </div>
      <button class="close" type="button" aria-label="Fechar" onclick={onClose}>
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18" /></svg>
      </button>
    </header>

    {#if active}
      <article class="session current">
        <div class="session-head">
          <strong>Sessão de agora</strong>
          <span class="badge">{timeUntilArchive(active.expires_at)}</span>
        </div>
        <p class="title">{active.title}</p>
        {#if active.preview}<p class="preview">{active.preview}</p>{/if}
        <p class="meta">
          Começou em {formatSessionDate(active.created_at)} · {active.message_count}
          {active.message_count === 1 ? 'mensagem' : 'mensagens'}
        </p>
        {#if !activeSelected && onOpenActive}
          <div class="actions">
            <button type="button" class="primary" disabled={busy} onclick={onOpenActive}>
              Voltar para esta sessão
            </button>
          </div>
        {/if}
      </article>
    {:else}
      <p class="empty">Nenhuma sessão ativa agora. A próxima começa quando você falar com a Tina, ou quando ela tiver algo real para te mostrar.</p>
    {/if}

    <h3>Arquivadas</h3>
    {#if archived.length === 0}
      <p class="empty">Nenhuma sessão arquivada ainda.</p>
    {:else}
      <div class="list">
        {#each archived as session (session.id)}
          <article class="session">
            <p class="title">{session.title}</p>
            {#if session.preview}<p class="preview">{session.preview}</p>{/if}
            <p class="meta">
              {formatSessionDate(session.created_at)} · {session.message_count}
              {session.message_count === 1 ? 'mensagem' : 'mensagens'}
              {#if session.continued_from_session_id}· continuação de sessão anterior{/if}
            </p>
            <div class="actions">
              <button type="button" disabled={busy} onclick={() => onOpenArchived(session)}>Ler</button>
              <button type="button" class="primary" disabled={busy} onclick={() => onContinue(session)}>
                Continuar numa sessão nova
              </button>
            </div>
          </article>
        {/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  .scrim {
    position: fixed; inset: 0; z-index: 40; border: 0; padding: 0;
    background: color-mix(in srgb, var(--tina-pink-soft) 18%, transparent);
    backdrop-filter: blur(2px); cursor: pointer;
  }
  .panel {
    position: fixed; z-index: 41; top: 4.2rem; right: 1rem;
    width: min(26rem, calc(100vw - 2rem));
    max-height: calc(100dvh - 5.5rem); overflow: auto;
    padding: 1.1rem; border-radius: 1.4rem;
    border: 1px solid var(--tina-border-strong);
    background: color-mix(in srgb, var(--tina-surface) 72%, transparent);
    backdrop-filter: blur(18px) saturate(1.4);
    box-shadow: var(--tina-shadow-card-hover);
    color: var(--tina-text);
  }
  header { display: flex; justify-content: space-between; gap: 1rem; align-items: flex-start; }
  h2 { margin: 0; font-size: 1.05rem; color: var(--tina-title); }
  header p { margin: .25rem 0 0; color: var(--tina-text-muted); font-size: .82rem; line-height: 1.4; }
  h3 { margin: 1.1rem 0 .5rem; font-size: .72rem; letter-spacing: .08em; text-transform: uppercase; color: var(--tina-text-muted); }
  .close {
    flex: none; width: 2rem; height: 2rem; display: grid; place-items: center;
    border: 1px solid var(--tina-border); border-radius: 50%;
    background: var(--tina-surface); color: var(--tina-text-muted); cursor: pointer;
  }
  .session {
    margin-top: .8rem; padding: .85rem .95rem;
    border: 1px solid var(--tina-border); border-radius: var(--tina-radius-lg);
    background: color-mix(in srgb, var(--tina-surface) 82%, transparent);
  }
  .session.current { border-color: var(--tina-pink); background: var(--tina-surface-tint); }
  .session-head { display: flex; justify-content: space-between; gap: .6rem; align-items: center; }
  .badge {
    flex: none; padding: .18rem .55rem; border-radius: var(--tina-radius-pill);
    background: var(--tina-surface-pink); color: var(--tina-pink-deep);
    font-size: .72rem; font-weight: 700;
  }
  .title { margin: .35rem 0 0; font-weight: 700; color: var(--tina-title); overflow-wrap: anywhere; }
  .preview {
    margin: .3rem 0 0; color: var(--tina-text-muted); font-size: .84rem; line-height: 1.45;
    display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden;
  }
  .meta { margin: .45rem 0 0; color: var(--tina-text-soft); font-size: .76rem; }
  .empty { color: var(--tina-text-muted); font-size: .86rem; line-height: 1.5; }
  .actions { display: flex; flex-wrap: wrap; gap: .45rem; margin-top: .65rem; }
  .actions button {
    padding: .42rem .75rem; border-radius: var(--tina-radius-pill);
    border: 1px solid var(--tina-border-strong); background: var(--tina-surface);
    color: var(--tina-pink-deep); font: inherit; font-size: .8rem; font-weight: 650; cursor: pointer;
  }
  .actions button.primary { background: var(--tina-gradient-button); border-color: transparent; color: var(--tina-text-on-pink); }
  .actions button:disabled { opacity: .55; cursor: default; }
  button:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  @media (max-width: 760px) {
    .panel { top: auto; bottom: .8rem; right: .8rem; left: .8rem; width: auto; max-height: 78dvh; }
  }
</style>
