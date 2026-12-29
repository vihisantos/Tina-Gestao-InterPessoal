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
  infoFailed?: boolean;
  infoRetrying?: boolean;
  readyEvent?: boolean;
  onRetryInfo?: () => void;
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
      infoFailed: overrides.infoFailed ?? false,
      infoRetrying: overrides.infoRetrying ?? false,
      onRetryInfo: overrides.onRetryInfo,
      readyEvent: overrides.readyEvent ?? true,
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

  it('falha de leitura do estado diz não leu, sem verificando eterno, e tenta de novo', async () => {
    const onRetryInfo = vi.fn();
    const view = renderDiagnostico(null, {
      info: null,
      infoFailed: true,
      readyEvent: false,
      onRetryInfo
    });
    expect(view.getByText('não leu')).toBeTruthy();
    expect(view.getByRole('alert').textContent).toContain(
      'Não consegui localizar seus dados neste computador.'
    );
    expect(view.queryByText('verificando')).toBeNull();
    expect(
      view.queryByText('Ainda lendo onde seus dados ficam neste computador.')
    ).toBeNull();
    // Sem o evento de abertura e com a leitura falhando, o cartão do
    // app também não fica preso em "abrindo".
    expect(view.getByText('atenção')).toBeTruthy();
    expect(view.queryByText('abrindo')).toBeNull();
    view.getByRole('button', { name: 'Tentar ler de novo' }).click();
    expect(onRetryInfo).toHaveBeenCalledTimes(1);
  });

  it('relendo depois da falha, mostra lendo de novo e trava o botão', () => {
    const onRetryInfo = vi.fn();
    const view = renderDiagnostico(null, {
      info: null,
      infoFailed: true,
      infoRetrying: true,
      readyEvent: false,
      onRetryInfo
    });
    // Os dois cartões dizem que a nova leitura está em andamento, sem
    // manter o "não leu"/"atenção" da falha anterior.
    expect(view.getAllByText('lendo de novo')).toHaveLength(2);
    expect(view.queryByText('não leu')).toBeNull();
    expect(view.queryByText('atenção')).toBeNull();
    expect(view.getByRole('status').textContent).toContain(
      'Lendo de novo onde seus dados ficam…'
    );
    expect(view.queryByRole('alert')).toBeNull();
    // Botão desabilitado durante a nova leitura; clique repetido não
    // chama a leitura de novo.
    const botao = view.getByRole('button', { name: 'Lendo de novo…' });
    expect((botao as HTMLButtonElement).disabled).toBe(true);
    botao.click();
    botao.click();
    expect(onRetryInfo).not.toHaveBeenCalled();
  });

  it('estado lido encerra o abrindo mesmo sem o evento de abertura', () => {
    const view = renderDiagnostico(null, { readyEvent: false });
    expect(view.getByText('aberto')).toBeTruthy();
    expect(view.queryByText('abrindo')).toBeNull();
    expect(view.getByText('A tela já abriu por completo.')).toBeTruthy();
  });

  it('caminho do banco quebra nas pastas sem partir o nome do arquivo', () => {
    const view = renderDiagnostico(null);
    const path = view.container.querySelector('.path');
    expect(path?.textContent).toBe(
      'C:\\Users\\Vitor\\AppData\\Roaming\\tina\\tina.db'
    );
    // Uma oportunidade de quebra após cada separador de pasta, e o
    // nome do arquivo inteiro como último trecho.
    expect(path?.querySelectorAll('wbr')).toHaveLength(6);
    const trechos = [...(path?.childNodes ?? [])]
      .filter((node) => node.nodeType === 3)
      .map((node) => node.textContent?.trim())
      .filter(Boolean);
    expect(trechos.at(-1)).toBe('tina.db');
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
