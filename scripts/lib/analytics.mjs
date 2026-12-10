// Cross-session analytics and effectiveness rollup across persisted Reflector sessions and project memory.
// Pure read-only aggregation; never mutates session or memory files.

import fs from 'node:fs';
import path from 'node:path';
import { dataDir, loadConfig } from './state.mjs';
import { ruleVerdict } from './engine.mjs';
import { loadMemory, projectRoot } from './memory.mjs';

function readAllSessions() {
  const dir = path.join(dataDir(), 'sessions');
  if (!fs.existsSync(dir)) return [];
  const out = [];
  for (const name of fs.readdirSync(dir)) {
    if (!name.endsWith('.json')) continue;
    try {
      const parsed = JSON.parse(fs.readFileSync(path.join(dir, name), 'utf8'));
      if (parsed && parsed.session_id) out.push(parsed);
    } catch {
      /* ignore corrupt or partial session files */
    }
  }
  return out;
}

export function computeWorkspaceAnalytics(cwd = process.cwd()) {
  const sessions = readAllSessions();
  const root = projectRoot(cwd);
  const memory = loadMemory(cwd);
  const cfg = loadConfig();

  const totals = {
    sessions: sessions.length,
    turns: 0,
    tool_calls: 0,
    failed_calls: 0,
    mistakes: 0,
    active_rules: 0,
    proposed_rules: 0,
    proven_rules: 0,
    needs_revision: 0,
    learned_fixes: 0,
    reminders_fired: 0,
    thrash_alerts: 0,
    remembered_rules: memory.rules.length,
  };

  const byType = { tool_usage: 0, code: 0, reasoning: 0, recall: 0 };
  const hotspotMap = new Map();
  const promotionCandidates = [];
  const memoryTexts = new Set(memory.rules.map((k) => k.text.toLowerCase()));

  for (const s of sessions) {
    totals.turns += s.clock?.turn || 0;
    totals.tool_calls += s.clock?.tool_calls || 0;
    totals.failed_calls += (s.mistakes || []).filter((m) => m.source === 'tool').length;
    totals.mistakes += (s.mistakes || []).length;
    totals.thrash_alerts += s.thrash_alerts || 0;
    totals.learned_fixes += (s.patterns || []).reduce((acc, p) => acc + (p.fixes?.length || 0), 0);

    for (const m of s.mistakes || []) {
      if (m.type in byType) byType[m.type]++;
      const label = m.tool
        ? `${m.tool}${m.subtype ? ` · ${m.subtype}` : ''}`
        : `${m.type}/${m.subtype || 'general'}`;
      const cur = hotspotMap.get(label) || { label, type: m.type, count: 0, sessions: new Set() };
      cur.count += 1;
      cur.sessions.add(s.session_id);
      hotspotMap.set(label, cur);
    }

    for (const r of s.rules || []) {
      totals.reminders_fired += r.applied || 0;
      if (r.status === 'proposed') totals.proposed_rules++;
      if (r.status !== 'active') continue;
      totals.active_rules++;
      const verdict = ruleVerdict(s, r);
      if (verdict === 'worked') {
        totals.proven_rules++;
        if (!r.memory_id && !memoryTexts.has(String(r.text || '').toLowerCase())) {
          promotionCandidates.push({
            session_id: s.session_id,
            rule_id: r.id,
            applied: r.applied || 0,
            text: r.text,
          });
        }
      }
      if (r.needs_revision || verdict === 'not_helping') totals.needs_revision++;
    }
  }

  const failureRate = totals.tool_calls ? Math.round((totals.failed_calls / totals.tool_calls) * 100) : 0;
  const evaluatedRules = totals.proven_rules + totals.needs_revision;
  const effectivenessRate = evaluatedRules ? Math.round((totals.proven_rules / evaluatedRules) * 100) : null;

  const hotspots = [...hotspotMap.values()]
    .map((h) => ({ label: h.label, type: h.type, count: h.count, session_count: h.sessions.size }))
    .sort((a, b) => b.count - a.count || a.label.localeCompare(b.label))
    .slice(0, 6);

  return {
    root,
    memory_enabled: cfg.memory === 'project',
    totals: {
      ...totals,
      failure_rate: failureRate,
      effectiveness_rate: effectivenessRate,
    },
    by_type: byType,
    hotspots,
    promotion_candidates: promotionCandidates.slice(0, 8),
  };
}
