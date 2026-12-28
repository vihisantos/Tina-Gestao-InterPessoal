import { describe, expect, it } from 'vitest';
import {
  SETTINGS_GROUPS,
  SETTINGS_SECTIONS,
  filterSettingsGroups,
  isSettingsSectionId,
  normalizeSettingsText,
  settingsSectionLabel
} from '../src/lib/settings-modal';

describe('seções do modal de Ajustes', () => {
  it('agrupa as nove seções aprovadas em Você, A Tina e O app', () => {
    expect(SETTINGS_GROUPS.map((group) => group.label)).toEqual(['Você', 'A Tina', 'O app']);
    expect(SETTINGS_SECTIONS.map((section) => section.id)).toEqual([
      'geral',
      'conta',
      'nvidia',
      'permissoes',
      'memoria',
      'aparencia',
      'notificacoes',
      'diagnostico',
      'sobre'
    ]);
    expect(new Set(SETTINGS_SECTIONS.map((section) => section.id)).size).toBe(9);
    for (const section of SETTINGS_SECTIONS) {
      expect(section.label.trim()).not.toBe('');
      expect(settingsSectionLabel(section.id)).toBe(section.label);
    }
  });

  it('reconhece só ids reais de seção', () => {
    expect(isSettingsSectionId('nvidia')).toBe(true);
    expect(isSettingsSectionId('conta')).toBe(true);
    expect(isSettingsSectionId('ajustes')).toBe(false);
    expect(isSettingsSectionId('')).toBe(false);
    expect(isSettingsSectionId(null)).toBe(false);
    expect(isSettingsSectionId(undefined)).toBe(false);
  });
});

describe('busca de seções', () => {
  it('sem busca devolve todos os grupos e seções', () => {
    const groups = filterSettingsGroups('');
    expect(groups).toHaveLength(3);
    expect(groups.flatMap((group) => group.sections)).toHaveLength(9);
    expect(filterSettingsGroups('   ')).toHaveLength(3);
  });

  it('filtra ignorando acento e caixa', () => {
    const ids = (query: string) =>
      filterSettingsGroups(query).flatMap((group) => group.sections.map((section) => section.id));
    expect(ids('MEMORIA')).toContain('memoria');
    expect(ids('memória')).toContain('memoria');
    expect(ids('diagnostico')).toEqual(['diagnostico']);
    expect(ids('Aparência')).toEqual(['aparencia']);
    expect(normalizeSettingsText('  Notificações ')).toBe('notificacoes');
  });

  it('acha seção por termo do conteúdo, não só pelo rótulo', () => {
    const ids = (query: string) =>
      filterSettingsGroups(query).flatMap((group) => group.sections.map((section) => section.id));
    expect(ids('senha')).toEqual(['conta']);
    expect(ids('chave')).toContain('nvidia');
    expect(ids('backup')).toEqual(['memoria']);
    expect(ids('ferramentas')).toEqual(['permissoes']);
    // Diagnóstico se acha pelo nome novo, sem jargão antigo.
    expect(ids('comunicação interna')).toEqual(['diagnostico']);
    expect(ids('ponte')).toEqual([]);
  });

  it('busca sem resultado devolve lista vazia e grupo vazio some', () => {
    expect(filterSettingsGroups('xyzzy-inexistente')).toEqual([]);
    const groups = filterSettingsGroups('sobre');
    expect(groups).toHaveLength(1);
    expect(groups[0].label).toBe('O app');
  });
});
