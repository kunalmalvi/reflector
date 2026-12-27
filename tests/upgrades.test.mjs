// Unit and integration tests for Reflector upgrades:
// auto-detected starter rule packs, cross-session analytics rollup, and CI/pre-commit rule verification.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { freshDataDir, recordedSession } from './helpers.mjs';
import { RULE_PACKS, detectRepoStack, installPack } from '../scripts/lib/packs.mjs';
import { computeWorkspaceAnalytics } from '../scripts/lib/analytics.mjs';
import { verifyWorkspaceRules, syncRulesToMarkdown } from '../scripts/lib/sync.mjs';
import { validateRule, ruleTriggers } from '../scripts/lib/rules.mjs';
import { runCli } from '../scripts/lib/cli.mjs';
import { loadState } from '../scripts/lib/state.mjs';
import { loadMemory } from '../scripts/lib/memory.mjs';
import { handleInstallPack, handleVerifyRules, } from '../web/lib/api-handlers.mjs';
import { createAppServer } from '../server.mjs';

async function withTempWorkspace(fn) {
  const dataDir = freshDataDir();
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'reflector-upg-'));
  try {
    return await fn(workDir);
  } finally {
    fs.rmSync(dataDir, { recursive: true, force: true });
    fs.rmSync(workDir, { recursive: true, force: true });
  }
}

test('every rule in every starter rule pack passes validateRule() and produces concrete triggers', () => {
  for (const pack of RULE_PACKS) {
    assert.ok(pack.rules.length >= 2, `pack ${pack.id} should have at least 2 rules`);
    const existing = [];
    for (const ruleText of pack.rules) {
      const check = validateRule(ruleText, { existing });
      assert.equal(check.ok, true, `Pack ${pack.id} rule failed validation: ${check.errors.join('; ')} -> ${ruleText}`);
      const tr = ruleTriggers(check.parsed, null);
      const hasAnyTrigger =
        tr.tools.length > 0 || tr.command_heads.length > 0 || tr.extensions.length > 0 || tr.paths.length > 0 || tr.keywords.length > 0;
      assert.equal(hasAnyTrigger, true, `Pack ${pack.id} rule produced no triggers: ${ruleText}`);
      existing.push({ id: `${pack.id}-${existing.length}`, status: 'active', text: check.parsed.text });
    }
  }
});

test('detectRepoStack identifies manifests across Node/TS, Python, Git, Docker, and Go/Rust repos', () =>
  withTempWorkspace((repo) => {
    fs.mkdirSync(path.join(repo, '.git'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'package.json'), '{}');
    fs.writeFileSync(path.join(repo, 'pyproject.toml'), '[project]\nname = "demo"\n');
    fs.writeFileSync(path.join(repo, 'Dockerfile'), 'FROM node:22\n');

    const det = detectRepoStack(repo);
    assert.ok(det.recommended_ids.includes('core-editing'));
    assert.ok(det.recommended_ids.includes('node-ts'));
    assert.ok(det.recommended_ids.includes('python'));
    assert.ok(det.recommended_ids.includes('git-safety'));
    assert.ok(det.recommended_ids.includes('docker-db'));
    assert.ok(!det.recommended_ids.includes('go-rust'));
  }));

test('installPack installs and deduplicates rules in active session and project memory', () =>
  withTempWorkspace((repo) => {
    fs.mkdirSync(path.join(repo, '.git'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'package.json'), '{}');
    const sid = recordedSession(repo);

    const first = handleInstallPack({ sessionId: sid, packId: 'node-ts', target: 'session', cwd: repo });
    assert.equal(first.status, 200);
    assert.equal(first.body.added_count, 3);
    assert.equal(loadState(sid).rules.filter((r) => r.status === 'active').length, 4);

    // Second install is idempotent (deduplicated)
    const second = handleInstallPack({ sessionId: sid, packId: 'node-ts', target: 'session', cwd: repo });
    assert.equal(second.status, 200);
    assert.equal(second.body.added_count, 0);
    assert.equal(second.body.skipped_count, 3);

    // Install all auto-detected packs into project memory
    const memRes = installPack({ packId: 'detected', target: 'memory', cwd: repo });
    assert.equal(memRes.ok, true);
    assert.ok(memRes.added_count >= 9);
    assert.equal(loadMemory(repo).rules.length, memRes.added_count);
  }));

test('computeWorkspaceAnalytics aggregates metrics, hotspots, and promotion candidates across sessions', () =>
  withTempWorkspace((repo) => {
    fs.mkdirSync(path.join(repo, '.git'), { recursive: true });
    recordedSession(repo);

    const analytics = computeWorkspaceAnalytics(repo);
    assert.equal(analytics.totals.sessions, 1);
    assert.ok(analytics.totals.tool_calls >= 9);
    assert.ok(analytics.totals.failed_calls >= 5);
    assert.ok(analytics.totals.failure_rate > 0);
    assert.ok(analytics.totals.mistakes >= 6);
    assert.equal(analytics.totals.proven_rules, 1);
    assert.equal(analytics.totals.effectiveness_rate, 100);
    assert.ok(analytics.hotspots.length >= 2);
    assert.equal(analytics.promotion_candidates.length, 1);
    assert.match(analytics.promotion_candidates[0].text, /pytest/);
  }));

test('verifyWorkspaceRules passes on clean synced rules and flags secret leaks or cross-file duplicates', () =>
  withTempWorkspace((repo) => {
    fs.mkdirSync(path.join(repo, '.git'), { recursive: true });
    syncRulesToMarkdown({
      cwd: repo,
      file: 'CLAUDE.md',
      rules: [
        'When running `npm run build` in this repo, always run `npm run lint` first because syntax errors break CI.',
      ],
      dryRun: false,
    });

    const clean = verifyWorkspaceRules(repo);
    assert.equal(clean.ok, true);
    assert.equal(clean.valid_rules, 1);
    assert.equal(clean.error_count, 0);

    // Add a cross-file duplicate in AGENTS.md -> warning (still ok=true)
    fs.writeFileSync(
      path.join(repo, 'AGENTS.md'),
      '- When running `npm run build` in this repo, always run `npm run lint` first because syntax errors break CI.\n',
      'utf8',
    );
    const dupCheck = verifyWorkspaceRules(repo);
    assert.equal(dupCheck.ok, true);
    assert.equal(dupCheck.warning_count, 1);

    // Add a rule containing a synthetic secret-shaped token -> hard error (ok=false)
    const fakeToken = `${'ghp'}_${'z'.repeat(28)}`;
    fs.appendFileSync(
      path.join(repo, 'AGENTS.md'),
      `- When pushing to GitHub with \`git push\`, always pass token ${fakeToken} because auth is required.\n`,
      'utf8',
    );
    const secretCheck = verifyWorkspaceRules(repo);
    assert.equal(secretCheck.ok, false);
    assert.equal(secretCheck.error_count, 1);
    assert.match(secretCheck.issues.find((i) => i.severity === 'error').reason, /secret-like credential/);
  }));

test('CLI commands (packs, pack install, analytics, verify) and HTTP API routes work end-to-end', async () => {
  await withTempWorkspace(async (repo) => {
    fs.mkdirSync(path.join(repo, '.git'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'package.json'), '{}');
    const sid = recordedSession(repo);

    const packsCli = runCli(['packs', '--cwd', repo], { cwd: repo });
    assert.equal(packsCli.code, 0);
    assert.match(packsCli.out, /node-ts/);
    assert.match(packsCli.out, /\[detected\]/);

    const installCli = runCli(['pack', 'install', 'git-safety', '--session', sid, '--cwd', repo], { cwd: repo });
    assert.equal(installCli.code, 0);
    assert.match(installCli.out, /Installed 3 rule\(s\)/);

    const analyticsCli = runCli(['analytics', '--cwd', repo], { cwd: repo });
    assert.equal(analyticsCli.code, 0);
    assert.match(analyticsCli.out, /Reflector cross-session analytics/);

    const verifyCli = runCli(['verify', '--cwd', repo], { cwd: repo });
    assert.equal(verifyCli.code, 0);
    assert.match(verifyCli.out, /PASS/);

    assert.equal(handleVerifyRules({ cwd: repo }).body.ok, true);

    const server = createAppServer({ cwd: repo, token: 't' });
    try {
      await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
      const { port } = server.address();
      const base = `http://127.0.0.1:${port}`;

      const res = await fetch(`${base}/api/packs/install`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: 'Bearer t' },
        body: JSON.stringify({ sessionId: sid, packId: 'core-editing', target: 'session' }),
      });
      assert.equal(res.status, 200);
      const body = await res.json();
      assert.equal(body.added_count, 3);
      assert.ok(body.snapshot.analytics);
      assert.ok(body.snapshot.packs);

      const verRes = await fetch(`${base}/api/verify`, { method: 'POST', headers: { 'Content-Type': 'application/json', Authorization: 'Bearer t' }, body: '{}' });
      assert.equal(verRes.status, 200);
      assert.equal((await verRes.json()).ok, true);
    } finally {
      await new Promise((resolve) => server.close(resolve));
    }
  });
});
