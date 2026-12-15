import enMessages from './en.json';

type MessageTree = {
  [key: string]: string | MessageTree;
};

const catalogs: Record<string, MessageTree> = {
  en: enMessages as MessageTree,
};

export const defaultLocale = 'en';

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
  locale: string = defaultLocale,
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
