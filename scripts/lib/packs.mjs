// Auto-detected stack inspection and curated, validated starter rule packs.
// Eliminates cold-start friction by giving Reflector proven guardrails from minute 1.

import fs from 'node:fs';
import path from 'node:path';
import { projectRoot, rememberRule } from './memory.mjs';
import { addRule } from './engine.mjs';
import { loadConfig } from './state.mjs';

export const RULE_PACKS = [
  {
    id: 'core-editing',
    name: 'Core Agent Editing & Shell',
    category: 'Universal',
    summary: 'Prevents stale file edits, guessed paths, and blind command retries in any repository.',
    rules: [
      'When editing an existing file with the Edit tool, always Read the current file contents first and copy old_string verbatim because stale edits fail with String to replace not found.',
      'When referencing an unfamiliar file path or symbol, always locate it with Glob or Grep first because guessed paths fail with ENOENT.',
      'When a Bash command fails with a non-zero exit code, always inspect the full error output before retrying because identical blind retries waste turns without fixing the root cause.',
    ],
  },
  {
    id: 'node-ts',
    name: 'Node.js & TypeScript',
    category: 'JavaScript / TS',
    summary: 'Protects package manager consistency, typechecks, and local dev-server port handling.',
    rules: [
      'When finishing edits to TypeScript or JavaScript source files, always run the project lint or typecheck script because syntax and type errors break CI builds.',
      'When starting a local Node.js server fails with EADDRINUSE, always inspect the process holding the port before restarting because duplicate listeners fail to bind.',
      'When installing Node packages in a repository with a lockfile, always use the repository package manager instead of mixing npm, pnpm, yarn, or bun because mixed lockfiles cause dependency conflicts.',
    ],
  },
  {
    id: 'python',
    name: 'Python & Pytest',
    category: 'Python',
    summary: 'Prevents wrong working-directory imports, global pip mutations, and noisy test reruns.',
    rules: [
      'When running `pytest` in a Python repository, always execute it from the project or package root inside the configured virtual environment because running outside the root causes ModuleNotFoundError.',
      'When adding or updating Python dependencies, always use the project virtual environment or lockfile tool instead of global pip because global installs break reproducibility.',
      'When refactoring Python module imports, always run `pytest -q` on the affected test module because circular or missing imports fail at runtime.',
    ],
  },
  {
    id: 'git-safety',
    name: 'Git & Branch Safety',
    category: 'Version Control',
    summary: 'Prevents non-fast-forward rejections, accidental secret staging, and unsafe history rewrites.',
    rules: [
      'When pushing commits with `git push` to a shared branch, always pull with rebase first because stale local heads are rejected as non-fast-forward.',
      'When staging changes with `git add`, always inspect `git status` and `git diff` first because blind staging can commit temporary files or local environment configs.',
      'When working on shared git branches, always create a fresh feature branch or revert commit instead of rewriting published git history because amending shared commits breaks teammate checkouts.',
    ],
  },
  {
    id: 'docker-db',
    name: 'Docker & Databases',
    category: 'Infrastructure',
    summary: 'Guards against unstarted Docker daemons, blind container retries, and destructive schema resets.',
    rules: [
      'When running `docker compose` or `docker build` fails to reach the daemon, always verify the Docker daemon is running before retrying because repeated CLI calls fail identically.',
      'When a containerized service fails health checks, always inspect `docker logs` before rebuilding the image because runtime configuration errors are visible in logs.',
      'When modifying database schemas or migrations, never drop tables or wipe volumes without explicit user confirmation because destructive resets cause irreversible data loss.',
    ],
  },
  {
    id: 'go-rust',
    name: 'Go & Rust Systems',
    category: 'Compiled',
    summary: 'Keeps Go and Rust builds, formatting, and test loops tight after struct or interface changes.',
    rules: [
      'When modifying Go structs, interfaces, or package exports, always run `go test ./...` before finishing because compile and contract mismatches surface immediately in tests.',
      'When modifying Rust traits, lifetimes, or module boundaries, always run `cargo check` before running full test suites because borrow-checker errors fail faster under check.',
    ],
  },
];

function existsAny(root, names) {
  return names.filter((n) => fs.existsSync(path.join(root, n)));
}

// Read-only stack detection inside the project root. Zero network, zero shell execution.
export function detectRepoStack(cwd) {
  const root = projectRoot(cwd);
  const signals = [];
  const recommended = new Set(['core-editing']);

  const nodeFiles = existsAny(root, ['package.json', 'tsconfig.json', 'pnpm-lock.yaml', 'yarn.lock', 'bun.lock', 'bun.lockb']);
  if (nodeFiles.length) {
    recommended.add('node-ts');
    signals.push({ pack_id: 'node-ts', label: 'Node.js / TypeScript', evidence: nodeFiles });
  }

  const pyFiles = existsAny(root, ['pyproject.toml', 'requirements.txt', 'setup.py', 'pytest.ini', 'Pipfile', 'uv.lock']);
  if (pyFiles.length) {
    recommended.add('python');
    signals.push({ pack_id: 'python', label: 'Python', evidence: pyFiles });
  }

  const gitFiles = existsAny(root, ['.git', '.github']);
  if (gitFiles.length) {
    recommended.add('git-safety');
    signals.push({ pack_id: 'git-safety', label: 'Git Repository', evidence: gitFiles });
  }

  const dockerFiles = existsAny(root, ['Dockerfile', 'docker-compose.yml', 'docker-compose.yaml', 'compose.yml', 'compose.yaml']);
  if (dockerFiles.length) {
    recommended.add('docker-db');
    signals.push({ pack_id: 'docker-db', label: 'Docker / Containers', evidence: dockerFiles });
  }

  const compiledFiles = existsAny(root, ['go.mod', 'Cargo.toml']);
  if (compiledFiles.length) {
    recommended.add('go-rust');
    signals.push({ pack_id: 'go-rust', label: 'Go / Rust', evidence: compiledFiles });
  }

  signals.unshift({ pack_id: 'core-editing', label: 'Core Editing', evidence: ['Universal'] });

  return {
    root,
    recommended_ids: [...recommended],
    signals,
    packs: RULE_PACKS.map((p) => ({
      ...p,
      detected: recommended.has(p.id),
      evidence: signals.find((s) => s.pack_id === p.id)?.evidence || [],
      rule_count: p.rules.length,
    })),
  };
}

export function getPack(packId) {
  return RULE_PACKS.find((p) => p.id === String(packId || '').trim().toLowerCase()) || null;
}

// Install one pack (or all auto-detected packs when packId === 'detected') into session or project memory.
export function installPack({ packId, target = 'session', state = null, settings = null, cwd = process.cwd() }) {
  const cfg = loadConfig();
  const detected = detectRepoStack(cwd);
  const packsToInstall =
    String(packId || '').trim().toLowerCase() === 'detected'
      ? detected.recommended_ids.map((id) => getPack(id)).filter(Boolean)
      : [getPack(packId)].filter(Boolean);

  if (!packsToInstall.length) {
    return {
      ok: false,
      error: `Unknown rule pack "${packId}". Available packs: ${RULE_PACKS.map((p) => p.id).join(', ')}, detected.`,
    };
  }

  const added = [];
  const skipped = [];

  for (const pack of packsToInstall) {
    for (const text of pack.rules) {
      if (target === 'memory') {
        const res = rememberRule(cwd, { text, session_id: state?.session_id || '' }, cfg, { reason: `pack:${pack.id}` });
        if (res.created) added.push({ pack_id: pack.id, id: res.memoryRule.id, text: res.memoryRule.text });
        else skipped.push({ pack_id: pack.id, text, reasons: res.errors || ['already in project memory'] });
      } else {
        if (!state) return { ok: false, error: 'Active session state is required to install into session.' };
        const res = addRule(state, text, { source: 'user', settings: settings || cfg });
        if (res.ok) added.push({ pack_id: pack.id, id: res.rule.id, text: res.rule.text });
        else skipped.push({ pack_id: pack.id, text, reasons: res.errors || ['duplicate or invalid'] });
      }
    }
  }

  return {
    ok: true,
    target,
    pack_ids: packsToInstall.map((p) => p.id),
    added_count: added.length,
    skipped_count: skipped.length,
    added,
    skipped,
  };
}
