// Core logic: cluster mistakes into patterns, trigger rule requests at the threshold, store and
// validate rules, measure whether rules work, and build the text injected into the agent's context.

import { nextId, thresholdFor } from './state.mjs';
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
    error: det.error || '',
    call_summary: det.call_summary || '',
    command: det.command || '',
    input_hash: det.input_hash || '',
    tool_use_id: det.tool_use_id || '',
    context: det.context || '',
  };
  const previous = pattern.mistake_ids.length ? state.mistakes.find((m) => m.id === pattern.mistake_ids.at(-1)) : null;
  const identical = Boolean(det.input_hash && previous && previous.input_hash === det.input_hash);
  state.mistakes.push(mistake);
  if (det.source === 'tool') {
    pattern.open = { call: state.clock.tool_calls, turn, id: det.tool_use_id || '', tool: det.tool, head: det.command_head || '', files: det.files || [], summary: det.call_summary || '', command: det.command || '' };
  }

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

  // A mistake that an unlinked rule (one the user added) already covers is a violation of that rule.
  if (pattern.status !== 'ruled' && !pattern.rule_id) {
    const covering = activeRules(state).find((r) => !r.pattern_id && ruleCoversMistake(r, det));
    if (covering) {
      covering.pattern_id = pattern.id;
      pattern.rule_id = covering.id;
      pattern.status = 'ruled';
    }
  }

  const threshold = thresholdFor(settings, pattern.type);
  let event = 'counted';
  const rule = pattern.rule_id ? findRule(state, pattern.rule_id) : null;
  if (pattern.status === 'ruled' && rule && ['active', 'proposed'].includes(rule.status)) {
    rule.recurrences += 1;
    rule.last_recurrence_turn = turn;
    event = 'recurrence';
    if (rule.status === 'active' && rule.recurrences >= 2 && !rule.needs_revision) {
      rule.needs_revision = true;
      rule.revision_requested_turn = turn;
      rule.revision_first_turn = turn;
      event = 'revise';
    }
  } else if (pattern.status === 'ruled') {
    // The rule was removed or rejected: start counting afresh.
    pattern.status = 'tracking';
    pattern.rule_id = null;
    pattern.count = 1;
  }
  if (pattern.status === 'tracking' && pattern.count >= threshold && settings.mode !== 'off') {
    pattern.status = 'pending';
    event = 'threshold';
  }
  if (pattern.status === 'pending' && event !== 'threshold') event = 'threshold'; // another hit while still waiting
  if (pattern.status === 'pending') {
    pattern.requested_turn = turn;
    pattern.requests += 1;
    pattern.stop_nudged = false;
  }
  // One occurrence before the threshold: warn early so the next attempt can avoid it.
  let warn = false;
  if (event === 'counted' && pattern.status === 'tracking' && settings.mode !== 'off' && pattern.count === threshold - 1 && !pattern.warned) {
    pattern.warned = true;
    warn = true;
  }
  if (det.source === 'tool') {
    if (['edit_mismatch', 'stale_file', 'read_before_edit', 'ambiguous_edit'].includes(det.subtype) && det.files?.length) {
      state.edit_failures = state.edit_failures || {};
      for (const f of det.files) {
        const key = normalizeFileKey(f);
        if (!key) continue;
        const prevEdit = state.edit_failures[key];
        state.edit_failures[key] = {
          call: state.clock.tool_calls,
          turn,
          count: (prevEdit?.count || 0) + 1,
          subtype: det.subtype,
          error: det.error || '',
        };
      }
    }
  }
  if (det.source === 'tool' && det.input_hash) {
    const prev = state.failed_calls[det.input_hash];
    state.failed_calls[det.input_hash] = {
      count: (prev?.count || 0) + 1,
      call: state.clock.tool_calls,
      turn,
      type: det.type,
      pattern_id: pattern.id,
      error: det.error || '',
      summary: det.call_summary || '',
    };
  }
  return { mistake, pattern, event, warn, identical };
}

function normalizeFileKey(f) {
  return String(f || '').trim().replace(/\\/g, '/').replace(/^\.\//, '');
}

export function noteFileRead(state, files = []) {
  if (!files?.length) return;
  state.files_read = state.files_read || {};
  for (const f of files) {
    const key = normalizeFileKey(f);
    if (key) state.files_read[key] = state.clock.tool_calls;
  }
}

// Guard against blindly re-editing a file that already failed an edit without reading it fresh first.
export function staleEditGuard(state, toolName, toolInput, settings) {
  if (settings.preflight === 'off' || settings.stale_edit_guard === false) return null;
  if (!/^(edit|multiedit|str_replace|notebookedit|apply_patch)$/i.test(String(toolName || ''))) return null;
  const target = callTargets(toolName, toolInput);
  if (!target.files.length) return null;
  for (const rawFile of target.files) {
    const key = normalizeFileKey(rawFile);
    const ef = state.edit_failures?.[key];
    if (!ef) continue;
    const lastRead = state.files_read?.[key] || 0;
    if (lastRead > ef.call) continue;
    const shortName = key.split('/').slice(-2).join('/');
    const text = [
      `[Reflector] Stale-edit guard: ${toolName} on \`${shortName}\` failed earlier (${ef.subtype}, turn ${ef.turn}) and the file has not been Read since.`,
      `  Read \`${shortName}\` first and copy the exact lines from the fresh file contents before retrying ${toolName}.`,
    ].join('\n');
    const block = settings.preflight === 'block' && !ef.blocked;
    if (block) ef.blocked = true;
    return { text, block, file: shortName, count: ef.count };
  }
  return null;
}

// Codex has no Read tool and agents often read through the shell, so `cat`, `sed -n`, `rg` and
// similar count as reading a file whose edit failed.
const SHELL_READ = /^(cat|head|tail|sed|nl|less|more|bat|rg|grep|awk|git\s+(diff|show))\b/;

export function noteShellRead(state, command) {
  const failed = Object.keys(state.edit_failures || {});
  if (!failed.length || !command) return;
  for (const segment of String(command).split(/&&|\|\||[;|\n]/)) {
    const part = segment.replace(/\s*2>\s*(&1|\/dev\/null)/g, '').trim();
    if (!SHELL_READ.test(part) || part.includes('>') || /^sed\b.*\s(-[a-z]*i|--in-place)/.test(part)) continue;
    const words = part.split(/\s+/).map((w) => normalizeFileKey(w.replace(/^["']|["']$/g, '')));
    for (const key of failed) {
      if (words.some((w) => w && (w === key || w.endsWith(`/${key}`) || key.endsWith(`/${w}`)))) noteFileRead(state, [key]);
    }
  }
}

// Consecutive failed calls around the one that just failed. Claude Code reports no success events,
// so the run is read from the call log: any call without a failure breaks it.
function failureRun(state, callId) {
  const calls = state.recent_calls;
  let at = callId ? calls.findIndex((c) => c.id === callId) : -1;
  if (at < 0) at = calls.findLastIndex((c) => c.failed);
  if (at < 0 || !calls[at].failed) return [];
  const inRun = (c) => Boolean(c?.failed) && c.turn === calls[at].turn;
  let from = at;
  let to = at;
  while (inRun(calls[from - 1])) from--;
  while (inRun(calls[to + 1])) to++;
  return calls.slice(from, to + 1);
}

// Circuit breaker when an agent hits N consecutive tool failures in a row (thrashing/guessing).
export function checkThrash(state, settings, callId) {
  const limit = Number.isInteger(settings.thrash_threshold) ? settings.thrash_threshold : 3;
  if (limit < 2) return null;
  const run = failureRun(state, callId);
  const streak = run.length;
  if (streak < limit) return null;
  if (state.clock.tool_calls - (state.last_thrash_call ?? -99) < limit) return null;
  state.last_thrash_call = state.clock.tool_calls;
  state.thrash_alerts = (state.thrash_alerts || 0) + 1;
  const recent = run.slice(-limit).map((c) => truncate(c.summary, 70));
  return [
    `[Reflector] Thrash breaker: ${streak} consecutive tool failures (${recent.join(' -> ')}).`,
    `  Pause and change strategy before the next call: inspect the full error message, verify file paths/working directory/environment fresh, or ask the user if constraints are unclear.`,
  ].join('\n');
}

function ruleCoversMistake(rule, det) {
  const t = rule.triggers || {};
  if (det.source === 'tool') {
    const head = det.command_head || '';
    const headHit = head && (t.command_heads || []).some((h) => h.split(' ')[0] === head.split(' ')[0]);
    const toolHit = (t.tools || []).includes(String(det.tool || '').toLowerCase());
    const fileHit = (det.files || []).some((f) => (t.paths || []).some((p) => f.includes(p)) || (t.extensions || []).includes(extOf(f)));
    if (!headHit && !toolHit && !fileHit) return false;
    // Same target is not enough on its own: the mistake must also be about what the rule says.
    return overlap(tokenize(rule.text, 40), det.keywords || []).shared >= 1 || headHit;
  }
  const o = overlap(t.keywords || [], det.keywords || []);
  return o.shared >= 2 || (o.shared >= 1 && o.coef >= 0.5);
}

// PreToolUse check: has this exact call already failed, with nothing changed since?
export function preflightCheck(state, inputHash, settings) {
  if (settings.preflight === 'off' || !inputHash) return null;
  const f = state.failed_calls?.[inputHash];
  if (!f) return null;
  const pattern = state.patterns.find((p) => p.id === f.pattern_id);
  if (pattern?.status === 'dismissed') return null;
  const nothingChanged = (state.last_write_call || 0) <= f.call;
  // Rerunning tests or builds after editing code is normal; only flag it when no file was written.
  if (f.type === 'code' && !nothingChanged) return null;
  const fix = pattern?.fixes?.at(-1);
  const lines = [
    `[Reflector] This exact call already failed ${f.count === 1 ? 'once' : `${f.count} times`} (last at turn ${f.turn}): ${truncate(f.error || f.summary, 160)}`,
  ];
  if (nothingChanged) lines.push(`  No files were changed since then, so it will most likely fail the same way.`);
  if (fix) lines.push(`  What worked before: ${truncate(fix.worked, 140)}`);
  lines.push('  Change the call or fix the cause first.');
  const immediate = state.recent_calls.length >= 2 && state.recent_calls.at(-2).call === f.call;
  const block = settings.preflight === 'block' && f.count >= 2 && nothingChanged && immediate;
  return { text: lines.join('\n'), block };
}

export function buildWarning(state, pattern, { identical = false } = {}) {
  const last = state.mistakes.find((m) => m.id === pattern.mistake_ids.at(-1));
  const lines = [];
  if (identical) {
    lines.push(`[Reflector] You re-ran the exact call that just failed (${truncate(last?.call_summary || last?.description || '', 120)}). Change the input or fix the cause before trying again.`);
  }
  if (pattern.status === 'tracking' && pattern.warned && pattern.count >= 2) {
    lines.push(`[Reflector] Same mistake ${pattern.count} times (pattern ${pattern.id}, ${pattern.type}/${pattern.subtype}): ${truncate(last?.description || '', 160)}`);
    const fix = pattern.fixes?.at(-1);
    if (fix) lines.push(`  Last time this worked: ${truncate(fix.worked, 140)}${fix.between.length ? ` (after: ${fix.between.join('; ')})` : ''}`);
    lines.push('  Stop and find the cause before the next attempt. One more and Reflector will ask for a rule.');
  }
  return lines.join('\n');
}

// ---------------------------------------------------------------- learning what fixed a failure

function sameTarget(open, call) {
  if (!open || open.tool.toLowerCase() !== call.tool.toLowerCase()) return false;
  if (open.head) return call.head.split(' ')[0] === open.head.split(' ')[0];
  if (open.files?.length) return call.files.some((f) => open.files.includes(f));
  return true;
}

// PreToolUse: remember the call and, if it retries an open failure, track it as a candidate fix.
export function noteCall(state, call) {
  state.recent_calls.push({ id: call.id || '', call: state.clock.tool_calls, turn: state.clock.turn, tool: call.tool, head: call.head, files: call.files, summary: call.summary, command: call.command || '' });
  for (const p of state.patterns) {
    if (!p.open || p.status === 'dismissed' || !sameTarget(p.open, call)) continue;
    state.attempts = state.attempts.filter((a) => a.pattern_id !== p.id);
    state.attempts.push({ pattern_id: p.id, id: call.id || '', call: state.clock.tool_calls, summary: call.summary, command: call.command || '' });
  }
  confirmAttempts(state, { olderThan: 4 });
}

// A failure arrived for this call, so it was not a fix.
// A call Reflector denied never runs, so it must not count as a success or become a learned fix.
export function dropCall(state) {
  const dropped = state.recent_calls.pop();
  if (dropped) state.attempts = state.attempts.filter((a) => a.call !== dropped.call);
}

export function markCallFailed(state, toolUseId, toolName) {
  const logged = toolUseId
    ? state.recent_calls.find((c) => c.id === toolUseId)
    : state.recent_calls.findLast((c) => c.tool === toolName && !c.failed);
  if (logged) logged.failed = true;
  const before = state.attempts.length;
  if (toolUseId) state.attempts = state.attempts.filter((a) => a.id !== toolUseId);
  else if (toolName) {
    const last = [...state.attempts].reverse().find((a) => a.summary.toLowerCase().startsWith(String(toolName).toLowerCase()));
    if (last) state.attempts = state.attempts.filter((a) => a !== last);
  }
  return before !== state.attempts.length;
}

// Confirm attempts that did not fail: all of them at a turn boundary, or those olderThan N calls,
// or the one with a given id (Codex reports successes too).
export function confirmAttempts(state, { olderThan = null, id = null } = {}) {
  const keep = [];
  const confirmed = [];
  for (const a of state.attempts) {
    const ok = id ? a.id === id : olderThan == null ? true : state.clock.tool_calls - a.call >= olderThan;
    if (!ok) {
      keep.push(a);
      continue;
    }
    const p = state.patterns.find((x) => x.id === a.pattern_id);
    if (!p || !p.open) continue;
    const between = state.recent_calls
      .filter((c) => c.call > p.open.call && c.call < a.call)
      .slice(-3)
      .map((c) => c.summary);
    p.fixes = [...(p.fixes || []), { failed: p.open.summary, worked: a.summary, failed_command: p.open.command, worked_command: a.command, between, turn: state.clock.turn }].slice(-3);
    p.open = null;
    confirmed.push(p.id);
  }
  state.attempts = keep;
  return confirmed;
}

function quoteCode(s, max = 70) {
  return `\`${truncate(String(s).replace(/`/g, "'"), max)}\``;
}

function extractEnvPrefixFix(failedCmd, workedCmd) {
  const m = String(workedCmd || '').trim().match(/^((?:[A-Z_][A-Z0-9_]*=[^\s]+\s+)+)(.+)$/);
  if (!m) return null;
  const vars = m[1].trim();
  if (/^[A-Z_][A-Z0-9_]*=/.test(String(failedCmd || '').trim())) return null;
  return { vars, rest: m[2].trim() };
}

// A rule the evidence supports, offered to the agent as a starting point.
export function draftRule(state, pattern) {
  const fix = pattern.fixes?.at(-1);
  if (!fix || pattern.source !== 'tool') return null;
  const last = state.mistakes.find((m) => m.id === pattern.mistake_ids.at(-1));
  const err = truncate((last?.error || '').replace(/["`]/g, "'"), 90);
  const because = err ? `because it failed with "${err}"` : 'because it failed repeatedly otherwise';
  let draft = null;
  const readBetween = fix.between.find((b) => /^(read|view|cat)\b/i.test(b) || /^bash: (cat|sed -n|head|tail)\b/i.test(b));
  const discoverBetween = fix.between.find((b) => /^(glob|grep|ls)\b/i.test(b) || /^bash: (ls|find|fd|rg)\b/i.test(b));
  const portCleanupBetween = fix.between.find((b) => /\b(lsof|kill|pkill|fuser)\b/i.test(b));

  if (readBetween && /edit|patch|write|str_replace/i.test(pattern.tool)) {
    draft = `When changing a file with the ${pattern.tool} tool, always read the current file contents right before the edit and copy the text to replace from that output ${because}.`;
  } else if (discoverBetween && pattern.subtype === 'wrong_path') {
    draft = `When opening files with ${pattern.tool}, always verify the exact path using Glob or Grep first ${because}.`;
  } else if (portCleanupBetween && pattern.subtype === 'port_in_use') {
    const head = pattern.command_head || 'the dev server';
    draft = `When starting ${quoteCode(head, 30)}, always check and stop any process already bound to the port first ${because}.`;
  } else if (fix.worked_command && fix.failed_command && fix.worked_command !== fix.failed_command) {
    const head = pattern.command_head || fix.failed_command.split(/\s+/)[0];
    const envFix = extractEnvPrefixFix(fix.failed_command, fix.worked_command);
    if (envFix) {
      draft = `When running ${quoteCode(head, 30)}, always set ${quoteCode(envFix.vars, 40)} (${quoteCode(fix.worked_command, 60)}) ${because}.`;
    } else {
      draft = `When running ${quoteCode(head, 30)}, always use ${quoteCode(fix.worked_command)} instead of ${quoteCode(fix.failed_command)} ${because}.`;
    }
  }
  if (!draft) return null;
  return validateRule(draft, { existing: state.rules, pattern }).ok ? draft : null;
}

function describeType(p) {
  return `${p.type}/${p.subtype}`;
}

// Occurrences with identical descriptions are folded together; the inputs that differ are shown.
function occurrences(state, pattern, max = 5) {
  const ms = pattern.mistake_ids
    .slice(-12)
    .map((id) => state.mistakes.find((m) => m.id === id))
    .filter(Boolean);
  const groups = [];
  for (const m of ms) {
    const g = groups.find((x) => x.description === m.description);
    if (g) {
      g.turns.push(m.turn);
      if (m.call_summary && !g.calls.includes(m.call_summary)) g.calls.push(m.call_summary);
    } else {
      groups.push({ description: m.description, turns: [m.turn], calls: m.call_summary ? [m.call_summary] : [], context: m.context });
    }
  }
  const lines = [];
  for (const g of groups.slice(-max)) {
    const times = g.turns.length > 1 ? ` (x${g.turns.length})` : '';
    lines.push(`  - turn ${[...new Set(g.turns)].join(', ')}${times}: ${truncate(g.description, 200)}`);
    if (g.calls.length) lines.push(`      call${g.calls.length > 1 ? 's' : ''}: ${g.calls.slice(-3).map((c) => truncate(c, 110)).join(' | ')}`);
    if (g.context) lines.push(`      after your reply: "${truncate(g.context, 140)}"`);
  }
  return lines.join('\n');
}

export function buildRuleRequest(state, pattern, settings) {
  const verb = settings.mode === 'confirm' ? 'Proposing rule' : 'Adding rule';
  const existing = activeRules(state);
  const lines = [
    `[Reflector] Repeated mistake: pattern ${pattern.id} (${describeType(pattern)}) happened ${pattern.count} times this session.`,
    occurrences(state, pattern),
  ];
  for (const f of (pattern.fixes || []).slice(-2)) {
    lines.push(`What worked after an earlier failure: ${truncate(f.worked, 140)}${f.between.length ? `, after: ${f.between.map((b) => truncate(b, 60)).join('; ')}` : ''}`);
  }
  lines.push(
    'Work out the root cause, then write ONE rule that would have prevented every occurrence:',
    '  When <specific situation>, always|never <concrete action> because <brief reason>.',
    'Name the tool, command, file type or topic. Max 2 sentences. Add to existing guidance; never weaken safety rules.',
  );
  const draft = draftRule(state, pattern);
  if (draft) lines.push(`A draft from the evidence (improve it if the root cause is different): ${draft}`);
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

// Score and return matching rules for an upcoming tool call, ranked by specificity
// (exact path > exact command+subcommand > command exe > file extension > tool name).
export function rulesForToolCall(state, toolName, toolInput, { max = 2, ignoreCooldown = false } = {}) {
  const target = callTargets(toolName, toolInput);
  const tool = target.tool.toLowerCase();
  const head = target.head;
  const turn = state.clock.turn;
  const matches = [];
  for (const r of activeRules(state)) {
    const t = r.triggers || {};
    let score = 0;
    const reasons = [];
    if (head) {
      let bestCmdScore = 0;
      for (const h of t.command_heads || []) {
        const [a, b] = h.split(' ');
        const [x, y] = head.split(' ');
        if (a === x && (!b || b === y)) bestCmdScore = Math.max(bestCmdScore, b ? 4 : 3);
      }
      if (bestCmdScore) {
        score += bestCmdScore;
        reasons.push(`command:${head}`);
      }
    }
    if ((t.tools || []).includes(tool)) {
      score += 1;
      reasons.push(`tool:${tool}`);
    }
    if (target.writes && target.files.some((f) => (t.extensions || []).includes(extOf(f)))) {
      score += 2;
      reasons.push('extension');
    }
    const matchedPath = (t.paths || []).find((p) => target.files.some((f) => f.includes(p)) || (target.command && target.command.includes(p)));
    if (matchedPath) {
      score += 4;
      reasons.push(`path:${matchedPath}`);
    }
    if (!score) continue;
    const recently = !ignoreCooldown && r.last_reminded_turn === turn && state.clock.tool_calls - (r.last_reminded_call ?? -99) < 15;
    if (recently) continue;
    const priority = score + (r.source === 'user' || r.source === 'memory' ? 0.5 : 0) + (ruleVerdict(state, r) === 'worked' ? 0.25 : 0);
    matches.push({ rule: r, score: priority, reasons });
  }
  return matches
    .sort((a, b) => b.score - a.score)
    .slice(0, max);
}

// Backwards-compatible single-rule helper returning the highest-specificity matching rule.
export function ruleForToolCall(state, toolName, toolInput) {
  return rulesForToolCall(state, toolName, toolInput, { max: 1 })[0]?.rule || null;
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
  if (rule.memory_id) {
    rule.revised_text_pending = true;
    rule.memory_recurrences_synced = 0;
    rule.memory_struck = false;
  }
  rule.text = result.parsed.text;
  rule.triggers = ruleTriggers(result.parsed, pattern);
  rule.recurrences = 0;
  rule.needs_revision = false;
  rule.created_turn = state.clock.turn;
  rule.created_call = state.clock.tool_calls;
  return { ...result, rule };
}

// How well a rule did: 'worked', 'unproven', 'partly' or 'failing'.
export function ruleVerdict(state, r) {
  const after = (r.history || []).reduce((n, h) => n + (h.recurrences || 0), 0) + (r.recurrences || 0);
  const exposure = Math.max(0, state.clock.tool_calls - (r.created_call ?? 0)) + (r.applied || 0);
  if (r.needs_revision) return 'failing';
  if (after > 0) return 'partly';
  return exposure >= 5 || (r.applied || 0) >= 1 ? 'worked' : 'unproven';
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
