import { describe, expect, it } from 'vitest';
import { buildOrganizationOverview } from '../src/lib/command-center';

describe('buildOrganizationOverview', () => {
  it('identifies a single top-level employee and uses the latest persisted state', () => {
    const rows = buildOrganizationOverview(
      [{ id: 'co-1', name: 'Acme', status: 'active' }],
      [
        { id: 'e-1', name: 'Ana', companyId: 'co-1', active: true, supervisor: null },
        { id: 'e-2', name: 'Bia', companyId: 'co-1', active: true, supervisor: 'Ana' }
      ],
      [[
        { employeeId: 'e-1', state: 'working', cadastralActive: true, stateSince: '2026-12-24 10:00:00' },
        { employeeId: 'e-2', state: 'available', cadastralActive: true, stateSince: '2026-12-24 11:00:00' }
      ]]
    );
    expect(rows[0]).toMatchObject({ director: 'Ana', status: 'OK', lastUpdated: '2026-12-24 11:00:00' });
  });

  it('does not invent a director or healthy status when data is missing', () => {
    const rows = buildOrganizationOverview(
      [{ id: 'co-1', name: 'Acme', status: 'active' }, { id: 'co-2', name: 'Empty', status: 'active' }],
      [{ id: 'e-1', name: 'Ana', companyId: 'co-1', active: true, supervisor: null }],
      [[], []]
    );
    expect(rows[0]).toMatchObject({ director: 'Ana', status: 'Atenção', lastUpdated: null });
    expect(rows[1]).toMatchObject({ director: 'Não identificado', status: 'Sem equipe', lastUpdated: null });
  });

  it('marks suspended organizations as critical and multiple roots explicitly', () => {
    const rows = buildOrganizationOverview(
      [{ id: 'co-1', name: 'Acme', status: 'suspended' }],
      [
        { id: 'e-1', name: 'Ana', companyId: 'co-1', active: true },
        { id: 'e-2', name: 'Bia', companyId: 'co-1', active: true }
      ],
      [[
        { employeeId: 'e-1', state: 'working', cadastralActive: true, stateSince: '2026-12-24 10:00:00' },
        { employeeId: 'e-2', state: 'working', cadastralActive: true, stateSince: '2026-12-24 10:30:00' }
      ]]
    );
    expect(rows[0]).toMatchObject({ director: 'Múltiplos responsáveis (2)', status: 'Crítico' });
  });

  it('does not count a cadastral inactive employee as a healthy active team', () => {
    const rows = buildOrganizationOverview(
      [{ id: 'co-1', name: 'Acme', status: 'active' }],
      [{ id: 'e-1', name: 'Ana', companyId: 'co-1', active: false }],
      [[{ employeeId: 'e-1', state: 'working', cadastralActive: false, stateSince: '2026-12-24 10:00:00' }]]
    );
    expect(rows[0].status).toBe('Atenção');
  });

  it('does not report OK when every employee is operationally terminated', () => {
    const rows = buildOrganizationOverview(
      [{ id: 'co-1', name: 'Acme', status: 'active' }],
      [
        { id: 'e-1', name: 'Ana', companyId: 'co-1', active: true },
        { id: 'e-2', name: 'Bia', companyId: 'co-1', active: true }
      ],
      [[
        { employeeId: 'e-1', state: 'terminated', cadastralActive: true, stateSince: '2026-12-24 10:00:00' },
        { employeeId: 'e-2', state: 'terminated', cadastralActive: true, stateSince: '2026-12-24 10:30:00' }
      ]]
    );
    expect(rows[0].status).toBe('Atenção');
  });

  it('does not let a terminated employee downgrade an otherwise active team', () => {
    const rows = buildOrganizationOverview(
      [{ id: 'co-1', name: 'Acme', status: 'active' }],
      [
        { id: 'e-1', name: 'Ana', companyId: 'co-1', active: true },
        { id: 'e-2', name: 'Bia', companyId: 'co-1', active: true }
      ],
      [[
        { employeeId: 'e-1', state: 'available', cadastralActive: true, stateSince: '2026-12-24 10:00:00' },
        { employeeId: 'e-2', state: 'terminated', cadastralActive: true, stateSince: '2026-12-24 10:30:00' }
      ]]
    );
    expect(rows[0].status).toBe('OK');
  });
});
