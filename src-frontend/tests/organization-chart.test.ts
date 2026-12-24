import { describe, expect, it } from 'vitest';
import { buildOrganizationChart } from '../src/lib/organization-chart';
import type { EmployeeDirectoryEntry } from '../src/lib/personnel';

const employee = (id: string, name: string, supervisor: string | null = null, companyId = 'co-1'): EmployeeDirectoryEntry => ({
  id, name, positionId: 'p-1', position: 'Cargo', departmentId: 'd-1', department: 'Equipe',
  companyId, company: companyId, active: true, supervisor
});

describe('buildOrganizationChart', () => {
  it('builds a parent-first hierarchy using unique supervisor names', () => {
    const result = buildOrganizationChart([employee('a', 'Ana'), employee('b', 'Bia', 'Ana'), employee('c', 'Caio', 'Bia')]);
    expect(result.nodes.map(node => [node.employee.id, node.depth])).toEqual([['a', 0], ['b', 1], ['c', 2]]);
    expect(result.unresolved).toEqual([]);
  });
  it('does not connect employees across organizations', () => {
    const result = buildOrganizationChart([employee('a', 'Ana'), employee('b', 'Bia', 'Ana', 'co-2')]);
    expect(result.nodes.map(node => node.employee.id)).toEqual(['a']);
    expect(result.unresolved.map(row => row.id)).toEqual(['b']);
  });
  it('keeps ambiguous, missing and self supervisor references unresolved', () => {
    const result = buildOrganizationChart([employee('a', 'Ana'), employee('b', 'Ana'), employee('c', 'Bia', 'Ana'), employee('d', 'Duda', 'Ausente'), employee('e', 'Eva', 'Eva')]);
    expect(result.nodes.map(node => node.employee.id)).toEqual(['a', 'b']);
    expect(result.unresolved.map(row => row.id).sort()).toEqual(['c', 'd', 'e']);
  });
  it('detects cycles and does not recurse indefinitely', () => {
    const result = buildOrganizationChart([employee('a', 'Ana', 'Bia'), employee('b', 'Bia', 'Ana'), employee('c', 'Caio', 'Ana')]);
    expect(result.nodes).toEqual([]);
    expect(result.unresolved.map(row => row.id).sort()).toEqual(['a', 'b', 'c']);
  });
  it('search keeps matching employees and their ancestors visible', () => {
    const result = buildOrganizationChart([employee('a', 'Ana'), employee('b', 'Bia', 'Ana'), employee('c', 'Caio', 'Bia')], 'Caio');
    expect(result.nodes.map(node => node.employee.id)).toEqual(['a', 'b', 'c']);
  });
});
