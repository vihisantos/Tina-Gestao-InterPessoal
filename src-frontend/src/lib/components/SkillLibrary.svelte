<script lang="ts">
  import Card from './Card.svelte';
  import Badge from './Badge.svelte';
  import Button from './Button.svelte';
  import SkillVersionDiff from './SkillVersionDiff.svelte';
  import {
    SKILL_STATUS_LABELS,
    manifestSteps,
    nextTransition,
    validationSummary,
    type SkillLibraryEntry,
    type SkillVersionStatus
  } from '../skills';

  let {
    skills,
    loading = false,
    error,
    busyId = '',
    employeeSelected = false,
    assignedSkillIds = [],
    ontransition,
    onvalidate,
    onassign,
    onnewversion
  }: {
    skills: SkillLibraryEntry[];
    loading?: boolean;
    error?: string;
    busyId?: string;
    employeeSelected?: boolean;
    assignedSkillIds?: string[];
    ontransition?: (entry: SkillLibraryEntry, target: SkillVersionStatus) => void;
    onvalidate?: (entry: SkillLibraryEntry) => void;
    onassign?: (entry: SkillLibraryEntry) => void;
    onnewversion?: (entry: SkillLibraryEntry) => void;
  } = $props();

  let query = $state('');
  let status = $state('all');
  let filtered = $derived(
    skills.filter(
      (s) =>
        (status === 'all' || s.status === status) &&
        [s.name, s.objective, s.company_name]
          .join(' ')
          .toLocaleLowerCase('pt-BR')
          .includes(query.trim().toLocaleLowerCase('pt-BR'))
    )
  );

  function entryKey(entry: SkillLibraryEntry): string {
    return `${entry.skill_id}:${entry.version}`;
  }
</script>

<section aria-label="Biblioteca de habilidades">
  <Card title="Biblioteca de habilidades">
    <p>
      Procedimentos reutilizáveis, revisados e versionados. Uma habilidade orienta a execução,
      mas não concede permissões: ferramentas continuam dependendo das concessões do funcionário.
    </p>
    <div class="filters">
      <label>Buscar<input type="search" bind:value={query} /></label>
      <label>
        Status
        <select bind:value={status}>
          <option value="all">Todos</option>
          {#each Object.entries(SKILL_STATUS_LABELS) as [key, label] (key)}
            <option value={key}>{label}</option>
          {/each}
        </select>
      </label>
    </div>
    {#if loading}
      <p role="status">Carregando habilidades…</p>
    {:else if error}
      <p role="alert">{error}</p>
    {:else if skills.length === 0}
      <p>Nenhuma habilidade cadastrada. Crie a primeira habilidade abaixo.</p>
    {:else if filtered.length === 0}
      <p>Nenhuma habilidade corresponde aos filtros.</p>
    {:else}
      <p role="status">{filtered.length} versão(ões) de habilidades</p>
      <div class="cards">
        {#each filtered as skill (entryKey(skill))}
          {@const transition = nextTransition(skill.status)}
          {@const validation = validationSummary(skill)}
          <Card title={skill.name}>
            {#snippet badge()}
              <Badge tone={skill.status === 'published' ? 'ok' : 'default'}>
                {SKILL_STATUS_LABELS[skill.status]}
              </Badge>
            {/snippet}
            <p>{skill.objective}</p>
            <p>Escopo: {skill.company_name} · Versão {skill.version}</p>
            {#if validation}
              <p class="validation" data-tone={validation.tone}>{validation.label}</p>
            {:else if skill.status === 'draft' || skill.status === 'validated'}
              <p class="validation" data-tone="warn">
                Ainda sem validação: publicar exige uma validação aprovada.
              </p>
            {/if}
            {#if skill.required_tools.length > 0}
              <p>Ferramentas requeridas: {skill.required_tools.join(', ')}</p>
            {/if}
            {#if manifestSteps(skill.manifest)}
              <p class="steps">{manifestSteps(skill.manifest)}</p>
            {/if}
            <div class="actions">
              {#if onvalidate && skill.status === 'draft'}
                <Button
                  onclick={() => onvalidate?.(skill)}
                  disabled={busyId === entryKey(skill)}
                >
                  Validar versão
                </Button>
              {:else if ontransition && transition}
                <Button
                  onclick={() => ontransition?.(skill, transition.target)}
                  disabled={busyId === entryKey(skill)}
                >
                  {transition.label}
                </Button>
              {/if}
              {#if onvalidate && skill.status === 'validated'}
                <Button
                  onclick={() => onvalidate?.(skill)}
                  disabled={busyId === entryKey(skill)}
                >
                  Validar novamente
                </Button>
              {/if}
              {#if onnewversion}
                <Button onclick={() => onnewversion?.(skill)} disabled={busyId === entryKey(skill)}>
                  Nova versão
                </Button>
              {/if}
              {#if onassign && skill.status === 'published'}
                <Button
                  onclick={() => onassign?.(skill)}
                  disabled={!employeeSelected || busyId === entryKey(skill)}
                >
                  {assignedSkillIds.includes(skill.skill_id)
                    ? 'Atualizar vínculo do funcionário'
                    : 'Vincular ao funcionário'}
                </Button>
              {/if}
            </div>
            {#if onassign && skill.status === 'published' && !employeeSelected}
              <p class="hint">Selecione um funcionário para vincular esta versão publicada.</p>
            {/if}
          </Card>
        {/each}
      </div>
    {/if}
  </Card>
  {#if !loading && !error && skills.length > 0}
    <SkillVersionDiff {skills} />
  {/if}
</section>

<style>
  .filters,
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 16rem), 1fr));
    gap: 1rem;
  }
  label {
    display: grid;
    gap: 0.35rem;
  }
  input,
  select {
    font: inherit;
    padding: 0.65rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg);
    background: var(--tina-surface);
    color: inherit;
    min-width: 0;
  }
  input:focus-visible,
  select:focus-visible {
    outline: 2px solid var(--tina-pink);
  }
  p {
    overflow-wrap: anywhere;
  }
  .steps {
    white-space: pre-line;
    background: var(--tina-surface-tint);
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg);
    padding: 0.65rem;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
  .hint {
    color: var(--tina-text-muted);
    font-size: 0.85rem;
  }
  .validation {
    font-size: 0.85rem;
    color: var(--tina-text-muted);
  }
  .validation[data-tone='ok'] {
    color: var(--tina-text);
  }
  .validation[data-tone='warn'] {
    color: var(--tina-pink-deep);
  }
</style>
