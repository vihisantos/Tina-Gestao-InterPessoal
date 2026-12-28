// Regras puras da tela de backup completo (#44), em Ajustes >
// Memória e dados. O núcleo cifrado vive no backend; aqui só
// validação de formulário, textos honestos e formatação.

export type BackupEntryInfo = {
  name: string;
  sizeBytes: number;
};

export type BackupManifestInfo = {
  createdAt: string;
  appVersion: string;
  schemaVersion: number;
  entries: BackupEntryInfo[];
  secretsExcluded: string[];
};

export type BackupExportInfo = {
  path: string;
  fileSizeBytes: number;
  fileSha256: string;
  manifest: BackupManifestInfo;
};

export type BackupImportInfo = {
  imported: boolean;
  needsRestart: boolean;
  message: string;
  manifest: BackupManifestInfo | null;
  preBackupDb: string | null;
};

/** Palavra que confirma a substituição da instalação na importação. */
export const IMPORT_CONFIRMATION = 'IMPORTAR';

/** Senha do backup: 12 a 256 caracteres, contados por code points. */
export function backupPasswordProblem(password: string): string | null {
  const count = [...password].length;
  if (count === 0) return 'Crie uma senha só para este backup.';
  if (count < 12) return 'A senha do backup precisa de pelo menos 12 caracteres.';
  if (count > 256) return 'A senha do backup pode ter no máximo 256 caracteres.';
  return null;
}

export function backupConfirmationProblem(
  password: string,
  confirmation: string
): string | null {
  if (!confirmation) return 'Repita a senha do backup para confirmar.';
  if (confirmation !== password) return 'As senhas não conferem. Confira e tente de novo.';
  return null;
}

/** A confirmação digitada vale sem diferenciar caixa nem espaços das pontas. */
export function importConfirmationMatches(typed: string): boolean {
  return typed.trim().toUpperCase() === IMPORT_CONFIRMATION;
}

export function formatBackupBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return 'tamanho desconhecido';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB'];
  let value = bytes / 1024;
  let unit = units[0];
  for (let i = 1; i < units.length && value >= 1024; i += 1) {
    value /= 1024;
    unit = units[i];
  }
  return `${value.toLocaleString('pt-BR', { maximumFractionDigits: 1 })} ${unit}`;
}

/** Data do manifesto em pt-BR; texto inválido vira aviso, nunca quebra. */
export function formatBackupDate(createdAt: string): string {
  const date = new Date(createdAt);
  if (Number.isNaN(date.getTime())) return 'data desconhecida';
  return date.toLocaleString('pt-BR', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit'
  });
}

/** Nome amigável de cada item do manifesto. */
export function backupEntryLabel(name: string): string {
  if (name === 'tina.db') return 'Banco completo (empresas, funcionários, conversas e memória)';
  if (name === 'config.json') return 'Configurações não secretas';
  return name;
}

/** Nome amigável de cada segredo que fica fora do backup. */
export function backupSecretLabel(secret: string): string {
  switch (secret) {
    case 'nvidia_api_key':
      return 'chave NVIDIA (cole de novo depois de importar)';
    case 'vault_database_key':
      return 'chave do cofre do Windows';
    case 'agent_signing_keys':
      return 'chaves privadas de assinatura dos funcionários';
    case 'audit_chain_anchor':
      return 'âncora externa da auditoria';
    default:
      return secret;
  }
}

/** Resumo de uma linha do que o arquivo guarda. */
export function backupManifestSummary(manifest: BackupManifestInfo): string {
  const total = manifest.entries.reduce((sum, entry) => sum + entry.sizeBytes, 0);
  return `Backup de ${formatBackupDate(manifest.createdAt)}, feito pela Tina ${manifest.appVersion}, com ${formatBackupBytes(total)} de dados.`;
}

/** Erro do IPC vira texto simples, sem vazar detalhe interno. */
export function backupErrorMessage(cause: unknown): string {
  const text = typeof cause === 'string' ? cause : '';
  if (/senha/i.test(text) && /(incorret|errad|não confere|inval)/i.test(text)) {
    return 'Essa senha não abre este backup. Confira a senha criada na exportação.';
  }
  if (/mais nova|atualize/i.test(text)) {
    return 'Este backup foi feito por uma Tina mais nova. Atualize a Tina antes de importar.';
  }
  if (/já existe/i.test(text)) {
    return 'Já existe um arquivo com esse nome. Escolha outro nome para o backup.';
  }
  if (/sessão|bloquead/i.test(text)) {
    return 'Sua sessão expirou. Entre de novo para mexer com backup.';
  }
  return text || 'Não deu certo agora. Tente de novo.';
}
