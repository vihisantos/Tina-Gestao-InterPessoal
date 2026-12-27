// Tipos e regras puras da tela de portão (entrada, primeiro acesso,
// recuperação e ajustes). Sem segredo aqui: a chave de recuperação só
// atravessa a interface uma única vez, vinda do backend.

export type OwnerStatus = {
  configured: boolean;
  unlocked: boolean;
  displayName: string | null;
  lockedUntil: number | null;
  attemptsRemaining: number | null;
  recoveryConfigured: boolean;
  recoveryLockedUntil: number | null;
  recoveryAttemptsRemaining: number | null;
};

export type OwnerAuthError = {
  code: string;
  message: string;
  attemptsRemaining: number | null;
  lockedUntil: number | null;
};

export type GateMode = 'login' | 'setup' | 'forgot' | 'recover' | 'reset' | 'kit' | 'reset-done';

/**
 * Modo para o qual o portão deve sincronizar quando o status chega ou muda,
 * ou `null` para manter o modo atual.
 *
 * O status chega de forma assíncrona (monta `null`, depois o real), então o
 * modo inicial pode nascer errado: sem conta tem que cair no cadastro
 * (`setup`), com conta no login. Fluxos já iniciados pela pessoa nunca são
 * atropelados: esqueci/recuperar/reset/kit/reset concluído ficam onde estão,
 * assim como um cadastro em andamento (etapa da senha ou do kit, quando a
 * conta recém-criada já aparece como configurada no status) e qualquer
 * operação em curso (`busy`). Preview de screenshot também não sincroniza.
 */
export function resolveGateModeSync(
  currentMode: GateMode,
  configured: boolean | null,
  options: { preview?: boolean; busy?: boolean; setupInProgress?: boolean } = {}
): GateMode | null {
  if (configured === null || options.preview || options.busy) return null;
  if (currentMode !== 'login' && currentMode !== 'setup') return null;
  if (currentMode === 'setup' && options.setupInProgress) return null;
  const target: GateMode = configured ? 'login' : 'setup';
  return target === currentMode ? null : target;
}

/**
 * O que o portão mostra enquanto não tem o status da conta: `loading`
 * enquanto a primeira leitura está em curso e `status-error` quando ela
 * falhou (há aviso de erro para mostrar, com tentar de novo). Sem isso,
 * uma falha ao ler o status virava "Acordando a Tina…" para sempre.
 */
export function gateStatusView(
  status: OwnerStatus | null,
  entryNotice: string | null | undefined
): 'loading' | 'status-error' | 'ready' {
  if (status !== null) return 'ready';
  return entryNotice?.trim() ? 'status-error' : 'loading';
}

/**
 * Aviso de tentativas restantes a partir do `attemptsRemaining` que o
 * backend devolve no erro, sem presumir qual é o limite configurado:
 * mostra sempre que ainda resta tentativa, seja o teto 3, 5 ou outro.
 * `null` (backend não informou) e zero (bloqueio, tratado à parte) não
 * geram aviso.
 */
export function attemptsRemainingNotice(attemptsRemaining: number | null): string | null {
  if (attemptsRemaining === null || attemptsRemaining <= 0) return null;
  const noun = attemptsRemaining === 1 ? 'tentativa' : 'tentativas';
  return `Você ainda tem ${attemptsRemaining} ${noun} antes de uma pausa.`;
}

/** Status vazio para estados de erro de verificação de sessão. */
export function emptyOwnerStatus(configured = true): OwnerStatus {
  return {
    configured,
    unlocked: false,
    displayName: null,
    lockedUntil: null,
    attemptsRemaining: null,
    recoveryConfigured: false,
    recoveryLockedUntil: null,
    recoveryAttemptsRemaining: null
  };
}

/** Normaliza o erro do IPC (objeto estruturado ou texto) para exibição. */
export function parseOwnerAuthError(cause: unknown): OwnerAuthError {
  if (cause && typeof cause === 'object') {
    const record = cause as Record<string, unknown>;
    if (typeof record.message === 'string' && record.message) {
      return {
        code: typeof record.code === 'string' ? record.code : 'internal',
        message: record.message,
        attemptsRemaining:
          typeof record.attemptsRemaining === 'number' ? record.attemptsRemaining : null,
        lockedUntil: typeof record.lockedUntil === 'number' ? record.lockedUntil : null
      };
    }
  }
  const text = typeof cause === 'string' && cause ? cause : '';
  return {
    code: 'internal',
    message: text || 'Algo não deu certo por aqui. Tente novamente em instantes.',
    attemptsRemaining: null,
    lockedUntil: null
  };
}

export type PasswordRequirement = {
  label: string;
  met: boolean;
  /** Requisito obrigatório para concluir (os demais são recomendação). */
  required: boolean;
};

/**
 * Caracteres da senha contados por code points, igual ao `chars()` do
 * backend. `password.length` conta unidades UTF-16 e infla a conta de
 * senhas com emoji e outros caracteres fora do BMP.
 */
export function passwordCharacterCount(password: string): number {
  return [...password].length;
}

/** Requisitos vivos da senha nova. O backend exige 12 a 256 caracteres. */
export function passwordRequirements(password: string, confirmation: string): PasswordRequirement[] {
  const count = passwordCharacterCount(password);
  return [
    {
      label: 'Entre 12 e 256 caracteres',
      met: count >= 12 && count <= 256,
      required: true
    },
    {
      label: 'Confirmação igual à senha',
      met: count > 0 && password === confirmation,
      required: true
    },
    {
      label: 'Mistura de letras e números',
      met: /[a-zA-ZÀ-ÿ]/.test(password) && /\d/.test(password),
      required: false
    },
    {
      label: 'Um símbolo ou frase longa (16+ caracteres)',
      met: /[^a-zA-ZÀ-ÿ0-9\s]/.test(password) || count >= 16,
      required: false
    }
  ];
}

export function passwordReady(password: string, confirmation: string): boolean {
  return passwordRequirements(password, confirmation)
    .filter((requirement) => requirement.required)
    .every((requirement) => requirement.met);
}

export type PasswordStrength = { score: number; label: string };

/** Força indicativa (0 a 4), só orientação visual. */
export function passwordStrength(password: string): PasswordStrength {
  const count = passwordCharacterCount(password);
  let score = 0;
  if (count >= 12) score += 1;
  if (count >= 16) score += 1;
  if (/[a-zÀ-ÿ]/.test(password) && /[A-ZÀ-Þ]/.test(password)) score += 1;
  if (/\d/.test(password) && /[^a-zA-ZÀ-ÿ0-9\s]/.test(password)) score += 1;
  const labels = ['muito fraca', 'fraca', 'boa', 'forte', 'muito forte'];
  return { score, label: labels[score] };
}

/** Segundos restantes até `lockedUntil` (epoch), nunca negativo. */
export function secondsUntil(lockedUntil: number | null, nowMs = Date.now()): number {
  if (!lockedUntil) return 0;
  return Math.max(0, Math.ceil(lockedUntil - nowMs / 1000));
}

/** Contagem regressiva legível: `14:32` ou `32s`. */
export function formatCountdown(totalSeconds: number): string {
  const seconds = Math.max(0, Math.floor(totalSeconds));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return `${minutes}:${String(rest).padStart(2, '0')}`;
}

/** Grupos da chave de recuperação (`XXXX-XXXX-...`). */
export function recoveryKeyGroups(recoveryKey: string): string[] {
  return recoveryKey.split('-').filter(Boolean);
}

/**
 * Confere o trecho pedido na verificação do kit (um grupo da chave),
 * aceitando caixa baixa e espaços.
 */
export function recoveryGroupMatches(recoveryKey: string, groupIndex: number, typed: string): boolean {
  const group = recoveryKeyGroups(recoveryKey)[groupIndex];
  if (!group) return false;
  return typed.trim().toUpperCase().replace(/[\s-]/g, '') === group.toUpperCase();
}

/** Texto do arquivo baixável do kit de recuperação. */
export function recoveryKitFileText(recoveryKey: string, displayName: string | null): string {
  const who = displayName?.trim() ? ` de ${displayName.trim()}` : '';
  return [
    `Chave de recuperação da Tina${who}`,
    '',
    recoveryKey,
    '',
    'Guarde este arquivo em lugar seguro, fora do computador onde a Tina roda.',
    'Com esta chave você define uma senha nova em "Esqueci minha senha" se',
    'esquecer a senha. Depois de usar, a Tina gera uma chave nova e esta',
    'deixa de valer. Nunca compartilhe esta chave com ninguém.'
  ].join('\n');
}
