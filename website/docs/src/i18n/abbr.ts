const ACRONYMS_EN: Record<string, string> = {
  AGPL: 'GNU Affero General Public License',
  AI: 'Artificial Intelligence',
  ANSI: 'American National Standards Institute',
  API: 'Application Programming Interface',
  ARB: 'Application Resource Bundle',
  ASCII: 'American Standard Code for Information Interchange',
  'BCP 47': 'Best Current Practice 47',
  BiDi: 'Bidirectional',
  CAT: 'Computer-Assisted Translation',
  CI: 'Continuous Integration',
  CLDR: 'Common Locale Data Repository',
  CLI: 'Command-Line Interface',
  CRDT: 'Conflict-Free Replicated Data Type',
  CSV: 'Comma-Separated Values',
  DNT: 'Do Not Translate',
  DTD: 'Document Type Definition',
  FTS5: 'Full-Text Search 5',
  GNU: "GNU's Not Unix",
  GUI: 'Graphical User Interface',
  ICU: 'International Components for Unicode',
  ID: 'Identifier',
  IR: 'Intermediate Representation',
  ISO: 'International Organization for Standardization',
  JSON: 'JavaScript Object Notation',
  MAUI: 'Multi-platform App UI',
  MF2: 'MessageFormat 2',
  NEON: 'Nette Object Notation',
  OASIS: 'Organization for the Advancement of Structured Information Standards',
  OS: 'Operating System',
  P2P: 'Peer-to-Peer',
  PHP: 'PHP: Hypertext Preprocessor',
  RC: 'Resource Compiler',
  RESJSON: 'Resource JavaScript Object Notation',
  RESW: 'Windows Resource File',
  RESX: '.NET XML Resource File',
  RHEL: 'Red Hat Enterprise Linux',
  SQL: 'Structured Query Language',
  TBX: 'TermBase eXchange',
  TM: 'Translation Memory',
  TOML: "Tom's Obvious, Minimal Language",
  TSV: 'Tab-Separated Values',
  TTY: 'Teletypewriter',
  UI: 'User Interface',
  'UTF-8': 'Unicode Transformation Format 8-bit',
  UUID: 'Universally Unique Identifier',
  UUIDv4: 'Universally Unique Identifier Version 4',
  UWP: 'Universal Windows Platform',
  WAL: 'Write-Ahead Logging',
  WPF: 'Windows Presentation Foundation',
  XAML: 'Extensible Application Markup Language',
  XDG: 'X Desktop Group',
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
  GUI: 'Interface Graphique',
  IA: 'Intelligence Artificielle',
  ID: 'Identifiant',
  IR: 'Représentation Intermédiaire',
  TAO: 'Traduction Assistée par Ordinateur',
  TSV: 'Valeurs Séparées par des Tabulations',
  UI: 'Interface Utilisateur',
};

const ACRONYMS_ID: Record<string, string> = {
  ...ACRONYMS_EN,
  AI: 'Kecerdasan Buatan',
  CLI: 'Antarmuka Baris Perintah',
  GUI: 'Antarmuka Pengguna Grafis',
  UI: 'Antarmuka Pengguna',
};

function buildRegex(map: Record<string, string>): RegExp {
  const keys = Object.keys(map)
    .sort((a, b) => b.length - a.length)
    .map((k) => k.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  return new RegExp(`(?<![A-Za-z0-9._-])(${keys.join('|')})(?![A-Za-z0-9_-])`, 'g');
}

const REGEX_EN = buildRegex(ACRONYMS_EN);
const REGEX_FR = buildRegex(ACRONYMS_FR);
const REGEX_ID = buildRegex(ACRONYMS_ID);

export interface TextSegment {
  text: string;
  abbrTitle?: string;
}

/**
 * Splits a plain-text segment into runs of normal text and acronym tokens with their expansions.
 */
export function splitAcronymSegments(text: string, locale?: string): TextSegment[] {
  const lower = locale?.toLowerCase() ?? '';
  const isFr = lower.startsWith('fr');
  const isId = lower.startsWith('id');
  const map = isFr ? ACRONYMS_FR : isId ? ACRONYMS_ID : ACRONYMS_EN;
  const regex = isFr ? REGEX_FR : isId ? REGEX_ID : REGEX_EN;
  regex.lastIndex = 0;

  const segments: TextSegment[] = [];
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
      segments.push({ text: text.slice(lastIdx, start) });
    }
    segments.push({ text: token, abbrTitle: expansion });
    lastIdx = start + token.length;
  }

  if (lastIdx < text.length) {
    segments.push({ text: text.slice(lastIdx) });
  }

  return segments;
}
