/**
 * Prontuário profissional dos funcionários (issue #57).
 *
 * Tipos espelham os DTOs do backend (camelCase) e as funções chamam
 * os commands Tauri de `src-tauri/src/commands/prontuario.rs`. Toda
 * validação de escopo, origem e versionamento acontece no backend;
 * aqui só transportamos seletores e o conteúdo digitado pelo
 * proprietário.
 *
 * O prontuário pertence à pessoa e o histórico pertence ao período e
 * à empresa de cada fato: cada registro carrega a empresa de origem
 * (imutável) e distingue declaração de evidência. Registros legados
 * sem origem comprovável aparecem marcados como tal — nenhuma
 * empresa é presumida.
 */
import { invoke } from '@tauri-apps/api/core';
import type { EmployeeDirectoryEntry } from './personnel';

export type RecordCategory =
  | 'hiring'
  | 'qualification'
  | 'training'
  | 'specialty'
  | 'skill'
  | 'promotion'
  | 'transfer'
  | 'review'
  | 'termination';

export type EvidenceStatus = 'claimed' | 'verified';

export type OriginStatus = 'recorded' | 'legacy_proven' | 'legacy_unproven';

/** Registro versionado do prontuário, com origem e comprovação. */
export type ProfessionalRecord = {
  id: string;
  employeeId: string;
  category: RecordCategory;
  description: string;
  evidenceRef: string | null;
  evidenceStatus: EvidenceStatus;
  supersedesId: string | null;
  recordedBy: string;
  recordedAt: string;
  originCompanyId: string | null;
  originCompanyName: string | null;
  originInstallationId: string | null;
  originStatus: OriginStatus;
  isCurrent: boolean;
};

/** Transferência do funcionário entre empresas da instalação. */
export type CompanyTransfer = {
  id: string;
  employeeId: string;
  installationId: string;
  fromCompanyId: string;
  fromCompanyName: string;
  toCompanyId: string;
  toCompanyName: string;
  fromPositionId: string;
  fromPositionName: string;
  toPositionId: string;
  toPositionName: string;
  reason: string;
  transferredBy: string;
  transferredAt: string;
};

/** Cargo de outra empresa disponível como destino de transferência. */
export type TransferTarget = {
  positionId: string;
  position: string;
  departmentId: string;
  department: string;
  companyId: string;
  company: string;
};

/** Dados de um novo registro do prontuário. */
export type AppendEmployeeRecordRequest = {
  category: RecordCategory;
  description: string;
  evidenceStatus: EvidenceStatus;
  evidenceRef?: string | null;
  supersedesId?: string | null;
};

/** Dados de uma transferência entre empresas. */
export type TransferEmployeeCompanyRequest = {
  toPositionId: string;
  reason: string;
};

export const CATEGORY_LABELS: Record<RecordCategory, string> = {
  hiring: 'Contratação',
  qualification: 'Formação',
  training: 'Capacitação',
  specialty: 'Especialidade',
  skill: 'Habilidade',
  promotion: 'Promoção',
  transfer: 'Transferência',
  review: 'Avaliação',
  termination: 'Desligamento'
};

export const EVIDENCE_LABELS: Record<EvidenceStatus, string> = {
  claimed: 'Declaração',
  verified: 'Evidência'
};

export const ORIGIN_STATUS_LABELS: Record<OriginStatus, string> = {
  recorded: 'Origem registrada',
  legacy_proven: 'Origem comprovada no histórico',
  legacy_unproven: 'Origem não comprovada (legado)'
};

/**
 * Rótulo da empresa de origem de um registro. Legado sem origem
 * comprovável nunca é apresentado como se fosse da empresa atual.
 */
export function originLabel(record: ProfessionalRecord): string {
  if (record.originStatus === 'legacy_unproven' || !record.originCompanyName) {
    return 'Empresa de origem não comprovada (registro legado)';
  }
  return record.originCompanyName;
}

/** Funcionários disponíveis para seleção, pelo diretório existente. */
export function listEmployees(): Promise<EmployeeDirectoryEntry[]> {
  return invoke<EmployeeDirectoryEntry[]>('list_employee_directory');
}

/** Histórico completo do prontuário, com a origem de cada registro. */
export function listEmployeeRecordHistory(
  employeeId: string
): Promise<ProfessionalRecord[]> {
  return invoke<ProfessionalRecord[]>('list_employee_record_history', { employeeId });
}

/** Perfil vigente do prontuário (versões atuais). */
export function listEmployeeCurrentRecords(
  employeeId: string
): Promise<ProfessionalRecord[]> {
  return invoke<ProfessionalRecord[]>('list_employee_current_records', { employeeId });
}

/**
 * Acrescenta um registro ao prontuário. A empresa de origem é
 * resolvida pelo backend; correções substituem a versão anterior
 * sem apagar o histórico.
 */
export function appendEmployeeRecord(
  employeeId: string,
  request: AppendEmployeeRecordRequest
): Promise<ProfessionalRecord> {
  return invoke<ProfessionalRecord>('append_employee_record', { employeeId, request });
}

/**
 * Transfere o funcionário para um cargo de outra empresa,
 * preservando o prontuário e as origens dos registros.
 */
export function transferEmployeeCompany(
  employeeId: string,
  request: TransferEmployeeCompanyRequest
): Promise<CompanyTransfer> {
  return invoke<CompanyTransfer>('transfer_employee_company', { employeeId, request });
}

/** Transferências entre empresas já registradas do funcionário. */
export function listEmployeeCompanyTransfers(
  employeeId: string
): Promise<CompanyTransfer[]> {
  return invoke<CompanyTransfer[]>('list_employee_company_transfers', { employeeId });
}

/** Cargos de outras empresas que podem receber o funcionário. */
export function listTransferTargets(employeeId: string): Promise<TransferTarget[]> {
  return invoke<TransferTarget[]>('list_transfer_targets', { employeeId });
}
