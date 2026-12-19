import { createGetUrl } from 'fumadocs-core/source';
import { activeBuildLocale, docsBasePath } from '@/i18n';

export const appName = 'Polyglot';
export const docsRoute = docsBasePath(activeBuildLocale);
export const docsImageRoute = `${docsRoute}/og`;

export const gitConfig = {
  user: 'polyglot-app',
  repo: 'polyglot',
  branch: 'main',
};

const getImageUrl = createGetUrl(docsImageRoute);

export function getPageImageUrl(page: { slugs: string[]; locale?: string }) {
  const segments = [...page.slugs, 'image.webp'];

  return { segments, url: getImageUrl(segments, page.locale) };
}
