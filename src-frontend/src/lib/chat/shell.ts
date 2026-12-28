/**
 * Regras puras do shell do chat (redesign visual aprovado em
 * 27/12/2026): saudação pela hora do dia e sugestões rápidas da
 * tela inicial. As sugestões só preenchem e enviam pelo fluxo de
 * chat existente; nenhum backend novo é inventado aqui.
 */

/** Saudação conforme a hora local (0–23). */
export function greetingForHour(hour: number): string {
  if (hour >= 5 && hour < 12) return 'Bom dia';
  if (hour >= 12 && hour < 18) return 'Boa tarde';
  return 'Boa noite';
}

export type QuickSuggestion = {
  /** Rótulo curto do botão na tela inicial. */
  label: string;
  /** Texto enviado à Tina pelo fluxo de chat existente. */
  prompt: string;
};

/** Sugestões rápidas da tela inicial, na ordem de apresentação. */
export const QUICK_SUGGESTIONS: QuickSuggestion[] = [
  {
    label: 'Organizar minha semana',
    prompt: 'Me ajude a organizar minha semana: levante o que está aberto e monte uma ordem simples de prioridades.'
  },
  {
    label: 'Revisar pendências da equipe',
    prompt: 'Revise as pendências da equipe e me diga o que aguarda minha decisão.'
  },
  {
    label: 'Criar uma organização',
    prompt: 'Quero criar uma organização nova. Me guie pelo cadastro passo a passo.'
  },
  {
    label: 'Resumir a caixa de entrada',
    prompt: 'Resuma minha caixa de entrada e destaque o que precisa da minha atenção.'
  }
];
