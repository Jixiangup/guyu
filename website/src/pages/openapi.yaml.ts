import type { APIRoute } from 'astro';
import { openApiYaml } from '../lib/openapi';

// 原始 YAML 原样下发，方便直接 curl 下来交给别的工具。
export const GET: APIRoute = () =>
  new Response(openApiYaml, {
    headers: {
      'content-type': 'application/yaml; charset=utf-8',
      'cache-control': 'no-cache',
    },
  });
