import { describe, expect, it } from 'vitest';
import { QUICK_SUGGESTIONS, greetingForHour } from '../src/lib/chat/shell';

describe('saudação pela hora do dia', () => {
  it('cobre manhã, tarde e noite nas bordas', () => {
    expect(greetingForHour(5)).toBe('Bom dia');
    expect(greetingForHour(11)).toBe('Bom dia');
    expect(greetingForHour(12)).toBe('Boa tarde');
    expect(greetingForHour(17)).toBe('Boa tarde');
    expect(greetingForHour(18)).toBe('Boa noite');
    expect(greetingForHour(23)).toBe('Boa noite');
    expect(greetingForHour(0)).toBe('Boa noite');
    expect(greetingForHour(4)).toBe('Boa noite');
  });
});

describe('sugestões rápidas da tela inicial', () => {
  it('têm rótulo e prompt reais para o fluxo de chat existente', () => {
    expect(QUICK_SUGGESTIONS.length).toBeGreaterThan(0);
    for (const suggestion of QUICK_SUGGESTIONS) {
      expect(suggestion.label.trim()).not.toBe('');
      expect(suggestion.prompt.trim().length).toBeGreaterThan(suggestion.label.length);
    }
    expect(new Set(QUICK_SUGGESTIONS.map((s) => s.label)).size).toBe(QUICK_SUGGESTIONS.length);
  });
});
