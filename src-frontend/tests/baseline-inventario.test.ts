import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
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
});
