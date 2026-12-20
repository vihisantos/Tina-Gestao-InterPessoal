import { fireEvent, render } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import PendingSummary from '../src/lib/components/PendingSummary.svelte';
import {
  EMPTY_PENDING_SUMMARY,
  chatPendingSummary,
  pendingBadgeLabel,
  pendingHeadline,
  pendingItems,
  type ChatPendingSummary
} from '../src/lib/chat/pending';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(undefined);
});

function summary(overrides: Partial<ChatPendingSummary>): ChatPendingSummary {
  const merged = { ...EMPTY_PENDING_SUMMARY, ...overrides };
  if (overrides.total === undefined) {
    merged.total =
      merged.executionReviewsPending +
      merged.employeesAwaitingApproval +
      merged.employeesSuspended +
      merged.chatProposalsPending +
      merged.chatPlansAwaitingAuthorization +
      merged.performanceDraftsPending +
      merged.memoryCandidatesPending;
  }
  return merged;
}

describe('chat pending summary helpers', () => {
  it('estado vazio é honesto e sem itens inventados', () => {
    expect(pendingItems(EMPTY_PENDING_SUMMARY)).toEqual([]);
    expect(pendingHeadline(EMPTY_PENDING_SUMMARY)).toBe(
      'Nenhuma pendência aguardando você agora.'
    );
    expect(pendingBadgeLabel(EMPTY_PENDING_SUMMARY)).toBe('em dia');
  });

  it('lista só filas com pendências reais, com pluralização e destino', () => {
    const items = pendingItems(
      summary({
        executionReviewsPending: 2,
        employeesSuspended: 1,
        chatProposalsPending: 3,
        performanceDraftsPending: 1
      })
    );
    expect(items.map((item) => item.key)).toEqual([
      'executionReviewsPending',
      'employeesSuspended',
      'chatProposalsPending',
      'performanceDraftsPending'
    ]);
    expect(items[0].text).toBe('2 resultados aguardando sua revisão');
    expect(items[0].href).toBe('/admin/supervision');
    expect(items[1].text).toBe('1 funcionário suspenso aguardando decisão');
    expect(items[2].text).toBe('3 propostas do chat aguardando sua decisão');
    // Proposta do chat se decide na conversa, sem link para outra tela.
    expect(items[2].href).toBeNull();
    expect(items[2].actionLabel).toContain('conversa');
    expect(items[3].href).toBe('/admin/performance');
  });

  it('frase principal singulariza uma pendência e pluraliza várias', () => {
    expect(pendingHeadline(summary({ memoryCandidatesPending: 1 }))).toBe(
      'Você tem 1 pendência aguardando sua decisão.'
    );
    expect(pendingHeadline(summary({ memoryCandidatesPending: 4 }))).toBe(
      'Você tem 4 pendências aguardando sua decisão.'
    );
    expect(pendingBadgeLabel(summary({ chatPlansAwaitingAuthorization: 1 }))).toBe(
      '1 aguardando'
    );
    expect(pendingBadgeLabel(summary({ chatPlansAwaitingAuthorization: 2 }))).toBe(
      '2 aguardando'
    );
  });

  it('busca o resumo pelo command do backend', async () => {
    const expected = summary({ executionReviewsPending: 1 });
    invokeMock.mockResolvedValue(expected);
    await expect(chatPendingSummary()).resolves.toEqual(expected);
    expect(invokeMock).toHaveBeenCalledWith('chat_pending_summary');
  });
});

describe('PendingSummary', () => {
  it('mostra o estado vazio sem inventar atividades', () => {
    const view = render(PendingSummary, {
      props: { summary: EMPTY_PENDING_SUMMARY }
    });
    expect(view.getByText('Nenhuma pendência aguardando você agora.')).toBeTruthy();
    expect(view.getByText('em dia')).toBeTruthy();
    expect(view.queryByRole('link')).toBeNull();
    expect(view.container.querySelectorAll('li')).toHaveLength(0);
  });

  it('mostra filas reais com contagem, link e orientação do chat', () => {
    const view = render(PendingSummary, {
      props: {
        summary: summary({
          executionReviewsPending: 2,
          chatPlansAwaitingAuthorization: 1
        })
      }
    });
    expect(view.getByText('Você tem 3 pendências aguardando sua decisão.')).toBeTruthy();
    expect(view.getByText('3 aguardando')).toBeTruthy();
    expect(view.getByText('2 resultados aguardando sua revisão')).toBeTruthy();
    const link = view.getByRole('link', { name: 'Revisar na supervisão' });
    expect(link.getAttribute('href')).toBe('/admin/supervision');
    expect(view.getByText('1 plano aguardando sua autorização')).toBeTruthy();
    expect(view.getByText('Decida no cartão do plano na conversa')).toBeTruthy();
    // Nenhum conteúdo retido é exibido: só contagens e rótulos.
    expect(view.container.textContent).not.toContain('conteúdo retido');
  });

  it('mostra carregamento e erro com nova tentativa', async () => {
    const onRetry = vi.fn();
    const loading = render(PendingSummary, { props: { loading: true } });
    expect(loading.getByRole('status').textContent).toContain('Verificando suas pendências');
    loading.unmount();

    const view = render(PendingSummary, {
      props: { error: 'sessão bloqueada', onRetry }
    });
    expect(view.getByRole('alert').textContent).toContain('sessão bloqueada');
    await fireEvent.click(view.getByRole('button', { name: 'Tentar novamente' }));
    expect(onRetry).toHaveBeenCalledOnce();
  });

  it('mantém o resumo visível quando a atualização falha', () => {
    const view = render(PendingSummary, {
      props: {
        summary: summary({ employeesAwaitingApproval: 1 }),
        error: 'falha temporária',
        onRetry: vi.fn()
      }
    });
    expect(view.getByText('1 funcionário aguardando sua aprovação')).toBeTruthy();
    expect(view.getByRole('alert').textContent).toContain('falha temporária');
  });
});
