import { navigate } from 'astro:transitions/client';
import type { ReactNode } from 'react';
import { RootProvider } from 'fumadocs-ui/provider/astro';
import SearchDialog from '@/components/search';
import { fumadocsTranslations, resolveLocale } from '@/i18n';

export interface ProviderProps {
  /** `Astro.url.pathname` */
  pathname: string;
  /** `Astro.params` */
  params: Record<string, string | undefined>;
  /** Active UI locale (defaults to `"en"`) */
  locale?: string;
  children?: ReactNode;
}

export function Provider({ pathname, params, locale, children }: ProviderProps) {
  const activeLocale = resolveLocale(locale);

  return (
    <RootProvider
      pathname={pathname}
      params={params}
      navigate={navigate}
      i18n={{
        locale: activeLocale,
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
