import type { APIRoute } from 'astro';
import { document } from '../lib/openapi';

// 标准 OpenAPI 3.1 JSON，喂给 Swagger UI、Redoc、Postman、SDK 生成器。
export const GET: APIRoute = () =>
  new Response(JSON.stringify(document, null, 2), {
    headers: {
      'content-type': 'application/json; charset=utf-8',
      'cache-control': 'no-cache',
    },
  });
