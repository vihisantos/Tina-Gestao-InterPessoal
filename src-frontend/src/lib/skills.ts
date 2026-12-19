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
  last_validation_result: 'pass' | 'fail' | null;
  last_validation_at: string | null;
  validation_current: boolean;
}

export interface SkillValidationCheck {
  name: string;
  pass: boolean;
  detail: string;
}

export interface SkillValidationRun {
  id: string;
  skill_id: string;
  version: number;
  content_digest: string;
  result: 'pass' | 'fail';
  checks: SkillValidationCheck[];
  status_after: SkillVersionStatus;
  created_at: string;
}

export interface PositionSkillLink {
  skill_id: string;
  name: string;
  objective: string;
  version: number;
  status: SkillVersionStatus;
  active: boolean;
}

export const VALIDATION_CHECK_LABELS: Record<string, string> = {
  manifest_schema: 'Manifesto legível e dentro do formato',
  required_tools_catalog: 'Ferramentas requeridas no catálogo',
  prompt_injection_scan: 'Procedimento sem instruções ocultas ou de desvio',
  scope: 'Empresa ativa nesta instalação'
};

/** Rótulos das checagens reprovadas de uma rodada, para a tela. */
export function failedCheckLabels(run: SkillValidationRun): string[] {
  return run.checks
    .filter((check) => !check.pass)
    .map((check) => VALIDATION_CHECK_LABELS[check.name] ?? check.name);
}

/**
 * Resumo da última validação de uma versão, para a biblioteca.
 * `null` quando a versão nunca foi validada. Quando a última
 * rodada aprovou mas o conteúdo mudou depois, o resumo avisa que
 * a aprovação não cobre o conteúdo atual (gate da migration 038).
 */
export function validationSummary(
  entry: SkillLibraryEntry
): { tone: 'ok' | 'warn'; label: string } | null {
  if (!entry.last_validation_result) return null;
  if (entry.last_validation_result === 'fail') {
    return { tone: 'warn', label: 'Última validação reprovou esta versão' };
  }
  if (!entry.validation_current) {
    return {
      tone: 'warn',
      label: 'O conteúdo mudou depois da validação aprovada; valide novamente'
    };
  }
  return { tone: 'ok', label: 'Validação aprovada para o conteúdo atual' };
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

/**
 * Roda a validação determinística de uma versão candidata e
 * devolve a rodada registrada. Rodada aprovada avança um rascunho
 * para validada; publicar exige rodada aprovada para o conteúdo
 * atual.
 */
export function validateSkillVersion(
  skillId: string,
  version: number
): Promise<SkillValidationRun> {
  return invoke<SkillValidationRun>('validate_skill_version', { skillId, version });
}

/** Lista o conjunto recomendado de habilidades de um cargo. */
export function listPositionSkills(positionId: string): Promise<PositionSkillLink[]> {
  return invoke<PositionSkillLink[]>('list_position_skills', { positionId });
}

/**
 * Adiciona uma versão publicada ao conjunto recomendado do cargo.
 * Vale para contratações e ativações futuras: funcionários atuais
 * só recebem a habilidade por atribuição explícita.
 */
export function addPositionSkill(
  positionId: string,
  skillId: string,
  version: number
): Promise<void> {
  return invoke('add_position_skill', { positionId, skillId, version });
}

/** Remove uma habilidade do conjunto recomendado do cargo. */
export function removePositionSkill(positionId: string, skillId: string): Promise<void> {
  return invoke('remove_position_skill', { positionId, skillId });
}
