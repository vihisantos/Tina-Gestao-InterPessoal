<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import EmployeeProfile from './EmployeeProfile.svelte';
  import type { EmployeeDirectoryEntry } from '../personnel';
  import { buildOrganizationChart } from '../organization-chart';

  let employees = $state<EmployeeDirectoryEntry[]>([]);
  let loading = $state(true);
  let error = $state('');
  let query = $state('');
  let companyId = $state('');
  let selectedId = $state('');
  let generation = 0;
  let companies = $derived([...new Map(employees.map(employee => [employee.companyId, { id: employee.companyId, name: employee.company }])).values()].sort((a, b) => a.name.localeCompare(b.name, 'pt-BR')));
  let filteredEmployees = $derived(employees.filter(employee => !companyId || employee.companyId === companyId));
  let chart = $derived(buildOrganizationChart(filteredEmployees, query));
  let selected = $derived(employees.find(employee => employee.id === selectedId));

  async function refresh() {
    const current = ++generation;
    loading = true;
    error = '';
    try {
      const rows = await invoke<EmployeeDirectoryEntry[]>('list_employee_directory');
      if (current === generation) {
        employees = rows;
        if (selectedId && !rows.some(employee => employee.id === selectedId)) selectedId = '';
      }
    } catch {
      if (current === generation) error = 'Não foi possível carregar o organograma. Tente atualizar ou entre novamente.';
    } finally { if (current === generation) loading = false; }
  }
  onMount(() => { void refresh(); return () => { generation++; }; });
</script>

<section class="organization-chart" aria-label="Organograma das organizações">
  <header>
    <div><h1>Organograma</h1><p>Hierarquia real das organizações. Esta visualização é somente leitura.</p></div>
    <button type="button" onclick={refresh} disabled={loading}>Atualizar</button>
  </header>
  <div class="filters">
    <label>Organização<select bind:value={companyId}><option value="">Todas as organizações</option>{#each companies as company (company.id)}<option value={company.id}>{company.name}</option>{/each}</select></label>
    <label>Buscar pessoa, cargo ou departamento<input type="search" bind:value={query} placeholder="Digite para localizar…" /></label>
  </div>
  {#if loading}<p role="status">Carregando organograma…</p>
  {:else if error}<p role="alert">{error}</p>
  {:else if filteredEmployees.length === 0}<p>Nenhum funcionário cadastrado nesta organização.</p>
  {:else if chart.nodes.length === 0 && chart.unresolved.length === 0}<p>Nenhum resultado corresponde à busca.</p>
  {:else}
    <p class="result-count" role="status">{chart.nodes.length + chart.unresolved.length} funcionário(s) exibido(s).</p>
    {#if chart.nodes.length > 0}
      <ul class="tree" role="tree" aria-label="Hierarquia organizacional">
        {#each chart.nodes as node (node.employee.id)}
          <li role="treeitem" aria-level={node.depth + 1} style={`--depth: ${node.depth}`}>
            <div class="node"><div class="node-copy"><strong>{node.employee.name}</strong><span>{node.employee.position} · {node.employee.department}</span><small>{node.employee.company}{node.parentName ? ` · Superior: ${node.parentName}` : ' · Sem superior cadastrado'}</small></div>
              <span class:inactive={!node.employee.active} class="status">{node.employee.active ? 'Ativo' : 'Inativo'}</span>
              <button type="button" onclick={() => (selectedId = node.employee.id)}>Ver perfil</button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
    {#if chart.unresolved.length > 0}
      <section class="unresolved" aria-labelledby="unresolved-heading"><h2 id="unresolved-heading">Relações não resolvidas</h2>
        <p>Não foi possível posicionar estas pessoas com segurança. Verifique superior ausente, nome duplicado ou ciclo na hierarquia.</p>
        <ul>{#each chart.unresolved as employee (employee.id)}<li><span><strong>{employee.name}</strong><small>{employee.position} · {employee.department} · Superior informado: {employee.supervisor || 'não informado'}</small></span><button type="button" onclick={() => (selectedId = employee.id)}>Ver perfil</button></li>{/each}</ul>
      </section>
    {/if}
  {/if}
  {#if selected}<section class="profile" aria-label="Perfil selecionado"><button type="button" onclick={() => (selectedId = '')}>Fechar perfil</button>
    <EmployeeProfile name={selected.name} position={selected.position} department={selected.department} company={selected.company} active={selected.active} supervisor={selected.supervisor ?? undefined} responsibilities={selected.responsibilities ?? undefined} />
  </section>{/if}
</section>

<style>
  .organization-chart { display: grid; gap: 1rem; max-width: 60rem; }
  header { display: flex; align-items: flex-start; justify-content: space-between; gap: 1rem; }
  h1, h2, p { margin: 0; } header p, .unresolved p { color: var(--tina-text-muted); font-size: .9rem; }
  .filters { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 16rem), 1fr)); gap: .8rem; }
  label { display: grid; gap: .35rem; font-size: .85rem; font-weight: 600; }
  input, select, button { min-width: 0; font: inherit; padding: .6rem .75rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-md); background: var(--tina-surface); color: inherit; }
  button { cursor: pointer; } button:focus-visible, input:focus-visible, select:focus-visible { outline: 2px solid var(--tina-pink); outline-offset: 2px; }
  .result-count { color: var(--tina-text-muted); font-size: .85rem; }
  .tree, .unresolved ul { list-style: none; margin: 0; padding: 0; display: grid; gap: .5rem; }
  .tree li { margin-left: calc(var(--depth) * 1.25rem); border-left: 2px solid var(--tina-border); padding-left: .7rem; }
  .node, .unresolved li { display: flex; align-items: center; justify-content: space-between; gap: .75rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-md); padding: .7rem; background: var(--tina-surface); }
  .node-copy, .unresolved li span { display: grid; gap: .15rem; min-width: 0; }
  .node-copy span, small { color: var(--tina-text-muted); font-size: .82rem; overflow-wrap: anywhere; }
  .status { white-space: nowrap; font-size: .78rem; font-weight: 700; } .status.inactive { color: var(--tina-text-muted); }
  .unresolved { display: grid; gap: .6rem; padding: 1rem; border: 1px solid var(--tina-border); border-radius: var(--tina-radius-md); }
  .profile { display: grid; gap: .6rem; max-width: 36rem; }
  @media (max-width: 600px) { .node, .unresolved li { align-items: flex-start; flex-wrap: wrap; } .tree li { margin-left: calc(var(--depth) * .45rem); } }
</style>
