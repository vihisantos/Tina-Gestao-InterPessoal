import { fireEvent, render } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import SkillLibrary from '../src/lib/components/SkillLibrary.svelte';
import { buildManifest, nextTransition, type SkillLibraryEntry } from '../src/lib/skills';

const published: SkillLibraryEntry = {
  skill_id: 'skill-1',
  name: 'Atendimento padronizado',
  objective: 'Atender clientes com o procedimento aprovado',
  company_id: 'co-1',
  company_name: 'Empresa A',
  version: 2,
  status: 'published',
  required_tools: ['list_positions'],
  manifest: '{"steps":["cumprimentar","registrar"],"required_tools":["list_positions"]}'
};

const draft: SkillLibraryEntry = {
  ...published,
  skill_id: 'skill-2',
  name: 'Procedimento em rascunho',
  version: 1,
  status: 'draft',
  required_tools: [],
  manifest: '{"steps":["passo em revisão"]}'
};

describe('SkillLibrary', () => {
  it('mostra versões com estado, escopo e ferramentas requeridas', () => {
    const view = render(SkillLibrary, { props: { skills: [published, draft] } });
    expect(view.getByText('Atendimento padronizado')).toBeTruthy();
    expect(view.getAllByText('Publicada').length).toBeGreaterThan(0);
    expect(view.getAllByText('Rascunho').length).toBeGreaterThan(0);
    expect(view.getByText(/Empresa A · Versão 2/)).toBeTruthy();
    expect(view.getByText(/Ferramentas requeridas: list_positions/)).toBeTruthy();
    expect(view.getByText(/não concede permissões/i)).toBeTruthy();
  });

  it('oferece vínculo só para versão publicada e com funcionário selecionado', async () => {
    const onassign = vi.fn();
    const view = render(SkillLibrary, {
      props: { skills: [published, draft], employeeSelected: false, onassign }
    });
    const assignButton = view.getByRole('button', { name: 'Vincular ao funcionário' });
    expect((assignButton as HTMLButtonElement).disabled).toBe(true);
    expect(view.getByText(/Selecione um funcionário/)).toBeTruthy();

    await view.rerender({ skills: [published, draft], employeeSelected: true, onassign });
    await fireEvent.click(view.getByRole('button', { name: 'Vincular ao funcionário' }));
    expect(onassign).toHaveBeenCalledWith(published);
  });

  it('avança o ciclo de vida apenas na ordem válida', async () => {
    const ontransition = vi.fn();
    const view = render(SkillLibrary, {
      props: { skills: [published, draft], ontransition }
    });
    await fireEvent.click(view.getByRole('button', { name: 'Validar versão' }));
    expect(ontransition).toHaveBeenCalledWith(draft, 'validated');
    await fireEvent.click(view.getByRole('button', { name: 'Descontinuar versão' }));
    expect(ontransition).toHaveBeenCalledWith(published, 'retired');
  });

  it('filtra por texto e status', async () => {
    const view = render(SkillLibrary, { props: { skills: [published, draft] } });
    await fireEvent.input(view.getByLabelText('Buscar'), { target: { value: 'rascunho' } });
    expect(view.queryByText('Atendimento padronizado')).toBeNull();
    expect(view.getByText('Procedimento em rascunho')).toBeTruthy();
  });
});

describe('skills helpers', () => {
  it('monta o manifesto com passos e ferramentas requeridas', () => {
    expect(buildManifest('passo um\n\npasso dois', ['list_positions'])).toBe(
      '{"steps":["passo um","passo dois"],"required_tools":["list_positions"]}'
    );
    expect(buildManifest('passo único', [])).toBe('{"steps":["passo único"]}');
  });

  it('não oferece transição após descontinuar', () => {
    expect(nextTransition('draft')?.target).toBe('validated');
    expect(nextTransition('validated')?.target).toBe('published');
    expect(nextTransition('published')?.target).toBe('retired');
    expect(nextTransition('retired')).toBeNull();
  });
});
