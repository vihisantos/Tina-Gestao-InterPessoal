// Regras puras do primeiro uso guiado: quem vê o fluxo, em qual etapa
// retoma e o que cada etapa significa. Sem migration: o ponto de
// retomada é derivado dos dados reais (chave salva, organizações,
// funcionários, modelo aprovado e conversas) e um marcador local só
// registra se o fluxo já começou ou já foi concluído neste computador.
//
// Quem já usava a Tina nunca vê o fluxo: sem marcador e com qualquer
// dado (conversa, organização ou funcionário), a instalação é tratada
// como existente e o marcador nasce concluído. A chave sozinha não
// conta como dado: quem só salvou a chave retoma na organização.

export type FirstUseStep = 'chave' | 'organizacao' | 'funcionario' | 'modelo' | 'pronto';

export type FirstUseMarker = 'em-andamento' | 'concluido' | null;

export const FIRST_USE_MARKER_KEY = 'tina.primeiro-uso';

export type FirstUseProbe = {
  hasKey: boolean;
  companies: number;
  employees: number;
  /** Modelo aprovado do primeiro funcionário; null sem funcionário. */
  firstEmployeeModelApproved: boolean | null;
  chats: number;
};

export type FirstUseDecision =
  | { show: false; markConcluded: boolean }
  | { show: true; step: FirstUseStep };

/** Etapa em que o fluxo retoma, a partir do que já existe de verdade. */
export function firstUseResumeStep(probe: FirstUseProbe): FirstUseStep {
  if (!probe.hasKey) return 'chave';
  if (probe.companies === 0) return 'organizacao';
  if (probe.employees === 0) return 'funcionario';
  if (probe.firstEmployeeModelApproved === false) return 'modelo';
  return 'pronto';
}

/**
 * Primeira etapa que falta depois da chave, segundo os dados já
 * conhecidos. Quem pulou a chave, criou organização e funcionário,
 * fechou o app e reabriu retoma na chave; ao sair dela (salvando ou
 * pulando de novo) vai para o que falta de verdade, nunca de volta
 * ao formulário vazio de organização, que duplicaria a organização
 * ou pularia a aprovação do modelo.
 */
export function firstUseStepAfterKey(state: {
  hasCompany: boolean;
  hasEmployee: boolean;
  modelApproved: boolean;
}): FirstUseStep {
  if (!state.hasCompany) return 'organizacao';
  if (!state.hasEmployee) return 'funcionario';
  if (!state.modelApproved) return 'modelo';
  return 'pronto';
}

export function decideFirstUse(marker: FirstUseMarker, probe: FirstUseProbe): FirstUseDecision {
  if (marker === 'concluido') return { show: false, markConcluded: false };
  if (marker === null) {
    const hasData = probe.chats > 0 || probe.companies > 0 || probe.employees > 0;
    if (hasData) return { show: false, markConcluded: true };
  }
  return { show: true, step: firstUseResumeStep(probe) };
}

export function readFirstUseMarker(storage: Pick<Storage, 'getItem'>): FirstUseMarker {
  try {
    const value = storage.getItem(FIRST_USE_MARKER_KEY);
    return value === 'em-andamento' || value === 'concluido' ? value : null;
  } catch {
    return null;
  }
}

export function writeFirstUseMarker(
  storage: Pick<Storage, 'setItem'>,
  marker: Exclude<FirstUseMarker, null>
): void {
  try {
    storage.setItem(FIRST_USE_MARKER_KEY, marker);
  } catch {
    // Sem marcador o fluxo ainda retoma pelos dados reais; quem já
    // conversou continua fora dele pela regra de dados existentes.
  }
}

export const FIRST_USE_STEPS: { id: FirstUseStep; label: string }[] = [
  { id: 'chave', label: 'Chave da NVIDIA' },
  { id: 'organizacao', label: 'Sua organização' },
  { id: 'funcionario', label: 'Primeiro funcionário' },
  { id: 'modelo', label: 'Modelo do funcionário' },
  { id: 'pronto', label: 'Conversar' }
];

export function firstUseStepIndex(step: FirstUseStep): number {
  return FIRST_USE_STEPS.findIndex((item) => item.id === step);
}

/** Resumo honesto da etapa final: o que ficou pronto e o que falta. */
export function firstUseSummary(probe: {
  hasKey: boolean;
  companyName: string | null;
  employeeName: string | null;
  modelApproved: boolean;
}): string[] {
  const lines: string[] = [];
  lines.push(
    probe.hasKey
      ? 'Chave da NVIDIA salva. A Tina já consegue conversar.'
      : 'Sem chave da NVIDIA por enquanto. Você salva depois em Ajustes, em Chave NVIDIA e modelos, e aí a Tina conversa.'
  );
  lines.push(
    probe.companyName
      ? `Organização ${probe.companyName} está pronta.`
      : 'Nenhuma organização criada por enquanto. Você cria depois na tela Organizações.'
  );
  if (probe.employeeName) {
    lines.push(
      probe.modelApproved
        ? `${probe.employeeName} está na equipe com modelo aprovado.`
        : `${probe.employeeName} está na equipe. O modelo dele você aprova depois na tela Pessoal.`
    );
  } else if (probe.companyName) {
    lines.push('Nenhum funcionário criado por enquanto. Você cria depois na tela Pessoal.');
  }
  return lines;
}
