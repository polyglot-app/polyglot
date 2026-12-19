import type { BaseLayoutProps } from 'fumadocs-ui/layouts/shared';
import { activeBuildLocale, resolveLocale, siteHomePath, t } from '@/i18n';
import { docsRoute, gitConfig } from './shared';

export function baseOptions(locale?: string): BaseLayoutProps {
  const activeLocale = resolveLocale(locale ?? activeBuildLocale);
  return {
    i18n: true,
    nav: {
      url: siteHomePath(activeLocale),
      title: (
        <span className="inline-flex items-center gap-2.5 font-semibold tracking-tight text-fd-foreground">
          <img
            src={`${docsRoute}/logo.svg`}
            alt=""
            width={26}
            height={26}
            className="rounded-[6px]"
          />
          <span>{t('nav.brand', undefined, activeLocale)}</span>
        </span>
      ),
    },
    githubUrl: `https://github.com/${gitConfig.user}/${gitConfig.repo}`,
  };
}
