import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import PendingSummary from '../src/lib/components/PendingSummary.svelte';
import AttentionInbox from '../src/lib/components/AttentionInbox.svelte';
import {
  EMPTY_PENDING_SUMMARY,
  chatPendingSummary,
  pendingBadgeLabel,
  pendingCountLabel,
  pendingHeadline,
  pendingItems,
  pendingTotal,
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
      merged.hiringRequestsPending +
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

  it('contador soma todas as filas, incluindo contratações do chat', () => {
    const full = summary({
      executionReviewsPending: 1,
      employeesAwaitingApproval: 2,
      employeesSuspended: 3,
      chatProposalsPending: 4,
      chatPlansAwaitingAuthorization: 5,
      performanceDraftsPending: 6,
      hiringRequestsPending: 7,
      memoryCandidatesPending: 8
    });
    expect(pendingTotal(full)).toBe(36);
    expect(pendingItems(full).reduce((sum, item) => sum + item.count, 0)).toBe(36);
    expect(pendingCountLabel(full)).toBe(
      '36 pendências aguardando sua decisão em todas as filas'
    );
    expect(pendingCountLabel(summary({ hiringRequestsPending: 1 }))).toBe(
      '1 pendência aguardando sua decisão em todas as filas'
    );
    // Campo total divergente não manda no número exibido: vale a soma
    // das filas que a Caixa lista.
    expect(pendingTotal({ ...full, total: 999 })).toBe(36);
    expect(pendingHeadline({ ...full, total: 0 })).toContain('36 pendências');
  });

  it('toda fila tem filtro na Caixa e contratação fica no filtro do chat', () => {
    const items = pendingItems(
      summary({
        executionReviewsPending: 1,
        employeesAwaitingApproval: 1,
        employeesSuspended: 1,
        chatProposalsPending: 1,
        chatPlansAwaitingAuthorization: 1,
        performanceDraftsPending: 1,
        hiringRequestsPending: 2,
        memoryCandidatesPending: 1
      })
    );
    expect(items).toHaveLength(8);
    for (const item of items) {
      expect(['supervision', 'chat', 'reviews', 'memory']).toContain(item.category);
    }
    const chat = items.filter((item) => item.category === 'chat');
    expect(chat.map((item) => item.key)).toContain('hiringRequestsPending');
    expect(chat.reduce((sum, item) => sum + item.count, 0)).toBe(4);
    // Nenhum item fica fora de todos os filtros: as categorias somam o total.
    const categorized = items.reduce((sum, item) => sum + item.count, 0);
    expect(categorized).toBe(9);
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

  it('ponto e tom do selo seguem a soma das filas, não o total solto', () => {
    // Total alto com filas vazias: nada aguardando, ponto apagado.
    const empty = render(PendingSummary, {
      props: { summary: { ...EMPTY_PENDING_SUMMARY, total: 999 } }
    });
    expect(empty.getByText('em dia').classList.contains('ok')).toBe(false);
    expect(empty.container.querySelector('.dot')?.classList.contains('active')).toBe(false);
    empty.unmount();

    // Total zero com fila real: ponto aceso e selo no tom ativo.
    const view = render(PendingSummary, {
      props: { summary: { ...EMPTY_PENDING_SUMMARY, total: 0, hiringRequestsPending: 2 } }
    });
    expect(view.getByText('2 aguardando').classList.contains('ok')).toBe(true);
    expect(view.container.querySelector('.dot')?.classList.contains('active')).toBe(true);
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

describe('AttentionInbox', () => {
  it('contratação proposta aparece no total e no filtro do chat, sem sumir', async () => {
    const view = render(AttentionInbox, {
      props: {
        summary: summary({ executionReviewsPending: 2, hiringRequestsPending: 1 })
      }
    });
    expect(view.getByText(/pendências aguardando você, somando todas as filas/)).toBeTruthy();
    expect(view.container.querySelector('.summary strong')?.textContent).toBe('3');
    expect(view.getByText('1 contratação proposta aguardando sua decisão')).toBeTruthy();
    expect(
      view.getByText(/incluindo propostas, planos e contratações que você decide no chat/)
    ).toBeTruthy();

    const select = view.getByLabelText(/Filtrar fila/) as HTMLSelectElement;
    await fireEvent.change(select, { target: { value: 'chat' } });
    await waitFor(() =>
      expect(view.getByText('1 contratação proposta aguardando sua decisão')).toBeTruthy()
    );
    expect(view.getByText(/1 item nesta visão, de 3 no total/)).toBeTruthy();
    expect(view.queryByText(/resultados aguardando sua revisão/)).toBeNull();
  });

  it('consome a fonte única sem buscar o resumo por conta própria', async () => {
    const onRefresh = vi.fn();
    const shared = summary({ executionReviewsPending: 2, hiringRequestsPending: 1 });
    const view = render(AttentionInbox, {
      props: { summary: shared, onRefresh }
    });
    // Nenhuma leitura própria: o número exibido é o do mesmo resumo
    // que alimenta o contador do menu, sem invoke duplicado.
    expect(invokeMock).not.toHaveBeenCalled();
    expect(view.container.querySelector('.summary strong')?.textContent).toBe(
      String(pendingTotal(shared))
    );
    // Atualizar reconfere pela mesma função da fonte única.
    await fireEvent.click(view.getByRole('button', { name: 'Atualizar' }));
    expect(onRefresh).toHaveBeenCalledOnce();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('falha da fonte única mantém o último resumo e avisa, sem inventar zero', () => {
    const view = render(AttentionInbox, {
      props: { summary: summary({ memoryCandidatesPending: 2 }), failed: true }
    });
    expect(view.container.querySelector('.summary strong')?.textContent).toBe('2');
    expect(view.getByRole('alert').textContent).toContain(
      'Não foi possível consultar suas pendências.'
    );
    view.unmount();

    // Sem resumo conhecido, a falha aparece como falha, nunca como
    // zero pendências.
    const semResumo = render(AttentionInbox, { props: { failed: true } });
    expect(semResumo.getByRole('alert').textContent).toContain(
      'Não foi possível consultar suas pendências.'
    );
    expect(semResumo.container.querySelector('.summary strong')).toBeNull();
    expect(semResumo.queryByText(/Nenhuma pendência/)).toBeNull();
  });

  it('sem resumo ainda, mostra consultando e trava o Atualizar na leitura', () => {
    const onRefresh = vi.fn();
    const view = render(AttentionInbox, {
      props: { loading: true, onRefresh }
    });
    expect(view.getByRole('status').textContent).toContain('Consultando pendências');
    const button = view.getByRole('button', { name: 'Atualizar' }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    button.click();
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it('sem leitura em curso, não promete consulta e convida a atualizar', async () => {
    const onRefresh = vi.fn();
    // Sem resumo, sem falha e sem loading: nada está sendo consultado,
    // então o estado não pode dizer "Consultando" nem inventar zero
    // ou "nenhuma pendência"; convida a atualizar, com o botão livre.
    const view = render(AttentionInbox, { props: { onRefresh } });
    expect(view.queryByText(/Consultando pendências/)).toBeNull();
    expect(view.getByRole('status').textContent).toContain(
      'Pendências ainda não consultadas. Use Atualizar para consultar agora.'
    );
    expect(view.queryByText(/Nenhuma pendência/)).toBeNull();
    expect(view.container.querySelector('.summary strong')).toBeNull();
    const button = view.getByRole('button', { name: 'Atualizar' }) as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    await fireEvent.click(button);
    expect(onRefresh).toHaveBeenCalledOnce();
  });
});
