/**
 * Sessão única de 24h da Tina, empresas na sidebar e grupo por setor.
 *
 * Tipos espelham os DTOs do backend. Nome bonitinho do grupo é
 * derivado do nome real do setor, sem inventar empresa, pessoa ou
 * estado: o setor real continua visível logo abaixo do nome.
 */
import { invoke } from '@tauri-apps/api/core';

/** Sessão da Tina central, ativa ou arquivada. */
export type TinaSession = {
  id: string;
  title: string;
  created_at: string;
  updated_at: string;
  archived_at: string | null;
  expires_at: string;
  continued_from_session_id: string | null;
  message_count: number;
  preview: string | null;
};

/** Estado da sessão da Tina devolvido pelo backend. */
export type TinaSessionState = {
  active: TinaSession | null;
  archived: TinaSession[];
  proactiveStarted: boolean;
};

/** Busca o estado, arquivando a vencida e abrindo a proativa se houver motivo real. */
export function tinaSessionState(): Promise<TinaSessionState> {
  return invoke<TinaSessionState>('tina_session_state');
}

/** Continua uma arquivada numa sessão nova vinculada. */
export function tinaContinueSession(sessionId: string): Promise<TinaSession> {
  return invoke<TinaSession>('tina_continue_session', { sessionId });
}

/** Datas do SQLite são UTC sem sufixo; interpreta como UTC. */
export function parseSqliteUtc(value: string): Date {
  return new Date(value.replace(' ', 'T') + (value.endsWith('Z') ? '' : 'Z'));
}

/** Tempo restante até arquivar, em texto curto e honesto. */
export function timeUntilArchive(expiresAt: string, now = new Date()): string {
  const ms = parseSqliteUtc(expiresAt).getTime() - now.getTime();
  if (ms <= 0) return 'arquivando agora';
  const minutes = Math.floor(ms / 60000);
  if (minutes < 1) return 'arquiva em menos de 1 min';
  if (minutes < 60) return `arquiva em ${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest > 0 ? `arquiva em ${hours}h${String(rest).padStart(2, '0')}` : `arquiva em ${hours}h`;
}

/** Data curta em pt-BR para o histórico. */
export function formatSessionDate(value: string): string {
  return parseSqliteUtc(value).toLocaleDateString('pt-BR', {
    day: '2-digit',
    month: 'short',
    year: 'numeric'
  });
}

/** Hora curta em pt-BR para mensagens do grupo. */
export function formatMessageTime(value: string): string {
  return parseSqliteUtc(value).toLocaleTimeString('pt-BR', {
    hour: '2-digit',
    minute: '2-digit'
  });
}

const GROUP_SUFFIXES: [RegExp, string][] = [
  [/atendimento|suporte|cliente/i, 'que encanta'],
  [/produto|desenvolvimento|engenharia|tecnologia|ti\b/i, 'em movimento'],
  [/opera|log[ií]stica|laborat/i, 'em ordem'],
  [/financeiro|cont[aá]bil|fiscal/i, 'em dia'],
  [/vendas|comercial|marketing/i, 'em campo'],
  [/sa[úu]de|cl[ií]nica|m[eé]dic/i, 'em conferência'],
  [/recursos humanos|rh\b|pessoas/i, 'em sintonia'],
  [/qualidade|confer/i, 'em conferência']
];

/**
 * Nome bonitinho do grupo, derivado do setor real.
 * Ex.: "Atendimento" vira "Atendimento que encanta". Setor sem
 * palavra conhecida ganha "em movimento", sem trocar o nome real.
 */
export function groupPrettyName(departmentName: string): string {
  const name = departmentName.trim();
  if (!name) return 'Grupo do setor';
  for (const [pattern, suffix] of GROUP_SUFFIXES) {
    if (pattern.test(name)) {
      return name.toLowerCase().includes(suffix) ? name : `${name} ${suffix}`;
    }
  }
  return `${name} em movimento`;
}

/** Empresa real da sidebar. */
export type SidebarCompany = {
  id: string;
  name: string;
  status: string;
};

/** Setor real da sidebar. */
export type SidebarDepartment = {
  id: string;
  company_id: string;
  name: string;
  status: string;
};

/** Grupo de setor montado só com dados reais. */
export type SidebarGroup = {
  department: SidebarDepartment;
  prettyName: string;
  members: import('./personnel').EmployeeDirectoryEntry[];
  workingCount: number;
  stateLabel: string;
};

/** Empresa com seus grupos reais. */
export type SidebarCompanyGroups = {
  company: SidebarCompany;
  groups: SidebarGroup[];
  stateLabel: string;
};
