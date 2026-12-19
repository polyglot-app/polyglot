// @ts-check
import { defineConfig } from 'astro/config';
import tailwindcss from '@tailwindcss/vite';
import fumadocs from '@fumadocs/astro';
import { rehypeCodeDefaultOptions } from 'fumadocs-core/mdx-plugins';
import { transformerMf2 } from './src/lib/mf2-highlight.ts';

const docsLocale = (process.env.PUBLIC_DOCS_LOCALE || process.env.DOCS_LOCALE || 'en').trim();
const docsBase = docsLocale === 'en' ? '/docs' : `/${docsLocale}/docs`;

export default defineConfig({
  site: process.env.SITE_URL || 'https://polyglotstudio.app',
  base: docsBase,
  compressHTML: true,
  integrations: [
    fumadocs({
      components: './src/components/mdx.tsx',
      rehypeCodeOptions: {
        fallbackLanguage: 'text',
        parseMetaString(metaString, node, tree) {
          const base = rehypeCodeDefaultOptions.parseMetaString?.(metaString, node, tree) ?? {};
          const head = node.children?.[0];
          const classes =
            head && head.type === 'element' && Array.isArray(head.properties?.className)
              ? head.properties.className
              : [];
          if (classes.includes('language-mf2')) {
            return { ...base, _lang: 'mf2' };
          }
          return base;
        },
        transformers: [
          ...(rehypeCodeDefaultOptions.transformers ?? []),
          transformerMf2(),
        ],
      },
    }),
  ],
  vite: {
    plugins: [tailwindcss()],
  },
});
