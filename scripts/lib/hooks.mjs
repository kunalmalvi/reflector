// Hook handlers for Claude Code and Codex. Each handler takes the parsed stdin payload and returns
// the JSON object to print (or null for no output). Handlers never throw to the caller: a broken
// Reflector must never block the agent.

import fs from 'node:fs';
import {
  deleteState,
  effectiveSettings,
  loadConfig,
  loadState,
  nextId,
  pruneSessions,
  sessionExists,
  touchLatest,
  updateState,
} from './state.mjs';
import { callTargets, detectAcknowledgement, detectCorrection, detectToolFailure, hashInput, summarizeCall } from './detect.mjs';
import {
  activeRules,
  addRule,
  buildRevisionRequest,
  buildRuleRequest,
  buildWarning,
  checkThrash,
  confirmAttempts,
  dismissPattern,
  dropCall,
  findPattern,
  findRule,
  markCallFailed,
  markInjected,
  noteCall,
  noteFileRead,
  noteShellRead,
  noteApplied,
  parseAgentReply,
  pendingPatterns,
  preflightCheck,
  recordMistake,
  reviseRule,
  rulesForToolCall,
  rulesBlock,
  rulesHash,
  rulesRelevantToPrompt,
  ruleVerdict,
  staleEditGuard,
} from './engine.mjs';
import { runCli } from './cli.mjs';
import { loadIntoSession, syncSession } from './memory.mjs';
import { oneLine, redact, splitArgs, truncate } from './util.mjs';

const FULL_REFRESH_TURNS = 20;
// Claude Code caps injected context at 10,000 characters; stay well under it.
const MAX_CONTEXT = 9000;
const MAX_ACTIVITY = 50;

function meta(input, platform) {
  return { cwd: input.cwd, platform };
}

export function capText(text) {
  if (text.length <= MAX_CONTEXT) return text;
  return `${text.slice(0, MAX_CONTEXT - 80)}\n[Reflector] (truncated; run /reflector status for the rest)`;
}

function context(eventName, text, extra = {}) {
  if (!text) return Object.keys(extra).length ? extra : null;
  return { ...extra, hookSpecificOutput: { hookEventName: eventName, additionalContext: capText(text) } };
}

// Hooks fired inside a subagent carry agent_id. Its "prompts" come from the parent agent,
// not the user, so they are never treated as corrections.
function isSubagent(input) {
  return Boolean(input.agent_id);
}

// ---------------------------------------------------------------- SessionStart

function sessionStart(input, platform) {
  const cfg = loadConfig();
  const source = input.source || 'startup';
  if (source === 'startup') {
    try {
      pruneSessions(cfg.ttl_hours);
    } catch {
      /* best effort */
    }
  }
  if (source === 'clear' && sessionExists(input.session_id)) deleteState(input.session_id);
  touchLatest(input.session_id, input.cwd, platform);
  const useMemory = cfg.memory === 'project';
  if (!sessionExists(input.session_id) && !useMemory) return null;

  // Resumed or compacted: the earlier injections may be gone from context, so restore them.
  // With project memory on, rules that worked in earlier sessions are loaded first.
  return updateState(input.session_id, meta(input, platform), (state) => {
    const settings = effectiveSettings(state, cfg);
    const parts = [];
    const extra = {};
    let loaded = [];
    if (useMemory) {
      try {
        loaded = loadIntoSession(state, input.cwd, cfg, () => nextId(state, 'r')).added;
      } catch {
        /* memory is best effort */
      }
    }
    const heading = source === 'compact' ? 'Active rules (restored after compaction)' : loaded.length && loaded.length === activeRules(state).length ? 'Rules remembered for this project from earlier sessions' : 'Active rules for this session';
    const block = rulesBlock(state, heading);
    if (block) parts.push(block);
    for (const p of pendingPatterns(state)) parts.push(buildRuleRequest(state, p, settings));
    markInjected(state);
    if (loaded.length) extra.systemMessage = `Reflector: loaded ${loaded.length} rule${loaded.length === 1 ? '' : 's'} remembered for this project (/reflector memory)`;
    return context('SessionStart', parts.join('\n\n'), extra);
  });
}

// ---------------------------------------------------------------- UserPromptSubmit

const CODEX_COMMAND = /^\s*[\/$]reflector(?:-ai-agent)?(?::reflector)?(?:\s+([\s\S]*))?$/i;

function userPrompt(input, platform) {
  const prompt = String(input.prompt ?? '');
  if (isSubagent(input)) return null;

  // Codex has no plugin slash commands, so "/reflector ..." or "$reflector ..." is handled here.
  if (platform === 'codex') {
    const m = prompt.match(CODEX_COMMAND);
    if (m) {
      const res = runCli([...splitArgs(m[1] || 'status'), '--session', String(input.session_id)], { cwd: input.cwd, platform });
      touchLatest(input.session_id, input.cwd, platform);
      return context(
        'UserPromptSubmit',
        `[Reflector] The user ran a Reflector command and it has already been executed. Show this output to the user exactly, in a code block, with no other commentary:\n\n${res.out}`,
      );
    }
  }

  const result = updateState(input.session_id, meta(input, platform), (state) => {
    const settings = effectiveSettings(state);
    confirmAttempts(state); // a new prompt means the previous turn's retries did not fail
    const replyBefore = state.last_reply?.turn === state.clock.turn ? state.last_reply.excerpt : '';
    state.clock.turn += 1;
    const turn = state.clock.turn;
    const parts = [];

    const det = detectCorrection(prompt);
    state.last_prompt = { turn, text: truncate(prompt, 600), detected: Boolean(det) };
    if (det) {
      det.context = replyBefore;
      const { pattern, event, warn } = recordMistake(state, det, settings);
      if (warn) parts.push(buildWarning(state, pattern));
      if (event === 'threshold') parts.push(buildRuleRequest(state, pattern, settings));
      else if (event === 'revise') parts.push(buildRevisionRequest(state, findRule(state, pattern.rule_id), pattern));
      else if (event === 'recurrence') {
        const rule = findRule(state, pattern.rule_id);
        parts.push(`[Reflector] The user's correction repeats pattern ${pattern.id}, which rule ${rule.id} should prevent. Re-read it and apply it now:\n  "${rule.text}"`);
        noteApplied(state, rule);
      }
    }

    // Re-ask for rules that were requested earlier but never written (at most twice).
    for (const p of pendingPatterns(state)) {
      if (p.requested_turn < turn && p.requests < 2 && settings.mode !== 'off') {
        p.requests += 1;
        p.requested_turn = turn;
        p.stop_nudged = false;
        parts.push(buildRuleRequest(state, p, settings));
      }
    }
    for (const r of activeRules(state)) {
      if (r.needs_revision && r.revision_requested_turn < turn && (r.revision_requests || 0) < 2) {
        r.revision_requests = (r.revision_requests || 0) + 1;
        r.revision_requested_turn = turn;
        parts.push(buildRevisionRequest(state, r, findPattern(state, r.pattern_id)));
      }
    }

    const changed = rulesHash(state) !== state.injected.rules_hash;
    const stale = activeRules(state).length && turn - state.injected.turn >= FULL_REFRESH_TURNS;
    if (changed || stale) {
      const block = rulesBlock(state, changed ? 'Rules updated' : 'Reminder of active rules');
      if (block) parts.push(block);
      markInjected(state);
    } else {
      const relevant = rulesRelevantToPrompt(state, prompt);
      if (relevant.length) {
        parts.push(`[Reflector] Rules relevant to this request:\n${relevant.map((r) => `  ${r.id}. ${r.text}`).join('\n')}`);
        for (const r of relevant) noteApplied(state, r);
      }
    }
    return parts.join('\n\n');
  });
  touchLatest(input.session_id, input.cwd, platform);
  return context('UserPromptSubmit', result);
}

// ---------------------------------------------------------------- PreToolUse

function preTool(input, platform) {
  if (!sessionExists(input.session_id)) return null;
  const text = updateState(input.session_id, meta(input, platform), (state) => {
    state.clock.tool_calls += 1;
    const target = callTargets(input.tool_name, input.tool_input);
    noteCall(state, { id: input.tool_use_id || '', tool: target.tool, head: target.head, files: target.files, command: target.command ? truncate(oneLine(redact(target.command)), 200) : '', summary: summarizeCall(input.tool_name, input.tool_input) });
    if (target.reads) noteFileRead(state, target.files);
    else noteShellRead(state, target.command);
    const settings = effectiveSettings(state);
    const parts = [];
    const preflight = preflightCheck(state, hashInput(input.tool_name, input.tool_input), settings);
    let blocked = false;
    if (preflight) {
      parts.push(preflight.text);
      state.preflight_warned = input.tool_use_id || `call-${state.clock.tool_calls}`;
      blocked = Boolean(preflight.block);
    } else {
      const guard = staleEditGuard(state, input.tool_name, input.tool_input, settings);
      if (guard) {
        parts.push(guard.text);
        state.preflight_warned = input.tool_use_id || `call-${state.clock.tool_calls}`;
        blocked = Boolean(guard.block);
      }
    }
    if (blocked) dropCall(state);
    else if (target.changes) state.last_write_call = state.clock.tool_calls;
    if (settings.reminders) {
      const matched = rulesForToolCall(state, input.tool_name, input.tool_input, { max: 2 });
      for (const { rule } of matched) {
        noteApplied(state, rule, true);
        parts.push(`[Reflector] Rule ${rule.id} applies to this ${input.tool_name} call: "${rule.text}"`);
      }
    }
    return { text: parts.join('\n\n'), block: blocked };
  });
  if (text.block) {
    return {
      hookSpecificOutput: {
        hookEventName: 'PreToolUse',
        permissionDecision: 'deny',
        permissionDecisionReason: capText(`${text.text}\n(Blocked by Reflector preflight=block. Change the call; the user can turn this off with /reflector config.)`),
      },
    };
  }
  return context('PreToolUse', text.text);
}

// ---------------------------------------------------------------- PostToolUse / PostToolUseFailure

function postTool(input, platform) {
  const det = detectToolFailure(input);
  if (!det) {
    // Codex also reports successes: confirm a retry as the fix right away.
    const id = input.tool_use_id;
    if (id && sessionExists(input.session_id) && loadState(input.session_id).attempts.some((a) => a.id === id)) {
      updateState(input.session_id, meta(input, platform), (state) => confirmAttempts(state, { id }));
    }
    return null;
  }
  const eventName = input.hook_event_name || 'PostToolUse';
  const text = updateState(input.session_id, meta(input, platform), (state) => {
    const id = input.tool_use_id;
    if (id) {
      if (state.seen_tool_use_ids.includes(id)) return '';
      state.seen_tool_use_ids.push(id);
    }
    markCallFailed(state, id, input.tool_name);
    const settings = effectiveSettings(state);
    const result = recordMistake(state, det, settings);
    const { pattern, event, warn } = result;
    // Preflight already told the agent before the call ran; don't repeat it after.
    const identical = result.identical && !(id && state.preflight_warned === id);
    const parts = [];
    if (event === 'counted' && (warn || identical)) parts.push(buildWarning(state, pattern, { identical }));
    else if (event === 'threshold') {
      const note = identical ? `${buildWarning(state, { ...pattern, warned: false }, { identical: true })}\n\n` : '';
      parts.push(note + buildRuleRequest(state, pattern, settings));
    } else if (event === 'revise') {
      parts.push(buildRevisionRequest(state, findRule(state, pattern.rule_id), pattern));
    } else if (event === 'recurrence') {
      const rule = findRule(state, pattern.rule_id);
      noteApplied(state, rule, true);
      parts.push(`[Reflector] This failure repeats pattern ${pattern.id}, which rule ${rule.id} is meant to prevent:\n  "${rule.text}"\nApply the rule before retrying.`);
    }
    // Only fire thrash breaker when not already issuing a full rule/revision request on this exact call.
    if (event !== 'threshold' && event !== 'revise') {
      const thrash = checkThrash(state, settings, id);
      if (thrash) parts.push(thrash);
    }
    return parts.filter(Boolean).join('\n\n');
  });
  return context(eventName, text);
}

// ---------------------------------------------------------------- Stop

function lastAssistantFromTranscript(file) {
  try {
    const st = fs.statSync(file);
    const size = Math.min(st.size, 512 * 1024);
    const fd = fs.openSync(file, 'r');
    const buf = Buffer.alloc(size);
    fs.readSync(fd, buf, 0, size, st.size - size);
    fs.closeSync(fd);
    const lines = buf.toString('utf8').split('\n').filter(Boolean).reverse();
    const texts = [];
    for (const line of lines) {
      let entry;
      try {
        entry = JSON.parse(line);
      } catch {
        continue;
      }
      const msg = entry.message || entry;
      const role = msg.role || entry.type;
      const content = Array.isArray(msg.content) ? msg.content : [{ type: 'text', text: msg.content }];
      if (role === 'assistant') {
        texts.unshift(content.filter((c) => c?.type === 'text' && c.text).map((c) => c.text).join('\n'));
      } else if (role === 'user' && !content.some((c) => c?.type === 'tool_result')) {
        break;
      }
    }
    return texts.join('\n');
  } catch {
    return '';
  }
}

function stop(input, platform) {
  if (isSubagent(input)) return subagentStop(input, platform);
  if (!sessionExists(input.session_id)) return null;
  const message = input.last_assistant_message ?? (input.transcript_path ? lastAssistantFromTranscript(input.transcript_path) : '');
  return updateState(input.session_id, meta(input, platform), (state) => {
    const settings = effectiveSettings(state);
    const turn = state.clock.turn;
    confirmAttempts(state);
    const { adds, revisions, dismissals } = parseAgentReply(message);
    // Remember what the agent said, so a correction in the next prompt shows what it reacted to.
    const plain = String(message || '')
      .split(/\r?\n/)
      .filter((l) => !/(adding|proposing|revising) rule|reflector:/i.test(l))
      .join(' ');
    state.last_reply = { turn, excerpt: truncate(oneLine(redact(plain)), 200) };
    const saved = [];
    const problems = [];

    for (const id of dismissals) {
      const p = dismissPattern(state, id);
      if (p) saved.push(`pattern ${p.id} dismissed`);
    }
    for (const a of adds) {
      const pid = a.pattern || pendingPatterns(state).sort((x, y) => y.requested_turn - x.requested_turn)[0]?.id || null;
      const p = pid ? findPattern(state, pid) : null;
      if (p && p.status === 'ruled' && p.rule_id) continue; // already saved (e.g. the line was repeated)
      const res = addRule(state, a.text, { patternId: pid, source: 'auto', settings });
      if (res.ok) saved.push(`${res.rule.id} ${res.rule.status === 'proposed' ? 'proposed (approve with /reflector approve ' + res.rule.id + ')' : 'active'}: ${truncate(res.rule.text, 140)}`);
      else problems.push(`[${pid || 'rule'}] "${truncate(a.text, 160)}": ${res.errors.join(' ')}`);
    }
    for (const r of revisions) {
      const res = reviseRule(state, r.id, r.text);
      if (res.ok) saved.push(`${res.rule.id} revised: ${truncate(res.rule.text, 140)}`);
      else problems.push(`[${r.id}] "${truncate(r.text, 160)}": ${res.errors.join(' ')}`);
    }

    // The reply opens by admitting a mistake the prompt hook did not recognise as a correction.
    if (state.last_prompt?.turn === turn && !state.last_prompt.detected) {
      const ack = detectAcknowledgement(message, state.last_prompt.text);
      if (ack) {
        state.last_prompt.detected = true;
        recordMistake(state, ack, settings);
      }
    }

    if (settings.memory === 'project') {
      try {
        saved.push(...syncSession(state, input.cwd, settings, (r) => ruleVerdict(state, r)));
      } catch {
        /* memory is best effort */
      }
    }

    const out = {};
    const notes = [...saved];
    if (problems.length && (input.stop_hook_active || settings.mode === 'off')) notes.push(`could not save ${problems.length} rule(s); see /reflector status`);
    if (notes.length) out.systemMessage = `Reflector: ${notes.join(' | ')}`;
    if (input.stop_hook_active || settings.mode === 'off') return Object.keys(out).length ? out : null;

    // Nudge once per request if the agent ended the turn without writing the rule it was asked for.
    const ignored = pendingPatterns(state).filter((p) => p.requested_turn === turn && !p.stop_nudged);
    const unrevised = activeRules(state).filter((r) => r.needs_revision && r.revision_requested_turn === turn && !r.revision_nudged);
    const reasons = [];
    if (problems.length) {
      reasons.push(`Reflector could not save these rules:\n${problems.map((p) => `  - ${p}`).join('\n')}\nFix them and repeat the line in the same format: "Adding rule [pN]: \\"When <situation>, always <guidance> because <rationale>.\\""`);
    }
    if (ignored.length) {
      for (const p of ignored) p.stop_nudged = true;
      reasons.push(...ignored.map((p) => buildRuleRequest(state, p, settings)));
    }
    if (unrevised.length) {
      for (const r of unrevised) r.revision_nudged = true;
      reasons.push(...unrevised.map((r) => buildRevisionRequest(state, r, findPattern(state, r.pattern_id))));
    }
    if (reasons.length) {
      out.decision = 'block';
      out.reason = `${reasons.join('\n\n')}\n\nKeep this short: one or two sentences plus the rule line, then stop.`;
    }
    return Object.keys(out).length ? out : null;
  });
}

// ---------------------------------------------------------------- Subagents

// Subagents start without the parent's context, so hand them the active rules.
function subagentStart(input, platform) {
  if (!sessionExists(input.session_id)) return null;
  const state = loadState(input.session_id);
  const block = rulesBlock(state, 'Rules learned earlier in this session');
  if (!block) return null;
  return context(
    'SubagentStart',
    `${block}\nIf Reflector asks you for a rule, put the rule line in your final report so the parent session saves it.`,
  );
}

// Rule lines a subagent wrote in its final report are saved; subagents are never blocked.
function subagentStop(input, platform) {
  if (!sessionExists(input.session_id)) return null;
  const message = input.last_assistant_message ?? '';
  const { adds, revisions, dismissals } = parseAgentReply(message);
  if (!adds.length && !revisions.length && !dismissals.length) return null;
  return updateState(input.session_id, meta(input, platform), (state) => {
    const settings = effectiveSettings(state);
    const saved = [];
    for (const id of dismissals) if (dismissPattern(state, id)) saved.push(`pattern ${id} dismissed`);
    for (const a of adds) {
      const pid = a.pattern || pendingPatterns(state).sort((x, y) => y.requested_turn - x.requested_turn)[0]?.id || null;
      const p = pid ? findPattern(state, pid) : null;
      if (p && p.status === 'ruled' && p.rule_id) continue;
      const res = addRule(state, a.text, { patternId: pid, source: 'auto', settings });
      if (res.ok) saved.push(`${res.rule.id} ${res.rule.status} (from subagent): ${truncate(res.rule.text, 120)}`);
    }
    for (const r of revisions) {
      const res = reviseRule(state, r.id, r.text);
      if (res.ok) saved.push(`${res.rule.id} revised (from subagent)`);
    }
    return saved.length ? { systemMessage: `Reflector: ${saved.join(' | ')}` } : null;
  });
}

// ---------------------------------------------------------------- SessionEnd

function sessionEnd(input) {
  // /clear and logout end the conversation; other exits keep state so --resume restores the rules.
  if (['clear', 'logout'].includes(input.reason)) deleteState(input.session_id);
  return null;
}

const HANDLERS = {
  'session-start': sessionStart,
  'user-prompt': userPrompt,
  'pre-tool': preTool,
  'post-tool': postTool,
  stop,
  'subagent-start': subagentStart,
  'subagent-stop': subagentStop,
  'session-end': sessionEnd,
};

// Keep what Reflector told the agent, so the user can review real interventions in the console.
function logActivity(name, input, platform, out, ms) {
  try {
    if (!sessionExists(input.session_id)) return;
    const specific = out.hookSpecificOutput || {};
    const blocked = specific.permissionDecision === 'deny' || out.decision === 'block';
    const text = [out.systemMessage, specific.additionalContext, specific.permissionDecisionReason, out.reason].filter(Boolean).join('\n\n');
    updateState(input.session_id, {}, (state) => {
      const entry = {
        at: new Date().toISOString(),
        hook: name,
        platform,
        tool: input.tool_name || '',
        turn: state.clock.turn,
        duration_ms: ms,
        outcome: blocked ? 'blocked' : specific.additionalContext ? 'context' : 'message',
        text: truncate(redact(text), 2000),
      };
      state.activity = [...state.activity, entry].slice(-MAX_ACTIVITY);
    });
  } catch {
    /* the log is for the user's benefit; never fail a hook over it */
  }
}

export function runHook(name, input, platform) {
  const handler = HANDLERS[name];
  if (!handler) throw new Error(`unknown hook "${name}"`);
  if (!input || !input.session_id) return null;
  const started = performance.now();
  const out = handler(input, platform);
  if (out) logActivity(name, input, platform, out, Math.round(performance.now() - started));
  return out;
}

export function detectPlatform(flag) {
  if (flag) return flag;
  if (process.env.PLUGIN_ROOT && !process.env.CLAUDECODE) return 'codex';
  if (process.env.CLAUDE_PLUGIN_ROOT || process.env.CLAUDECODE) return 'claude';
  return 'unknown';
}

