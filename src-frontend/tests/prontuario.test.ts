import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  appendEmployeeRecord,
  listEmployeeRecordHistory,
  originLabel,
  transferEmployeeCompany,
  type ProfessionalRecord
} from '../src/lib/prontuario';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(undefined);
});

function record(overrides: Partial<ProfessionalRecord>): ProfessionalRecord {
  return {
    id: 'rec-1',
    employeeId: 'emp-1',
    category: 'skill',
    description: 'Habilidade: planilhas',
    evidenceRef: null,
    evidenceStatus: 'claimed',
    supersedesId: null,
    recordedBy: 'owner-1',
    recordedAt: '2026-12-01 10:00:00',
    originCompanyId: 'comp-a',
    originCompanyName: 'Empresa A',
    originInstallationId: 'inst-1',
    originStatus: 'recorded',
    isCurrent: true,
    ...overrides
  };
}

describe('originLabel', () => {
  it('mostra a empresa de origem registrada', () => {
    expect(originLabel(record({}))).toBe('Empresa A');
  });

  it('nunca presume a empresa atual para legado sem origem comprovada', () => {
    const legacy = record({
      originCompanyId: null,
      originCompanyName: null,
      originInstallationId: null,
      originStatus: 'legacy_unproven'
    });
    expect(originLabel(legacy)).toBe(
      'Empresa de origem não comprovada (registro legado)'
    );
  });
});

describe('commands do prontuário', () => {
  it('lista o histórico pelo command de histórico completo', async () => {
    await listEmployeeRecordHistory('emp-1');
    expect(invokeMock).toHaveBeenCalledWith('list_employee_record_history', {
      employeeId: 'emp-1'
    });
  });

  it('registra sem enviar empresa de origem, autor ou instante', async () => {
    await appendEmployeeRecord('emp-1', {
      category: 'qualification',
      description: 'Formação em atendimento',
      evidenceStatus: 'verified',
      evidenceRef: 'certificado://formacao-2026',
      supersedesId: 'rec-0'
    });
    expect(invokeMock).toHaveBeenCalledWith('append_employee_record', {
      employeeId: 'emp-1',
      request: {
        category: 'qualification',
        description: 'Formação em atendimento',
        evidenceStatus: 'verified',
        evidenceRef: 'certificado://formacao-2026',
        supersedesId: 'rec-0'
      }
    });
  });

  it('transfere apenas com cargo destino e motivo', async () => {
    await transferEmployeeCompany('emp-1', {
      toPositionId: 'pos-b',
      reason: 'Reorganização da equipe'
    });
    expect(invokeMock).toHaveBeenCalledWith('transfer_employee_company', {
      employeeId: 'emp-1',
      request: { toPositionId: 'pos-b', reason: 'Reorganização da equipe' }
    });
  });
});
