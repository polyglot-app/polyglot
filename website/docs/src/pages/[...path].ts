import type { APIRoute, GetStaticPaths } from 'astro';
import { docsLlms } from '@/lib/source';
import { docsRoute } from '@/lib/shared';

export const prerender = true;

const docsPrefix = `${docsRoute}/`;
const docsRootMd = `${docsRoute}.md`;

function toRouteParam(llmsPath: string): string {
  if (llmsPath === docsRootMd) return 'index.md';
  if (llmsPath.startsWith(docsPrefix)) return llmsPath.slice(docsPrefix.length);
  return llmsPath.slice(1);
}

function fromRouteParam(param: string): string {
  if (param === 'index.md') return docsRootMd;
  if (param.endsWith('.md')) return `${docsPrefix}${param}`;
  return `/${param}`;
}

export const getStaticPaths = (async () => {
  const paths: { params: { path: string } }[] = [];
  for (const path of await docsLlms.files()) {
    paths.push({ params: { path: decodeURI(toRouteParam(path)) } });
  }
  return paths;
}) satisfies GetStaticPaths;

export const GET: APIRoute = async ({ params }) =>
  (await docsLlms.serve(fromRouteParam(params.path ?? '')))!;
