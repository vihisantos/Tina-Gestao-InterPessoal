import type { EmployeeDirectoryEntry } from './personnel';

export type OrganizationChartNode = { employee: EmployeeDirectoryEntry; depth: number; parentName: string | null };
export type OrganizationChart = { nodes: OrganizationChartNode[]; unresolved: EmployeeDirectoryEntry[] };

/** Builds a read-only hierarchy. Supervisor names are linked only when unique within the same company. */
export function buildOrganizationChart(employees: EmployeeDirectoryEntry[], query = ''): OrganizationChart {
  const normalize = (value: string) => value.trim().normalize('NFD').replace(/\p{Diacritic}/gu, '').toLocaleLowerCase('pt-BR');
  const parentById = new Map<string, string>();
  const unresolvedIds = new Set<string>();
  for (const employee of employees) {
    const supervisor = employee.supervisor?.trim();
    if (!supervisor) continue;
    const matches = employees.filter(candidate => candidate.companyId === employee.companyId && normalize(candidate.name) === normalize(supervisor));
    if (matches.length !== 1 || matches[0].id === employee.id) unresolvedIds.add(employee.id);
    else parentById.set(employee.id, matches[0].id);
  }

  const cycleIds = new Set<string>();
  for (const employee of employees) {
    const path: string[] = [];
    const positions = new Map<string, number>();
    let current: string | undefined = employee.id;
    while (current && parentById.has(current)) {
      const seenAt = positions.get(current);
      if (seenAt !== undefined) {
        for (const id of path.slice(seenAt)) cycleIds.add(id);
        break;
      }
      positions.set(current, path.length);
      path.push(current);
      current = parentById.get(current);
    }
  }
  for (const id of cycleIds) unresolvedIds.add(id);
  for (const employee of employees) {
    let parent = parentById.get(employee.id);
    const visited = new Set<string>();
    while (parent && !visited.has(parent)) {
      if (cycleIds.has(parent) || unresolvedIds.has(parent)) { unresolvedIds.add(employee.id); break; }
      visited.add(parent);
      parent = parentById.get(parent);
    }
  }

  const needle = normalize(query);
  const visibleIds = new Set(employees.map(employee => employee.id));
  if (needle) {
    const included = new Set<string>();
    for (const employee of employees.filter(row => normalize([row.name, row.position, row.department, row.company, row.supervisor ?? ''].join(' ')).includes(needle))) {
      included.add(employee.id);
      let parent = parentById.get(employee.id);
      const visited = new Set<string>();
      while (parent && !visited.has(parent)) { included.add(parent); visited.add(parent); parent = parentById.get(parent); }
    }
    visibleIds.clear();
    for (const id of included) visibleIds.add(id);
  }

  const children = new Map<string, EmployeeDirectoryEntry[]>();
  for (const employee of employees) {
    const parent = parentById.get(employee.id);
    if (!parent || unresolvedIds.has(employee.id) || unresolvedIds.has(parent)) continue;
    const group = children.get(parent) ?? [];
    group.push(employee);
    children.set(parent, group);
  }
  const sort = (a: EmployeeDirectoryEntry, b: EmployeeDirectoryEntry) => a.name.localeCompare(b.name, 'pt-BR') || a.id.localeCompare(b.id);
  const nodes: OrganizationChartNode[] = [];
  const visited = new Set<string>();
  const visit = (employee: EmployeeDirectoryEntry, depth: number) => {
    if (visited.has(employee.id) || !visibleIds.has(employee.id)) return;
    visited.add(employee.id);
    nodes.push({ employee, depth, parentName: employee.supervisor ?? null });
    for (const child of (children.get(employee.id) ?? []).sort(sort)) visit(child, depth + 1);
  };
  employees.filter(employee => !parentById.has(employee.id) && !unresolvedIds.has(employee.id)).sort(sort).forEach(root => visit(root, 0));
  const unresolved = employees.filter(employee => unresolvedIds.has(employee.id) && visibleIds.has(employee.id)).sort(sort);
  for (const employee of employees) {
    if (!visited.has(employee.id) && !unresolvedIds.has(employee.id) && visibleIds.has(employee.id)) unresolved.push(employee);
  }
  return { nodes, unresolved };
}
