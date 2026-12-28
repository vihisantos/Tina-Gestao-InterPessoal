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
export type ScheduledRunStatus = 'queued' | 'running' | 'completed' | 'failed' | 'skipped';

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
    return `Uma vez, em ${formatInScheduleTimezone(task.nextRunAt ?? task.lastRunAt)}`;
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
  skipped: 'perdida'
};
