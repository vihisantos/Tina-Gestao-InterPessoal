<script lang="ts">
  import { onMount } from 'svelte';
  import Card from './Card.svelte';
  import Badge from './Badge.svelte';
  import Button from './Button.svelte';
  import {
    dispatchDueScheduledTasks,
    cancelScheduledTaskRun,
    createScheduledTask,
    formatInScheduleTimezone,
    listEmployeesForSchedule,
    listScheduledTasks,
    pauseScheduledTask,
    removeScheduledTask,
    resumeScheduledTask,
    saoPauloWallClockToUtcIso,
    scheduleLabel,
    scheduledTaskRuns,
    RUN_STATUS_LABELS,
    TASK_STATE_LABELS,
    WEEKDAY_LABELS,
    type ScheduleKind,
    type ScheduledTask,
    type ScheduledTaskRun
  } from '$lib/scheduled-tasks';
  import type { EmployeeDirectoryEntry } from '$lib/personnel';

  let tasks = $state<ScheduledTask[]>([]);
  let runs = $state<ScheduledTaskRun[]>([]);
  let employees = $state<EmployeeDirectoryEntry[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  let error = $state('');
  let notice = $state('');
  // Execuções com cancelamento pedido e ainda não confirmado pelo
  // histórico: o botão vira "Cancelando…" sem declarar cancelada
  // antes de o backend registrar o desfecho.
  let cancelling = $state<string[]>([]);

  let title = $state('');
  let instruction = $state('');
  let employeeId = $state('');
  let kind = $state<ScheduleKind>('daily');
  let runAtLocal = $state('');
  let timeOfDay = $state('09:00');
  let weekday = $state(1);

  async function refresh() {
    const [taskList, runList] = await Promise.all([listScheduledTasks(), scheduledTaskRuns()]);
    tasks = taskList;
    runs = runList;
    // Cancelamento confirmado (ou corrida vencida pela conclusão):
    // a execução saiu de `running` no histórico do backend.
    cancelling = cancelling.filter((id) =>
      runList.some((run) => run.id === id && run.status === 'running')
    );
  }

  async function cancelRun(run: ScheduledTaskRun) {
    error = '';
    notice = '';
    cancelling = [...cancelling, run.id];
    try {
      await cancelScheduledTaskRun(run.id);
      notice =
        'Cancelamento pedido. A execução para e o desfecho entra no histórico; se ela concluir antes, o histórico mostra concluída.';
      await refresh();
      // Acompanha a confirmação sem esperar o ciclo de 15s: relê o
      // histórico algumas vezes até a execução sair de `running`.
      for (let attempt = 0; attempt < 20; attempt += 1) {
        if (!cancelling.includes(run.id)) break;
        await new Promise((resolve) => setTimeout(resolve, 1000));
        await refresh().catch(() => {});
      }
    } catch (err) {
      cancelling = cancelling.filter((id) => id !== run.id);
      error = err instanceof Error ? err.message : String(err);
      await refresh().catch(() => {});
    }
  }

  async function verifyDue(showNotice = false) {
    try {
      const outcome = await dispatchDueScheduledTasks();
      if (showNotice) {
        const done = outcome.dispatched.length;
        notice = outcome.alreadyRunning
          ? 'Já há uma verificação de tarefas em andamento. Ela cobre as vencidas e o resultado entra no histórico, sem disparar em dobro.'
          : done || outcome.skipped.length || outcome.deferred.length
            ? `${done} ocorrência(s) executada(s) ou encerrada(s), ${outcome.skipped.length} perdida(s) registrada(s)${outcome.deferred.length ? ', e o restante aguarda outra conversa terminar' : ''}.`
            : 'Nenhuma tarefa vencida agora.';
      }
      await refresh();
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    }
  }

  // Preview visual só em desenvolvimento (?shell=tarefas), com dados de
  // exemplo para screenshot conferido. Nunca entra no build de produção
  // nem finge execução: os estados são os mesmos do backend.
  const previewMode =
    import.meta.env.DEV &&
    new URLSearchParams(window.location.search).get('shell') === 'tarefas';

  function seedPreview() {
    tasks = [
      {
        id: 'preview-1', employeeId: null, employeeName: null,
        title: 'Resumo das pendências', instruction: 'Resumir as pendências do dia e o que vence amanhã.',
        scheduleKind: 'daily', timeOfDay: '09:00', weekday: null,
        timezone: 'America/Sao_Paulo', state: 'active',
        nextRunAt: '2026-12-29T12:00:00Z', lastRunAt: '2026-12-28T12:00:00Z',
        createdAt: '2026-12-28T12:00:00Z', updatedAt: '2026-12-28T12:00:00Z'
      },
      {
        id: 'preview-2', employeeId: 'e1', employeeName: 'Lia Prado',
        title: 'Revisão semanal', instruction: 'Revisar os atendimentos da semana.',
        scheduleKind: 'weekly', timeOfDay: '10:30', weekday: 1,
        timezone: 'America/Sao_Paulo', state: 'paused',
        nextRunAt: '2027-01-04T13:30:00Z', lastRunAt: null,
        createdAt: '2026-12-28T12:00:00Z', updatedAt: '2026-12-28T12:00:00Z'
      }
    ];
    runs = [
      {
        id: 'run-0', taskId: 'preview-1', taskTitle: 'Resumo das pendências',
        scheduledFor: '2026-12-28T15:00:00Z', status: 'running',
        reason: null,
        claimedAt: '2026-12-28T15:00:05Z', startedAt: '2026-12-28T15:00:06Z',
        finishedAt: null, createdAt: '2026-12-28T15:00:05Z'
      },
      {
        id: 'run-1', taskId: 'preview-1', taskTitle: 'Resumo das pendências',
        scheduledFor: '2026-12-28T12:00:00Z', status: 'completed',
        reason: 'Concluída na conversa "Tarefa programada: Resumo das pendências". Se houve proposta de ação, ela aguarda sua aprovação no chat.',
        claimedAt: '2026-12-28T12:00:20Z', startedAt: '2026-12-28T12:00:21Z',
        finishedAt: '2026-12-28T12:01:04Z', createdAt: '2026-12-28T12:00:20Z'
      },
      {
        id: 'run-2', taskId: 'preview-1', taskTitle: 'Resumo das pendências',
        scheduledFor: '2026-12-27T12:00:00Z', status: 'skipped',
        reason: 'Horário perdido: a Tina estava fechada ou o PC desligado. Nada foi executado.',
        claimedAt: null, startedAt: null, finishedAt: '2026-12-28T11:00:00Z', createdAt: '2026-12-28T11:00:00Z'
      },
      {
        id: 'run-3', taskId: 'preview-1', taskTitle: 'Resumo das pendências',
        scheduledFor: '2026-12-26T12:00:00Z', status: 'cancelled',
        reason: 'Cancelada pelo proprietário durante a execução. Nada foi declarado concluído.',
        claimedAt: '2026-12-26T12:00:10Z', startedAt: '2026-12-26T12:00:11Z',
        finishedAt: '2026-12-26T12:00:40Z', createdAt: '2026-12-26T12:00:10Z'
      }
    ];
    // Aviso de verificação já em andamento, para conferir o texto
    // e o layout no screenshot do preview.
    notice =
      'Já há uma verificação de tarefas em andamento. Ela cobre as vencidas e o resultado entra no histórico, sem disparar em dobro.';
    loading = false;
  }

  onMount(() => {
    if (previewMode) {
      seedPreview();
      return;
    }
    let timer: ReturnType<typeof setInterval> | undefined;
    (async () => {
      try {
        employees = (await listEmployeesForSchedule()).filter((entry) => entry.active);
        await verifyDue();
      } catch (err) {
        error = err instanceof Error ? err.message : String(err);
      } finally {
        loading = false;
      }
      // O disparo roda no tick global da tela principal (qualquer
      // tela, a cada minuto). Aqui só relê o histórico para mostrar
      // execução em andamento virando concluída/falha.
      timer = setInterval(() => void refresh().catch(() => {}), 15_000);
    })();
    return () => {
      if (timer) clearInterval(timer);
    };
  });

  async function submit() {
    busy = true;
    error = '';
    notice = '';
    try {
      await createScheduledTask({
        title: title.trim(),
        instruction: instruction.trim(),
        employeeId: employeeId || null,
        scheduleKind: kind,
        // O campo datetime-local é horário de parede de São Paulo
        // (UTC-3 fixo), como na diária/semanal e no fuso registrado da
        // tarefa; o backend guarda o instante UTC. A conversão não usa
        // o fuso do PC, então a lista mostra o horário digitado.
        runAt: kind === 'once' ? saoPauloWallClockToUtcIso(runAtLocal) : null,
        timeOfDay: kind === 'once' ? null : timeOfDay,
        weekday: kind === 'weekly' ? weekday : null
      });
      title = '';
      instruction = '';
      runAtLocal = '';
      notice = 'Tarefa programada criada.';
      await refresh();
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }

  async function act(action: () => Promise<unknown>) {
    busy = true;
    error = '';
    try {
      await action();
      await refresh();
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }
</script>

<section class="scheduled" aria-label="Tarefas programadas">
  <header class="intro">
    <div>
      <h2>Tarefas programadas</h2>
      <p>
        Agende trabalhos para a Tina ou para um funcionário. Com a Tina aberta e você
        conectado, a tarefa executa no horário em qualquer tela, com as mesmas permissões e
        aprovações de uma conversa manual. Com o app fechado ou o PC desligado nada executa,
        e o horário perdido fica registrado como perdido no histórico.
      </p>
    </div>
    <Button variant="secondary" disabled={busy || loading} onclick={() => void verifyDue(true)}>
      Verificar vencidas agora
    </Button>
  </header>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}

  <Card title="Nova tarefa">
    <div class="form">
      <label>
        Título
        <input bind:value={title} maxlength="120" placeholder="Ex.: Resumo das pendências" />
      </label>
      <label>
        Instrução
        <textarea
          bind:value={instruction}
          rows="3"
          maxlength="2000"
          placeholder="O que deve ser feito quando o horário chegar"
        ></textarea>
      </label>
      <div class="row">
        <label>
          Para quem
          <select bind:value={employeeId}>
            <option value="">Tina</option>
            {#each employees as employee (employee.id)}
              <option value={employee.id}>{employee.name} · {employee.company}</option>
            {/each}
          </select>
        </label>
        <label>
          Repetição
          <select bind:value={kind}>
            <option value="once">Uma vez</option>
            <option value="daily">Todo dia</option>
            <option value="weekly">Toda semana</option>
          </select>
        </label>
        {#if kind === 'once'}
          <label>
            Data e horário (São Paulo)
            <input type="datetime-local" bind:value={runAtLocal} />
          </label>
        {:else}
          {#if kind === 'weekly'}
            <label>
              Dia da semana
              <select bind:value={weekday}>
                {#each WEEKDAY_LABELS as label, index (label)}
                  <option value={index}>{label}</option>
                {/each}
              </select>
            </label>
          {/if}
          <label>
            Horário (São Paulo)
            <input type="time" bind:value={timeOfDay} />
          </label>
        {/if}
      </div>
      <Button disabled={busy || !title.trim() || !instruction.trim()} onclick={() => void submit()}>
        Criar tarefa
      </Button>
    </div>
  </Card>

  <Card title="Agenda">
    {#if loading}
      <p class="muted">Carregando tarefas…</p>
    {:else if tasks.length === 0}
      <p class="muted">Nenhuma tarefa programada ainda.</p>
    {:else}
      <ul class="task-list">
        {#each tasks as task (task.id)}
          <li>
            <div class="task-main">
              <strong>{task.title}</strong>
              <Badge tone={task.state === 'active' ? 'ok' : 'default'}>
                {TASK_STATE_LABELS[task.state]}
              </Badge>
            </div>
            <p class="muted">
              Para {task.employeeName ?? 'a Tina'} · {scheduleLabel(task)}
              {#if task.nextRunAt}
                · próxima em {formatInScheduleTimezone(task.nextRunAt)}
              {/if}
            </p>
            <p class="instruction">{task.instruction}</p>
            <div class="actions">
              {#if task.state === 'active'}
                <button type="button" disabled={busy} onclick={() => void act(() => pauseScheduledTask(task.id))}>
                  Pausar
                </button>
              {:else if task.state === 'paused'}
                <button type="button" disabled={busy} onclick={() => void act(() => resumeScheduledTask(task.id))}>
                  Retomar
                </button>
              {/if}
              <button type="button" disabled={busy} onclick={() => void act(() => removeScheduledTask(task.id))}>
                Remover
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </Card>

  <Card title="Histórico de execuções">
    {#if runs.length === 0}
      <p class="muted">Nenhuma ocorrência registrada ainda.</p>
    {:else}
      <ul class="run-list">
        {#each runs as run (run.id)}
          <li>
            <div class="task-main">
              <strong>{run.taskTitle}</strong>
              <Badge tone={run.status === 'completed' ? 'ok' : 'default'}>
                {RUN_STATUS_LABELS[run.status]}
              </Badge>
            </div>
            <p class="muted">Previsto para {formatInScheduleTimezone(run.scheduledFor)}</p>
            {#if run.reason}<p class="instruction">{run.reason}</p>{/if}
            {#if run.status === 'running'}
              <div class="actions">
                <button
                  type="button"
                  disabled={cancelling.includes(run.id)}
                  onclick={() => void cancelRun(run)}
                >
                  {cancelling.includes(run.id) ? 'Cancelando…' : 'Cancelar execução'}
                </button>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </Card>
</section>

<style>
  .scheduled {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    padding: 1.25rem;
    max-width: 56rem;
    margin: 0 auto;
    width: 100%;
    box-sizing: border-box;
  }
  .intro {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 1rem;
    flex-wrap: wrap;
  }
  .intro h2 {
    margin: 0 0 0.35rem;
    color: var(--tina-text);
  }
  .intro p {
    margin: 0;
    max-width: 38rem;
    color: var(--tina-text-muted);
    font-size: 0.9rem;
    line-height: 1.45;
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 0.8rem;
  }
  .row {
    display: flex;
    gap: 0.8rem;
    flex-wrap: wrap;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    font-size: 0.85rem;
    font-weight: 600;
    color: var(--tina-text);
  }
  .row label {
    flex: 1 1 10rem;
  }
  input,
  select,
  textarea {
    font: inherit;
    font-weight: 400;
    padding: 0.55rem 0.7rem;
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md, 0.75rem);
    background: var(--tina-surface);
    color: var(--tina-text);
  }
  input:focus-visible,
  select:focus-visible,
  textarea:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 1px;
  }
  .task-list,
  .run-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
  }
  .task-list li,
  .run-list li {
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md, 0.75rem);
    padding: 0.8rem 0.9rem;
    background: var(--tina-surface-tint);
  }
  .task-main {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    flex-wrap: wrap;
  }
  .muted {
    color: var(--tina-text-muted);
    font-size: 0.85rem;
    margin: 0.3rem 0 0;
  }
  .instruction {
    color: var(--tina-text);
    font-size: 0.9rem;
    margin: 0.4rem 0 0;
    white-space: pre-wrap;
  }
  .actions {
    display: flex;
    gap: 0.5rem;
    margin-top: 0.6rem;
  }
  .actions button {
    font: inherit;
    font-size: 0.82rem;
    font-weight: 600;
    padding: 0.35rem 0.8rem;
    border-radius: var(--tina-radius-pill);
    border: 1px solid var(--tina-border-strong);
    background: var(--tina-surface);
    color: var(--tina-pink-deep);
    cursor: pointer;
  }
  .actions button:disabled {
    opacity: 0.55;
    cursor: default;
  }
  .error {
    color: var(--tina-pink-deep);
    font-weight: 600;
    margin: 0;
  }
  .notice {
    color: var(--tina-text-muted);
    margin: 0;
  }
</style>
