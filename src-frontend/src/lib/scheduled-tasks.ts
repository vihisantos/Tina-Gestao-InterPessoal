/**
 * Tarefas programadas persistentes (issues #26 e #30, etapa núcleo).
 *
 * Tipos espelham os DTOs de `src-tauri/src/commands/scheduled_tasks.rs`.
 * Validação do agendamento, claim idempotente e histórico acontecem no
 * backend; aqui só transportamos o pedido do proprietário.
 *
 * Honestidade: nada executa com o app fechado ou o PC desligado. A
 * verificação global roda com o app aberto em qualquer tela,
 * reivindica a ocorrência e dispara pelo caminho real (chat da Tina
 * ou executor do funcionário), respeitando aprovações. Perda além da
 * tolerância vira `skipped` com motivo, sem catch-up.
 */
import { invoke } from '@tauri-apps/api/core';
import type { EmployeeDirectoryEntry } from './personnel';

export type ScheduleKind = 'once' | 'daily' | 'weekly';
export type ScheduledTaskState = 'active' | 'paused' | 'completed' | 'removed';
export type ScheduledRunStatus =
  | 'queued'
  | 'running'
  | 'completed'
  | 'failed'
  | 'skipped'
  | 'cancelled';

export type ScheduledTask = {
  id: string;
  employeeId: string | null;
  employeeName: string | null;
  title: string;
  instruction: string;
  scheduleKind: ScheduleKind;
  timeOfDay: string | null;
  weekday: number | null;
  timezone: string;
  state: ScheduledTaskState;
  nextRunAt: string | null;
  lastRunAt: string | null;
  createdAt: string;
  updatedAt: string;
};

export type ScheduledTaskRun = {
  id: string;
  taskId: string;
  taskTitle: string;
  scheduledFor: string;
  status: ScheduledRunStatus;
  reason: string | null;
  claimedAt: string | null;
  startedAt: string | null;
  finishedAt: string | null;
  createdAt: string;
};

export type CreateScheduledTaskInput = {
  title: string;
  instruction: string;
  employeeId: string | null;
  scheduleKind: ScheduleKind;
  runAt: string | null;
  timeOfDay: string | null;
  weekday: number | null;
};

export const WEEKDAY_LABELS = [
  'domingo',
  'segunda-feira',
  'terça-feira',
  'quarta-feira',
  'quinta-feira',
  'sexta-feira',
  'sábado'
];

export function listScheduledTasks(): Promise<ScheduledTask[]> {
  return invoke<ScheduledTask[]>('list_scheduled_tasks');
}

export function createScheduledTask(input: CreateScheduledTaskInput): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('create_scheduled_task', { input });
}

export function pauseScheduledTask(taskId: string): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('pause_scheduled_task', { taskId });
}

export function resumeScheduledTask(taskId: string): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('resume_scheduled_task', { taskId });
}

export function removeScheduledTask(taskId: string): Promise<void> {
  return invoke<void>('remove_scheduled_task', { taskId });
}

/**
 * Pede o cancelamento de uma execução em andamento. O retorno ainda
 * vem `running` quando o pedido foi sinalizado: o desfecho
 * `cancelled` só aparece no histórico quando a geração para de
 * verdade. Se o trabalho concluir antes, o histórico mostra
 * concluída — quem termina primeiro vence.
 */
export function cancelScheduledTaskRun(runId: string): Promise<ScheduledTaskRun> {
  return invoke<ScheduledTaskRun>('cancel_scheduled_task_run', { runId });
}

export function scheduledTaskRuns(taskId: string | null = null): Promise<ScheduledTaskRun[]> {
  return invoke<ScheduledTaskRun[]>('scheduled_task_runs', { taskId, limit: 50 });
}

export function claimDueScheduledTasks(): Promise<{
  claimed: ScheduledTaskRun[];
  skipped: ScheduledTaskRun[];
}> {
  return invoke('claim_due_scheduled_tasks');
}

export type DispatchDueOutcome = {
  claimed: ScheduledTaskRun[];
  skipped: ScheduledTaskRun[];
  dispatched: ScheduledTaskRun[];
  deferred: ScheduledTaskRun[];
  /** Outra verificação já estava em andamento; esta não verificou nada. */
  alreadyRunning: boolean;
};

/** Verificação global: reivindica vencidas e dispara as ocorrências. */
export function dispatchDueScheduledTasks(): Promise<DispatchDueOutcome> {
  return invoke('dispatch_due_scheduled_tasks');
}

export function listEmployeesForSchedule(): Promise<EmployeeDirectoryEntry[]> {
  return invoke<EmployeeDirectoryEntry[]>('list_employee_directory');
}

/**
 * Converte o valor de um campo `datetime-local` da tarefa única para o
 * instante UTC que o backend guarda.
 *
 * O valor digitado é horário de parede de America/Sao_Paulo (UTC-3
 * fixo, sem horário de verão), o mesmo fuso registrado da tarefa e já
 * usado pela diária/semanal. A conversão NÃO usa o fuso do PC: em um
 * PC em outro fuso, "09:00" continua sendo 09:00 em São Paulo
 * (12:00 UTC), e a lista mostra o mesmo horário digitado.
 *
 * Retorna `null` para valor vazio ou inválido (ex.: 30 de fevereiro),
 * para o backend recusar a criação como já faz sem `runAt`.
 */
export function saoPauloWallClockToUtcIso(value: string): string | null {
  const match =
    /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,3}))?)?$/.exec(
      value.trim()
    );
  if (!match) return null;
  const [, year, month, day, hour, minute, second = '0', fraction = '0'] = match;
  const parts = [year, month, day, hour, minute, second].map(Number);
  const millis = Number(fraction.padEnd(3, '0'));
  const wallAsUtc = Date.UTC(parts[0], parts[1] - 1, parts[2], parts[3], parts[4], parts[5], millis);
  const check = new Date(wallAsUtc);
  // Date.UTC transborda datas inválidas (30/02 vira março); conferir os
  // componentes rejeita o que o campo nunca deveria entregar.
  if (
    check.getUTCFullYear() !== parts[0] ||
    check.getUTCMonth() !== parts[1] - 1 ||
    check.getUTCDate() !== parts[2] ||
    check.getUTCHours() !== parts[3] ||
    check.getUTCMinutes() !== parts[4] ||
    check.getUTCSeconds() !== parts[5]
  ) {
    return null;
  }
  // São Paulo é UTC-3 fixo: o instante UTC é o horário de parede + 3h.
  return new Date(wallAsUtc + 3 * 60 * 60 * 1000).toISOString();
}

/** Instante UTC formatado no fuso registrado da tarefa. */
export function formatInScheduleTimezone(isoUtc: string | null): string {
  if (!isoUtc) return '—';
  const date = new Date(isoUtc);
  if (Number.isNaN(date.getTime())) return isoUtc;
  return new Intl.DateTimeFormat('pt-BR', {
    timeZone: 'America/Sao_Paulo',
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit'
  }).format(date);
}

export function scheduleLabel(task: ScheduledTask): string {
  if (task.scheduleKind === 'once') {
    return `Uma vez, em ${formatInScheduleTimezone(task.nextRunAt ?? task.lastRunAt)} (horário de São Paulo)`;
  }
  if (task.scheduleKind === 'daily') {
    return `Todo dia às ${task.timeOfDay ?? ''} (horário de São Paulo)`;
  }
  const day = task.weekday != null ? WEEKDAY_LABELS[task.weekday] : '';
  return `Toda ${day} às ${task.timeOfDay ?? ''} (horário de São Paulo)`;
}

export const TASK_STATE_LABELS: Record<ScheduledTaskState, string> = {
  active: 'ativa',
  paused: 'pausada',
  completed: 'concluída',
  removed: 'removida'
};

export const RUN_STATUS_LABELS: Record<ScheduledRunStatus, string> = {
  queued: 'aguardando disparo',
  running: 'em execução',
  completed: 'concluída',
  failed: 'falhou',
  skipped: 'perdida',
  cancelled: 'cancelada'
};
