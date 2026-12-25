<script lang="ts">
  import { onMount } from 'svelte';
  import Card from './Card.svelte';
  import Badge from './Badge.svelte';
  import Button from './Button.svelte';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import {
    CAPACITY_REASONS,
    CAPACITY_RESOLUTION_LABELS,
    ORIGIN_LABELS,
    capacityResolutionOptions,
    capacityResponsibleLabel,
    createDelegation,
    createHiringRequest,
    DELEGATION_ACTION_LABELS,
    delegationActions,
    decideHiringRequest,
    fileCapacityReport,
    HIRING_DECISION_LABELS,
    listCompanyCapacityReports,
    listCompanyDelegations,
    listCompanyHiringRequests,
    resolveCapacityReport,
    routeDemand,
    routeLoadLabel,
    transitionDelegation,
    STATE_LABELS,
    approvalQueue,
    currentDelegationLink,
    decideExecutionReview,
    employeeOperationalHistory,
    employeeOperationalState,
    employeeResponsibility,
    formatInstant,
    isValidTransitionReason,
    listCompanies,
    listCompanyExecutionReviews,
    listCompanyOperationalStates,
    listEmployees,
    presenceRows,
    presenceTone,
    responsibleLabel,
    reviewByEmployee,
    reviewContentText,
    shortId,
    supervisionActions,
    transitionActorLabel,
    transitionEmployeeState,
    transitionResponsibleLabel,
    type CapacityReasonCode,
    type CapacityReport,
    type ControlledDelegation,
    type DelegationAction,
    type CapacityResolutionCode,
    type HiringDecision,
    type HiringRequest,
    type CompanyOption,
    type ExecutionReview,
    type OperationalSnapshot,
    type OperationalTransition,
    type PresenceRow,
    type Responsibility,
    type RouteOutcome,
    type SupervisionAction
  } from '$lib/supervision';
  import { listSkillLibrary, type SkillLibraryEntry } from '$lib/skills';

  let companies = $state<CompanyOption[]>([]);
  let companyId = $state('');
  let employees = $state<EmployeeDirectoryEntry[]>([]);
  let snapshots = $state<OperationalSnapshot[]>([]);
  let loadingBase = $state(true);
  let loadingPresence = $state(false);

  let selectedId = $state('');
  let history = $state<OperationalTransition[]>([]);
  let responsibility = $state<Responsibility | null>(null);
  let loadingDetail = $state(false);
  let detailError = $state('');

  let queueResponsibility = $state<Record<string, Responsibility>>({});
  let queueReasons = $state<Record<string, string>>({});
  let reviews = $state<ExecutionReview[]>([]);
  let deliveredByEmployee = $state<Record<string, string>>({});

  let capacityReports = $state<CapacityReport[]>([]);
  let capacityLoadError = $state('');
  let capacityEmployeeId = $state('');
  let capacityTaskId = $state('');
  let capacityReason = $state<CapacityReasonCode>('missing_skill');
  let capacityContext = $state('');
  let capacityEvidence = $state('');
  let resolutionChoices = $state<Record<string, CapacityResolutionCode>>({});
  let resolutionNotes = $state<Record<string, string>>({});
  let hiringRequests = $state<HiringRequest[]>([]);
  let hiringLoadError = $state('');
  let hiringNames = $state<Record<string, string>>({});
  let hiringNotes = $state<Record<string, string>>({});
  let delegations = $state<ControlledDelegation[]>([]);
  let delegationLoadError = $state('');
  let delegationDelegatorId = $state('');
  let delegationAssigneeId = $state('');
  let delegationTask = $state('');
  let delegationRequiresApproval = $state(true);
  let delegationOrigin = $state<'tina' | 'supervisor'>('tina');
  let delegationNotes = $state<Record<string, string>>({});
  let routeSkillLibrary = $state<SkillLibraryEntry[]>([]);
  let routeSkillIds = $state<string[]>([]);
  let routeDepartmentId = $state('');
  let routeOutcome = $state<RouteOutcome | null>(null);
  let routeError = $state('');

  let detailReason = $state('');
  let detailDelegation = $state('');

  let error = $state('');
  let notice = $state('');
  let busyId = $state('');

  let epoch = 0;
  const companyEmployees = $derived(
    employees.filter((employee) => employee.companyId === companyId)
  );
  const rows = $derived(presenceRows(companyEmployees, snapshots));
  const queue = $derived(approvalQueue(rows));
  const reviewsByEmployee = $derived(reviewByEmployee(reviews));
  const selectedRow = $derived(rows.find((row) => row.employee.id === selectedId));
  const nameById = $derived(
    new Map(employees.map((employee) => [employee.id, employee.name]))
  );
  const openCapacityReports = $derived(
    capacityReports.filter((report) => report.state === 'open')
  );
  const resolvedCapacityReports = $derived(
    capacityReports.filter((report) => report.state === 'resolved')
  );
  const pendingHiringRequests = $derived(
    hiringRequests.filter((request) => request.status === 'pending_owner')
  );
  const decidedHiringRequests = $derived(
    hiringRequests.filter((request) => request.status !== 'pending_owner')
  );
  const capacityFormValid = $derived(
    capacityEmployeeId !== '' &&
      capacityTaskId.trim() !== '' &&
      capacityTaskId.trim().length <= 128 &&
      capacityContext.trim().length >= 10 &&
      capacityContext.trim().length <= 2000
  );
  const routeSkillOptions = $derived.by(() => {
    const bySkill = new Map<string, SkillLibraryEntry>();
    for (const entry of routeSkillLibrary) {
      if (entry.company_id !== companyId || entry.status !== 'published') continue;
      const current = bySkill.get(entry.skill_id);
      if (!current || entry.version > current.version) bySkill.set(entry.skill_id, entry);
    }
    return [...bySkill.values()].sort((a, b) => a.name.localeCompare(b.name));
  });
  const routeDepartmentOptions = $derived.by(() => {
    const byDepartment = new Map<string, string>();
    for (const employee of companyEmployees) {
      byDepartment.set(employee.departmentId, employee.department);
    }
    return [...byDepartment.entries()]
      .map(([id, name]) => ({ id, name }))
      .sort((a, b) => a.name.localeCompare(b.name));
  });
  const detailReasonValid = $derived(isValidTransitionReason(detailReason));
  const detailLink = $derived(currentDelegationLink(selectedRow?.snapshot ?? null));

  function friendlyError(cause: unknown): string {
    const message = cause instanceof Error ? cause.message : String(cause);
    return message.trim() || 'Algo deu errado. Tente novamente.';
  }

  async function loadBase() {
    loadingBase = true;
    try {
      const [companyRows, employeeRows] = await Promise.all([
        listCompanies(),
        listEmployees()
      ]);
      companies = companyRows;
      employees = employeeRows;
      if (!companyId && companyRows.length > 0) {
        companyId = companyRows[0].id;
        await loadPresence();
      }
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      loadingBase = false;
    }
  }

  async function loadPresence() {
    const currentEpoch = ++epoch;
    snapshots = [];
    reviews = [];
    capacityReports = [];
    capacityLoadError = '';
    hiringRequests = [];
    hiringLoadError = '';
    hiringNames = {};
    hiringNotes = {};
    delegations = [];
    delegationLoadError = '';
    delegationDelegatorId = '';
    delegationAssigneeId = '';
    delegationTask = '';
    delegationNotes = {};
    routeSkillIds = [];
    routeDepartmentId = '';
    routeOutcome = null;
    routeError = '';
    capacityEmployeeId = '';
    resolutionChoices = {};
    resolutionNotes = {};
    queueResponsibility = {};
    queueReasons = {};
    selectedId = '';
    history = [];
    responsibility = null;
    if (!companyId) return;
    loadingPresence = true;
    error = '';
    try {
      const snapshotRows = await listCompanyOperationalStates(companyId);
      if (currentEpoch !== epoch) return;
      snapshots = snapshotRows;
      // Revisões de execução ativas: quem aguarda com resultado
      // retido mostra o conteúdo para a decisão (issue #158).
      try {
        const reviewRows = await listCompanyExecutionReviews(companyId);
        if (currentEpoch !== epoch) return;
        reviews = reviewRows;
      } catch {
        reviews = [];
      }
      // Reportes de incapacidade da empresa (issues #31 e #22):
      // abertos aguardam resolução; resolvidos ficam como histórico.
      try {
        const reportRows = await listCompanyCapacityReports(companyId, false);
        if (currentEpoch !== epoch) return;
        capacityReports = reportRows;
        seedResolutionChoices(reportRows);
      } catch (cause) {
        if (currentEpoch !== epoch) return;
        capacityReports = [];
        capacityLoadError = friendlyError(cause);
      }
      // Requisições de contratação da empresa (issue #31): o
      // cartão de decisão do proprietário.
      try {
        const hiringRows = await listCompanyHiringRequests(companyId);
        if (currentEpoch !== epoch) return;
        hiringRequests = hiringRows;
        seedHiringNames(hiringRows);
      } catch (cause) {
        if (currentEpoch !== epoch) return;
        hiringRequests = [];
        hiringLoadError = friendlyError(cause);
      }
      // Delegações controladas da empresa (issue #24), com a
      // trilha legível de cada tarefa.
      try {
        const delegationRows = await listCompanyDelegations(companyId);
        if (currentEpoch !== epoch) return;
        delegations = delegationRows;
      } catch (cause) {
        if (currentEpoch !== epoch) return;
        delegations = [];
        delegationLoadError = friendlyError(cause);
      }
      // Biblioteca de habilidades para a consulta de rota (#34):
      // só as publicadas desta empresa viram opção, no derivado.
      try {
        const skillRows = await listSkillLibrary();
        if (currentEpoch !== epoch) return;
        routeSkillLibrary = skillRows;
      } catch {
        if (currentEpoch !== epoch) return;
        routeSkillLibrary = [];
      }
      // Responsável de cada funcionário aguardando aprovação: a fila
      // mostra quem responde antes da decisão.
      const waiting = snapshotRows.filter(
        (snapshot) => snapshot.state === 'awaiting_approval'
      );
      const results = await Promise.allSettled(
        waiting.map((snapshot) => employeeResponsibility(snapshot.employeeId))
      );
      if (currentEpoch !== epoch) return;
      const resolved: Record<string, Responsibility> = {};
      results.forEach((result, index) => {
        if (result.status === 'fulfilled') {
          resolved[waiting[index].employeeId] = result.value;
        }
      });
      queueResponsibility = resolved;
    } catch (cause) {
      if (currentEpoch === epoch) error = friendlyError(cause);
    } finally {
      if (currentEpoch === epoch) loadingPresence = false;
    }
  }

  function seedResolutionChoices(reports: CapacityReport[]) {
    const choices = { ...resolutionChoices };
    for (const report of reports) {
      if (report.state === 'open' && !choices[report.reportId]) {
        choices[report.reportId] = capacityResolutionOptions(report.handling)[0].code;
      }
    }
    resolutionChoices = choices;
  }

  async function reloadCapacityReports() {
    if (!companyId) return;
    const reportRows = await listCompanyCapacityReports(companyId, false);
    capacityReports = reportRows;
    capacityLoadError = '';
    seedResolutionChoices(reportRows);
  }

  async function submitCapacityReport() {
    if (busyId || !capacityFormValid) return;
    busyId = 'capacity-file';
    error = '';
    notice = '';
    try {
      const evidence = capacityEvidence
        .split('\n')
        .map((line) => line.trim())
        .filter((line) => line !== '');
      const filed = await fileCapacityReport(capacityEmployeeId, {
        taskId: capacityTaskId.trim(),
        reasonCode: capacityReason,
        contextSummary: capacityContext.trim(),
        evidence
      });
      notice =
        filed.handling === 'transient_retry'
          ? `Reporte de ${filed.employeeName} registrado como falha transitória: a tarefa fica preservada para nova tentativa com espera, sem proposta de contratação.`
          : `Reporte de ${filed.employeeName} registrado e escalado. ${capacityResponsibleLabel(filed)}. A tarefa fica preservada.`;
      capacityTaskId = '';
      capacityContext = '';
      capacityEvidence = '';
      await reloadCapacityReports();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  async function resolveCapacity(report: CapacityReport) {
    if (busyId) return;
    const code =
      resolutionChoices[report.reportId] ??
      capacityResolutionOptions(report.handling)[0].code;
    const note = (resolutionNotes[report.reportId] ?? '').trim();
    busyId = `capacity-resolve-${report.reportId}`;
    error = '';
    notice = '';
    try {
      const resolved = await resolveCapacityReport(
        report.reportId,
        code,
        note === '' ? null : note
      );
      notice =
        resolved.resolutionCode === 'hiring_requested'
          ? `Reporte de ${resolved.employeeName} resolvido com fundamento para a requisição de contratação. Nenhum funcionário foi criado: a contratação segue a etapa de aprovação do proprietário.`
          : `Reporte de ${resolved.employeeName} resolvido: ${resolved.resolutionCode ? CAPACITY_RESOLUTION_LABELS[resolved.resolutionCode].toLowerCase() : 'encerrado'}.`;
      await reloadCapacityReports();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  function seedHiringNames(requests: HiringRequest[]) {
    const names = { ...hiringNames };
    for (const request of requests) {
      if (request.status === 'pending_owner' && !names[request.requestId]) {
        names[request.requestId] = request.candidateName;
      }
    }
    hiringNames = names;
  }

  async function reloadHiringRequests() {
    if (!companyId) return;
    const hiringRows = await listCompanyHiringRequests(companyId);
    hiringRequests = hiringRows;
    hiringLoadError = '';
    seedHiringNames(hiringRows);
  }

  async function requestHiring(report: CapacityReport) {
    if (busyId) return;
    busyId = `hiring-create-${report.reportId}`;
    error = '';
    notice = '';
    try {
      const created = await createHiringRequest(report.reportId);
      notice = `Requisição de contratação gerada para ${created.candidateName} (${created.positionName}). Nenhum agente foi criado: a decisão é do proprietário, no cartão abaixo.`;
      await reloadHiringRequests();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  async function decideHiring(request: HiringRequest, decision: HiringDecision) {
    if (busyId) return;
    busyId = `hiring-decide-${request.requestId}`;
    error = '';
    notice = '';
    try {
      const note = (hiringNotes[request.requestId] ?? '').trim();
      const name = (hiringNames[request.requestId] ?? '').trim();
      const decided = await decideHiringRequest(
        request.requestId,
        decision,
        note === '' ? null : note,
        decision === 'approve' && name !== '' ? name : null
      );
      notice =
        decided.status === 'hired'
          ? `Contratação aprovada: ${decided.hiredEmployeeName ?? decided.candidateName} entrou como ${decided.positionName}, com o modelo ${decided.proposedModelId}. O reporte original ficou preservado e ligado à requisição.`
          : decided.status === 'adjustments_requested'
            ? 'Ajustes solicitados. Nenhum agente foi criado e o reporte segue aberto para uma nova proposta.'
            : 'Contratação recusada. Nenhum agente foi criado e o reporte segue aberto.';
      await reloadHiringRequests();
      await reloadCapacityReports();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  async function reloadDelegations() {
    if (!companyId) return;
    delegations = await listCompanyDelegations(companyId);
    delegationLoadError = '';
  }

  function toggleRouteSkill(skillId: string, checked: boolean) {
    routeSkillIds = checked
      ? [...routeSkillIds, skillId]
      : routeSkillIds.filter((id) => id !== skillId);
    routeOutcome = null;
    routeError = '';
  }

  async function consultRoute() {
    if (busyId || !companyId || routeSkillIds.length === 0) return;
    busyId = 'route-demand';
    error = '';
    notice = '';
    routeError = '';
    try {
      const outcome = await routeDemand({
        companyId,
        departmentId: routeDepartmentId === '' ? null : routeDepartmentId,
        requiredSkillIds: routeSkillIds
      });
      routeOutcome = outcome;
      if (outcome.recommendedEmployeeId) {
        // Pré-seleciona o recomendado no formulário de delegação;
        // delegar continua exigindo a confirmação no formulário.
        delegationAssigneeId = outcome.recommendedEmployeeId;
        const recommended = outcome.candidates[0];
        notice = `Rota consultada: ${recommended.employeeName} é o recomendado (${recommended.operationalStateLabel}, ${routeLoadLabel(recommended)}) e já ficou pré-selecionado como especialista.`;
      }
    } catch (cause) {
      routeOutcome = null;
      routeError = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  async function submitDelegation() {
    if (busyId) return;
    busyId = 'delegation-create';
    error = '';
    notice = '';
    try {
      const created = await createDelegation({
        companyId,
        delegatorId: delegationDelegatorId,
        assigneeId: delegationAssigneeId,
        parentDelegationId: null,
        taskDescription: delegationTask.trim(),
        origin: delegationOrigin,
        requiresApproval: delegationRequiresApproval,
        idempotencyKey: `ui-${crypto.randomUUID()}`
      });
      notice = `Delegação registrada para ${created.assigneeName} (${created.stateLabel}). A autorização e os limites foram conferidos no backend.`;
      delegationTask = '';
      await reloadDelegations();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  async function actOnDelegation(
    delegation: ControlledDelegation,
    action: DelegationAction
  ) {
    if (busyId) return;
    busyId = `delegation-${action}-${delegation.delegationId}`;
    error = '';
    notice = '';
    try {
      const note = (delegationNotes[delegation.delegationId] ?? '').trim();
      const updated = await transitionDelegation(
        delegation.delegationId,
        action,
        note === '' ? null : note,
        action === 'complete' ? `ui-${crypto.randomUUID()}` : null
      );
      notice = `Delegação de ${updated.assigneeName}: ${updated.stateLabel}.`;
      delegationNotes = { ...delegationNotes, [delegation.delegationId]: '' };
      await reloadDelegations();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  async function loadDetail(employeeId: string) {
    const currentEpoch = ++epoch;
    selectedId = employeeId;
    history = [];
    responsibility = null;
    detailError = '';
    detailReason = '';
    detailDelegation = '';
    if (!employeeId) return;
    loadingDetail = true;
    try {
      const [historyResult, responsibilityResult] = await Promise.allSettled([
        employeeOperationalHistory(employeeId),
        employeeResponsibility(employeeId)
      ]);
      if (currentEpoch !== epoch) return;
      if (historyResult.status === 'fulfilled') {
        history = historyResult.value;
      } else {
        detailError = friendlyError(historyResult.reason);
      }
      if (responsibilityResult.status === 'fulfilled') {
        responsibility = responsibilityResult.value;
      } else if (!detailError) {
        detailError = friendlyError(responsibilityResult.reason);
      }
      const snapshot = snapshots.find((candidate) => candidate.employeeId === employeeId);
      detailDelegation = snapshot?.delegationId ?? '';
    } finally {
      if (currentEpoch === epoch) loadingDetail = false;
    }
  }

  async function refreshAfterTransition(employeeId: string) {
    const keepSelected = selectedId === employeeId;
    await loadPresence();
    if (keepSelected) await loadDetail(employeeId);
  }

  async function decideQueue(row: PresenceRow, target: 'working' | 'available') {
    if (busyId || !row.snapshot) return;
    const reason = (queueReasons[row.employee.id] ?? '').trim();
    if (!isValidTransitionReason(reason)) return;
    busyId = `queue-${row.employee.id}`;
    error = '';
    notice = '';
    try {
      const review = reviewsByEmployee.get(row.employee.id);
      if (review) {
        // Com resultado retido, a decisão é a da revisão: aprovar
        // entrega o conteúdo e grava o evento assinado; recusar
        // encerra sem entregar (issue #158).
        const decision = await decideExecutionReview(
          review.reviewId,
          target === 'working',
          reason
        );
        if (decision.state === 'approved') {
          deliveredByEmployee = {
            ...deliveredByEmployee,
            [row.employee.id]: reviewContentText(decision.deliveredContent)
          };
          notice = `Resultado de ${row.employee.name} aprovado e entregue.`;
        } else {
          notice = `Resultado de ${row.employee.name} recusado: nada foi entregue.`;
        }
      } else {
        await transitionEmployeeState(row.employee.id, {
          newState: target,
          reason,
          delegationId: row.snapshot.delegationId
        });
        notice =
          target === 'working'
            ? `Trabalho de ${row.employee.name} aprovado: ele voltou a trabalhar.`
            : `Trabalho de ${row.employee.name} recusado: ele voltou a ficar disponível.`;
      }
      await refreshAfterTransition(row.employee.id);
    } catch (cause) {
      // Revisão bloqueada por integridade: o backend encerra a
      // revisão pelo sistema, sem entrega, e devolve o erro do
      // encerramento — a fila é atualizada e o desfecho é avisado
      // como encerramento, não como falha da tela.
      if (reviewsByEmployee.get(row.employee.id)?.integrityBlocked) {
        await refreshAfterTransition(row.employee.id);
        notice = `Revisão de ${row.employee.name} encerrada sem entrega: conteúdo bloqueado por integridade.`;
      } else {
        error = friendlyError(cause);
      }
    } finally {
      busyId = '';
    }
  }

  async function runDetailAction(action: SupervisionAction) {
    if (busyId || !selectedRow?.snapshot || !action.enabled || !detailReasonValid) return;
    busyId = `action-${action.key}`;
    error = '';
    notice = '';
    try {
      const review = reviewsByEmployee.get(selectedRow.employee.id);
      if (review && (action.key === 'approve' || action.key === 'reject')) {
        const decision = await decideExecutionReview(
          review.reviewId,
          action.key === 'approve',
          detailReason.trim()
        );
        if (decision.state === 'approved') {
          deliveredByEmployee = {
            ...deliveredByEmployee,
            [selectedRow.employee.id]: reviewContentText(decision.deliveredContent)
          };
          notice = `Resultado de ${selectedRow.employee.name} aprovado e entregue.`;
        } else {
          notice = `Resultado de ${selectedRow.employee.name} recusado: nada foi entregue.`;
        }
      } else {
        await transitionEmployeeState(selectedRow.employee.id, {
          newState: action.target,
          reason: detailReason.trim(),
          // Com execução em andamento, o elo vigente é enviado como
          // está: ele não é editável e o backend preserva o vínculo
          // da entrada em qualquer decisão.
          delegationId: detailLink ?? (detailDelegation.trim() || null)
        });
        notice = `${selectedRow.employee.name} agora está ${STATE_LABELS[action.target].toLowerCase()}. A mudança ficou registrada no histórico.`;
      }
      await refreshAfterTransition(selectedRow.employee.id);
    } catch (cause) {
      if (reviewsByEmployee.get(selectedRow.employee.id)?.integrityBlocked) {
        await refreshAfterTransition(selectedRow.employee.id);
        notice = `Revisão de ${selectedRow.employee.name} encerrada sem entrega: conteúdo bloqueado por integridade.`;
      } else {
        error = friendlyError(cause);
      }
    } finally {
      busyId = '';
    }
  }

  async function registerInitialState(row: PresenceRow) {
    if (busyId) return;
    busyId = `initial-${row.employee.id}`;
    error = '';
    notice = '';
    try {
      const snapshot = await employeeOperationalState(row.employee.id);
      notice = `Estado inicial de ${row.employee.name} registrado a partir do cadastro: ${STATE_LABELS[snapshot.state].toLowerCase()}.`;
      await refreshAfterTransition(row.employee.id);
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      busyId = '';
    }
  }

  onMount(() => void loadBase());
</script>

<Card title="Supervisão e estados">
  {#snippet badge()}
    {#if queue.length > 0}
      <Badge>{queue.length} aguardando aprovação</Badge>
    {/if}
  {/snippet}
  <p class="meta">
    Presença operacional da equipe: quem está disponível, trabalhando, aguardando a sua
    aprovação, suspenso ou desligado. Toda mudança de estado exige um motivo e fica registrada
    no histórico do funcionário.
  </p>

  <label for="supervision-company">Empresa</label>
  <select
    id="supervision-company"
    bind:value={companyId}
    onchange={() => void loadPresence()}
    disabled={loadingBase || companies.length === 0}
  >
    <option value="">Selecione uma empresa</option>
    {#each companies as company (company.id)}
      <option value={company.id}>{company.name}</option>
    {/each}
  </select>
  {#if loadingBase}
    <p class="meta">Carregando empresas e funcionários…</p>
  {:else if companies.length === 0}
    <p class="meta">Nenhuma empresa cadastrada ainda.</p>
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}

  {#if companyId}
    <h3>Presença da equipe</h3>
    {#if loadingPresence}
      <p class="meta">Carregando estados…</p>
    {:else if rows.length === 0}
      <p class="empty">Nenhum funcionário nesta empresa ainda.</p>
    {:else}
      <ul class="rows">
        {#each rows as row (row.employee.id)}
          <li class="row" class:selected={selectedId === row.employee.id}>
            <div class="row-main">
              <strong>{row.employee.name}</strong>
              <span class="meta">
                {row.employee.position} · {row.employee.department}
              </span>
              <span class="meta">
                Cadastro {row.employee.active ? 'ativo' : 'inativo'}
                {#if row.snapshot}
                  · neste estado desde {formatInstant(row.snapshot.stateSince)}
                {/if}
              </span>
              {#if row.snapshot && !row.snapshot.cadastralActive && row.snapshot.state !== 'terminated'}
                <span class="meta">
                  Cadastro inativo: o estado operacional segue registrado; desligue para
                  encerrá-lo.
                </span>
              {/if}
            </div>
            <div class="row-side">
              {#if row.snapshot}
                <Badge tone={presenceTone(row.snapshot)}>
                  {STATE_LABELS[row.snapshot.state]}
                </Badge>
                {#if reviewsByEmployee.has(row.employee.id)}
                  <Badge>Resultado aguardando revisão</Badge>
                {/if}
                {#if !row.snapshot.cadastralActive}
                  <Badge>Cadastro inativo</Badge>
                {/if}
                <Button
                  variant="secondary"
                  onclick={() => void loadDetail(row.employee.id)}
                  disabled={busyId !== ''}
                >
                  Detalhes
                </Button>
              {:else}
                <Badge>Sem estado registrado</Badge>
                <Button
                  variant="secondary"
                  onclick={() => void registerInitialState(row)}
                  disabled={busyId !== ''}
                >
                  Registrar estado inicial
                </Button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
      <p class="meta">
        Funcionários de cadastros antigos podem aparecer sem estado: o registro inicial deriva
        do cadastro (ativo vira disponível, inativo vira desligado), sem inventar histórico.
      </p>
    {/if}

    <h3>Fila aguardando aprovação</h3>
    {#if queue.length === 0}
      <p class="empty">Ninguém aguardando aprovação agora.</p>
    {:else}
      {#each queue as row (row.employee.id)}
        <article class="entry">
          <div class="entry-head">
            <strong>{row.employee.name}</strong>
            <Badge>Aguardando aprovação</Badge>
          </div>
          <p class="meta">
            Quem responde:
            {queueResponsibility[row.employee.id]
              ? responsibleLabel(queueResponsibility[row.employee.id])
              : 'consultando a cadeia…'}
            {#if row.snapshot?.delegationId}
              · delegação {shortId(row.snapshot.delegationId)}
            {/if}
            · aguardando desde {row.snapshot ? formatInstant(row.snapshot.stateSince) : ''}
          </p>
          {#if reviewsByEmployee.get(row.employee.id)}
            {@const review = reviewsByEmployee.get(row.employee.id)}
            <p class="meta">
              Resultado aguardando revisão desde {formatInstant(review?.createdAt ?? '')} — ele
              só é entregue após a sua aprovação.
            </p>
            {#if review?.integrityBlocked}
              <p class="error" role="alert">
                Conteúdo retido bloqueado por integridade: o resultado guardado não confere com o
                registro da retenção e nunca será entregue. Encerre a revisão sem entrega para
                liberar o funcionário; as demais revisões da fila não são afetadas.
              </p>
            {:else}
              <pre class="review-content">{reviewContentText(review?.content)}</pre>
            {/if}
          {/if}
          <label for="queue-reason-{row.employee.id}">
            Motivo da decisão (obrigatório, fica registrado)
          </label>
          <input
            id="queue-reason-{row.employee.id}"
            type="text"
            bind:value={queueReasons[row.employee.id]}
            placeholder="Ex.: revisei a entrega e está de acordo com o pedido"
            disabled={busyId !== ''}
          />
          <div class="actions">
            <Button
              onclick={() => void decideQueue(row, 'working')}
              disabled={busyId !== '' ||
                reviewsByEmployee.get(row.employee.id)?.integrityBlocked === true ||
                !isValidTransitionReason(queueReasons[row.employee.id] ?? '')}
            >
              Aprovar e retomar o trabalho
            </Button>
            <Button
              variant="secondary"
              onclick={() => void decideQueue(row, 'available')}
              disabled={busyId !== '' ||
                !isValidTransitionReason(queueReasons[row.employee.id] ?? '')}
            >
              {reviewsByEmployee.get(row.employee.id)?.integrityBlocked
                ? 'Encerrar sem entrega'
                : 'Recusar e liberar'}
            </Button>
          </div>
        </article>
      {/each}
    {/if}


    <h3>Reportes de incapacidade</h3>
    <p class="meta">
      Quando um funcionário não consegue concluir uma tarefa, o reporte preserva a tarefa e o
      contexto e escala ao supervisor hierárquico resolvido pela cadeia real. Falha técnica
      transitória (provedor, rede, limite de taxa) é outra classe: vira nova tentativa com
      espera e nunca fundamenta proposta de contratação.
    </p>
    {#if capacityLoadError}
      <p class="error" role="alert">{capacityLoadError}</p>
    {/if}

    <article class="entry">
      <div class="entry-head"><strong>Registrar reporte</strong></div>
      <label for="capacity-employee">Funcionário que não conseguiu concluir</label>
      <select id="capacity-employee" bind:value={capacityEmployeeId} disabled={busyId !== ''}>
        <option value="">Selecione um funcionário</option>
        {#each companyEmployees.filter((employee) => employee.active) as employee (employee.id)}
          <option value={employee.id}>{employee.name} · {employee.position}</option>
        {/each}
      </select>
      <label for="capacity-task">Tarefa preservada (identificador)</label>
      <input
        id="capacity-task"
        type="text"
        bind:value={capacityTaskId}
        placeholder="Ex.: tarefa-42"
        disabled={busyId !== ''}
      />
      <label for="capacity-reason">Motivo</label>
      <select id="capacity-reason" bind:value={capacityReason} disabled={busyId !== ''}>
        {#each CAPACITY_REASONS as reason (reason.code)}
          <option value={reason.code}>{reason.label}</option>
        {/each}
      </select>
      {#if capacityReason === 'technical_failure'}
        <p class="meta">
          Falha transitória: o reporte fica como nova tentativa com espera e não gera proposta
          de contratação.
        </p>
      {/if}
      <label for="capacity-context">Contexto da impossibilidade</label>
      <textarea
        id="capacity-context"
        bind:value={capacityContext}
        rows="3"
        placeholder="Ex.: a tarefa exige análise fiscal e não tenho essa habilidade vinculada"
        disabled={busyId !== ''}
      ></textarea>
      <label for="capacity-evidence">Evidências curtas (uma por linha, opcional)</label>
      <textarea
        id="capacity-evidence"
        bind:value={capacityEvidence}
        rows="2"
        placeholder="Ex.: habilidade fiscal ausente no vínculo"
        disabled={busyId !== ''}
      ></textarea>
      <div class="actions">
        <Button
          onclick={() => void submitCapacityReport()}
          disabled={busyId !== '' || !capacityFormValid}
        >
          Registrar reporte
        </Button>
      </div>
      {#if !capacityFormValid}
        <p class="meta">
          Selecione o funcionário, identifique a tarefa e descreva o contexto com pelo menos 10
          caracteres. O supervisor é resolvido pelo sistema, não escolhido aqui.
        </p>
      {/if}
    </article>

    {#if openCapacityReports.length === 0}
      <p class="empty">Nenhum reporte de incapacidade aberto agora.</p>
    {:else}
      {#each openCapacityReports as report (report.reportId)}
        <article class="entry">
          <div class="entry-head">
            <strong>{report.employeeName}</strong>
            <Badge>{report.reasonLabel}</Badge>
            <Badge>
              {report.handling === 'transient_retry'
                ? 'Nova tentativa com espera'
                : 'Escalado ao supervisor'}
            </Badge>
          </div>
          <p class="meta">
            {capacityResponsibleLabel(report)} · tarefa {report.taskId} · registrado em
            {formatInstant(report.createdAt)}
          </p>
          <p class="content">{report.contextSummary}</p>
          {#if report.evidence.length > 0}
            <ul class="evidence">
              {#each report.evidence as item, index (index)}
                <li>{item}</li>
              {/each}
            </ul>
          {/if}
          <label for="capacity-resolution-{report.reportId}">Resolução</label>
          <select
            id="capacity-resolution-{report.reportId}"
            bind:value={resolutionChoices[report.reportId]}
            disabled={busyId !== ''}
          >
            {#each capacityResolutionOptions(report.handling) as option (option.code)}
              <option value={option.code}>{option.label}</option>
            {/each}
          </select>
          {#if resolutionChoices[report.reportId] === 'hiring_requested'}
            <p class="meta">
              Isso registra só o fundamento. Nenhum funcionário é criado aqui: a requisição e a
              aprovação do proprietário são a etapa seguinte.
            </p>
          {/if}
          <label for="capacity-note-{report.reportId}">Nota da resolução (opcional)</label>
          <input
            id="capacity-note-{report.reportId}"
            type="text"
            bind:value={resolutionNotes[report.reportId]}
            placeholder="Ex.: sem cobertura na equipe para essa competência"
            disabled={busyId !== ''}
          />
          <div class="actions">
            <Button
              onclick={() => void resolveCapacity(report)}
              disabled={busyId !== ''}
            >
              Resolver reporte
            </Button>
            {#if report.handling === 'escalated_to_supervisor'}
              <Button
                onclick={() => void requestHiring(report)}
                disabled={busyId !== ''}
              >
                Gerar requisição de contratação
              </Button>
            {/if}
          </div>
        </article>
      {/each}
    {/if}

    {#if resolvedCapacityReports.length > 0}
      <h4>Reportes resolvidos</h4>
      <ul class="rows">
        {#each resolvedCapacityReports as report (report.reportId)}
          <li class="row">
            <div class="row-main">
              <strong>{report.employeeName}</strong>
              <span class="meta">
                {report.reasonLabel} · tarefa {report.taskId} ·
                {report.resolutionCode
                  ? CAPACITY_RESOLUTION_LABELS[report.resolutionCode]
                  : 'resolvido'}
                {#if report.resolvedAt}
                  · em {formatInstant(report.resolvedAt)}
                {/if}
              </span>
              {#if report.resolutionNote}
                <span class="meta">{report.resolutionNote}</span>
              {/if}
            </div>
            <Badge tone="ok">Resolvido</Badge>
          </li>
        {/each}
      </ul>
    {/if}


    <h3>Delegações controladas</h3>
    <p class="meta">
      A Tina coordenadora delega para um funcionário especialista ativo da mesma
      empresa, com aprovação, limites de profundidade e de autoridade e trilha
      legível. O contexto do delegado nunca é o do proprietário.
    </p>
    {#if delegationLoadError}
      <p class="error" role="alert">{delegationLoadError}</p>
    {/if}
    <h4>Consultar rota da demanda</h4>
    <p class="meta">
      Escolha as habilidades que a demanda exige: a Tina lista quem desta empresa
      tem todas publicadas e vinculadas e está apto agora, desempatando pela
      menor carga de delegações abertas. Consultar não cria delegação; o
      recomendado só fica pré-selecionado no formulário abaixo.
    </p>
    {#if routeSkillOptions.length === 0}
      <p class="empty">
        Nenhuma habilidade publicada nesta empresa ainda. Publique uma na
        biblioteca de habilidades para consultar a rota.
      </p>
    {:else}
      {#each routeSkillOptions as skill (skill.skill_id)}
        <label for="route-skill-{skill.skill_id}">
          <input
            id="route-skill-{skill.skill_id}"
            type="checkbox"
            checked={routeSkillIds.includes(skill.skill_id)}
            onchange={(event) =>
              toggleRouteSkill(skill.skill_id, event.currentTarget.checked)}
            disabled={busyId !== ''}
          />
          {skill.name} (versão {skill.version})
        </label>
      {/each}
    {/if}
    <label for="route-department">Departamento (opcional)</label>
    <select id="route-department" bind:value={routeDepartmentId} disabled={busyId !== ''}>
      <option value="">Todos os departamentos</option>
      {#each routeDepartmentOptions as department (department.id)}
        <option value={department.id}>{department.name}</option>
      {/each}
    </select>
    <div class="actions">
      <Button
        variant="secondary"
        onclick={() => void consultRoute()}
        disabled={busyId !== '' || routeSkillIds.length === 0}
      >
        Consultar rota
      </Button>
    </div>
    {#if routeError}
      <p class="error" role="alert">{routeError}</p>
    {/if}
    {#if routeOutcome}
      {#if routeOutcome.noCandidateReason}
        <p class="notice" role="status">{routeOutcome.noCandidateReason}</p>
      {:else}
        <ul class="rows">
          {#each routeOutcome.candidates as candidate, index (candidate.employeeId)}
            <li class="row" class:selected={delegationAssigneeId === candidate.employeeId}>
              <div class="row-main">
                <strong>
                  {candidate.employeeName}
                  {#if index === 0}· recomendado{/if}
                </strong>
                <span class="meta">
                  {candidate.positionName} · {candidate.departmentName} ·
                  {candidate.operationalStateLabel} · {routeLoadLabel(candidate)}
                  {#if candidate.supervisorName}
                    · supervisor {candidate.supervisorName}
                  {/if}
                </span>
                <span class="meta">
                  {candidate.matchedSkills
                    .map((skill) => `${skill.name} v${skill.version}`)
                    .join(', ')}
                </span>
              </div>
              <div class="row-side">
                <Badge tone={index === 0 ? 'ok' : 'default'}>
                  {candidate.operationalStateLabel}
                </Badge>
                <Button
                  variant="secondary"
                  onclick={() => (delegationAssigneeId = candidate.employeeId)}
                  disabled={busyId !== ''}
                >
                  Usar na delegação
                </Button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    {/if}
    <label for="delegation-delegator">Quem delega</label>
    <select id="delegation-delegator" bind:value={delegationDelegatorId} disabled={busyId !== ''}>
      <option value="">Selecione</option>
      {#each companyEmployees.filter((employee) => employee.active) as employee (employee.id)}
        <option value={employee.id}>{employee.name}</option>
      {/each}
    </select>
    <label for="delegation-assignee">Funcionário especialista</label>
    <select id="delegation-assignee" bind:value={delegationAssigneeId} disabled={busyId !== ''}>
      <option value="">Selecione</option>
      {#each companyEmployees.filter((employee) => employee.active) as employee (employee.id)}
        <option value={employee.id}>{employee.name}</option>
      {/each}
    </select>
    <label for="delegation-origin">Origem</label>
    <select id="delegation-origin" bind:value={delegationOrigin} disabled={busyId !== ''}>
      <option value="tina">Tina coordenadora</option>
      <option value="supervisor">Supervisor</option>
    </select>
    <label for="delegation-task">Tarefa delegada</label>
    <input
      id="delegation-task"
      type="text"
      bind:value={delegationTask}
      placeholder="Ex.: revisar o relatório mensal e resumir os desvios"
      disabled={busyId !== ''}
    />
    <label for="delegation-approval">
      <input
        id="delegation-approval"
        type="checkbox"
        bind:checked={delegationRequiresApproval}
        disabled={busyId !== ''}
      />
      Exige aprovação antes de executar
    </label>
    <div class="actions">
      <Button
        onclick={() => void submitDelegation()}
        disabled={busyId !== '' ||
          delegationDelegatorId === '' ||
          delegationAssigneeId === '' ||
          delegationDelegatorId === delegationAssigneeId ||
          delegationTask.trim() === ''}
      >
        Registrar delegação
      </Button>
    </div>
    {#if delegations.length === 0}
      <p class="empty">Nenhuma delegação controlada nesta empresa ainda.</p>
    {:else}
      {#each delegations as delegation (delegation.delegationId)}
        <article class="entry">
          <div class="entry-head">
            <strong>{delegation.assigneeName}</strong>
            <Badge>{delegation.stateLabel}</Badge>
            <Badge>{delegation.originLabel}</Badge>
          </div>
          <p class="meta">
            de {delegation.delegatorName} · profundidade {delegation.depth} · teto de
            autoridade {delegation.authorityCeiling}
            {#if delegation.requiresApproval}· exige aprovação{/if}
          </p>
          <p class="content">{delegation.taskDescription}</p>
          {#if delegation.resultSummary}
            <p class="meta">Resultado: {delegation.resultSummary}</p>
          {/if}
          {#if delegation.failureReason}
            <p class="meta">Falha: {delegation.failureReason}</p>
          {/if}
          <ul class="rows">
            {#each delegation.events as event, index (index)}
              <li class="row">
                <div class="row-main">
                  <span class="meta">
                    {event.fromStateLabel ? `${event.fromStateLabel} → ` : ''}{event.toStateLabel}
                    {#if event.note}· {event.note}{/if}
                  </span>
                </div>
              </li>
            {/each}
          </ul>
          {#if delegationActions(delegation).length > 0}
            <label for="delegation-note-{delegation.delegationId}">
              Nota, resumo do resultado ou motivo
            </label>
            <input
              id="delegation-note-{delegation.delegationId}"
              type="text"
              bind:value={delegationNotes[delegation.delegationId]}
              disabled={busyId !== ''}
            />
            <div class="actions">
              {#each delegationActions(delegation) as action (action)}
                <Button
                  onclick={() => void actOnDelegation(delegation, action)}
                  disabled={busyId !== ''}
                >
                  {DELEGATION_ACTION_LABELS[action]}
                </Button>
              {/each}
            </div>
          {/if}
        </article>
      {/each}
    {/if}

    <h3>Contratação por aprovação do proprietário</h3>
    <p class="meta">
      A partir de um reporte escalado, a Tina monta um candidato fictício brasileiro com
      currículo funcional fictício, justificativa e modelo NVIDIA NIM pelo perfil do cargo.
      Só o proprietário decide: até a aprovação, nenhum agente operacional, ferramenta ou
      custo é criado.
    </p>
    {#if hiringLoadError}
      <p class="error" role="alert">{hiringLoadError}</p>
    {/if}
    {#if pendingHiringRequests.length === 0}
      <p class="empty">Nenhuma requisição de contratação aguardando decisão agora.</p>
    {:else}
      {#each pendingHiringRequests as request (request.requestId)}
        <article class="entry">
          <div class="entry-head">
            <strong>{request.candidateName}</strong>
            <Badge>{request.positionName}</Badge>
            <Badge>{request.statusLabel}</Badge>
          </div>
          <p class="meta">
            {request.companyName} · {request.departmentName} ·
            {request.supervisorName
              ? `supervisor: ${request.supervisorName}`
              : 'sem supervisor elegível (responsabilidade do proprietário)'} ·
            reporte de {request.reporterName} · tarefa {request.originatingTaskId}
          </p>
          <p class="content">{request.businessJustification}</p>
          <p class="meta">
            Currículo funcional fictício: {request.candidateCv.nature ??
              'personagem de IA; não é uma pessoa real'}.
            {request.candidateCv.experience ?? ''}
          </p>
          {#if request.candidateCv.responsibilities}
            <p class="content">{request.candidateCv.responsibilities}</p>
          {/if}
          <p class="meta">Competências propostas: {request.proposedCompetencies.join('; ')}</p>
          <p class="meta">Modelo NVIDIA NIM pelo perfil do cargo: {request.proposedModelId}</p>
          <p class="meta">{request.modelJustification}</p>
          <p class="meta">Permissões propostas: {request.proposedPermissions.join('; ')}</p>
          <label for="hiring-name-{request.requestId}">Nome do candidato (editável na aprovação)</label>
          <input
            id="hiring-name-{request.requestId}"
            type="text"
            bind:value={hiringNames[request.requestId]}
            disabled={busyId !== ''}
          />
          <label for="hiring-note-{request.requestId}">Nota da decisão (opcional)</label>
          <input
            id="hiring-note-{request.requestId}"
            type="text"
            bind:value={hiringNotes[request.requestId]}
            placeholder="Ex.: ajustar o recorte do cargo antes de contratar"
            disabled={busyId !== ''}
          />
          <div class="actions">
            <Button
              onclick={() => void decideHiring(request, 'approve')}
              disabled={busyId !== ''}
            >
              {HIRING_DECISION_LABELS.approve}
            </Button>
            <Button
              onclick={() => void decideHiring(request, 'request_adjustments')}
              disabled={busyId !== ''}
            >
              {HIRING_DECISION_LABELS.request_adjustments}
            </Button>
            <Button
              onclick={() => void decideHiring(request, 'reject')}
              disabled={busyId !== ''}
            >
              {HIRING_DECISION_LABELS.reject}
            </Button>
          </div>
        </article>
      {/each}
    {/if}
    {#if decidedHiringRequests.length > 0}
      <h4>Requisições decididas</h4>
      <ul class="rows">
        {#each decidedHiringRequests as request (request.requestId)}
          <li class="row">
            <div class="row-main">
              <strong>{request.hiredEmployeeName ?? request.candidateName}</strong>
              <span class="meta">
                {request.positionName} · {request.statusLabel} · modelo
                {request.proposedModelId}
                {#if request.decisionNote}
                  · {request.decisionNote}
                {/if}
              </span>
            </div>
            <Badge tone={request.status === 'hired' ? 'ok' : 'default'}>
              {request.statusLabel}
            </Badge>
          </li>
        {/each}
      </ul>
    {/if}

    {#each Object.entries(deliveredByEmployee) as [employeeId, text] (employeeId)}
      <article class="entry">
        <div class="entry-head">
          <strong>Resultado entregue</strong>
          <Badge tone="ok">Aprovado</Badge>
        </div>
        <pre class="review-content">{text}</pre>
      </article>
    {/each}

    {#if selectedRow}
      <h3>Detalhe de {selectedRow.employee.name}</h3>
      {#if loadingDetail}
        <p class="meta">Carregando histórico e cadeia de responsabilidade…</p>
      {:else}
        {#if detailError}<p class="error" role="alert">{detailError}</p>{/if}

        {#if selectedRow.snapshot}
          <p class="meta">
            Estado atual: <strong>{STATE_LABELS[selectedRow.snapshot.state]}</strong> ·
            cadastro {selectedRow.snapshot.cadastralActive ? 'ativo' : 'inativo'} · desde
            {formatInstant(selectedRow.snapshot.stateSince)}
          </p>
          {#if !selectedRow.snapshot.cadastralActive && selectedRow.snapshot.state !== 'terminated'}
            <p class="meta">
              Cadastro inativo: ele não pode entrar em estados ativos; desligue para encerrar
              o estado operacional.
            </p>
          {/if}

          <label for="detail-reason">Motivo da mudança (obrigatório)</label>
          <input
            id="detail-reason"
            type="text"
            bind:value={detailReason}
            placeholder="Ex.: suspensão temporária enquanto revisamos o acesso"
            disabled={busyId !== ''}
          />
          {#if detailLink}
            <p class="meta">
              Delegação vinculada: <strong>{shortId(detailLink)}</strong> — elo da execução
              em andamento, mantido automaticamente na decisão.
            </p>
          {:else}
            <label for="detail-delegation">Delegação vinculada (opcional)</label>
            <input
              id="detail-delegation"
              type="text"
              bind:value={detailDelegation}
              placeholder="Identificador da delegação em revisão, quando houver"
              disabled={busyId !== ''}
            />
          {/if}
          <div class="actions">
            {#each supervisionActions(selectedRow.snapshot.state, selectedRow.snapshot.cadastralActive) as action (action.key)}
              <span class="action-cell">
                <Button
                  variant={action.key === 'approve' ? 'primary' : 'secondary'}
                  onclick={() => void runDetailAction(action)}
                  disabled={!action.enabled || !detailReasonValid || busyId !== ''}
                >
                  {action.label}
                </Button>
                {#if !action.enabled}
                  <span class="hint">{action.hint}</span>
                {/if}
              </span>
            {/each}
          </div>
          {#if !detailReasonValid}
            <p class="meta">Digite o motivo para liberar as ações: ele fica registrado no histórico.</p>
          {/if}
        {:else}
          <p class="meta">
            Este funcionário ainda não tem estado operacional registrado. Registre o estado
            inicial na lista de presença para começar a supervisão.
          </p>
        {/if}

        <h4>Quem responde por {selectedRow.employee.name}</h4>
        {#if responsibility}
          <p class="meta">
            Responsável agora: <strong>{responsibleLabel(responsibility)}</strong>
            {#if !responsibility.responsibleEmployeeId}
              (nenhum superior pode responder neste momento, então a responsabilidade é sua)
            {/if}
          </p>
          {#if responsibility.chain.length === 0}
            <p class="empty">Sem superiores na cadeia: você responde diretamente.</p>
          {:else}
            <ol class="chain">
              {#each responsibility.chain as link (link.employeeId)}
                <li>
                  <strong>{link.name}</strong>
                  <span class="meta">
                    {link.depth === 1 ? 'superior direto' : `nível ${link.depth} da cadeia`} ·
                    {STATE_LABELS[link.state]} · cadastro {link.cadastralActive ? 'ativo' : 'inativo'} ·
                    {link.eligible ? 'pode responder agora' : 'não pode responder agora'}
                  </span>
                  {#if responsibility.responsibleEmployeeId === link.employeeId}
                    <Badge tone="ok">Responde agora</Badge>
                  {/if}
                </li>
              {/each}
            </ol>
          {/if}
        {:else if !detailError}
          <p class="meta">Cadeia de responsabilidade indisponível no momento.</p>
        {/if}

        <h4>Histórico de transições</h4>
        {#if history.length === 0}
          <p class="empty">Nenhuma transição registrada ainda.</p>
        {:else}
          <ol class="history">
            {#each [...history].reverse() as transition, index (index)}
              <li>
                <div class="entry-head">
                  <Badge>
                    {transition.previousState
                      ? STATE_LABELS[transition.previousState]
                      : 'Registro inicial'}
                    → {STATE_LABELS[transition.newState]}
                  </Badge>
                  <span class="meta">{formatInstant(transition.occurredAt)}</span>
                </div>
                <p class="content">{transition.reason}</p>
                <p class="meta">
                  Origem: {ORIGIN_LABELS[transition.origin]} · por
                  {transitionActorLabel(transition, nameById)} · responsável:
                  {transitionResponsibleLabel(transition, nameById)}
                  {#if transition.delegationId}
                    · delegação {shortId(transition.delegationId)}
                  {/if}
                </p>
              </li>
            {/each}
          </ol>
        {/if}
      {/if}
    {/if}
  {/if}
</Card>

<style>
  h3 {
    margin: 0.5rem 0 0;
    color: var(--tina-text);
    font-size: 1rem;
  }
  h4 {
    margin: 0.5rem 0 0;
    color: var(--tina-text);
    font-size: 0.92rem;
  }
  label {
    font-size: 0.85rem;
    font-weight: 600;
    color: var(--tina-text);
  }
  select,
  input,
  textarea {
    padding: 0.55rem 0.75rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    color: var(--tina-text);
    font: inherit;
    font-size: 0.9rem;
  }
  .meta {
    margin: 0;
    font-size: 0.85rem;
    color: var(--tina-text-muted);
  }
  .empty {
    margin: 0;
    color: var(--tina-text-muted);
    font-style: italic;
  }
  .error {
    margin: 0;
    color: var(--tina-pink-deep);
    font-weight: 600;
  }
  .notice {
    margin: 0;
    color: var(--tina-pink-deep);
  }
  .rows {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.75rem;
    padding: 0.75rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
  }
  .row.selected {
    border-color: var(--tina-border-strong);
    background: var(--tina-surface-tint);
  }
  .row-main {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
    color: var(--tina-text);
  }
  .row-side {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 0.4rem;
  }
  .entry {
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    padding: 0.85rem;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    background: var(--tina-surface-tint);
  }
  .entry-head {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: wrap;
    color: var(--tina-text);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
  .action-cell {
    display: inline-flex;
    flex-direction: column;
    gap: 0.2rem;
    max-width: 11rem;
  }
  .hint {
    font-size: 0.72rem;
    color: var(--tina-text-muted);
  }
  .chain,
  .history {
    margin: 0;
    padding-left: 1.2rem;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
    color: var(--tina-text);
  }
  .content {
    margin: 0.2rem 0;
    color: var(--tina-text);
  }
  .evidence {
    margin: 0;
    padding-left: 1.2rem;
    color: var(--tina-text);
    font-size: 0.88rem;
  }
  .review-content {
    margin: 0;
    padding: 0.65rem 0.75rem;
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    color: var(--tina-text);
    font: inherit;
    font-size: 0.88rem;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 16rem;
    overflow-y: auto;
  }
</style>
