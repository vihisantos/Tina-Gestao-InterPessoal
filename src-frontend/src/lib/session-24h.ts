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

/**
 * Rótulo de estado honesto a partir dos estados operacionais reais
 * dos membros ativos. Sem estado conferido, o rótulo é neutro:
 * nunca afirma "disponível" nem "trabalhando" sem o dado real.
 */
export function operationalStateLabel(states: (string | undefined)[]): string {
  if (states.length === 0) return 'sem funcionários ainda';
  const working = states.filter((state) => state === 'working').length;
  if (working > 0) return `${working} trabalhando`;
  const awaiting = states.filter((state) => state === 'awaiting_approval').length;
  if (awaiting > 0) return 'aguardando aprovação';
  const available = states.filter((state) => state === 'available').length;
  if (available > 0) return 'disponível';
  const suspended = states.filter((state) => state === 'suspended').length;
  if (suspended === states.length) return 'todos suspensos';
  if (suspended > 0) return 'parte suspensa';
  return states.length === 1 ? '1 pessoa no setor' : `${states.length} pessoas no setor`;
}

/** Envio pendente da tela, para decidir se ele sobrevive à troca de sessão. */
export type PendingSendRef = {
  sessionId: string;
  creating: boolean;
} | null;

/**
 * O envio pendente só continua válido se a sessão dele segue ativa,
 * ou se ele ainda está criando a sessão (a criação é idempotente
 * pelo identificador, então repetir o envio é seguro). Pendência de
 * sessão já arquivada é descartada para não travar o próximo envio
 * no identificador morto; o texto fica no campo para reenviar.
 */
export function pendingSendSurvives(
  pending: PendingSendRef,
  activeId: string | null
): boolean {
  if (!pending) return false;
  if (pending.creating) return true;
  return pending.sessionId === activeId;
}

/** O que a tela faz quando o backend devolve a sessão ativa atual. */
export type SessionSyncPlan =
  | { kind: 'keep'; clearPendingSend: boolean }
  | { kind: 'adopt'; activeId: string; clearPendingSend: boolean }
  | { kind: 'clear'; clearPendingSend: boolean }
  | { kind: 'keep-reading'; activeId: string | null; clearPendingSend: boolean };

/**
 * Fronteira das 24h: decide como sincronizar selected/mensagens com
 * a sessão ativa real. Se a ativa trocou (venceu e a proativa
 * nasceu, ou outra sessão assumiu), a tela adota a nova; se não há
 * ativa, volta aos cumprimentos; lendo uma arquivada, a leitura não
 * é arrancada da tela, mas a ativa por trás acompanha o backend
 * para o relógio e o próximo envio não baterem na arquivada.
 */
export function planSessionSync(input: {
  selectedId: string;
  readingArchivedId: string | null;
  activeId: string | null;
  pending: PendingSendRef;
}): SessionSyncPlan {
  const clearPendingSend =
    input.pending !== null && !pendingSendSurvives(input.pending, input.activeId);
  if (input.readingArchivedId) {
    return { kind: 'keep-reading', activeId: input.activeId, clearPendingSend };
  }
  if (input.activeId && input.activeId !== input.selectedId) {
    return { kind: 'adopt', activeId: input.activeId, clearPendingSend };
  }
  if (!input.activeId && input.selectedId) {
    return { kind: 'clear', clearPendingSend };
  }
  return { kind: 'keep', clearPendingSend };
}

/**
 * "Nova conversa": com sessão ativa, pede confirmação clara antes
 * de arquivar a atual (ela fica inteira no histórico; a nova nasce
 * no primeiro envio e o backend arquiva a anterior na mesma
 * transação). Sem sessão ativa, limpa direto para os cumprimentos.
 */
export function planNewChat(input: {
  activeId: string | null;
}): 'confirm-archive' | 'clean' {
  return input.activeId ? 'confirm-archive' : 'clean';
}
