export const GITHUB_REPO = 'https://github.com/polyglot-app/polyglot';
export const RELEASE_VERSION = 'v0.1.0';
const VERSION_NUM = RELEASE_VERSION.replace(/^v/, '');
const BASE = `${GITHUB_REPO}/releases/download/${RELEASE_VERSION}`;

export const RELEASE_URLS = {
  releasePage: `${GITHUB_REPO}/releases/tag/${RELEASE_VERSION}`,
  allReleases: `${GITHUB_REPO}/releases`,
  macosDmg: `${BASE}/Polyglot-${VERSION_NUM}-aarch64-apple-darwin.dmg`,
  macosAppZip: `${BASE}/Polyglot-${VERSION_NUM}-aarch64-apple-darwin.app.zip`,
  macosCli: `${BASE}/polyglot-cli-${VERSION_NUM}-aarch64-apple-darwin.tar.gz`,
  windowsZip: `${BASE}/polyglot-${VERSION_NUM}-x86_64-pc-windows-msvc.zip`,
  windowsGuiExe: `${BASE}/polyglot-gui-${VERSION_NUM}-x86_64-pc-windows-msvc.exe`,
  linuxTarGz: `${BASE}/polyglot-${VERSION_NUM}-linux-x86_64.tar.gz`,
  linuxDeb: `${BASE}/polyglot-gui_${VERSION_NUM}_amd64.deb`,
  linuxRpm: `${BASE}/polyglot-gui-${VERSION_NUM}-1.x86_64.rpm`,
  linuxArch: `${BASE}/polyglot-${VERSION_NUM}-1-x86_64.pkg.tar.zst`,
  checksums: `${BASE}/SHA256SUMS.txt`,
} as const;
