// Zero-dependency HTTP server for the Reflector Engineering Console (port 3000 on 0.0.0.0).
// Serves the interactive UI and routes /api/* calls directly into scripts/lib/*.mjs.

import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildSnapshot,
  clearTrace,
  createNewSession,
  deleteSessionById,
  dispatchHook,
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
  runPlaybook,
  seedDemoSession,
} from './web/lib/api-handlers.mjs';

const ROOT = path.dirname(fileURLToPath(import.meta.url));
const WEB_DIR = path.join(ROOT, 'web');
const ASSETS_DIR = path.join(ROOT, 'assets');
const PORT = Number.parseInt(process.env.PORT || '3000', 10) || 3000;
const HOST = '0.0.0.0';
const MAX_BODY_BYTES = 256 * 1024;

const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.ico': 'image/x-icon',
};

function sendJson(res, status, data) {
  const body = JSON.stringify(data);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
  });
  res.end(body);
}

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    let total = 0;
    const chunks = [];
    req.on('data', (chunk) => {
      total += chunk.length;
      if (total > MAX_BODY_BYTES) {
        reject(Object.assign(new Error('Request body too large'), { status: 413 }));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8').trim();
      if (!raw) return resolve({});
      try {
        resolve(JSON.parse(raw));
      } catch {
        reject(Object.assign(new Error('Invalid JSON request body'), { status: 400 }));
      }
    });
    req.on('error', reject);
  });
}

function serveStatic(res, baseDir, relPath) {
  let decoded;
  try {
    decoded = decodeURIComponent(relPath);
  } catch {
    res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
    res.end('Bad Request');
    return;
  }
  if (decoded.includes('\0')) {
    res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
    res.end('Bad Request');
    return;
  }
  const resolvedBase = path.resolve(baseDir);
  const fullPath = path.resolve(resolvedBase, decoded);
  if (!fullPath.startsWith(resolvedBase + path.sep)) {
    res.writeHead(403, { 'Content-Type': 'text/plain; charset=utf-8' });
    res.end('Forbidden');
    return;
  }
  if (!fs.existsSync(fullPath) || fs.statSync(fullPath).isDirectory()) {
    res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
    res.end('Not Found');
    return;
  }
  const ext = path.extname(fullPath).toLowerCase();
  res.writeHead(200, {
    'Content-Type': MIME_TYPES[ext] || 'application/octet-stream',
    'Cache-Control': ext === '.html' ? 'no-cache' : 'public, max-age=300',
  });
  fs.createReadStream(fullPath).pipe(res);
}

export function createAppServer({ cwd = ROOT } = {}) {
  seedDemoSession(cwd, false);

  return http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url || '/', `http://${req.headers.host || 'localhost'}`);
      const pathname = url.pathname;
      const method = (req.method || 'GET').toUpperCase();

      if (pathname === '/api/health' && method === 'GET') {
        return sendJson(res, 200, { ok: true });
      }

      if (pathname === '/api/state' && method === 'GET') {
        const sid = url.searchParams.get('session') || undefined;
        return sendJson(res, 200, buildSnapshot(sid, cwd));
      }

      if (pathname === '/api/sessions' && method === 'POST') {
        const body = await readJsonBody(req);
        return sendJson(res, 200, createNewSession({ sessionId: body.sessionId, platform: body.platform, cwd }));
      }

      if (pathname === '/api/sessions/delete' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = deleteSessionById(body.sessionId, cwd);
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/demo/reset' && method === 'POST') {
        const sid = seedDemoSession(cwd, true);
        return sendJson(res, 200, buildSnapshot(sid, cwd));
      }

      if (pathname === '/api/hook' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = dispatchHook({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/playbook' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = runPlaybook({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/trace/clear' && method === 'POST') {
        const body = await readJsonBody(req);
        if (body.sessionId) clearTrace(body.sessionId);
        return sendJson(res, 200, { ok: true, snapshot: buildSnapshot(body.sessionId, cwd) });
      }

      if (pathname === '/api/inspect' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = handleInspect({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/validate' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = handleValidate({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/config' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = handleUpdateConfig({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/sync-md' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = handleSyncMarkdown({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/import' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = handleImportRules({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/packs/install' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = handleInstallPack({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/verify' && method === 'POST') {
        const result = handleVerifyRules({ cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/cli' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = handleCli({ ...body, cwd });
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/selftest' && method === 'POST') {
        const body = await readJsonBody(req);
        const result = handleSelfTest(body.platform);
        return sendJson(res, result.status, result.body);
      }

      if (pathname === '/api/doctor' && method === 'GET') {
        const sid = url.searchParams.get('session') || undefined;
        const result = handleDoctor(sid, cwd);
        return sendJson(res, result.status, result.body);
      }

      if (method === 'GET' && pathname.startsWith('/assets/')) {
        return serveStatic(res, ASSETS_DIR, pathname.slice('/assets/'.length));
      }

      if (method === 'GET' && (pathname === '/' || pathname === '/index.html')) {
        return serveStatic(res, WEB_DIR, 'index.html');
      }

      if (method === 'GET' && (pathname === '/styles.css' || pathname === '/app.js')) {
        return serveStatic(res, WEB_DIR, pathname.slice(1));
      }

      res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
      res.end('Not Found');
    } catch (err) {
      const status = err?.status || 500;
      sendJson(res, status, { error: err?.message || 'Internal server error' });
    }
  });
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const server = createAppServer();
  server.listen(PORT, HOST, () => {
    console.log(`Reflector workbench listening at http://${HOST}:${PORT}`);
  });
}
