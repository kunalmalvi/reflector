#!/usr/bin/env node
// Reflector entry point.
//
//   node reflector.mjs hook <session-start|user-prompt|pre-tool|post-tool|stop|session-end> [--platform claude|codex]
//       Reads the hook payload as JSON on stdin and prints the hook's JSON response (if any).
//   node reflector.mjs console [--port N] [--project DIR]
//       Starts the local web console.
//   node reflector.mjs <command> [args]
//       CLI for viewing and managing rules. Run "node reflector.mjs help".

import { runHook, detectPlatform } from './lib/hooks.mjs';
import { runCli } from './lib/cli.mjs';

function readStdin() {
  return new Promise((resolve) => {
    if (process.stdin.isTTY) return resolve('');
    let data = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (chunk) => (data += chunk));
    process.stdin.on('end', () => resolve(data));
    process.stdin.on('error', () => resolve(data));
  });
}

async function hookMain(argv) {
  const name = argv[0];
  const pIdx = argv.indexOf('--platform');
  const platform = detectPlatform(pIdx >= 0 ? argv[pIdx + 1] : null);
  try {
    const raw = await readStdin();
    const input = raw.trim() ? JSON.parse(raw) : {};
    const out = runHook(name, input, platform);
    if (out) process.stdout.write(`${JSON.stringify(out)}\n`);
  } catch (err) {
    // Never block the agent because of a Reflector bug; surface it in the hook log instead.
    if (process.env.REFLECTOR_DEBUG) process.stderr.write(`reflector ${name}: ${err.stack || err}\n`);
  }
  process.exit(0);
}

const argv = process.argv.slice(2);
if (argv[0] === 'hook') {
  await hookMain(argv.slice(1));
} else if (argv[0] === 'console') {
  const { startConsole } = await import('../server.mjs');
  startConsole(argv.slice(1));
} else {
  try {
    const res = runCli(argv, { cwd: process.cwd(), platform: detectPlatform(null) });
    process.stdout.write(`${res.out}\n`);
    process.exit(res.code);
  } catch (err) {
    process.stderr.write(`reflector: ${err.message}\n`);
    process.exit(1);
  }
}
