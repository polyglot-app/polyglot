import { navigate } from 'astro:transitions/client';
import type { ReactNode } from 'react';
import { RootProvider } from 'fumadocs-ui/provider/astro';
import SearchDialog from '@/components/search';
import {
  LOCALE_OPTIONS,
  activeBuildLocale,
  docsBasePath,
  fumadocsTranslations,
  resolveLocale,
} from '@/i18n';

export interface ProviderProps {
  /** `Astro.url.pathname` */
  pathname: string;
  /** `Astro.params` */
  params: Record<string, string | undefined>;
  /** Active UI locale (defaults to build locale) */
  locale?: string;
  children?: ReactNode;
}

export function Provider({ pathname, params, locale, children }: ProviderProps) {
  const activeLocale = resolveLocale(locale ?? activeBuildLocale);
  const currentBase = docsBasePath(activeLocale);

  const handleLocaleChange = (nextLocaleRaw: string) => {
    const nextLocale = resolveLocale(nextLocaleRaw);
    if (nextLocale === activeLocale) return;
    const nextBase = docsBasePath(nextLocale);
    const currentPath = typeof window !== 'undefined' ? window.location.pathname : pathname;
    const relative = currentPath.startsWith(currentBase)
      ? currentPath.slice(currentBase.length)
      : '';
    const suffix = relative ? (relative.startsWith('/') ? relative : `/${relative}`) : '/';
    const hash = typeof window !== 'undefined' ? window.location.hash : '';
    const target = `${nextBase}${suffix}${hash}`;
    if (typeof window !== 'undefined') {
      const secure = window.location.protocol === 'https:' ? '; Secure' : '';
      document.cookie = `polyglot_locale=${encodeURIComponent(nextLocale)}; Path=/; Max-Age=31536000; SameSite=Lax${secure}`;
      window.location.assign(target);
    }
  };

  return (
    <RootProvider
      pathname={pathname}
      params={params}
      navigate={navigate}
      i18n={{
        locale: activeLocale,
        locales: LOCALE_OPTIONS.map((opt) => ({
          locale: opt.code,
          name: opt.nativeName,
        })),
        onLocaleChange: handleLocaleChange,
        translations: fumadocsTranslations(activeLocale),
      }}
      theme={{
        storageKey: 'polyglot-theme',
        defaultTheme: 'system',
        enableSystem: true,
      }}
      search={{ SearchDialog }}
    >
      {children}
    </RootProvider>
  );
}
