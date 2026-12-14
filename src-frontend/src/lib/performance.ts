/**
 * Avaliações profissionais dos funcionários (issue #60).
 *
 * Tipos espelham os DTOs do backend (camelCase) e as funções chamam
 * os commands Tauri de `src-tauri/src/commands/performance.rs`. Toda
 * validação de escopo, estado e lastro acontece no backend; aqui só
 * transportamos seletores e o conteúdo digitado pelo proprietário.
 *
 * Nenhum pedido carrega avaliador: o proprietário é gravado como
 * avaliador e revisor pelo backend.
 */
import { invoke } from '@tauri-apps/api/core';
import type { EmployeeDirectoryEntry } from './personnel';

export type ReviewOutcome =
  | 'success'
  | 'failure'
  | 'rework'
  | 'legitimate_refusal'
  | 'mixed';

export type ReviewStatus = 'draft' | 'completed' | 'superseded';

export type ReviewerType = 'owner' | 'tina_central' | 'supervisor';

export type CriterionVerdict =
  | 'met'
  | 'partially_met'
  | 'not_met'
  | 'not_applicable';

export type EvidenceKind =
  | 'task'
  | 'delegation'
  | 'event'
  | 'prontuario_record'
  | 'chat'
  | 'other';

/** Avaliação profissional versionada sobre a matrícula do funcionário. */
export type PerformanceReview = {
  id: string;
  companyId: string;
  employeeId: string;
  periodStart: string;
  periodEnd: string;
  reviewerType: ReviewerType;
  reviewerId: string;
  outcome: ReviewOutcome;
  summary: string;
  status: ReviewStatus;
  version: number;
  supersedesId: string | null;
  supersessionReason: string | null;
  ownerReviewerId: string | null;
  ownerReviewedAt: string | null;
  createdAt: string;
  completedAt: string | null;
};

/** Critério estruturado de uma avaliação. */
export type ReviewCriterion = {
  id: string;
  reviewId: string;
  criterionKey: string;
  verdict: CriterionVerdict;
  justification: string;
  createdAt: string;
};

/** Evidência referenciada por uma avaliação. */
export type ReviewEvidence = {
  id: string;
  reviewId: string;
  evidenceKind: EvidenceKind;
  evidenceRef: string;
  description: string;
  occurredAt: string | null;
  createdAt: string;
};

/** Detalhe completo de uma avaliação, com critérios e evidências. */
export type PerformanceReviewDetail = {
  review: PerformanceReview;
  criteria: ReviewCriterion[];
  evidence: ReviewEvidence[];
};

/** Contagem verificável de resultados das avaliações vigentes. */
export type OutcomeCounts = {
  success: number;
  failure: number;
  rework: number;
  legitimateRefusal: number;
  mixed: number;
};

/** Dados de um novo rascunho de avaliação. */
export type CreatePerformanceReviewRequest = {
  periodStart: string;
  periodEnd: string;
  outcome: ReviewOutcome;
  summary: string;
};

/** Dados de uma evidência referenciada. */
export type AddPerformanceEvidenceRequest = {
  evidenceKind: EvidenceKind;
  evidenceRef: string;
  description: string;
  occurredAt?: string | null;
};

/** Dados de um critério estruturado. */
export type AddPerformanceCriterionRequest = {
  criterionKey: string;
  verdict: CriterionVerdict;
  justification: string;
};

/** Dados da correção de uma avaliação concluída (supersessão). */
export type SupersedePerformanceReviewRequest = {
  reason: string;
  periodStart: string;
  periodEnd: string;
  outcome: ReviewOutcome;
  summary: string;
};

export const OUTCOME_LABELS: Record<ReviewOutcome, string> = {
  success: 'Sucesso',
  failure: 'Falha',
  rework: 'Retrabalho',
  legitimate_refusal: 'Recusa legítima',
  mixed: 'Misto'
};

export const STATUS_LABELS: Record<ReviewStatus, string> = {
  draft: 'Rascunho',
  completed: 'Concluída',
  superseded: 'Substituída'
};

export const REVIEWER_LABELS: Record<ReviewerType, string> = {
  owner: 'Proprietário',
  tina_central: 'Tina Central',
  supervisor: 'Superior direto'
};

export const VERDICT_LABELS: Record<CriterionVerdict, string> = {
  met: 'Atendido',
  partially_met: 'Parcialmente atendido',
  not_met: 'Não atendido',
  not_applicable: 'Não se aplica'
};

export const EVIDENCE_KIND_LABELS: Record<EvidenceKind, string> = {
  task: 'Tarefa',
  delegation: 'Delegação',
  event: 'Evento',
  prontuario_record: 'Registro do prontuário',
  chat: 'Conversa',
  other: 'Outra fonte'
};

/** Funcionários disponíveis para seleção, pelo diretório existente. */
export function listEmployees(): Promise<EmployeeDirectoryEntry[]> {
  return invoke<EmployeeDirectoryEntry[]>('list_employee_directory');
}

/** Histórico completo de avaliações do funcionário. */
export function listPerformanceReviews(
  employeeId: string
): Promise<PerformanceReview[]> {
  return invoke<PerformanceReview[]>('list_performance_reviews', { employeeId });
}

/** Detalhe de uma avaliação, com critérios e evidências. */
export function performanceReviewDetail(
  employeeId: string,
  reviewId: string
): Promise<PerformanceReviewDetail> {
  return invoke<PerformanceReviewDetail>('performance_review_detail', {
    employeeId,
    reviewId
  });
}

/** Contagens por resultado das avaliações vigentes do funcionário. */
export function performanceOutcomeCounts(
  employeeId: string
): Promise<OutcomeCounts> {
  return invoke<OutcomeCounts>('performance_outcome_counts', { employeeId });
}

/**
 * Cria um rascunho de avaliação. Ele só vira registro após
 * evidências, critérios e conclusão com revisão do proprietário.
 */
export function createPerformanceReview(
  employeeId: string,
  request: CreatePerformanceReviewRequest
): Promise<PerformanceReview> {
  return invoke<PerformanceReview>('create_performance_review', {
    employeeId,
    request
  });
}

/** Adiciona uma evidência referenciada a um rascunho de avaliação. */
export function addPerformanceEvidence(
  employeeId: string,
  reviewId: string,
  request: AddPerformanceEvidenceRequest
): Promise<ReviewEvidence> {
  return invoke<ReviewEvidence>('add_performance_evidence', {
    employeeId,
    reviewId,
    request
  });
}

/** Adiciona um critério estruturado a um rascunho de avaliação. */
export function addPerformanceCriterion(
  employeeId: string,
  reviewId: string,
  request: AddPerformanceCriterionRequest
): Promise<ReviewCriterion> {
  return invoke<ReviewCriterion>('add_performance_criterion', {
    employeeId,
    reviewId,
    request
  });
}

/**
 * Conclui um rascunho com a revisão do proprietário. Rascunhos de
 * supersessão substituem a versão anterior ao concluir.
 */
export function completePerformanceReview(
  employeeId: string,
  reviewId: string
): Promise<PerformanceReview> {
  return invoke<PerformanceReview>('complete_performance_review', {
    employeeId,
    reviewId
  });
}

/**
 * Cria o rascunho de supersessão que corrige uma avaliação
 * concluída. A versão atual continua vigente até a nova concluir.
 */
export function supersedePerformanceReview(
  employeeId: string,
  reviewId: string,
  request: SupersedePerformanceReviewRequest
): Promise<PerformanceReview> {
  return invoke<PerformanceReview>('supersede_performance_review', {
    employeeId,
    reviewId,
    request
  });
}
