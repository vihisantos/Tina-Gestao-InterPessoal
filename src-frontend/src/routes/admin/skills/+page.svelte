<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import Card from '$lib/components/Card.svelte';
  import Badge from '$lib/components/Badge.svelte';
  import Button from '$lib/components/Button.svelte';
  import Logo from '$lib/components/Logo.svelte';
  import SkillLibrary from '$lib/components/SkillLibrary.svelte';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import { listEmployees } from '$lib/memory';
  import {
    SKILL_ORIGIN_LABELS,
    SKILL_STATUS_LABELS,
    addPositionSkill,
    assignEmployeeSkill,
    buildManifest,
    createSkill,
    createSkillVersion,
    failedCheckLabels,
    listEmployeeSkills,
    listPositionSkills,
    listSkillLibrary,
    manifestSteps,
    removePositionSkill,
    transitionSkillVersion,
    unassignEmployeeSkill,
    validateSkillVersion,
    type EmployeeSkillAssignment,
    type PositionSkillLink,
    type SkillLibraryEntry,
    type SkillVersionStatus
  } from '$lib/skills';

  type CompanyDto = { id: string; name: string; status: string };
  type DepartmentDto = { id: string; name: string; code: string };
  type PositionDto = { id: string; department_id: string; name: string; status: string };
  type PositionOption = {
    id: string;
    name: string;
    companyId: string;
    companyName: string;
    departmentName: string;
    active: boolean;
  };
  type ToolEntry = { key: string; app: string; label: string; assignable: boolean };

  let employees = $state<EmployeeDirectoryEntry[]>([]);
  let companies = $state<CompanyDto[]>([]);
  let tools = $state<ToolEntry[]>([]);
  let employeeId = $state('');
  let loadingBase = $state(true);

  let library = $state<SkillLibraryEntry[]>([]);
  let assignments = $state<EmployeeSkillAssignment[]>([]);
  let loading = $state(false);
  let error = $state('');
  let notice = $state('');
  let busyId = $state('');

  // Formulário de nova habilidade.
  let skillCompanyId = $state('');
  let skillName = $state('');
  let skillObjective = $state('');

  // Formulário de nova versão (rascunho) de uma habilidade existente.
  let versionTarget = $state<SkillLibraryEntry | null>(null);
  let versionSteps = $state('');
  let versionTools = $state<string[]>([]);

  // Vínculo: justificativa compartilhada pelos botões de vincular.
  let assignJustification = $state('');

  // Conjunto recomendado por cargo (position_skills).
  let positions = $state<PositionOption[]>([]);
  let positionId = $state('');
  let positionLinks = $state<PositionSkillLink[]>([]);
  let positionVersionKey = $state('');
  let loadingPosition = $state(false);

  let epoch = 0;
  const chosen = $derived(employees.find((employee) => employee.id === employeeId));
  const assignableTools = $derived(tools.filter((tool) => tool.assignable));
  const assignedSkillIds = $derived(assignments.map((assignment) => assignment.skill_id));
  const skillFormValid = $derived(
    skillCompanyId.length > 0 && skillName.trim().length > 0 && skillObjective.trim().length > 0
  );
  const versionFormValid = $derived(versionTarget !== null && versionSteps.trim().length > 0);
  const chosenPosition = $derived(positions.find((position) => position.id === positionId));
  const positionCandidates = $derived(
    chosenPosition
      ? library.filter(
          (entry) => entry.status === 'published' && entry.company_id === chosenPosition.companyId
        )
      : []
  );

  function friendlyError(cause: unknown): string {
    const message = cause instanceof Error ? cause.message : String(cause);
    return message.trim() || 'Algo deu errado. Tente novamente.';
  }

  function formatDate(value: string): string {
    const date = new Date(value.replace(' ', 'T'));
    return Number.isNaN(date.getTime()) ? value : date.toLocaleString('pt-BR');
  }

  async function loadBase() {
    loadingBase = true;
    try {
      const [employeeRows, companyRows, toolRows] = await Promise.all([
        listEmployees(),
        invoke<CompanyDto[]>('list_companies'),
        invoke<ToolEntry[]>('list_tool_catalog')
      ]);
      employees = employeeRows;
      companies = companyRows;
      tools = toolRows;
      if (!skillCompanyId && companyRows.length > 0) skillCompanyId = companyRows[0].id;
      // Cargos de todas as empresas/departamentos em paralelo,
      // preservando a ordem empresa → departamento → cargo.
      const perCompany = await Promise.all(
        companyRows.map(async (company) => {
          const departments = await invoke<DepartmentDto[]>('list_departments', {
            companyId: company.id
          });
          const perDepartment = await Promise.all(
            departments.map(async (department) => {
              const departmentPositions = await invoke<PositionDto[]>('list_positions', {
                departmentId: department.id
              });
              return departmentPositions.map((position) => ({
                id: position.id,
                name: position.name,
                companyId: company.id,
                companyName: company.name,
                departmentName: department.name,
                active: position.status === 'active'
              }));
            })
          );
          return perDepartment.flat();
        })
      );
      positions = perCompany.flat();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      loadingBase = false;
    }
  }

  async function loadSkills() {
    const currentEpoch = ++epoch;
    loading = true;
    error = '';
    try {
      const [libraryRows, assignmentRows] = await Promise.all([
        listSkillLibrary(),
        employeeId ? listEmployeeSkills(employeeId) : Promise.resolve([])
      ]);
      if (currentEpoch !== epoch) return;
      library = libraryRows;
      assignments = assignmentRows;
    } catch (cause) {
      if (currentEpoch === epoch) error = friendlyError(cause);
    } finally {
      if (currentEpoch === epoch) loading = false;
    }
  }

  async function runAction(id: string, action: () => Promise<void>, success: string) {
    if (busyId) return;
    busyId = id;
    error = '';
    notice = '';
    try {
      await action();
      notice = success;
      await loadSkills();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  function entryKey(entry: SkillLibraryEntry): string {
    return `${entry.skill_id}:${entry.version}`;
  }

  function submitSkill() {
    if (!skillFormValid || busyId) return;
    void runAction(
      'skill-form',
      async () => {
        await createSkill(skillCompanyId, skillName.trim(), skillObjective.trim());
        skillName = '';
        skillObjective = '';
      },
      'Habilidade criada. Adicione uma versão em rascunho para descrever o procedimento.'
    );
  }

  function startVersion(entry: SkillLibraryEntry) {
    versionTarget = entry;
    versionSteps = manifestSteps(entry.manifest);
    versionTools = [...entry.required_tools];
    notice = '';
    document.getElementById('version-form')?.scrollIntoView({ behavior: 'smooth' });
  }

  function cancelVersion() {
    versionTarget = null;
    versionSteps = '';
    versionTools = [];
  }

  function toggleVersionTool(key: string) {
    versionTools = versionTools.includes(key)
      ? versionTools.filter((tool) => tool !== key)
      : [...versionTools, key];
  }

  function submitVersion() {
    const target = versionTarget;
    if (!target || !versionFormValid || busyId) return;
    void runAction(
      'version-form',
      async () => {
        await createSkillVersion(target.skill_id, buildManifest(versionSteps, versionTools));
        cancelVersion();
      },
      'Versão em rascunho criada. Valide e publique para ela poder orientar execuções.'
    );
  }

  function transition(entry: SkillLibraryEntry, target: SkillVersionStatus) {
    const messages: Record<string, string> = {
      validated: 'Versão validada. Publique para ela poder ser vinculada a funcionários.',
      published: 'Versão publicada. Ela já pode ser vinculada a funcionários da empresa.',
      retired:
        'Versão descontinuada. Ela saiu das execuções, inclusive das revalidações em andamento.'
    };
    void runAction(
      entryKey(entry),
      () => transitionSkillVersion(entry.skill_id, entry.version, target),
      messages[target] ?? 'Versão atualizada.'
    );
  }

  async function validate(entry: SkillLibraryEntry) {
    if (busyId) return;
    busyId = entryKey(entry);
    error = '';
    notice = '';
    try {
      const run = await validateSkillVersion(entry.skill_id, entry.version);
      if (run.result === 'pass') {
        notice = `Validação aprovada para "${entry.name}" (versão ${entry.version}). Publique para ela poder ser vinculada.`;
      } else {
        error = `A validação reprovou "${entry.name}" (versão ${entry.version}): ${failedCheckLabels(run).join('; ')}. A publicação fica bloqueada até uma nova versão passar.`;
      }
      await loadSkills();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  async function loadPositionLinks() {
    if (!positionId) {
      positionLinks = [];
      return;
    }
    loadingPosition = true;
    try {
      positionLinks = await listPositionSkills(positionId);
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      loadingPosition = false;
    }
  }

  function addToPosition() {
    const position = chosenPosition;
    const candidate = positionCandidates.find((entry) => entryKey(entry) === positionVersionKey);
    if (!position || !position.active || !candidate || busyId) return;
    void runAction(
      `position-add:${position.id}`,
      async () => {
        await addPositionSkill(position.id, candidate.skill_id, candidate.version);
        await loadPositionLinks();
      },
      `"${candidate.name}" entrou no conjunto recomendado de ${position.name}. Ela vale para contratações e ativações futuras; funcionários atuais só recebem a habilidade por atribuição explícita.`
    );
  }

  function removeFromPosition(link: PositionSkillLink) {
    const position = chosenPosition;
    if (!position || busyId) return;
    void runAction(
      `position-remove:${link.skill_id}`,
      async () => {
        await removePositionSkill(position.id, link.skill_id);
        await loadPositionLinks();
      },
      `"${link.name}" saiu do conjunto recomendado de ${position.name}. Vínculos já existentes de funcionários não foram alterados.`
    );
  }

  function assign(entry: SkillLibraryEntry) {
    if (!chosen || busyId) return;
    const justification = assignJustification.trim();
    if (!justification) {
      error = 'Informe a justificativa do vínculo antes de vincular a habilidade.';
      return;
    }
    void runAction(
      entryKey(entry),
      () => assignEmployeeSkill(employeeId, entry.skill_id, entry.version, justification),
      `Habilidade "${entry.name}" vinculada a ${chosen.name}. Ela orienta as próximas execuções, sem conceder permissões.`
    );
  }

  function unassign(assignment: EmployeeSkillAssignment) {
    if (!chosen || busyId) return;
    void runAction(
      `unassign:${assignment.skill_id}`,
      () => unassignEmployeeSkill(employeeId, assignment.skill_id),
      `Vínculo de "${assignment.name}" removido. A próxima execução já não aplica a habilidade.`
    );
  }

  onMount(() => {
    void (async () => {
      await loadBase();
      await loadSkills();
    })();
    return () => {
      epoch++;
    };
  });
</script>

<div class="page-head">
  <Logo size="3rem" />
  <div>
    <h1>Habilidades</h1>
    <p class="subtitle">
      Procedimentos reutilizáveis por funcionário: publique versões, vincule quem deve seguir
      cada procedimento e acompanhe o que está vigente.
    </p>
    <p class="back"><a href="/admin">← Voltar para a administração</a></p>
  </div>
</div>

<div class="stack">
  <Card title="Funcionário">
    <label for="skills-employee">Quem é o funcionário?</label>
    <select
      id="skills-employee"
      bind:value={employeeId}
      onchange={() => void loadSkills()}
      disabled={loadingBase}
    >
      <option value="">Selecione um funcionário</option>
      {#each employees as employee (employee.id)}
        <option value={employee.id}>
          {employee.name} — {employee.company} / {employee.department}{employee.active
            ? ''
            : ' (inativo)'}
        </option>
      {/each}
    </select>
    {#if loadingBase}
      <p class="meta">Carregando funcionários…</p>
    {:else if employees.length === 0}
      <p class="meta">Nenhum funcionário cadastrado ainda.</p>
    {:else if chosen}
      <p class="meta">
        {chosen.name} · {chosen.position} · {chosen.company} / {chosen.department}
      </p>
    {/if}
  </Card>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}

  {#if chosen}
    <Card title="Habilidades do funcionário">
      {#snippet badge()}
        <Badge tone={assignments.some((a) => a.active) ? 'ok' : 'default'}>
          {assignments.filter((a) => a.active).length} vigente(s)
        </Badge>
      {/snippet}
      {#if loading}
        <p class="meta">Carregando vínculos…</p>
      {:else if assignments.length === 0}
        <p class="meta">
          Nenhuma habilidade vinculada. Vincule uma versão publicada da biblioteca abaixo.
        </p>
      {:else}
        <div class="cards">
          {#each assignments as assignment (assignment.skill_id)}
            <Card title={assignment.name}>
              {#snippet badge()}
                <Badge tone={assignment.active ? 'ok' : 'default'}>
                  {assignment.active ? 'Vigente' : SKILL_STATUS_LABELS[assignment.status]}
                </Badge>
              {/snippet}
              <p>{assignment.objective}</p>
              <p class="meta">
                Versão {assignment.version} · {SKILL_ORIGIN_LABELS[assignment.origin]} ·
                vinculado em {formatDate(assignment.assigned_at)}
              </p>
              <p class="meta">Justificativa: {assignment.justification}</p>
              {#if !assignment.active}
                <p class="meta">
                  Este vínculo não orienta execuções agora (versão não publicada ou cadeia
                  inativa).
                </p>
              {/if}
              <Button
                onclick={() => unassign(assignment)}
                disabled={busyId === `unassign:${assignment.skill_id}`}
              >
                Desvincular
              </Button>
            </Card>
          {/each}
        </div>
      {/if}
      <label for="assign-justification">Justificativa para novos vínculos</label>
      <input
        id="assign-justification"
        type="text"
        bind:value={assignJustification}
        maxlength={1000}
        placeholder="Ex.: treinamento do procedimento de atendimento"
      />
      <p class="meta">
        A justificativa fica registrada no vínculo. Habilidade orienta a execução; ferramentas
        continuam dependendo das concessões do funcionário.
      </p>
    </Card>
  {/if}

  <SkillLibrary
    skills={library}
    {loading}
    busyId={busyId}
    employeeSelected={Boolean(chosen)}
    {assignedSkillIds}
    ontransition={transition}
    onvalidate={validate}
    onassign={assign}
    onnewversion={startVersion}
  />

  <Card title="Habilidades recomendadas por cargo">
    <p class="meta">
      O conjunto recomendado é o que novos funcionários do cargo recebem na contratação ou na
      ativação. Adicionar uma habilidade aqui <strong>não</strong> a aplica a quem já trabalha
      no cargo: para funcionários atuais, vincule a habilidade na seção do funcionário acima.
    </p>
    <label for="skills-position">Cargo</label>
    <select
      id="skills-position"
      bind:value={positionId}
      onchange={() => void loadPositionLinks()}
      disabled={loadingBase}
    >
      <option value="">Selecione um cargo</option>
      {#each positions as position (position.id)}
        <option value={position.id}>
          {position.name} — {position.companyName} / {position.departmentName}{position.active
            ? ''
            : ' (inativo)'}
        </option>
      {/each}
    </select>
    {#if chosenPosition}
      {#if loadingPosition}
        <p class="meta">Carregando conjunto recomendado…</p>
      {:else if positionLinks.length === 0}
        <p class="meta">Nenhuma habilidade recomendada para este cargo ainda.</p>
      {:else}
        <div class="cards">
          {#each positionLinks as link (link.skill_id)}
            <Card title={link.name}>
              {#snippet badge()}
                <Badge tone={link.active ? 'ok' : 'default'}>
                  {link.active ? 'Vigente na contratação' : SKILL_STATUS_LABELS[link.status]}
                </Badge>
              {/snippet}
              <p>{link.objective}</p>
              <p class="meta">Versão {link.version} · {SKILL_STATUS_LABELS[link.status]}</p>
              {#if !link.active}
                <p class="meta">
                  Este vínculo não seria herdado hoje (versão não publicada ou cadeia inativa).
                </p>
              {/if}
              <Button
                onclick={() => removeFromPosition(link)}
                disabled={busyId === `position-remove:${link.skill_id}`}
              >
                Remover do cargo
              </Button>
            </Card>
          {/each}
        </div>
      {/if}
      <label for="position-version">Versão publicada para recomendar</label>
      <select
        id="position-version"
        bind:value={positionVersionKey}
        disabled={!chosenPosition.active}
      >
        <option value="">Selecione uma versão publicada</option>
        {#each positionCandidates as entry (entryKey(entry))}
          <option value={entryKey(entry)}>{entry.name} — versão {entry.version}</option>
        {/each}
      </select>
      {#if !chosenPosition.active}
        <p class="meta">
          Este cargo está inativo: novas recomendações ficam bloqueadas até ele voltar a
          ficar ativo. Você ainda pode ver e remover os vínculos atuais.
        </p>
      {:else if positionCandidates.length === 0}
        <p class="meta">
          Nenhuma versão publicada nesta empresa. Valide e publique uma versão na biblioteca
          acima para poder recomendá-la.
        </p>
      {/if}
      <div class="actions">
        <Button
          onclick={addToPosition}
          disabled={!chosenPosition.active ||
            !positionVersionKey ||
            busyId === `position-add:${chosenPosition.id}`}
        >
          Adicionar ao cargo
        </Button>
      </div>
    {/if}
  </Card>

  <Card title="Nova habilidade">
    <div class="form">
      <label for="skill-company">Empresa</label>
      <select id="skill-company" bind:value={skillCompanyId} disabled={busyId === 'skill-form'}>
        {#each companies as company (company.id)}
          <option value={company.id}>{company.name}</option>
        {/each}
      </select>
      <label for="skill-name">Nome</label>
      <input
        id="skill-name"
        type="text"
        bind:value={skillName}
        maxlength={200}
        placeholder="Ex.: Atendimento padronizado"
      />
      <label for="skill-objective">Objetivo</label>
      <textarea
        id="skill-objective"
        bind:value={skillObjective}
        maxlength={1000}
        rows={2}
        placeholder="O que este procedimento ajuda a fazer bem?"
      ></textarea>
      <Button onclick={submitSkill} disabled={!skillFormValid || busyId === 'skill-form'}>
        Criar habilidade
      </Button>
    </div>
  </Card>

  {#if versionTarget}
    <div id="version-form">
      <Card title={`Nova versão de "${versionTarget.name}"`}>
        <div class="form">
          <label for="version-steps">Passos do procedimento (um por linha)</label>
          <textarea
            id="version-steps"
            bind:value={versionSteps}
            rows={6}
            placeholder={'cumprimentar o cliente\nregistrar o pedido\nconfirmar o prazo'}
          ></textarea>
          <p class="meta">Ferramentas requeridas pelo procedimento</p>
          {#each assignableTools as tool (tool.key)}
            <label class="check">
              <input
                type="checkbox"
                checked={versionTools.includes(tool.key)}
                onchange={() => toggleVersionTool(tool.key)}
              />
              {tool.label} ({tool.key})
            </label>
          {/each}
          <p class="meta">
            Se uma ferramenta requerida estiver sem concessão (ou for revogada), a execução do
            funcionário é recusada mesmo com a habilidade publicada. A versão nasce em rascunho:
            valide e publique para ela valer.
          </p>
          <div class="actions">
            <Button
              onclick={submitVersion}
              disabled={!versionFormValid || busyId === 'version-form'}
            >
              Criar versão em rascunho
            </Button>
            <Button variant="secondary" onclick={cancelVersion}>Cancelar</Button>
          </div>
        </div>
      </Card>
    </div>
  {/if}
</div>

<style>
  .page-head {
    display: flex;
    gap: 1rem;
    align-items: flex-start;
    margin-bottom: var(--tina-spacing-md);
  }
  .page-head h1 {
    margin: 0 0 var(--tina-spacing-xs);
    color: var(--tina-text);
  }
  .subtitle {
    color: var(--tina-text-muted);
    margin: 0;
  }
  .back {
    margin: 0.35rem 0 0;
  }
  .back a {
    color: var(--tina-pink-deep);
    font-weight: 600;
    text-decoration: none;
  }
  .back a:hover {
    text-decoration: underline;
  }
  .stack {
    display: grid;
    gap: 1rem;
  }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 16rem), 1fr));
    gap: 1rem;
  }
  .form {
    display: grid;
    gap: 0.5rem;
  }
  label {
    display: grid;
    gap: 0.35rem;
  }
  label.check {
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }
  input,
  select,
  textarea {
    font: inherit;
    padding: 0.65rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-lg);
    background: var(--tina-surface);
    color: inherit;
    min-width: 0;
  }
  input:focus-visible,
  select:focus-visible,
  textarea:focus-visible {
    outline: 2px solid var(--tina-pink);
  }
  .meta {
    margin: 4px 0 0;
    font-size: 0.85rem;
    color: var(--tina-text-muted);
  }
  .error {
    color: var(--tina-pink-deep);
  }
  .notice {
    color: var(--tina-text);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
</style>
