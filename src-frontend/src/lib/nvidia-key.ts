// Regras puras da seção da chave NVIDIA em Ajustes. O valor da chave
// nunca é guardado aqui: só validação de formato e textos de estado.

export type NvidiaKeyStatus = 'loading' | 'configured' | 'missing' | 'unknown';

/** Remove espaços das pontas (cola comum) sem aceitar espaço no meio. */
export function normalizeNvidiaKey(raw: string): string {
  return raw.trim();
}

export function nvidiaKeyProblem(raw: string): string | null {
  const key = normalizeNvidiaKey(raw);
  if (!key) return 'Cole a chave da NVIDIA para salvar.';
  if (key.length > 4096) return 'Essa chave é longa demais. Confira se colou só a chave.';
  if (/\s/.test(key)) {
    return 'A chave não pode ter espaços no meio. Confira se colou só a chave, sem texto junto.';
  }
  return null;
}

export function nvidiaKeyStatusLabel(status: NvidiaKeyStatus): string {
  switch (status) {
    case 'configured':
      return 'Configurada';
    case 'missing':
      return 'Não configurada';
    case 'loading':
      return 'Verificando…';
    default:
      return 'Não deu para verificar';
  }
}

export function nvidiaKeyStatusDetail(status: NvidiaKeyStatus): string {
  switch (status) {
    case 'configured':
      return 'Já existe uma chave salva no cofre do Windows. Por segurança, ela nunca aparece aqui. Para trocar, cole a chave nova e salve.';
    case 'missing':
      return 'Ainda não há chave salva. Cole a sua chave da NVIDIA abaixo para a Tina conseguir conversar.';
    case 'loading':
      return 'Conferindo o cofre do Windows…';
    default:
      return 'Não consegui conferir o cofre do Windows agora. Você ainda pode tentar salvar, testar ou remover.';
  }
}

export function nvidiaConnectionNotice(modelCount: number): string {
  if (modelCount === 1) return 'Conexão funcionando. A NVIDIA respondeu e liberou 1 modelo.';
  return `Conexão funcionando. A NVIDIA respondeu e liberou ${modelCount} modelos.`;
}

/** Erro do IPC vira texto simples, sem vazar detalhe interno. */
export function nvidiaKeyErrorMessage(cause: unknown): string {
  const text = typeof cause === 'string' ? cause : '';
  if (/configure a chave/i.test(text)) {
    return 'Ainda não há chave salva. Cole a chave e salve antes de testar.';
  }
  if (/401|403|unauthor|forbidden|invalid.*key|chave.*inválid/i.test(text)) {
    return 'A NVIDIA recusou essa chave. Confira se ela está certa e ativa na sua conta NVIDIA.';
  }
  if (/conex|network|timeout|indisponível|requer windows/i.test(text)) {
    return 'Não consegui falar com a NVIDIA agora. Confira a internet e tente de novo.';
  }
  return text || 'Não deu certo agora. Tente de novo.';
}
