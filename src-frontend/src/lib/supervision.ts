/**
 * Supervisão de estados operacionais e auditoria de agentes
 * (issues #61 e #56).
 *
 * Tipos espelham os DTOs do backend (camelCase) e as funções chamam
 * os commands Tauri de `src-tauri/src/commands/operational_state.rs`
 * e `agent_audit.rs`. Toda validação de escopo, matriz de transições
 * e cadeia de responsabilidade acontece no backend; aqui só
 * transportamos seletores e o motivo digitado pelo proprietário.
 *
 * Nenhum pedido de transição carrega origem, ator ou responsável: a
 * origem gravada é a do proprietário e o responsável é resolvido
 * pela cadeia de supervisão no backend.
 */
import { invoke } from '@tauri-apps/api/core';
import type { EmployeeDirectoryEntry } from './personnel';

export type OperationalState =
  | 'available'
  | 'working'
  | 'awaiting_approval'
  | 'suspended'
  | 'terminated';

export type TransitionOrigin =
  | 'system'
  | 'owner'
  | 'supervisor'
  | 'employee'
  | 'executor'
  | 'recovery';

export type AuditOutcome = 'executed' | 'denied' | 'failed';

/** Estado operacional atual de um funcionário (lista de presença). */
export type OperationalSnapshot = {
  employeeId: string;
  state: OperationalState;
  cadastralActive: boolean;
  stateSince: string;
  delegationId: string | null;
};

/** Transição registrada do histórico operacional. */
export type OperationalTransition = {
  previousState: OperationalState | null;
  newState: OperationalState;
  origin: TransitionOrigin;
  reason: string;
  actorId: string | null;
  delegationId: string | null;
  responsibleId: string | null;
  occurredAt: string;
};

/** Elo da cadeia de responsabilidade de um funcionário. */
export type ResponsibilityLink = {
  employeeId: string;
  name: string;
  depth: number;
  cadastralActive: boolean;
  state: OperationalState;
  eligible: boolean;
};

/** Resolução da cadeia de responsabilidade de um funcionário. */
export type Responsibility = {
  employeeId: string;
  responsibleEmployeeId: string | null;
  chain: ResponsibilityLink[];
};

/** Dados de uma transição pedida pelo proprietário. */
export type TransitionEmployeeStateRequest = {
  newState: OperationalState;
  reason: string;
  delegationId?: string | null;
};

/** Evento de auditoria assinado exposto para consulta (minimizado). */
export type AuditEventRecord = {
  id: string;
  employeeId: string;
  taskId: string;
  requesterId: string;
  delegatorId: string | null;
  reviewerId: string | null;
  action: string;
  resourceType: string;
  resourceId: string;
  outcome: AuditOutcome;
  reason: string | null;
  modelId: string;
  modelVersion: string;
  occurredAt: string;
  payloadDigest: string;
  previousDigest: string | null;
  eventDigest: string;
};

/** Resultado da verificação de integridade do histórico de auditoria. */
export type AuditHistoryVerification = {
  employeeId: string;
  valid: boolean;
  credentials: number;
  events: number;
};

/** Empresa disponível para seleção na supervisão. */
export type CompanyOption = {
  id: string;
  name: string;
};

export const STATE_LABELS: Record<OperationalState, string> = {
  available: 'Disponível',
  working: 'Trabalhando',
  awaiting_approval: 'Aguardando aprovação',
  suspended: 'Suspenso',
  terminated: 'Desligado'
};

export const ORIGIN_LABELS: Record<TransitionOrigin, string> = {
  system: 'Sistema',
  owner: 'Proprietário',
  supervisor: 'Superior',
  employee: 'Funcionário',
  executor: 'Executor',
  recovery: 'Recuperação'
};

export const AUDIT_OUTCOME_LABELS: Record<AuditOutcome, string> = {
  executed: 'Executado',
  denied: 'Negado',
  failed: 'Falhou'
};

/**
 * Matriz de transições permitidas, espelhando os mesmos 14 pares do
 * backend (`OperationalState::can_transition_to`). A tela usa o
 * espelho só para apresentar ações; quem decide é o backend.
 */
const ALLOWED_TRANSITIONS: Record<OperationalState, OperationalState[]> = {
  available: ['working', 'suspended', 'terminated'],
  working: ['available', 'awaiting_approval', 'suspended', 'terminated'],
  awaiting_approval: ['working', 'available', 'suspended', 'terminated'],
  suspended: ['available', 'terminated'],
  terminated: ['available']
};

/** Estados alcançáveis a partir do estado atual, pela matriz. */
export function allowedTransitions(state: OperationalState): OperationalState[] {
  return [...ALLOWED_TRANSITIONS[state]];
}

/** `true` quando a transição consta da matriz permitida. */
export function canTransition(from: OperationalState, to: OperationalState): boolean {
  return ALLOWED_TRANSITIONS[from].includes(to);
}

/**
 * Caracteres desenhados como branco apesar da categoria Unicode
 * (preenchimentos hangul, braille em branco, hieroglifos brancos):
 * as mesmas exceções do backend (`is_visible_base_char`).
 */
const INVISIBLE_BASE_EXCEPTIONS = new Set([
  0x115f, 0x1160, 0x2800, 0x3164, 0xffa0, 0x13441, 0x13442
]);

/** Categorias com glifo próprio: letras, números, pontuação e símbolos. */
const VISIBLE_BASE = /[\p{L}\p{N}\p{P}\p{S}]/u;

/**
 * `true` quando o texto tem ao menos um caractere visível, com a
 * mesma regra do backend (`has_visible_content`): vazio, só com
 * espaços, só com formatação invisível ou só com marcas combinantes
 * sem base não conta como conteúdo.
 */
export function hasVisibleContent(text: string): boolean {
  for (const char of text) {
    const codePoint = char.codePointAt(0);
    if (codePoint !== undefined && INVISIBLE_BASE_EXCEPTIONS.has(codePoint)) {
      continue;
    }
    if (VISIBLE_BASE.test(char)) return true;
  }
  return false;
}

/**
 * Gate do motivo de uma transição na tela, espelhando a validação
 * do backend (`validate_transition_reason`): motivo sem conteúdo
 * visível não libera as ações.
 */
export function isValidTransitionReason(reason: string): boolean {
  return hasVisibleContent(reason.trim());
}

/** Ação de supervisão apresentada na tela para um funcionário. */
export type SupervisionAction = {
  /** Identificador estável da ação. */
  key:
    | 'approve'
    | 'reject'
    | 'finish'
    | 'suspend'
    | 'reinstate'
    | 'terminate'
    | 'readmit';
  /** Rótulo do botão. */
  label: string;
  /** Estado destino da transição. */
  target: OperationalState;
  /** `true` quando a ação vale para o estado (e cadastro) atuais. */
  enabled: boolean;
  /** Explicação curta quando a ação não vale agora. */
  hint: string;
};

/**
 * Ações do proprietário para um funcionário, sempre na mesma ordem:
 * aprovar, recusar, encerrar trabalho, suspender, reintegrar,
 * desligar e readmitir. Ações fora da matriz (ou bloqueadas pelo
 * cadastro inativo) vêm desabilitadas com a explicação, para a tela
 * nunca prometer uma transição que o backend recusaria.
 */
export function supervisionActions(
  state: OperationalState,
  cadastralActive: boolean
): SupervisionAction[] {
  const awaitingHint = 'Só vale para quem está aguardando aprovação.';
  const readmitBlocked = !cadastralActive
    ? 'A readmissão exige o cadastro ativo: reative o funcionário antes.'
    : 'Só vale para quem está desligado.';
  return [
    {
      key: 'approve',
      label: 'Aprovar',
      target: 'working',
      enabled: state === 'awaiting_approval',
      hint: awaitingHint
    },
    {
      key: 'reject',
      label: 'Recusar',
      target: 'available',
      enabled: state === 'awaiting_approval',
      hint: awaitingHint
    },
    {
      key: 'finish',
      label: 'Encerrar trabalho',
      target: 'available',
      enabled: state === 'working' && cadastralActive,
      hint: cadastralActive
        ? 'Só vale para quem está trabalhando.'
        : 'Com o cadastro inativo, encerre pelo desligamento.'
    },
    {
      key: 'suspend',
      label: 'Suspender',
      target: 'suspended',
      enabled: canTransition(state, 'suspended'),
      hint: 'Quem já está suspenso ou desligado não pode ser suspenso de novo.'
    },
    {
      key: 'reinstate',
      label: 'Reintegrar',
      target: 'available',
      enabled: state === 'suspended' && cadastralActive,
      hint: cadastralActive
        ? 'Só vale para quem está suspenso.'
        : 'A reintegração exige o cadastro ativo: reative o funcionário antes.'
    },
    {
      key: 'terminate',
      label: 'Desligar',
      target: 'terminated',
      enabled: canTransition(state, 'terminated'),
      hint: 'Quem já está desligado não pode ser desligado de novo.'
    },
    {
      key: 'readmit',
      label: 'Readmitir',
      target: 'available',
      enabled: state === 'terminated' && cadastralActive,
      hint: readmitBlocked
    }
  ];
}

/**
 * Rótulo de quem responde pelo funcionário agora: o primeiro elo
 * elegível da cadeia, ou o proprietário quando nenhum superior pode
 * responder.
 */
export function responsibleLabel(responsibility: Responsibility): string {
  const link = responsibility.chain.find(
    (candidate) => candidate.employeeId === responsibility.responsibleEmployeeId
  );
  return link ? link.name : 'Proprietário';
}

/** Rótulo do responsável gravado numa transição (nulo = proprietário). */
export function transitionResponsibleLabel(
  transition: OperationalTransition,
  nameById: ReadonlyMap<string, string>
): string {
  if (!transition.responsibleId) return 'Proprietário';
  return nameById.get(transition.responsibleId) ?? 'Superior da cadeia';
}

/**
 * Rótulo do ator de uma transição: o nome resolvido pelo diretório
 * quando o ator é um funcionário; a origem do proprietário é
 * apresentada como proprietário; sem identidade confiável, o rótulo
 * é o da origem.
 */
export function transitionActorLabel(
  transition: OperationalTransition,
  nameById: ReadonlyMap<string, string>
): string {
  if (transition.actorId) {
    const name = nameById.get(transition.actorId);
    if (name) return name;
  }
  return ORIGIN_LABELS[transition.origin];
}

/** Linha de presença: funcionário do diretório com seu estado atual. */
export type PresenceRow = {
  employee: EmployeeDirectoryEntry;
  snapshot: OperationalSnapshot | null;
};

/**
 * Junta o diretório da empresa com os estados operacionais. Quem
 * ainda não tem evento registrado (banco legado) aparece sem estado:
 * a tela oferece registrar o estado inicial pelo backend, em vez de
 * inventar um estado.
 */
export function presenceRows(
  employees: EmployeeDirectoryEntry[],
  snapshots: OperationalSnapshot[]
): PresenceRow[] {
  const byId = new Map(snapshots.map((snapshot) => [snapshot.employeeId, snapshot]));
  return employees.map((employee) => ({
    employee,
    snapshot: byId.get(employee.id) ?? null
  }));
}

/** Funcionários aguardando aprovação, na ordem da lista de presença. */
export function approvalQueue(rows: PresenceRow[]): PresenceRow[] {
  return rows.filter((row) => row.snapshot?.state === 'awaiting_approval');
}

/**
 * Tom do selo de presença: verde só para quem pode trabalhar agora
 * (cadastro ativo e estado disponível/trabalhando). Cadastro inativo
 * nunca aparece como disponível verde, mesmo quando o estado
 * operacional ainda é `available` — a desativação cadastral não
 * transiciona o estado operacional.
 */
export function presenceTone(snapshot: OperationalSnapshot): 'ok' | 'default' {
  return snapshot.cadastralActive &&
    (snapshot.state === 'available' || snapshot.state === 'working')
    ? 'ok'
    : 'default';
}

/**
 * Delegação vinculada à execução em andamento, quando houver: o elo
 * vigente de quem está trabalhando ou aguardando aprovação. Na tela
 * esse vínculo é somente-leitura — a decisão preserva o elo da
 * entrada e o backend rejeita qualquer troca.
 */
export function currentDelegationLink(
  snapshot: OperationalSnapshot | null
): string | null {
  if (!snapshot) return null;
  if (snapshot.state !== 'working' && snapshot.state !== 'awaiting_approval') {
    return null;
  }
  return snapshot.delegationId;
}

/**
 * Rótulos em pt-BR das ações de auditoria conhecidas. Ação fora do
 * mapa é exibida como veio do backend, sem inventar tradução.
 */
export const AUDIT_ACTION_LABELS: Record<string, string> = {
  experimental_run: 'Execução experimental',
  list_positions: 'Consultar cargos',
  get_company: 'Consultar a própria empresa',
  list_departments: 'Consultar departamentos',
  list_colleagues: 'Consultar colegas',
  list_tasks: 'Consultar tarefas delegadas'
};

/** Rótulo da ação de um evento de auditoria. */
export function auditActionLabel(action: string): string {
  return AUDIT_ACTION_LABELS[action] ?? action;
}

/**
 * Rótulos em pt-BR dos tipos de recurso conhecidos. Tipo fora do
 * mapa é exibido como veio do backend.
 */
export const AUDIT_RESOURCE_LABELS: Record<string, string> = {
  employee: 'funcionário',
  delegation: 'delegação',
  file: 'arquivo'
};

/** Rótulo do tipo de recurso de um evento de auditoria. */
export function auditResourceLabel(resourceType: string): string {
  return AUDIT_RESOURCE_LABELS[resourceType] ?? resourceType;
}

/**
 * Rótulo de uma pessoa num evento de auditoria: o nome do diretório
 * quando houver; identificador fora do diretório (ex.: o
 * proprietário, que não é funcionário) é rotulado como tal, com o
 * identificador curto para rastreio — nunca um UUID solto.
 */
export function auditPersonLabel(
  id: string | null,
  nameById: ReadonlyMap<string, string>
): string {
  if (!id) return '—';
  return nameById.get(id) ?? `Fora do diretório (${shortId(id)})`;
}

/** Rótulo do executor de um evento: o funcionário dono do evento. */
export function auditExecutorLabel(
  event: AuditEventRecord,
  nameById: ReadonlyMap<string, string>,
  fallbackName: string
): string {
  return nameById.get(event.employeeId) ?? fallbackName;
}

/** Mensagem clara do resultado da verificação de integridade. */
export function verificationMessage(verification: AuditHistoryVerification): string {
  if (verification.valid) {
    return `Histórico íntegro: ${verification.events} evento(s) verificado(s) em ${verification.credentials} credencial(is), sem divergência com as âncoras.`;
  }
  return `A verificação encontrou divergência no histórico (${verification.events} evento(s) em ${verification.credentials} credencial(is)). Novas gravações ficam bloqueadas até a revisão: nada é apagado nem reconstruído automaticamente.`;
}

/** Formata um instante do backend (`AAAA-MM-DD HH:MM:SS` ou ISO) em pt-BR. */
export function formatInstant(value: string | null): string {
  if (!value) return '';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('pt-BR');
}

/** Identificador curto para exibição (tarefas e delegações). */
export function shortId(value: string | null): string {
  if (!value) return '—';
  return value.length > 12 ? `${value.slice(0, 8)}…` : value;
}

/**
 * Revisão de execução ativa (issue #158): resultado retido
 * aguardando a decisão do responsável. O conteúdo é o resultado da
 * execução, exibido ao proprietário para ele decidir sabendo o que
 * aprova.
 */
export type ExecutionReview = {
  reviewId: string;
  employeeId: string;
  taskId: string;
  delegationId: string | null;
  action: string;
  resourceType: string;
  resourceId: string;
  modelId: string;
  content: unknown;
  /**
   * `true` quando o conteúdo retido diverge do digest registrado:
   * o conteúdo vem `null`, a revisão aparece isolada na fila e a
   * tentativa de decisão a encerra pelo sistema, sem entrega
   * (issue #160, item m5).
   */
  integrityBlocked: boolean;
  state: 'pending' | 'deciding';
  createdAt: string;
};

/** Resultado de uma decisão de revisão: conteúdo só na aprovação. */
export type ReviewDecision = {
  reviewId: string;
  state: 'approved' | 'rejected';
  auditEventId: string | null;
  deliveredContent: unknown;
};

/** Linha da fila de aprovação do Comando Central. */
export type SupervisionQueueEntry = {
  employeeId: string;
  employeeName: string;
  companyName: string;
  stateSince: string;
  reviewId: string | null;
  reviewAction: string | null;
};

/** Quadro de supervisão do Comando Central (issue #158). */
export type SupervisionCentralMetrics = {
  available: number;
  working: number;
  awaitingApproval: number;
  suspended: number;
  terminated: number;
  totalEmployees: number;
  pendingReviews: number;
  queue: SupervisionQueueEntry[];
};

/** Revisão ativa do funcionário indexada por funcionário. */
export function reviewByEmployee(
  reviews: ExecutionReview[]
): Map<string, ExecutionReview> {
  return new Map(reviews.map((review) => [review.employeeId, review]));
}

/**
 * Texto do conteúdo retido para exibição ao proprietário: a
 * resposta da execução quando houver (`answer`), senão o JSON
 * formatado. Nunca inventa texto: conteúdo ilegível vira JSON.
 */
export function reviewContentText(content: unknown): string {
  if (typeof content === 'string') return content;
  if (content && typeof content === 'object') {
    const answer = (content as { answer?: unknown }).answer;
    if (typeof answer === 'string' && answer.trim()) return answer;
  }
  try {
    return JSON.stringify(content, null, 2) ?? '';
  } catch {
    return '';
  }
}

/** Pares rótulo/valor do quadro de supervisão do Comando Central. */
export function supervisionCentralSummary(
  metrics: SupervisionCentralMetrics
): { label: string; value: number }[] {
  return [
    { label: 'Disponíveis', value: metrics.available },
    { label: 'Trabalhando', value: metrics.working },
    { label: 'Aguardando aprovação', value: metrics.awaitingApproval },
    { label: 'Suspensos', value: metrics.suspended },
    { label: 'Desligados', value: metrics.terminated },
    { label: 'Resultados aguardando revisão', value: metrics.pendingReviews }
  ];
}

/** Revisões ativas da empresa, da mais antiga à mais nova. */
export function listCompanyExecutionReviews(
  companyId: string
): Promise<ExecutionReview[]> {
  return invoke<ExecutionReview[]>('list_company_execution_reviews', { companyId });
}

/**
 * Decide uma revisão pendente: aprovação entrega o conteúdo retido
 * (devolvido em `deliveredContent`); recusa não devolve conteúdo.
 */
export function decideExecutionReview(
  reviewId: string,
  approve: boolean,
  reason: string
): Promise<ReviewDecision> {
  return invoke<ReviewDecision>('decide_execution_review', {
    reviewId,
    request: { approve, reason }
  });
}

/** Quadro de supervisão da instalação para o Comando Central. */
export function supervisionCentralMetrics(): Promise<SupervisionCentralMetrics> {
  return invoke<SupervisionCentralMetrics>('supervision_central_metrics');
}

/** Revisão ativa do funcionário, quando houver resultado retido. */
export function employeeExecutionReview(
  employeeId: string
): Promise<ExecutionReview | null> {
  return invoke<ExecutionReview | null>('employee_execution_review', { employeeId });
}

/**
 * Conteúdo entregue de uma revisão aprovada. Recusa, pendência e
 * conteúdo adulterado rejeitam: o resultado retido nunca volta
 * sem aprovação com evento assinado e digest conferidos.
 */
export function deliveredReviewContent(reviewId: string): Promise<unknown> {
  return invoke<unknown>('delivered_review_content', { reviewId });
}

/** Estado vigente da revisão, sem conteúdo retido. */
export type ExecutionReviewState = 'pending' | 'deciding' | 'approved' | 'rejected';

/**
 * Estado vigente da revisão pelo command dedicado: distingue o
 * desfecho quando a leitura de entrega falha, para a tela de
 * origem não afirmar encerramento sem entrega diante de uma
 * falha transitória com a revisão aprovada.
 */
export function executionReviewState(reviewId: string): Promise<ExecutionReviewState> {
  return invoke<ExecutionReviewState>('execution_review_state', { reviewId });
}

/** Desfecho da revisão para a tela de execução de origem. */
export type ReviewReturnState = 'pending' | 'approved' | 'closed' | 'blocked';

/**
 * Classifica o retorno da revisão à tela de origem (issue #160,
 * item UX): revisão ainda ativa é pendente; sem revisão ativa, o
 * conteúdo entregue presente é aprovação. Encerramento sem
 * entrega só é afirmado com o estado `rejected` confirmado pelo
 * backend: se a leitura de entrega falhar, o estado vigente
 * decide — `rejected` é encerramento, `pending`/`deciding`
 * continua pendente e `approved` com entrega ilegível é falha
 * transitória, tratada como bloqueada (a tela orienta conferir
 * na supervisão e mantém a verificação disponível, em vez de
 * afirmar um desfecho falso e descartar a revisão). Falha ao
 * consultar a revisão ativa ou o estado também é bloqueada.
 */
export function classifyReviewReturn(input: {
  activeReviewId: string | null;
  activeLookupFailed: boolean;
  pendingReviewId: string;
  deliveredContent: unknown;
  deliveredLookupFailed: boolean;
  decisionState?: ExecutionReviewState | null;
  decisionStateLookupFailed?: boolean;
}): ReviewReturnState {
  if (input.activeLookupFailed) return 'blocked';
  if (input.activeReviewId === input.pendingReviewId) return 'pending';
  if (!input.deliveredLookupFailed && input.deliveredContent != null) return 'approved';
  if (input.decisionStateLookupFailed) return 'blocked';
  if (input.decisionState === 'rejected') return 'closed';
  if (input.decisionState === 'pending' || input.decisionState === 'deciding') {
    return 'pending';
  }
  return 'blocked';
}

/** Empresas da instalação, pelo command já existente. */
export function listCompanies(): Promise<CompanyOption[]> {
  return invoke<CompanyOption[]>('list_companies');
}

/** Funcionários disponíveis para seleção, pelo diretório existente. */
export function listEmployees(): Promise<EmployeeDirectoryEntry[]> {
  return invoke<EmployeeDirectoryEntry[]>('list_employee_directory');
}

/** Estados operacionais atuais dos funcionários da empresa. */
export function listCompanyOperationalStates(
  companyId: string
): Promise<OperationalSnapshot[]> {
  return invoke<OperationalSnapshot[]>('list_company_operational_states', { companyId });
}

/**
 * Estado operacional atual do funcionário. Para quem ainda não tem
 * evento registrado, o backend grava o estado inicial derivado do
 * cadastro.
 */
export function employeeOperationalState(
  employeeId: string
): Promise<OperationalSnapshot> {
  return invoke<OperationalSnapshot>('employee_operational_state', { employeeId });
}

/**
 * Transiciona o estado do funcionário com a ação do proprietário. A
 * matriz, o gate cadastral e o vínculo com a delegação são
 * validados no backend; transição rejeitada não grava evento.
 */
export function transitionEmployeeState(
  employeeId: string,
  request: TransitionEmployeeStateRequest
): Promise<OperationalTransition> {
  return invoke<OperationalTransition>('transition_employee_state', {
    employeeId,
    request
  });
}

/** Histórico completo de transições do funcionário. */
export function employeeOperationalHistory(
  employeeId: string
): Promise<OperationalTransition[]> {
  return invoke<OperationalTransition[]>('employee_operational_history', { employeeId });
}

/** Cadeia de responsabilidade atual do funcionário. */
export function employeeResponsibility(employeeId: string): Promise<Responsibility> {
  return invoke<Responsibility>('employee_responsibility', { employeeId });
}

/** Filtros da consulta de eventos de auditoria. */
export type AuditEventQuery = {
  outcome?: AuditOutcome | null;
  occurredFrom?: string | null;
  occurredTo?: string | null;
  limit?: number;
};

/**
 * Eventos de auditoria assinados do funcionário, do mais recente ao
 * mais antigo. O backend já minimiza o conteúdo: nenhum segredo ou
 * payload bruto cruza o IPC, só digests e o motivo registrado.
 */
export function listAgentAuditEvents(
  employeeId: string,
  query: AuditEventQuery = {}
): Promise<AuditEventRecord[]> {
  return invoke<AuditEventRecord[]>('list_agent_audit_events', {
    employeeId,
    outcome: query.outcome ?? null,
    occurredFrom: query.occurredFrom || null,
    occurredTo: query.occurredTo || null,
    limit: query.limit ?? 100
  });
}

/** Verifica a integridade das cadeias de auditoria do funcionário. */
export function verifyAgentAuditHistory(
  employeeId: string
): Promise<AuditHistoryVerification> {
  return invoke<AuditHistoryVerification>('verify_agent_audit_history', { employeeId });
}

/** Motivo de um reporte de incapacidade (issues #31 e #22). */
export type CapacityReasonCode =
  | 'missing_skill'
  | 'missing_tool'
  | 'policy_denied'
  | 'technical_failure'
  | 'capacity';

/** Classe de tratamento derivada do motivo no backend. */
export type CapacityHandling = 'escalated_to_supervisor' | 'transient_retry';

/** Código de resolução de um reporte de incapacidade. */
export type CapacityResolutionCode =
  | 'reassigned'
  | 'trained'
  | 'tool_granted'
  | 'policy_clarified'
  | 'hiring_requested'
  | 'retry_succeeded'
  | 'dismissed';

/** Reporte de incapacidade na fila de supervisão. */
export type CapacityReport = {
  reportId: string;
  employeeId: string;
  employeeName: string;
  supervisorId: string | null;
  supervisorName: string | null;
  taskId: string;
  reasonCode: CapacityReasonCode;
  reasonLabel: string;
  handling: CapacityHandling;
  contextSummary: string;
  evidence: string[];
  state: 'open' | 'resolved';
  resolutionCode: CapacityResolutionCode | null;
  resolutionNote: string | null;
  createdAt: string;
  resolvedAt: string | null;
};

/** Motivos selecionáveis ao registrar um reporte, com rótulos. */
export const CAPACITY_REASONS: { code: CapacityReasonCode; label: string }[] = [
  { code: 'missing_skill', label: 'Falta de habilidade' },
  { code: 'missing_tool', label: 'Falta de ferramenta' },
  { code: 'policy_denied', label: 'Política negou a ação' },
  { code: 'technical_failure', label: 'Falha técnica transitória' },
  { code: 'capacity', label: 'Limite de capacidade' }
];

/**
 * Resoluções oferecidas para a classe do reporte. Erro transitório
 * não gera proposta de contratação: só nova tentativa bem-sucedida
 * ou encerramento sem ação. Incapacidade escalada não se encerra
 * como nova tentativa. O backend valida a mesma regra.
 */
export function capacityResolutionOptions(
  handling: CapacityHandling
): { code: CapacityResolutionCode; label: string }[] {
  if (handling === 'transient_retry') {
    return [
      { code: 'retry_succeeded', label: 'Nova tentativa concluiu a tarefa' },
      { code: 'dismissed', label: 'Encerrar sem ação' }
    ];
  }
  return [
    { code: 'reassigned', label: 'Redistribuir a tarefa' },
    { code: 'trained', label: 'Atribuir a habilidade faltante' },
    { code: 'tool_granted', label: 'Conceder a ferramenta' },
    { code: 'policy_clarified', label: 'Esclarecer a política' },
    { code: 'hiring_requested', label: 'Registrar fundamento para requisição de contratação' },
    { code: 'dismissed', label: 'Encerrar sem ação' }
  ];
}

/** Rótulo de quem responde pelo reporte na fila. */
export function capacityResponsibleLabel(report: CapacityReport): string {
  return report.supervisorName
    ? `Supervisor: ${report.supervisorName}`
    : 'Responsabilidade do proprietário (sem supervisor elegível)';
}

/** Fila de reportes de incapacidade da empresa. */
export function listCompanyCapacityReports(
  companyId: string,
  onlyOpen: boolean
): Promise<CapacityReport[]> {
  return invoke<CapacityReport[]>('list_company_capacity_reports', {
    companyId,
    onlyOpen
  });
}

/**
 * Registra um reporte de incapacidade. O supervisor gravado é o
 * resolvido pela cadeia real no backend; nenhum campo do pedido
 * declara supervisor, empresa ou classe.
 */
export function fileCapacityReport(
  employeeId: string,
  request: {
    taskId: string;
    reasonCode: CapacityReasonCode;
    contextSummary: string;
    evidence: string[];
  }
): Promise<CapacityReport> {
  return invoke<CapacityReport>('file_capacity_report', { employeeId, request });
}

/** Resolve um reporte aberto com o código escolhido. */
export function resolveCapacityReport(
  reportId: string,
  resolutionCode: CapacityResolutionCode,
  resolutionNote: string | null
): Promise<CapacityReport> {
  return invoke<CapacityReport>('resolve_capacity_report', {
    reportId,
    request: { resolutionCode, resolutionNote }
  });
}

/** Rótulos dos códigos de resolução para a fila e o histórico. */
export const CAPACITY_RESOLUTION_LABELS: Record<CapacityResolutionCode, string> = {
  reassigned: 'Tarefa redistribuída',
  trained: 'Habilidade atribuída',
  tool_granted: 'Ferramenta concedida',
  policy_clarified: 'Política esclarecida',
  hiring_requested: 'Fundamento para requisição de contratação registrado',
  retry_succeeded: 'Nova tentativa concluiu a tarefa',
  dismissed: 'Encerrado sem ação'
};

/** Estado de uma requisição de contratação (issue #31). */
export type HiringStatus =
  | 'pending_owner'
  | 'hired'
  | 'rejected'
  | 'adjustments_requested';

/** As três decisões do proprietário sobre o cartão. */
export type HiringDecision = 'approve' | 'request_adjustments' | 'reject';

/** Cartão de decisão de contratação da tela de supervisão. */
export type HiringRequest = {
  requestId: string;
  companyName: string;
  departmentName: string;
  positionName: string;
  supervisorName: string | null;
  reporterName: string;
  originatingReportId: string;
  originatingTaskId: string;
  candidateName: string;
  candidateCv: {
    fictitious?: boolean;
    nature?: string;
    competencies?: string[];
    responsibilities?: string;
    experience?: string;
  };
  businessJustification: string;
  proposedCompetencies: string[];
  proposedModelId: string;
  modelJustification: string;
  proposedPermissions: string[];
  status: HiringStatus;
  statusLabel: string;
  decisionNote: string | null;
  hiredEmployeeName: string | null;
  createdAt: string;
  ownerDecisionAt: string | null;
};

/** Rótulos das três decisões do cartão de contratação. */
export const HIRING_DECISION_LABELS: Record<HiringDecision, string> = {
  approve: 'Aprovar contratação',
  request_adjustments: 'Solicitar ajustes',
  reject: 'Não contratar'
};

/**
 * Gera a requisição de contratação a partir de um reporte aberto e
 * escalado. Antes da aprovação do proprietário, nenhum agente
 * operacional, ferramenta ou custo é criado.
 */
export function createHiringRequest(reportId: string): Promise<HiringRequest> {
  return invoke<HiringRequest>('create_hiring_request', { reportId });
}

/** Fila de requisições de contratação da empresa. */
export function listCompanyHiringRequests(
  companyId: string
): Promise<HiringRequest[]> {
  return invoke<HiringRequest[]>('list_company_hiring_requests', { companyId });
}

/**
 * Registra a decisão do proprietário. Aprovar cria o funcionário
 * em transação idempotente; solicitar ajustes ou não contratar
 * encerram a requisição sem criar agente.
 */
export function decideHiringRequest(
  requestId: string,
  decision: HiringDecision,
  decisionNote: string | null,
  candidateName: string | null
): Promise<HiringRequest> {
  return invoke<HiringRequest>('decide_hiring_request', {
    requestId,
    request: { decision, decisionNote, candidateName }
  });
}

/** Estado da delegação controlada (issue #24). */
export type DelegationState =
  | 'proposed'
  | 'awaiting_approval'
  | 'executing'
  | 'awaiting'
  | 'completed'
  | 'failed'
  | 'cancelled';

/** Ação da máquina de estados da delegação. */
export type DelegationAction =
  | 'submit'
  | 'approve'
  | 'await'
  | 'resume'
  | 'complete'
  | 'fail'
  | 'cancel';

/** Evento da trilha legível de uma delegação. */
export type DelegationEvent = {
  fromStateLabel: string | null;
  toState: DelegationState;
  toStateLabel: string;
  actorKind: string;
  note: string | null;
  createdAt: string;
};

/** Delegação controlada da tela de supervisão. */
export type ControlledDelegation = {
  delegationId: string;
  companyName: string;
  delegatorName: string;
  assigneeName: string;
  parentDelegationId: string | null;
  taskDescription: string;
  origin: 'tina' | 'supervisor';
  originLabel: string;
  requiresApproval: boolean;
  depth: number;
  authorityCeiling: number;
  state: DelegationState;
  stateLabel: string;
  resultSummary: string | null;
  failureReason: string | null;
  createdAt: string;
  completedAt: string | null;
  events: DelegationEvent[];
};

/** Rótulos das ações da delegação. */
export const DELEGATION_ACTION_LABELS: Record<DelegationAction, string> = {
  submit: 'Enviar para aprovação',
  approve: 'Aprovar e iniciar',
  await: 'Aguardar',
  resume: 'Retomar',
  complete: 'Concluir',
  fail: 'Registrar falha',
  cancel: 'Cancelar'
};

/**
 * Ações oferecidas para o estado atual. Espelha a máquina de
 * estados do backend, que continua sendo a autoridade: ação fora
 * daqui é recusada lá mesmo se pedida por outro caminho.
 */
export function delegationActions(
  delegation: Pick<ControlledDelegation, 'state' | 'requiresApproval'>
): DelegationAction[] {
  switch (delegation.state) {
    case 'proposed':
      return delegation.requiresApproval
        ? ['submit', 'cancel']
        : ['approve', 'cancel'];
    case 'awaiting_approval':
      return ['approve', 'cancel'];
    case 'executing':
      return ['await', 'complete', 'fail', 'cancel'];
    case 'awaiting':
      return ['resume', 'complete', 'fail', 'cancel'];
    default:
      return [];
  }
}

/** Cria a delegação em proposta; autorização é do backend. */
export function createDelegation(request: {
  companyId: string;
  delegatorId: string;
  assigneeId: string;
  parentDelegationId: string | null;
  taskDescription: string;
  origin: 'tina' | 'supervisor';
  requiresApproval: boolean;
  idempotencyKey: string;
}): Promise<ControlledDelegation> {
  return invoke<ControlledDelegation>('create_delegation', { request });
}

/** Fila de delegações controladas da empresa, com a trilha. */
export function listCompanyDelegations(
  companyId: string
): Promise<ControlledDelegation[]> {
  return invoke<ControlledDelegation[]>('list_company_delegations', {
    companyId
  });
}

/** Transiciona a delegação pela máquina de estados guardada. */
export function transitionDelegation(
  delegationId: string,
  action: DelegationAction,
  note: string | null,
  completionKey: string | null
): Promise<ControlledDelegation> {
  return invoke<ControlledDelegation>('transition_delegation', {
    delegationId,
    request: { action, note, completionKey }
  });
}

/** Habilidade requerida que o candidato tem publicada e vinculada. */
export type MatchedSkill = {
  skillId: string;
  name: string;
  version: number;
};

/** Funcionário apto a receber a demanda, com os sinais da rota. */
export type RouteCandidate = {
  employeeId: string;
  employeeName: string;
  positionId: string;
  positionName: string;
  departmentId: string;
  departmentName: string;
  supervisorId: string | null;
  supervisorName: string | null;
  operationalState: 'available' | 'working';
  operationalStateLabel: string;
  matchedSkills: MatchedSkill[];
  /** Delegações controladas abertas (carga de desempate). */
  openDelegations: number;
};

/** Resultado da consulta de rota (issue #34), somente leitura. */
export type RouteOutcome = {
  companyId: string;
  departmentId: string | null;
  requiredSkillIds: string[];
  candidates: RouteCandidate[];
  /** Primeiro apto, para pré-seleção no formulário de delegação. */
  recommendedEmployeeId: string | null;
  /** Motivo explícito de não haver candidato, quando for o caso. */
  noCandidateReason: string | null;
};

/**
 * Consulta quem pode receber uma demanda com as habilidades
 * requeridas nesta empresa (e departamento, quando filtrado).
 * Não cria delegação nem muda estado: aptidão, isolamento e
 * ordenação por carga são do backend.
 */
export function routeDemand(request: {
  companyId: string;
  departmentId: string | null;
  requiredSkillIds: string[];
}): Promise<RouteOutcome> {
  return invoke<RouteOutcome>('route_demand', { request });
}

/**
 * Rótulo curto da carga do candidato para a lista da rota:
 * delegações controladas abertas dele nesta empresa.
 */
export function routeLoadLabel(candidate: Pick<RouteCandidate, 'openDelegations'>): string {
  if (candidate.openDelegations === 0) return 'sem delegação aberta';
  if (candidate.openDelegations === 1) return '1 delegação aberta';
  return `${candidate.openDelegations} delegações abertas`;
}
