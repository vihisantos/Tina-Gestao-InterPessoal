import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import FirstUseGuide from '../src/lib/components/FirstUseGuide.svelte';
import {
  decideFirstUse,
  firstUseResumeStep,
  firstUseSummary,
  FIRST_USE_MARKER_KEY,
  type FirstUseProbe
} from '../src/lib/first-use';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

const empty: FirstUseProbe = {
  hasKey: false,
  companies: 0,
  employees: 0,
  firstEmployeeModelApproved: null,
  chats: 0
};

beforeEach(() => {
  invokeMock.mockReset();
  window.localStorage.clear();
});

describe('primeiro uso: quem vê e onde retoma', () => {
  it('instalação limpa começa na chave', () => {
    expect(decideFirstUse(null, empty)).toEqual({ show: true, step: 'chave' });
  });

  it('quem já tem dados nunca vê, mesmo sem marcador', () => {
    for (const probe of [
      { ...empty, chats: 3 },
      { ...empty, companies: 1 },
      { ...empty, employees: 1, companies: 1 }
    ]) {
      expect(decideFirstUse(null, probe)).toEqual({ show: false, markConcluded: true });
    }
  });

  it('marcador concluído nunca mostra de novo', () => {
    expect(decideFirstUse('concluido', empty)).toEqual({ show: false, markConcluded: false });
  });

  it('só a chave salva não conta como dado: retoma na organização', () => {
    expect(decideFirstUse(null, { ...empty, hasKey: true })).toEqual({
      show: true,
      step: 'organizacao'
    });
  });

  it('em andamento retoma da primeira etapa que falta', () => {
    expect(firstUseResumeStep({ ...empty, hasKey: true, companies: 1 })).toBe('funcionario');
    expect(
      firstUseResumeStep({
        ...empty,
        hasKey: true,
        companies: 1,
        employees: 1,
        firstEmployeeModelApproved: false
      })
    ).toBe('modelo');
    expect(
      firstUseResumeStep({
        ...empty,
        hasKey: true,
        companies: 1,
        employees: 1,
        firstEmployeeModelApproved: true
      })
    ).toBe('pronto');
    // Parou depois de criar a organização: marcador em andamento mostra
    // mesmo já existindo dado parcial.
    expect(decideFirstUse('em-andamento', { ...empty, hasKey: true, companies: 1 })).toEqual({
      show: true,
      step: 'funcionario'
    });
  });

  it('resumo final é honesto sobre o que ficou para depois', () => {
    const lines = firstUseSummary({
      hasKey: false,
      companyName: null,
      employeeName: null,
      modelApproved: false
    });
    expect(lines[0]).toContain('Ajustes');
    expect(lines[1]).toContain('Organizações');
    const done = firstUseSummary({
      hasKey: true,
      companyName: 'Pessoal',
      employeeName: 'Lia',
      modelApproved: true
    });
    expect(done.join(' ')).toContain('modelo aprovado');
  });
});

describe('primeiro uso: fluxo na tela', () => {
  it('quem já tem conversa entra direto e ganha marcador concluído', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'chat_has_key') return true;
      if (command === 'chat_list') return [{ id: 'c1' }];
      return [];
    });
    const onDone = vi.fn();
    render(FirstUseGuide, { props: { ownerName: 'Vitor', onDone } });
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(window.localStorage.getItem(FIRST_USE_MARKER_KEY)).toBe('concluido');
  });

  it('fluxo completo: chave, organização, funcionário, modelo e chat', async () => {
    let hasKey = false;
    invokeMock.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      switch (command) {
        case 'chat_has_key':
          return hasKey;
        case 'chat_set_key':
          hasKey = true;
          return undefined;
        case 'list_companies':
        case 'list_employee_directory':
        case 'chat_list':
        case 'list_departments':
        case 'list_positions':
          return [];
        case 'create_company':
          return { id: 'emp1', name: 'Pessoal', kind: 'personal' };
        case 'create_department':
          return { id: 'dep1', name: 'Geral', code: 'GERAL' };
        case 'create_position':
          return { id: 'pos1', name: 'Atendimento' };
        case 'create_employee':
          return { id: 'fun1', name: 'Lia' };
        case 'chat_recommend_agent_model':
          return {
            recommended_model_id: 'modelo-x',
            justification: 'Combina com atendimento.',
            company_id: 'emp1',
            department_id: 'dep1',
            position_id: 'pos1'
          };
        case 'chat_approve_agent_model':
          return { nvidia_model_id: 'modelo-x', revision: 1 };
        default:
          throw new Error(`comando inesperado ${command} ${JSON.stringify(args)}`);
      }
    });
    const onDone = vi.fn();
    const view = render(FirstUseGuide, { props: { ownerName: 'Vitor', onDone } });

    // Etapa da chave reaproveita o formulário existente.
    const keyInput = await view.findByLabelText(/Cole sua chave da NVIDIA/);
    await fireEvent.input(keyInput, { target: { value: 'nvapi-exemplo' } });
    await fireEvent.click(view.getByRole('button', { name: 'Salvar no cofre do Windows' }));
    await waitFor(() =>
      expect(
        (view.getByRole('button', { name: 'Continuar' }) as HTMLButtonElement).disabled
      ).toBe(false)
    );
    expect(window.localStorage.getItem(FIRST_USE_MARKER_KEY)).toBe('em-andamento');
    await fireEvent.click(view.getByRole('button', { name: 'Continuar' }));

    // Organização
    await fireEvent.input(await view.findByLabelText(/^Nome/), {
      target: { value: 'Pessoal' }
    });
    await fireEvent.click(view.getByRole('button', { name: 'Criar e continuar' }));
    expect(invokeMock).toHaveBeenCalledWith('create_company', {
      request: { name: 'Pessoal', kind: 'personal' }
    });

    // Funcionário: departamento e cargo criados por baixo, sem duplicar.
    await fireEvent.input(await view.findByLabelText(/Nome dele/), {
      target: { value: 'Lia' }
    });
    await fireEvent.input(view.getByLabelText(/Função/), {
      target: { value: 'Atendimento' }
    });
    await fireEvent.click(view.getByRole('button', { name: 'Criar funcionário' }));
    await waitFor(() => expect(view.getByText(/modelo-x/)).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith('create_department', {
      request: { company_id: 'emp1', code: 'GERAL', name: 'Geral', description: null }
    });
    expect(invokeMock).toHaveBeenCalledWith('create_position', {
      request: {
        department_id: 'dep1',
        name: 'Atendimento',
        level: 1,
        authority_level: 1,
        description: null
      }
    });
    expect(invokeMock).toHaveBeenCalledWith('create_employee', {
      request: {
        position_id: 'pos1',
        name: 'Lia',
        responsibilities: null,
        supervisor_id: null
      }
    });

    // Modelo aprovado e fim no chat com texto pré-preenchido.
    await fireEvent.click(view.getByRole('button', { name: 'Aprovar este modelo' }));
    await waitFor(() => expect(view.getByText(/modelo aprovado/)).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith(
      'chat_approve_agent_model',
      expect.objectContaining({ employeeId: 'fun1', nvidiaModelId: 'modelo-x' })
    );
    await fireEvent.click(view.getByRole('button', { name: 'Conversar com a Tina' }));
    expect(onDone).toHaveBeenCalledWith(expect.stringContaining('Olá, Tina!'));
    expect(window.localStorage.getItem(FIRST_USE_MARKER_KEY)).toBe('concluido');
  });

  it('pular tudo termina honesto, sem fingir chat funcionando', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'chat_has_key') return false;
      return [];
    });
    const onDone = vi.fn();
    const view = render(FirstUseGuide, { props: { onDone } });
    await view.findByLabelText(/Cole sua chave da NVIDIA/);
    await fireEvent.click(view.getByRole('button', { name: 'Pular por agora' }));
    await fireEvent.click(await view.findByRole('button', { name: 'Pular por agora' }));
    await waitFor(() => expect(view.getByText(/Sem chave da NVIDIA/)).toBeTruthy());
    await fireEvent.click(view.getByRole('button', { name: 'Conversar com a Tina' }));
    expect(onDone).toHaveBeenCalledWith(undefined);
    expect(window.localStorage.getItem(FIRST_USE_MARKER_KEY)).toBe('concluido');
  });
});
