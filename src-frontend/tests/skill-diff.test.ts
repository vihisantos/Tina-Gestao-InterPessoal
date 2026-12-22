import { describe, expect, it } from 'vitest';
import { comparableSkills, diffSkillVersions, parseSkillManifest } from '../src/lib/skill-diff';
import type { SkillLibraryEntry } from '../src/lib/skills';

function entry(overrides: Partial<SkillLibraryEntry>): SkillLibraryEntry {
  return {
    skill_id: 's1',
    name: 'Atendimento',
    objective: 'Atender bem',
    company_id: 'c1',
    company_name: 'Empresa',
    version: 1,
    status: 'published',
    required_tools: [],
    manifest: JSON.stringify({ steps: ['Abrir o chamado', 'Responder ao cliente'] }),
    last_validation_result: null,
    last_validation_at: null,
    validation_current: false,
    ...overrides
  };
}

describe('diffSkillVersions', () => {
  it('versões idênticas não têm diferença', () => {
    const diff = diffSkillVersions(entry({ version: 1 }), entry({ version: 2 }));
    expect(diff.identical).toBe(true);
    expect(diff.summary).toEqual({ added: 0, removed: 0, changed: 0 });
    expect(diff.steps.map((step) => step.kind)).toEqual(['unchanged', 'unchanged']);
  });

  it('passo adicionado aparece na posição nova', () => {
    const after = entry({
      version: 2,
      manifest: JSON.stringify({
        steps: ['Abrir o chamado', 'Responder ao cliente', 'Registrar o desfecho']
      })
    });
    const diff = diffSkillVersions(entry({}), after);
    expect(diff.identical).toBe(false);
    expect(diff.steps[2]).toEqual({
      position: 3,
      kind: 'added',
      before: null,
      after: 'Registrar o desfecho'
    });
    expect(diff.summary.added).toBe(1);
  });

  it('passo removido aparece com o texto antigo', () => {
    const after = entry({ version: 2, manifest: JSON.stringify({ steps: ['Abrir o chamado'] }) });
    const diff = diffSkillVersions(entry({}), after);
    expect(diff.steps[1]).toEqual({
      position: 2,
      kind: 'removed',
      before: 'Responder ao cliente',
      after: null
    });
    expect(diff.summary.removed).toBe(1);
  });

  it('passo alterado na mesma posição mostra antes e depois', () => {
    const after = entry({
      version: 2,
      manifest: JSON.stringify({ steps: ['Abrir o chamado', 'Responder em até 1 hora'] })
    });
    const diff = diffSkillVersions(entry({}), after);
    expect(diff.steps[1].kind).toBe('changed');
    expect(diff.steps[1].before).toBe('Responder ao cliente');
    expect(diff.steps[1].after).toBe('Responder em até 1 hora');
    expect(diff.summary.changed).toBe(1);
  });

  it('ferramentas requeridas entram e saem como conjunto', () => {
    const before = entry({ required_tools: ['chat.send', 'calendar.read'] });
    const after = entry({ version: 2, required_tools: ['calendar.read', 'files.write'] });
    const diff = diffSkillVersions(before, after);
    expect(diff.requiredTools).toEqual({
      added: ['files.write'],
      removed: ['chat.send'],
      unchanged: ['calendar.read']
    });
    expect(diff.identical).toBe(false);
  });

  it('status, objetivo e escopo diferentes são sinalizados', () => {
    const after = entry({
      version: 2,
      status: 'retired',
      objective: 'Atender com SLA',
      company_name: 'Outra empresa'
    });
    const diff = diffSkillVersions(entry({}), after);
    expect(diff.status).toEqual({ changed: true, before: 'published', after: 'retired' });
    expect(diff.objective.changed).toBe(true);
    expect(diff.scope.changed).toBe(true);
    expect(diff.identical).toBe(false);
  });

  it('pré-condições e schemas do manifesto entram no diff quando existem', () => {
    const before = entry({
      manifest: JSON.stringify({
        steps: ['Abrir o chamado'],
        preconditions: ['Cliente identificado'],
        input_schema: { type: 'object', required: ['cliente'] }
      })
    });
    const after = entry({
      version: 2,
      manifest: JSON.stringify({
        steps: ['Abrir o chamado'],
        preconditions: ['Cliente identificado', 'Contrato vigente'],
        input_schema: { required: ['cliente', 'contrato'], type: 'object' }
      })
    });
    const diff = diffSkillVersions(before, after);
    expect(diff.preconditions.map((item) => item.kind)).toEqual(['unchanged', 'added']);
    expect(diff.inputSchema?.changed).toBe(true);
    expect(diff.outputSchema).toBeNull();
  });

  it('schema igual com chaves em outra ordem não é diferença', () => {
    const before = entry({
      manifest: JSON.stringify({ steps: [], output_schema: { type: 'object', title: 'Resumo' } })
    });
    const after = entry({
      version: 2,
      manifest: JSON.stringify({ steps: [], output_schema: { title: 'Resumo', type: 'object' } })
    });
    const diff = diffSkillVersions(before, after);
    expect(diff.outputSchema?.changed).toBe(false);
    expect(diff.identical).toBe(true);
  });

  it('manifesto ilegível não inventa passos', () => {
    const diff = diffSkillVersions(entry({ manifest: 'não é json' }), entry({ version: 2 }));
    expect(diff.steps.map((step) => step.kind)).toEqual(['added', 'added']);
  });
});

describe('parseSkillManifest', () => {
  it('procedure em texto único vira um passo', () => {
    expect(parseSkillManifest(JSON.stringify({ procedure: 'Faça X e depois Y' })).steps).toEqual([
      'Faça X e depois Y'
    ]);
  });
});

describe('comparableSkills', () => {
  it('só habilidades com duas ou mais versões, ordenadas', () => {
    const groups = comparableSkills([
      entry({ skill_id: 's2', name: 'Cobrança', version: 1 }),
      entry({ version: 2 }),
      entry({ version: 1 })
    ]);
    expect(groups).toHaveLength(1);
    expect(groups[0].name).toBe('Atendimento');
    expect(groups[0].versions.map((version) => version.version)).toEqual([1, 2]);
  });
});
