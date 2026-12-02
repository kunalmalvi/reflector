// Command-line interface used by the /reflector slash command, the agent, and the user.
// runCli() never exits the process and never prints; it returns { code, out } so hooks can reuse it.

import fs from 'node:fs';
import path from 'node:path';
import {
  MISTAKE_TYPES,
  MODES,
  configPath,
  dataDir,
  deleteState,
  effectiveSettings,
  loadConfig,
  loadState,
  resolveSessionId,
  saveConfig,
  sessionExists,
  sessionPath,
  thresholdFor,
  updateState,
} from './state.mjs';
import {
  activeRules,
  addRule,
  buildRuleRequest,
  dismissPattern,
  findRule,
  pendingPatterns,
  recordMistake,
  reviseRule,
  ruleVerdict,
  setRuleStatus,
} from './engine.mjs';
import { validateRule } from './rules.mjs';
import { redact, tokenize, truncate } from './util.mjs';
import { fileURLToPath } from 'node:url';
import { selftest } from './selftest.mjs';
import { forgetRule, loadMemory, projectRoot, rememberRule } from './memory.mjs';

export const VERSION = '0.4.0';

const HELP = `Reflector AI Agent ${VERSION}: learns from repeated mistakes within a session.

Usage: reflector <command> [args] [--session <id>] [--json]

Viewing
  status                      Overview: mode, counts, rules, patterns close to the threshold (default)
  list [--all]                Active and proposed rules (--all adds removed and retired ones)
  stats                       Mistake counts per type, every pattern, and rule effectiveness
  log [--limit N]             Full mistake log for this session
  report                      Session report: what went wrong, which rules worked, fixes learned, rules worth keeping
  export [--proven]           Active rules as Markdown, to paste into CLAUDE.md / AGENTS.md (--proven: only rules that worked)

Managing rules
  add "<rule>"                Add your own rule (active immediately)
  remove <rN|all>             Remove a rule
  approve <rN|all>            Activate a proposed rule (confirm mode)
  reject <rN>                 Discard a proposed rule
  revise <rN> "<rule>"        Replace a rule's text
  validate "<rule>"           Check a rule without saving it
  dismiss <pN>                Mark a pattern as a false positive and stop tracking it

Agent use
  save-rule <pN> "<rule>"     Save the rule for a pattern (normally done automatically from the reply)
  record <type> "<what went wrong>" [--key K]
                              Log a mistake hooks cannot see (types: ${MISTAKE_TYPES.join(', ')})

Settings (session only unless --global)
  mode [auto|confirm|off]     auto: rules activate at once; confirm: you approve each; off: track only
  enable | disable            Shortcuts for mode auto | mode off
  threshold [N]               Occurrences before a rule is generated (default 3, minimum 2)
  track <type> <on|off>       Turn tracking of one mistake type on or off (always global)
  type-threshold <type> <N|default>
                              Per-type threshold, e.g. recall 2 (always global)
  preflight <warn|block|off>  Before re-running a call that already failed identically (always global)
  config                      Show the global config file and values
  clear                       Delete this session's mistakes and rules

Project memory (opt-in; rules that worked are kept for the project and loaded into new sessions)
  memory [on|off]             Show remembered rules for this project, or turn memory on/off (global)
  remember <rN>               Keep a session rule for this project now, without waiting for it to prove itself
  forget <kN|all>             Delete remembered rules for this project
  doctor                      Check the installation, state directory and session lookup
  selftest [claude|codex]     Run a scripted session through the hooks in a temp directory

Rule format: When <situation>, always|never <guidance> because <rationale>.`;

function parseArgs(argv) {
  const flags = { json: false, all: false, global: false, session: null, limit: 30, key: null };
  const args = [];
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--json') flags.json = true;
    else if (a === '--all') flags.all = true;
    else if (a === '--global') flags.global = true;
    else if (a === '--proven') flags.proven = true;
    else if (a === '--session' || a === '-s') flags.session = argv[++i] ?? null;
    else if (a.startsWith('--session=')) flags.session = a.slice(10);
    else if (a === '--limit') flags.limit = Number.parseInt(argv[++i], 10) || 30;
    else if (a === '--key') flags.key = argv[++i] ?? null;
    else if (a === '--cwd') flags.cwd = argv[++i];
    else args.push(a);
  }
  return { flags, args };
}

function shortId(id) {
  return String(id).length > 12 ? `${String(id).slice(0, 8)}…` : String(id);
}

function ruleLine(state, r) {
  const since = Math.max(0, state.clock.tool_calls - (r.created_call ?? 0));
  const bits = [
    r.status !== 'active' ? r.status : null,
    r.source === 'user' ? 'added by you' : r.source === 'memory' ? `remembered (${r.memory_id})` : r.pattern_id ? `from ${r.pattern_id}` : null,
    r.memory_id && r.source !== 'memory' ? `kept for project as ${r.memory_id}` : null,
    `applied ${r.applied || 0}x`,
    `recurred ${r.recurrences || 0}x in ${since} tool calls since added`,
    r.needs_revision ? 'NEEDS REVISION' : null,
  ].filter(Boolean);
  return `  ${r.id}  ${r.text}\n      ${bits.join(' · ')}`;
}

function countByType(state) {
  const counts = Object.fromEntries(MISTAKE_TYPES.map((t) => [t, 0]));
  for (const m of state.mistakes) counts[m.type] = (counts[m.type] || 0) + 1;
  return counts;
}

function statusText(state, settings) {
  const counts = countByType(state);
  const active = activeRules(state);
  const proposed = state.rules.filter((r) => r.status === 'proposed');
  const near = state.patterns
    .filter((p) => p.status === 'tracking' && p.count > 0)
    .sort((a, b) => b.count - a.count)
    .slice(0, 5);
  const pending = pendingPatterns(state);
  const out = [
    `Reflector AI Agent: session ${shortId(state.session_id)} (${state.platform}), mode ${settings.mode}, threshold ${settings.threshold}${Object.keys(settings.thresholds || {}).length ? ` (${Object.entries(settings.thresholds).map(([t, n]) => `${t} ${n}`).join(', ')})` : ''}, turn ${state.clock.turn}`,
    `Mistakes logged: ${state.mistakes.length} (${MISTAKE_TYPES.map((t) => `${t} ${counts[t]}`).join(', ')})`,
    '',
    active.length ? `Active rules (${active.length}):` : 'Active rules: none yet.',
    ...active.map((r) => ruleLine(state, r)),
  ];
  if (proposed.length) out.push('', `Proposed rules waiting for approval (${proposed.length}):`, ...proposed.map((r) => ruleLine(state, r)), '  Approve with: /reflector approve <id>  ·  discard with: /reflector reject <id>');
  if (pending.length) out.push('', `Rule requested from the agent for: ${pending.map((p) => `${p.id} (${p.type}/${p.subtype}, ${p.count}x)`).join(', ')}`);
  if (near.length) {
    out.push('', 'Patterns being tracked:');
    for (const p of near) out.push(`  ${p.id}  ${p.type}/${p.subtype}  ${p.count}/${thresholdFor(settings, p.type)}  ${truncate(lastDescription(state, p), 90)}`);
  }
  if (settings.mode === 'off') out.push('', 'Rule generation is off. Turn it on with: /reflector enable');
  return out.join('\n');
}

function lastDescription(state, p) {
  const m = state.mistakes.find((x) => x.id === p.mistake_ids.at(-1));
  return m ? m.description : '';
}

function statsText(state, settings) {
  const counts = countByType(state);
  const out = [`Mistakes by type (session ${shortId(state.session_id)}, ${state.clock.turn} turns, ${state.clock.tool_calls} tool calls):`];
  for (const t of MISTAKE_TYPES) out.push(`  ${t.padEnd(11)} ${String(counts[t]).padStart(3)}${settings.track[t] === false ? '  (not tracked)' : ''}`);
  out.push('', state.patterns.length ? 'Patterns:' : 'Patterns: none yet.');
  for (const p of state.patterns) {
    out.push(`  ${p.id.padEnd(4)} ${`${p.type}/${p.subtype}`.padEnd(28)} ${String(p.count).padStart(2)}x  ${p.status.padEnd(9)} ${p.rule_id ? `rule ${p.rule_id}  ` : ''}${truncate(lastDescription(state, p), 70)}`);
  }
  const rules = state.rules.filter((r) => r.status !== 'removed');
  if (rules.length) {
    out.push('', 'Rule effectiveness (recurrences of the same pattern after the rule was added):');
    for (const r of rules) {
      const after = r.history.reduce((n, h) => n + (h.recurrences || 0), 0) + r.recurrences;
      const revised = r.history.length ? `  revisions: ${r.history.length} (${r.recurrences}x since last)` : '';
      out.push(`  ${r.id.padEnd(4)} ${r.status.padEnd(8)} before: ${r.pattern_id ? `${r.baseline ?? 0}x` : 'n/a'}  after: ${after}x  reminders: ${r.applied || 0}${revised}`);
    }
  }
  return out.join('\n');
}

function logText(state, limit) {
  if (!state.mistakes.length) return 'No mistakes logged in this session.';
  return state.mistakes
    .slice(-limit)
    .map((m) => `  ${m.id.padEnd(5)} turn ${String(m.turn).padStart(3)}  ${`${m.type}/${m.subtype}`.padEnd(28)} ${m.pattern_id.padEnd(4)} ${truncate(m.description, 110)}`)
    .join('\n');
}

function exportText(state, proven = false) {
  const rules = activeRules(state).filter((r) => !proven || ruleVerdict(state, r) === 'worked');
  if (!rules.length) return proven ? 'No rules have proven themselves yet.' : 'No active rules to export.';
  return ['## Rules learned by Reflector', '', ...rules.map((r) => `- ${r.text}`)].join('\n');
}

function reportText(state, settings) {
  const counts = countByType(state);
  const failedCalls = state.mistakes.filter((m) => m.source === 'tool').length;
  const out = [
    '# Reflector session report',
    '',
    `Session ${shortId(state.session_id)} (${state.platform}): ${state.clock.turn} turns, ${state.clock.tool_calls} tool calls, ${state.mistakes.length} mistakes (${MISTAKE_TYPES.filter((t) => counts[t]).map((t) => `${t} ${counts[t]}`).join(', ') || 'none'}).`,
  ];
  if (failedCalls) out.push(`${failedCalls} tool calls failed (${Math.round((100 * failedCalls) / Math.max(1, state.clock.tool_calls))}% of all calls).`);

  const rules = state.rules.filter((r) => ['active', 'proposed', 'retired'].includes(r.status));
  if (rules.length) {
    out.push('', '## Rules', '', '| Rule | Before | After | Reminders | Verdict |', '|---|---|---|---|---|');
    for (const r of rules) {
      const after = (r.history || []).reduce((n, h) => n + (h.recurrences || 0), 0) + (r.recurrences || 0);
      const verdict = { worked: 'worked', unproven: 'not tested yet', partly: 'recurred', failing: 'not working' }[ruleVerdict(state, r)];
      out.push(`| ${r.id}: ${r.text.replace(/\|/g, '\\|')} | ${r.pattern_id ? r.baseline ?? 0 : '-'} | ${after} | ${r.applied || 0} | ${r.status === 'active' ? verdict : r.status} |`);
    }
  }

  const open = state.patterns.filter((p) => ['tracking', 'pending'].includes(p.status) && p.count >= 2).sort((a, b) => b.count - a.count);
  if (open.length) {
    out.push('', '## Repeated mistakes without a rule', '');
    for (const p of open) out.push(`- ${p.id} ${p.type}/${p.subtype}, ${p.count}x: ${truncate(lastDescription(state, p), 120)}`);
  }

  const fixes = state.patterns.flatMap((p) => (p.fixes || []).map((f) => ({ p, f })));
  if (fixes.length) {
    out.push('', '## Fixes learned', '');
    for (const { p, f } of fixes.slice(-8)) out.push(`- ${p.id}: \`${truncate(f.failed, 70)}\` failed, \`${truncate(f.worked, 70)}\` worked${f.between.length ? ` (after ${f.between.map((b) => `\`${truncate(b, 50)}\``).join(', ')})` : ''}`);
  }

  const keep = activeRules(state).filter((r) => ruleVerdict(state, r) === 'worked');
  out.push('', '## Worth keeping permanently', '');
  if (keep.length) {
    out.push('These rules stopped a repeated mistake. To keep them beyond this session, add them to CLAUDE.md or AGENTS.md (`/reflector export --proven`).', '');
    for (const r of keep) out.push(`- ${r.text}`);
  } else {
    out.push('None yet.');
  }
  if (settings.mode === 'off') out.push('', 'Rule generation is off for this session.');
  return out.join('\n');
}

function resultText(res, verb) {
  if (!res.ok) return { code: 1, out: [`Rule not saved:`, ...res.errors.map((e) => `  - ${e}`)].join('\n') };
  const lines = [`${verb} ${res.rule.id} (${res.rule.status}): ${res.rule.text}`];
  for (const w of res.warnings || []) lines.push(`  warning: ${w}`);
  if (res.retired) lines.push(`  retired ${res.retired.id} to stay within max_rules`);
  if (res.rule.status === 'proposed') lines.push(`  Approve with: /reflector approve ${res.rule.id}`);
  return { code: 0, out: lines.join('\n') };
}

function doctor(flags) {
  const lines = [];
  const major = Number.parseInt(process.versions.node.split('.')[0], 10);
  lines.push(`${major >= 18 ? 'ok  ' : 'FAIL'} node ${process.versions.node} (needs 18+)`);
  const dir = dataDir();
  try {
    fs.mkdirSync(dir, { recursive: true });
    fs.accessSync(dir, fs.constants.W_OK);
    lines.push(`ok   state directory writable: ${dir}`);
  } catch (e) {
    lines.push(`FAIL state directory not writable: ${dir} (${e.code || e.message}). Set REFLECTOR_DATA_DIR.`);
  }
  const sid = resolveSessionId(flags.session, flags.cwd);
  lines.push(sid ? `ok   session: ${sid}${sessionExists(sid) ? '' : ' (no state yet)'}` : 'warn no session found yet: hooks have not run here. Check the plugin is enabled (and trusted in /hooks on Codex).');
  const cfg = loadConfig();
  lines.push(`ok   config: mode ${cfg.mode}, threshold ${cfg.threshold} (${fs.existsSync(configPath()) ? configPath() : 'defaults'})`);
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
  lines.push(`ok   plugin root: ${root}`);
  return { code: lines.some((l) => l.startsWith('FAIL')) ? 1 : 0, out: lines.join('\n') };
}

export function runCli(argv, ctx = {}) {
  const { flags, args } = parseArgs(argv);
  const cmd = (args.shift() || 'status').toLowerCase();
  if (['help', '-h', '--help'].includes(cmd)) return { code: 0, out: HELP };
  if (cmd === 'version' || cmd === '--version') return { code: 0, out: VERSION };
  if (cmd === 'doctor') return doctor(flags);
  if (cmd === 'selftest') return selftest(args[0] === 'codex' ? 'codex' : 'claude');
  if (cmd === 'config') {
    const cfg = loadConfig();
    return { code: 0, out: flags.json ? JSON.stringify(cfg, null, 2) : `${configPath()}\n${JSON.stringify(cfg, null, 2)}` };
  }
  if (cmd === 'track') {
    const [type, value] = args;
    if (!MISTAKE_TYPES.includes(type) || !['on', 'off'].includes(value)) return { code: 2, out: `Usage: track <${MISTAKE_TYPES.join('|')}> <on|off>` };
    const cfg = loadConfig();
    saveConfig({ track: { ...cfg.track, [type]: value === 'on' } });
    return { code: 0, out: `Tracking of ${type} is now ${value} (global).` };
  }

  if (cmd === 'memory' && ['on', 'off'].includes(args[0])) {
    saveConfig({ memory: args[0] === 'on' ? 'project' : 'off' });
    return {
      code: 0,
      out: args[0] === 'on'
        ? 'Project memory is on (global). Rules that stop a repeated mistake are kept per project and loaded into new sessions. See them with /reflector memory.'
        : 'Project memory is off (global). Remembered rules are kept on disk but no longer loaded; delete them with /reflector forget all.',
    };
  }
  if (cmd === 'memory') {
    const cwd = flags.cwd || ctx.cwd || process.cwd();
    const mem = loadMemory(cwd);
    const cfg = loadConfig();
    const lines = [`Project memory: ${cfg.memory === 'project' ? 'on' : 'off'} · project ${projectRoot(cwd)} · ${mem.rules.length} rule${mem.rules.length === 1 ? '' : 's'}`];
    for (const k of mem.rules) {
      lines.push(`  ${k.id}  ${k.text}`, `      used in ${k.sessions || 0} session(s) · recurred ${k.recurrences || 0}x · strikes ${k.strikes || 0}/2 · last applied ${(k.last_applied_at || k.created_at || '').slice(0, 10)}`);
    }
    if (!mem.rules.length) lines.push(cfg.memory === 'project' ? '  Nothing yet. Rules are kept once they stop a repeated mistake.' : '  Turn it on with: /reflector memory on');
    return { code: 0, out: lines.join('\n') };
  }
  if (cmd === 'forget') {
    const [id] = args;
    if (!id) return { code: 2, out: 'Usage: forget <kN|all>' };
    const n = forgetRule(flags.cwd || ctx.cwd || process.cwd(), id.toLowerCase());
    return n ? { code: 0, out: `Forgot ${n} remembered rule${n === 1 ? '' : 's'} for this project.` } : { code: 1, out: `No remembered rule ${id}. See /reflector memory.` };
  }

  if (cmd === 'type-threshold') {
    const [type, value] = args;
    if (!MISTAKE_TYPES.includes(type) || !value) return { code: 2, out: `Usage: type-threshold <${MISTAKE_TYPES.join('|')}> <N|default>` };
    const cfg = loadConfig();
    const thresholds = { ...cfg.thresholds };
    if (value === 'default') delete thresholds[type];
    else {
      const n = Number.parseInt(value, 10);
      if (!Number.isInteger(n) || n < 2 || n > 20) return { code: 2, out: 'Threshold must be an integer from 2 to 20.' };
      thresholds[type] = n;
    }
    saveConfig({ thresholds });
    return { code: 0, out: `Threshold for ${type}: ${thresholds[type] ?? `${cfg.threshold} (default)`} (global).` };
  }
  if (cmd === 'preflight') {
    const [value] = args;
    if (!value) return { code: 0, out: `Preflight: ${loadConfig().preflight}` };
    if (!['warn', 'block', 'off'].includes(value)) return { code: 2, out: 'Usage: preflight <warn|block|off>' };
    saveConfig({ preflight: value });
    return { code: 0, out: `Preflight set to ${value} (global).` };
  }

  const sessionId = resolveSessionId(flags.session || ctx.sessionId, flags.cwd || ctx.cwd);
  if (!sessionId) {
    return { code: 1, out: 'No Reflector session found. Hooks record a session on the first prompt; check that the plugin is enabled, or pass --session <id>. Run "reflector doctor" for details.' };
  }
  const meta = { cwd: ctx.cwd, platform: ctx.platform };

  const readOnly = ['status', 'list', 'stats', 'log', 'export', 'report', 'validate'];
  if (readOnly.includes(cmd)) {
    const state = loadState(sessionId, meta);
    const settings = effectiveSettings(state);
    if (flags.json && cmd !== 'validate') {
      return { code: 0, out: JSON.stringify({ settings, ...state }, null, 2) };
    }
    switch (cmd) {
      case 'status':
        return { code: 0, out: statusText(state, settings) };
      case 'list': {
        const rules = state.rules.filter((r) => flags.all || ['active', 'proposed'].includes(r.status));
        return { code: 0, out: rules.length ? rules.map((r) => ruleLine(state, r)).join('\n') : 'No active rules in this session.' };
      }
      case 'stats':
        return { code: 0, out: statsText(state, settings) };
      case 'log':
        return { code: 0, out: logText(state, flags.limit) };
      case 'export':
        return { code: 0, out: exportText(state, flags.proven) };
      case 'report':
        return { code: 0, out: reportText(state, settings) };
      case 'validate': {
        const res = validateRule(args.join(' '), { existing: state.rules });
        return {
          code: res.ok ? 0 : 1,
          out: res.ok ? ['Valid rule.', ...res.warnings.map((w) => `  warning: ${w}`)].join('\n') : ['Invalid rule:', ...res.errors.map((e) => `  - ${e}`)].join('\n'),
        };
      }
    }
  }

  if (cmd === 'clear') {
    deleteState(sessionId);
    return { code: 0, out: `Cleared all mistakes and rules for session ${shortId(sessionId)}.` };
  }

  const globalSetting = (patch, label) => {
    saveConfig(patch);
    return { code: 0, out: `${label} (global default; current session overrides cleared).` };
  };

  return updateState(sessionId, meta, (state) => {
    const settings = effectiveSettings(state);
    switch (cmd) {
      case 'add': {
        const text = args.join(' ');
        if (!text) return { code: 2, out: 'Usage: add "When <situation>, always <guidance> because <rationale>."' };
        return resultText(addRule(state, text, { source: 'user', settings }), 'Added');
      }
      case 'save-rule': {
        const [pid, ...rest] = args;
        if (!/^p\d+$/i.test(pid || '') || !rest.length) return { code: 2, out: 'Usage: save-rule <pN> "<rule>"' };
        return resultText(addRule(state, rest.join(' '), { patternId: pid.toLowerCase(), source: 'auto', settings }), 'Saved');
      }
      case 'revise': {
        const [rid, ...rest] = args;
        if (!rid || !rest.length) return { code: 2, out: 'Usage: revise <rN> "<rule>"' };
        return resultText(reviseRule(state, rid, rest.join(' ')), 'Revised');
      }
      case 'remove':
      case 'rm':
      case 'delete': {
        const [id] = args;
        if (!id) return { code: 2, out: 'Usage: remove <rN|all>' };
        if (id === 'all') {
          const ids = state.rules.filter((r) => ['active', 'proposed'].includes(r.status)).map((r) => setRuleStatus(state, r.id, 'removed').id);
          return { code: 0, out: ids.length ? `Removed ${ids.join(', ')}.` : 'No rules to remove.' };
        }
        const rule = findRule(state, id);
        if (!rule || rule.status === 'removed') return { code: 1, out: `No rule ${id}. See /reflector list.` };
        setRuleStatus(state, id, 'removed');
        const hint = rule.memory_id ? `\n  Removed for this session only. To delete it for the project: /reflector forget ${rule.memory_id}` : '';
        return { code: 0, out: `Removed ${rule.id}: ${rule.text}${hint}` };
      }
      case 'approve': {
        const [id] = args;
        const targets = id === 'all' || !id ? state.rules.filter((r) => r.status === 'proposed') : [findRule(state, id)].filter((r) => r && r.status === 'proposed');
        if (!targets.length) return { code: 1, out: id ? `No proposed rule ${id}.` : 'No proposed rules.' };
        for (const r of targets) r.status = 'active';
        return { code: 0, out: targets.map((r) => `Activated ${r.id}: ${r.text}`).join('\n') };
      }
      case 'reject': {
        const [id] = args;
        const rule = id && findRule(state, id);
        if (!rule || rule.status !== 'proposed') return { code: 1, out: `No proposed rule ${id || ''}.`.trim() };
        setRuleStatus(state, id, 'rejected');
        return { code: 0, out: `Rejected ${rule.id}.` };
      }
      case 'remember': {
        const [id] = args;
        const rule = id && findRule(state, id);
        if (!rule || rule.status !== 'active') return { code: 1, out: `No active rule ${id || ''}. See /reflector list.`.trim() };
        if (rule.memory_id) return { code: 0, out: `${rule.id} is already kept for this project as ${rule.memory_id}.` };
        const res = rememberRule(state.cwd || ctx.cwd || process.cwd(), { ...rule, session_id: state.session_id }, loadConfig(), { reason: 'manual' });
        if (!res.memoryRule) return { code: 1, out: `Not kept: ${(res.errors || []).join(' ')}` };
        rule.memory_id = res.memoryRule.id;
        rule.remember = true;
        const off = loadConfig().memory !== 'project' ? '\n  Project memory is off, so it will not load into new sessions until you run: /reflector memory on' : '';
        return { code: 0, out: `Kept ${rule.id} for this project as ${res.memoryRule.id}.${off}` };
      }
      case 'dismiss': {
        const [id] = args;
        const p = id && dismissPattern(state, id);
        if (!p) return { code: 1, out: `No pattern ${id || ''}. See /reflector stats.`.trim() };
        return { code: 0, out: `Dismissed ${p.id} (${p.type}/${p.subtype}); similar events will be ignored this session.` };
      }
      case 'record': {
        const [type, ...rest] = args;
        if (!MISTAKE_TYPES.includes(type) || !rest.length) return { code: 2, out: `Usage: record <${MISTAKE_TYPES.join('|')}> "<what went wrong>" [--key K]` };
        const description = truncate(redact(rest.join(' ').replace(/\s+/g, ' ').trim()), 220);
        const det = { source: 'agent', type, subtype: 'self_reported', key: flags.key ? `agent|${flags.key}` : '', keywords: tokenize(`${flags.key || ''} ${description}`, 12), description, evidence: description };
        const { pattern, event } = recordMistake(state, det, settings);
        if (event === 'dismissed') return { code: 0, out: `Ignored: pattern ${pattern.id} was dismissed.` };
        if (!pattern) return { code: 0, out: `Not recorded: tracking of ${type} is off.` };
        const lines = [`Recorded under ${pattern.id} (${pattern.count}/${thresholdFor(settings, pattern.type)}).`];
        if (event === 'threshold') lines.push('', buildRuleRequest(state, pattern, settings));
        return { code: 0, out: lines.join('\n') };
      }
      case 'mode':
      case 'enable':
      case 'disable': {
        const value = cmd === 'enable' ? (loadConfig().mode === 'off' ? 'auto' : loadConfig().mode) : cmd === 'disable' ? 'off' : args[0];
        if (!value) return { code: 0, out: `Mode: ${settings.mode}${state.settings.mode ? ' (session override)' : ''}` };
        if (!MODES.includes(value)) return { code: 2, out: `Mode must be one of: ${MODES.join(', ')}` };
        if (flags.global) {
          state.settings.mode = null;
          return globalSetting({ mode: value }, `Mode set to ${value}`);
        }
        state.settings.mode = value;
        return { code: 0, out: `Mode for this session: ${value}.${value === 'off' ? ' Mistakes are still tracked; no rules are generated.' : ''}` };
      }
      case 'threshold': {
        if (!args[0]) return { code: 0, out: `Threshold: ${settings.threshold}` };
        const n = Number.parseInt(args[0], 10);
        if (!Number.isInteger(n) || n < 2 || n > 20) return { code: 2, out: 'Threshold must be an integer from 2 to 20.' };
        if (flags.global) {
          state.settings.threshold = null;
          return globalSetting({ threshold: n }, `Threshold set to ${n}`);
        }
        state.settings.threshold = n;
        return { code: 0, out: `Threshold for this session: ${n}.` };
      }
      default:
        return { code: 2, out: `Unknown command "${cmd}".\n\n${HELP}` };
    }
  });
}

export function sessionFileFor(id) {
  return sessionPath(id);
}
