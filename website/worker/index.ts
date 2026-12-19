import { resolveRootRedirectLocale } from './locale.ts';

export interface WorkerEnv {
  ASSETS: {
    fetch(request: Request): Promise<Response>;
  };
  NOINDEX?: string;
}

function mergeVaryHeader(headers: Headers, tokens: readonly string[]): void {
  const existing = (headers.get('Vary') ?? '')
    .split(',')
    .map((item) => item.trim())
    .filter(Boolean);
  const seen = new Set(existing.map((item) => item.toLowerCase()));

  for (const token of tokens) {
    if (!seen.has(token.toLowerCase())) {
      existing.push(token);
      seen.add(token.toLowerCase());
    }
  }

  if (existing.length > 0) {
    headers.set('Vary', existing.join(', '));
  }
}

function applyStagingNoindex(headers: Headers, env: WorkerEnv): void {
  if (env.NOINDEX === 'true') {
    headers.set('X-Robots-Tag', 'noindex, nofollow');
  }
}

export default {
  async fetch(request: Request, env: WorkerEnv): Promise<Response> {
    try {
      const url = new URL(request.url);
      const isRootDocumentRequest =
        url.pathname === '/' && (request.method === 'GET' || request.method === 'HEAD');

      if (isRootDocumentRequest) {
        const targetLocale = resolveRootRedirectLocale(request);
        if (targetLocale) {
          const location = new URL(`/${targetLocale}/${url.search}`, url.origin).toString();
          const headers = new Headers({
            Location: location,
            Vary: 'Accept-Language, Cookie',
            'Cache-Control': 'private, no-store',
          });
          applyStagingNoindex(headers, env);
          return new Response(null, { status: 302, headers });
        }

        const assetResponse = await env.ASSETS.fetch(request);
        const headers = new Headers(assetResponse.headers);
        mergeVaryHeader(headers, ['Accept-Language', 'Cookie']);
        applyStagingNoindex(headers, env);
        return new Response(assetResponse.body, {
          status: assetResponse.status,
          statusText: assetResponse.statusText,
          headers,
        });
      }
    } catch {
      // Fail open: never block the root page if locale detection fails unexpectedly.
    }

    return env.ASSETS.fetch(request);
  },
};
