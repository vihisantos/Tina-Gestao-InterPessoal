import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import ScheduledTasks from '../src/lib/components/ScheduledTasks.svelte';
import {
  formatInScheduleTimezone,
  saoPauloWallClockToUtcIso,
  scheduleLabel,
  type ScheduledTask
} from '../src/lib/scheduled-tasks';

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

describe('fuso da tarefa única (horário de parede de São Paulo)', () => {
  it('converte 09:00 de São Paulo para 12:00 UTC, sem usar o fuso do PC', () => {
    expect(saoPauloWallClockToUtcIso('2027-01-02T09:00')).toBe('2027-01-02T12:00:00.000Z');
    expect(saoPauloWallClockToUtcIso('2027-06-15T00:00')).toBe('2027-06-15T03:00:00.000Z');
  });

  it('atravessa a virada do dia em UTC mantendo a data digitada em São Paulo', () => {
    const iso = saoPauloWallClockToUtcIso('2027-01-01T22:30');
    expect(iso).toBe('2027-01-02T01:30:00.000Z');
    // A lista formata de volta em São Paulo: mesmo dia e horário digitados.
    expect(formatInScheduleTimezone(iso)).toContain('01/01/2027');
    expect(formatInScheduleTimezone(iso)).toContain('22:30');
  });

  it('preserva segundos e fração quando o campo os entrega', () => {
    expect(saoPauloWallClockToUtcIso('2027-01-02T09:00:30')).toBe('2027-01-02T12:00:30.000Z');
    expect(saoPauloWallClockToUtcIso('2027-01-02T09:00:30.5')).toBe('2027-01-02T12:00:30.500Z');
  });

  it('recusa vazio e data inválida em vez de transbordar para outro dia', () => {
    expect(saoPauloWallClockToUtcIso('')).toBeNull();
    expect(saoPauloWallClockToUtcIso('2027-02-30T09:00')).toBeNull();
    expect(saoPauloWallClockToUtcIso('2027-01-02T24:00')).toBeNull();
    expect(saoPauloWallClockToUtcIso('2027-01-02 09:00')).toBeNull();
  });

  it('rótulo da agenda nomeia o fuso também na tarefa única', () => {
    const task = {
      scheduleKind: 'once',
      nextRunAt: '2027-01-02T12:00:00Z',
      lastRunAt: null,
      timeOfDay: null,
      weekday: null
    } as ScheduledTask;
    expect(scheduleLabel(task)).toContain('(horário de São Paulo)');
    expect(scheduleLabel(task)).toContain('09:00');
  });

  it('tela rotula o campo e envia o instante de São Paulo ao criar', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'dispatch_due_scheduled_tasks') {
        return Promise.resolve({
          claimed: [],
          skipped: [],
          dispatched: [],
          deferred: [],
          alreadyRunning: false
        });
      }
      if (command === 'create_scheduled_task') return Promise.resolve({});
      return Promise.resolve([]);
    });

    const view = render(ScheduledTasks);
    await waitFor(() => expect(view.getByText('Nenhuma tarefa programada ainda.')).toBeTruthy());

    const title = view.getByPlaceholderText('Ex.: Resumo das pendências');
    await fireEvent.input(title, { target: { value: 'Lembrete único' } });
    const instruction = view.getByPlaceholderText('O que deve ser feito quando o horário chegar');
    await fireEvent.input(instruction, { target: { value: 'Avisar o proprietário.' } });

    const selects = view.container.querySelectorAll('select');
    await fireEvent.change(selects[1], { target: { value: 'once' } });

    expect(view.getByText('Data e horário (São Paulo)')).toBeTruthy();
    const when = view.container.querySelector('input[type="datetime-local"]');
    expect(when).not.toBeNull();
    if (!when) return;
    await fireEvent.input(when, { target: { value: '2027-01-02T09:00' } });

    await fireEvent.click(view.getByRole('button', { name: 'Criar tarefa' }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        'create_scheduled_task',
        expect.objectContaining({
          input: expect.objectContaining({
            scheduleKind: 'once',
            runAt: '2027-01-02T12:00:00.000Z'
          })
        })
      )
    );
  });
});
