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
// At-rule fora dos níveis analisados não é pulada em silêncio
// (menor M1 das auditorias das PRs #262 e #264): qualquer bloco
// cujo prelúdio comece com `@` e não seja @media no topo nem
// @keyframes no topo ou aninhado em media query — ex.: @supports,
// @font-face, @layer, @container, @media dentro de @media ou
// @media/@keyframes dentro de @keyframes — faz o teste falhar
// nomeando o escopo e o prelúdio, para a cobertura não encolher
// sem ninguém ver. O mesmo vale para at-rule sem bloco terminada
// em `;` (ex.: @import no topo, dentro de @media ou dentro do
// contêiner de @keyframes) e para at-rule aninhada dentro do
// corpo de declarações de uma regra comum ou de um bloco de
// keyframe, com bloco, terminada em `;` ou no fim do corpo sem
// `;` — nesses casos o escopo nomeia também o seletor da regra
// ou do bloco de keyframe que a contém. Construto sem `@` que o
// parser também não analisa nesses lugares (declaração solta
// terminada em `;` em nível estrutural, regra aninhada sem `@`
// no corpo de declarações, trecho do corpo que não é declaração)
// falha do mesmo jeito, para o scanner não criar um silêncio
// novo ao separar esses trechos das declarações analisadas.
// Não há allowlist: hoje o CSS real só tem @media e @keyframes
// (conferido), então at-rule nova exige decisão consciente de
// estender a análise, não um passe livre.
//
// Limites honestos da guarda de at-rules: dentro de um construto
// já registrado como não analisado, só o construto externo é
// nomeado (o teste já falha por ele); `@` dentro de texto entre
// aspas ou entre parênteses é valor de declaração (ex.:
// `content: "@media"`, `url(...)`), não at-rule, e não conta; o
// valor de uma custom property (`--x: ...`, inclusive com bloco
// `{...}` no valor) é fluxo de tokens e não é analisado como
// regra; e at-rule sem bloco e sem `;` no fim de um nível
// estrutural faz o parser lançar erro nomeando o prelúdio, em
// vez de passar. O parser segue estrutural: ele não valida a
// semântica do CSS além de separar e nomear esses construtos.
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

type UnanalyzedConstruct = {
  /**
   * Onde ele apareceu: `topo do CSS`, o rótulo da media,
   * `... @keyframes <nome>` e, dentro de corpo de declarações,
   * o seletor da regra ou do bloco de keyframe que o contém.
   */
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
  /** Construtos não analisados no contêiner ou nos corpos dos blocos. */
  unanalyzed: UnanalyzedConstruct[];
};

type MediaBlock = {
  /** Condições entre parênteses, normalizadas (ex.: `max-width:640px`). */
  conditions: string[];
  /** Texto entre as condições, normalizado (esperado: só `and`). */
  joiners: string[];
  rules: CssRule[];
  /** @keyframes aninhados nesta media query. */
  keyframes: KeyframesBlock[];
  /** Construtos não analisados na media ou nos corpos das regras. */
  unanalyzed: UnanalyzedConstruct[];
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

type CssChunk =
  | { kind: 'block'; prelude: string; body: string }
  | { kind: 'statement'; prelude: string };

/**
 * Divide um trecho de CSS em construtos de primeiro nível:
 * blocos (`prelúdio { corpo }`) e declarações soltas terminadas
 * em `;` sem bloco (ex.: `@import "...";`), respeitando chaves
 * aninhadas, aspas, escapes e parênteses/colchetes (um `;` dentro
 * de `url(...)` ou de texto entre aspas não termina o prelúdio).
 * Quem chama decide o que fazer com cada construto — nada é
 * pulado aqui, para at-rule sem bloco não passar em silêncio nem
 * grudar no prelúdio do bloco seguinte.
 */
function splitBlocks(css: string): CssChunk[] {
  const chunks: CssChunk[] = [];
  let i = 0;
  while (i < css.length) {
    // Pula espaços e `;` soltos (declaração vazia não é construto).
    while (i < css.length && /[\s;]/.test(css[i])) i += 1;
    if (i >= css.length) break;

    let prelude = '';
    let quote: string | null = null;
    let parenDepth = 0;
    let bracketDepth = 0;
    let terminator: '{' | ';' | null = null;
    while (i < css.length) {
      const ch = css[i];
      if (quote) {
        prelude += ch;
        if (ch === '\\') {
          prelude += css[i + 1] ?? '';
          i += 2;
          continue;
        }
        if (ch === quote) quote = null;
        i += 1;
        continue;
      }
      if (ch === '\\') {
        // Escape fora de aspas (ex.: `\;` num seletor): os dois
        // caracteres fazem parte do prelúdio, sem terminar nada.
        prelude += ch + (css[i + 1] ?? '');
        i += 2;
        continue;
      }
      if (ch === "'" || ch === '"') quote = ch;
      else if (ch === '(') parenDepth += 1;
      else if (ch === ')') parenDepth = Math.max(0, parenDepth - 1);
      else if (ch === '[') bracketDepth += 1;
      else if (ch === ']') bracketDepth = Math.max(0, bracketDepth - 1);
      else if (parenDepth === 0 && bracketDepth === 0 && (ch === '{' || ch === ';')) {
        terminator = ch;
        i += 1;
        break;
      }
      prelude += ch;
      i += 1;
    }
    if (terminator === null) {
      // Prelúdio sem bloco e sem `;` no fim do trecho (ex.:
      // `@import "..."` sem `;`): erro nomeando o prelúdio, em
      // vez de descartar o resto em silêncio.
      throw new Error(`bloco CSS sem corpo: ${normalizeWhitespace(prelude)}`);
    }
    if (terminator === ';') {
      const statement = normalizeWhitespace(prelude);
      if (statement) chunks.push({ kind: 'statement', prelude: statement });
      continue;
    }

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
      if (ch === '\\') {
        body += ch + (css[i + 1] ?? '');
        i += 2;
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
    chunks.push({ kind: 'block', prelude: normalizeWhitespace(prelude), body });
  }
  return chunks;
}

/**
 * Lê as declarações do corpo de uma regra comum ou de um bloco
 * de keyframe, separando o que não é declaração analisada:
 * at-rule aninhada no corpo (com bloco, terminada em `;` ou no
 * fim do corpo sem `;`), regra aninhada sem `@` e trecho que não
 * tem forma de declaração voltam em `unanalyzed`, nomeando o
 * escopo recebido (que inclui o seletor da regra/bloco) e o
 * prelúdio, para o teste falhar em vez de pular em silêncio.
 * `;` e `{` dentro de aspas ou parênteses são valor, não
 * separador; o bloco no valor de uma custom property
 * (`--x: {...}`) faz parte da declaração e não é analisado.
 */
function parseDeclarations(
  body: string,
  scope: string
): { declarations: CssDeclaration[]; unanalyzed: UnanalyzedConstruct[] } {
  const declarations: CssDeclaration[] = [];
  const unanalyzed: UnanalyzedConstruct[] = [];

  const finishSegment = (segment: string): void => {
    const text = segment.trim();
    if (!text) return;
    if (text.startsWith('@')) {
      // At-rule sem bloco dentro do corpo (ex.: `@import "...";`
      // ou `@charset "utf-8"` no fim do corpo, sem `;`).
      unanalyzed.push({ scope, prelude: normalizeWhitespace(text) });
      return;
    }
    const colon = text.indexOf(':');
    const property = colon === -1 ? '' : text.slice(0, colon).trim().toLowerCase();
    const value = colon === -1 ? '' : normalizeValue(text.slice(colon + 1));
    if (!/^(--|-)?[a-z_][\w-]*$/i.test(property) || !value) {
      // Trecho que não é declaração (sem `:`, propriedade com
      // espaço ou valor vazio): não some em silêncio.
      unanalyzed.push({ scope, prelude: normalizeWhitespace(text) });
      return;
    }
    declarations.push({ property, value });
  };

  let segment = '';
  let quote: string | null = null;
  let parenDepth = 0;
  let bracketDepth = 0;
  let i = 0;
  while (i < body.length) {
    const ch = body[i];
    if (quote) {
      segment += ch;
      if (ch === '\\') {
        segment += body[i + 1] ?? '';
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
      i += 1;
      continue;
    }
    if (ch === '\\') {
      segment += ch + (body[i + 1] ?? '');
      i += 2;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      segment += ch;
      i += 1;
      continue;
    }
    if (ch === '(') parenDepth += 1;
    else if (ch === ')') parenDepth = Math.max(0, parenDepth - 1);
    else if (ch === '[') bracketDepth += 1;
    else if (ch === ']') bracketDepth = Math.max(0, bracketDepth - 1);
    else if (parenDepth === 0 && bracketDepth === 0 && ch === ';') {
      finishSegment(segment);
      segment = '';
      i += 1;
      continue;
    } else if (parenDepth === 0 && bracketDepth === 0 && ch === '{') {
      // Bloco aninhado dentro do corpo: consome o bloco inteiro
      // (balanceando chaves e aspas) sem misturar o conteúdo dele
      // nas declarações da regra que o contém.
      let depth = 1;
      let nestedBody = '';
      let nestedQuote: string | null = null;
      i += 1;
      while (i < body.length && depth > 0) {
        const inner = body[i];
        if (nestedQuote) {
          nestedBody += inner;
          if (inner === '\\') {
            nestedBody += body[i + 1] ?? '';
            i += 2;
            continue;
          }
          if (inner === nestedQuote) nestedQuote = null;
          i += 1;
          continue;
        }
        if (inner === '\\') {
          nestedBody += inner + (body[i + 1] ?? '');
          i += 2;
          continue;
        }
        if (inner === "'" || inner === '"') nestedQuote = inner;
        else if (inner === '{') depth += 1;
        else if (inner === '}') {
          depth -= 1;
          if (depth === 0) {
            i += 1;
            break;
          }
        }
        nestedBody += inner;
        i += 1;
      }
      if (depth !== 0) {
        throw new Error(
          `bloco aninhado sem fechamento em ${scope}: ${normalizeWhitespace(segment)}`
        );
      }
      if (/^--[\w-]+\s*:/.test(segment.trim())) {
        // Custom property: o bloco é parte do valor (fluxo de
        // tokens), a declaração continua até o `;` ou o fim.
        segment += `{${nestedBody}}`;
      } else {
        // At-rule com bloco ou regra aninhada sem `@` dentro do
        // corpo: registra nomeando escopo e prelúdio.
        unanalyzed.push({
          scope,
          prelude: normalizeWhitespace(segment) || '(bloco sem prelúdio)'
        });
        segment = '';
      }
      continue;
    }
    segment += ch;
    i += 1;
  }
  finishSegment(segment);
  return { declarations, unanalyzed };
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
  const containerScope = `${scope} @keyframes ${name}`;
  const rules: CssRule[] = [];
  const unanalyzed: UnanalyzedConstruct[] = [];
  for (const chunk of splitBlocks(body)) {
    if (chunk.kind === 'statement' || chunk.prelude.startsWith('@')) {
      // At-rule dentro de @keyframes, com bloco ou sem bloco
      // terminada em `;` (ex.: @import), não é analisada:
      // registra para o teste falhar nomeando escopo e prelúdio,
      // sem pular calado.
      unanalyzed.push({ scope: containerScope, prelude: chunk.prelude });
      continue;
    }
    const selector = normalizeSelector(chunk.prelude);
    const parsed = parseDeclarations(chunk.body, `${containerScope} ${selector}`);
    rules.push({ selector, declarations: parsed.declarations });
    unanalyzed.push(...parsed.unanalyzed);
  }
  return { name, scope, rules, unanalyzed };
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
  const unanalyzed: UnanalyzedConstruct[] = [];
  for (const chunk of splitBlocks(body)) {
    if (chunk.kind === 'block' && isKeyframes(chunk.prelude)) {
      // @keyframes aninhado entra na guarda de duplicata, com o
      // escopo da media query que o contém.
      keyframes.push(parseKeyframes(chunk.prelude, chunk.body, mediaLabel(conditions)));
    } else if (chunk.kind === 'statement' || chunk.prelude.startsWith('@')) {
      // At-rule aninhada que não é @keyframes com bloco (inclusive
      // @media dentro de @media e at-rule sem bloco terminada em
      // `;`, ex.: @import) não é analisada: registra para o teste
      // falhar nomeando escopo e prelúdio, sem pular calado.
      unanalyzed.push({ scope: mediaLabel(conditions), prelude: chunk.prelude });
    } else {
      const selector = normalizeSelector(chunk.prelude);
      const parsed = parseDeclarations(chunk.body, `${mediaLabel(conditions)} ${selector}`);
      rules.push({ selector, declarations: parsed.declarations });
      unanalyzed.push(...parsed.unanalyzed);
    }
  }
  return { conditions, joiners, rules, keyframes, unanalyzed };
}

function parseStyle(): {
  topLevelRules: CssRule[];
  mediaBlocks: MediaBlock[];
  keyframeBlocks: KeyframesBlock[];
  unanalyzed: UnanalyzedConstruct[];
} {
  const source = readFileSync(componentPath, 'utf8');
  const styleMatch = source.match(/<style[^>]*>([\s\S]*?)<\/style>/);
  if (!styleMatch) throw new Error('FirstUseGuide.svelte sem bloco <style>');
  const css = stripComments(styleMatch[1]);

  const topLevelRules: CssRule[] = [];
  const mediaBlocks: MediaBlock[] = [];
  const topLevelKeyframes: KeyframesBlock[] = [];
  const topLevelUnanalyzed: UnanalyzedConstruct[] = [];
  for (const chunk of splitBlocks(css)) {
    if (chunk.kind === 'block' && /^@media\b/i.test(chunk.prelude)) {
      mediaBlocks.push(parseMedia(chunk.prelude, chunk.body));
    } else if (chunk.kind === 'block' && isKeyframes(chunk.prelude)) {
      topLevelKeyframes.push(parseKeyframes(chunk.prelude, chunk.body, 'topo do CSS'));
    } else if (chunk.kind === 'statement' || chunk.prelude.startsWith('@')) {
      // At-rule de topo que não é @media nem @keyframes com bloco
      // (inclusive at-rule sem bloco terminada em `;`, ex.:
      // @import) não é analisada: registra para o teste falhar
      // nomeando o prelúdio, sem pular calado.
      topLevelUnanalyzed.push({ scope: 'topo do CSS', prelude: chunk.prelude });
    } else {
      const selector = normalizeSelector(chunk.prelude);
      const parsed = parseDeclarations(chunk.body, `topo do CSS ${selector}`);
      topLevelRules.push({ selector, declarations: parsed.declarations });
      topLevelUnanalyzed.push(...parsed.unanalyzed);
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
    unanalyzed: [
      ...topLevelUnanalyzed,
      ...mediaBlocks.flatMap((block) => block.unanalyzed),
      ...keyframeBlocks.flatMap((block) => block.unanalyzed)
    ]
  };
}

const { topLevelRules, mediaBlocks, keyframeBlocks, unanalyzed } = parseStyle();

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

  it('nenhuma at-rule fora da análise é ignorada em silêncio', () => {
    // Sanidade anti-vazio: o parser precisa ter enxergado o CSS
    // real (regras de topo, media queries e o @keyframes float),
    // senão a lista vazia abaixo passaria por não enxergar nada.
    expect(topLevelRules.length).toBeGreaterThan(0);
    expect(mediaBlocks.length).toBeGreaterThan(0);
    expect(keyframeBlocks.map((block) => block.name)).toContain('float');

    // Sem allowlist: at-rule nova fora da análise falha nomeando
    // escopo e prelúdio — com bloco (ex.: @supports no topo,
    // @container dentro de media, @media dentro de @keyframes),
    // sem bloco terminada em `;` (ex.: @import em qualquer nível
    // estrutural) ou aninhada no corpo de declarações de regra
    // comum ou bloco de keyframe — e exige estender a análise de
    // propósito em vez de encolher a cobertura em silêncio.
    expect(
      unanalyzed.map((construct) => `${construct.scope}: ${construct.prelude}`)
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
