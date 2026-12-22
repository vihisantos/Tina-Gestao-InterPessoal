import { fireEvent, render } from '@testing-library/svelte';
import { describe, expect, it } from 'vitest';
import SkillVersionDiff from '../src/lib/components/SkillVersionDiff.svelte';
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

describe('resumo e bordas do manifesto (A2-A4)', () => {
  it('mudança só de ferramentas/status aparece em otherChanges, sem 0/0/0 enganoso', () => {
    const diff = diffSkillVersions(
      entry({ required_tools: ['chat.send'] }),
      entry({ version: 2, status: 'retired', required_tools: ['files.write'] })
    );
    expect(diff.summary).toEqual({ added: 0, removed: 0, changed: 0 });
    expect(diff.otherChanges).toEqual(['status', 'ferramentas requeridas']);
    expect(diff.identical).toBe(false);
  });

  it('passo não-texto torna o manifesto ilegível, sem filtrar em silêncio', () => {
    const manifest = JSON.stringify({ steps: ['Abrir', 42], preconditions: ['Cliente'] });
    expect(parseSkillManifest(manifest)).toEqual({
      steps: [],
      preconditions: [],
      inputSchema: null,
      outputSchema: null
    });
  });

  it('passos são aparados, brancos descartados e steps vazio não cai para procedure', () => {
    expect(
      parseSkillManifest(JSON.stringify({ steps: ['  Abrir  ', '   ', 'Responder'] })).steps
    ).toEqual(['Abrir', 'Responder']);
    expect(
      parseSkillManifest(JSON.stringify({ steps: [], procedure: 'Texto único' })).steps
    ).toEqual([]);
  });

  it('schema como texto JSON equivale ao mesmo objeto', () => {
    const before = entry({
      manifest: JSON.stringify({ steps: [], input_schema: '{"type":"object"}' })
    });
    const after = entry({
      version: 2,
      manifest: JSON.stringify({ steps: [], input_schema: { type: 'object' } })
    });
    const diff = diffSkillVersions(before, after);
    expect(diff.inputSchema?.changed).toBe(false);
    expect(diff.identical).toBe(true);
  });
});

describe('SkillVersionDiff (componente)', () => {
  const atendimentoV1 = entry({ version: 1 });
  const atendimentoV3 = entry({
    version: 3,
    manifest: JSON.stringify({ steps: ['Abrir o chamado', 'Responder em até 1 hora'] })
  });
  const cobrancaV1 = entry({ skill_id: 's2', name: 'Cobrança', version: 1 });
  const cobrancaV2 = entry({
    skill_id: 's2',
    name: 'Cobrança',
    version: 2,
    required_tools: ['files.write']
  });

  function selects(container: HTMLElement): HTMLSelectElement[] {
    return [...container.querySelectorAll('select')];
  }

  it('seletores nascem com as versões do diff exibido (A1)', () => {
    const view = render(SkillVersionDiff, {
      props: { skills: [atendimentoV1, atendimentoV3, cobrancaV1, cobrancaV2] }
    });
    const [skill, before, after] = selects(view.container);
    expect(skill.value).toBe('s1');
    expect(before.value).toBe('1');
    expect(before.selectedIndex).toBeGreaterThanOrEqual(0);
    expect(after.value).toBe('3');
    expect(after.selectedIndex).toBeGreaterThanOrEqual(0);
    expect(view.getByRole('status').textContent).toContain('Da versão 1 para a 3');
  });

  it('trocar de habilidade sincroniza os seletores e o resumo (A1/A2)', async () => {
    const view = render(SkillVersionDiff, {
      props: { skills: [atendimentoV1, atendimentoV3, cobrancaV1, cobrancaV2] }
    });
    await fireEvent.change(selects(view.container)[0], { target: { value: 's2' } });
    const [, before, after] = selects(view.container);
    expect(before.value).toBe('1');
    expect(after.value).toBe('2');
    const status = view.getByRole('status').textContent ?? '';
    expect(status).toContain('Da versão 1 para a 2');
    // Só ferramentas mudaram: resumo nomeia a mudança, sem 0/0/0.
    expect(status).toContain('mudou: ferramentas requeridas');
    expect(status).not.toContain('0 item');
  });

  it('recarregamento sem a versão selecionada mostra o fallback do diff (A1)', async () => {
    const view = render(SkillVersionDiff, {
      props: { skills: [atendimentoV1, atendimentoV3] }
    });
    await fireEvent.change(selects(view.container)[1], { target: { value: '3' } });
    expect(selects(view.container)[1].value).toBe('3');
    const atendimentoV2 = entry({ version: 2 });
    await view.rerender({ skills: [atendimentoV1, atendimentoV2] });
    const [, before, after] = selects(view.container);
    expect(before.value).toBe('1');
    expect(after.value).toBe('2');
    expect(view.getByRole('status').textContent).toContain('versões 1 e 2 são idênticas');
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
