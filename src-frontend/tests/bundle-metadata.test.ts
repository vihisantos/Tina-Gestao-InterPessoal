import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

// Guarda dos metadados do bundle Windows (Refs #187).
// O bundle NSIS está ATIVO para gerar o instalador como artifact do
// workflow instalador-windows, mas isso não é distribuição: instalação
// limpa, upgrade em Windows real, publisher/copyright e alpha seguem
// pendentes na Etapa 6 de docs/PLANO-MVP.md. Este teste falha se a
// configuração regredir ou se um publicador for inventado antes da
// decisão do proprietário.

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
    publisher?: string;
    copyright?: string;
    shortDescription?: string;
    longDescription?: string;
    licenseFile?: string;
    icon?: string[];
    windows?: {
      allowDowngrades?: boolean;
      webviewInstallMode?: {
        type?: string;
        silent?: boolean;
      };
      nsis?: {
        installMode?: string;
        languages?: string[];
        displayLanguageSelector?: boolean;
        compression?: string;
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
  it('mantém o bundle ativo somente para gerar o instalador NSIS', () => {
    expect(config.bundle?.active).toBe(true);
  });

  it('declara somente o alvo NSIS nesta etapa, sem MSI', () => {
    expect(config.bundle?.targets).toEqual(['nsis']);
  });

  it('não inventa publisher nem copyright antes da decisão do proprietário', () => {
    expect(config.bundle?.publisher).toBeUndefined();
    expect(config.bundle?.copyright).toBeUndefined();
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

  it('exige a lista completa de ícones existentes em src-tauri/icons', () => {
    const icons = config.bundle?.icon ?? [];
    expect(icons).toEqual([
      'icons/16x16.png',
      'icons/24x24.png',
      'icons/32x32.png',
      'icons/48x48.png',
      'icons/64x64.png',
      'icons/128x128.png',
      'icons/128x128@2x.png',
      'icons/192x192.png',
      'icons/256x256.png',
      'icons/icon.png',
      'icons/icon.ico'
    ]);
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
    expect(nsis?.languages).toEqual(['PortugueseBR']);
    expect(nsis?.displayLanguageSelector).toBe(false);
    expect(nsis?.compression).toBe('lzma');
    for (const icon of [nsis?.installerIcon, nsis?.uninstallerIcon]) {
      expect(icon).toBeTruthy();
      expect(existsSync(join(srcTauri, icon ?? '')), `ícone NSIS ausente: ${icon}`).toBe(true);
    }
  });

  it('preserva a configuração WiX em pt-BR com upgradeCode fixo e sem downgrade', () => {
    const windows = config.bundle?.windows;
    expect(windows?.allowDowngrades).toBe(false);
    expect(windows?.webviewInstallMode).toEqual({
      type: 'downloadBootstrapper',
      silent: true
    });
    expect(windows?.wix?.language).toBe('pt-BR');
    // Valor literal fixo: trocar o código quebraria o reconhecimento de
    // upgrade do MSI como o mesmo aplicativo, mesmo com outro GUID válido.
    expect(windows?.wix?.upgradeCode).toBe('015060bd-cf60-4d5e-9028-1d6bf5105abd');
  });

  it('tem categoria e descrições preenchidas', () => {
    expect(config.bundle?.category).toBe('Business');
    expect(config.bundle?.shortDescription?.trim()).toBeTruthy();
    expect(config.bundle?.longDescription?.trim()).toBeTruthy();
  });

  it('gera o instalador em workflow separado, só como artifact com checksum', () => {
    const workflow = readFileSync(
      join(repoRoot, '.github', 'workflows', 'instalador-windows.yml'),
      'utf8'
    );
    expect(workflow).toContain('workflow_dispatch');
    expect(workflow).toContain('runs-on: windows-latest');
    expect(workflow).toContain('tauri build --bundles nsis');
    expect(workflow).toContain('Get-FileHash');
    expect(workflow).toContain('SHA256');
    expect(workflow).toContain('upload-artifact@');
    // Artifact de execução não é release nem alpha publicado.
    expect(workflow).not.toMatch(/gh release|action-gh-release|create-release/);
    expect(workflow).toContain('contents: read');
  });
});
