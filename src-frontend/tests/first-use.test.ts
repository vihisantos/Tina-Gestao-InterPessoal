import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import FirstUseGuide from '../src/lib/components/FirstUseGuide.svelte';
import {
  decideFirstUse,
  firstUseResumeStep,
  firstUseStepAfterKey,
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

  it('sair da chave vai para a primeira etapa que falta, sem repetir organização', () => {
    // Retomada sem chave: pulou a chave, criou organização e
    // funcionário, fechou e reabriu. Sair da chave não pode cair no
    // formulário vazio de organização.
    expect(
      firstUseStepAfterKey({ hasCompany: false, hasEmployee: false, modelApproved: false })
    ).toBe('organizacao');
    expect(
      firstUseStepAfterKey({ hasCompany: true, hasEmployee: false, modelApproved: false })
    ).toBe('funcionario');
    expect(
      firstUseStepAfterKey({ hasCompany: true, hasEmployee: true, modelApproved: false })
    ).toBe('modelo');
    expect(
      firstUseStepAfterKey({ hasCompany: true, hasEmployee: true, modelApproved: true })
    ).toBe('pronto');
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
      expect.objectContaining({
        employeeId: 'fun1',
        nvidiaModelId: 'modelo-x',
        justification: 'Combina com atendimento.'
      })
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

  // B1 da auditoria da PR #217: quem pulou a chave, criou organização
  // e funcionário, fechou o app e reabriu retoma na chave; ao sair
  // dela vai para o modelo que falta, sem formulário de organização.
  function resumeWithoutKeyMock() {
    let hasKey = false;
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case 'chat_has_key':
          return hasKey;
        case 'chat_set_key':
          hasKey = true;
          return undefined;
        case 'list_companies':
          return [{ id: 'emp1', name: 'Pessoal', kind: 'personal' }];
        case 'list_employee_directory':
          return [
            {
              id: 'fun1',
              name: 'Lia',
              positionId: 'pos1',
              position: 'Atendimento',
              departmentId: 'dep1',
              department: 'Geral',
              companyId: 'emp1',
              company: 'Pessoal',
              active: true
            }
          ];
        case 'chat_list':
          return [];
        case 'chat_employee_approved_model':
          return null;
        case 'chat_recommend_agent_model':
          return {
            recommended_model_id: 'modelo-x',
            justification: 'Combina com atendimento.',
            company_id: 'emp1',
            department_id: 'dep1',
            position_id: 'pos1'
          };
        default:
          throw new Error(`comando inesperado ${command}`);
      }
    });
  }

  it('retomada sem chave com organização e funcionário: pular a chave vai ao modelo', async () => {
    window.localStorage.setItem(FIRST_USE_MARKER_KEY, 'em-andamento');
    resumeWithoutKeyMock();
    const view = render(FirstUseGuide, { props: { onDone: vi.fn() } });
    await view.findByLabelText(/Cole sua chave da NVIDIA/);
    await fireEvent.click(view.getByRole('button', { name: 'Pular por agora' }));
    await waitFor(() => expect(view.getByText(/modelo-x/)).toBeTruthy());
    expect(view.queryByText('Agora, a sua organização')).toBeNull();
    expect(invokeMock).not.toHaveBeenCalledWith('create_company', expect.anything());
  });

  it('retomada sem chave com organização e funcionário: salvar a chave vai ao modelo', async () => {
    window.localStorage.setItem(FIRST_USE_MARKER_KEY, 'em-andamento');
    resumeWithoutKeyMock();
    const view = render(FirstUseGuide, { props: { onDone: vi.fn() } });
    const keyInput = await view.findByLabelText(/Cole sua chave da NVIDIA/);
    await fireEvent.input(keyInput, { target: { value: 'nvapi-exemplo' } });
    await fireEvent.click(view.getByRole('button', { name: 'Salvar no cofre do Windows' }));
    await waitFor(() =>
      expect(
        (view.getByRole('button', { name: 'Continuar' }) as HTMLButtonElement).disabled
      ).toBe(false)
    );
    await fireEvent.click(view.getByRole('button', { name: 'Continuar' }));
    await waitFor(() => expect(view.getByText(/modelo-x/)).toBeTruthy());
    expect(view.queryByText('Agora, a sua organização')).toBeNull();
  });

  it('retomada sem chave só com organização: sair da chave vai ao funcionário', async () => {
    window.localStorage.setItem(FIRST_USE_MARKER_KEY, 'em-andamento');
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'chat_has_key') return false;
      if (command === 'list_companies')
        return [{ id: 'emp1', name: 'Pessoal', kind: 'personal' }];
      return [];
    });
    const view = render(FirstUseGuide, { props: { onDone: vi.fn() } });
    await view.findByLabelText(/Cole sua chave da NVIDIA/);
    await fireEvent.click(view.getByRole('button', { name: 'Pular por agora' }));
    await view.findByLabelText(/Nome dele/);
    expect(view.queryByText('Agora, a sua organização')).toBeNull();
  });

  it('falha no meio da criação do funcionário: nova tentativa não duplica departamento nem cargo', async () => {
    window.localStorage.setItem(FIRST_USE_MARKER_KEY, 'em-andamento');
    let departments: { id: string; name: string; code: string }[] = [];
    let positions: { id: string; name: string }[] = [];
    let employeeAttempts = 0;
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case 'chat_has_key':
          return true;
        case 'list_companies':
          return [{ id: 'emp1', name: 'Pessoal', kind: 'personal' }];
        case 'list_employee_directory':
        case 'chat_list':
          return [];
        case 'list_departments':
          return departments;
        case 'create_department':
          departments = [{ id: 'dep1', name: 'Geral', code: 'GERAL' }];
          return departments[0];
        case 'list_positions':
          return positions;
        case 'create_position':
          positions = [{ id: 'pos1', name: 'Atendimento' }];
          return positions[0];
        case 'create_employee':
          employeeAttempts += 1;
          if (employeeAttempts === 1) throw new Error('falha simulada');
          return { id: 'fun1', name: 'Lia' };
        case 'chat_recommend_agent_model':
          return {
            recommended_model_id: 'modelo-x',
            justification: 'Combina com atendimento.',
            company_id: 'emp1',
            department_id: 'dep1',
            position_id: 'pos1'
          };
        default:
          throw new Error(`comando inesperado ${command}`);
      }
    });
    const view = render(FirstUseGuide, { props: { onDone: vi.fn() } });
    await fireEvent.input(await view.findByLabelText(/Nome dele/), {
      target: { value: 'Lia' }
    });
    await fireEvent.input(view.getByLabelText(/Função/), {
      target: { value: 'Atendimento' }
    });
    await fireEvent.click(view.getByRole('button', { name: 'Criar funcionário' }));
    await waitFor(() => expect(view.getByText(/falha simulada/)).toBeTruthy());
    await fireEvent.click(view.getByRole('button', { name: 'Criar funcionário' }));
    await waitFor(() => expect(view.getByText(/modelo-x/)).toBeTruthy());
    const calls = invokeMock.mock.calls.map(([command]) => command);
    expect(calls.filter((command) => command === 'create_department')).toHaveLength(1);
    expect(calls.filter((command) => command === 'create_position')).toHaveLength(1);
    expect(calls.filter((command) => command === 'create_employee')).toHaveLength(2);
  });
});

// M1 da auditoria da PR #248: nas etapas com formulário a barra de
// ações fica fora do form e o botão de enviar é ligado por form=.
// O clique nesse botão já era provado pelo fluxo completo; faltava o
// Enter nos campos (submissão implícita).
//
// Limite honesto do ambiente: o jsdom NÃO implementa a submissão
// implícita — disparar keydown Enter num campo preenchido, com o
// botão habilitado, não envia nada (conferido em sonda antes deste
// teste). Então estes casos não fingem apertar Enter de verdade.
// Pela especificação HTML, o Enter num campo de texto dispara o
// clique no botão padrão do formulário, que é o primeiro botão de
// enviar associado a ele em ordem de árvore; o envio então passa
// pela validação nativa (required) e pelo evento submit com esse
// botão como submitter. É esse caminho que dá para provar aqui, via
// form.requestSubmit(botãoPadrão): botão padrão único e associado
// mesmo fora do form, validação barrando campo obrigatório vazio,
// submitter correto e handler de submit executando a criação.
// O que continua sem prova automatizada é só o gesto físico do
// Enter no navegador/WebView real, que depende do motor, não do
// código da Tina.
describe('primeiro uso: Enter nas etapas com formulário', () => {
  function defaultSubmitButton(
    container: HTMLElement,
    form: HTMLFormElement
  ): HTMLButtonElement {
    // Botão padrão pela especificação: primeiro botão de enviar, em
    // ordem de árvore, cujo dono é este formulário — inclusive o
    // ligado por form= fora dele. Precisa ser único, senão o Enter
    // poderia cair em outro botão.
    const candidates = Array.from(container.querySelectorAll('button')).filter(
      (button) => button.type === 'submit' && button.form === form
    );
    expect(candidates).toHaveLength(1);
    return candidates[0];
  }

  it('organização: botão padrão fora do form, required barra vazio e envio válido cria', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'create_company')
        return { id: 'emp1', name: 'Pessoal', kind: 'personal' };
      return [];
    });
    const view = render(FirstUseGuide, {
      props: { onDone: vi.fn(), preview: 'organizacao' as const }
    });
    const form = view.container.querySelector('form') as HTMLFormElement;
    const submit = defaultSubmitButton(view.container, form);
    expect(submit.textContent).toContain('Criar e continuar');
    expect(form.contains(submit)).toBe(false);
    const name = view.getByLabelText(/^Nome/) as HTMLInputElement;
    expect(name.type).toBe('text');
    expect(name.required).toBe(true);
    expect(name.form).toBe(form);

    // Vazio: botão padrão desabilitado pelo trim() e validação
    // nativa reprova; tentar enviar pelo caminho da submissão não
    // dispara submit nem cria nada.
    let submitEvents = 0;
    let lastSubmitter: HTMLElement | null = null;
    form.addEventListener('submit', (event) => {
      submitEvents += 1;
      lastSubmitter = (event as SubmitEvent).submitter;
    });
    expect(submit.disabled).toBe(true);
    expect(name.validity.valueMissing).toBe(true);
    expect(form.checkValidity()).toBe(false);
    form.requestSubmit(submit);
    expect(submitEvents).toBe(0);
    expect(invokeMock).not.toHaveBeenCalledWith('create_company', expect.anything());

    // Só espaços: o required nativo aceita, mas o botão segue
    // desabilitado e a guarda do handler recusa — nenhum caminho
    // de envio cria organização sem nome de verdade.
    await fireEvent.input(name, { target: { value: '   ' } });
    expect(form.checkValidity()).toBe(true);
    expect(submit.disabled).toBe(true);
    form.requestSubmit(submit);
    expect(invokeMock).not.toHaveBeenCalledWith('create_company', expect.anything());

    // Preenchido: botão padrão habilitado, envio pelo caminho da
    // submissão implícita chega ao handler com o botão de fora do
    // form como submitter e avança para o funcionário.
    await fireEvent.input(name, { target: { value: 'Pessoal' } });
    expect(submit.disabled).toBe(false);
    expect(form.checkValidity()).toBe(true);
    form.requestSubmit(submit);
    await view.findByLabelText(/Nome dele/);
    expect(lastSubmitter).toBe(submit);
    expect(invokeMock).toHaveBeenCalledWith('create_company', {
      request: { name: 'Pessoal', kind: 'personal' }
    });
  });

  it('funcionário: dois required barram envio incompleto e envio válido cria', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case 'list_departments':
        case 'list_positions':
          return [];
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
            company_id: 'preview',
            department_id: 'dep1',
            position_id: 'pos1'
          };
        default:
          return [];
      }
    });
    const view = render(FirstUseGuide, {
      props: { onDone: vi.fn(), preview: 'funcionario' as const }
    });
    const form = view.container.querySelector('form') as HTMLFormElement;
    const submit = defaultSubmitButton(view.container, form);
    expect(submit.textContent).toContain('Criar funcionário');
    expect(form.contains(submit)).toBe(false);
    const name = view.getByLabelText(/Nome dele/) as HTMLInputElement;
    const role = view.getByLabelText(/Função/) as HTMLInputElement;
    for (const field of [name, role]) {
      expect(field.type).toBe('text');
      expect(field.required).toBe(true);
      expect(field.form).toBe(form);
    }

    let submitEvents = 0;
    let lastSubmitter: HTMLElement | null = null;
    form.addEventListener('submit', (event) => {
      submitEvents += 1;
      lastSubmitter = (event as SubmitEvent).submitter;
    });

    // Só o nome: função obrigatória vazia mantém o botão padrão
    // desabilitado e a validação barra o envio, sem criar nada.
    await fireEvent.input(name, { target: { value: 'Lia' } });
    expect(submit.disabled).toBe(true);
    expect(role.validity.valueMissing).toBe(true);
    expect(form.checkValidity()).toBe(false);
    form.requestSubmit(submit);
    expect(submitEvents).toBe(0);
    expect(invokeMock).not.toHaveBeenCalledWith('create_employee', expect.anything());

    // Completo: envio pelo caminho da submissão implícita cria o
    // funcionário e avança para a etapa do modelo.
    await fireEvent.input(role, { target: { value: 'Atendimento' } });
    expect(submit.disabled).toBe(false);
    expect(form.checkValidity()).toBe(true);
    form.requestSubmit(submit);
    await waitFor(() => expect(view.getByText(/modelo-x/)).toBeTruthy());
    expect(lastSubmitter).toBe(submit);
    expect(invokeMock).toHaveBeenCalledWith('create_employee', {
      request: {
        position_id: 'pos1',
        name: 'Lia',
        responsibilities: null,
        supervisor_id: null
      }
    });
  });
});
