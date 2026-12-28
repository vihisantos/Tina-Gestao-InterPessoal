import { render } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import SettingsModal from '../src/lib/components/SettingsModal.svelte';
import { emptyOwnerStatus } from '../src/lib/owner-gate';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

function renderDiagnostico(pingResult: string | null) {
  return render(SettingsModal, {
    props: {
      open: true,
      onClose: vi.fn(),
      ownerStatus: { ...emptyOwnerStatus(true), unlocked: true, displayName: 'Vitor' },
      refreshStatus: vi.fn(async () => {}),
      onLock: vi.fn(async () => {}),
      info: {
        version: '0.1.0',
        databasePath: 'C:\\Users\\Vitor\\AppData\\Roaming\\tina\\tina.db',
        databaseReady: true,
        message: 'Tina inicializada localmente'
      },
      readyEvent: true,
      pingResult,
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
});
