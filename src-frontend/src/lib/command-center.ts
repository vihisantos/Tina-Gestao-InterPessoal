export type OverviewCompany = { id: string; name: string; status: string };
export type OverviewEmployee = { id: string; name: string; companyId: string; supervisor?: string | null };
export type OverviewSnapshot = { employeeId: string; state: string; stateSince: string };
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

  return companies.map((company, index) => {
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
    const hasMissingState = snapshots.length !== members.length;
    const hasAttentionState = snapshots.some(snapshot =>
      ['awaiting_approval', 'suspended', 'terminated'].includes(snapshot.state)
    );
    const status: OrganizationOverview['status'] =
      company.status === 'suspended' ? 'Crítico'
        : company.status !== 'active' || hasMissingState || hasAttentionState ? 'Atenção'
          : members.length === 0 ? 'Sem equipe' : 'OK';
    const latest = snapshots.map(snapshot => snapshot.stateSince).filter(Boolean).sort().at(-1) ?? null;
    return { id: company.id, name: company.name, director, status, lastUpdated: latest };
  });
}
