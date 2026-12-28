import { describe, expect, it, vi } from 'vitest';
import { groupPrettyName, timeUntilArchive } from '../src/lib/session-24h';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

describe('nome bonitinho do grupo derivado do setor real', () => {
  it('deriva do nome real sem trocar o setor', () => {
    expect(groupPrettyName('Atendimento')).toBe('Atendimento que encanta');
    expect(groupPrettyName('Produto')).toBe('Produto em movimento');
    expect(groupPrettyName('Operação')).toBe('Operação em ordem');
    expect(groupPrettyName('Clínica')).toBe('Clínica em conferência');
  });

  it('setor sem palavra conhecida mantém o nome real', () => {
    expect(groupPrettyName('Expedição')).toBe('Expedição em movimento');
    expect(groupPrettyName('  ')).toBe('Grupo do setor');
  });
});

describe('tempo até arquivar a sessão de 24h', () => {
  const now = new Date('2026-12-27T12:00:00Z');

  it('mostra horas e minutos restantes', () => {
    expect(timeUntilArchive('2026-12-28 11:12:00', now)).toBe('arquiva em 23h12');
    expect(timeUntilArchive('2026-12-27 12:45:00', now)).toBe('arquiva em 45 min');
  });

  it('vencida não promete tempo', () => {
    expect(timeUntilArchive('2026-12-27 11:59:00', now)).toBe('arquivando agora');
  });
});
