import type { Translations } from 'fumadocs-ui/i18n';
import enMessages from './en.json';
import frMessages from './fr.json';
import idMessages from './id.json';

type MessageTree = {
  [key: string]: string | MessageTree;
};

export const SUPPORTED_LOCALES = ['en', 'fr', 'id'] as const;
export type Locale = (typeof SUPPORTED_LOCALES)[number];
export const defaultLocale: Locale = 'en';

export const LOCALE_OPTIONS: ReadonlyArray<{ code: Locale; nativeName: string }> = [
  { code: 'en', nativeName: 'English' },
  { code: 'fr', nativeName: 'Français' },
  { code: 'id', nativeName: 'Bahasa Indonesia' },
];

const catalogs: Record<Locale, MessageTree> = {
  en: enMessages as MessageTree,
  fr: frMessages as MessageTree,
  id: idMessages as MessageTree,
};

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

export function resolveLocale(locale?: string): Locale {
  if (locale && (SUPPORTED_LOCALES as readonly string[]).includes(locale)) {
    return locale as Locale;
  }
  return defaultLocale;
}

export const activeBuildLocale: Locale = resolveLocale(
  (import.meta.env?.PUBLIC_DOCS_LOCALE as string | undefined) ??
    (typeof process !== 'undefined' ? process.env.PUBLIC_DOCS_LOCALE || process.env.DOCS_LOCALE : undefined),
);

export function docsBasePath(locale: Locale = activeBuildLocale): string {
  return locale === defaultLocale ? '/docs' : `/${locale}/docs`;
}

export function siteHomePath(locale: Locale = activeBuildLocale): string {
  return locale === defaultLocale ? '/' : `/${locale}/`;
}

function formatIcuTemplate(
  template: string,
  params?: Record<string, string | number>,
): string {
  let out = '';
  for (let i = 0; i < template.length; i += 1) {
    const ch = template[i];
    if (ch === "'") {
      if (template[i + 1] === "'") {
        out += "'";
        i += 1;
        continue;
      }
      if (
        (template[i + 1] === '{' || template[i + 1] === '}') &&
        template[i + 2] === "'"
      ) {
        out += template[i + 1];
        i += 2;
        continue;
      }
    }
    if (ch === '{' && params) {
      const close = template.indexOf('}', i + 1);
      if (close !== -1) {
        const name = template.slice(i + 1, close);
        if (/^[A-Za-z0-9_]+$/.test(name) && Object.prototype.hasOwnProperty.call(params, name)) {
          out += String(params[name]);
          i = close;
          continue;
        }
      }
    }
    out += ch;
  }
  return out;
}

/**
 * Resolves a compiled message from the Polyglot-generated catalog for `locale`
 * (defaulting to `"en"`), interpolating `{var}` placeholders when provided.
 */
export function t(
  key: string,
  params?: Record<string, string | number>,
  locale?: string,
): string {
  const loc = resolveLocale(locale ?? activeBuildLocale);
  const catalog = catalogs[loc] ?? catalogs[defaultLocale];
  const template = lookup(catalog, key) ?? lookup(catalogs[defaultLocale], key) ?? key;
  return formatIcuTemplate(template, params);
}

/**
 * Builds the full Fumadocs UI translations map from the Polyglot catalog.
 */
export function fumadocsTranslations(locale?: string): Record<keyof Translations, string> {
  const tr = (key: string) => t(key, undefined, locale);

  return {
    displayName: tr('ui.display_name'),
    'Ask AI(AI chat button)': tr('ui.actions.ask_ai'),
    'Back to Home(404 not found page)': tr('ui.not_found.back_home'),
    'Choose a language(language switcher)': tr('ui.language.choose'),
    'Close Banner(banner)(aria-label)': tr('ui.banner.close'),
    'Close Search(search dialog)(aria-label)': tr('ui.search.close'),
    'Close Sidebar(aria-label)': tr('ui.sidebar.close_aria'),
    'Close Sidebar(sidebar)(aria-label)': tr('ui.sidebar.close'),
    'Close(image zoom)(aria-label)': tr('ui.image.close'),
    'Collapse Sidebar(sidebar)(aria-label)': tr('ui.sidebar.collapse'),
    'Copied Anchor Link(heading anchor)(aria-label)': tr('ui.heading.copied'),
    'Copied Link(accordion)(aria-label)': tr('ui.accordion.copied'),
    'Copied Markdown(page actions)': tr('ui.actions.copied_markdown'),
    'Copied Text(code block)(aria-label)': tr('ui.code.copied'),
    'Copy Anchor Link(heading anchor)(aria-label)': tr('ui.heading.copy'),
    'Copy Link(accordion)(aria-label)': tr('ui.accordion.copy'),
    'Copy Markdown(page actions)': tr('ui.actions.copy_markdown'),
    'Copy Text(code block)(aria-label)': tr('ui.code.copy'),
    'Dark(theme switcher)(aria-label)': tr('ui.theme.dark'),
    'Default(type table)': tr('ui.type_table.default'),
    'Edit on GitHub(edit page)': tr('ui.page.edit_on_github'),
    'Hide Sidebar(sidebar)': tr('ui.sidebar.hide'),
    'Image Thumbnails(image zoom)(aria-label)': tr('ui.image.thumbnails'),
    'Image Viewer(image zoom)(aria-label)': tr('ui.image.viewer'),
    'Images(image zoom)(aria-label)': tr('ui.image.images'),
    'Language(language switcher)': tr('ui.language.label'),
    'Last updated on(page footer)': tr('ui.page.last_updated'),
    'Layout Tab(layout tab trigger)': tr('ui.nav.layout_tab'),
    'Light(theme switcher)(aria-label)': tr('ui.theme.light'),
    'Next Page(pagination)': tr('ui.pagination.next'),
    'No Headings(table of contents)': tr('ui.toc.no_headings'),
    'No results found(search dialog)': tr('ui.search.no_results'),
    'On this page(table of contents)': tr('ui.toc.on_this_page'),
    'Open Search(search trigger)(aria-label)': tr('ui.search.open'),
    'Open Sidebar(aria-label)': tr('ui.sidebar.open_aria'),
    'Open Sidebar(sidebar)(aria-label)': tr('ui.sidebar.open'),
    'Open in ChatGPT(page actions)': tr('ui.actions.open_chatgpt'),
    'Open in Claude(page actions)': tr('ui.actions.open_claude'),
    'Open in Cursor(page actions)': tr('ui.actions.open_cursor'),
    'Open in GitHub(page actions)': tr('ui.actions.open_github'),
    'Open in Scira AI(page actions)': tr('ui.actions.open_scira'),
    'Open(page actions)': tr('ui.actions.open'),
    'Options(aria-label)': tr('ui.nav.options'),
    'Page Not Found(404 not found page)': tr('ui.not_found.title'),
    'Parameters(type table)': tr('ui.type_table.parameters'),
    'Previous Page(pagination)': tr('ui.pagination.previous'),
    'Prop(type table)': tr('ui.type_table.prop'),
    'Read {url}, I want to ask questions about it.(page actions)': tr('ui.actions.ask_prompt'),
    'Returns(type table)': tr('ui.type_table.returns'),
    'Search failed(search dialog)': tr('ui.search.failed'),
    'Search failed, showing results for {query}(search dialog)': tr('ui.search.failed_for_query'),
    'Search(search dialog)': tr('ui.search.dialog'),
    'Search(search trigger)': tr('ui.search.trigger'),
    'Show Sidebar(sidebar)': tr('ui.sidebar.show'),
    'Skip to Content(skip link)': tr('ui.nav.skip_to_content'),
    'System(theme switcher)(aria-label)': tr('ui.theme.system'),
    'Table of Contents(inline table of contents)': tr('ui.toc.inline_title'),
    'The page you are looking for might have been removed, had its name changed, or is temporarily unavailable.(404 not found page)':
      tr('ui.not_found.description'),
    'Theme(site menu)': tr('ui.theme.label'),
    'Toggle Menu(home layout header)(aria-label)': tr('ui.nav.toggle_menu'),
    'Toggle Theme(theme switcher)(aria-label)': tr('ui.theme.toggle'),
    'Type(type table)': tr('ui.type_table.type'),
    'View as Markdown(page actions)': tr('ui.actions.view_markdown'),
    'Zoom In(image zoom)(aria-label)': tr('ui.image.zoom_in'),
    'Zoom Out(image zoom)(aria-label)': tr('ui.image.zoom_out'),
    'carousel(image zoom)(aria-roledescription)': tr('ui.image.carousel'),
    'slide(image zoom)(aria-roledescription)': tr('ui.image.slide'),
    '{index} of {total}(image zoom)': tr('ui.image.counter'),
  };
}
