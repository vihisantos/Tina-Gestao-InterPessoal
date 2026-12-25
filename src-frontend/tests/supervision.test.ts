import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  allowedTransitions,
  approvalQueue,
  auditActionLabel,
  auditExecutorLabel,
  auditPersonLabel,
  auditResourceLabel,
  canTransition,
  capacityResolutionOptions,
  capacityResponsibleLabel,
  classifyReviewReturn,
  fileCapacityReport,
  listCompanyCapacityReports,
  resolveCapacityReport,
  currentDelegationLink,
  delegationActions,
  decideExecutionReview,
  deliveredReviewContent,
  employeeExecutionReview,
  employeeOperationalHistory,
  executionReviewState,
  employeeResponsibility,
  hasVisibleContent,
  isValidTransitionReason,
  listAgentAuditEvents,
  listCompanyExecutionReviews,
  listCompanyOperationalStates,
  presenceRows,
  presenceTone,
  responsibleLabel,
  routeDemand,
  routeLoadLabel,
  reviewByEmployee,
  reviewContentText,
  supervisionActions,
  supervisionCentralMetrics,
  supervisionCentralSummary,
  transitionActorLabel,
  transitionEmployeeState,
  transitionResponsibleLabel,
  verificationMessage,
  verifyAgentAuditHistory,
  type AuditEventRecord,
  type ExecutionReview,
  type OperationalSnapshot,
  type OperationalState,
  type OperationalTransition,
  type Responsibility,
  type SupervisionCentralMetrics
} from '../src/lib/supervision';
import type { EmployeeDirectoryEntry } from '../src/lib/personnel';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(undefined);
});

const ALL_STATES: OperationalState[] = [
  'available',
  'working',
  'awaiting_approval',
  'suspended',
  'terminated'
];

function employee(overrides: Partial<EmployeeDirectoryEntry>): EmployeeDirectoryEntry {
  return {
    id: 'emp-1',
    name: 'Funcionária Um',
    positionId: 'pos-1',
    position: 'Analista',
    departmentId: 'dep-1',
    department: 'Operações',
    companyId: 'comp-1',
    company: 'Empresa A',
    active: true,
    ...overrides
  };
}

function snapshot(overrides: Partial<OperationalSnapshot>): OperationalSnapshot {
  return {
    employeeId: 'emp-1',
    state: 'available',
    cadastralActive: true,
    stateSince: '2026-12-01 10:00:00',
    delegationId: null,
    ...overrides
  };
}

describe('matriz de transições', () => {
  it('espelha exatamente os 14 pares permitidos do backend', () => {
    const allowed = ALL_STATES.flatMap((from) =>
      ALL_STATES.filter((to) => canTransition(from, to)).map((to) => `${from}->${to}`)
    );
    expect(allowed).toHaveLength(14);
    // Aprovação retoma o trabalho; rejeição/conclusão devolve a disponível.
    expect(canTransition('awaiting_approval', 'working')).toBe(true);
    expect(canTransition('awaiting_approval', 'available')).toBe(true);
    // Saltos proibidos e transição para o mesmo estado.
    expect(canTransition('available', 'awaiting_approval')).toBe(false);
    expect(canTransition('suspended', 'working')).toBe(false);
    expect(canTransition('terminated', 'working')).toBe(false);
    for (const state of ALL_STATES) {
      expect(canTransition(state, state)).toBe(false);
    }
  });

  it('lista os destinos permitidos de cada estado', () => {
    expect(allowedTransitions('suspended')).toEqual(['available', 'terminated']);
    expect(allowedTransitions('terminated')).toEqual(['available']);
    expect(allowedTransitions('awaiting_approval')).toContain('working');
  });
});

describe('supervisionActions', () => {
  it('libera aprovar e recusar só para quem aguarda aprovação', () => {
    const actions = supervisionActions('awaiting_approval', true);
    expect(actions.find((action) => action.key === 'approve')?.enabled).toBe(true);
    expect(actions.find((action) => action.key === 'reject')?.enabled).toBe(true);
    expect(actions.find((action) => action.key === 'reinstate')?.enabled).toBe(false);
  });

  it('suspender e desligar valem para estados ativos, com explicação nos demais', () => {
    const working = supervisionActions('working', true);
    expect(working.find((action) => action.key === 'suspend')?.enabled).toBe(true);
    expect(working.find((action) => action.key === 'terminate')?.enabled).toBe(true);

    const terminated = supervisionActions('terminated', true);
    const suspend = terminated.find((action) => action.key === 'suspend');
    expect(suspend?.enabled).toBe(false);
    expect(suspend?.hint).toContain('desligado');
    expect(terminated.find((action) => action.key === 'readmit')?.enabled).toBe(true);
  });

  it('encerrar trabalho vale só para quem está trabalhando com cadastro ativo', () => {
    const finish = supervisionActions('working', true).find(
      (action) => action.key === 'finish'
    );
    expect(finish?.label).toBe('Encerrar trabalho');
    expect(finish?.target).toBe('available');
    expect(finish?.enabled).toBe(true);

    for (const state of ['available', 'awaiting_approval', 'suspended', 'terminated'] as const) {
      expect(
        supervisionActions(state, true).find((action) => action.key === 'finish')?.enabled
      ).toBe(false);
    }

    const inactive = supervisionActions('working', false).find(
      (action) => action.key === 'finish'
    );
    expect(inactive?.enabled).toBe(false);
    expect(inactive?.hint).toContain('desligamento');
  });

  it('readmissão e reintegração exigem cadastro ativo', () => {
    const readmit = supervisionActions('terminated', false).find(
      (action) => action.key === 'readmit'
    );
    expect(readmit?.enabled).toBe(false);
    expect(readmit?.hint).toContain('cadastro ativo');

    const reinstate = supervisionActions('suspended', false).find(
      (action) => action.key === 'reinstate'
    );
    expect(reinstate?.enabled).toBe(false);
    expect(reinstate?.hint).toContain('cadastro ativo');
  });
});

describe('presença e fila de aprovação', () => {
  it('junta diretório e estados sem inventar estado para legado', () => {
    const rows = presenceRows(
      [employee({ id: 'emp-1' }), employee({ id: 'emp-2', name: 'Funcionário Dois' })],
      [snapshot({ employeeId: 'emp-1', state: 'awaiting_approval' })]
    );
    expect(rows[0].snapshot?.state).toBe('awaiting_approval');
    expect(rows[1].snapshot).toBeNull();
    expect(approvalQueue(rows).map((row) => row.employee.id)).toEqual(['emp-1']);
  });
});

describe('motivo visível e presença', () => {
  it('espelha a regra de conteúdo visível do backend', () => {
    expect(hasVisibleContent('Aprovado após revisão')).toBe(true);
    expect(hasVisibleContent('e\u0301')).toBe(true);
    // Vazio, espaços e invisíveis (zero-width, BOM, braille em
    // branco, hieroglifo branco, combinante sem base) não contam.
    for (const invisible of [
      '',
      '   ',
      '\u00a0',
      '\u200b\u200d',
      '\ufeff',
      '\u2800',
      '\u{13441}',
      '\u0301',
      '\ufe0f'
    ]) {
      expect(hasVisibleContent(invisible), JSON.stringify(invisible)).toBe(false);
      expect(isValidTransitionReason(invisible), JSON.stringify(invisible)).toBe(false);
    }
    expect(isValidTransitionReason('  motivo registrado  ')).toBe(true);
  });

  it('cadastro inativo nunca aparece como disponível verde', () => {
    expect(presenceTone(snapshot({ state: 'available', cadastralActive: true }))).toBe('ok');
    expect(presenceTone(snapshot({ state: 'working', cadastralActive: true }))).toBe('ok');
    expect(presenceTone(snapshot({ state: 'available', cadastralActive: false }))).toBe(
      'default'
    );
    expect(presenceTone(snapshot({ state: 'working', cadastralActive: false }))).toBe(
      'default'
    );
    expect(
      presenceTone(snapshot({ state: 'awaiting_approval', cadastralActive: true }))
    ).toBe('default');
  });

  it('vínculo vigente só existe em execução em andamento', () => {
    expect(
      currentDelegationLink(snapshot({ state: 'working', delegationId: 'del-1' }))
    ).toBe('del-1');
    expect(
      currentDelegationLink(
        snapshot({ state: 'awaiting_approval', delegationId: 'del-1' })
      )
    ).toBe('del-1');
    expect(
      currentDelegationLink(snapshot({ state: 'available', delegationId: 'del-1' }))
    ).toBeNull();
    expect(currentDelegationLink(snapshot({ state: 'working' }))).toBeNull();
    expect(currentDelegationLink(null)).toBeNull();
  });
});

describe('rótulos da auditoria', () => {
  it('traduz ações e recursos conhecidos e mantém os demais', () => {
    expect(auditActionLabel('experimental_run')).toBe('Execução experimental');
    expect(auditActionLabel('list_positions')).toBe('Consultar cargos');
    expect(auditActionLabel('acao_futura')).toBe('acao_futura');
    expect(auditResourceLabel('employee')).toBe('funcionário');
    expect(auditResourceLabel('delegation')).toBe('delegação');
    expect(auditResourceLabel('recurso_futuro')).toBe('recurso_futuro');
  });

  it('rotula executor e pessoas fora do diretório sem UUID solto', () => {
    const names = new Map([['emp-1', 'Funcionária Um']]);
    const event: AuditEventRecord = {
      id: 'evt-1',
      employeeId: 'emp-1',
      taskId: 'task-1',
      requesterId: 'owner-uuid-123456',
      delegatorId: null,
      reviewerId: 'emp-1',
      action: 'experimental_run',
      resourceType: 'employee',
      resourceId: 'emp-1',
      outcome: 'executed',
      reason: null,
      modelId: 'modelo',
      modelVersion: '1',
      occurredAt: '2026-12-01 10:00:00',
      payloadDigest: 'digest',
      previousDigest: null,
      eventDigest: 'digest'
    };
    expect(auditExecutorLabel(event, names, 'Funcionária Um')).toBe('Funcionária Um');
    expect(auditPersonLabel('emp-1', names)).toBe('Funcionária Um');
    expect(auditPersonLabel('owner-uuid-123456', names)).toContain('Fora do diretório');
    expect(auditPersonLabel(null, names)).toBe('—');
  });
});

describe('rótulos de responsabilidade e ator', () => {
  const responsibility: Responsibility = {
    employeeId: 'emp-1',
    responsibleEmployeeId: 'sup-2',
    chain: [
      {
        employeeId: 'sup-1',
        name: 'Superior Direto',
        depth: 1,
        cadastralActive: true,
        state: 'suspended',
        eligible: false
      },
      {
        employeeId: 'sup-2',
        name: 'Gerente',
        depth: 2,
        cadastralActive: true,
        state: 'working',
        eligible: true
      }
    ]
  };

  it('nomeia o primeiro elo elegível como responsável', () => {
    expect(responsibleLabel(responsibility)).toBe('Gerente');
  });

  it('sem elo apto, a responsabilidade é do proprietário', () => {
    expect(
      responsibleLabel({ ...responsibility, responsibleEmployeeId: null })
    ).toBe('Proprietário');
  });

  it('resolve ator e responsável da transição pelo diretório', () => {
    const names = new Map([
      ['sup-1', 'Superior Direto'],
      ['sup-2', 'Gerente']
    ]);
    const transition: OperationalTransition = {
      previousState: 'awaiting_approval',
      newState: 'working',
      origin: 'supervisor',
      reason: 'Aprovado',
      actorId: 'sup-1',
      delegationId: 'del-1',
      responsibleId: 'sup-2',
      occurredAt: '2026-12-01 11:00:00'
    };
    expect(transitionActorLabel(transition, names)).toBe('Superior Direto');
    expect(transitionResponsibleLabel(transition, names)).toBe('Gerente');
    expect(
      transitionResponsibleLabel({ ...transition, responsibleId: null }, names)
    ).toBe('Proprietário');
    expect(
      transitionActorLabel({ ...transition, origin: 'owner', actorId: 'owner-1' }, names)
    ).toBe('Proprietário');
  });
});

describe('verificationMessage', () => {
  it('descreve histórico íntegro com as contagens', () => {
    expect(
      verificationMessage({ employeeId: 'emp-1', valid: true, credentials: 2, events: 7 })
    ).toContain('Histórico íntegro');
    expect(
      verificationMessage({ employeeId: 'emp-1', valid: true, credentials: 2, events: 7 })
    ).toContain('7 evento(s)');
  });

  it('descreve divergência sem prometer reconstrução automática', () => {
    const message = verificationMessage({
      employeeId: 'emp-1',
      valid: false,
      credentials: 1,
      events: 3
    });
    expect(message).toContain('divergência');
    expect(message).toContain('bloqueadas');
  });
});

describe('commands de supervisão', () => {
  it('lista os estados da empresa pelo command de presença', async () => {
    await listCompanyOperationalStates('comp-1');
    expect(invokeMock).toHaveBeenCalledWith('list_company_operational_states', {
      companyId: 'comp-1'
    });
  });

  it('transiciona só com estado, motivo e delegação opcional', async () => {
    await transitionEmployeeState('emp-1', {
      newState: 'working',
      reason: 'Aprovado após revisão',
      delegationId: 'del-1'
    });
    expect(invokeMock).toHaveBeenCalledWith('transition_employee_state', {
      employeeId: 'emp-1',
      request: { newState: 'working', reason: 'Aprovado após revisão', delegationId: 'del-1' }
    });
  });

  it('consulta histórico e cadeia pelos commands próprios', async () => {
    await employeeOperationalHistory('emp-1');
    expect(invokeMock).toHaveBeenCalledWith('employee_operational_history', {
      employeeId: 'emp-1'
    });
    await employeeResponsibility('emp-1');
    expect(invokeMock).toHaveBeenCalledWith('employee_responsibility', {
      employeeId: 'emp-1'
    });
  });
});

describe('commands de auditoria', () => {
  it('consulta eventos com filtros e limite padrão', async () => {
    await listAgentAuditEvents('emp-1', { outcome: 'denied', occurredFrom: '2026-12-01' });
    expect(invokeMock).toHaveBeenCalledWith('list_agent_audit_events', {
      employeeId: 'emp-1',
      outcome: 'denied',
      occurredFrom: '2026-12-01',
      occurredTo: null,
      limit: 100
    });
  });

  it('verifica a integridade pelo command existente', async () => {
    await verifyAgentAuditHistory('emp-1');
    expect(invokeMock).toHaveBeenCalledWith('verify_agent_audit_history', {
      employeeId: 'emp-1'
    });
  });
});

describe('revisão de execução (issue #158)', () => {
  function review(overrides: Partial<ExecutionReview>): ExecutionReview {
    return {
      reviewId: 'rev-1',
      employeeId: 'emp-1',
      taskId: 'task-1',
      delegationId: null,
      action: 'experimental_run',
      resourceType: 'employee',
      resourceId: 'emp-1',
      modelId: 'nvidia/modelo',
      content: { answer: 'Relatório pronto.' },
      integrityBlocked: false,
      state: 'pending',
      createdAt: '2026-12-18 10:00:00',
      ...overrides
    };
  }

  it('indexa revisões ativas por funcionário', () => {
    const byEmployee = reviewByEmployee([
      review({}),
      review({ reviewId: 'rev-2', employeeId: 'emp-2' })
    ]);
    expect(byEmployee.get('emp-1')?.reviewId).toBe('rev-1');
    expect(byEmployee.get('emp-2')?.reviewId).toBe('rev-2');
    expect(byEmployee.get('emp-3')).toBeUndefined();
  });

  it('exibe a resposta retida e cai para JSON sem inventar texto', () => {
    expect(reviewContentText({ answer: 'Relatório pronto.' })).toBe('Relatório pronto.');
    expect(reviewContentText('texto direto')).toBe('texto direto');
    expect(reviewContentText({ itens: [1, 2] })).toContain('"itens"');
    expect(reviewContentText({ answer: '   ' })).toContain('answer');
  });

  it('resume o quadro de supervisão do Comando Central', () => {
    const metrics: SupervisionCentralMetrics = {
      available: 3,
      working: 1,
      awaitingApproval: 2,
      suspended: 1,
      terminated: 1,
      totalEmployees: 8,
      pendingReviews: 2,
      queue: []
    };
    expect(supervisionCentralSummary(metrics)).toEqual([
      { label: 'Disponíveis', value: 3 },
      { label: 'Trabalhando', value: 1 },
      { label: 'Aguardando aprovação', value: 2 },
      { label: 'Suspensos', value: 1 },
      { label: 'Desligados', value: 1 },
      { label: 'Resultados aguardando revisão', value: 2 }
    ]);
  });

  it('decide e lista revisões pelos commands próprios', async () => {
    await listCompanyExecutionReviews('comp-1');
    expect(invokeMock).toHaveBeenCalledWith('list_company_execution_reviews', {
      companyId: 'comp-1'
    });
    await decideExecutionReview('rev-1', true, 'Revisei e está de acordo');
    expect(invokeMock).toHaveBeenCalledWith('decide_execution_review', {
      reviewId: 'rev-1',
      request: { approve: true, reason: 'Revisei e está de acordo' }
    });
    await decideExecutionReview('rev-1', false, 'Faltou a fonte dos números');
    expect(invokeMock).toHaveBeenCalledWith('decide_execution_review', {
      reviewId: 'rev-1',
      request: { approve: false, reason: 'Faltou a fonte dos números' }
    });
    await supervisionCentralMetrics();
    expect(invokeMock).toHaveBeenCalledWith('supervision_central_metrics');
  });

  it('mantém a revisão bloqueada por integridade indexada sem expor conteúdo', () => {
    const blocked = review({ integrityBlocked: true, content: null });
    const byEmployee = reviewByEmployee([blocked, review({ reviewId: 'rev-2', employeeId: 'emp-2' })]);
    expect(byEmployee.get('emp-1')?.integrityBlocked).toBe(true);
    expect(byEmployee.get('emp-1')?.content).toBeNull();
    expect(byEmployee.get('emp-2')?.integrityBlocked).toBe(false);
  });

  it('consulta a revisão ativa e o conteúdo entregue pelos commands próprios', async () => {
    await employeeExecutionReview('emp-1');
    expect(invokeMock).toHaveBeenCalledWith('employee_execution_review', {
      employeeId: 'emp-1'
    });
    await deliveredReviewContent('rev-1');
    expect(invokeMock).toHaveBeenCalledWith('delivered_review_content', {
      reviewId: 'rev-1'
    });
    await executionReviewState('rev-1');
    expect(invokeMock).toHaveBeenCalledWith('execution_review_state', {
      reviewId: 'rev-1'
    });
  });

  it('classifica o retorno da revisão à tela de origem', () => {
    const base = {
      activeReviewId: null,
      activeLookupFailed: false,
      pendingReviewId: 'rev-1',
      deliveredContent: null,
      deliveredLookupFailed: false
    };
    expect(classifyReviewReturn({ ...base, activeReviewId: 'rev-1' })).toBe('pending');
    expect(
      classifyReviewReturn({ ...base, deliveredContent: { answer: 'Aprovado.' } })
    ).toBe('approved');
    expect(classifyReviewReturn({ ...base, activeLookupFailed: true })).toBe('blocked');
    // Encerramento sem entrega só com o estado rejeitado
    // confirmado pelo backend.
    expect(
      classifyReviewReturn({
        ...base,
        deliveredLookupFailed: true,
        decisionState: 'rejected'
      })
    ).toBe('closed');
    // Revisão ativa de outra execução não é a aguardada: com o
    // estado rejeitado confirmado, o desfecho é encerramento.
    expect(
      classifyReviewReturn({
        ...base,
        activeReviewId: 'rev-9',
        deliveredLookupFailed: true,
        decisionState: 'rejected'
      })
    ).toBe('closed');
    // Falha transitória da leitura de entrega com a revisão
    // aprovada não vira encerramento: bloqueia sem afirmar o
    // desfecho, mantendo a verificação disponível.
    expect(
      classifyReviewReturn({
        ...base,
        deliveredLookupFailed: true,
        decisionState: 'approved'
      })
    ).toBe('blocked');
    // Sem estado confirmado (consulta do estado falhou ou não
    // rodou), a falha de entrega também não afirma encerramento.
    expect(classifyReviewReturn({ ...base, deliveredLookupFailed: true })).toBe('blocked');
    expect(
      classifyReviewReturn({
        ...base,
        deliveredLookupFailed: true,
        decisionStateLookupFailed: true
      })
    ).toBe('blocked');
    // Estado ainda pendente no backend continua pendente.
    expect(
      classifyReviewReturn({
        ...base,
        deliveredLookupFailed: true,
        decisionState: 'deciding'
      })
    ).toBe('pending');
  });
});

describe('reportes de incapacidade', () => {
  it('transitório não oferece contratação nem medida de incapacidade', () => {
    expect(capacityResolutionOptions('transient_retry').map((option) => option.code)).toEqual([
      'retry_succeeded',
      'dismissed'
    ]);
  });

  it('incapacidade escalada não se resolve como nova tentativa', () => {
    const codes = capacityResolutionOptions('escalated_to_supervisor').map(
      (option) => option.code
    );
    expect(codes).toContain('hiring_requested');
    expect(codes).not.toContain('retry_succeeded');
  });

  it('rótulo de responsabilidade distingue supervisor e proprietário', () => {
    const base = {
      reportId: 'rep-1',
      employeeId: 'emp-1',
      employeeName: 'Funcionária Um',
      taskId: 'tarefa-1',
      reasonCode: 'missing_skill' as const,
      reasonLabel: 'falta de habilidade',
      handling: 'escalated_to_supervisor' as const,
      contextSummary: 'contexto',
      evidence: [],
      state: 'open' as const,
      resolutionCode: null,
      resolutionNote: null,
      createdAt: '2026-12-21 10:00:00',
      resolvedAt: null
    };
    expect(
      capacityResponsibleLabel({ ...base, supervisorId: 'sup-1', supervisorName: 'Supervisora' })
    ).toBe('Supervisor: Supervisora');
    expect(capacityResponsibleLabel({ ...base, supervisorId: null, supervisorName: null })).toContain(
      'proprietário'
    );
  });

  it('registra, lista e resolve pelos commands próprios sem declarar supervisor', async () => {
    await fileCapacityReport('emp-1', {
      taskId: 'tarefa-1',
      reasonCode: 'missing_skill',
      contextSummary: 'contexto suficiente',
      evidence: []
    });
    expect(invokeMock).toHaveBeenCalledWith('file_capacity_report', {
      employeeId: 'emp-1',
      request: {
        taskId: 'tarefa-1',
        reasonCode: 'missing_skill',
        contextSummary: 'contexto suficiente',
        evidence: []
      }
    });
    await listCompanyCapacityReports('comp-1', true);
    expect(invokeMock).toHaveBeenCalledWith('list_company_capacity_reports', {
      companyId: 'comp-1',
      onlyOpen: true
    });
    await resolveCapacityReport('rep-1', 'trained', null);
    expect(invokeMock).toHaveBeenCalledWith('resolve_capacity_report', {
      reportId: 'rep-1',
      request: { resolutionCode: 'trained', resolutionNote: null }
    });
  });
});

describe('delegação controlada', () => {
  it('oferece só as ações da máquina de estados', () => {
    expect(delegationActions({ state: 'proposed', requiresApproval: true })).toEqual([
      'submit',
      'cancel'
    ]);
    expect(delegationActions({ state: 'proposed', requiresApproval: false })).toEqual([
      'approve',
      'cancel'
    ]);
    expect(
      delegationActions({ state: 'awaiting_approval', requiresApproval: true })
    ).toEqual(['approve', 'cancel']);
    expect(delegationActions({ state: 'executing', requiresApproval: true })).toEqual([
      'await',
      'complete',
      'fail',
      'cancel'
    ]);
    expect(delegationActions({ state: 'awaiting', requiresApproval: true })).toEqual([
      'resume',
      'complete',
      'fail',
      'cancel'
    ]);
    for (const state of ['completed', 'failed', 'cancelled'] as const) {
      expect(delegationActions({ state, requiresApproval: true })).toEqual([]);
    }
  });
});

describe('roteamento de demanda', () => {
  it('consulta a rota só com seletores, sem criar delegação', async () => {
    invokeMock.mockResolvedValue({
      companyId: 'comp-1',
      departmentId: null,
      requiredSkillIds: ['skill-1'],
      candidates: [],
      recommendedEmployeeId: null,
      noCandidateReason: 'sem candidato: nenhum funcionário desta empresa tem todas as habilidades requeridas publicadas e vinculadas'
    });
    const outcome = await routeDemand({
      companyId: 'comp-1',
      departmentId: null,
      requiredSkillIds: ['skill-1']
    });
    expect(invokeMock).toHaveBeenCalledWith('route_demand', {
      request: { companyId: 'comp-1', departmentId: null, requiredSkillIds: ['skill-1'] }
    });
    expect(outcome.noCandidateReason).toContain('sem candidato');
  });

  it('rotula a carga de delegações abertas do candidato', () => {
    expect(routeLoadLabel({ openDelegations: 0 })).toBe('sem delegação aberta');
    expect(routeLoadLabel({ openDelegations: 1 })).toBe('1 delegação aberta');
    expect(routeLoadLabel({ openDelegations: 3 })).toBe('3 delegações abertas');
  });
});
