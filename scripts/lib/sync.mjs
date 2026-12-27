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
  const root = path.resolve(projectRoot(cwd));
  const raw = String(requestedFile || 'CLAUDE.md').trim() || 'CLAUDE.md';
  if (raw.includes('\0')) {
    throw new Error('Target file path contains an invalid null byte.');
  }
  const resolved = path.resolve(root, raw);
  const rel = path.relative(root, resolved);
  if (!rel || rel.startsWith('..') || path.isAbsolute(rel) || !resolved.startsWith(root + path.sep)) {
    throw new Error(`Target file must be inside the project root (${root}).`);
  }
  return { root, filePath: resolved, relativePath: rel };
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
    '<!-- Reflector adds rules here. Delete a line to drop that rule; remove the markers to detach. -->',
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

// Writing is limited to Markdown files that really live inside the project, symlinks included.
function resolveSyncTarget(cwd, file) {
  const target = resolveTargetFile(cwd, file);
  if (!/\.mdx?$/i.test(target.filePath)) throw new Error('Target file must be a Markdown file (.md).');
  if (!fs.existsSync(target.filePath)) return target;
  const real = fs.realpathSync(target.filePath);
  const rel = path.relative(fs.realpathSync(target.root), real);
  if (rel.startsWith('..') || path.isAbsolute(rel) || !/\.mdx?$/i.test(real)) {
    throw new Error('Target file is a link that leaves the project or is not Markdown.');
  }
  return { ...target, filePath: real };
}

// Merge rules into the managed block of CLAUDE.md / AGENTS.md. Text outside the markers is never
// touched. Rules already in the block stay, unless `superseded` lists their older wording.
export function syncRulesToMarkdown({ cwd, file = 'CLAUDE.md', rules = [], superseded = [], dryRun = false }) {
  const { root, filePath, relativePath } = resolveSyncTarget(cwd, file);
  const exists = fs.existsSync(filePath);
  const current = exists ? fs.readFileSync(filePath, 'utf8') : '';
  const start = current.indexOf(MARKER_START);
  const end = current.indexOf(MARKER_END);
  const hasBlock = start !== -1 && end > start;
  const asRule = (text, i) => ({ id: `file-${i + 1}`, status: 'active', text });

  const manual = extractRulesFromText(stripManagedBlock(current));
  const old = new Set(superseded.map((t) => parseRule(t)?.text).filter(Boolean));
  const kept = hasBlock
    ? extractRulesFromText(current.slice(start, end)).filter((t) => !old.has(parseRule(t).text))
    : [];
  const keptTexts = new Set(kept.map((t) => parseRule(t).text));

  const added = [];
  const skipped = [];
  for (const rawText of rules) {
    const clean = redact(String(rawText || '').trim());
    if (keptTexts.has(parseRule(clean)?.text)) continue;
    const check = validateRule(clean, { existing: [...manual, ...kept, ...added].map(asRule) });
    if (!check.ok) {
      skipped.push({ text: clean, reasons: check.errors });
      continue;
    }
    added.push(check.parsed.text);
  }

  const synced = [...kept, ...added];
  const block = renderManagedBlock(synced);
  let nextContent = current;
  if (hasBlock) {
    nextContent = `${current.slice(0, start)}${block}${current.slice(end + MARKER_END.length)}`;
  } else if (synced.length) {
    const title = path.basename(filePath).toUpperCase().includes('AGENT') ? '# Agent Guidelines' : '# Project Guidelines';
    nextContent = `${current.trim() ? current.replace(/\s+$/, '') : title}\n\n${block}\n`;
  }

  const changed = nextContent !== current;
  if (!dryRun && changed) {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    const tmp = `${filePath}.${process.pid}.${Date.now()}.tmp`;
    fs.writeFileSync(tmp, nextContent, { encoding: 'utf8', mode: exists ? fs.statSync(filePath).mode : 0o644 });
    fs.renameSync(tmp, filePath);
  }

  return {
    root,
    filePath,
    relativePath,
    existed: exists,
    changed,
    dryRun,
    addedCount: added.length,
    syncedCount: synced.length,
    syncedRules: synced,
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

// Verify all Reflector rules across CLAUDE.md, AGENTS.md, and Project Memory for CI or pre-commit checks.
// Flags invalid syntax, contradictions, cross-file duplicates, and unredacted secret-like strings.
export function verifyWorkspaceRules(cwd) {
  const root = path.resolve(projectRoot(cwd));
  const sources = [];
  for (const rel of ['CLAUDE.md', 'AGENTS.md']) {
    const p = path.join(root, rel);
    if (!fs.existsSync(p)) continue;
    const raw = fs.readFileSync(p, 'utf8');
    const rules = extractRulesFromText(raw);
    sources.push({ name: rel, kind: 'markdown', rules });
  }
  const memory = loadMemory(cwd);
  if (memory.rules.length) {
    sources.push({ name: 'Project Memory', kind: 'memory', rules: memory.rules.map((k) => k.text) });
  }

  const issues = [];
  const accepted = [];
  let totalChecked = 0;

  for (const src of sources) {
    src.rules.forEach((rawText, idx) => {
      totalChecked++;
      const ruleRef = `${src.name} #${idx + 1}`;
      if (redact(rawText) !== rawText) {
        issues.push({
          severity: 'error',
          source: src.name,
          rule_ref: ruleRef,
          reason: 'Rule contains a secret-like credential or token; redact before committing.',
          text: redact(rawText),
        });
        return;
      }
      const check = validateRule(rawText, { existing: accepted });
      if (!check.ok) {
        const isDup = check.conflict?.kind === 'duplicate';
        issues.push({
          severity: isDup ? 'warn' : 'error',
          source: src.name,
          rule_ref: ruleRef,
          reason: check.errors.join('; '),
          text: rawText,
        });
        return;
      }
      accepted.push({ id: ruleRef, status: 'active', text: check.parsed.text });
    });
  }

  const errors = issues.filter((i) => i.severity === 'error');
  const warnings = issues.filter((i) => i.severity === 'warn');

  return {
    ok: errors.length === 0,
    root,
    sources_checked: sources.map((s) => ({ name: s.name, count: s.rules.length })),
    total_rules: totalChecked,
    valid_rules: accepted.length,
    error_count: errors.length,
    warning_count: warnings.length,
    issues,
  };
}

