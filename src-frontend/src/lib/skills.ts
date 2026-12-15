import { invoke } from '@tauri-apps/api/core';

/**
 * Biblioteca de habilidades reutilizáveis (issue #39).
 *
 * Habilidade é orientação de procedimento, nunca autorização: o
 * vínculo orienta as execuções do funcionário, mas não concede
 * ferramentas nem permissões. Sessão, escopo, ciclo de vida das
 * versões e validação do manifesto acontecem no backend; aqui só
 * trafegam seletores e o conteúdo do procedimento.
 */

export type SkillVersionStatus = 'draft' | 'validated' | 'published' | 'retired';

export interface SkillLibraryEntry {
  skill_id: string;
  name: string;
  objective: string;
  company_id: string;
  company_name: string;
  version: number;
  status: SkillVersionStatus;
  required_tools: string[];
  manifest: string;
}

export interface EmployeeSkillAssignment {
  skill_id: string;
  name: string;
  objective: string;
  version: number;
  status: SkillVersionStatus;
  origin: 'hiring' | 'training';
  justification: string;
  assigned_at: string;
  active: boolean;
}

export const SKILL_STATUS_LABELS: Record<SkillVersionStatus, string> = {
  draft: 'Rascunho',
  validated: 'Validada',
  published: 'Publicada',
  retired: 'Descontinuada'
};

export const SKILL_ORIGIN_LABELS: Record<'hiring' | 'training', string> = {
  hiring: 'Contratação',
  training: 'Treinamento'
};

/** Próxima transição válida do ciclo de vida, quando houver. */
export function nextTransition(
  status: SkillVersionStatus
): { target: SkillVersionStatus; label: string } | null {
  switch (status) {
    case 'draft':
      return { target: 'validated', label: 'Validar versão' };
    case 'validated':
      return { target: 'published', label: 'Publicar versão' };
    case 'published':
      return { target: 'retired', label: 'Descontinuar versão' };
    default:
      return null;
  }
}

/**
 * Monta o manifesto JSON a partir dos passos (um por linha) e das
 * ferramentas requeridas selecionadas. O backend revalida o JSON e
 * o catálogo de ferramentas.
 */
export function buildManifest(stepsText: string, requiredTools: string[]): string {
  const steps = stepsText
    .split('\n')
    .map((step) => step.trim())
    .filter((step) => step.length > 0);
  const manifest: Record<string, unknown> = { steps };
  if (requiredTools.length > 0) {
    manifest.required_tools = requiredTools;
  }
  return JSON.stringify(manifest);
}

/** Extrai os passos de um manifesto persistido, um por linha. */
export function manifestSteps(manifest: string): string {
  try {
    const parsed = JSON.parse(manifest) as { steps?: unknown };
    if (Array.isArray(parsed.steps)) {
      return parsed.steps.filter((step) => typeof step === 'string').join('\n');
    }
  } catch {
    // Manifesto ilegível: a tela mostra o texto bruto em outro campo.
  }
  return '';
}

export function listSkillLibrary(): Promise<SkillLibraryEntry[]> {
  return invoke<SkillLibraryEntry[]>('list_skill_library');
}

export function listEmployeeSkills(employeeId: string): Promise<EmployeeSkillAssignment[]> {
  return invoke<EmployeeSkillAssignment[]>('list_employee_skills', { employeeId });
}

export function createSkill(companyId: string, name: string, objective: string): Promise<string> {
  return invoke<string>('create_skill', {
    request: { companyId, name, objective }
  });
}

export function createSkillVersion(skillId: string, manifest: string): Promise<number> {
  return invoke<number>('create_skill_version', { skillId, manifest });
}

export function transitionSkillVersion(
  skillId: string,
  version: number,
  targetStatus: SkillVersionStatus
): Promise<void> {
  return invoke('transition_skill_version', { skillId, version, targetStatus });
}

export function assignEmployeeSkill(
  employeeId: string,
  skillId: string,
  version: number,
  justification: string
): Promise<void> {
  return invoke('assign_employee_skill', { employeeId, skillId, version, justification });
}

export function unassignEmployeeSkill(employeeId: string, skillId: string): Promise<void> {
  return invoke('unassign_employee_skill', { employeeId, skillId });
}
