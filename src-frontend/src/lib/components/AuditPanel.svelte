<script lang="ts">
  import { onMount } from 'svelte';
  import Card from './Card.svelte';
  import Badge from './Badge.svelte';
  import Button from './Button.svelte';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';
  import {
    AUDIT_OUTCOME_LABELS,
    auditActionLabel,
    auditExecutorLabel,
    auditPersonLabel,
    auditResourceLabel,
    formatInstant,
    listAgentAuditEvents,
    listEmployees,
    shortId,
    verificationMessage,
    verifyAgentAuditHistory,
    type AuditEventRecord,
    type AuditHistoryVerification,
    type AuditOutcome
  } from '$lib/supervision';

  let employees = $state<EmployeeDirectoryEntry[]>([]);
  let employeeId = $state('');
  let loadingEmployees = $state(true);

  let outcome = $state<'' | AuditOutcome>('');
  let occurredFrom = $state('');
  let occurredTo = $state('');
  let events = $state<AuditEventRecord[]>([]);
  let loading = $state(false);
  let queried = $state(false);

  let verification = $state<AuditHistoryVerification | null>(null);
  let verifying = $state(false);

  let error = $state('');
  let epoch = 0;
  const chosen = $derived(employees.find((employee) => employee.id === employeeId));
  const nameById = $derived(
    new Map(employees.map((employee) => [employee.id, employee.name]))
  );
  const periodValid = $derived(
    occurredFrom === '' || occurredTo === '' || occurredTo >= occurredFrom
  );

  function friendlyError(cause: unknown): string {
    const message = cause instanceof Error ? cause.message : String(cause);
    return message.trim() || 'Algo deu errado. Tente novamente.';
  }

  function outcomeTone(event: AuditEventRecord): 'ok' | 'default' {
    return event.outcome === 'executed' ? 'ok' : 'default';
  }

  async function loadEmployees() {
    loadingEmployees = true;
    try {
      employees = await listEmployees();
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      loadingEmployees = false;
    }
  }

  async function loadEvents() {
    const currentEpoch = ++epoch;
    events = [];
    verification = null;
    queried = false;
    if (!employeeId) return;
    loading = true;
    error = '';
    try {
      const rows = await listAgentAuditEvents(employeeId, {
        outcome: outcome || null,
        occurredFrom: occurredFrom || null,
        occurredTo: occurredTo || null,
        limit: 100
      });
      if (currentEpoch !== epoch) return;
      events = rows;
      queried = true;
    } catch (cause) {
      if (currentEpoch === epoch) error = friendlyError(cause);
    } finally {
      if (currentEpoch === epoch) loading = false;
    }
  }

  async function verify() {
    if (!employeeId || verifying) return;
    verifying = true;
    error = '';
    try {
      verification = await verifyAgentAuditHistory(employeeId);
    } catch (cause) {
      error = friendlyError(cause);
    } finally {
      verifying = false;
    }
  }

  onMount(() => void loadEmployees());
</script>

<Card title="Auditoria de agentes">
  {#snippet badge()}
    {#if queried}
      <Badge tone={events.length > 0 ? 'ok' : 'default'}>{events.length}</Badge>
    {/if}
  {/snippet}
  <p class="meta">
    Eventos assinados das ações de cada funcionário: o que foi executado, negado ou falhou,
    com o motivo registrado. O histórico guarda só resumos minimizados (digests) — nenhum
    segredo ou conteúdo bruto aparece aqui.
  </p>

  <label for="audit-employee">Funcionário</label>
  <select
    id="audit-employee"
    bind:value={employeeId}
    onchange={() => void loadEvents()}
    disabled={loadingEmployees}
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
  {#if loadingEmployees}
    <p class="meta">Carregando funcionários…</p>
  {:else if employees.length === 0}
    <p class="meta">Nenhum funcionário cadastrado ainda.</p>
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if chosen}
    <div class="filters">
      <span class="field">
        <label for="audit-outcome">Resultado</label>
        <select id="audit-outcome" bind:value={outcome} disabled={loading}>
          <option value="">Todos os resultados</option>
          {#each Object.entries(AUDIT_OUTCOME_LABELS) as [value, label] (value)}
            <option {value}>{label}</option>
          {/each}
        </select>
      </span>
      <span class="field">
        <label for="audit-from">De</label>
        <input id="audit-from" type="date" bind:value={occurredFrom} disabled={loading} />
      </span>
      <span class="field">
        <label for="audit-to">Até</label>
        <input id="audit-to" type="date" bind:value={occurredTo} disabled={loading} />
      </span>
      <Button onclick={() => void loadEvents()} disabled={loading || !periodValid}>
        Consultar
      </Button>
    </div>
    {#if !periodValid}
      <p class="meta">O período está invertido: a data final é anterior à inicial.</p>
    {/if}

    <div class="verify-row">
      <Button variant="secondary" onclick={() => void verify()} disabled={verifying}>
        {verifying ? 'Verificando…' : 'Verificar integridade do histórico'}
      </Button>
      {#if verification}
        <p class="verify-result" role="status">
          <Badge tone={verification.valid ? 'ok' : 'default'}>
            {verification.valid ? 'Íntegra' : 'Divergência encontrada'}
          </Badge>
          {verificationMessage(verification)}
        </p>
      {/if}
    </div>

    {#if loading}
      <p class="meta">Consultando eventos…</p>
    {:else if queried && events.length === 0}
      <p class="empty">
        Nenhum evento de auditoria para {chosen.name} neste recorte. Recusas e falhas também
        viram eventos assinados, então a ausência aqui significa que nada foi registrado no
        período.
      </p>
    {:else if events.length > 0}
      <ol class="events">
        {#each events as event (event.id)}
          <li class="event">
            <div class="entry-head">
              <Badge tone={outcomeTone(event)}>{AUDIT_OUTCOME_LABELS[event.outcome]}</Badge>
              <strong>{auditActionLabel(event.action)}</strong>
              <span class="meta">{formatInstant(event.occurredAt)}</span>
            </div>
            {#if event.reason}
              <p class="content">{event.reason}</p>
            {/if}
            <p class="meta">
              Executor: {auditExecutorLabel(event, nameById, chosen.name)} · tarefa
              {shortId(event.taskId)} · modelo {event.modelId} ({event.modelVersion}) ·
              recurso {auditResourceLabel(event.resourceType)} {shortId(event.resourceId)}
            </p>
            <p class="meta">
              Solicitante: {auditPersonLabel(event.requesterId, nameById)}
              {#if event.delegatorId}
                · delegante: {auditPersonLabel(event.delegatorId, nameById)}
              {/if}
              {#if event.reviewerId}
                · revisor: {auditPersonLabel(event.reviewerId, nameById)}
              {/if}
            </p>
          </li>
        {/each}
      </ol>
      <p class="meta">
        Mostrando até 100 eventos, do mais recente ao mais antigo. Use o período e o resultado
        para recortar a consulta.
      </p>
    {/if}
  {/if}
</Card>

<style>
  label {
    font-size: 0.85rem;
    font-weight: 600;
    color: var(--tina-text);
  }
  select,
  input {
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
  .filters {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: 0.6rem;
  }
  .field {
    display: inline-flex;
    flex-direction: column;
    gap: 0.25rem;
  }
  .verify-row {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    align-items: flex-start;
  }
  .verify-result {
    margin: 0;
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: wrap;
    color: var(--tina-text);
    font-size: 0.9rem;
  }
  .events {
    list-style: none;
    padding: 0;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
  }
  .event {
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    padding: 0.8rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    background: var(--tina-surface);
  }
  .entry-head {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: wrap;
    color: var(--tina-text);
  }
  .content {
    margin: 0;
    color: var(--tina-text);
  }
</style>
