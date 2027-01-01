// Affordance de rolagem do primeiro uso: a etapa rola por dentro e as
// ações ficam fixas no rodapé do cartão. Quando ainda há conteúdo
// abaixo da dobra interna, a tela mostra um gradiente com o aviso
// "Role para ver o restante" logo acima da barra de ações; ao chegar
// ao fim (ou quando tudo cabe), o aviso some.

export interface ScrollMetrics {
  scrollTop: number;
  clientHeight: number;
  scrollHeight: number;
}

/** Margem em pixels para não piscar o aviso por arredondamento. */
export const FIRST_USE_SCROLL_THRESHOLD_PX = 8;

export function hasMoreBelow(
  metrics: ScrollMetrics,
  thresholdPx: number = FIRST_USE_SCROLL_THRESHOLD_PX
): boolean {
  const remaining = metrics.scrollHeight - metrics.scrollTop - metrics.clientHeight;
  return remaining > thresholdPx;
}
