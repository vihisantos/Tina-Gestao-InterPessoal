<script lang="ts">
  // Backup completo em Ajustes > Memória e dados (#44): exportar a
  // instalação inteira cifrada com senha própria e importar um arquivo
  // substituindo a instalação atual, com verificação antes e
  // confirmação digitada. O núcleo vive no backend; aqui só a tela.
  import { invoke } from '@tauri-apps/api/core';
  import PasswordField from './PasswordField.svelte';
  import {
    backupConfirmationProblem,
    backupEntryLabel,
    backupErrorMessage,
    backupManifestSummary,
    backupPasswordProblem,
    backupSecretLabel,
    formatBackupBytes,
    importConfirmationMatches,
    type BackupExportInfo,
    type BackupImportInfo,
    type BackupManifestInfo
  } from '$lib/backup';

  // Exportar
  let exportPath = $state('');
  let exportPassword = $state('');
  let exportConfirm = $state('');
  let exportBusy = $state(false);
  let exportError = $state('');
  let exportResult = $state<BackupExportInfo | null>(null);

  // Importar
  let importPath = $state('');
  let importPassword = $state('');
  let importManifest = $state<BackupManifestInfo | null>(null);
  let importTyped = $state('');
  let importBusy = $state<'verify' | 'import' | 'restart' | null>(null);
  let importError = $state('');
  let importResult = $state<BackupImportInfo | null>(null);

  // Depois que o banco fecha para a troca, só reiniciar faz sentido:
  // o resto da tela trava para não falhar com erro genérico.
  const lockedUntilRestart = $derived(importResult?.needsRestart === true);

  async function pickExportPath() {
    if (exportBusy || lockedUntilRestart) return;
    exportError = '';
    try {
      const picked = await invoke<string | null>('backup_pick_export_path');
      if (picked) {
        exportPath = picked;
        exportResult = null;
      }
    } catch (cause) {
      exportError = backupErrorMessage(cause);
    }
  }

  async function runExport() {
    if (exportBusy || lockedUntilRestart) return;
    exportError = '';
    exportResult = null;
    if (!exportPath) {
      exportError = 'Escolha onde o arquivo de backup vai ficar.';
      return;
    }
    const problem =
      backupPasswordProblem(exportPassword) ??
      backupConfirmationProblem(exportPassword, exportConfirm);
    if (problem) {
      exportError = problem;
      return;
    }
    exportBusy = true;
    try {
      exportResult = await invoke<BackupExportInfo>('backup_export', {
        destination: exportPath,
        password: exportPassword
      });
      exportPassword = '';
      exportConfirm = '';
    } catch (cause) {
      exportError = backupErrorMessage(cause);
    } finally {
      exportBusy = false;
    }
  }

  async function pickImportPath() {
    if (importBusy || lockedUntilRestart) return;
    importError = '';
    try {
      const picked = await invoke<string | null>('backup_pick_import_path');
      if (picked) {
        importPath = picked;
        importManifest = null;
        importTyped = '';
        importResult = null;
      }
    } catch (cause) {
      importError = backupErrorMessage(cause);
    }
  }

  function importPasswordChanged() {
    // Senha nova, verificação nova: o resumo anterior não vale mais.
    importManifest = null;
    importTyped = '';
  }

  async function verifyImport() {
    if (importBusy || lockedUntilRestart) return;
    importError = '';
    importManifest = null;
    importTyped = '';
    if (!importPath) {
      importError = 'Escolha o arquivo de backup primeiro.';
      return;
    }
    const problem = backupPasswordProblem(importPassword);
    if (problem) {
      importError = problem;
      return;
    }
    importBusy = 'verify';
    try {
      importManifest = await invoke<BackupManifestInfo>('backup_validate', {
        path: importPath,
        password: importPassword
      });
    } catch (cause) {
      importError = backupErrorMessage(cause);
    } finally {
      importBusy = null;
    }
  }

  async function runImport() {
    if (importBusy || lockedUntilRestart || !importManifest) return;
    importError = '';
    if (!importConfirmationMatches(importTyped)) {
      importError = 'Digite IMPORTAR para confirmar a substituição.';
      return;
    }
    importBusy = 'import';
    try {
      importResult = await invoke<BackupImportInfo>('backup_import', {
        path: importPath,
        password: importPassword,
        confirmation: importTyped
      });
      importPassword = '';
      importTyped = '';
      importManifest = null;
    } catch (cause) {
      importError = backupErrorMessage(cause);
    } finally {
      importBusy = null;
    }
  }

  async function restartApp() {
    if (importBusy) return;
    importBusy = 'restart';
    importError = '';
    try {
      await invoke('backup_restart_app');
    } catch (cause) {
      importError = backupErrorMessage(cause);
      importBusy = null;
    }
  }
</script>

<div class="backup">
  <section aria-labelledby="backup-export-title">
    <h5 id="backup-export-title">Exportar tudo</h5>
    <p class="detail">
      Gera um arquivo cifrado com a instalação inteira: banco completo (empresas,
      funcionários, conversas e memória) e configurações não secretas. A chave NVIDIA e os
      segredos do cofre do Windows ficam fora do arquivo, de propósito.
    </p>
    <p class="detail">
      A senha do backup é só dele, diferente da sua senha de entrada. Sem ela o arquivo não
      abre e não há recuperação, guarde a senha em lugar seguro.
    </p>
    <div class="row">
      <button type="button" class="secondary" disabled={exportBusy || lockedUntilRestart} onclick={pickExportPath}>
        Escolher onde salvar
      </button>
      {#if exportPath}
        <p class="path" title={exportPath}>{exportPath}</p>
      {/if}
    </div>
    <div class="fields">
      <PasswordField
        id="backup-export-password"
        label="Senha do backup (mínimo 12 caracteres)"
        autocomplete="new-password"
        disabled={exportBusy || lockedUntilRestart}
        bind:value={exportPassword}
      />
      <PasswordField
        id="backup-export-confirm"
        label="Repita a senha do backup"
        autocomplete="new-password"
        disabled={exportBusy || lockedUntilRestart}
        bind:value={exportConfirm}
      />
    </div>
    {#if exportError}
      <p class="error" role="alert">{exportError}</p>
    {/if}
    {#if exportResult}
      <div class="notice" role="status">
        <p>Backup criado e conferido: <span class="path">{exportResult.path}</span></p>
        <p>
          {backupManifestSummary(exportResult.manifest)} Arquivo de
          {formatBackupBytes(exportResult.fileSizeBytes)}.
        </p>
      </div>
    {/if}
    <div class="row">
      <button type="button" class="primary" disabled={exportBusy || lockedUntilRestart} onclick={runExport}>
        {exportBusy ? 'Gerando backup…' : 'Exportar backup'}
      </button>
    </div>
  </section>

  <section aria-labelledby="backup-import-title">
    <h5 id="backup-import-title">Importar backup</h5>
    <p class="detail">
      Substitui esta instalação pela do arquivo: dados, empresas e funcionários passam a ser
      os do backup, e você entra com a senha do proprietário da instalação restaurada. Antes
      de trocar, a Tina guarda um backup prévio verificado do que está aqui hoje. Depois de
      importar, cole a chave NVIDIA de novo, ela não viaja no arquivo.
    </p>
    <div class="row">
      <button
        type="button"
        class="secondary"
        disabled={importBusy !== null || lockedUntilRestart}
        onclick={pickImportPath}
      >
        Escolher arquivo de backup
      </button>
      {#if importPath}
        <p class="path" title={importPath}>{importPath}</p>
      {/if}
    </div>
    <div class="fields" oninput={importPasswordChanged}>
      <PasswordField
        id="backup-import-password"
        label="Senha do backup"
        autocomplete="off"
        disabled={importBusy !== null || lockedUntilRestart}
        bind:value={importPassword}
      />
    </div>
    {#if importError}
      <p class="error" role="alert">{importError}</p>
    {/if}
    {#if importManifest}
      <div class="notice" role="status">
        <p>{backupManifestSummary(importManifest)}</p>
        <ul>
          {#each importManifest.entries as entry (entry.name)}
            <li>{backupEntryLabel(entry.name)} · {formatBackupBytes(entry.sizeBytes)}</li>
          {/each}
        </ul>
        {#if importManifest.secretsExcluded.length > 0}
          <p>
            Fora do arquivo, como sempre:
            {importManifest.secretsExcluded.map(backupSecretLabel).join('; ')}.
          </p>
        {/if}
        <p>
          Importar substitui a instalação atual. O backup prévio dela fica guardado na pasta
          de dados, e a Tina reinicia no fim.
        </p>
      </div>
      <div class="fields">
        <div class="field">
          <label for="backup-import-confirm">Digite IMPORTAR para confirmar</label>
          <input
            id="backup-import-confirm"
            type="text"
            autocomplete="off"
            disabled={importBusy !== null}
            bind:value={importTyped}
          />
        </div>
      </div>
    {/if}
    {#if importResult}
      <div class="notice" role="status">
        <p>{importResult.message}</p>
        {#if importResult.preBackupDb}
          <p>Backup prévio da instalação anterior: <span class="path">{importResult.preBackupDb}</span></p>
        {/if}
      </div>
    {/if}
    <div class="row">
      {#if importResult?.needsRestart}
        <button
          type="button"
          class="primary"
          disabled={importBusy !== null}
          onclick={restartApp}
        >
          {importBusy === 'restart' ? 'Reiniciando…' : 'Reiniciar a Tina agora'}
        </button>
      {:else if importManifest}
        <button
          type="button"
          class="primary"
          disabled={importBusy !== null || !importConfirmationMatches(importTyped)}
          onclick={runImport}
        >
          {importBusy === 'import' ? 'Importando…' : 'Importar e substituir'}
        </button>
      {:else}
        <button
          type="button"
          class="primary"
          disabled={importBusy !== null}
          onclick={verifyImport}
        >
          {importBusy === 'verify' ? 'Verificando…' : 'Verificar backup'}
        </button>
      {/if}
    </div>
  </section>
</div>

<style>
  .backup {
    display: flex;
    flex-direction: column;
    gap: 1.4rem;
  }

  section {
    display: flex;
    flex-direction: column;
    gap: 0.7rem;
  }

  h5 {
    margin: 0;
    font-size: 0.98rem;
    color: var(--tina-text);
  }

  .detail {
    margin: 0;
    color: var(--tina-text-muted);
    line-height: 1.6;
  }

  .fields {
    display: flex;
    flex-direction: column;
    gap: 0.7rem;
    max-width: 34rem;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }

  .field label {
    font-weight: 600;
    color: var(--tina-text);
    font-size: 0.92rem;
  }

  .field input {
    border: 1px solid var(--tina-border-strong);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface);
    padding: 0.8rem 0.9rem;
    font: inherit;
    color: var(--tina-text);
  }

  .field input:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
  }

  .path {
    margin: 0;
    font-family: var(--tina-font-mono);
    font-size: 0.82rem;
    color: var(--tina-text-muted);
    overflow-wrap: anywhere;
  }

  .primary,
  .secondary {
    padding: 0.7rem 1.3rem;
    border-radius: var(--tina-radius-pill);
    font: inherit;
    font-size: 0.9rem;
    font-weight: 600;
    cursor: pointer;
  }

  .primary {
    border: 1px solid transparent;
    background: var(--tina-gradient-button);
    color: var(--tina-text-on-pink);
    box-shadow: var(--tina-shadow-button);
  }

  .secondary {
    border: 1px solid var(--tina-border-strong);
    background: var(--tina-surface-tint);
    color: var(--tina-pink-deep);
  }

  .primary:disabled,
  .secondary:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .primary:focus-visible,
  .secondary:focus-visible {
    outline: 2px solid var(--tina-pink);
    outline-offset: 2px;
  }

  .error {
    margin: 0;
    color: var(--tina-pink-deep);
    font-weight: 600;
    line-height: 1.5;
  }

  .notice {
    border: 1px solid var(--tina-border);
    border-radius: var(--tina-radius-md);
    background: var(--tina-surface-tint);
    padding: 0.8rem 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    color: var(--tina-text);
    line-height: 1.55;
  }

  .notice p,
  .notice ul {
    margin: 0;
  }

  .notice ul {
    padding-left: 1.1rem;
  }
</style>
