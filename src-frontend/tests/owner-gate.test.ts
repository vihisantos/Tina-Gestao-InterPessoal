import { describe, expect, it } from 'vitest';
import {
  attemptsRemainingNotice,
  emptyOwnerStatus,
  formatCountdown,
  gateStatusView,
  parseOwnerAuthError,
  passwordCharacterCount,
  passwordReady,
  passwordRequirements,
  passwordStrength,
  recoveryGroupMatches,
  recoveryKitFileText,
  resolveGateModeSync,
  secondsUntil
} from '../src/lib/owner-gate';

describe('tela de portão: sincronização com o status (primeiro acesso)', () => {
  it('status chegando sem conta leva do login inicial ao cadastro', () => {
    // Montagem real: status null (modo nasce login), depois configured=false.
    expect(resolveGateModeSync('login', null)).toBeNull();
    expect(resolveGateModeSync('login', false)).toBe('setup');
    expect(resolveGateModeSync('setup', false)).toBeNull();
  });

  it('status chegando com conta mantém o login e sai de cadastro ocioso', () => {
    expect(resolveGateModeSync('login', true)).toBeNull();
    expect(resolveGateModeSync('setup', true)).toBe('login');
  });

  it('não atropela fluxo já iniciado nem operação em curso', () => {
    for (const mode of ['forgot', 'recover', 'reset', 'kit', 'reset-done'] as const) {
      expect(resolveGateModeSync(mode, false)).toBeNull();
      expect(resolveGateModeSync(mode, true)).toBeNull();
    }
    // Conta recém-criada aparece configurada ainda na etapa do kit.
    expect(resolveGateModeSync('setup', true, { setupInProgress: true })).toBeNull();
    expect(resolveGateModeSync('login', false, { busy: true })).toBeNull();
    expect(resolveGateModeSync('login', false, { preview: true })).toBeNull();
  });
});

describe('tela de portão: status e tentativas restantes', () => {
  it('falha ao ler o status vira erro com tentar de novo, não abertura eterna', () => {
    expect(gateStatusView(null, null)).toBe('loading');
    expect(gateStatusView(null, '')).toBe('loading');
    expect(gateStatusView(null, 'banco indisponível')).toBe('status-error');
    expect(gateStatusView(emptyOwnerStatus(), 'banco indisponível')).toBe('ready');
  });

  it('aviso de tentativas usa o restante do backend sem presumir teto de 5', () => {
    // Limite configurado maior que 5: o aviso aparece já nas primeiras falhas.
    expect(attemptsRemainingNotice(9)).toBe(
      'Você ainda tem 9 tentativas antes de uma pausa.'
    );
    expect(attemptsRemainingNotice(4)).toBe(
      'Você ainda tem 4 tentativas antes de uma pausa.'
    );
    expect(attemptsRemainingNotice(1)).toBe(
      'Você ainda tem 1 tentativa antes de uma pausa.'
    );
    // Zero é bloqueio (contagem regressiva à parte); null é "não informado".
    expect(attemptsRemainingNotice(0)).toBeNull();
    expect(attemptsRemainingNotice(null)).toBeNull();
  });
});

describe('tela de portão: senha nova', () => {
  it('exige 12+ caracteres e confirmação igual, resto é recomendação', () => {
    expect(passwordReady('curta', 'curta')).toBe(false);
    expect(passwordReady('uma frase longa e boa', 'outra frase longa')).toBe(false);
    expect(passwordReady('uma frase longa e boa', 'uma frase longa e boa')).toBe(true);
    const requirements = passwordRequirements('uma frase longa e boa', 'uma frase longa e boa');
    expect(requirements.filter((r) => r.required).every((r) => r.met)).toBe(true);
  });

  it('conta caracteres por code points, igual ao backend', () => {
    // Cada emoji fora do BMP ocupa 2 unidades UTF-16, mas é 1 caractere.
    const emojis = '😀'.repeat(11);
    expect(emojis.length).toBe(22);
    expect(passwordCharacterCount(emojis)).toBe(11);
    // 11 emoji não bastam (backend exige 12); 12 bastam.
    expect(passwordReady(emojis, emojis)).toBe(false);
    expect(passwordReady('😀'.repeat(12), '😀'.repeat(12))).toBe(true);
    // Teto de 256 caracteres também é por code points.
    expect(passwordReady('a'.repeat(256), 'a'.repeat(256))).toBe(true);
    expect(passwordReady('😀'.repeat(257), '😀'.repeat(257))).toBe(false);
    // 12 emoji contam 12 caracteres (não 24): só o ponto do tamanho mínimo.
    expect(passwordStrength('😀'.repeat(12)).score).toBe(1);
  });

  it('força cresce com tamanho e mistura', () => {
    expect(passwordStrength('curta').score).toBe(0);
    expect(passwordStrength('UmaSenhaForte-2026!').score).toBe(4);
    expect(passwordStrength('UmaSenhaForte-2026!').label).toBe('muito forte');
  });
});

describe('tela de portão: erro estruturado e bloqueio', () => {
  it('preserva código, tentativas e fim do bloqueio do IPC', () => {
    const error = parseOwnerAuthError({
      code: 'locked',
      message: 'Muitas tentativas seguidas.',
      attemptsRemaining: 0,
      lockedUntil: 1_800_000_000
    });
    expect(error.code).toBe('locked');
    expect(error.attemptsRemaining).toBe(0);
    expect(error.lockedUntil).toBe(1_800_000_000);
  });

  it('texto solto e objeto estranho viram mensagem humana', () => {
    expect(parseOwnerAuthError('falhou').message).toBe('falhou');
    expect(parseOwnerAuthError({ sql: 'select' }).message).not.toContain('select');
    expect(parseOwnerAuthError(undefined).code).toBe('internal');
  });

  it('contagem regressiva nunca é negativa e formata mm:ss', () => {
    expect(secondsUntil(null)).toBe(0);
    expect(secondsUntil(1000, 2_000_000)).toBe(0);
    expect(formatCountdown(754)).toBe('12:34');
    expect(formatCountdown(32)).toBe('32s');
    expect(formatCountdown(0)).toBe('0s');
  });
});

describe('kit de recuperação na interface', () => {
  const key = 'K7QX-3M9P-T2WD-8H4N-Z6RB-5FJC-9K2M-Q8XD';

  it('verificação de trecho aceita caixa baixa e espaços', () => {
    expect(recoveryGroupMatches(key, 2, 't2wd')).toBe(true);
    expect(recoveryGroupMatches(key, 2, ' T2WD ')).toBe(true);
    expect(recoveryGroupMatches(key, 2, 'K7QX')).toBe(false);
    expect(recoveryGroupMatches(key, 99, 'K7QX')).toBe(false);
  });

  it('arquivo baixável traz a chave e o aviso de guarda', () => {
    const text = recoveryKitFileText(key, 'Vitor');
    expect(text).toContain(key);
    expect(text).toContain('Vitor');
    expect(text).toContain('Nunca compartilhe');
  });
});
