import { render } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import SettingsModal from '../src/lib/components/SettingsModal.svelte';
import { emptyOwnerStatus } from '../src/lib/owner-gate';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

type DiagnosticoOverrides = {
  info?: {
    version: string;
    databasePath: string;
    databaseReady: boolean;
    message: string;
  } | null;
  pingFailed?: boolean;
};

function renderDiagnostico(pingResult: string | null, overrides: DiagnosticoOverrides = {}) {
  return render(SettingsModal, {
    props: {
      open: true,
      onClose: vi.fn(),
      ownerStatus: { ...emptyOwnerStatus(true), unlocked: true, displayName: 'Vitor' },
      refreshStatus: vi.fn(async () => {}),
      onLock: vi.fn(async () => {}),
      info:
        overrides.info === undefined
          ? {
              version: '0.1.0',
              databasePath: 'C:\\Users\\Vitor\\AppData\\Roaming\\tina\\tina.db',
              databaseReady: true,
              message: 'Tina inicializada localmente'
            }
          : overrides.info,
      readyEvent: true,
      pingResult,
      pingFailed: overrides.pingFailed ?? false,
      onCheckBridge: vi.fn(),
      onNavigate: vi.fn(),
      initialSection: 'diagnostico' as const
    }
  });
}

describe('Diagnóstico em Ajustes sem jargão', () => {
  it('mostra comunicação interna em linguagem simples, sem termos internos', () => {
    const view = renderDiagnostico('pong');
    expect(view.getByText('Comunicação interna')).toBeTruthy();
    expect(view.getByText('A tela e o restante do app estão se falando.')).toBeTruthy();
    expect(view.getByText('O app neste computador')).toBeTruthy();
    expect(view.getByText('A tela já abriu por completo.')).toBeTruthy();
    expect(
      view.getByText('Seus dados ficam neste computador, sem serviço externo.')
    ).toBeTruthy();
    expect(view.getByRole('button', { name: 'Verificar comunicação' })).toBeTruthy();
    const text = view.container.textContent ?? '';
    for (const jargao of ['Ponte', 'Tauri', 'SQLite', 'invoke', 'tina://ready', 'local-first', 'pong']) {
      expect(text).not.toContain(jargao);
    }
  });

  it('sem teste feito, diz isso sem inventar resultado', () => {
    const view = renderDiagnostico(null);
    expect(view.getByText('Nenhum teste feito ainda.')).toBeTruthy();
    expect(view.getByText('testar')).toBeTruthy();
  });

  it('banco ainda lendo diz verificando, banco conhecido não pronto diz não pronto', () => {
    const lendo = renderDiagnostico(null, { info: null });
    expect(lendo.getByText('verificando')).toBeTruthy();
    expect(
      lendo.getByText('Ainda lendo onde seus dados ficam neste computador.')
    ).toBeTruthy();
    expect(lendo.queryByText('não pronto')).toBeNull();
    lendo.unmount();

    const naoPronto = renderDiagnostico(null, {
      info: {
        version: '0.1.0',
        databasePath: 'C:\\Users\\Vitor\\AppData\\Roaming\\tina\\tina.db',
        databaseReady: false,
        message: 'Tina inicializada localmente'
      }
    });
    expect(naoPronto.getByText('não pronto')).toBeTruthy();
    expect(naoPronto.getByText('O banco local ainda não está pronto para uso.')).toBeTruthy();
    expect(naoPronto.queryByText('verificando')).toBeNull();
    expect(naoPronto.queryByText('pronto')).toBeNull();
  });

  it('falha no teste aparece no cartão e não mantém funcionando antigo', () => {
    // Mesmo com um resultado antigo presente, a falha manda no cartão.
    const view = renderDiagnostico('pong', { pingFailed: true });
    expect(view.getByText('falhou')).toBeTruthy();
    expect(view.getByRole('alert').textContent).toContain(
      'O teste de comunicação falhou. Tente verificar de novo.'
    );
    expect(view.queryByText('funcionando')).toBeNull();
    expect(view.queryByText('A tela e o restante do app estão se falando.')).toBeNull();
    expect(view.queryByText('Nenhum teste feito ainda.')).toBeNull();
  });
});
