/**
 * Resumo de pendências reais da abertura do chat (issue #21).
 *
 * Tipos espelham o DTO do backend (`ChatPendingSummary`, camelCase).
 * O backend devolve só contagens das filas de decisão da
 * instalação: nenhum conteúdo retido de revisão, texto de proposta,
 * memória ou avaliação atravessa o IPC. Aqui só apresentamos essas
 * contagens com rótulos em pt-BR e o destino de cada fila; nenhuma
 * atividade é inventada — fila vazia não aparece e o total zero
 * vira estado vazio honesto.
 */
import { invoke } from '@tauri-apps/api/core';

/** Contagens das filas aguardando o proprietário (só números). */
export type ChatPendingSummary = {
  total: number;
  executionReviewsPending: number;
  employeesAwaitingApproval: number;
  employeesSuspended: number;
  chatProposalsPending: number;
  chatPlansAwaitingAuthorization: number;
  performanceDraftsPending: number;
  memoryCandidatesPending: number;
  hiringRequestsPending: number;
};

/** Resumo zerado, para estados iniciais e testes. */
export const EMPTY_PENDING_SUMMARY: ChatPendingSummary = {
  total: 0,
  executionReviewsPending: 0,
  employeesAwaitingApproval: 0,
  employeesSuspended: 0,
  chatProposalsPending: 0,
  chatPlansAwaitingAuthorization: 0,
  performanceDraftsPending: 0,
  memoryCandidatesPending: 0,
  hiringRequestsPending: 0
};

/** Linha do resumo: uma fila com pendências reais. */
export type PendingItem = {
  /** Identificador estável da fila. */
  key: keyof Omit<ChatPendingSummary, 'total'>;
  /** Texto com a contagem, já pluralizado. */
  text: string;
  /** Contagem da fila. */
  count: number;
  /** Tela onde a fila é decidida; `null` quando a decisão fica no chat. */
  href: string | null;
  /** Rótulo do link ou explicação de onde decidir. */
  actionLabel: string;
};

type QueueDefinition = {
  key: PendingItem['key'];
  singular: string;
  plural: string;
  href: string | null;
  actionLabel: string;
};

const QUEUES: QueueDefinition[] = [
  {
    key: 'executionReviewsPending',
    singular: 'resultado aguardando sua revisão',
    plural: 'resultados aguardando sua revisão',
    href: '/admin/supervision',
    actionLabel: 'Revisar na supervisão'
  },
  {
    key: 'employeesAwaitingApproval',
    singular: 'funcionário aguardando sua aprovação',
    plural: 'funcionários aguardando sua aprovação',
    href: '/admin/supervision',
    actionLabel: 'Decidir na supervisão'
  },
  {
    key: 'employeesSuspended',
    singular: 'funcionário suspenso aguardando decisão',
    plural: 'funcionários suspensos aguardando decisão',
    href: '/admin/supervision',
    actionLabel: 'Decidir na supervisão'
  },
  {
    key: 'chatProposalsPending',
    singular: 'proposta do chat aguardando sua decisão',
    plural: 'propostas do chat aguardando sua decisão',
    href: null,
    actionLabel: 'Decida no cartão da conversa correspondente'
  },
  {
    key: 'chatPlansAwaitingAuthorization',
    singular: 'plano aguardando sua autorização',
    plural: 'planos aguardando sua autorização',
    href: null,
    actionLabel: 'Decida no cartão do plano na conversa'
  },
  {
    key: 'performanceDraftsPending',
    singular: 'rascunho de avaliação aguardando revisão',
    plural: 'rascunhos de avaliação aguardando revisão',
    href: '/admin/performance',
    actionLabel: 'Revisar avaliações'
  },
  {
    key: 'hiringRequestsPending',
    singular: 'contratação proposta aguardando sua decisão',
    plural: 'contratações propostas aguardando sua decisão',
    href: null,
    actionLabel: 'Decida no cartão de contratação da sessão da Tina'
  },
  {
    key: 'memoryCandidatesPending',
    singular: 'memória aguardando revisão',
    plural: 'memórias aguardando revisão',
    href: '/admin/memory',
    actionLabel: 'Revisar memórias'
  }
];

/** Filas com pendências reais, na ordem de apresentação. */
export function pendingItems(summary: ChatPendingSummary): PendingItem[] {
  return QUEUES.filter((queue) => summary[queue.key] > 0).map((queue) => {
    const count = summary[queue.key];
    return {
      key: queue.key,
      text: `${count} ${count === 1 ? queue.singular : queue.plural}`,
      count,
      href: queue.href,
      actionLabel: queue.actionLabel
    };
  });
}

/** Frase principal do resumo, honesta também no estado vazio. */
export function pendingHeadline(summary: ChatPendingSummary): string {
  if (summary.total <= 0) {
    return 'Nenhuma pendência aguardando você agora.';
  }
  if (summary.total === 1) {
    return 'Você tem 1 pendência aguardando sua decisão.';
  }
  return `Você tem ${summary.total} pendências aguardando sua decisão.`;
}

/** Rótulo do selo do cartão de pendências. */
export function pendingBadgeLabel(summary: ChatPendingSummary): string {
  if (summary.total <= 0) return 'em dia';
  return summary.total === 1 ? '1 aguardando' : `${summary.total} aguardando`;
}

/** Busca o resumo no backend (sessão e instalação resolvidas lá). */
export function chatPendingSummary(): Promise<ChatPendingSummary> {
  return invoke<ChatPendingSummary>('chat_pending_summary');
}
