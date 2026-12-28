import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import NvidiaKeySettings from '../src/lib/components/NvidiaKeySettings.svelte';
import {
  normalizeNvidiaKey,
  nvidiaConnectionNotice,
  nvidiaKeyErrorMessage,
  nvidiaKeyProblem,
  nvidiaKeyStatusLabel
} from '../src/lib/nvidia-key';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
});

describe('chave NVIDIA: regras puras', () => {
  it('aceita cola com espaços nas pontas e barra espaço no meio', () => {
    expect(normalizeNvidiaKey('  nvapi-exemplo  ')).toBe('nvapi-exemplo');
    expect(nvidiaKeyProblem('  nvapi-exemplo  ')).toBeNull();
    expect(nvidiaKeyProblem('nvapi exemplo')).toContain('espaços no meio');
    expect(nvidiaKeyProblem('   ')).toContain('Cole a chave');
    expect(nvidiaKeyProblem('a'.repeat(4097))).toContain('longa demais');
  });

  it('estado e conexão falam simples, sem valor da chave', () => {
    expect(nvidiaKeyStatusLabel('configured')).toBe('Configurada');
    expect(nvidiaKeyStatusLabel('missing')).toBe('Não configurada');
    expect(nvidiaConnectionNotice(1)).toContain('1 modelo');
    expect(nvidiaConnectionNotice(12)).toContain('12 modelos');
    expect(nvidiaKeyErrorMessage('NVIDIA HTTP 401')).toContain('recusou essa chave');
    expect(nvidiaKeyErrorMessage('configure a chave NVIDIA')).toContain('antes de testar');
  });
});

describe('chave NVIDIA em Ajustes', () => {
  it('sem chave: mostra estado, salva mascarada e avisa a página', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'chat_has_key') return false;
      return undefined;
    });
    const onChanged = vi.fn();
    const view = render(NvidiaKeySettings, { props: { onChanged } });

    await waitFor(() => expect(view.getByText('Não configurada')).toBeTruthy());
    const input = view.getByLabelText(/Cole sua chave da NVIDIA/) as HTMLInputElement;
    expect(input.type).toBe('password');

    await fireEvent.input(input, { target: { value: '  nvapi-exemplo  ' } });
    await fireEvent.click(view.getByRole('button', { name: 'Salvar no cofre do Windows' }));

    await waitFor(() => expect(view.getByText('Configurada')).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith('chat_set_key', { key: 'nvapi-exemplo' });
    expect(input.value).toBe('');
    expect(view.container.textContent).not.toContain('nvapi-exemplo');
    expect(onChanged).toHaveBeenCalledWith(true);
  });

  it('com chave: não revela valor, testa conexão e remove com confirmação', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'chat_has_key') return true;
      if (command === 'nvidia_models') return ['modelo-a', 'modelo-b'];
      return undefined;
    });
    const onChanged = vi.fn();
    const view = render(NvidiaKeySettings, { props: { onChanged } });

    await waitFor(() => expect(view.getByText('Configurada')).toBeTruthy());
    expect(view.getAllByText(/nunca aparece aqui/).length).toBeGreaterThan(0);

    await fireEvent.click(view.getByRole('button', { name: 'Testar conexão' }));
    await waitFor(() => expect(view.getByText(/liberou 2 modelos/)).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith('nvidia_models');

    await fireEvent.click(view.getByRole('button', { name: 'Remover chave' }));
    expect(invokeMock).not.toHaveBeenCalledWith('chat_delete_key');
    await fireEvent.click(view.getByRole('button', { name: 'Sim, remover' }));

    await waitFor(() => expect(view.getByText('Não configurada')).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith('chat_delete_key');
    expect(onChanged).toHaveBeenCalledWith(false);
  });

  it('falha ao conferir o cofre não finge estado', async () => {
    invokeMock.mockRejectedValue('cofre NVIDIA requer Windows');
    const view = render(NvidiaKeySettings, { props: {} });
    await waitFor(() => expect(view.getByText('Não deu para verificar')).toBeTruthy());
  });
});
