// Sync proven Reflector rules into CLAUDE.md / AGENTS.md inside managed markers,
// import rules from Markdown or JSON packs, and audit project guardrail readiness.

import fs from 'node:fs';
import path from 'node:path';
import { parseRule, validateRule } from './rules.mjs';
import { loadMemory, projectRoot } from './memory.mjs';
import { redact } from './util.mjs';

export const MARKER_START = '<!-- reflector:start -->';
export const MARKER_END = '<!-- reflector:end -->';

// Resolve target Markdown file safely inside the project root (no path traversal outside project).
export function resolveTargetFile(cwd, requestedFile = 'CLAUDE.md') {
  const root = projectRoot(cwd);
  const raw = String(requestedFile || 'CLAUDE.md').trim() || 'CLAUDE.md';
  const resolved = path.resolve(root, raw);
  const rel = path.relative(root, resolved);
  if (rel.startsWith('..') || path.isAbsolute(rel)) {
    throw new Error(`Target file must be inside the project root (${root}).`);
  }
  return { root, filePath: resolved, relativePath: rel || path.basename(resolved) };
}

// Parse valid Reflector rules from Markdown bullet lines or JSON arrays / exports.
export function extractRulesFromText(raw) {
  const text = String(raw ?? '').trim();
  if (!text) return [];
  if (text.startsWith('{') || text.startsWith('[')) {
    try {
      const parsed = JSON.parse(text);
      const list = Array.isArray(parsed)
        ? parsed
        : Array.isArray(parsed?.rules)
          ? parsed.rules
          : [];
      return list
        .map((item) => (typeof item === 'string' ? item : item?.text))
        .filter((s) => typeof s === 'string' && s.trim())
        .map((s) => s.trim());
    } catch {
      /* fall through to line-by-line Markdown extraction */
    }
  }
  const out = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim().replace(/^[-*+]\s+/, '').replace(/^\d+\.\s+/, '').trim();
    if (!line || !/^["“*_`]*when\b/i.test(line)) continue;
    if (parseRule(line)) out.push(line);
  }
  return out;
}

export function renderManagedBlock(rules) {
  const lines = [
    MARKER_START,
    '## Rules learned by Reflector',
    '<!-- Managed by Reflector. Edit rules via /reflector or remove markers to detach. -->',
    '',
  ];
  if (rules.length) {
    for (const r of rules) lines.push(`- ${redact(r)}`);
  } else {
    lines.push('<!-- No synced rules yet. -->');
  }
  lines.push(MARKER_END);
  return lines.join('\n');
}

function stripManagedBlock(content) {
  const start = content.indexOf(MARKER_START);
  const end = content.indexOf(MARKER_END);
  if (start === -1 || end === -1 || end < start) return content;
  return `${content.slice(0, start)}\n${content.slice(end + MARKER_END.length)}`;
}

// Merge candidate rules into CLAUDE.md / AGENTS.md inside managed markers while preserving
// all user-authored text outside the markers and deduplicating against existing manual rules.
export function syncRulesToMarkdown({ cwd, file = 'CLAUDE.md', rules = [], dryRun = false }) {
  const { root, filePath, relativePath } = resolveTargetFile(cwd, file);
  const exists = fs.existsSync(filePath);
  const current = exists ? fs.readFileSync(filePath, 'utf8') : '';
  const outside = stripManagedBlock(current);
  const manualRules = extractRulesFromText(outside).map((text, idx) => ({
    id: `manual-${idx + 1}`,
    status: 'active',
    text,
  }));

  const accepted = [];
  const skipped = [];
  for (const rawText of rules) {
    const clean = redact(String(rawText || '').trim());
    const check = validateRule(clean, {
      existing: [...manualRules, ...accepted.map((t, i) => ({ id: `sync-${i + 1}`, status: 'active', text: t }))],
    });
    if (!check.ok) {
      skipped.push({ text: clean, reasons: check.errors });
      continue;
    }
    accepted.push(check.parsed.text);
  }

  const block = renderManagedBlock(accepted);
  let nextContent;
  const start = current.indexOf(MARKER_START);
  const end = current.indexOf(MARKER_END);
  if (start !== -1 && end !== -1 && end > start) {
    nextContent = `${current.slice(0, start)}${block}${current.slice(end + MARKER_END.length)}`;
  } else if (current.trim()) {
    nextContent = `${current.replace(/\s+$/, '')}\n\n${block}\n`;
  } else {
    const title = path.basename(filePath).toUpperCase().includes('AGENT') ? '# Agent Guidelines' : '# Project Guidelines';
    nextContent = `${title}\n\n${block}\n`;
  }

  const changed = nextContent !== current;
  if (!dryRun && changed) {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    const tmp = `${filePath}.${process.pid}.${Date.now()}.tmp`;
    fs.writeFileSync(tmp, nextContent, 'utf8');
    fs.renameSync(tmp, filePath);
  }

  return {
    root,
    filePath,
    relativePath,
    existed: exists,
    changed,
    dryRun,
    syncedCount: accepted.length,
    syncedRules: accepted,
    skipped,
    block,
  };
}

// Inspect the project workspace, CLAUDE.md / AGENTS.md sync state, project memory health,
// and active guardrail configuration.
export function auditWorkspace(cwd, state, cfg) {
  const root = projectRoot(cwd);
  const claudeMd = path.join(root, 'CLAUDE.md');
  const agentsMd = path.join(root, 'AGENTS.md');
  const inspectDoc = (p) => {
    if (!fs.existsSync(p)) return { exists: false, hasManagedBlock: false, ruleCount: 0 };
    const text = fs.readFileSync(p, 'utf8');
    return {
      exists: true,
      hasManagedBlock: text.includes(MARKER_START) && text.includes(MARKER_END),
      ruleCount: extractRulesFromText(text).length,
    };
  };
  const memory = loadMemory(cwd);
  const struckMemory = memory.rules.filter((k) => (k.strikes || 0) > 0);
  const active = (state?.rules || []).filter((r) => r.status === 'active');
  const failing = active.filter((r) => r.needs_revision);
  const checks = [
    {
      name: 'git_root',
      status: fs.existsSync(path.join(root, '.git')) ? 'ok' : 'warn',
      detail: fs.existsSync(path.join(root, '.git')) ? `Git root detected: ${root}` : `No .git directory found; scoped to ${root}`,
    },
    {
      name: 'guardrails',
      status: cfg.preflight === 'off' && cfg.stale_edit_guard === false ? 'warn' : 'ok',
      detail: `preflight=${cfg.preflight}, stale_edit_guard=${cfg.stale_edit_guard !== false ? 'on' : 'off'}, thrash_threshold=${cfg.thrash_threshold ?? 3}`,
    },
    {
      name: 'project_memory',
      status: struckMemory.length ? 'warn' : 'ok',
      detail: `memory=${cfg.memory}, ${memory.rules.length} remembered rule(s)${struckMemory.length ? `, ${struckMemory.length} with strikes` : ''}`,
    },
    {
      name: 'session_rules',
      status: failing.length ? 'warn' : 'ok',
      detail: `${active.length} active rule(s)${failing.length ? `, ${failing.length} flagged for revision` : ''}, ${state?.thrash_alerts || 0} thrash alert(s)`,
    },
  ];
  return {
    root,
    docs: {
      'CLAUDE.md': inspectDoc(claudeMd),
      'AGENTS.md': inspectDoc(agentsMd),
    },
    memory: {
      enabled: cfg.memory === 'project',
      count: memory.rules.length,
      struck: struckMemory.length,
    },
    checks,
  };
}
