import { fireEvent, render } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import FirstUseGuide from '../src/lib/components/FirstUseGuide.svelte';
import { hasMoreBelow } from '../src/lib/first-use-scroll';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

describe('affordance de rolagem do primeiro uso', () => {
  it('só indica conteúdo abaixo quando sobra mais que a margem', () => {
    expect(hasMoreBelow({ scrollTop: 0, clientHeight: 400, scrollHeight: 400 })).toBe(false);
    expect(hasMoreBelow({ scrollTop: 0, clientHeight: 400, scrollHeight: 405 })).toBe(false);
    expect(hasMoreBelow({ scrollTop: 0, clientHeight: 400, scrollHeight: 600 })).toBe(true);
    expect(hasMoreBelow({ scrollTop: 195, clientHeight: 400, scrollHeight: 600 })).toBe(false);
    expect(hasMoreBelow({ scrollTop: 200, clientHeight: 400, scrollHeight: 600 })).toBe(false);
  });

  it('mostra o aviso com conteúdo cortado e some ao chegar ao fim', async () => {
    const view = render(FirstUseGuide, {
      props: { onDone: vi.fn(), preview: 'funcionario' as const }
    });
    const section = view.container.querySelector('section');
    expect(section).not.toBeNull();
    if (!section) return;

    const metrics = { scrollTop: 0, clientHeight: 300, scrollHeight: 700 };
    for (const key of ['scrollTop', 'clientHeight', 'scrollHeight'] as const) {
      Object.defineProperty(section, key, { configurable: true, get: () => metrics[key] });
    }

    await fireEvent.scroll(section);
    expect(section.classList.contains('has-more-below')).toBe(true);
    expect(view.getByText(/Há mais conteúdo abaixo nesta etapa/)).toBeTruthy();

    metrics.scrollTop = 400;
    await fireEvent.scroll(section);
    expect(section.classList.contains('has-more-below')).toBe(false);
    expect(view.queryByText(/Há mais conteúdo abaixo nesta etapa/)).toBeNull();
  });
});
