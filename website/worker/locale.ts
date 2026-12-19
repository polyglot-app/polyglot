import {
  DEFAULT_LOCALE,
  LOCALE_COOKIE_NAME,
  SUPPORTED_LOCALE_CODES,
  type Locale,
} from '../src/i18n/locales.generated.ts';

const MAX_HEADER_LENGTH = 1024;
const MAX_LANGUAGE_RANGES = 32;
const QUALITY_PATTERN = /^(?:0(?:\.\d{0,3})?|1(?:\.0{0,3})?)$/;

/**
 * Legacy ISO 639-1 aliases mapped to their canonical BCP 47 primary subtags.
 */
const LEGACY_PRIMARY_ALIASES: Readonly<Record<string, string>> = {
  in: 'id', // Legacy Indonesian code still sent by older Android WebViews / JVMs
};

const SUPPORTED_SET: ReadonlySet<string> = new Set(SUPPORTED_LOCALE_CODES);

/**
 * Matches a single BCP 47 language tag (or raw locale code) to a supported
 * website locale, returning `null` if unsupported or invalid.
 */
export function matchSupportedLocale(rawTag: string | null | undefined): Locale | null {
  if (!rawTag) return null;
  const normalized = rawTag.trim().toLowerCase().replace(/_/g, '-');
  if (!normalized || normalized === '*') return null;

  if (SUPPORTED_SET.has(normalized)) {
    return normalized as Locale;
  }

  const primaryRaw = normalized.split('-', 1)[0];
  if (!primaryRaw) return null;

  const primary = LEGACY_PRIMARY_ALIASES[primaryRaw] ?? primaryRaw;
  if (SUPPORTED_SET.has(primary)) {
    return primary as Locale;
  }

  return null;
}

/**
 * Reads and validates the `polyglot_locale` override cookie from a `Cookie`
 * request header. Returns `null` when absent or invalid.
 */
export function parseLocaleCookie(cookieHeader: string | null): Locale | null {
  if (!cookieHeader) return null;
  const bounded = cookieHeader.slice(0, MAX_HEADER_LENGTH * 4);
  const parts = bounded.split(';');

  for (const part of parts) {
    const eqIndex = part.indexOf('=');
    if (eqIndex === -1) continue;

    const name = part.slice(0, eqIndex).trim();
    if (name !== LOCALE_COOKIE_NAME) continue;

    let rawValue = part.slice(eqIndex + 1).trim();
    if (!rawValue) return null;

    // Strip optional surrounding double quotes per RFC 6265.
    if (rawValue.length >= 2 && rawValue.startsWith('"') && rawValue.endsWith('"')) {
      rawValue = rawValue.slice(1, -1).trim();
    }

    let decoded = rawValue;
    try {
      decoded = decodeURIComponent(rawValue);
    } catch {
      // Malformed percent-encoding: fall back to raw value, which will be rejected if invalid.
    }

    return matchSupportedLocale(decoded);
  }

  return null;
}

interface ParsedRange {
  tag: string;
  q: number;
  index: number;
}

/**
 * Parses an RFC 9110 `Accept-Language` header and returns the highest-priority
 * supported locale (including `DEFAULT_LOCALE`), or `null` when none match.
 */
export function parseAcceptLanguage(header: string | null): Locale | null {
  if (!header) return null;
  const trimmed = header.trim();
  if (!trimmed) return null;

  const bounded = trimmed.slice(0, MAX_HEADER_LENGTH);
  const rawParts = bounded.split(',');
  const candidates: ParsedRange[] = [];

  for (let i = 0; i < rawParts.length && candidates.length < MAX_LANGUAGE_RANGES; i += 1) {
    const part = rawParts[i].trim();
    if (!part) continue;

    const segments = part.split(';');
    const tag = segments[0].trim();
    if (!tag) continue;

    let q = 1;
    let valid = true;

    for (let j = 1; j < segments.length; j += 1) {
      const param = segments[j].trim();
      if (!param) continue;
      const eq = param.indexOf('=');
      if (eq === -1) continue;

      const key = param.slice(0, eq).trim().toLowerCase();
      if (key !== 'q') continue;

      const val = param.slice(eq + 1).trim();
      if (!QUALITY_PATTERN.test(val)) {
        valid = false;
        break;
      }
      q = Number.parseFloat(val);
    }

    if (!valid || Number.isNaN(q) || q <= 0) {
      continue;
    }

    candidates.push({ tag, q, index: i });
  }

  if (candidates.length === 0) {
    return null;
  }

  // Sort by quality descending; preserve original header order on ties.
  candidates.sort((a, b) => (b.q !== a.q ? b.q - a.q : a.index - b.index));

  for (const candidate of candidates) {
    if (candidate.tag === '*') {
      return null;
    }
    const matched = matchSupportedLocale(candidate.tag);
    if (matched) {
      return matched;
    }
  }

  return null;
}

/**
 * Resolves whether a request to `/` should redirect to a non-default locale
 * path (e.g. `fr` -> `/fr/`). Returns `null` to serve `/` directly.
 */
export function resolveRootRedirectLocale(request: Request): Locale | null {
  try {
    const cookieLocale = parseLocaleCookie(request.headers.get('cookie'));
    if (cookieLocale) {
      return cookieLocale === DEFAULT_LOCALE ? null : cookieLocale;
    }

    const headerLocale = parseAcceptLanguage(request.headers.get('accept-language'));
    if (headerLocale && headerLocale !== DEFAULT_LOCALE) {
      return headerLocale;
    }

    return null;
  } catch {
    return null;
  }
}
