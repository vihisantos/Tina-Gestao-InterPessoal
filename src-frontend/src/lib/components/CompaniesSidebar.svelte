<script lang="ts">
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import type { SidebarCompanyGroups, SidebarGroup } from '$lib/session-24h';

  let {
    companies,
    loading = false,
    error = '',
    activeDepartmentId = '',
    onOpenGroup,
    onOpenEmployee,
    onRetry
  }: {
    companies: SidebarCompanyGroups[];
    loading?: boolean;
    error?: string;
    activeDepartmentId?: string;
    onOpenGroup: (company: SidebarCompanyGroups, group: SidebarGroup) => void;
    onOpenEmployee: (employee: EmployeeDirectoryEntry) => void;
    onRetry: () => void;
  } = $props();

  function initial(name: string): string {
    return (name.trim().slice(0, 1) || '?').toUpperCase();
  }
</script>

<section class="companies" aria-label="Empresas e setores">
  <h2>Empresas</h2>
  {#if loading}
    <p class="note" role="status">Carregando empresas…</p>
  {:else if error}
    <p class="note error" role="alert">Não foi possível carregar as empresas.</p>
    <button class="retry" type="button" onclick={onRetry}>Tentar novamente</button>
  {:else if companies.length === 0}
    <p class="note">Nenhuma empresa ativa ainda. Peça para a Tina criar uma organização.</p>
  {:else}
    {#each companies as entry (entry.company.id)}
      <div class="company">
        <div class="company-head">
          <span class="company-avatar" aria-hidden="true">{initial(entry.company.name)}</span>
          <strong title={entry.company.name}>{entry.company.name}</strong>
          <span class="company-state"><span class="dot" aria-hidden="true"></span>{entry.stateLabel}</span>
        </div>
        {#if entry.groups.length === 0}
          <p class="note indent">Nenhum setor ativo nesta empresa.</p>
        {/if}
        {#each entry.groups as group (group.department.id)}
          <div class="group" class:active={activeDepartmentId === group.department.id}>
            <button
              class="group-main"
              type="button"
              aria-pressed={activeDepartmentId === group.department.id}
              onclick={() => onOpenGroup(entry, group)}
            >
              <span class="group-avatar" aria-hidden="true">
                {initial(group.department.name)}
                <span class="presence" class:working={group.workingCount > 0}></span>
              </span>
              <span class="group-text">
                <strong>{group.prettyName}</strong>
                <span>
                  <em>Setor {group.department.name}</em> · {group.stateLabel}
                </span>
              </span>
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>
            </button>
            {#if group.members.length > 0}
              <div class="members" aria-label="Membros do setor">
                {#each group.members as member (member.id)}
                  <button
                    class="member"
                    type="button"
                    title={`${member.name} · ${member.position}`}
                    onclick={() => onOpenEmployee(member)}
                  >
                    <span class="member-avatar" aria-hidden="true">{initial(member.name)}</span>
                    <span class="member-name">{member.name}</span>
                  </button>
                {/each}
              </div>
            {:else}
              <p class="note indent">Setor sem funcionários ainda.</p>
            {/if}
          </div>
        {/each}
      </div>
    {/each}
  {/if}
</section>

<style>
  .companies { display: flex; flex-direction: column; gap: .55rem; min-height: 0; }
  h2 {
    margin: .5rem .7rem 0; font-size: .7rem; font-weight: 700;
    letter-spacing: .09em; text-transform: uppercase; color: var(--tina-text-muted);
  }
  .note { margin: 0 .7rem; color: var(--tina-text-muted); font-size: .8rem; line-height: 1.45; }
  .note.indent { margin-left: 2.6rem; font-size: .76rem; }
  .note.error { color: var(--tina-pink-deep); }
  .retry {
    align-self: flex-start; margin-left: .7rem; padding: .35rem .7rem;
    border: 1px solid var(--tina-border-strong); border-radius: var(--tina-radius-pill);
    background: var(--tina-surface); color: var(--tina-pink-deep);
    font: inherit; font-size: .78rem; font-weight: 650; cursor: pointer;
  }
  .company { display: flex; flex-direction: column; gap: .35rem; }
  .company-head { display: flex; align-items: center; gap: .55rem; padding: .35rem .7rem 0; }
  .company-head strong {
    flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
    color: var(--tina-title); font-size: .92rem;
  }
  .company-avatar {
    flex: none; width: 1.55rem; height: 1.55rem; display: grid; place-items: center;
    border-radius: .5rem; background: var(--tina-gradient-button);
    color: var(--tina-text-on-pink); font-size: .78rem; font-weight: 800;
  }
  .company-state {
    flex: none; display: inline-flex; align-items: center; gap: .32rem;
    color: var(--tina-text-muted); font-size: .72rem;
  }
  .dot { width: .45rem; height: .45rem; border-radius: 50%; background: var(--tina-pink); }
  .group {
    border: 1px solid transparent; border-radius: var(--tina-radius-lg);
    padding: .15rem;
  }
  .group.active { border-color: var(--tina-border-strong); background: var(--tina-surface); }
  .group-main {
    display: flex; align-items: center; gap: .6rem; width: 100%;
    padding: .5rem .55rem; border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg); background: var(--tina-surface);
    color: var(--tina-text); font: inherit; text-align: left; cursor: pointer;
    box-shadow: var(--tina-shadow-card);
  }
  .group-main:hover { border-color: var(--tina-pink); }
  .group-avatar {
    position: relative; flex: none; width: 2rem; height: 2rem;
    display: grid; place-items: center; border-radius: 50%;
    background: var(--tina-gradient-button); color: var(--tina-text-on-pink);
    font-weight: 800; font-size: .85rem;
  }
  .presence {
    position: absolute; right: -1px; bottom: -1px; width: .62rem; height: .62rem;
    border-radius: 50%; border: 2px solid var(--tina-surface);
    background: var(--tina-pink-soft);
  }
  .presence.working { background: var(--tina-pink-deep); }
  .group-text { flex: 1; min-width: 0; display: flex; flex-direction: column; line-height: 1.25; }
  .group-text strong {
    white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
    font-size: .88rem; color: var(--tina-title);
  }
  .group-text span {
    white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
    font-size: .74rem; color: var(--tina-text-muted);
  }
  .group-text em { font-style: normal; color: var(--tina-pink-deep); font-weight: 650; }
  .group-main svg { flex: none; color: var(--tina-text-soft); }
  .members { display: flex; flex-wrap: wrap; gap: .3rem; padding: .35rem .2rem .15rem .4rem; }
  .member {
    display: inline-flex; align-items: center; gap: .35rem; max-width: 100%;
    padding: .2rem .55rem .2rem .2rem; border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-pill); background: var(--tina-surface-tint);
    color: var(--tina-text); font: inherit; font-size: .74rem; cursor: pointer;
  }
  .member:hover { border-color: var(--tina-pink); }
  .member-avatar {
    flex: none; width: 1.25rem; height: 1.25rem; display: grid; place-items: center;
    border-radius: 50%; background: var(--tina-surface-pink);
    color: var(--tina-pink-deep); font-size: .66rem; font-weight: 800;
  }
  .member-name { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  button:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
</style>
