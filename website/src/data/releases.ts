import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const GITHUB_REPO = 'https://github.com/polyglot-app/polyglot';

function readReleaseVersion(): string {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const candidates = [
    path.resolve(here, '../../release-version.toml'),
    path.resolve(process.cwd(), 'release-version.toml'),
  ];

  for (const filePath of candidates) {
    if (!fs.existsSync(filePath)) continue;
    const raw = fs.readFileSync(filePath, 'utf8');
    const match = raw.match(/^\s*version\s*=\s*"([^"]+)"/m);
    if (match?.[1]) {
      return match[1].trim().replace(/^v/, '');
    }
  }

  throw new Error('Could not read version from website/release-version.toml');
}

export const VERSION_NUM = readReleaseVersion();
export const RELEASE_VERSION = `v${VERSION_NUM}`;

const DOWNLOAD_BASE = '/downloads';

function localDownload(filename: string): string {
  return `${DOWNLOAD_BASE}/${filename}`;
}

export const RELEASE_URLS = {
  releasePage: `${GITHUB_REPO}/releases/tag/${RELEASE_VERSION}`,
  allReleases: `${GITHUB_REPO}/releases`,
  macosDmg: localDownload(`Polyglot-${VERSION_NUM}-aarch64-apple-darwin.dmg`),
  macosAppZip: localDownload(`Polyglot-${VERSION_NUM}-aarch64-apple-darwin.app.zip`),
  macosCli: localDownload(`polyglot-cli-${VERSION_NUM}-aarch64-apple-darwin.tar.gz`),
  windowsZip: localDownload(`polyglot-${VERSION_NUM}-x86_64-pc-windows-msvc.zip`),
  windowsGuiExe: localDownload(`polyglot-gui-${VERSION_NUM}-x86_64-pc-windows-msvc.exe`),
  windowsCliExe: localDownload(`polyglot-cli-${VERSION_NUM}-x86_64-pc-windows-msvc.exe`),
  linuxTarGz: localDownload(`polyglot-${VERSION_NUM}-linux-x86_64.tar.gz`),
  linuxDeb: localDownload(`polyglot-gui_${VERSION_NUM}_amd64.deb`),
  linuxRpmGui: localDownload(`polyglot-gui-${VERSION_NUM}-1.x86_64.rpm`),
  linuxRpmCli: localDownload(`polyglot-cli-${VERSION_NUM}-1.x86_64.rpm`),
  linuxArch: localDownload(`polyglot-${VERSION_NUM}-1-x86_64.pkg.tar.zst`),
  linuxGuiBin: localDownload(`polyglot-gui-${VERSION_NUM}-linux-x86_64`),
  linuxCliBin: localDownload(`polyglot-cli-${VERSION_NUM}-linux-x86_64`),
  checksums: localDownload('SHA256SUMS.txt'),
} as const;

export type PlatformId = 'macos' | 'linux' | 'windows';

export interface DownloadItem {
  labelKey: string;
  format: string;
  filename: string;
  href: string;
  recommended?: boolean;
}

export interface PlatformGroup {
  id: PlatformId;
  titleKey: string;
  archKey: string;
  items: DownloadItem[];
}

export const PLATFORM_DOWNLOADS: PlatformGroup[] = [
  {
    id: 'macos',
    titleKey: 'downloads.platform_macos',
    archKey: 'downloads.arch_macos',
    items: [
      {
        labelKey: 'downloads.item_macos_dmg',
        format: '.dmg',
        filename: `Polyglot-${VERSION_NUM}-aarch64-apple-darwin.dmg`,
        href: RELEASE_URLS.macosDmg,
        recommended: true,
      },
      {
        labelKey: 'downloads.item_macos_zip',
        format: '.app.zip',
        filename: `Polyglot-${VERSION_NUM}-aarch64-apple-darwin.app.zip`,
        href: RELEASE_URLS.macosAppZip,
      },
      {
        labelKey: 'downloads.item_macos_cli',
        format: '.tar.gz',
        filename: `polyglot-cli-${VERSION_NUM}-aarch64-apple-darwin.tar.gz`,
        href: RELEASE_URLS.macosCli,
      },
    ],
  },
  {
    id: 'linux',
    titleKey: 'downloads.platform_linux',
    archKey: 'downloads.arch_linux',
    items: [
      {
        labelKey: 'downloads.item_linux_targz',
        format: '.tar.gz',
        filename: `polyglot-${VERSION_NUM}-linux-x86_64.tar.gz`,
        href: RELEASE_URLS.linuxTarGz,
        recommended: true,
      },
      {
        labelKey: 'downloads.item_linux_deb',
        format: '.deb',
        filename: `polyglot-gui_${VERSION_NUM}_amd64.deb`,
        href: RELEASE_URLS.linuxDeb,
      },
      {
        labelKey: 'downloads.item_linux_rpm_gui',
        format: '.rpm',
        filename: `polyglot-gui-${VERSION_NUM}-1.x86_64.rpm`,
        href: RELEASE_URLS.linuxRpmGui,
      },
      {
        labelKey: 'downloads.item_linux_rpm_cli',
        format: '.rpm',
        filename: `polyglot-cli-${VERSION_NUM}-1.x86_64.rpm`,
        href: RELEASE_URLS.linuxRpmCli,
      },
      {
        labelKey: 'downloads.item_linux_arch',
        format: '.pkg.tar.zst',
        filename: `polyglot-${VERSION_NUM}-1-x86_64.pkg.tar.zst`,
        href: RELEASE_URLS.linuxArch,
      },
      {
        labelKey: 'downloads.item_linux_gui_bin',
        format: 'bin',
        filename: `polyglot-gui-${VERSION_NUM}-linux-x86_64`,
        href: RELEASE_URLS.linuxGuiBin,
      },
      {
        labelKey: 'downloads.item_linux_cli_bin',
        format: 'bin',
        filename: `polyglot-cli-${VERSION_NUM}-linux-x86_64`,
        href: RELEASE_URLS.linuxCliBin,
      },
    ],
  },
  {
    id: 'windows',
    titleKey: 'downloads.platform_windows',
    archKey: 'downloads.arch_windows',
    items: [
      {
        labelKey: 'downloads.item_windows_zip',
        format: '.zip',
        filename: `polyglot-${VERSION_NUM}-x86_64-pc-windows-msvc.zip`,
        href: RELEASE_URLS.windowsZip,
        recommended: true,
      },
      {
        labelKey: 'downloads.item_windows_gui_exe',
        format: '.exe',
        filename: `polyglot-gui-${VERSION_NUM}-x86_64-pc-windows-msvc.exe`,
        href: RELEASE_URLS.windowsGuiExe,
      },
      {
        labelKey: 'downloads.item_windows_cli_exe',
        format: '.exe',
        filename: `polyglot-cli-${VERSION_NUM}-x86_64-pc-windows-msvc.exe`,
        href: RELEASE_URLS.windowsCliExe,
      },
    ],
  },
];
