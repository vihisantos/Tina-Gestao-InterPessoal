import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import MemoryPage from '../src/routes/admin/memory/+page.svelte';
import type { EmployeeMemoryEntry } from '../src/lib/memory';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

const activeEmployee = {
  id: 'emp-1',
  name: 'Funcionária com Memória',
  positionId: 'pos-1',
  position: 'Analista',
  departmentId: 'dep-1',
  department: 'Operações',
  companyId: 'co-1',
  company: 'Empresa A',
  active: true
};
const inactiveEmployee = { ...activeEmployee, id: 'emp-2', name: 'Funcionário Inativo', active: false };
const chat = { id: 'chat-1', title: 'Conversa de extração', created_at: '2026-12-15 10:00:00' };

function candidate(overrides: Partial<EmployeeMemoryEntry> = {}): EmployeeMemoryEntry {
  return {
    id: 'mem-1',
    employeeId: 'emp-1',
    installationId: 'inst-1',
    companyId: 'co-1',
    category: 'preference',
    content: 'Prefere receber o relatório às segundas',
    sourceKind: 'chat',
    sourceRef: 'chat:chat-1',
    sourceContext: 'Extraído da conversa pelo proprietário.',
    status: 'candidate',
    supersedesId: null,
    supersededBy: null,
    version: 1,
    createdBy: 'owner-1',
    createdAt: '2026-12-15 10:05:00',
    reviewedBy: null,
    reviewedAt: null,
    reviewNote: null,
    revokedBy: null,
    revokedAt: null,
    revocationReason: null,
    ...overrides
  };
}

let pendingRows: EmployeeMemoryEntry[] = [];

beforeEach(() => {
  invokeMock.mockReset();
  pendingRows = [];
  invokeMock.mockImplementation((command: string) => {
    if (command === 'list_employee_directory') {
      return Promise.resolve([activeEmployee, inactiveEmployee]);
    }
    if (command === 'chat_list') return Promise.resolve([chat]);
    if (command === 'list_pending_employee_memories') return Promise.resolve(pendingRows);
    if (command === 'list_employee_memories') return Promise.resolve([]);
    if (command === 'employee_memory_history') return Promise.resolve(pendingRows);
    if (command === 'extract_employee_memory_from_chat') {
      pendingRows = [candidate()];
      return Promise.resolve({
        employeeId: 'emp-1',
        sessionId: 'chat-1',
        created: 1,
        skippedDuplicates: 1,
        createdIds: ['mem-1']
      });
    }
    return Promise.resolve(undefined);
  });
});

describe('Memória profissional', () => {
  it('extrai candidatas da conversa escolhida e mostra o resultado na fila de revisão', async () => {
    const view = render(MemoryPage);
    await waitFor(() => expect(view.getByText(/Funcionária com Memória/)).toBeTruthy());

    await fireEvent.change(view.getByLabelText('Quem é o funcionário?'), {
      target: { value: 'emp-1' }
    });
    await waitFor(() => expect(view.getByText('Extrair aprendizados de uma conversa')).toBeTruthy());

    await fireEvent.change(view.getByLabelText('Conversa de origem'), {
      target: { value: 'chat-1' }
    });
    await fireEvent.click(view.getByRole('button', { name: 'Extrair aprendizados' }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('extract_employee_memory_from_chat', {
        employeeId: 'emp-1',
        sessionId: 'chat-1'
      })
    );
    await waitFor(() =>
      expect(view.getByText(/1 candidata\(s\) criada\(s\) aguardando revisão/)).toBeTruthy()
    );
    expect(view.getByText(/1 ignorada\(s\) por já existir/)).toBeTruthy();
    // A candidata extraída aparece na fila de revisão com a origem conversa.
    await waitFor(() =>
      expect(view.getAllByText('Prefere receber o relatório às segundas').length).toBeGreaterThan(0)
    );
    expect(view.getAllByText(/Origem: Conversa/).length).toBeGreaterThan(0);
  });

  it('funcionário inativo bloqueia aprovação, extração e registro, mas permite rejeitar', async () => {
    pendingRows = [candidate({ employeeId: 'emp-2' })];
    const view = render(MemoryPage);
    await waitFor(() => expect(view.getByText(/Funcionário Inativo/)).toBeTruthy());

    await fireEvent.change(view.getByLabelText('Quem é o funcionário?'), {
      target: { value: 'emp-2' }
    });
    await waitFor(() => expect(view.getByText('Funcionário inativo')).toBeTruthy());
    expect(view.getByText(/novos aprendizados, aprovações e extrações ficam/)).toBeTruthy();

    await waitFor(() => expect(view.getAllByText('Prefere receber o relatório às segundas').length).toBeGreaterThan(0));
    expect((view.getByRole('button', { name: 'Aprovar' }) as HTMLButtonElement).disabled).toBe(true);
    expect((view.getByRole('button', { name: 'Rejeitar' }) as HTMLButtonElement).disabled).toBe(false);
    expect(
      (view.getByRole('button', { name: 'Extrair aprendizados' }) as HTMLButtonElement).disabled
    ).toBe(true);
    expect(
      (view.getByRole('button', { name: 'Registrar para revisão' }) as HTMLButtonElement).disabled
    ).toBe(true);
  });
});
