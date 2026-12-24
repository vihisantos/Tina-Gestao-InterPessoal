export type OverviewCompany = { id: string; name: string; status: string };
export type OverviewEmployee = {
  id: string;
  name: string;
  companyId: string;
  active: boolean;
  supervisor?: string | null;
};
export type OverviewSnapshot = {
  employeeId: string;
  state: string;
  cadastralActive: boolean;
  stateSince: string;
};
export type OrganizationOverview = {
  id: string;
  name: string;
  director: string;
  status: 'OK' | 'Atenção' | 'Crítico' | 'Sem equipe';
  lastUpdated: string | null;
};

/** Produz linhas do Comando Central apenas a partir de dados persistidos. */
export function buildOrganizationOverview(
  companies: OverviewCompany[],
  employees: OverviewEmployee[],
  snapshotsByCompany: OverviewSnapshot[][]
): OrganizationOverview[] {
  const snapshotsByEmployee = new Map<string, OverviewSnapshot>();
  for (const snapshots of snapshotsByCompany) {
    for (const snapshot of snapshots) snapshotsByEmployee.set(snapshot.employeeId, snapshot);
  }

  return companies.map(company => {
    const members = employees.filter(employee => employee.companyId === company.id);
    const leaders = members.filter(employee => !employee.supervisor);
    const snapshots = members.map(employee => snapshotsByEmployee.get(employee.id)).filter(
      (snapshot): snapshot is OverviewSnapshot => snapshot !== undefined
    );
    const director = leaders.length === 1
      ? leaders[0].name
      : leaders.length > 1
        ? `Múltiplos responsáveis (${leaders.length})`
        : 'Não identificado';
    const hasUnresolvedActiveMember = members.some(employee => {
      if (!employee.active) return false;
      const snapshot = snapshotsByEmployee.get(employee.id);
      return !snapshot
        || !snapshot.cadastralActive
        || !['available', 'working', 'terminated'].includes(snapshot.state);
    });
    const hasActiveTeam = members.some(employee => {
      const snapshot = snapshotsByEmployee.get(employee.id);
      return employee.active
        && snapshot?.cadastralActive === true
        && ['available', 'working'].includes(snapshot.state);
    });
    const status: OrganizationOverview['status'] =
      company.status === 'suspended' ? 'Crítico'
        : company.status !== 'active' ? 'Atenção'
          : members.length === 0 ? 'Sem equipe'
            : hasUnresolvedActiveMember || !hasActiveTeam ? 'Atenção' : 'OK';
    const latest = snapshots.map(snapshot => snapshot.stateSince).filter(Boolean).sort().at(-1) ?? null;
    return { id: company.id, name: company.name, director, status, lastUpdated: latest };
  });
}
