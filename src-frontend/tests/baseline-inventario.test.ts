import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { homedir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

// Baseline/inventário das Etapas 0/1/5 do PLANO-MVP (Refs #187).
// A ferramenta é um script Node sem dependências em scripts/; aqui ela é
// exercitada como biblioteca, sem ler banco, credenciais nem dados do usuário.

// @ts-expect-error script .mjs sem tipos, importado como está
import * as baseline from '../../scripts/baseline-inventario.mjs';

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '..', '..');

describe('baseline-inventario (scripts/baseline-inventario.mjs)', () => {
  it('inventaria migrations de forma determinística, com checksum dos bytes', () => {
    const entries = [
      { name: '002_b.sql', bytes: Buffer.from('abc') },
      { name: '001_a.sql', bytes: Buffer.from('abc') },
      { name: '004_d.sql', bytes: Buffer.from('') },
      { name: 'README.md', bytes: Buffer.from('ignorar') }
    ];
    const first = baseline.inventoryMigrations(entries);
    const second = baseline.inventoryMigrations([...entries].reverse());
    expect(first).toEqual(second);
    expect(first.items.map((i: { number: number }) => i.number)).toEqual([1, 2, 4]);
    expect(first.gaps).toEqual([3]);
    // SHA-256 conhecido de "abc".
    expect(first.items[0].sha256).toBe(
      'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'
    );
  });

  it('detecta o bundle inativo e as migrations reais do repositório', () => {
    const data = baseline.collectBaseline(repoRoot, { exec: () => null });
    expect(data.bundle.active).toBe(false);
    expect(data.bundle.targets).toEqual(['msi', 'nsis']);
    expect(data.bundle.identifier).toBeTruthy();
    expect(data.migrations.items.length).toBeGreaterThan(0);
    const numbers = data.migrations.items.map((i: { number: number }) => i.number);
    expect(numbers).toEqual([...numbers].sort((a: number, b: number) => a - b));
    const first = data.migrations.items[0];
    const expected = createHash('sha256')
      .update(readFileSync(join(repoRoot, 'migration', first.file)))
      .digest('hex');
    expect(first.sha256).toBe(expected);
    expect(data.aligned).toBe(true);
  });

  it('registra ferramenta ausente sem falhar o relatório', () => {
    const data = baseline.collectBaseline(repoRoot, { exec: () => null });
    const report = baseline.renderBaseline(data);
    expect(report).toContain('npm: ausente (não detectado)');
    expect(report).toContain('rustc: ausente (não detectado)');
    expect(report).toContain('bundle.active: `false`');
  });

  it('não vaza segredos nem caminhos absolutos do usuário na saída', () => {
    const data = baseline.collectBaseline(repoRoot, { exec: () => null });
    const report = baseline.renderBaseline(data);
    expect(report).not.toContain(repoRoot);
    expect(report).not.toContain(homedir());
    expect(report).not.toMatch(/[A-Za-z]:\\Users\\/);
    expect(report).not.toMatch(/api[_-]?key|bearer\s|password\s*=/i);
    expect(baseline.sanitizeDirtyNames(['.env', 'src/app.ts', 'dados.db'])).toEqual([
      '[nome omitido]',
      '[nome omitido]',
      'src/app.ts'
    ]);
  });

  it('detecta npm no Windows via cmd.exe, nunca spawnando npm.cmd direto (CVE-2024-27980)', () => {
    expect(baseline.toolVersionCommand('npm', 'win32')).toEqual({
      command: 'cmd.exe',
      args: ['/d', '/s', '/c', 'npm.cmd', '--version']
    });
    expect(baseline.toolVersionCommand('npm', 'linux')).toEqual({
      command: 'npm',
      args: ['--version']
    });
    const calls: Array<[string, string[]]> = [];
    const data = baseline.collectBaseline(repoRoot, {
      platform: 'win32',
      exec: (command: string, args: string[]) => {
        calls.push([command, args]);
        return command === 'cmd.exe' ? '10.9.4\n' : null;
      }
    });
    expect(calls).toContainEqual(['cmd.exe', ['/d', '/s', '/c', 'npm.cmd', '--version']]);
    expect(calls.some(([command]) => command.endsWith('.cmd'))).toBe(false);
    expect(data.tools.find((t: { name: string }) => t.name === 'npm').version).toBe('10.9.4');
  });

  it('omite nomes sensíveis ampliados da árvore suja', () => {
    const names = [
      '.env.local',
      '.env.production',
      'backup.env',
      'config/backup.env',
      '.envrc',
      'config/.npmrc',
      'dados.sqlite',
      'dados.sqlite3-journal',
      'id_rsa',
      'id_rsa.pub',
      'id_rsa_backup',
      'certificado.pfx',
      'minha-senha.txt',
      // Legítimos que não podem sumir: sem ponto antes de env e código comum.
      'environment.ts',
      'env.example',
      'src/app.ts'
    ];
    const sanitized = baseline.sanitizeDirtyNames(names);
    expect(sanitized.filter((n: string) => n !== '[nome omitido]')).toEqual([
      'env.example',
      'environment.ts',
      'src/app.ts'
    ]);
    expect(sanitized).toHaveLength(names.length);
  });

  it('omite bordas C1 de envrc e chave SSH com prefixo/sufixo, sem esconder legítimos', () => {
    const names = [
      // C1: os três nomes que ainda vazavam, mais bordas da mesma classe
      // (prefixo/sufixo com separador, caixa alta e subdiretório).
      'backup.envrc',
      '.envrc-backup',
      'backup_id_rsa',
      'backup_envrc',
      'backup-envrc',
      '.envrc_old',
      '.envrc~',
      'BACKUP.ENVRC',
      '.ENVRC-BACKUP',
      'BACKUP_ID_RSA',
      'backup-id_ed25519',
      'backup.id_rsa.pub',
      'config/backup.envrc',
      'config/.envrc-backup',
      'config/backup_id_rsa',
      '.env-backup',
      'backup.npmrc',
      '.npmrc-backup',
      '.git-credentials-backup',
      // C2 pré-existente e conservador, mantido de propósito.
      '.env.example',
      // Legítimos que não podem sumir: sem separador antes do nome sensível
      // ou sem separador depois dele, é código comum.
      'environment.ts',
      'env.example',
      'src/app.ts',
      'id_rsax',
      'env/app.ts',
      'envrc-helper.ts',
      'valid_rsa',
      'meuenvrc',
      'backup.envrcx'
    ];
    const sanitized = baseline.sanitizeDirtyNames(names);
    expect(sanitized.filter((n: string) => n !== '[nome omitido]')).toEqual([
      'backup.envrcx',
      'env.example',
      'env/app.ts',
      'environment.ts',
      'envrc-helper.ts',
      'id_rsax',
      'meuenvrc',
      'src/app.ts',
      'valid_rsa'
    ]);
    expect(sanitized).toHaveLength(names.length);
  });

  it('omite D1: til, espaço e mais como separador do nome sensível, sem esconder legítimos', () => {
    const names = [
      // D1: prefixo com til, espaço ou mais antes do nome sensível.
      'backup~envrc',
      'backup~id_rsa',
      'backup envrc',
      'backup+envrc',
      'backup id_rsa',
      'backup+id_rsa',
      'backup~npmrc',
      'backup netrc',
      'backup+git-credentials',
      'config/backup~envrc',
      'config/backup~id_ed25519',
      'BACKUP~ENVRC',
      'BACKUP ID_RSA',
      // Mesmo separador no sufixo, pela mesma classe.
      '.envrc backup',
      'id_rsa+backup',
      '.env backup',
      // Legítimos declarados seguem visíveis, inclusive com til, espaço
      // ou mais fora da posição de separador do nome sensível.
      'environment.ts',
      'env.example',
      'src/app.ts',
      'id_rsax',
      'env/app.ts',
      'envrc-helper.ts',
      'valid_rsa',
      'meuenvrc',
      'backup.envrcx',
      'backup~environment.ts',
      'backup environment.ts',
      'backup+environment.ts',
      'meu arquivo.ts',
      'soma+total.ts'
    ];
    const sanitized = baseline.sanitizeDirtyNames(names);
    expect(sanitized.filter((n: string) => n !== '[nome omitido]')).toEqual([
      'backup environment.ts',
      'backup+environment.ts',
      'backup.envrcx',
      'backup~environment.ts',
      'env.example',
      'env/app.ts',
      'environment.ts',
      'envrc-helper.ts',
      'id_rsax',
      'meu arquivo.ts',
      'meuenvrc',
      'soma+total.ts',
      'src/app.ts',
      'valid_rsa'
    ]);
    expect(sanitized).toHaveLength(names.length);
  });

  it('--out/--root sem valor e argumento desconhecido são erro, sem fallback', () => {
    expect(() => baseline.parseCliArgs(['--out'])).toThrow('--out sem valor');
    expect(() => baseline.parseCliArgs(['--root'])).toThrow('--root sem valor');
    expect(() => baseline.parseCliArgs(['--out', '--root', 'x'])).toThrow('--out sem valor');
    // Valor vazio explícito também é erro, sem fallback silencioso.
    expect(() => baseline.parseCliArgs(['--out', ''])).toThrow('--out sem valor');
    expect(() => baseline.parseCliArgs(['--root', ''])).toThrow('--root sem valor');
    expect(() => baseline.parseCliArgs(['--desconhecido'])).toThrow('desconhecido');
    expect(baseline.parseCliArgs(['--root', 'repo', '--out', 'r.md'])).toEqual({
      root: 'repo',
      out: 'r.md'
    });
    expect(baseline.parseCliArgs([])).toEqual({ root: null, out: null });
  });

  it('targets string, .sql sem número nomeado e duplicidade detectada', () => {
    expect(baseline.normalizeBundleTargets('all')).toEqual(['all']);
    expect(baseline.normalizeBundleTargets(['nsis', 'msi'])).toEqual(['msi', 'nsis']);
    expect(baseline.normalizeBundleTargets(undefined)).toEqual([]);
    const inv = baseline.inventoryMigrations([
      { name: '001_a.sql', bytes: Buffer.from('a') },
      { name: '001_b.sql', bytes: Buffer.from('b') },
      { name: 'extra.sql', bytes: Buffer.from('c') }
    ]);
    expect(inv.duplicates).toEqual([1]);
    expect(inv.unnumbered).toEqual(['extra.sql']);
    expect(inv.items).toHaveLength(2);
  });

  it('migration .SQL em caixa alta entra no inventário, sem sumir em silêncio', () => {
    const root = mkdtempSync(join(tmpdir(), 'tina-baseline-sql-'));
    try {
      mkdirSync(join(root, 'migration'), { recursive: true });
      writeFileSync(join(root, 'migration', '001_inicial.SQL'), 'create table x;');
      writeFileSync(join(root, 'migration', 'EXTRA.SQL'), 'select 1;');
      writeFileSync(join(root, 'migration', 'notas.txt'), 'ignorar');
      const data = baseline.collectBaseline(root, { exec: () => null });
      expect(data.migrations.items.map((i: { file: string }) => i.file)).toEqual([
        '001_inicial.SQL'
      ]);
      expect(data.migrations.unnumbered).toEqual(['EXTRA.SQL']);
      expect(baseline.renderBaseline(data)).toContain('migration/EXTRA.SQL');
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it('versões desalinhadas e parsing da árvore suja (rename e aspas)', () => {
    expect(
      baseline.parseDirtyNames(' M src/app.ts\nR  antigo.ts -> novo.ts\n?? "com espaco.txt"\n')
    ).toEqual(['src/app.ts', 'novo.ts', 'com espaco.txt']);
    const root = mkdtempSync(join(tmpdir(), 'tina-baseline-'));
    try {
      mkdirSync(join(root, 'src-frontend'), { recursive: true });
      mkdirSync(join(root, 'src-tauri'), { recursive: true });
      writeFileSync(join(root, 'package.json'), JSON.stringify({ version: '0.1.0' }));
      writeFileSync(join(root, 'src-frontend', 'package.json'), JSON.stringify({ version: '0.2.0' }));
      writeFileSync(join(root, 'Cargo.toml'), '[package]\nversion = "0.1.0"\n');
      writeFileSync(join(root, 'src-tauri', 'Cargo.toml'), '[package]\nversion = "0.1.0"\n');
      writeFileSync(
        join(root, 'src-tauri', 'tauri.conf.json'),
        JSON.stringify({ version: '0.1.0', identifier: 'x', bundle: { active: false, targets: 'all' } })
      );
      const data = baseline.collectBaseline(root, { exec: () => null });
      expect(data.aligned).toBe(false);
      expect(data.bundle.targets).toEqual(['all']);
      expect(baseline.renderBaseline(data)).toContain('Alinhadas: NÃO');
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
