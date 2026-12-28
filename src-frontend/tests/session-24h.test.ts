import { describe, expect, it, vi } from 'vitest';
import {
  groupPrettyName,
  operationalStateLabel,
  pendingSendSurvives,
  planNewChat,
  planSessionSync,
  timeUntilArchive
} from '../src/lib/session-24h';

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

describe('nova conversa com sessão ativa', () => {
  it('com sessão ativa pede confirmação de arquivar, sem apagar nada', () => {
    expect(planNewChat({ activeId: 'sessao-atual' })).toBe('confirm-archive');
  });

  it('sem sessão ativa limpa direto para os cumprimentos', () => {
    expect(planNewChat({ activeId: null })).toBe('clean');
  });
});

describe('fronteira das 24h sincroniza a tela', () => {
  it('sessão vence durante a geração e a proativa nasce: adota a nova', () => {
    expect(
      planSessionSync({
        selectedId: 'vencida',
        readingArchivedId: null,
        activeId: 'proativa',
        pending: null
      })
    ).toEqual({ kind: 'adopt', activeId: 'proativa', clearPendingSend: false });
  });

  it('pendência da sessão arquivada é descartada para não travar o retry', () => {
    expect(
      planSessionSync({
        selectedId: 'vencida',
        readingArchivedId: null,
        activeId: 'proativa',
        pending: { sessionId: 'vencida', creating: false }
      })
    ).toEqual({ kind: 'adopt', activeId: 'proativa', clearPendingSend: true });
  });

  it('sem pendência real nenhuma sessão nasce e a tela volta aos cumprimentos', () => {
    expect(
      planSessionSync({
        selectedId: 'vencida',
        readingArchivedId: null,
        activeId: null,
        pending: { sessionId: 'vencida', creating: false }
      })
    ).toEqual({ kind: 'clear', clearPendingSend: true });
  });

  it('lendo arquivada, a leitura fica e a ativa por trás acompanha o backend', () => {
    expect(
      planSessionSync({
        selectedId: 'vencida',
        readingArchivedId: 'arquivada-lida',
        activeId: 'proativa',
        pending: { sessionId: 'vencida', creating: false }
      })
    ).toEqual({ kind: 'keep-reading', activeId: 'proativa', clearPendingSend: true });
  });

  it('mesma sessão ativa não troca nada', () => {
    expect(
      planSessionSync({
        selectedId: 'atual',
        readingArchivedId: null,
        activeId: 'atual',
        pending: { sessionId: 'atual', creating: false }
      })
    ).toEqual({ kind: 'keep', clearPendingSend: false });
  });

  it('cumprimentos sem sessão ativa continuam nos cumprimentos', () => {
    expect(
      planSessionSync({
        selectedId: '',
        readingArchivedId: null,
        activeId: null,
        pending: null
      })
    ).toEqual({ kind: 'keep', clearPendingSend: false });
  });

  it('proativa nasce com a tela nos cumprimentos: adota a nova', () => {
    expect(
      planSessionSync({
        selectedId: '',
        readingArchivedId: null,
        activeId: 'proativa',
        pending: null
      })
    ).toEqual({ kind: 'adopt', activeId: 'proativa', clearPendingSend: false });
  });

  it('envio ainda criando a sessão sobrevive, a criação é idempotente', () => {
    expect(pendingSendSurvives({ sessionId: 'nova', creating: true }, null)).toBe(true);
    expect(pendingSendSurvives({ sessionId: 'nova', creating: true }, 'proativa')).toBe(true);
    expect(pendingSendSurvives({ sessionId: 'vencida', creating: false }, 'proativa')).toBe(false);
    expect(pendingSendSurvives(null, 'proativa')).toBe(false);
  });
});

describe('rótulo de estado honesto do setor e da empresa', () => {
  it('só afirma trabalhando com estado operacional real', () => {
    expect(operationalStateLabel(['working', 'available'])).toBe('1 trabalhando');
    expect(operationalStateLabel(['working', 'working'])).toBe('2 trabalhando');
  });

  it('setor só com suspensos não vira disponível', () => {
    expect(operationalStateLabel(['suspended', 'suspended'])).toBe('todos suspensos');
    expect(operationalStateLabel(['suspended', 'available'])).toBe('disponível');
  });

  it('aguardando aprovação aparece, e sem dado o rótulo é neutro', () => {
    expect(operationalStateLabel(['awaiting_approval', 'available'])).toBe(
      'aguardando aprovação'
    );
    expect(operationalStateLabel([undefined, undefined])).toBe('2 pessoas no setor');
    expect(operationalStateLabel([])).toBe('sem funcionários ainda');
  });
});
