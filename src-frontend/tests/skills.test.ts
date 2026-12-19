import { describe, expect, it } from 'vitest';
import {
  failedCheckLabels,
  validationSummary,
  type SkillLibraryEntry,
  type SkillValidationRun
} from '../src/lib/skills';

function entry(overrides: Partial<SkillLibraryEntry>): SkillLibraryEntry {
  return {
    skill_id: 's1',
    name: 'Atendimento',
    objective: 'Atender bem',
    company_id: 'c1',
    company_name: 'Empresa',
    version: 1,
    status: 'draft',
    required_tools: [],
    manifest: '{}',
    last_validation_result: null,
    last_validation_at: null,
    validation_current: false,
    ...overrides
  };
}

describe('validationSummary', () => {
  it('sem rodada de validação não há resumo', () => {
    expect(validationSummary(entry({}))).toBeNull();
  });

  it('rodada reprovada avisa o bloqueio', () => {
    const summary = validationSummary(entry({ last_validation_result: 'fail' }));
    expect(summary?.tone).toBe('warn');
    expect(summary?.label).toContain('reprovou');
  });

  it('aprovada e vigente libera a publicação', () => {
    const summary = validationSummary(
      entry({ last_validation_result: 'pass', validation_current: true })
    );
    expect(summary?.tone).toBe('ok');
  });

  it('aprovada mas com conteúdo alterado pede nova validação', () => {
    const summary = validationSummary(
      entry({ last_validation_result: 'pass', validation_current: false })
    );
    expect(summary?.tone).toBe('warn');
    expect(summary?.label).toContain('mudou depois');
  });
});

describe('failedCheckLabels', () => {
  it('lista só as checagens reprovadas, em pt-BR', () => {
    const run: SkillValidationRun = {
      id: 'r1',
      skill_id: 's1',
      version: 1,
      content_digest: 'a'.repeat(64),
      result: 'fail',
      checks: [
        { name: 'manifest_schema', pass: true, detail: 'ok' },
        { name: 'prompt_injection_scan', pass: false, detail: 'ignore_rules' }
      ],
      status_after: 'draft',
      created_at: '2026-12-19 07:00:00'
    };
    expect(failedCheckLabels(run)).toEqual([
      'Procedimento sem instruções ocultas ou de desvio'
    ]);
  });
});
