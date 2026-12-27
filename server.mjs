// Local web console for Reflector: serves the UI and routes /api/* into scripts/lib/*.mjs.
//
// The API can add rules that are injected into a live agent, so every /api call except the health
// check needs the access token printed at startup, and the server listens on loopback by default.

import crypto from 'node:crypto';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildSnapshot,
  clearActivity,
  deleteSessionById,
  handleCli,
  handleDoctor,
  handleImportRules,
  handleInspect,
  handleInstallPack,
  handleSelfTest,
  handleSyncMarkdown,
  handleUpdateConfig,
  handleValidate,
  handleVerifyRules,
} from './web/lib/api-handlers.mjs';

const ROOT = path.dirname(fileURLToPath(import.meta.url));
const WEB_DIR = path.join(ROOT, 'web');
const ASSETS_DIR = path.join(ROOT, 'assets');
const MAX_BODY_BYTES = 256 * 1024;
const LOOPBACK = new Set(['127.0.0.1', 'localhost', '::1']);

const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
};

const SECURITY_HEADERS = {
  'Content-Security-Policy': "default-src 'self'; style-src 'self' 'unsafe-inline'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
  'X-Content-Type-Options': 'nosniff',
  'X-Frame-Options': 'DENY',
  'Referrer-Policy': 'no-referrer',
};

const POST_ROUTES = {
  '/api/sessions/delete': (body, cwd) => deleteSessionById(body.sessionId, cwd),
  '/api/activity/clear': (body, cwd) => clearActivity(body.sessionId, cwd),
  '/api/inspect': (body, cwd) => handleInspect({ ...body, cwd }),
  '/api/validate': (body, cwd) => handleValidate({ ...body, cwd }),
  '/api/config': (body, cwd) => handleUpdateConfig({ ...body, cwd }),
  '/api/sync-md': (body, cwd) => handleSyncMarkdown({ ...body, cwd }),
  '/api/import': (body, cwd) => handleImportRules({ ...body, cwd }),
  '/api/packs/install': (body, cwd) => handleInstallPack({ ...body, cwd }),
  '/api/verify': (_body, cwd) => handleVerifyRules({ cwd }),
  '/api/cli': (body, cwd) => handleCli({ ...body, cwd }),
  '/api/selftest': (body) => handleSelfTest(body.platform),
};

function send(res, status, body, type = 'text/plain; charset=utf-8') {
  res.writeHead(status, { ...SECURITY_HEADERS, 'Content-Type': type, 'Cache-Control': 'no-store' });
  res.end(body);
}

function sendJson(res, status, data) {
  send(res, status, JSON.stringify(data), 'application/json; charset=utf-8');
}

function httpError(status, message) {
  return Object.assign(new Error(message), { status });
}

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    let total = 0;
    const chunks = [];
    req.on('data', (chunk) => {
      total += chunk.length;
      if (total <= MAX_BODY_BYTES) chunks.push(chunk);
    });
    req.on('end', () => {
      if (total > MAX_BODY_BYTES) return reject(httpError(413, 'Request body too large'));
      let body;
      try {
        body = JSON.parse(Buffer.concat(chunks).toString('utf8').trim() || '{}');
      } catch {
        return reject(httpError(400, 'Invalid JSON request body'));
      }
      if (!body || typeof body !== 'object' || Array.isArray(body)) return reject(httpError(400, 'Request body must be a JSON object'));
      resolve(body);
    });
    req.on('error', reject);
  });
}

function serveStatic(res, baseDir, relPath) {
  let decoded;
  try {
    decoded = decodeURIComponent(relPath);
  } catch {
    return send(res, 400, 'Bad Request');
  }
  if (decoded.includes('\0')) return send(res, 400, 'Bad Request');
  const fullPath = path.resolve(baseDir, decoded);
  if (!fullPath.startsWith(path.resolve(baseDir) + path.sep)) return send(res, 403, 'Forbidden');
  let content;
  try {
    content = fs.readFileSync(fullPath);
  } catch {
    return send(res, 404, 'Not Found');
  }
  send(res, 200, content, MIME_TYPES[path.extname(fullPath).toLowerCase()] || 'application/octet-stream');
}

const digest = (s) => crypto.createHash('sha256').update(String(s)).digest();

export function createAppServer({ cwd = process.cwd(), token = crypto.randomBytes(24).toString('base64url') } = {}) {
  const expected = digest(`Bearer ${token}`);
  const authorized = (req) => crypto.timingSafeEqual(digest(req.headers.authorization || ''), expected);

  const server = http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url || '/', 'http://localhost');
      const { pathname } = url;
      const method = req.method || 'GET';

      if (pathname === '/api/health' && method === 'GET') return sendJson(res, 200, { ok: true });

      if (pathname.startsWith('/api/')) {
        if (!authorized(req)) return sendJson(res, 401, { error: 'Missing or wrong access token. Open the URL printed when the console started.' });
        if (method === 'GET' && pathname === '/api/state') return sendJson(res, 200, buildSnapshot(url.searchParams.get('session'), cwd));
        if (method === 'GET' && pathname === '/api/doctor') {
          const result = handleDoctor(url.searchParams.get('session'), cwd);
          return sendJson(res, result.status, result.body);
        }
        if (method === 'POST' && Object.hasOwn(POST_ROUTES, pathname)) {
          if (!/^application\/json\b/i.test(req.headers['content-type'] || '')) throw httpError(415, 'Content-Type must be application/json');
          const result = POST_ROUTES[pathname](await readJsonBody(req), cwd);
          return sendJson(res, result.status, result.body);
        }
        return sendJson(res, 404, { error: 'Not Found' });
      }

      if (method === 'GET') {
        if (pathname.startsWith('/assets/')) return serveStatic(res, ASSETS_DIR, pathname.slice('/assets/'.length));
        if (pathname === '/' || pathname === '/index.html') return serveStatic(res, WEB_DIR, 'index.html');
        if (pathname === '/styles.css' || pathname === '/app.js') return serveStatic(res, WEB_DIR, pathname.slice(1));
      }
      send(res, 404, 'Not Found');
    } catch (err) {
      if (err?.status) return sendJson(res, err.status, { error: err.message });
      console.error(`reflector console: ${err?.stack || err}`);
      sendJson(res, 500, { error: 'Internal server error. See the console output.' });
    }
  });
  server.token = token;
  return server;
}

// Start from the command line: console [--port N] [--project DIR]
export function startConsole(argv = []) {
  const flag = (name) => (argv.indexOf(name) >= 0 ? argv[argv.indexOf(name) + 1] : undefined);
  const port = Number(flag('--port') || process.env.PORT || 3000);
  const cwd = path.resolve(flag('--project') || process.cwd());
  const host = process.env.REFLECTOR_CONSOLE_HOST || '127.0.0.1';
  if (!Number.isInteger(port) || port < 0 || port > 65535) {
    console.error('reflector console: --port must be a number from 0 to 65535.');
    process.exit(2);
  }
  if (!fs.existsSync(cwd)) {
    console.error(`reflector console: project directory not found: ${cwd}`);
    process.exit(2);
  }
  const server = createAppServer({ cwd, token: process.env.REFLECTOR_CONSOLE_TOKEN || undefined });
  server.on('error', (err) => {
    console.error(err.code === 'EADDRINUSE' ? `reflector console: port ${port} is in use. Pass --port N.` : `reflector console: ${err.message}`);
    process.exit(1);
  });
  server.listen(port, host, () => {
    const shown = host === '0.0.0.0' || host === '::' ? 'localhost' : host;
    console.log(`Reflector console for ${cwd}`);
    console.log(`  Open: http://${shown}:${server.address().port}/#token=${server.token}`);
    if (!LOOPBACK.has(host)) console.log(`  Warning: listening on ${host} over plain HTTP. Anyone with the token can change your agent's rules.`);
  });
  for (const signal of ['SIGINT', 'SIGTERM']) {
    process.once(signal, () => {
      server.close(() => process.exit(0));
      server.closeAllConnections?.();
    });
  }
  return server;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) startConsole(process.argv.slice(2));
