import type { Locale } from './index';

const ACRONYMS_EN: Record<string, string> = {
  AGPL: 'GNU Affero General Public License',
  AI: 'Artificial Intelligence',
  API: 'Application Programming Interface',
  ARB: 'Application Resource Bundle',
  ASCII: 'American Standard Code for Information Interchange',
  'BCP 47': 'Best Current Practice 47',
  CAT: 'Computer-Assisted Translation',
  CE: 'Community Edition',
  CI: 'Continuous Integration',
  CLDR: 'Common Locale Data Repository',
  CLI: 'Command-Line Interface',
  CSV: 'Comma-Separated Values',
  DTD: 'Document Type Definition',
  FAQ: 'Frequently Asked Questions',
  GNU: "GNU's Not Unix",
  GUI: 'Graphical User Interface',
  ICU: 'International Components for Unicode',
  ID: 'Identifier',
  IR: 'Intermediate Representation',
  JSON: 'JavaScript Object Notation',
  MAUI: 'Multi-platform App UI',
  MDX: 'Markdown with JSX',
  MF2: 'MessageFormat 2',
  NEON: 'Nette Object Notation',
  OASIS: 'Organization for the Advancement of Structured Information Standards',
  P2P: 'Peer-to-Peer',
  PHP: 'PHP: Hypertext Preprocessor',
  RC: 'Resource Compiler',
  RESJSON: 'Resource JavaScript Object Notation',
  RESW: 'Windows Resource File',
  RESX: '.NET XML Resource File',
  RHEL: 'Red Hat Enterprise Linux',
  SCM: 'Source Control Management',
  TBX: 'TermBase eXchange',
  TOML: "Tom's Obvious, Minimal Language",
  TSV: 'Tab-Separated Values',
  UI: 'User Interface',
  'UTF-8': 'Unicode Transformation Format 8-bit',
  UWP: 'Universal Windows Platform',
  WPF: 'Windows Presentation Foundation',
  XAML: 'Extensible Application Markup Language',
  XLIFF: 'XML Localization Interchange File Format',
  XML: 'Extensible Markup Language',
  YAML: "YAML Ain't Markup Language",
};

const ACRONYMS_FR: Record<string, string> = {
  ...ACRONYMS_EN,
  AI: 'Intelligence Artificielle',
  API: "Interface de Programmation d'Application",
  CAT: 'Traduction Assistée par Ordinateur',
  CI: 'Intégration Continue',
  CLI: 'Interface en Ligne de Commande',
  CSV: 'Valeurs Séparées par des Virgules',
  FAQ: 'Foire aux Questions',
  GUI: 'Interface Graphique',
  IA: 'Intelligence Artificielle',
  ID: 'Identifiant',
  IR: 'Représentation Intermédiaire',
  P2P: 'Pair-à-pair',
  SCM: 'Gestion de Code Source',
  TAO: 'Traduction Assistée par Ordinateur',
  TSV: 'Valeurs Séparées par des Tabulations',
  UI: 'Interface Utilisateur',
};

const ACRONYMS_ID: Record<string, string> = {
  ...ACRONYMS_EN,
  AI: 'Kecerdasan Buatan',
  CLI: 'Antarmuka Baris Perintah',
  FAQ: 'Pertanyaan yang Sering Diajukan',
  GUI: 'Antarmuka Pengguna Grafis',
  SCM: 'Manajemen Kode Sumber',
  UI: 'Antarmuka Pengguna',
};

const MAPS: Record<Locale, Record<string, string>> = {
  en: ACRONYMS_EN,
  fr: ACRONYMS_FR,
  id: ACRONYMS_ID,
};

function buildRegex(map: Record<string, string>): RegExp {
  const keys = Object.keys(map)
    .sort((a, b) => b.length - a.length)
    .map((k) => k.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  return new RegExp(`(?<![A-Za-z0-9._-])(${keys.join('|')})(?![A-Za-z0-9_-])`, 'g');
}

const REGEXES: Record<Locale, RegExp> = {
  en: buildRegex(ACRONYMS_EN),
  fr: buildRegex(ACRONYMS_FR),
  id: buildRegex(ACRONYMS_ID),
};

function escapeHtml(input: string): string {
  return input
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

/**
 * Looks up the localized expansion of an acronym (useful for `title` attributes on menu links).
 */
export function abbrTitle(acronym: string, locale: Locale = 'en'): string | undefined {
  const map = MAPS[locale] ?? MAPS.en;
  return map[acronym];
}

/**
 * Escapes `text` for safe HTML rendering and wraps known acronyms in `<abbr title="...">` elements.
 */
export function formatAbbrHtml(text: string, locale: Locale = 'en'): string {
  const map = MAPS[locale] ?? MAPS.en;
  const regex = REGEXES[locale] ?? REGEXES.en;
  regex.lastIndex = 0;

  let out = '';
  let lastIdx = 0;
  let match: RegExpExecArray | null;
  while ((match = regex.exec(text)) !== null) {
    const start = match.index;
    const token = match[1];
    const expansion = map[token];
    if (!expansion) {
      continue;
    }
    if (start > lastIdx) {
      out += escapeHtml(text.slice(lastIdx, start));
    }
    out += `<abbr title="${escapeHtml(expansion)}">${escapeHtml(token)}</abbr>`;
    lastIdx = start + token.length;
  }
  if (lastIdx < text.length) {
    out += escapeHtml(text.slice(lastIdx));
  }
  return out;
}
