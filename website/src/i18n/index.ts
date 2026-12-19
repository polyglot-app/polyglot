import enMessages from './en.json';
import frMessages from './fr.json';
import idMessages from './id.json';
import { abbrTitle, formatAbbrHtml } from './abbr';
import {
  DEFAULT_LOCALE,
  LOCALE_COOKIE_NAME,
  SUPPORTED_LOCALE_CODES,
  type Locale,
} from './locales.generated';

export { abbrTitle, formatAbbrHtml, DEFAULT_LOCALE, LOCALE_COOKIE_NAME, SUPPORTED_LOCALE_CODES };
export type { Locale };

type MessageTree = {
  [key: string]: string | MessageTree;
};

export interface LocaleInfo {
  code: Locale;
  nativeName: string;
}

const NATIVE_NAMES: Partial<Record<string, string>> = {
  en: 'English',
  fr: 'Français',
  id: 'Bahasa Indonesia',
};

function nativeNameFor(code: string): string {
  const override = NATIVE_NAMES[code];
  if (override) return override;
  try {
    const display = new Intl.DisplayNames([code], { type: 'language' }).of(code);
    if (display) return display.charAt(0).toUpperCase() + display.slice(1);
  } catch {
    // Fall back to the raw locale code when Intl.DisplayNames cannot format it.
  }
  return code;
}

export const SUPPORTED_LOCALES: ReadonlyArray<LocaleInfo> = SUPPORTED_LOCALE_CODES.map((code) => ({
  code,
  nativeName: nativeNameFor(code),
}));

const catalogs: Record<Locale, MessageTree> = {
  en: enMessages as MessageTree,
  fr: frMessages as MessageTree,
  id: idMessages as MessageTree,
};

export const defaultLocale: Locale = DEFAULT_LOCALE;

export function localePath(locale: Locale): string {
  return `/${locale}/`;
}

export function docsPath(locale: Locale): string {
  return locale === defaultLocale ? '/docs/' : `/${locale}/docs/`;
}

function lookup(tree: MessageTree, path: string): string | undefined {
  const parts = path.split('.');
  let current: string | MessageTree | undefined = tree;
  for (const part of parts) {
    if (typeof current !== 'object' || current === null) {
      return undefined;
    }
    current = current[part];
  }
  return typeof current === 'string' ? current : undefined;
}

/**
 * Resolves a compiled message from the Polyglot-generated catalog for `locale`
 * (defaulting to `"en"`), interpolating `{var}` placeholders when provided.
 */
export function t(
  key: string,
  params?: Record<string, string | number>,
  locale: Locale = defaultLocale,
): string {
  const catalog = catalogs[locale] ?? catalogs[defaultLocale];
  const template = lookup(catalog, key) ?? lookup(catalogs[defaultLocale], key) ?? key;
  if (!params) {
    return template;
  }
  return template.replace(/\{([A-Za-z0-9_]+)\}/g, (match, name: string) =>
    Object.prototype.hasOwnProperty.call(params, name) ? String(params[name]) : match,
  );
}

/**
 * Resolves a compiled message and wraps known acronyms in `<abbr title="...">` elements
 * for safe rendering via Astro `set:html`.
 */
export function tHtml(
  key: string,
  params?: Record<string, string | number>,
  locale: Locale = defaultLocale,
): string {
  return formatAbbrHtml(t(key, params, locale), locale);
}
