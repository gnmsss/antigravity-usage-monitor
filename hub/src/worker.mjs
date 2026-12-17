// Cloudflare Workers + D1 entry point for Antigravity Usage Monitor Group Hub.
// Deploy free on Cloudflare Workers (100k req/day + 5 GB D1 free tier).

import { handleHubRequest } from './core.mjs';

function wrapD1(d1) {
  return {
    async first(sql, params = []) {
      const stmt = d1.prepare(sql);
      return (params.length > 0 ? stmt.bind(...params) : stmt).first();
    },
    async all(sql, params = []) {
      const stmt = d1.prepare(sql);
      const res = await (params.length > 0 ? stmt.bind(...params) : stmt).all();
      return res.results || [];
    },
    async run(sql, params = []) {
      const stmt = d1.prepare(sql);
      return (params.length > 0 ? stmt.bind(...params) : stmt).run();
    },
  };
}

export default {
  async fetch(request, env, _ctx) {
    if (!env.DB) {
      return new Response(
        JSON.stringify({ ok: false, error: 'Missing Cloudflare D1 binding `DB`' }),
        { status: 500, headers: { 'content-type': 'application/json; charset=utf-8' } }
      );
    }
    const db = wrapD1(env.DB);
    return handleHubRequest(request, db, {
      runtime: 'cloudflare-d1',
      adminKey: env.AGY_HUB_ADMIN_KEY || '',
      publicBaseUrl: env.PUBLIC_BASE_URL || '',
    });
  },
};
