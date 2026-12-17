import { getCollection } from 'astro:content';
import { llms, loader } from 'fumadocs-core/source';
import { toFumadocsSource } from '@fumadocs/astro/source';
import { t } from '@/i18n';
import { docsRoute } from './shared';

const docs = (await getCollection('docs')).map((entry) => ({
  ...entry,
  data: {
    ...entry.data,
    title: entry.data.title ? t(entry.data.title) : entry.data.title,
    description: entry.data.description ? t(entry.data.description) : undefined,
  },
}));

const meta = (await getCollection('meta')).map((entry) => ({
  ...entry,
  data: {
    ...entry.data,
    title: entry.data.title ? t(entry.data.title) : undefined,
    description: entry.data.description ? t(entry.data.description) : undefined,
  },
}));

export const source = loader(toFumadocsSource(docs, meta), {
  baseUrl: docsRoute,
});

export const docsLlms = llms(source, {
  renderPage: async (page) => `# ${page.data.title} (${page.url})

${await page.data.getText('processed')}`,
});
