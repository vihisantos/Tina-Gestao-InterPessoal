import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

// Guarda dos metadados do bundle Windows (Refs #187).
// O bundle continua INATIVO: ativar a distribuição exige os gates da
// Etapa 6 de docs/PLANO-MVP.md (gerar em Windows, instalação limpa,
// upgrade e alpha). Este teste falha se a configuração regredir antes
// dessa decisão, sem gerar instalador nenhum.

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const srcTauri = join(repoRoot, 'src-tauri');

type TauriConfig = {
  productName?: string;
  version?: string;
  identifier?: string;
  bundle?: {
    active?: boolean;
    targets?: string[];
    category?: string;
    shortDescription?: string;
    longDescription?: string;
    licenseFile?: string;
    icon?: string[];
    windows?: {
      allowDowngrades?: boolean;
      nsis?: {
        installMode?: string;
        languages?: string[];
        installerIcon?: string;
        uninstallerIcon?: string;
      };
      wix?: {
        language?: string;
        upgradeCode?: string;
      };
    };
  };
};

const config = JSON.parse(
  readFileSync(join(srcTauri, 'tauri.conf.json'), 'utf8')
) as TauriConfig;

function cargoVersion(manifestPath: string): string {
  const manifest = readFileSync(manifestPath, 'utf8');
  const packageSection = manifest.split(/^\[/m).find((part) => part.startsWith('package]'));
  const match = packageSection?.match(/^version\s*=\s*"([^"]+)"/m);
  if (!match) throw new Error(`versão não encontrada em ${manifestPath}`);
  return match[1];
}

function packageJsonVersion(manifestPath: string): string {
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as { version?: string };
  if (!manifest.version) throw new Error(`versão não encontrada em ${manifestPath}`);
  return manifest.version;
}

describe('metadados do bundle Windows (tauri.conf.json)', () => {
  it('mantém o bundle inativo até os gates de distribuição', () => {
    expect(config.bundle?.active).toBe(false);
  });

  it('declara somente os alvos Windows NSIS e MSI', () => {
    expect(config.bundle?.targets).toEqual(['nsis', 'msi']);
  });

  it('tem identificador e nome de produto presentes', () => {
    expect(config.identifier).toBeTruthy();
    expect(config.identifier).toMatch(/^[A-Za-z0-9.-]+$/);
    expect(config.productName).toBe('Tina');
  });

  it('mantém a versão igual à dos manifestos Cargo e package.json', () => {
    expect(config.version).toBeTruthy();
    expect(config.version).toBe(cargoVersion(join(repoRoot, 'Cargo.toml')));
    expect(config.version).toBe(cargoVersion(join(srcTauri, 'Cargo.toml')));
    expect(config.version).toBe(packageJsonVersion(join(repoRoot, 'package.json')));
    expect(config.version).toBe(
      packageJsonVersion(join(repoRoot, 'src-frontend', 'package.json'))
    );
  });

  it('lista apenas ícones que existem em src-tauri/icons', () => {
    const icons = config.bundle?.icon ?? [];
    expect(icons.length).toBeGreaterThan(0);
    expect(icons).toContain('icons/icon.ico');
    expect(icons).toContain('icons/32x32.png');
    expect(icons).toContain('icons/128x128.png');
    expect(icons).toContain('icons/128x128@2x.png');
    for (const icon of icons) {
      expect(existsSync(join(srcTauri, icon)), `ícone ausente: ${icon}`).toBe(true);
    }
  });

  it('aponta para o arquivo de licença proprietário existente', () => {
    expect(config.bundle?.licenseFile).toBeTruthy();
    expect(existsSync(join(srcTauri, config.bundle?.licenseFile ?? ''))).toBe(true);
  });

  it('configura o NSIS para o usuário atual em português do Brasil', () => {
    const nsis = config.bundle?.windows?.nsis;
    expect(nsis?.installMode).toBe('currentUser');
    expect(nsis?.languages).toContain('PortugueseBR');
    for (const icon of [nsis?.installerIcon, nsis?.uninstallerIcon]) {
      expect(icon).toBeTruthy();
      expect(existsSync(join(srcTauri, icon ?? '')), `ícone NSIS ausente: ${icon}`).toBe(true);
    }
  });

  it('configura o MSI em pt-BR com upgradeCode fixo e sem downgrade', () => {
    const windows = config.bundle?.windows;
    expect(windows?.allowDowngrades).toBe(false);
    expect(windows?.wix?.language).toBe('pt-BR');
    expect(windows?.wix?.upgradeCode).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
    );
  });

  it('tem categoria e descrições preenchidas', () => {
    expect(config.bundle?.category).toBeTruthy();
    expect(config.bundle?.shortDescription?.trim()).toBeTruthy();
    expect(config.bundle?.longDescription?.trim()).toBeTruthy();
  });
});
