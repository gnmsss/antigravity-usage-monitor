// Docker / VPS / NAS self-hosted Node.js 22+ HTTP + built-in node:sqlite (WAL) server.
// Zero third-party npm packages, zero request limits.

import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';

import { handleHubRequest } from './core.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const SCHEMA_PATH = path.resolve(__dirname, '..', 'schema.sql');

export function openSqliteHubDb(dbPath) {
  if (dbPath !== ':memory:') {
    fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  }
  const sqlite = new DatabaseSync(dbPath);
  sqlite.exec('PRAGMA foreign_keys = ON;');
  if (dbPath !== ':memory:') {
    sqlite.exec('PRAGMA journal_mode = WAL;');
    sqlite.exec('PRAGMA synchronous = NORMAL;');
  }
  sqlite.exec('PRAGMA busy_timeout = 3000;');
  const schemaSql = fs.readFileSync(SCHEMA_PATH, 'utf8');
  sqlite.exec(schemaSql);

  return {
    raw: sqlite,
    async first(sql, params = []) {
      const stmt = sqlite.prepare(sql);
      return stmt.get(...params) ?? null;
    },
    async all(sql, params = []) {
      const stmt = sqlite.prepare(sql);
      return stmt.all(...params);
    },
    async run(sql, params = []) {
      const stmt = sqlite.prepare(sql);
      return stmt.run(...params);
    },
    close() {
      sqlite.close();
    },
  };
}

export function createHubHttpServer({ db, adminKey, publicBaseUrl = '', trustProxy = false }) {
  return http.createServer(async (req, res) => {
    try {
      const proto =
        trustProxy && req.headers['x-forwarded-proto']
          ? String(req.headers['x-forwarded-proto']).split(',')[0].trim()
          : 'http';
      const host =
        (trustProxy && req.headers['x-forwarded-host']
          ? String(req.headers['x-forwarded-host']).split(',')[0].trim()
          : req.headers.host) || '127.0.0.1';
      const fullUrl = `${proto}://${host}${req.url || '/'}`;

      const chunks = [];
      let totalBytes = 0;
      for await (const chunk of req) {
        totalBytes += chunk.length;
        if (totalBytes > 256 * 1024) {
          res.writeHead(413, { 'content-type': 'application/json; charset=utf-8' });
          res.end(JSON.stringify({ ok: false, error: 'Payload too large' }));
          return;
        }
        chunks.push(chunk);
      }

      const headers = new Headers();
      for (const [k, v] of Object.entries(req.headers)) {
        if (Array.isArray(v)) headers.set(k, v.join(', '));
        else if (v !== undefined) headers.set(k, String(v));
      }

      const hasBody = !['GET', 'HEAD'].includes((req.method || 'GET').toUpperCase());
      const webReq = new Request(fullUrl, {
        method: req.method || 'GET',
        headers,
        body: hasBody && chunks.length > 0 ? Buffer.concat(chunks) : undefined,
      });

      const webRes = await handleHubRequest(webReq, db, {
        runtime: 'node-sqlite',
        adminKey,
        publicBaseUrl,
      });

      const outHeaders = {};
      webRes.headers.forEach((v, k) => {
        outHeaders[k] = v;
      });
      res.writeHead(webRes.status, outHeaders);
      const buf = Buffer.from(await webRes.arrayBuffer());
      res.end(buf);
    } catch (err) {
      res.writeHead(500, { 'content-type': 'application/json; charset=utf-8' });
      res.end(JSON.stringify({ ok: false, error: err?.message || 'Internal server error' }));
    }
  });
}

// Direct CLI / Docker execution
const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const host = process.env.HOST || '0.0.0.0';
  const port = Number(process.env.PORT || 8787);
  const dataDir = process.env.DATA_DIR || path.resolve(__dirname, '..', 'data');
  const dbPath = path.join(dataDir, 'aum-hub.sqlite');
  const adminKey = String(process.env.AGY_HUB_ADMIN_KEY || '').trim();
  const publicBaseUrl = String(process.env.PUBLIC_BASE_URL || '').trim();
  const trustProxy = process.env.TRUST_PROXY === '1' || process.env.TRUST_PROXY === 'true';

  if (!adminKey) {
    console.error(
      '[aum-hub] ERROR: AGY_HUB_ADMIN_KEY is not set. Generate one via `openssl rand -hex 24` and export AGY_HUB_ADMIN_KEY.'
    );
    process.exit(1);
  }

  const db = openSqliteHubDb(dbPath);
  const server = createHubHttpServer({ db, adminKey, publicBaseUrl, trustProxy });
  server.listen(port, host, () => {
    console.log(`[aum-hub] Listening on http://${host}:${port} (SQLite WAL: ${dbPath})`);
  });

  const shutdown = () => {
    server.close(() => {
      db.close();
      process.exit(0);
    });
  };
  process.on('SIGINT', shutdown);
  process.on('SIGTERM', shutdown);
}
