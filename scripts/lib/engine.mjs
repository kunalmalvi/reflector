// Core logic: cluster mistakes into patterns, trigger rule requests at the threshold, store and
// validate rules, measure whether rules work, and build the text injected into the agent's context.

import { nextId } from './state.mjs';
import { parseRule, ruleTriggers, validateRule } from './rules.mjs';
import { callTargets } from './detect.mjs';
import { overlap, stripQuotes, tokenize, truncate } from './util.mjs';

const CORRECTION_FAMILY = new Set(['reasoning', 'recall']);

function compatibleTypes(a, b) {
  return a === b || (CORRECTION_FAMILY.has(a) && CORRECTION_FAMILY.has(b));
}

export function activeRules(state) {
  return state.rules.filter((r) => r.status === 'active');
}

export function findRule(state, id) {
  return state.rules.find((r) => r.id === String(id).toLowerCase().replace(/^#/, ''));
}

export function findPattern(state, id) {
  return state.patterns.find((p) => p.id === String(id).toLowerCase().replace(/^#/, ''));
}

// Dismissed patterns still match, so a false positive the user dismissed stays silent.
function matchPattern(state, det) {
  const live = state.patterns;
  if (det.source === 'tool') {
    const exact = live.find((p) => p.source === 'tool' && p.key === det.key);
    if (exact) return exact;
    const exe = det.command_head.split(' ')[0];
    let best = null;
    let bestScore = 0;
    for (const p of live) {
      if (p.source !== 'tool' || p.type !== det.type || p.subtype !== det.subtype) continue;
      if (p.tool.toLowerCase() !== det.tool.toLowerCase() || p.command_head.split(' ')[0] !== exe) continue;
      const sim = overlap(tokenize(p.fingerprint, 20), tokenize(det.fingerprint, 20)).jaccard;
      if (sim >= 0.6 && sim > bestScore) {
        best = p;
        bestScore = sim;
      }
    }
    return best;
  }
  if (det.key) {
    const keyed = live.find((p) => p.key === det.key);
    if (keyed) return keyed;
  }
  let best = null;
  let bestScore = 0;
  for (const p of live) {
    if (p.source === 'tool' || !compatibleTypes(p.type, det.type)) continue;
    const o = overlap(det.keywords, p.keywords);
    const good = o.shared >= 2 || (o.shared >= 1 && o.coef >= 0.34);
    if (good && o.coef > bestScore) {
      best = p;
      bestScore = o.coef;
    }
  }
  if (best) return best;
  // "Again!" / "for the third time" with no shared words refers to the most recent correction.
  if (det.repeat) {
    const recent = live
      .filter((p) => p.source !== 'tool' && compatibleTypes(p.type, det.type) && p.last_turn >= state.clock.turn - 6)
      .sort((a, b) => b.last_turn - a.last_turn)[0];
    if (recent) return recent;
  }
  return null;
}

// Record one detected mistake. Returns { mistake, pattern, event } where event is one of
// 'counted' | 'threshold' | 'recurrence' | 'revise' | null (type not tracked).
export function recordMistake(state, det, settings) {
  if (settings.track && settings.track[det.type] === false) return { mistake: null, pattern: null, event: null };
  const turn = state.clock.turn;
  let pattern = matchPattern(state, det);
  if (pattern?.status === 'dismissed') return { mistake: null, pattern, event: 'dismissed' };
  if (!pattern) {
    pattern = {
      id: nextId(state, 'p'),
      source: det.source === 'tool' ? 'tool' : det.source,
      type: det.type,
      subtype: det.subtype,
      key: det.key || '',
      tool: det.tool || '',
      command_head: det.command_head || '',
      fingerprint: det.fingerprint || '',
      keywords: [...(det.keywords || [])],
      count: 0,
      first_turn: turn,
      last_turn: turn,
      mistake_ids: [],
      status: 'tracking',
      requested_turn: null,
      requests: 0,
      stop_nudged: false,
      rule_id: null,
    };
    state.patterns.push(pattern);
  }
  const mistake = {
    id: nextId(state, 'm'),
    type: det.type,
    subtype: det.subtype,
    source: det.source,
    pattern_id: pattern.id,
    turn,
    tool_call: state.clock.tool_calls,
    at: new Date().toISOString(),
    description: det.description,
    evidence: det.evidence,
    signals: det.signals,
  };
  state.mistakes.push(mistake);

  pattern.count += 1;
  if (det.ordinal && det.ordinal > pattern.count) pattern.count = det.ordinal;
  pattern.last_turn = turn;
  pattern.mistake_ids.push(mistake.id);
  pattern.keywords = [...new Set([...pattern.keywords, ...(det.keywords || [])])].slice(0, 24);
  // Recall outranks reasoning: "I already told you" means the earlier correction was not retained.
  if (CORRECTION_FAMILY.has(pattern.type) && det.type === 'recall' && pattern.type !== 'recall') {
    pattern.type = 'recall';
    pattern.subtype = det.subtype;
  }

  let event = 'counted';
  const rule = pattern.rule_id ? findRule(state, pattern.rule_id) : null;
  if (pattern.status === 'ruled' && rule && ['active', 'proposed'].includes(rule.status)) {
    rule.recurrences += 1;
    rule.last_recurrence_turn = turn;
    event = 'recurrence';
    if (rule.status === 'active' && rule.recurrences >= 2 && !rule.needs_revision) {
      rule.needs_revision = true;
      rule.revision_requested_turn = turn;
      event = 'revise';
    }
  } else if (pattern.status === 'ruled') {
    // The rule was removed or rejected: start counting afresh.
    pattern.status = 'tracking';
    pattern.rule_id = null;
    pattern.count = 1;
  }
  if (pattern.status === 'tracking' && pattern.count >= settings.threshold && settings.mode !== 'off') {
    pattern.status = 'pending';
    event = 'threshold';
  }
  if (pattern.status === 'pending' && event !== 'threshold') event = 'threshold'; // another hit while still waiting
  if (pattern.status === 'pending') {
    pattern.requested_turn = turn;
    pattern.requests += 1;
    pattern.stop_nudged = false;
  }
  return { mistake, pattern, event };
}

function describeType(p) {
  return `${p.type}/${p.subtype}`;
}

function occurrences(state, pattern, max = 4) {
  const ms = pattern.mistake_ids
    .slice(-max)
    .map((id) => state.mistakes.find((m) => m.id === id))
    .filter(Boolean);
  return ms.map((m, i) => `  ${i + 1}. turn ${m.turn}: ${truncate(m.description, 200)}`).join('\n');
}

export function buildRuleRequest(state, pattern, settings) {
  const verb = settings.mode === 'confirm' ? 'Proposing rule' : 'Adding rule';
  const existing = activeRules(state);
  const lines = [
    `[Reflector] Repeated mistake: pattern ${pattern.id} (${describeType(pattern)}) happened ${pattern.count} times this session.`,
    occurrences(state, pattern),
    'Work out the root cause, then write ONE rule that would have prevented every occurrence:',
    '  When <specific situation>, always|never <concrete action> because <brief reason>.',
    'Name the tool, command, file type or topic. Max 2 sentences. Add to existing guidance; never weaken safety rules.',
  ];
  if (existing.length) {
    lines.push('Existing rules (do not contradict or duplicate):');
    for (const r of existing) lines.push(`  ${r.id}. ${r.text}`);
  }
  lines.push(
    'Put this line in your reply, on its own line, so Reflector can save it when the turn ends:',
    `  I noticed I made this mistake ${pattern.count} times. ${verb} [${pattern.id}]: "When …, always … because …"`,
    settings.mode === 'confirm'
      ? `The user approves it with /reflector approve. Then apply it.`
      : 'It becomes active immediately. Apply it from now on, starting with the current task.',
    `If these were not really the same mistake, write "Reflector: dismiss ${pattern.id}" instead.`,
  );
  return lines.filter(Boolean).join('\n');
}

export function buildRevisionRequest(state, rule, pattern) {
  const last = pattern ? state.mistakes.find((m) => m.id === pattern.mistake_ids.at(-1)) : null;
  return [
    `[Reflector] Rule ${rule.id} did not prevent the mistake. It recurred ${rule.recurrences} times since it was added:`,
    `  "${rule.text}"`,
    last ? `  Latest: turn ${last.turn}: ${truncate(last.description, 200)}` : '',
    'Find what the rule missed and rewrite it. Put this line in your reply, on its own line:',
    `  Revising rule [${rule.id}]: "When …, always … because …"`,
  ]
    .filter(Boolean)
    .join('\n');
}

export function rulesHash(state) {
  return activeRules(state)
    .map((r) => `${r.id}:${r.text}`)
    .join('|');
}

export function rulesBlock(state, heading = 'Active rules for this session') {
  const rules = activeRules(state);
  if (!rules.length) return '';
  return [
    `[Reflector] ${heading}. They were learned from mistakes you repeated; follow them:`,
    ...rules.map((r) => `  ${r.id}. ${r.text}`),
  ].join('\n');
}

export function markInjected(state) {
  state.injected = { rules_hash: rulesHash(state), turn: state.clock.turn };
  for (const r of activeRules(state)) r.last_reminded_turn = state.clock.turn;
}

// Rules whose situation overlaps the new prompt and that were not shown recently.
export function rulesRelevantToPrompt(state, prompt, max = 2) {
  const tokens = tokenize(prompt, 40);
  const turn = state.clock.turn;
  return activeRules(state)
    .map((r) => ({ r, o: overlap(r.triggers?.keywords || [], tokens) }))
    .filter(({ r, o }) => (o.shared >= 2 || (o.shared >= 1 && o.coef >= 0.5)) && (r.last_reminded_turn ?? -99) < turn - 2)
    .sort((a, b) => b.o.coef - a.o.coef)
    .slice(0, max)
    .map(({ r }) => r);
}

function extOf(file) {
  const base = String(file).split(/[\\/]/).pop().toLowerCase();
  if (base === 'dockerfile') return 'dockerfile';
  const i = base.lastIndexOf('.');
  return i > 0 ? base.slice(i + 1) : '';
}

// The rule (if any) that applies to the tool call about to run: same command, same tool,
// a file type the rule names (only for writes), or a path the rule names.
export function ruleForToolCall(state, toolName, toolInput) {
  const target = callTargets(toolName, toolInput);
  const tool = target.tool.toLowerCase();
  const head = target.head;
  const turn = state.clock.turn;
  for (const r of activeRules(state)) {
    const t = r.triggers || {};
    const headHit = head && (t.command_heads || []).some((h) => {
      const [a, b] = h.split(' ');
      const [x, y] = head.split(' ');
      return a === x && (!b || b === y);
    });
    const toolHit = (t.tools || []).includes(tool);
    const extHit = target.writes && target.files.some((f) => (t.extensions || []).includes(extOf(f)));
    const pathHit = (t.paths || []).some((p) => target.files.some((f) => f.includes(p)) || (target.command && target.command.includes(p)));
    if (!headHit && !toolHit && !extHit && !pathHit) continue;
    const recently = r.last_reminded_turn === turn && state.clock.tool_calls - (r.last_reminded_call ?? -99) < 15;
    if (recently) continue;
    return r;
  }
  return null;
}

export function noteApplied(state, rule, viaTool = false) {
  rule.applied = (rule.applied || 0) + 1;
  rule.last_reminded_turn = state.clock.turn;
  if (viaTool) rule.last_reminded_call = state.clock.tool_calls;
}

function retireOverflow(state, settings) {
  const active = activeRules(state);
  if (active.length <= settings.max_rules) return null;
  const victim = active
    .filter((r) => r.source !== 'user')
    .sort((a, b) => (a.applied || 0) - (b.applied || 0) || a.created_turn - b.created_turn)[0];
  if (victim) victim.status = 'retired';
  return victim || null;
}

// Validate and store a rule. source: 'auto' (agent, from a pattern) | 'user' (typed by the user).
export function addRule(state, text, { patternId = null, source = 'auto', settings }) {
  const pattern = patternId ? findPattern(state, patternId) : null;
  if (patternId && !pattern) return { ok: false, errors: [`Unknown pattern ${patternId}.`], warnings: [] };
  const result = validateRule(text, { existing: state.rules, pattern });
  if (!result.ok) return result;
  const status = source === 'user' || settings.mode !== 'confirm' ? 'active' : 'proposed';
  const rule = {
    id: nextId(state, 'r'),
    text: result.parsed.text,
    status,
    source,
    pattern_id: pattern?.id || null,
    mistake_type: pattern?.type || null,
    triggers: ruleTriggers(result.parsed, pattern),
    created_turn: state.clock.turn,
    created_call: state.clock.tool_calls,
    created_at: new Date().toISOString(),
    applied: 0,
    baseline: pattern?.count || 0,
    recurrences: 0,
    needs_revision: false,
    history: [],
  };
  state.rules.push(rule);
  if (pattern) {
    pattern.status = 'ruled';
    pattern.rule_id = rule.id;
  }
  const retired = status === 'active' ? retireOverflow(state, settings) : null;
  return { ...result, rule, retired };
}

export function reviseRule(state, id, text) {
  const rule = findRule(state, id);
  if (!rule || !['active', 'proposed'].includes(rule.status)) return { ok: false, errors: [`No active rule ${id}.`], warnings: [] };
  const pattern = rule.pattern_id ? findPattern(state, rule.pattern_id) : null;
  const result = validateRule(text, { existing: state.rules, pattern, ignoreId: rule.id });
  if (!result.ok) return result;
  rule.history.push({ text: rule.text, recurrences: rule.recurrences, at: new Date().toISOString() });
  rule.text = result.parsed.text;
  rule.triggers = ruleTriggers(result.parsed, pattern);
  rule.recurrences = 0;
  rule.needs_revision = false;
  rule.created_turn = state.clock.turn;
  rule.created_call = state.clock.tool_calls;
  return { ...result, rule };
}

export function setRuleStatus(state, id, status) {
  const rule = findRule(state, id);
  if (!rule) return null;
  rule.status = status;
  if (status === 'removed' || status === 'rejected') {
    const p = rule.pattern_id ? findPattern(state, rule.pattern_id) : null;
    if (p && p.rule_id === rule.id) {
      p.status = 'tracking';
      p.rule_id = null;
      p.count = 0;
    }
  }
  return rule;
}

export function dismissPattern(state, id) {
  const p = findPattern(state, id);
  if (!p) return null;
  p.status = 'dismissed';
  return p;
}

// ---------------------------------------------------------------- reading the agent's reply

const LINE_CLEAN = /^[\s>*+-]+|\*\*/g;
const ADD_RE = /(?:i noticed .*?\.\s*)?(adding|proposing) rule\s*\[\s*#?(p\d+)\s*\]\s*:\s*(.+)$/i;
const ADD_LOOSE_RE = /(?:i noticed .*?\.\s*)?(adding|proposing) rule\s*:\s*(["“].+)$/i;
const REVISE_RE = /revising rule\s*\[\s*#?(r\d+)\s*\]\s*:\s*(.+)$/i;
const DISMISS_RE = /reflector:\s*dismiss\s+#?(p\d+)/i;

export function parseAgentReply(message) {
  const adds = [];
  const revisions = [];
  const dismissals = [];
  for (const raw of String(message ?? '').split(/\r?\n/)) {
    const line = raw.replace(LINE_CLEAN, ' ').replace(/\s+/g, ' ').trim();
    if (!line) continue;
    let m;
    if ((m = line.match(REVISE_RE))) revisions.push({ id: m[1].toLowerCase(), text: stripQuotes(m[2]) });
    else if ((m = line.match(ADD_RE))) adds.push({ pattern: m[2].toLowerCase(), text: stripQuotes(m[3]) });
    else if ((m = line.match(ADD_LOOSE_RE))) adds.push({ pattern: null, text: stripQuotes(m[2]) });
    for (const d of line.matchAll(new RegExp(DISMISS_RE, 'gi'))) dismissals.push(d[1].toLowerCase());
  }
  return { adds, revisions, dismissals };
}

export function pendingPatterns(state) {
  return state.patterns.filter((p) => p.status === 'pending');
}

export function parsedOrNull(text) {
  return parseRule(text);
}
