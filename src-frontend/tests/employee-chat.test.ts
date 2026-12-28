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
  updatedAt: '2026-12-24 10:00:00',
  archivedAt: null,
  continuedFromSessionId: null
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

async function openHistory(view: ReturnType<typeof render>) {
  await fireEvent.click(await view.findByRole('button', { name: 'Histórico' }));
}

describe('EmployeeChat', () => {
  it('carrega o histórico persistente e envia a mensagem pelo executor do funcionário', async () => {
    const view = render(EmployeeChat, {
      props: { employeeId: 'employee-1', employeeName: 'Ana', active: true }
    });
    await waitFor(() => expect(view.getByPlaceholderText('Enviar mensagem para Ana…')).toBeTruthy());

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
    await waitFor(() => expect(view.getByPlaceholderText('Enviar mensagem para Ana…')).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith('create_employee_chat', {
      employeeId: 'employee-1',
      title: 'Conversa inicial'
    });
  });

  it('inicia um chat novo arquivando a sessão ativa anterior', async () => {
    const next = { ...session, id: 'session-2', title: 'Nova conversa' };
    let rows = [session];
    invokeMock.mockImplementation((command: string) => {
      if (command === 'list_employee_chats') return Promise.resolve(rows);
      if (command === 'start_employee_chat') {
        rows = [{ ...next }, { ...session, archivedAt: '2026-12-24 10:05:00' }];
        return Promise.resolve(next);
      }
      if (command === 'employee_chat_history') return Promise.resolve([]);
      return Promise.resolve(undefined);
    });
    const view = render(EmployeeChat, { props: { employeeId: 'employee-1', employeeName: 'Ana', active: true } });
    await waitFor(() => expect(view.getByPlaceholderText('Enviar mensagem para Ana…')).toBeTruthy());
    await openHistory(view);
    await fireEvent.click(view.getByRole('button', { name: 'Nova conversa com Ana' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('list_employee_chats', {
      employeeId: 'employee-1'
    }));
    expect(invokeMock).toHaveBeenCalledWith('start_employee_chat', {
      employeeId: 'employee-1', currentSessionId: 'session-1'
    });
  });

  it('renomeia a sessão sem recriar ou apagar seu histórico', async () => {
    const view = render(EmployeeChat, { props: { employeeId: 'employee-1', employeeName: 'Ana', active: true } });
    await waitFor(() => expect(view.getByPlaceholderText('Enviar mensagem para Ana…')).toBeTruthy());
    await openHistory(view);
    await fireEvent.click(view.getByRole('button', { name: 'Renomear' }));
    await fireEvent.input(view.getByLabelText('Título da sessão'), { target: { value: 'Revisão contratual' } });
    await fireEvent.click(view.getByRole('button', { name: 'Salvar' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('rename_employee_chat', {
      employeeId: 'employee-1', sessionId: 'session-1', title: 'Revisão contratual'
    }));
  });

  it('preserva consulta do histórico para funcionário inativo e bloqueia novo envio', async () => {
    const view = render(EmployeeChat, {
      props: { employeeId: 'employee-1', employeeName: 'Ana', active: false }
    });
    await waitFor(() => expect(view.getByText(/histórico pode ser consultado/)).toBeTruthy());
    expect(view.queryByRole('textbox')).toBeNull();
    await openHistory(view);
    expect(
      (view.getByRole('button', { name: 'Nova conversa com Ana' }) as HTMLButtonElement).disabled
    ).toBe(true);
  });
});
