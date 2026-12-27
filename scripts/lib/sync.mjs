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

const HEADING = '## Rules learned by Reflector';
const NOTE = '<!-- Reflector adds rules here. Delete a line to drop that rule; remove the markers to detach. -->';
const EMPTY = '<!-- No synced rules yet. -->';

export function renderManagedBlock(rules, eol = '\n') {
  const body = rules.length ? rules.map((r) => `- ${redact(r)}`) : [EMPTY];
  return [MARKER_START, HEADING, NOTE, '', ...body, MARKER_END].join(eol);
}

// Find the managed block. A marker counts only on a line of its own outside code fences, so prose
// and examples that mention the markers are left alone. `broken` means the markers do not pair up.
export function findManagedBlock(lines) {
  const starts = [];
  const ends = [];
  let fence = null;
  lines.forEach((line, i) => {
    const text = line.trim();
    const mark = text.match(/^(`{3,}|~{3,})/)?.[1];
    if (mark) {
      if (!fence) fence = mark;
      else if (mark.startsWith(fence) && text === mark) fence = null;
    } else if (!fence && text === MARKER_START) starts.push(i);
    else if (!fence && text === MARKER_END) ends.push(i);
  });
  if (!starts.length && !ends.length) return { block: null, broken: false };
  const paired = starts.length === 1 && ends.length === 1 && starts[0] < ends[0];
  return { block: paired ? { start: starts[0], end: ends[0] } : null, broken: !paired };
}

// Writing is limited to Markdown files that really live inside the project, symlinks included.
function resolveSyncTarget(cwd, file) {
  const target = resolveTargetFile(cwd, file);
  if (!/\.mdx?$/i.test(target.filePath)) throw new Error('Target file must be a Markdown file (.md).');
  if (!fs.existsSync(target.filePath)) return target;
  if (!fs.statSync(target.filePath).isFile()) throw new Error('Target is not a file.');
  const real = fs.realpathSync(target.filePath);
  const rel = path.relative(fs.realpathSync(target.root), real);
  if (rel.startsWith('..') || path.isAbsolute(rel) || !/\.mdx?$/i.test(real)) {
    throw new Error('Target file is a link that leaves the project or is not Markdown.');
  }
  return { ...target, filePath: real };
}

// Merge rules into the managed block of CLAUDE.md / AGENTS.md. Every existing line is kept, inside
// the block and outside it, except rules whose older wording is listed in `superseded`.
export function syncRulesToMarkdown({ cwd, file = 'CLAUDE.md', rules = [], superseded = [], dryRun = false }) {
  const { root, filePath, relativePath } = resolveSyncTarget(cwd, file);
  const exists = fs.existsSync(filePath);
  const current = exists ? fs.readFileSync(filePath, 'utf8') : '';
  const eol = current.includes('\r\n') ? '\r\n' : '\n';
  const lines = current.split(/\r?\n/);
  const { block, broken } = findManagedBlock(lines);
  if (broken) {
    throw new Error(`The Reflector markers in ${relativePath} are unbalanced or repeated. Fix them by hand; nothing was changed.`);
  }

  const ruleIn = (line) => {
    const text = extractRulesFromText(line)[0];
    return text ? parseRule(text).text : null;
  };
  const old = new Set(superseded.map((t) => parseRule(t)?.text).filter(Boolean));
  const inner = block ? lines.slice(block.start + 1, block.end).filter((line) => !old.has(ruleIn(line))) : [];
  const kept = inner.map(ruleIn).filter(Boolean);
  const outside = block ? [...lines.slice(0, block.start), ...lines.slice(block.end + 1)] : lines;
  const asRule = (text, i) => ({ id: `file-${i + 1}`, status: 'active', text });
  const manual = extractRulesFromText(outside.join('\n'));

  const added = [];
  const skipped = [];
  for (const rawText of rules) {
    const clean = redact(String(rawText || '').trim());
    if (kept.includes(parseRule(clean)?.text)) continue;
    const check = validateRule(clean, { existing: [...manual, ...kept, ...added].map(asRule) });
    if (!check.ok) {
      skipped.push({ text: clean, reasons: check.errors });
      continue;
    }
    added.push(check.parsed.text);
  }

  let nextContent = current;
  let rendered = renderManagedBlock(added, eol);
  if (block) {
    const body = added.length ? inner.filter((line) => line.trim() !== EMPTY) : inner;
    const lastRule = body.findLastIndex((line) => ruleIn(line));
    body.splice(lastRule < 0 ? body.length : lastRule + 1, 0, ...added.map((r) => `- ${r}`));
    const next = [...lines.slice(0, block.start + 1), ...body, ...lines.slice(block.end)];
    nextContent = next.join(eol);
    rendered = next.slice(block.start, block.start + body.length + 2).join(eol);
  } else if (added.length) {
    const title = path.basename(filePath).toUpperCase().includes('AGENT') ? '# Agent Guidelines' : '# Project Guidelines';
    nextContent = `${current.trim() ? current.replace(/\s+$/, '') : title}${eol}${eol}${rendered}${eol}`;
  }

  const changed = nextContent !== current;
  if (!dryRun && changed) {
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    const tmp = `${filePath}.${process.pid}.${Date.now()}.tmp`;
    fs.writeFileSync(tmp, nextContent, { encoding: 'utf8', mode: exists ? fs.statSync(filePath).mode : 0o644 });
    fs.renameSync(tmp, filePath);
  }

  const synced = [...kept, ...added];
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
    block: rendered,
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
      hasManagedBlock: Boolean(findManagedBlock(text.split(/\r?\n/)).block),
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

