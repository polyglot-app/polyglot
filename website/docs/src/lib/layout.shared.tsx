import type { BaseLayoutProps } from 'fumadocs-ui/layouts/shared';
import { appName, docsRoute, gitConfig } from './shared';

export function baseOptions(): BaseLayoutProps {
  return {
    nav: {
      url: docsRoute,
      title: (
        <span className="inline-flex items-center gap-2.5 font-semibold tracking-tight text-fd-foreground">
          <img
            src={`${docsRoute}/logo.svg`}
            alt=""
            width={26}
            height={26}
            className="rounded-[6px]"
          />
          <span>{appName}</span>
        </span>
      ),
    },
    links: [
      {
        text: 'Website',
        url: '/',
      },
    ],
    githubUrl: `https://github.com/${gitConfig.user}/${gitConfig.repo}`,
  };
}
