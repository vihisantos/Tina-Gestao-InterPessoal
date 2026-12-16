/**
 * Memória profissional dos funcionários (issue #59).
 *
 * Tipos espelham `EmployeeMemoryEntry` do backend (camelCase) e as
 * funções chamam os commands Tauri de `src-tauri/src/commands/memory.rs`.
 * Toda validação de escopo e de estado acontece no backend; aqui só
 * transportamos seletores e o conteúdo digitado pelo proprietário.
 */
import { invoke } from '@tauri-apps/api/core';
import type { EmployeeDirectoryEntry } from './personnel';

export type MemoryCategory =
  | 'preference'
  | 'procedure'
  | 'project'
  | 'client'
  | 'skill'
  | 'context';

export type MemorySourceKind =
  | 'owner'
  | 'employee'
  | 'chat'
  | 'task'
  | 'system'
  | 'import';

export type MemoryStatus =
  | 'candidate'
  | 'approved'
  | 'rejected'
  | 'revoked'
  | 'superseded';

/** Entrada de memória profissional, com proveniência e decisões. */
export type EmployeeMemoryEntry = {
  id: string;
  employeeId: string;
  installationId: string;
  companyId: string;
  category: MemoryCategory;
  content: string;
  sourceKind: MemorySourceKind;
  sourceRef: string;
  sourceContext: string | null;
  status: MemoryStatus;
  supersedesId: string | null;
  supersededBy: string | null;
  version: number;
  createdBy: string;
  createdAt: string;
  reviewedBy: string | null;
  reviewedAt: string | null;
  reviewNote: string | null;
  revokedBy: string | null;
  revokedAt: string | null;
  revocationReason: string | null;
};

/** Dados de um novo aprendizado candidato registrado pelo proprietário. */
export type ProposeMemoryRequest = {
  category: MemoryCategory;
  content: string;
  sourceKind: MemorySourceKind;
  sourceRef: string;
  sourceContext?: string | null;
  supersedesId?: string | null;
};

export const CATEGORY_LABELS: Record<MemoryCategory, string> = {
  preference: 'Preferência',
  procedure: 'Procedimento',
  project: 'Projeto',
  client: 'Cliente',
  skill: 'Habilidade',
  context: 'Contexto'
};

export const SOURCE_KIND_LABELS: Record<MemorySourceKind, string> = {
  owner: 'Proprietário',
  employee: 'Funcionário',
  chat: 'Conversa',
  task: 'Tarefa',
  system: 'Sistema',
  import: 'Importação'
};

export const STATUS_LABELS: Record<MemoryStatus, string> = {
  candidate: 'Aguardando revisão',
  approved: 'Vigente',
  rejected: 'Rejeitada',
  revoked: 'Revogada',
  superseded: 'Substituída'
};

/** Resumo de uma extração de aprendizados via chat. */
export type MemoryExtractionSummary = {
  employeeId: string;
  sessionId: string;
  created: number;
  skippedDuplicates: number;
  createdIds: string[];
};

/** Conversa do proprietário disponível para extração. */
export type ChatSessionOption = {
  id: string;
  title: string;
  created_at: string;
};

/** Funcionários disponíveis para seleção, pelo diretório existente. */
export function listEmployees(): Promise<EmployeeDirectoryEntry[]> {
  return invoke<EmployeeDirectoryEntry[]>('list_employee_directory');
}

/** Conversas do proprietário, para escolher a origem da extração. */
export function listChatSessions(): Promise<ChatSessionOption[]> {
  return invoke<ChatSessionOption[]>('chat_list');
}

/**
 * Extrai aprendizados candidatos de uma conversa para a memória do
 * funcionário. As candidatas aguardam a revisão supervisionada —
 * extração nunca aprova memória.
 */
export function extractEmployeeMemoryFromChat(
  employeeId: string,
  sessionId: string
): Promise<MemoryExtractionSummary> {
  return invoke<MemoryExtractionSummary>('extract_employee_memory_from_chat', {
    employeeId,
    sessionId
  });
}

/** Memória vigente (aprovada) do funcionário. */
export function listEmployeeMemories(employeeId: string): Promise<EmployeeMemoryEntry[]> {
  return invoke<EmployeeMemoryEntry[]>('list_employee_memories', { employeeId });
}

/** Candidatas aguardando revisão supervisionada. */
export function listPendingEmployeeMemories(
  employeeId: string
): Promise<EmployeeMemoryEntry[]> {
  return invoke<EmployeeMemoryEntry[]>('list_pending_employee_memories', { employeeId });
}

/** Histórico completo e auditável da memória do funcionário. */
export function employeeMemoryHistory(employeeId: string): Promise<EmployeeMemoryEntry[]> {
  return invoke<EmployeeMemoryEntry[]>('employee_memory_history', { employeeId });
}

/**
 * Registra um aprendizado candidato. Ele só vira memória vigente após
 * aprovação na revisão. Devolve o id da candidata.
 */
export function proposeEmployeeMemory(
  employeeId: string,
  request: ProposeMemoryRequest
): Promise<string> {
  return invoke<string>('propose_employee_memory', { employeeId, request });
}

/** Aprova uma candidata, tornando-a memória vigente. */
export function approveEmployeeMemory(
  employeeId: string,
  memoryId: string,
  reviewNote?: string | null
): Promise<void> {
  return invoke('approve_employee_memory', {
    employeeId,
    memoryId,
    reviewNote: reviewNote?.trim() ? reviewNote.trim() : null
  });
}

/** Rejeita uma candidata; ela permanece no histórico. */
export function rejectEmployeeMemory(
  employeeId: string,
  memoryId: string,
  reviewNote?: string | null
): Promise<void> {
  return invoke('reject_employee_memory', {
    employeeId,
    memoryId,
    reviewNote: reviewNote?.trim() ? reviewNote.trim() : null
  });
}

/** Revoga uma memória vigente. O motivo é obrigatório. */
export function revokeEmployeeMemory(
  employeeId: string,
  memoryId: string,
  reason: string
): Promise<void> {
  return invoke('revoke_employee_memory', { employeeId, memoryId, reason });
}
