// Syntax-check every module and validate the JSON manifests (used by CI and `npm run check`).
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const files = ['scripts/reflector.mjs', ...fs.readdirSync(path.join(root, 'scripts/lib')).map((f) => `scripts/lib/${f}`), 'server.mjs', 'web/lib/api-handlers.mjs', 'web/app.js'];
for (const f of files.filter((f) => /\.m?js$/.test(f))) execFileSync(process.execPath, ['--check', path.join(root, f)], { stdio: 'inherit' });
for (const f of ['.claude-plugin/plugin.json', '.claude-plugin/marketplace.json', '.codex-plugin/plugin.json', 'hooks/hooks.json', 'hooks/codex-hooks.json', 'package.json']) {
  JSON.parse(fs.readFileSync(path.join(root, f), 'utf8'));
}
const versions = ['.claude-plugin/plugin.json', '.codex-plugin/plugin.json', 'package.json'].map((f) => JSON.parse(fs.readFileSync(path.join(root, f), 'utf8')).version);
const cli = fs.readFileSync(path.join(root, 'scripts/lib/cli.mjs'), 'utf8').match(/VERSION = '([^']+)'/)[1];
if (new Set([...versions, cli]).size !== 1) {
  console.error(`Version mismatch: manifests ${versions.join(', ')}, cli ${cli}`);
  process.exit(1);
}
console.log(`ok: ${files.length} modules, 6 JSON files, version ${cli}`);
