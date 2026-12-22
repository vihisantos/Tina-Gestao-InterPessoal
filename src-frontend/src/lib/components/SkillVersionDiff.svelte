<script lang="ts">
  import Card from './Card.svelte';
  import Badge from './Badge.svelte';
  import { SKILL_STATUS_LABELS, type SkillLibraryEntry } from '../skills';
  import {
    comparableSkills,
    diffSkillVersions,
    type FieldDiff,
    type ItemDiff
  } from '../skill-diff';

  let { skills }: { skills: SkillLibraryEntry[] } = $props();

  const groups = $derived(comparableSkills(skills));
  let selectedSkillId = $state('');
  let beforeVersion = $state(0);
  let afterVersion = $state(0);

  const group = $derived(groups.find((g) => g.skill_id === selectedSkillId) ?? groups[0]);
  const before = $derived(
    group?.versions.find((v) => v.version === beforeVersion) ?? group?.versions[0]
  );
  const after = $derived(
    group?.versions.find((v) => v.version === afterVersion) ??
      group?.versions[group.versions.length - 1]
  );
  const diff = $derived(before && after ? diffSkillVersions(before, after) : null);

  // Seletores usam value+onchange a partir de before/after derivados
  // (não bind:value no estado cru): na montagem e num recarregamento
  // sem a versão selecionada, o seletor mostra exatamente a versão
  // do diff exibido, nunca um valor sem opção correspondente.
  function pickBefore(event: Event) {
    beforeVersion = Number((event.currentTarget as HTMLSelectElement).value);
  }

  function pickAfter(event: Event) {
    afterVersion = Number((event.currentTarget as HTMLSelectElement).value);
  }

  function pickSkill(event: Event) {
    const skillId = (event.currentTarget as HTMLSelectElement).value;
    selectedSkillId = skillId;
    const picked = groups.find((g) => g.skill_id === skillId);
    if (picked) {
      beforeVersion = picked.versions[0].version;
      afterVersion = picked.versions[picked.versions.length - 1].version;
    }
  }

  const KIND_LABELS = {
    added: 'Adicionado',
    removed: 'Removido',
    changed: 'Alterado',
    unchanged: 'Sem mudança'
  } as const;
</script>

{#snippet fieldRow(label: string, field: FieldDiff, format: (value: string) => string = (v) => v)}
  <div class="row">
    <span class="row-label">{label}</span>
    {#if field.changed}
      <Badge>{KIND_LABELS.changed}</Badge>
      <p class="removed-text">{format(field.before) || '(vazio)'}</p>
      <p class="added-text">{format(field.after) || '(vazio)'}</p>
    {:else}
      <p>{format(field.after) || '(vazio)'}</p>
    {/if}
  </div>
{/snippet}

{#snippet itemList(title: string, items: ItemDiff[])}
  {#if items.length > 0}
    <h4>{title}</h4>
    <ol class="items">
      {#each items as item (item.position)}
        <li data-kind={item.kind}>
          <Badge tone={item.kind === 'unchanged' ? 'default' : 'ok'}>
            {item.position}. {KIND_LABELS[item.kind]}
          </Badge>
          {#if item.kind === 'changed'}
            <p class="removed-text">{item.before}</p>
            <p class="added-text">{item.after}</p>
          {:else if item.kind === 'removed'}
            <p class="removed-text">{item.before}</p>
          {:else}
            <p>{item.after}</p>
          {/if}
        </li>
      {/each}
    </ol>
  {/if}
{/snippet}

{#if groups.length > 0 && group && before && after && diff}
  <Card title="Comparar versões">
    <p>
      Escolha duas versões da mesma habilidade para ver o que mudou entre elas. A comparação é
      só leitura: nada é alterado, publicado ou desfeito aqui.
    </p>
    <div class="selectors">
      <label>
        Habilidade
        <select value={group.skill_id} onchange={pickSkill}>
          {#each groups as option (option.skill_id)}
            <option value={option.skill_id}>{option.name}</option>
          {/each}
        </select>
      </label>
      <label>
        Versão de origem
        <select value={before.version} onchange={pickBefore}>
          {#each group.versions as version (version.version)}
            <option value={version.version}>
              Versão {version.version} ({SKILL_STATUS_LABELS[version.status]})
            </option>
          {/each}
        </select>
      </label>
      <label>
        Versão de destino
        <select value={after.version} onchange={pickAfter}>
          {#each group.versions as version (version.version)}
            <option value={version.version}>
              Versão {version.version} ({SKILL_STATUS_LABELS[version.status]})
            </option>
          {/each}
        </select>
      </label>
    </div>

    {#if before.version === after.version}
      <p role="status">Selecione duas versões diferentes para comparar.</p>
    {:else if diff.identical}
      <p role="status">
        As versões {before.version} e {after.version} são idênticas nos campos comparados.
      </p>
    {:else}
      <p role="status">
        Da versão {before.version} para a {after.version}:
        {#if diff.summary.added === 0 && diff.summary.removed === 0 && diff.summary.changed === 0}
          sem mudança entre passos e pré-condições; mudou: {diff.otherChanges.join(', ')}.
        {:else}
          {diff.summary.added} item(ns) adicionado(s), {diff.summary.removed} removido(s),
          {diff.summary.changed} alterado(s) entre passos e pré-condições{#if diff.otherChanges.length > 0};
            também mudou: {diff.otherChanges.join(', ')}{/if}.
        {/if}
      </p>
    {/if}

    {#if before.version !== after.version}
      {@render fieldRow('Nome', diff.name)}
      {@render fieldRow('Objetivo', diff.objective)}
      {@render fieldRow(
        'Status',
        diff.status,
        (value) => SKILL_STATUS_LABELS[value as keyof typeof SKILL_STATUS_LABELS] ?? value
      )}
      {@render fieldRow('Escopo', diff.scope)}
      {@render itemList('Pré-condições', diff.preconditions)}
      {@render itemList('Passos do procedimento', diff.steps)}

      <h4>Ferramentas requeridas</h4>
      {#if diff.requiredTools.added.length === 0 && diff.requiredTools.removed.length === 0}
        <p>
          Sem mudança{diff.requiredTools.unchanged.length > 0
            ? `: ${diff.requiredTools.unchanged.join(', ')}`
            : ' (nenhuma ferramenta requerida)'}.
        </p>
      {:else}
        {#each diff.requiredTools.added as tool (tool)}
          <p class="added-text">+ {tool}</p>
        {/each}
        {#each diff.requiredTools.removed as tool (tool)}
          <p class="removed-text">− {tool}</p>
        {/each}
        {#if diff.requiredTools.unchanged.length > 0}
          <p>Mantidas: {diff.requiredTools.unchanged.join(', ')}</p>
        {/if}
      {/if}

      {#if diff.inputSchema}
        {@render fieldRow('Schema de entrada', diff.inputSchema)}
      {/if}
      {#if diff.outputSchema}
        {@render fieldRow('Schema de saída', diff.outputSchema)}
      {/if}
    {/if}
  </Card>
{/if}

<style>
  .selectors {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr));
    gap: 1rem;
  }
  label {
    display: grid;
    gap: 0.35rem;
  }
  select {
    font: inherit;
    padding: 0.65rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg);
    background: var(--tina-surface);
    color: inherit;
    min-width: 0;
  }
  select:focus-visible {
    outline: 2px solid var(--tina-pink);
  }
  p {
    overflow-wrap: anywhere;
  }
  .row {
    border-top: 1px solid var(--tina-border);
    padding-top: 0.5rem;
    margin-top: 0.5rem;
  }
  .row-label {
    font-weight: 600;
    color: var(--tina-pink-deep);
  }
  .items {
    list-style: none;
    padding: 0;
    display: grid;
    gap: 0.5rem;
  }
  .items li {
    background: var(--tina-surface-tint);
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg);
    padding: 0.65rem;
  }
  .removed-text {
    color: var(--tina-text-muted);
    text-decoration: line-through;
  }
  .added-text {
    color: var(--tina-text);
    background: var(--tina-surface-pink);
    border-radius: var(--tina-radius-lg);
    padding: 0.25rem 0.5rem;
  }
</style>
