#!/usr/bin/env node
// Baseline/inventário automatizado das Etapas 0/1/5 de docs/PLANO-MVP.md (Refs #187).
//
// Emite um relatório Markdown determinístico, sem segredos e sem caminhos
// absolutos do usuário, com: branch/SHA, árvore limpa ou suja, versões de
// Node/npm/Rust quando detectáveis, inventário das migrations versionadas
// (número, arquivo, SHA-256 dos bytes), estado do bundle e alinhamento de
// versão entre manifestos.
//
// Limites (honestos): isto inventaria os arquivos versionados do repositório
// e as ferramentas da máquina onde roda. NÃO lê tina.db, credenciais, .env
// nem dados do usuário, NÃO inventaria instalações reais e NÃO substitui os
// testes manuais em Windows limpo das Etapas 1/5/6. Não escreve nada além
// do stdout ou do arquivo explicitamente passado em --out.

import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

// Nomes sensíveis omitidos da árvore suja. O componente .env cobre também
// variantes como backup.env e .env-backup, mas não nomes legítimos como
// environment.ts ou env.example (sem o ponto antes de env). O .envrc
// (direnv, costuma guardar segredos) aceita prefixo e sufixo com separador
// (backup.envrc, backup_envrc, .envrc-backup), exigindo separador antes de
// envrc para não esconder código como envrc-helper.ts. O mesmo vale para
// .npmrc/.netrc/.git-credentials. Chaves SSH aceitam prefixo e sufixo com
// separador (backup_id_rsa, id_rsa_backup, id_rsa.pub), sem atingir nomes
// que só começam parecido (id_rsax, valid_rsa). Os separadores reconhecidos
// são ponto, sublinhado, hífen, til, espaço e mais, dos dois lados do nome
// sensível (backup~envrc, backup envrc, backup+id_rsa, .envrc backup):
// nenhum legítimo declarado usa espaço ou mais antes do nome sensível, e
// código que use (ex.: config envrc.ts) cai no custo conservador já
// declarado. Limite preciso: separador exótico fora dessa lista (ex.:
// backup@envrc) e envrc-backup sem o ponto inicial seguem visíveis, este
// último indistinguível do legítimo envrc-helper.ts. Omitir é só o nome,
// nunca o conteúdo; na dúvida entre cópia renomeada e código, o lado
// conservador omite (é o caso pré-existente de .env.example, mantido de
// propósito).
const SENSITIVE_NAME =
  /(^|\/)([^\/]*\.env([._~+ -].*)?|[^\/]*[._~+ -]envrc([._~+ -].*)?|[^\/]*[._~+ -](npmrc|netrc|git-credentials)([._~+ -].*)?|([^\/]*[._~+ -])?id_(rsa|dsa|ecdsa|ed25519)([._~+ -].*)?|.*(credential|credencial|secret|segredo|token|password|passwd|senha|api[_-]?key|private[_-]?key).*|.*\.(db|sqlite|sqlite3)(-wal|-shm|-journal)?|.*\.(pem|key|pfx|p12))$/i;

// Ordenação por code units: determinística entre máquinas, sem depender do
// locale/ICU (localeCompare varia com o locale).
export function compareCodeUnits(a, b) {
  return a < b ? -1 : a > b ? 1 : 0;
}

export function sha256Hex(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

// entries: [{ name, bytes }] -> inventário ordenado por número, determinístico.
export function inventoryMigrations(entries) {
  const items = entries
    .filter((e) => /^\d+_.*\.sql$/i.test(e.name))
    .map((e) => ({
      number: Number.parseInt(e.name.split('_')[0], 10),
      file: e.name,
      bytes: e.bytes.length,
      sha256: sha256Hex(e.bytes)
    }))
    .sort((a, b) => a.number - b.number || compareCodeUnits(a.file, b.file));
  const present = new Set(items.map((i) => i.number));
  const max = items.length ? items[items.length - 1].number : 0;
  const gaps = [];
  for (let n = 1; n <= max; n += 1) if (!present.has(n)) gaps.push(n);
  const duplicates = items
    .filter((item, idx) => idx > 0 && item.number === items[idx - 1].number)
    .map((item) => item.number);
  // .sql sem prefixo numérico não é migration numerada, mas não some em
  // silêncio: é nomeado no relatório.
  const unnumbered = entries
    .filter((e) => /\.sql$/i.test(e.name) && !/^\d+_.*\.sql$/i.test(e.name))
    .map((e) => e.name)
    .sort(compareCodeUnits);
  return { items, gaps, duplicates, unnumbered };
}

export function parseCargoPackageVersion(manifestText) {
  const section = manifestText.split(/^\[/m).find((part) => part.startsWith('package]'));
  return section?.match(/^version\s*=\s*"([^"]+)"/m)?.[1] ?? null;
}

// Nomes da árvore suja: relativos ao repo; nomes sensíveis são omitidos.
export function sanitizeDirtyNames(names) {
  return [...names]
    .sort(compareCodeUnits)
    .map((name) => (SENSITIVE_NAME.test(name) ? '[nome omitido]' : name));
}

function defaultExec(command, args) {
  const result = spawnSync(command, args, { encoding: 'utf8', shell: false });
  if (result.error || result.status !== 0) return null;
  return result.stdout ?? '';
}

function firstLine(text) {
  if (!text) return null;
  const line = text.split(/\r?\n/).map((l) => l.trim()).find(Boolean);
  return line ?? null;
}

function readJson(path) {
  try {
    return JSON.parse(readFileSync(path, 'utf8'));
  } catch {
    return null;
  }
}

function readText(path) {
  try {
    return readFileSync(path, 'utf8');
  } catch {
    return null;
  }
}

// Comando de versão de uma ferramenta. No Windows, npm é um .cmd e o Node
// recusa spawnar .bat/.cmd sem shell desde a CVE-2024-27980 (EINVAL); por
// isso o npm roda via cmd.exe com argumentos fixos e literais (sem entrada
// do usuário, sem shell: true). rustc/cargo/git são .exe e vão direto.
export function toolVersionCommand(tool, platform = process.platform) {
  if (tool === 'npm' && platform === 'win32') {
    return { command: 'cmd.exe', args: ['/d', '/s', '/c', 'npm.cmd', '--version'] };
  }
  return { command: tool, args: ['--version'] };
}

// bundle.targets no Tauri pode ser lista ou string única (ex.: "all").
export function normalizeBundleTargets(targets) {
  if (typeof targets === 'string') return targets ? [targets] : [];
  if (!Array.isArray(targets)) return [];
  return targets.filter((t) => typeof t === 'string').sort(compareCodeUnits);
}

// Nomes da saída de `git status --porcelain` (rename e aspas tratados).
export function parseDirtyNames(status) {
  return status
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => {
      const path = line.slice(3);
      const renamed = path.includes(' -> ') ? path.split(' -> ')[1] : path;
      return renamed.replace(/^"|"$/g, '');
    });
}

export function collectBaseline(root, options = {}) {
  const exec = options.exec ?? defaultExec;
  const platform = options.platform ?? process.platform;
  const toolVersion = (tool) => {
    const { command, args } = toolVersionCommand(tool, platform);
    return firstLine(exec(command, args));
  };

  const branch = firstLine(exec('git', ['-C', root, 'rev-parse', '--abbrev-ref', 'HEAD']));
  const sha = firstLine(exec('git', ['-C', root, 'rev-parse', 'HEAD']));
  const status = exec('git', ['-C', root, 'status', '--porcelain']);
  const dirtyNames = status === null ? null : parseDirtyNames(status);

  const tools = [
    { name: 'Node', version: process.version },
    { name: 'npm', version: toolVersion('npm') },
    { name: 'rustc', version: toolVersion('rustc') },
    { name: 'cargo', version: toolVersion('cargo') }
  ];

  const migrationDir = join(root, 'migration');
  const migrationEntries = existsSync(migrationDir)
    ? readdirSync(migrationDir)
        // Insensível a caixa: no Windows um EXTRA.SQL é .sql como outro
        // qualquer e não pode sumir do inventário em silêncio.
        .filter((name) => /\.sql$/i.test(name))
        .sort(compareCodeUnits)
        .map((name) => ({ name, bytes: readFileSync(join(migrationDir, name)) }))
    : [];
  const migrations = inventoryMigrations(migrationEntries);

  const tauri = readJson(join(root, 'src-tauri', 'tauri.conf.json'));
  const bundle = {
    active: tauri?.bundle?.active ?? null,
    targets: normalizeBundleTargets(tauri?.bundle?.targets),
    identifier: tauri?.identifier ?? null,
    version: tauri?.version ?? null
  };

  const manifests = [
    { file: 'package.json', version: readJson(join(root, 'package.json'))?.version ?? null },
    {
      file: 'src-frontend/package.json',
      version: readJson(join(root, 'src-frontend', 'package.json'))?.version ?? null
    },
    { file: 'Cargo.toml', version: parseCargoPackageVersion(readText(join(root, 'Cargo.toml')) ?? '') },
    {
      file: 'src-tauri/Cargo.toml',
      version: parseCargoPackageVersion(readText(join(root, 'src-tauri', 'Cargo.toml')) ?? '')
    },
    { file: 'src-tauri/tauri.conf.json', version: bundle.version }
  ];
  const versions = manifests.map((m) => m.version);
  const aligned = versions.every((v) => v !== null && v === versions[0]);

  return {
    branch: branch ?? 'desconhecida',
    sha: sha && /^[0-9a-f]{40}$/i.test(sha) ? sha : 'desconhecido',
    dirtyNames: dirtyNames === null ? null : sanitizeDirtyNames(dirtyNames),
    tools,
    migrations,
    bundle,
    manifests,
    aligned
  };
}

export function renderBaseline(data) {
  const lines = [];
  lines.push('# Baseline do repositório (Etapas 0/1/5 do PLANO-MVP)');
  lines.push('');
  lines.push(
    'Relatório gerado por `scripts/baseline-inventario.mjs`, sem segredos e sem ' +
      'caminhos absolutos. Inventaria os arquivos versionados do repositório e as ' +
      'ferramentas desta máquina; não lê banco de dados, credenciais nem dados do ' +
      'usuário, e não inventaria instalações reais.'
  );
  lines.push('');
  lines.push('## Repositório');
  lines.push('');
  lines.push(`- Branch: \`${data.branch}\``);
  lines.push(`- SHA: \`${data.sha}\``);
  if (data.dirtyNames === null) {
    lines.push('- Árvore de trabalho: não foi possível consultar o git nesta máquina.');
  } else if (data.dirtyNames.length === 0) {
    lines.push('- Árvore de trabalho: limpa (0 arquivos alterados).');
  } else {
    lines.push(`- Árvore de trabalho: suja (${data.dirtyNames.length} arquivo(s) alterado(s)):`);
    for (const name of data.dirtyNames) lines.push(`  - \`${name}\``);
  }
  lines.push('');
  lines.push('## Ferramentas detectadas');
  lines.push('');
  for (const tool of data.tools) {
    lines.push(`- ${tool.name}: ${tool.version ? `\`${tool.version}\`` : 'ausente (não detectado)'}`);
  }
  lines.push('');
  lines.push('## Migrations versionadas');
  lines.push('');
  lines.push(`Total: ${data.migrations.items.length} migration(s) numerada(s) em \`migration/\`.`);
  if (data.migrations.gaps.length) {
    lines.push(
      `Números ausentes na sequência: ${data.migrations.gaps
        .map((n) => String(n).padStart(3, '0'))
        .join(', ')}.`
    );
  }
  if (data.migrations.unnumbered?.length) {
    lines.push(
      `Arquivos .sql sem número (não inventariados como migration): ${data.migrations.unnumbered
        .map((n) => `\`migration/${n}\``)
        .join(', ')}.`
    );
  }
  if (data.migrations.duplicates.length) {
    lines.push(
      `Números duplicados: ${[...new Set(data.migrations.duplicates)]
        .map((n) => String(n).padStart(3, '0'))
        .join(', ')}.`
    );
  }
  lines.push('');
  lines.push('| Número | Arquivo | Bytes | SHA-256 dos bytes |');
  lines.push('| --- | --- | ---: | --- |');
  for (const item of data.migrations.items) {
    lines.push(
      `| ${String(item.number).padStart(3, '0')} | \`migration/${item.file}\` | ${item.bytes} | \`${item.sha256}\` |`
    );
  }
  lines.push('');
  lines.push('## Bundle (src-tauri/tauri.conf.json)');
  lines.push('');
  lines.push(
    `- bundle.active: \`${data.bundle.active === null ? 'não declarado' : String(data.bundle.active)}\``
  );
  lines.push(
    `- Alvos: ${data.bundle.targets.length ? data.bundle.targets.map((t) => `\`${t}\``).join(', ') : 'nenhum declarado'}`
  );
  lines.push(`- Identificador: ${data.bundle.identifier ? `\`${data.bundle.identifier}\`` : 'não declarado'}`);
  lines.push(`- Versão: ${data.bundle.version ? `\`${data.bundle.version}\`` : 'não declarada'}`);
  lines.push('');
  lines.push('## Alinhamento de versão entre manifestos');
  lines.push('');
  for (const manifest of data.manifests) {
    lines.push(
      `- \`${manifest.file}\`: ${manifest.version ? `\`${manifest.version}\`` : 'versão não encontrada'}`
    );
  }
  lines.push(`- Alinhadas: ${data.aligned ? 'sim' : 'NÃO — conferir os manifestos acima'}`);
  lines.push('');
  return lines.join('\n');
}

// Argumentos da CLI. Valor ausente ou vazio de --out/--root é erro (como
// argumento desconhecido), nunca fallback silencioso para stdout/diretório
// atual.
export function parseCliArgs(argv) {
  let out = null;
  let root = null;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--out' || argv[i] === '--root') {
      const value = argv[i + 1];
      if (value === undefined || value === '' || value.startsWith('--')) {
        throw new Error(`argumento ${argv[i]} sem valor`);
      }
      if (argv[i] === '--out') out = value;
      else root = value;
      i += 1;
    } else {
      throw new Error(`argumento desconhecido: ${argv[i]}`);
    }
  }
  return { out, root };
}

function main(argv) {
  let parsed;
  try {
    parsed = parseCliArgs(argv);
  } catch (error) {
    process.stderr.write(
      `${error.message}\nuso: node scripts/baseline-inventario.mjs [--root <dir>] [--out <arquivo>]\n`
    );
    process.exitCode = 2;
    return;
  }
  const root = parsed.root
    ? resolve(parsed.root)
    : resolve(dirname(fileURLToPath(import.meta.url)), '..');
  const report = renderBaseline(collectBaseline(root));
  if (parsed.out) writeFileSync(resolve(parsed.out), report, 'utf8');
  else process.stdout.write(report);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2));
}
