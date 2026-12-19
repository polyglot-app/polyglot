// @ts-check
import fs from 'node:fs';
import path from 'node:path';
import { defineConfig } from 'astro/config';

/**
 * Resolves `/docs` and `/docs/<subpath>` directory requests to their built
 * `index.html` files before Astro's `[locale]` dynamic route intercepts them.
 * @returns {import('vite').Plugin}
 */
function serveStaticDocs() {
  /**
   * @param {string} rootDir
   * @returns {import('vite').Connect.NextHandleFunction}
   */
  const createMiddleware = (rootDir) => (req, _res, next) => {
    if (!req.url) return next();

    const [rawPath, query] = req.url.split('?', 2);
    const isDocsPath =
      rawPath === '/docs' ||
      rawPath.startsWith('/docs/') ||
      /^\/[a-z]{2}\/docs(\/|$)/.test(rawPath);
    if (!isDocsPath) {
      return next();
    }

    const relPath = decodeURIComponent(rawPath).replace(/^\/+/, '');
    const candidate = path.join(rootDir, relPath, 'index.html');
    if (fs.existsSync(candidate) && fs.statSync(candidate).isFile()) {
      const normalized = rawPath.endsWith('/') ? `${rawPath}index.html` : `${rawPath}/index.html`;
      req.url = query ? `${normalized}?${query}` : normalized;
    }

    next();
  };

  return {
    name: 'serve-static-docs',
    configureServer(server) {
      server.middlewares.use(createMiddleware(server.config.publicDir));
    },
    configurePreviewServer(server) {
      const distDir = path.resolve(server.config.root, server.config.build.outDir);
      server.middlewares.use(createMiddleware(distDir));
    },
  };
}

export default defineConfig({
  site: process.env.SITE_URL || 'https://polyglotstudio.app',
  compressHTML: true,
  vite: {
    plugins: [serveStaticDocs()],
  },
});
