import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import BackupSettings from '../src/lib/components/BackupSettings.svelte';
import {
  backupConfirmationProblem,
  backupErrorMessage,
  backupManifestSummary,
  backupPasswordProblem,
  formatBackupBytes,
  importConfirmationMatches
} from '../src/lib/backup';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

const MANIFEST = {
  createdAt: '2026-12-27T23:00:00Z',
  appVersion: '0.1.0',
  schemaVersion: 44,
  entries: [
    { name: 'tina.db', sizeBytes: 5_242_880 },
    { name: 'config.json', sizeBytes: 512 }
  ],
  secretsExcluded: ['nvidia_api_key', 'vault_database_key']
};

beforeEach(() => {
  invokeMock.mockReset();
});

describe('backup: regras puras', () => {
  it('senha do backup entre 12 e 256 caracteres, confirmação igual', () => {
    expect(backupPasswordProblem('')).toContain('Crie uma senha');
    expect(backupPasswordProblem('curta')).toContain('pelo menos 12');
    expect(backupPasswordProblem('a'.repeat(257))).toContain('no máximo 256');
    expect(backupPasswordProblem('senha-do-backup-2026')).toBeNull();
    expect(backupConfirmationProblem('senha-do-backup-2026', '')).toContain('Repita');
    expect(backupConfirmationProblem('senha-do-backup-2026', 'outra-senha-2026')).toContain(
      'não conferem'
    );
    expect(
      backupConfirmationProblem('senha-do-backup-2026', 'senha-do-backup-2026')
    ).toBeNull();
  });

  it('confirmação digitada sem caixa nem espaços das pontas', () => {
    expect(importConfirmationMatches('IMPORTAR')).toBe(true);
    expect(importConfirmationMatches(' importar ')).toBe(true);
    expect(importConfirmationMatches('importa')).toBe(false);
    expect(importConfirmationMatches('')).toBe(false);
  });

  it('tamanhos, resumo e erros falam simples', () => {
    expect(formatBackupBytes(512)).toBe('512 B');
    expect(formatBackupBytes(5_242_880)).toContain('MB');
    expect(backupManifestSummary(MANIFEST)).toContain('Tina 0.1.0');
    expect(backupErrorMessage('senha do backup incorreta ou arquivo adulterado')).toContain(
      'não abre este backup'
    );
    expect(backupErrorMessage('')).toContain('Tente de novo');
  });
});

describe('backup em Ajustes', () => {
  it('exporta com destino escolhido e senha confirmada, sem guardar a senha', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'backup_pick_export_path') return 'C:\\Users\\Vitor\\backup.tina-backup';
      if (command === 'backup_export') {
        return {
          path: 'C:\\Users\\Vitor\\backup.tina-backup',
          fileSizeBytes: 5_300_000,
          fileSha256: 'abc',
          manifest: MANIFEST
        };
      }
      return undefined;
    });
    const view = render(BackupSettings);

    await fireEvent.click(view.getByRole('button', { name: 'Escolher onde salvar' }));
    await waitFor(() =>
      expect(view.container.textContent).toContain('C:\\Users\\Vitor\\backup.tina-backup')
    );

    const password = view.getByLabelText(/Senha do backup \(mínimo/) as HTMLInputElement;
    const confirm = view.getByLabelText(/Repita a senha/) as HTMLInputElement;
    await fireEvent.input(password, { target: { value: 'senha-do-backup-2026' } });
    await fireEvent.input(confirm, { target: { value: 'senha-do-backup-2026' } });
    await fireEvent.click(view.getByRole('button', { name: 'Exportar backup' }));

    await waitFor(() => expect(view.getByText(/Backup criado e conferido/)).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith('backup_export', {
      destination: 'C:\\Users\\Vitor\\backup.tina-backup',
      password: 'senha-do-backup-2026'
    });
    expect(password.value).toBe('');
    expect(confirm.value).toBe('');
  });

  it('exportar sem destino ou com senhas diferentes não chama o backend', async () => {
    const view = render(BackupSettings);
    await fireEvent.click(view.getByRole('button', { name: 'Exportar backup' }));
    await waitFor(() => expect(view.getByText(/Escolha onde o arquivo/)).toBeTruthy());
    expect(invokeMock).not.toHaveBeenCalledWith('backup_export', expect.anything());
  });

  it('importar exige verificar e digitar IMPORTAR, depois oferece reiniciar', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'backup_pick_import_path') return 'D:\\backup.tina-backup';
      if (command === 'backup_validate') return MANIFEST;
      if (command === 'backup_import') {
        return {
          imported: true,
          needsRestart: true,
          message: 'Backup importado. Reinicie a Tina.',
          manifest: MANIFEST,
          preBackupDb: 'C:\\dados\\backups\\pre-import.db'
        };
      }
      return undefined;
    });
    const view = render(BackupSettings);

    await fireEvent.click(view.getByRole('button', { name: 'Escolher arquivo de backup' }));
    await waitFor(() => expect(view.container.textContent).toContain('D:\\backup.tina-backup'));

    const password = view.getByLabelText(/^Senha do backup$/) as HTMLInputElement;
    await fireEvent.input(password, { target: { value: 'senha-do-backup-2026' } });
    await fireEvent.click(view.getByRole('button', { name: 'Verificar backup' }));

    await waitFor(() => expect(view.getByText(/Banco completo/)).toBeTruthy());
    expect(view.container.textContent).toContain('chave NVIDIA');

    const importButton = view.getByRole('button', {
      name: 'Importar e substituir'
    }) as HTMLButtonElement;
    expect(importButton.disabled).toBe(true);

    const typed = view.getByLabelText(/Digite IMPORTAR/) as HTMLInputElement;
    await fireEvent.input(typed, { target: { value: 'IMPORTAR' } });
    expect(importButton.disabled).toBe(false);
    await fireEvent.click(importButton);

    await waitFor(() => expect(view.getByText(/Backup importado/)).toBeTruthy());
    expect(invokeMock).toHaveBeenCalledWith('backup_import', {
      path: 'D:\\backup.tina-backup',
      password: 'senha-do-backup-2026',
      confirmation: 'IMPORTAR'
    });
    expect(view.container.textContent).toContain('pre-import.db');

    // Banco fechado até reiniciar: o resto da tela trava, só reiniciar vale.
    for (const name of ['Escolher onde salvar', 'Exportar backup', 'Escolher arquivo de backup']) {
      expect((view.getByRole('button', { name }) as HTMLButtonElement).disabled).toBe(true);
    }
    expect(password.disabled).toBe(true);
    expect(
      (view.getByRole('button', { name: 'Reiniciar a Tina agora' }) as HTMLButtonElement).disabled
    ).toBe(false);

    await fireEvent.click(view.getByRole('button', { name: 'Reiniciar a Tina agora' }));
    expect(invokeMock).toHaveBeenCalledWith('backup_restart_app');
  });

  it('senha errada na verificação mostra erro claro e não libera importar', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'backup_pick_import_path') return 'D:\\backup.tina-backup';
      if (command === 'backup_validate') throw 'senha do backup incorreta ou arquivo adulterado';
      return undefined;
    });
    const view = render(BackupSettings);

    await fireEvent.click(view.getByRole('button', { name: 'Escolher arquivo de backup' }));
    await waitFor(() => expect(view.container.textContent).toContain('D:\\backup.tina-backup'));
    const password = view.getByLabelText(/^Senha do backup$/) as HTMLInputElement;
    await fireEvent.input(password, { target: { value: 'senha-errada-2026' } });
    await fireEvent.click(view.getByRole('button', { name: 'Verificar backup' }));

    await waitFor(() => expect(view.getByText(/não abre este backup/)).toBeTruthy());
    expect(view.queryByRole('button', { name: 'Importar e substituir' })).toBeNull();
  });
});
