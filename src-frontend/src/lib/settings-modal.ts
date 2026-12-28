// Lógica pura do modal de Ajustes: seções, grupos e busca.
// O componente (SettingsModal.svelte) só renderiza o que está aqui;
// nenhum estado de UI mora neste arquivo.

export type SettingsSectionId =
  | 'geral'
  | 'conta'
  | 'nvidia'
  | 'permissoes'
  | 'memoria'
  | 'aparencia'
  | 'notificacoes'
  | 'diagnostico'
  | 'sobre';

/** Telas do app que uma seção pode abrir (fecha o modal e troca a view). */
export type SettingsNavigateTarget = 'tools' | 'pessoal' | 'inbox';

export type SettingsSection = {
  id: SettingsSectionId;
  label: string;
  /** Termos extras que a busca reconhece além do rótulo. */
  keywords: string[];
};

export type SettingsGroup = {
  label: string;
  sections: SettingsSection[];
};

export const SETTINGS_GROUPS: SettingsGroup[] = [
  {
    label: 'Você',
    sections: [
      { id: 'geral', label: 'Geral', keywords: ['nome', 'versão', 'idioma', 'neste pc'] },
      {
        id: 'conta',
        label: 'Conta e segurança',
        keywords: ['senha', 'bloquear', 'chave de recuperação', 'kit', 'login']
      }
    ]
  },
  {
    label: 'A Tina',
    sections: [
      {
        id: 'nvidia',
        label: 'Chave NVIDIA e modelos',
        keywords: ['chave', 'nim', 'modelo', 'api', 'cofre']
      },
      {
        id: 'permissoes',
        label: 'Permissões',
        keywords: ['ferramentas', 'tools', 'aprovações', 'acesso', 'funcionários']
      },
      {
        id: 'memoria',
        label: 'Memória e dados',
        keywords: ['memória', 'banco', 'backup', 'exportar', 'prontuário', 'dados']
      }
    ]
  },
  {
    label: 'O app',
    sections: [
      { id: 'aparencia', label: 'Aparência', keywords: ['tema', 'rosa', 'modo escuro', 'mascote'] },
      {
        id: 'notificacoes',
        label: 'Notificações',
        keywords: ['avisos', 'caixa de entrada', 'pendências', 'windows']
      },
      {
        id: 'diagnostico',
        label: 'Diagnóstico',
        keywords: ['ambiente', 'banco local', 'comunicação interna', 'teste', 'estado']
      },
      { id: 'sobre', label: 'Sobre', keywords: ['versão', 'local', 'privacidade'] }
    ]
  }
];

export const SETTINGS_SECTIONS: SettingsSection[] = SETTINGS_GROUPS.flatMap(
  (group) => group.sections
);

/** Remove acentos e baixa a caixa para comparar busca e rótulos. */
export function normalizeSettingsText(text: string): string {
  return text
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '')
    .toLowerCase()
    .trim();
}

function sectionMatches(section: SettingsSection, normalizedQuery: string): boolean {
  if (!normalizedQuery) return true;
  const haystack = [section.label, ...section.keywords].map(normalizeSettingsText);
  return normalizedQuery
    .split(/\s+/)
    .every((term) => haystack.some((entry) => entry.includes(term)));
}

/**
 * Grupos com as seções que casam com a busca (sem acento nem caixa).
 * Grupo sem nenhuma seção some; busca sem resultado devolve lista vazia,
 * que a UI mostra como estado vazio honesto.
 */
export function filterSettingsGroups(query: string): SettingsGroup[] {
  const normalized = normalizeSettingsText(query);
  return SETTINGS_GROUPS.map((group) => ({
    label: group.label,
    sections: group.sections.filter((section) => sectionMatches(section, normalized))
  })).filter((group) => group.sections.length > 0);
}

export function isSettingsSectionId(value: string | null | undefined): value is SettingsSectionId {
  return SETTINGS_SECTIONS.some((section) => section.id === value);
}

export function settingsSectionLabel(id: SettingsSectionId): string {
  return SETTINGS_SECTIONS.find((section) => section.id === id)?.label ?? id;
}
