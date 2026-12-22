import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import EmployeeRun from '../src/lib/components/EmployeeRun.svelte';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

const profile = {
  employee_id: 'emp-1',
  nvidia_model_id: 'nvidia/modelo-aprovado',
  revision: 1
};
const runResult = {
  answer: 'Cargos listados.',
  model: 'nvidia/modelo-aprovado',
  tool: 'list_positions',
  inference_ms: 12
};

function props(overrides: Record<string, string> = {}) {
  return {
    props: {
      employeeId: 'emp-1',
      companyId: 'co-1',
      departmentId: 'dep-1',
      positionId: 'pos-1',
      ...overrides
    }
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation((command: string) => {
    if (command === 'chat_approve_agent_model') return Promise.resolve(profile);
    if (command === 'run_employee') return Promise.resolve({ status: 'delivered', run: runResult });
    return Promise.resolve(undefined);
  });
});

describe('EmployeeRun', () => {
  it('aprova o modelo pelo backend sem enviar proprietário ou instalação no IPC', async () => {
    const view = render(EmployeeRun, props());
    expect(view.getByText(/somente o perfil NVIDIA aprovado/i)).toBeTruthy();

    await fireEvent.input(view.getByLabelText('Modelo NVIDIA'), {
      target: { value: '  nvidia/modelo-aprovado  ' }
    });
    await fireEvent.input(view.getByLabelText('Justificativa'), {
      target: { value: '  Projeto autorizado  ' }
    });
    await fireEvent.click(view.getByRole('button', { name: 'Aprovar modelo' }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('chat_approve_agent_model', {
        employeeId: 'emp-1',
        companyId: 'co-1',
        departmentId: 'dep-1',
        positionId: 'pos-1',
        nvidiaModelId: 'nvidia/modelo-aprovado',
        justification: 'Projeto autorizado'
      })
    );
    const payload = invokeMock.mock.calls.find(([command]) => command === 'chat_approve_agent_model')?.[1];
    expect(Object.keys(payload).sort()).toEqual([
      'companyId', 'departmentId', 'employeeId', 'justification', 'nvidiaModelId', 'positionId'
    ]);
    expect(JSON.stringify(payload)).not.toMatch(/owner|installation/i);
    await waitFor(() => expect(view.getByRole('status').textContent).toContain('revisão 1'));
  });

  it('executa a tarefa pelo comando autenticado e exibe o perfil aprovado', async () => {
    const view = render(EmployeeRun, props());
    await fireEvent.input(view.getByLabelText('Instrução'), { target: { value: 'Liste os cargos' } });
    await fireEvent.click(view.getByRole('button', { name: 'Executar tarefa' }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('run_employee', {
        employeeId: 'emp-1',
        task: 'Liste os cargos',
        requireReview: false,
        requiredSkillIds: []
      })
    );
    await waitFor(() => expect(view.getByText(/Modelo: nvidia\/modelo-aprovado/)).toBeTruthy());
  });

  it('mostra a falha de aprovação sem anunciar modelo aprovado', async () => {
    invokeMock.mockImplementation((command: string) =>
      command === 'chat_approve_agent_model'
        ? Promise.reject(new Error('sessão bloqueada'))
        : Promise.resolve(undefined)
    );
    const view = render(EmployeeRun, props());
    await fireEvent.input(view.getByLabelText('Modelo NVIDIA'), { target: { value: 'nvidia/modelo' } });
    await fireEvent.input(view.getByLabelText('Justificativa'), { target: { value: 'Aprovação negada' } });
    await fireEvent.click(view.getByRole('button', { name: 'Aprovar modelo' }));

    await waitFor(() => expect(view.getByRole('alert').textContent).toContain('sessão bloqueada'));
    expect(view.queryByRole('status')).toBeNull();
  });

  it('mostra as memórias utilizadas na execução com truncamento sinalizado', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'run_employee') {
        return Promise.resolve({
          status: 'delivered',
          run: {
            ...runResult,
            memories: [{ memory_id: 'mem-1', version: 2, category: 'preference' }],
            memories_truncated: true,
            memories_total: 21
          }
        });
      }
      return Promise.resolve(undefined);
    });
    const view = render(EmployeeRun, props());
    await fireEvent.input(view.getByLabelText('Instrução'), { target: { value: 'Envie o relatório' } });
    await fireEvent.click(view.getByRole('button', { name: 'Executar tarefa' }));

    await waitFor(() =>
      expect(view.getByText(/Memórias utilizadas: Preferência \(versão 2\)/)).toBeTruthy()
    );
    expect(view.getByText(/o modelo viu 1 de 21 memórias vigentes/)).toBeTruthy();
  });

  it('com revisão exigida, mostra o recibo de aguardando revisão sem a resposta', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'run_employee') {
        return Promise.resolve({ status: 'awaitingReview', reviewId: 'rev-1' });
      }
      return Promise.resolve(undefined);
    });
    const view = render(EmployeeRun, props());
    await fireEvent.input(view.getByLabelText('Instrução'), { target: { value: 'Prepare o relatório' } });
    await fireEvent.click(view.getByLabelText(/Exigir revisão do responsável/));
    await fireEvent.click(view.getByRole('button', { name: 'Executar tarefa' }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('run_employee', {
        employeeId: 'emp-1',
        task: 'Prepare o relatório',
        requireReview: true,
        requiredSkillIds: []
      })
    );
    await waitFor(() =>
      expect(view.getByText(/Resultado aguardando revisão/)).toBeTruthy()
    );
    expect(view.queryByText(/Cargos listados/)).toBeNull();
  });

  it('mostra a resposta aprovada na tela de origem ao verificar a decisão', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'run_employee') {
        return Promise.resolve({ status: 'awaitingReview', reviewId: 'rev-1' });
      }
      if (command === 'employee_execution_review') return Promise.resolve(null);
      if (command === 'delivered_review_content') {
        return Promise.resolve(runResult);
      }
      return Promise.resolve(undefined);
    });
    const view = render(EmployeeRun, props());
    await fireEvent.input(view.getByLabelText('Instrução'), { target: { value: 'Prepare o relatório' } });
    await fireEvent.click(view.getByLabelText(/Exigir revisão do responsável/));
    await fireEvent.click(view.getByRole('button', { name: 'Executar tarefa' }));
    await waitFor(() =>
      expect(view.getByText(/Resultado aguardando revisão/)).toBeTruthy()
    );

    await fireEvent.click(view.getByRole('button', { name: 'Verificar decisão da revisão' }));
    await waitFor(() =>
      expect(view.getByText(/Revisão aprovada: o resultado foi entregue/)).toBeTruthy()
    );
    expect(view.getByText('Cargos listados.')).toBeTruthy();
    expect(invokeMock).toHaveBeenCalledWith('delivered_review_content', { reviewId: 'rev-1' });
  });

  it('não mostra conteúdo quando a revisão é encerrada sem entrega', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'run_employee') {
        return Promise.resolve({ status: 'awaitingReview', reviewId: 'rev-1' });
      }
      if (command === 'employee_execution_review') return Promise.resolve(null);
      if (command === 'delivered_review_content') {
        return Promise.reject(new Error('conteúdo retido só é entregue após a aprovação'));
      }
      if (command === 'execution_review_state') return Promise.resolve('rejected');
      return Promise.resolve(undefined);
    });
    const view = render(EmployeeRun, props());
    await fireEvent.input(view.getByLabelText('Instrução'), { target: { value: 'Prepare o relatório' } });
    await fireEvent.click(view.getByLabelText(/Exigir revisão do responsável/));
    await fireEvent.click(view.getByRole('button', { name: 'Executar tarefa' }));
    await waitFor(() =>
      expect(view.getByText(/Resultado aguardando revisão/)).toBeTruthy()
    );

    await fireEvent.click(view.getByRole('button', { name: 'Verificar decisão da revisão' }));
    await waitFor(() =>
      expect(view.getByText(/revisão foi encerrada sem entrega/)).toBeTruthy()
    );
    expect(view.queryByText('Cargos listados.')).toBeNull();
  });

  it('falha transitória da entrega não afirma encerramento nem descarta a revisão', async () => {
    let deliveryAvailable = false;
    invokeMock.mockImplementation((command: string) => {
      if (command === 'run_employee') {
        return Promise.resolve({ status: 'awaitingReview', reviewId: 'rev-1' });
      }
      if (command === 'employee_execution_review') return Promise.resolve(null);
      if (command === 'delivered_review_content') {
        return deliveryAvailable
          ? Promise.resolve(runResult)
          : Promise.reject(new Error('sessão do proprietário bloqueada'));
      }
      if (command === 'execution_review_state') return Promise.resolve('approved');
      return Promise.resolve(undefined);
    });
    const view = render(EmployeeRun, props());
    await fireEvent.input(view.getByLabelText('Instrução'), { target: { value: 'Prepare o relatório' } });
    await fireEvent.click(view.getByLabelText(/Exigir revisão do responsável/));
    await fireEvent.click(view.getByRole('button', { name: 'Executar tarefa' }));
    await waitFor(() =>
      expect(view.getByText(/Resultado aguardando revisão/)).toBeTruthy()
    );

    await fireEvent.click(view.getByRole('button', { name: 'Verificar decisão da revisão' }));
    await waitFor(() =>
      expect(view.getByText(/Não foi possível conferir a revisão agora/)).toBeTruthy()
    );
    expect(view.queryByText(/revisão foi encerrada sem entrega/)).toBeNull();
    expect(view.queryByText('Cargos listados.')).toBeNull();

    // A verificação continua disponível: quando a leitura volta,
    // a resposta aprovada aparece na tela de origem.
    deliveryAvailable = true;
    await fireEvent.click(view.getByRole('button', { name: 'Verificar decisão da revisão' }));
    await waitFor(() =>
      expect(view.getByText(/Revisão aprovada: o resultado foi entregue/)).toBeTruthy()
    );
    expect(view.getByText('Cargos listados.')).toBeTruthy();
  });

  it('não envia aprovação sem o contexto organizacional completo', async () => {
    const view = render(EmployeeRun, props({ positionId: '' }));
    await fireEvent.input(view.getByLabelText('Modelo NVIDIA'), { target: { value: 'nvidia/modelo' } });
    await fireEvent.input(view.getByLabelText('Justificativa'), { target: { value: 'Contexto incompleto' } });
    await fireEvent.click(view.getByRole('button', { name: 'Aprovar modelo' }));

    expect(invokeMock).not.toHaveBeenCalledWith('chat_approve_agent_model', expect.anything());
  });
});

describe('EmployeeRun — competência declarada', () => {
  it('declara as habilidades requeridas marcadas e só lista publicadas da empresa', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'list_skill_library') {
        return Promise.resolve([
          { skill_id: 'skill-1', name: 'Revisar contratos', company_id: 'co-1', version: 2, status: 'published' },
          { skill_id: 'skill-2', name: 'Rascunho interno', company_id: 'co-1', version: 1, status: 'draft' },
          { skill_id: 'skill-3', name: 'De outra empresa', company_id: 'co-2', version: 1, status: 'published' }
        ]);
      }
      if (command === 'run_employee') return Promise.resolve({ status: 'delivered', run: runResult });
      return Promise.resolve(undefined);
    });
    const view = render(EmployeeRun, props());

    const checkbox = await view.findByLabelText(/Revisar contratos \(versão 2\)/);
    expect(view.queryByLabelText(/Rascunho interno/)).toBeNull();
    expect(view.queryByLabelText(/De outra empresa/)).toBeNull();
    await fireEvent.click(checkbox);
    await fireEvent.input(view.getByLabelText('Instrução'), { target: { value: 'Revise o contrato' } });
    await fireEvent.click(view.getByRole('button', { name: 'Executar tarefa' }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('run_employee', {
        employeeId: 'emp-1',
        task: 'Revise o contrato',
        requireReview: false,
        requiredSkillIds: ['skill-1']
      })
    );
  });
});
