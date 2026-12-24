import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import EmployeeChat from '../src/lib/components/EmployeeChat.svelte';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

const session = {
  id: 'session-1',
  employeeId: 'employee-1',
  title: 'Conversa inicial',
  createdAt: '2026-12-24 10:00:00',
  updatedAt: '2026-12-24 10:00:00'
};
const userMessage = {
  id: 'message-user',
  role: 'user',
  content: 'Revise este contrato.',
  created_at: '2026-12-24 10:01:00'
};
const assistantMessage = {
  id: 'message-assistant',
  role: 'assistant',
  content: 'Vou revisar os pontos principais.',
  created_at: '2026-12-24 10:01:02'
};

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation((command: string) => {
    if (command === 'list_employee_chats') return Promise.resolve([session]);
    if (command === 'employee_chat_history') return Promise.resolve([]);
    if (command === 'employee_chat_append') return Promise.resolve(userMessage);
    if (command === 'run_employee') return Promise.resolve({ status: 'delivered', run: { answer: assistantMessage.content } });
    if (command === 'employee_chat_append_reply') return Promise.resolve(assistantMessage);
    if (command === 'create_employee_chat') return Promise.resolve({ ...session, id: 'session-2', title: 'Nova conversa' });
    return Promise.resolve(undefined);
  });
  vi.stubGlobal('crypto', { randomUUID: () => 'request-uuid' });
});

describe('EmployeeChat', () => {
  it('carrega o histórico persistente e envia a mensagem pelo executor do funcionário', async () => {
    const view = render(EmployeeChat, {
      props: { employeeId: 'employee-1', employeeName: 'Ana', active: true }
    });
    await waitFor(() => expect((view.getByRole('combobox') as HTMLSelectElement).value).toBe('session-1'));

    await fireEvent.input(view.getByPlaceholderText('Enviar mensagem para Ana…'), {
      target: { value: 'Revise este contrato.' }
    });
    await fireEvent.click(view.getByRole('button', { name: 'Enviar' }));

    await waitFor(() => expect(view.getByText('Vou revisar os pontos principais.')).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith('employee_chat_append', {
      employeeId: 'employee-1',
      sessionId: 'session-1',
      messageId: 'request-uuid',
      content: 'Revise este contrato.'
    });
    expect(invokeMock).toHaveBeenCalledWith('run_employee', expect.objectContaining({
      employeeId: 'employee-1',
      requireReview: false,
      requiredSkillIds: []
    }));
    expect(invokeMock).toHaveBeenCalledWith('employee_chat_append_reply', expect.objectContaining({
      employeeId: 'employee-1',
      sessionId: 'session-1',
      content: 'Vou revisar os pontos principais.'
    }));
  });

  it('cria uma sessão inicial quando o funcionário ativo ainda não tem conversas', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'list_employee_chats') return Promise.resolve([]);
      if (command === 'create_employee_chat') return Promise.resolve(session);
      if (command === 'employee_chat_history') return Promise.resolve([]);
      return Promise.resolve(undefined);
    });
    const view = render(EmployeeChat, {
      props: { employeeId: 'employee-1', employeeName: 'Ana', active: true }
    });
    await waitFor(() => expect(view.getByRole('combobox').value).toBe('session-1'));
    expect(invokeMock).toHaveBeenCalledWith('create_employee_chat', {
      employeeId: 'employee-1',
      title: 'Conversa inicial'
    });
  });

  it('preserva consulta do histórico para funcionário inativo e bloqueia novo envio', async () => {
    const view = render(EmployeeChat, {
      props: { employeeId: 'employee-1', employeeName: 'Ana', active: false }
    });
    await waitFor(() => expect(view.getByRole('combobox').value).toBe('session-1'));
    expect(view.getByText(/histórico pode ser consultado/)).toBeTruthy();
    expect(view.queryByRole('textbox')).toBeNull();
    expect(view.getByRole('button', { name: 'Novo chat' }).disabled).toBe(true);
  });
});
