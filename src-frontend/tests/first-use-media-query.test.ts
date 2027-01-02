import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

// Guarda da compactação do primeiro uso em janela estreita E baixa
// (menor M2 da auditoria da PR #253, Refs #187).
//
// A PR #253 adicionou CSS puro: uma media query
// `(max-width: 640px) and (max-height: 760px)` que compacta
// cabeçalho, espaçamentos e barra de ações para sobrar altura de
// conteúdo visível acima da barra em telas como 320x640. Sem guarda,
// remover a media query, perder um dos dois limites ou mover uma
// regra de compactação para fora dela regrediria em silêncio: ou a
// faixa de conteúdo volta a encolher no estreito+baixo, ou a
// compactação vaza para desktop largo / janela alta.
//
// jsdom não avalia media query nem layout, então este teste lê o
// <style> do componente e interpreta a estrutura do CSS (blocos por
// balanceamento de chaves, comentários removidos, espaços
// normalizados). Ele guarda a presença e o confinamento de TODAS as
// declarações do bloco compacto (menor M1 da auditoria da PR #255:
// antes só 17 de 33 eram guardadas), não o resultado visual:
// geometria e aparência seguem cobertas pelas capturas e testes de
// fluxo do primeiro uso.
//
// As declarações de cada regra são preservadas como lista ordenada,
// sem colapsar duplicatas (menor M1 da auditoria da PR #256): repetir
// a mesma propriedade dentro da mesma regra falha, mesmo se o valor
// final for o guardado. A guarda vale para todo o CSS analisado
// aqui — topo e todas as media queries, não só o bloco compacto
// (limite registrado na auditoria da PR #258). Hoje nenhuma regra
// analisada tem duplicata legítima intencional (fallback de valor,
// por exemplo), então não há allowlist: duplicata futura falha e
// exige decisão consciente. A guarda também entra em @keyframes
// (no topo ou aninhado em media query, menor M1 da auditoria da
// PR #261): repetir a mesma propriedade no mesmo bloco de keyframe
// (ex.: dois `transform` em `0%,100%`) falha nomeando escopo, nome
// do keyframes, seletor do bloco e propriedade.
//
// At-rule com bloco fora dos níveis analisados não é mais pulada
// em silêncio (menor M1 da auditoria da PR #262): qualquer bloco
// cujo prelúdio comece com `@` e não seja @media no topo nem
// @keyframes no topo ou aninhado em media query — ex.: @supports,
// @font-face, @layer, @container, @media dentro de @media ou
// @media/@keyframes dentro de @keyframes — faz o teste falhar
// nomeando o escopo e o prelúdio, para a cobertura não encolher
// sem ninguém ver. Não há allowlist: hoje o CSS real só tem
// @media e @keyframes (conferido), então at-rule nova exige
// decisão consciente de estender a análise, não um passe livre.
//
// Limites honestos da guarda de at-rules: ela cobre os níveis
// estruturais que o parser enxerga (topo do CSS, corpo de cada
// @media e contêiner de cada @keyframes). At-rule sem bloco,
// terminada em `;` (ex.: @import), e at-rule aninhada dentro do
// corpo de declarações de uma regra comum ou de um bloco de
// keyframe seguem fora da análise — se uma dessas formas entrar,
// esta lista de limites precisa ser revista no mesmo PR.
//
// Limites honestos (menores M2/M3/M4 da auditoria da #255, mantidos):
// o vazamento só é detectado na forma exata seletor+propriedade+
// valor; o parser é estrutural, sem modelar cascata nem
// especificidade entre regras; e valores equivalentes escritos de
// outro jeito (ex.: `.55rem` vs `0.55rem`, `!important`) quebram o
// teste por desenho — mudar tamanho de propósito exige atualizar
// esta lista no mesmo PR, com evidência visual nova.

const componentPath = join(
  dirname(fileURLToPath(import.meta.url)),
  '..',
  'src',
  'lib',
  'components',
  'FirstUseGuide.svelte'
);

type CssDeclaration = {
  property: string;
  value: string;
};

type CssRule = {
  selector: string;
  /** Lista ordenada, com duplicatas preservadas (sem colapso por propriedade). */
  declarations: CssDeclaration[];
};

type UnknownAtRule = {
  /** Onde ela apareceu: `topo do CSS`, o rótulo da media ou `... @keyframes <nome>`. */
  scope: string;
  /** Prelúdio normalizado, como escrito (ex.: `@supports (display: grid)`). */
  prelude: string;
};

type KeyframesBlock = {
  /** Nome da animação (ex.: `float`). */
  name: string;
  /** Onde o @keyframes vive: `topo do CSS` ou o rótulo da media query. */
  scope: string;
  /** Blocos de keyframe como regras: seletor é `0%,100%`, `50%`, `from` etc. */
  rules: CssRule[];
  /** Blocos com prelúdio `@...` dentro do contêiner (não analisados). */
  unknownAtRules: UnknownAtRule[];
};

type MediaBlock = {
  /** Condições entre parênteses, normalizadas (ex.: `max-width:640px`). */
  conditions: string[];
  /** Texto entre as condições, normalizado (esperado: só `and`). */
  joiners: string[];
  rules: CssRule[];
  /** @keyframes aninhados nesta media query. */
  keyframes: KeyframesBlock[];
  /** Blocos com prelúdio `@...` que não são @keyframes (não analisados). */
  unknownAtRules: UnknownAtRule[];
};

function normalizeWhitespace(text: string): string {
  return text.replace(/\s+/g, ' ').trim();
}

function normalizeSelector(selector: string): string {
  return normalizeWhitespace(selector)
    .replace(/\s*,\s*/g, ',')
    .replace(/\s*([>+~])\s*/g, '$1');
}

function normalizeValue(value: string): string {
  return normalizeWhitespace(value).replace(/\s*,\s*/g, ',');
}

/** Remove comentários CSS sem tocar em textos entre aspas. */
function stripComments(css: string): string {
  let out = '';
  let quote: string | null = null;
  for (let i = 0; i < css.length; i += 1) {
    const ch = css[i];
    if (quote) {
      out += ch;
      if (ch === '\\') {
        out += css[i + 1] ?? '';
        i += 1;
      } else if (ch === quote) {
        quote = null;
      }
    } else if (ch === "'" || ch === '"') {
      quote = ch;
      out += ch;
    } else if (ch === '/' && css[i + 1] === '*') {
      const end = css.indexOf('*/', i + 2);
      if (end === -1) throw new Error('comentário CSS sem fechamento no FirstUseGuide');
      i = end + 1;
      out += ' ';
    } else {
      out += ch;
    }
  }
  return out;
}

/**
 * Divide um trecho de CSS em blocos de primeiro nível
 * (`prelúdio { corpo }`), respeitando chaves aninhadas e aspas.
 */
function splitBlocks(css: string): { prelude: string; body: string }[] {
  const blocks: { prelude: string; body: string }[] = [];
  let i = 0;
  while (i < css.length) {
    // Pula espaços e declarações soltas terminadas em `;` (ex.: @import).
    while (i < css.length && /[\s;]/.test(css[i])) i += 1;
    if (i >= css.length) break;

    let prelude = '';
    let quote: string | null = null;
    while (i < css.length && css[i] !== '{') {
      const ch = css[i];
      if (quote) {
        if (ch === '\\') {
          prelude += ch + (css[i + 1] ?? '');
          i += 2;
          continue;
        }
        if (ch === quote) quote = null;
      } else if (ch === "'" || ch === '"') {
        quote = ch;
      }
      prelude += ch;
      i += 1;
    }
    if (i >= css.length) {
      throw new Error(`bloco CSS sem corpo: ${normalizeWhitespace(prelude)}`);
    }
    i += 1; // consome '{'

    let depth = 1;
    let body = '';
    quote = null;
    while (i < css.length && depth > 0) {
      const ch = css[i];
      if (quote) {
        body += ch;
        if (ch === '\\') {
          body += css[i + 1] ?? '';
          i += 2;
          continue;
        }
        if (ch === quote) quote = null;
        i += 1;
        continue;
      }
      if (ch === "'" || ch === '"') quote = ch;
      else if (ch === '{') depth += 1;
      else if (ch === '}') {
        depth -= 1;
        if (depth === 0) {
          i += 1;
          break;
        }
      }
      body += ch;
      i += 1;
    }
    if (depth !== 0) {
      throw new Error(`bloco CSS sem fechamento: ${normalizeWhitespace(prelude)}`);
    }
    blocks.push({ prelude: normalizeWhitespace(prelude), body });
  }
  return blocks;
}

function parseDeclarations(body: string): CssDeclaration[] {
  const declarations: CssDeclaration[] = [];
  for (const part of body.split(';')) {
    const colon = part.indexOf(':');
    if (colon === -1) continue;
    const property = part.slice(0, colon).trim().toLowerCase();
    const value = normalizeValue(part.slice(colon + 1));
    if (property && value) declarations.push({ property, value });
  }
  return declarations;
}

function mediaLabel(conditions: string[]): string {
  return conditions.length > 0
    ? `@media ${conditions.map((condition) => `(${condition})`).join(' and ')}`
    : '@media';
}

function isKeyframes(prelude: string): boolean {
  return /^@(-[a-z]+-)?keyframes\b/i.test(prelude);
}

function parseKeyframes(prelude: string, body: string, scope: string): KeyframesBlock {
  const name = normalizeWhitespace(prelude.replace(/^@(-[a-z]+-)?keyframes\b/i, ''));
  const rules: CssRule[] = [];
  const unknownAtRules: UnknownAtRule[] = [];
  for (const block of splitBlocks(body)) {
    if (block.prelude.startsWith('@')) {
      // At-rule dentro de @keyframes não é analisada: registra para
      // o teste falhar nomeando escopo e prelúdio, sem pular calado.
      unknownAtRules.push({
        scope: `${scope} @keyframes ${name}`,
        prelude: block.prelude
      });
      continue;
    }
    rules.push({
      selector: normalizeSelector(block.prelude),
      declarations: parseDeclarations(block.body)
    });
  }
  return { name, scope, rules, unknownAtRules };
}

function parseMedia(prelude: string, body: string): MediaBlock {
  const query = prelude.replace(/^@media\b/i, '').trim();
  const conditions: string[] = [];
  const joiners: string[] = [];
  let rest = query;
  for (;;) {
    const open = rest.indexOf('(');
    if (open === -1) {
      const tail = normalizeWhitespace(rest);
      if (tail) joiners.push(tail);
      break;
    }
    const before = normalizeWhitespace(rest.slice(0, open));
    if (before) joiners.push(before);
    const close = rest.indexOf(')', open);
    if (close === -1) throw new Error(`media query sem fechamento: ${prelude}`);
    conditions.push(
      normalizeWhitespace(rest.slice(open + 1, close)).replace(/\s*:\s*/g, ':')
    );
    rest = rest.slice(close + 1);
  }

  const rules: CssRule[] = [];
  const keyframes: KeyframesBlock[] = [];
  const unknownAtRules: UnknownAtRule[] = [];
  for (const block of splitBlocks(body)) {
    if (isKeyframes(block.prelude)) {
      // @keyframes aninhado entra na guarda de duplicata, com o
      // escopo da media query que o contém.
      keyframes.push(parseKeyframes(block.prelude, block.body, mediaLabel(conditions)));
    } else if (block.prelude.startsWith('@')) {
      // At-rule aninhada que não é @keyframes (inclusive @media
      // dentro de @media) não é analisada: registra para o teste
      // falhar nomeando escopo e prelúdio, sem pular calado.
      unknownAtRules.push({ scope: mediaLabel(conditions), prelude: block.prelude });
    } else {
      rules.push({
        selector: normalizeSelector(block.prelude),
        declarations: parseDeclarations(block.body)
      });
    }
  }
  return { conditions, joiners, rules, keyframes, unknownAtRules };
}

function parseStyle(): {
  topLevelRules: CssRule[];
  mediaBlocks: MediaBlock[];
  keyframeBlocks: KeyframesBlock[];
  unknownAtRules: UnknownAtRule[];
} {
  const source = readFileSync(componentPath, 'utf8');
  const styleMatch = source.match(/<style[^>]*>([\s\S]*?)<\/style>/);
  if (!styleMatch) throw new Error('FirstUseGuide.svelte sem bloco <style>');
  const css = stripComments(styleMatch[1]);

  const topLevelRules: CssRule[] = [];
  const mediaBlocks: MediaBlock[] = [];
  const topLevelKeyframes: KeyframesBlock[] = [];
  const topLevelUnknownAtRules: UnknownAtRule[] = [];
  for (const block of splitBlocks(css)) {
    if (/^@media\b/i.test(block.prelude)) {
      mediaBlocks.push(parseMedia(block.prelude, block.body));
    } else if (isKeyframes(block.prelude)) {
      topLevelKeyframes.push(parseKeyframes(block.prelude, block.body, 'topo do CSS'));
    } else if (block.prelude.startsWith('@')) {
      // At-rule de topo que não é @media nem @keyframes não é
      // analisada: registra para o teste falhar nomeando o
      // prelúdio, sem pular calado.
      topLevelUnknownAtRules.push({ scope: 'topo do CSS', prelude: block.prelude });
    } else {
      topLevelRules.push({
        selector: normalizeSelector(block.prelude),
        declarations: parseDeclarations(block.body)
      });
    }
  }
  const keyframeBlocks = [
    ...topLevelKeyframes,
    ...mediaBlocks.flatMap((block) => block.keyframes)
  ];
  return {
    topLevelRules,
    mediaBlocks,
    keyframeBlocks,
    unknownAtRules: [
      ...topLevelUnknownAtRules,
      ...mediaBlocks.flatMap((block) => block.unknownAtRules),
      ...keyframeBlocks.flatMap((block) => block.unknownAtRules)
    ]
  };
}

const { topLevelRules, mediaBlocks, keyframeBlocks, unknownAtRules } = parseStyle();

const WIDTH_LIMIT = 'max-width:640px';
const HEIGHT_LIMIT = 'max-height:760px';

/** A media query estreita+baixa: os dois limites juntos, ligados por `and`. */
function compactBlocks(): MediaBlock[] {
  return mediaBlocks.filter(
    (block) =>
      block.conditions.length === 2 &&
      block.conditions.includes(WIDTH_LIMIT) &&
      block.conditions.includes(HEIGHT_LIMIT) &&
      block.joiners.length === 1 &&
      block.joiners[0].toLowerCase() === 'and'
  );
}

/**
 * Todas as declarações do bloco compacto, na ordem em que aparecem
 * em FirstUseGuide.svelte (33 no total). Nenhuma delas existe fora
 * do bloco na forma exata seletor+propriedade+valor — conferido
 * contra o CSS base e as outras media queries; fora do bloco os
 * mesmos seletores têm valores próprios diferentes. Se uma sair da
 * media query, mudar de valor ou uma declaração nova entrar no
 * bloco sem entrar aqui, este teste falha e a mudança precisa ser
 * consciente, com evidência visual nova.
 */
const COMPACT_DECLARATIONS: { selector: string; property: string; value: string }[] = [
  { selector: '.panel', property: 'gap', value: '0.55rem' },
  { selector: '.panel', property: 'padding', value: '0.7rem 0.9rem 0.6rem' },
  { selector: 'header', property: 'gap', value: '0.3rem' },
  { selector: '.mascot', property: 'width', value: '2.4rem' },
  { selector: '.mascot', property: 'height', value: '2.4rem' },
  { selector: 'h1', property: 'font-size', value: '1.12rem' },
  { selector: 'h1', property: 'line-height', value: '1.25' },
  { selector: '.intro', property: 'font-size', value: '0.86rem' },
  { selector: '.intro', property: 'line-height', value: '1.4' },
  { selector: '.steps', property: 'margin-top', value: '0.25rem' },
  { selector: '.steps', property: 'gap', value: '0.3rem 0.55rem' },
  { selector: '.steps li', property: 'gap', value: '0.3rem' },
  { selector: '.steps li', property: 'font-size', value: '0.78rem' },
  { selector: '.step-dot', property: 'width', value: '1.15rem' },
  { selector: '.step-dot', property: 'height', value: '1.15rem' },
  { selector: '.step-dot', property: 'font-size', value: '0.68rem' },
  { selector: 'section', property: 'gap', value: '0.65rem' },
  { selector: 'h2', property: 'font-size', value: '1.05rem' },
  { selector: 'section p', property: 'line-height', value: '1.45' },
  { selector: 'form', property: 'gap', value: '0.65rem' },
  { selector: 'fieldset', property: 'padding', value: '0.6rem 0.75rem' },
  { selector: 'fieldset', property: 'gap', value: '0.45rem 1rem' },
  { selector: '.field', property: 'gap', value: '0.3rem' },
  { selector: '.field input,.field textarea', property: 'padding', value: '0.55rem 0.7rem' },
  { selector: '.recommendation', property: 'padding', value: '0.7rem' },
  { selector: '.actions', property: 'gap', value: '0.4rem' },
  { selector: '.actions', property: 'padding-block', value: '0.5rem 0.15rem' },
  { selector: '.primary,.secondary,.ghost', property: 'padding', value: '0.55rem 1rem' },
  { selector: '.main-actions::before', property: 'height', value: '1.75rem' },
  { selector: '.main-actions::after', property: 'padding', value: '0.18rem 0.6rem' },
  { selector: '.main-actions::after', property: 'font-size', value: '0.74rem' },
  { selector: 'footer', property: 'padding-top', value: '0.35rem' },
  { selector: '.ghost.small', property: 'padding', value: '0.25rem 0.5rem' }
];

function hasDeclaration(
  rules: CssRule[],
  selector: string,
  property: string,
  value: string
): boolean {
  return rules.some(
    (rule) =>
      rule.selector === selector &&
      rule.declarations.some(
        (declaration) => declaration.property === property && declaration.value === value
      )
  );
}

describe('primeiro uso: compactação em janela estreita e baixa', () => {
  it('a media query exige largura e altura pequenas ao mesmo tempo', () => {
    // Exatamente um bloco com os dois limites ligados por `and`:
    // desktop largo (1280x600) e janela estreita mas alta (320x844)
    // ficam fora por construção.
    expect(compactBlocks()).toHaveLength(1);

    // Nenhum outro bloco pode usar um dos limites sozinho para
    // compactar: limite de altura sem o de largura (ou o de largura
    // combinado com outra condição) vazaria para fora do estreito+baixo.
    for (const block of mediaBlocks) {
      if (block.conditions.includes(HEIGHT_LIMIT)) {
        expect(block.conditions).toContain(WIDTH_LIMIT);
        expect(block.joiners.map((joiner) => joiner.toLowerCase())).toEqual(['and']);
      }
    }
  });

  it('todas as declarações de compactação estão dentro da media query', () => {
    const [compact] = compactBlocks();
    expect(compact, 'media query (max-width: 640px) and (max-height: 760px)').toBeDefined();
    for (const { selector, property, value } of COMPACT_DECLARATIONS) {
      expect(
        hasDeclaration(compact.rules, selector, property, value),
        `${selector} { ${property}: ${value} } dentro da media query estreita+baixa`
      ).toBe(true);
    }

    // Completude: o bloco não pode ter declaração fora da lista
    // acima (nem a lista pode guardar declaração que saiu do bloco).
    // Declaração nova no bloco exige entrar na lista no mesmo PR.
    const inBlock = compact.rules
      .flatMap((rule) =>
        rule.declarations.map(
          ({ property, value }) => `${rule.selector} { ${property}: ${value} }`
        )
      )
      .sort();
    const guarded = COMPACT_DECLARATIONS.map(
      ({ selector, property, value }) => `${selector} { ${property}: ${value} }`
    ).sort();
    expect(inBlock).toEqual(guarded);
  });

  it('nenhuma regra do primeiro uso repete a mesma propriedade', () => {
    // Duplicata dentro da mesma regra não pode colapsar: a lista
    // ordenada preserva as duas. Vale para todo o CSS analisado —
    // topo, todas as media queries (incluindo o bloco compacto,
    // onde a completude acima também falha) e os blocos de
    // @keyframes, no topo ou aninhados em media query — e mesmo se
    // o valor final for o guardado. Sem allowlist: hoje não há
    // duplicata legítima intencional (fallback) em nenhuma regra
    // ou bloco de keyframe analisado.
    const repeatedIn = (scope: string, rules: CssRule[]): string[] =>
      rules.flatMap((rule) => {
        const seen = new Set<string>();
        const repeated: string[] = [];
        for (const { property } of rule.declarations) {
          if (seen.has(property)) repeated.push(`${scope}: ${rule.selector} { ${property} }`);
          seen.add(property);
        }
        return repeated;
      });

    expect(topLevelRules.length).toBeGreaterThan(0);
    expect(mediaBlocks.length).toBeGreaterThan(0);

    // Sanidade anti-vazio dos keyframes: o @keyframes real do
    // componente precisa ter sido encontrado e analisado, senão a
    // guarda abaixo passaria por não enxergar nada.
    expect(keyframeBlocks.length).toBeGreaterThan(0);
    expect(keyframeBlocks.map((block) => block.name)).toContain('float');
    const float = keyframeBlocks.find((block) => block.name === 'float');
    expect(float?.rules.length).toBeGreaterThan(0);
    expect(
      float?.rules.reduce((total, rule) => total + rule.declarations.length, 0)
    ).toBeGreaterThan(0);

    const duplicates = [
      ...repeatedIn('topo do CSS', topLevelRules),
      ...mediaBlocks.flatMap((block) => repeatedIn(mediaLabel(block.conditions), block.rules)),
      ...keyframeBlocks.flatMap((block) =>
        repeatedIn(`${block.scope} @keyframes ${block.name}`, block.rules)
      )
    ];
    expect(duplicates).toEqual([]);
  });

  it('nenhuma at-rule com bloco fora da análise é ignorada em silêncio', () => {
    // Sanidade anti-vazio: o parser precisa ter enxergado o CSS
    // real (regras de topo, media queries e o @keyframes float),
    // senão a lista vazia abaixo passaria por não enxergar nada.
    expect(topLevelRules.length).toBeGreaterThan(0);
    expect(mediaBlocks.length).toBeGreaterThan(0);
    expect(keyframeBlocks.map((block) => block.name)).toContain('float');

    // Sem allowlist: at-rule nova com bloco (ex.: @supports no
    // topo, @container dentro de media, @media dentro de
    // @keyframes) falha nomeando escopo e prelúdio, e exige
    // estender a análise de propósito em vez de encolher a
    // cobertura em silêncio.
    expect(
      unknownAtRules.map((atRule) => `${atRule.scope}: ${atRule.prelude}`)
    ).toEqual([]);
  });

  it('nenhuma regra de compactação vaza para fora da media query', () => {
    const [compact] = compactBlocks();
    const outsideRules = [
      ...topLevelRules,
      ...mediaBlocks.filter((block) => block !== compact).flatMap((block) => block.rules)
    ];
    for (const { selector, property, value } of COMPACT_DECLARATIONS) {
      expect(
        hasDeclaration(outsideRules, selector, property, value),
        `${selector} { ${property}: ${value} } fora da media query vazaria para desktop/janela alta`
      ).toBe(false);
    }
  });

  it('os tamanhos de desktop seguem valendo fora da media query', () => {
    // A compactação é exceção confinada, não substitui a base:
    // mascote, título e barra mantêm o tamanho normal no topo do CSS.
    expect(hasDeclaration(topLevelRules, '.mascot', 'width', '4.5rem')).toBe(true);
    expect(hasDeclaration(topLevelRules, '.mascot', 'height', '4.5rem')).toBe(true);
    expect(hasDeclaration(topLevelRules, 'h1', 'font-size', '1.6rem')).toBe(true);
    expect(hasDeclaration(topLevelRules, '.actions', 'padding-block', '0.8rem 0.25rem')).toBe(
      true
    );
    expect(
      hasDeclaration(topLevelRules, '.primary,.secondary,.ghost', 'padding', '0.75rem 1.4rem')
    ).toBe(true);
  });
});
