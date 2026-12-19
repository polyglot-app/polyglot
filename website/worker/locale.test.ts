import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import worker, { type WorkerEnv } from './index.ts';
import {
  matchSupportedLocale,
  parseAcceptLanguage,
  parseLocaleCookie,
  resolveRootRedirectLocale,
} from './locale.ts';

function createMockEnv(noindex = 'false'): {
  env: WorkerEnv;
  getFetchCount: () => number;
} {
  let fetchCount = 0;
  return {
    env: {
      NOINDEX: noindex,
      ASSETS: {
        async fetch(request: Request) {
          fetchCount += 1;
          return new Response(`asset:${new URL(request.url).pathname}`, {
            status: 200,
            headers: { 'Content-Type': 'text/html; charset=utf-8' },
          });
        },
      },
    },
    getFetchCount: () => fetchCount,
  };
}

describe('matchSupportedLocale', () => {
  it('matches exact and regional tags case-insensitively', () => {
    assert.equal(matchSupportedLocale('en'), 'en');
    assert.equal(matchSupportedLocale('EN-US'), 'en');
    assert.equal(matchSupportedLocale('fr'), 'fr');
    assert.equal(matchSupportedLocale('fr-CA'), 'fr');
    assert.equal(matchSupportedLocale('fr_FR'), 'fr');
    assert.equal(matchSupportedLocale('id-ID'), 'id');
    assert.equal(matchSupportedLocale('in-ID'), 'id');
  });

  it('returns null for unsupported or empty tags', () => {
    assert.equal(matchSupportedLocale(''), null);
    assert.equal(matchSupportedLocale('*'), null);
    assert.equal(matchSupportedLocale('de-DE'), null);
    assert.equal(matchSupportedLocale('ja'), null);
    assert.equal(matchSupportedLocale(null), null);
  });
});

describe('parseLocaleCookie', () => {
  it('reads a valid polyglot_locale cookie among other cookies', () => {
    assert.equal(parseLocaleCookie('foo=bar; polyglot_locale=fr; theme=dark'), 'fr');
    assert.equal(parseLocaleCookie('polyglot_locale=en'), 'en');
    assert.equal(parseLocaleCookie('polyglot_locale="id"'), 'id');
    assert.equal(parseLocaleCookie('polyglot_locale=fr-CA'), 'fr');
  });

  it('ignores missing, unsupported or malformed cookie values', () => {
    assert.equal(parseLocaleCookie(null), null);
    assert.equal(parseLocaleCookie(''), null);
    assert.equal(parseLocaleCookie('other=fr'), null);
    assert.equal(parseLocaleCookie('polyglot_locale=de'), null);
    assert.equal(parseLocaleCookie('polyglot_locale=%E0%A4%A'), null);
  });
});

describe('parseAcceptLanguage', () => {
  it('selects the highest quality supported language', () => {
    assert.equal(parseAcceptLanguage('fr-FR, fr;q=0.9, en-US;q=0.8, en;q=0.7'), 'fr');
    assert.equal(parseAcceptLanguage('de-DE, de;q=0.9, id-ID;q=0.8, en;q=0.5'), 'id');
    assert.equal(parseAcceptLanguage('en-US, en;q=0.9, fr;q=0.8'), 'en');
  });

  it('respects q=0 exclusions and tie-breaking by header order', () => {
    assert.equal(parseAcceptLanguage('fr;q=0, id;q=0.5'), 'id');
    assert.equal(parseAcceptLanguage('id;q=0.8, fr;q=0.8'), 'id');
    assert.equal(parseAcceptLanguage('fr;q=0.8, id;q=0.8'), 'fr');
  });

  it('handles missing, wildcard, malformed and oversized headers safely', () => {
    assert.equal(parseAcceptLanguage(null), null);
    assert.equal(parseAcceptLanguage('   '), null);
    assert.equal(parseAcceptLanguage('*'), null);
    assert.equal(parseAcceptLanguage('de-DE, ja;q=0.9'), null);
    assert.equal(parseAcceptLanguage('fr;q=invalid, id;q=0.5'), 'id');
    assert.equal(parseAcceptLanguage('fr;q=2.5, en;q=0.5'), 'en');
    const huge = `${'de-DE,'.repeat(400)}fr;q=1.0`;
    assert.equal(parseAcceptLanguage(huge), null);
  });
});

describe('resolveRootRedirectLocale', () => {
  it('prioritizes cookie override over Accept-Language', () => {
    const englishOverride = new Request('https://polyglotstudio.app/', {
      headers: {
        'Accept-Language': 'fr-FR, fr;q=0.9',
        Cookie: 'polyglot_locale=en',
      },
    });
    assert.equal(resolveRootRedirectLocale(englishOverride), null);

    const frenchOverride = new Request('https://polyglotstudio.app/', {
      headers: {
        'Accept-Language': 'en-US, en;q=0.9',
        Cookie: 'polyglot_locale=fr',
      },
    });
    assert.equal(resolveRootRedirectLocale(frenchOverride), 'fr');
  });

  it('falls back to Accept-Language when cookie is invalid', () => {
    const req = new Request('https://polyglotstudio.app/', {
      headers: {
        'Accept-Language': 'id-ID, en;q=0.5',
        Cookie: 'polyglot_locale=zz',
      },
    });
    assert.equal(resolveRootRedirectLocale(req), 'id');
  });
});

describe('worker fetch handler', () => {
  it('redirects GET / and HEAD / to matched non-default locale preserving query string', async () => {
    const { env, getFetchCount } = createMockEnv('false');
    const res = await worker.fetch(
      new Request('https://polyglotstudio.app/?utm_source=test', {
        method: 'GET',
        headers: { 'Accept-Language': 'fr-CA, fr;q=0.9, en;q=0.5' },
      }),
      env,
    );

    assert.equal(res.status, 302);
    assert.equal(res.headers.get('Location'), 'https://polyglotstudio.app/fr/?utm_source=test');
    assert.equal(res.headers.get('Vary'), 'Accept-Language, Cookie');
    assert.equal(res.headers.get('Cache-Control'), 'private, no-store');
    assert.equal(res.headers.get('X-Robots-Tag'), null);
    assert.equal(getFetchCount(), 0);

    const headRes = await worker.fetch(
      new Request('https://polyglotstudio.app/', {
        method: 'HEAD',
        headers: { 'Accept-Language': 'id-ID' },
      }),
      env,
    );
    assert.equal(headRes.status, 302);
    assert.equal(headRes.headers.get('Location'), 'https://polyglotstudio.app/id/');
  });

  it('serves / directly when defaulting to English or overridden by cookie', async () => {
    const { env, getFetchCount } = createMockEnv('false');
    const res = await worker.fetch(
      new Request('https://polyglotstudio.app/', {
        headers: {
          'Accept-Language': 'fr-FR, fr;q=0.9',
          Cookie: 'polyglot_locale=en',
        },
      }),
      env,
    );

    assert.equal(res.status, 200);
    assert.equal(await res.text(), 'asset:/');
    assert.equal(res.headers.get('Vary'), 'Accept-Language, Cookie');
    assert.equal(res.headers.get('X-Robots-Tag'), null);
    assert.equal(getFetchCount(), 1);
  });

  it('sets X-Robots-Tag on staging for both 302 redirects and 200 responses', async () => {
    const { env } = createMockEnv('true');

    const redirectRes = await worker.fetch(
      new Request('https://staging.polyglotstudio.app/', {
        headers: { 'Accept-Language': 'fr' },
      }),
      env,
    );
    assert.equal(redirectRes.status, 302);
    assert.equal(redirectRes.headers.get('X-Robots-Tag'), 'noindex, nofollow');

    const rootRes = await worker.fetch(
      new Request('https://staging.polyglotstudio.app/', {
        headers: { 'Accept-Language': 'en-US' },
      }),
      env,
    );
    assert.equal(rootRes.status, 200);
    assert.equal(rootRes.headers.get('X-Robots-Tag'), 'noindex, nofollow');
  });

  it('passes non-root paths and non-GET/HEAD requests straight through to ASSETS', async () => {
    const { env, getFetchCount } = createMockEnv('false');

    const subpage = await worker.fetch(
      new Request('https://polyglotstudio.app/fr/', {
        headers: { 'Accept-Language': 'en-US' },
      }),
      env,
    );
    assert.equal(subpage.status, 200);
    assert.equal(await subpage.text(), 'asset:/fr/');

    const postRoot = await worker.fetch(
      new Request('https://polyglotstudio.app/', {
        method: 'POST',
        headers: { 'Accept-Language': 'fr-FR' },
      }),
      env,
    );
    assert.equal(postRoot.status, 200);
    assert.equal(getFetchCount(), 2);
  });
});
