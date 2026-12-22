import type { SkillLibraryEntry } from './skills';

/**
 * Diff determinístico entre duas versões da mesma habilidade
 * (issue #39, follow-up "diffs entre versões").
 *
 * Funções puras sobre os dados que `list_skill_library` já devolve:
 * nenhum IPC novo. O conteúdo da habilidade é dado não confiável:
 * aqui ele só é comparado como texto, nunca interpretado como
 * instrução, e a tela o renderiza escapado (sem `{@html}`).
 *
 * Campos comparados: nome, objetivo, status, escopo (empresa),
 * pré-condições e passos do manifesto (por posição), ferramentas
 * requeridas (conjuntos) e schemas de entrada/saída quando o
 * manifesto os declara. Nome e objetivo vivem na habilidade, não
 * na versão, então entre versões da mesma habilidade eles só
 * mudam se o cadastro foi editado entre as leituras.
 */

export type DiffKind = 'unchanged' | 'added' | 'removed' | 'changed';

export interface FieldDiff {
  changed: boolean;
  before: string;
  after: string;
}

export interface ItemDiff {
  /** Posição 1-based na lista comparada. */
  position: number;
  kind: DiffKind;
  before: string | null;
  after: string | null;
}

export interface SetDiff {
  added: string[];
  removed: string[];
  unchanged: string[];
}

export interface SkillVersionDiff {
  /** `true` quando nenhum campo comparado difere. */
  identical: boolean;
  name: FieldDiff;
  objective: FieldDiff;
  status: FieldDiff;
  scope: FieldDiff;
  /** Pré-condições do manifesto, por posição; vazio se nenhuma versão declara. */
  preconditions: ItemDiff[];
  /** Passos do procedimento, por posição. */
  steps: ItemDiff[];
  requiredTools: SetDiff;
  /** Schema de entrada declarado no manifesto; `null` se nenhuma versão declara. */
  inputSchema: FieldDiff | null;
  /** Schema de saída declarado no manifesto; `null` se nenhuma versão declara. */
  outputSchema: FieldDiff | null;
  /** Contagem de itens adicionados/removidos/alterados (passos + pré-condições). */
  summary: { added: number; removed: number; changed: number };
}

interface ParsedManifest {
  steps: string[];
  preconditions: string[];
  inputSchema: string | null;
  outputSchema: string | null;
}

function stringList(value: unknown): string[] {
  if (Array.isArray(value)) {
    return value.filter((item): item is string => typeof item === 'string');
  }
  if (typeof value === 'string' && value.trim().length > 0) {
    return [value];
  }
  return [];
}

/** Serialização estável (chaves ordenadas) para comparar schemas. */
function stableStringify(value: unknown): string {
  if (value === null || typeof value !== 'object') {
    return JSON.stringify(value) ?? '';
  }
  if (Array.isArray(value)) {
    return `[${value.map(stableStringify).join(',')}]`;
  }
  const entries = Object.entries(value as Record<string, unknown>)
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([key, item]) => `${JSON.stringify(key)}:${stableStringify(item)}`);
  return `{${entries.join(',')}}`;
}

function schemaText(value: unknown): string | null {
  if (value === undefined || value === null) return null;
  return typeof value === 'string' ? value : stableStringify(value);
}

/**
 * Leitura tolerante do manifesto, espelhando o backend: `steps` é a
 * lista de passos; sem ela, `procedure`/`instructions` é o texto
 * único do procedimento. Manifesto ilegível vira listas vazias,
 * sem inventar conteúdo.
 */
export function parseSkillManifest(manifest: string): ParsedManifest {
  let parsed: Record<string, unknown> = {};
  try {
    const raw: unknown = JSON.parse(manifest);
    if (raw !== null && typeof raw === 'object' && !Array.isArray(raw)) {
      parsed = raw as Record<string, unknown>;
    }
  } catch {
    // Manifesto ilegível: diff mostra ausência, não conteúdo inventado.
  }
  let steps = stringList(parsed.steps);
  if (steps.length === 0) {
    steps = stringList(parsed.procedure ?? parsed.instructions);
  }
  return {
    steps,
    preconditions: stringList(parsed.preconditions ?? parsed.pre_conditions),
    inputSchema: schemaText(parsed.input_schema),
    outputSchema: schemaText(parsed.output_schema)
  };
}

function fieldDiff(before: string, after: string): FieldDiff {
  return { changed: before !== after, before, after };
}

function optionalFieldDiff(before: string | null, after: string | null): FieldDiff | null {
  if (before === null && after === null) return null;
  return fieldDiff(before ?? '', after ?? '');
}

/** Diff por posição: mesma posição com texto diverso é alteração. */
function itemDiffs(before: string[], after: string[]): ItemDiff[] {
  const length = Math.max(before.length, after.length);
  const items: ItemDiff[] = [];
  for (let index = 0; index < length; index += 1) {
    const oldItem = index < before.length ? before[index] : null;
    const newItem = index < after.length ? after[index] : null;
    const kind: DiffKind =
      oldItem === null
        ? 'added'
        : newItem === null
          ? 'removed'
          : oldItem === newItem
            ? 'unchanged'
            : 'changed';
    items.push({ position: index + 1, kind, before: oldItem, after: newItem });
  }
  return items;
}

function setDiff(before: string[], after: string[]): SetDiff {
  const beforeSet = new Set(before);
  const afterSet = new Set(after);
  return {
    added: after.filter((item) => !beforeSet.has(item)),
    removed: before.filter((item) => !afterSet.has(item)),
    unchanged: after.filter((item) => beforeSet.has(item))
  };
}

/**
 * Compara `before` → `after`, duas versões da mesma habilidade.
 * A ordem importa: adicionado/removido são relativos a essa direção.
 */
export function diffSkillVersions(
  before: SkillLibraryEntry,
  after: SkillLibraryEntry
): SkillVersionDiff {
  const oldManifest = parseSkillManifest(before.manifest);
  const newManifest = parseSkillManifest(after.manifest);
  const preconditions = itemDiffs(oldManifest.preconditions, newManifest.preconditions);
  const steps = itemDiffs(oldManifest.steps, newManifest.steps);
  const requiredTools = setDiff(before.required_tools, after.required_tools);
  const name = fieldDiff(before.name, after.name);
  const objective = fieldDiff(before.objective, after.objective);
  const status = fieldDiff(before.status, after.status);
  const scope = fieldDiff(before.company_name, after.company_name);
  const inputSchema = optionalFieldDiff(oldManifest.inputSchema, newManifest.inputSchema);
  const outputSchema = optionalFieldDiff(oldManifest.outputSchema, newManifest.outputSchema);
  const items = [...preconditions, ...steps];
  const summary = {
    added: items.filter((item) => item.kind === 'added').length,
    removed: items.filter((item) => item.kind === 'removed').length,
    changed: items.filter((item) => item.kind === 'changed').length
  };
  const identical =
    !name.changed &&
    !objective.changed &&
    !status.changed &&
    !scope.changed &&
    summary.added === 0 &&
    summary.removed === 0 &&
    summary.changed === 0 &&
    requiredTools.added.length === 0 &&
    requiredTools.removed.length === 0 &&
    !(inputSchema?.changed ?? false) &&
    !(outputSchema?.changed ?? false);
  return {
    identical,
    name,
    objective,
    status,
    scope,
    preconditions,
    steps,
    requiredTools,
    inputSchema,
    outputSchema,
    summary
  };
}

/** Habilidades com pelo menos duas versões, para o seletor de comparação. */
export function comparableSkills(
  skills: SkillLibraryEntry[]
): { skill_id: string; name: string; versions: SkillLibraryEntry[] }[] {
  const bySkill = new Map<string, SkillLibraryEntry[]>();
  for (const entry of skills) {
    const list = bySkill.get(entry.skill_id) ?? [];
    list.push(entry);
    bySkill.set(entry.skill_id, list);
  }
  return [...bySkill.values()]
    .filter((versions) => versions.length >= 2)
    .map((versions) => {
      const sorted = [...versions].sort((a, b) => a.version - b.version);
      return { skill_id: sorted[0].skill_id, name: sorted[0].name, versions: sorted };
    })
    .sort((a, b) => a.name.localeCompare(b.name, 'pt-BR'));
}
