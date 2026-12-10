// Reflector Engineering Console client application (ES module, zero external runtime dependencies).

const VIEW_TITLES = {
  overview: 'Overview & Rules',
  simulator: 'Hook Studio & Trace',
  lab: 'Detection & Rule Lab',
  policy: 'Policy & Project Memory',
  diagnostics: 'Log, Report & CLI',
};

const VIEW_KEYS = ['overview', 'simulator', 'lab', 'policy', 'diagnostics'];

const MISTAKE_DESCRIPTIONS = {
  tool_usage: 'Edit mismatches, missing commands, wrong flags, invalid paths, timeouts',
  code: 'Failing builds, syntax errors, type errors, import errors, test failures',
  reasoning: 'Wrong assumptions, missed edge cases, flawed logic corrections',
  recall: 'Repeated user instructions ("I already told you", "for the third time")',
};

const HOOK_TEMPLATES = {
  'post-tool': {
    hook_event_name: 'PostToolUseFailure',
    tool_name: 'Edit',
    tool_use_id: 'sim-edit-3',
    tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
    error: 'String to replace not found in file src/routes.ts',
  },
  'pre-tool': {
    tool_name: 'Edit',
    tool_use_id: 'sim-preflight-1',
    tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
  },
  'user-prompt': {
    prompt: 'No, I already told you to use tabs instead of spaces in this project.',
  },
  stop: {
    stop_hook_active: false,
    last_assistant_message:
      'I noticed I made this mistake 3 times. Adding rule [p2]: "When editing a file with Edit, always Read the file first and copy old_string from that output because edits from memory failed with String to replace not found."',
  },
  'session-start': {
    source: 'compact',
  },
  'subagent-start': {
    agent_id: 'subagent-1',
    agent_type: 'general-purpose',
  },
};

const appState = {
  snapshot: null,
  activeView: 'overview',
  showAllRules: false,
  ruleSearch: '',
  mistakeFilter: 'all',
  mistakeSearch: '',
  exportTab: 'report',
  inspectTab: 'prompt',
  selectedRuleId: null,
  selectedTraceId: null,
  reviseRuleId: null,
  lastValidCandidate: '',
  cliHistory: ['status'],
  cliHistoryIndex: 1,
};

function el(id) {
  return document.getElementById(id);
}

function escapeHtml(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

async function api(url, options = {}) {
  const res = await fetch(url, {
    headers: { 'Content-Type': 'application/json', ...(options.headers || {}) },
    ...options,
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    throw new Error(data.error || `Request failed (${res.status})`);
  }
  return data;
}

function showBanner(message, kind = 'info') {
  const banner = el('feedback-banner');
  banner.textContent = message;
  banner.className = `feedback-banner${kind === 'ok' ? ' is-ok' : kind === 'err' ? ' is-err' : ''}`;
  banner.hidden = false;
}

function clearBanner() {
  el('feedback-banner').hidden = true;
}

function downloadText(filename, content, mime = 'text/plain;charset=utf-8') {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

// Theme persistence
function applyTheme(theme) {
  const isDark = theme === 'dark';
  if (isDark) document.documentElement.setAttribute('data-theme', 'dark');
  else document.documentElement.removeAttribute('data-theme');
  el('btn-theme-toggle').textContent = isDark ? 'Light Mode' : 'Dark Mode';
  try {
    localStorage.setItem('reflector-theme', isDark ? 'dark' : 'light');
  } catch {
    /* ignore storage errors */
  }
}

function initTheme() {
  let saved = 'light';
  try {
    saved = localStorage.getItem('reflector-theme') || 'light';
  } catch {
    /* ignore */
  }
  applyTheme(saved);
}

function switchView(view) {
  if (!VIEW_TITLES[view]) return;
  appState.activeView = view;
  el('topbar-title').textContent = VIEW_TITLES[view];

  for (const key of VIEW_KEYS) {
    const panel = el(`view-${key}`);
    if (panel) panel.hidden = key !== view;
  }

  document.querySelectorAll('[data-view]').forEach((btn) => {
    const active = btn.dataset.view === view;
    btn.classList.toggle('is-active', active);
    if (active) btn.setAttribute('aria-current', 'page');
    else btn.removeAttribute('aria-current');
  });
}

function verdictLabel(rule) {
  if (rule.status !== 'active') return { text: rule.status, cls: 'state-muted' };
  const map = {
    worked: { text: 'Worked', cls: 'state-ok' },
    unproven: { text: 'Not tested yet', cls: 'state-muted' },
    partly: { text: 'Recurred', cls: 'state-warn' },
    failing: { text: 'Needs revision', cls: 'state-err' },
  };
  return map[rule.verdict] || { text: rule.verdict || 'Active', cls: 'state-muted' };
}

function renderSessionSelector(snap) {
  const optionsHtml = snap.sessions
    .map(
      (s) =>
        `<option value="${escapeHtml(s.session_id)}"${s.session_id === snap.session_id ? ' selected' : ''}>${escapeHtml(s.session_id)} (${escapeHtml(s.platform)} · ${s.active_rules}r)</option>`,
    )
    .join('');
  el('session-select').innerHTML = optionsHtml;
  const mobileSelect = el('mobile-session-select');
  if (mobileSelect) mobileSelect.innerHTML = optionsHtml;

  el('nav-count-rules').textContent = String(snap.summary.active_rules);
  el('nav-count-trace').textContent = String(snap.trace.length);
  el('nav-count-memory').textContent = String(snap.memory.rules.length);
  el('nav-count-mistakes').textContent = String(snap.summary.mistakes);
}

function renderOverview(snap) {
  const { state, settings, summary, counts } = snap;
  el('sidebar-version').textContent = `Version ${snap.version} · Zero-dep Node`;
  el('session-meta-line').textContent = `Session ${state.session_id} · ${state.platform} · mode ${settings.mode} · threshold ${settings.threshold} · preflight ${settings.preflight}`;

  el('setting-mode').value = settings.mode;
  const thresholdSelect = el('setting-threshold');
  if (![...thresholdSelect.options].some((o) => Number(o.value) === settings.threshold)) {
    const opt = document.createElement('option');
    opt.value = String(settings.threshold);
    opt.textContent = String(settings.threshold);
    thresholdSelect.appendChild(opt);
  }
  thresholdSelect.value = String(settings.threshold);
  el('setting-preflight').value = settings.preflight;

  el('kpi-calls').textContent = String(summary.tool_calls);
  el('kpi-calls-detail').innerHTML = [
    `${summary.turns} turns`,
    `${summary.failure_rate}% failed`,
  ]
    .map((item) => `<span class="kpi-token">${escapeHtml(item)}</span>`)
    .join('');

  el('kpi-mistakes').textContent = String(summary.mistakes);
  el('kpi-mistakes-breakdown').innerHTML = [
    `tool_usage ${counts.tool_usage || 0}`,
    `code ${counts.code || 0}`,
    `reasoning ${counts.reasoning || 0}`,
    `recall ${counts.recall || 0}`,
  ]
    .map((item) => `<span class="kpi-token">${escapeHtml(item)}</span>`)
    .join('');

  el('kpi-rules').textContent = String(summary.active_rules);
  el('kpi-rules-detail').innerHTML = [
    `${summary.proposed_rules} proposed`,
    `${summary.tracked_patterns} tracking`,
  ]
    .map((item) => `<span class="kpi-token">${escapeHtml(item)}</span>`)
    .join('');

  el('kpi-fixes').textContent = String(summary.learned_fixes);
  el('kpi-fixes-detail').innerHTML = [
    `${summary.reminders_fired || 0} reminders`,
    `${summary.thrash_alerts || 0} thrash pauses`,
  ]
    .map((item) => `<span class="kpi-token">${escapeHtml(item)}</span>`)
    .join('');

  // Rules table
  const rulesContainer = el('rules-container');
  const query = appState.ruleSearch.trim().toLowerCase();
  const visibleRules = state.rules.filter((r) => {
    if (!appState.showAllRules && !['active', 'proposed'].includes(r.status)) return false;
    if (!query) return true;
    return r.id.toLowerCase().includes(query) || r.text.toLowerCase().includes(query) || String(r.pattern_id || '').toLowerCase().includes(query);
  });

  if (!visibleRules.length) {
    rulesContainer.innerHTML = `<div class="empty-state">${query ? `No rules match "${escapeHtml(query)}".` : 'No active or proposed rules in this session yet. Add one below or run a lifecycle playbook in Hook Studio.'}</div>`;
  } else {
    rulesContainer.innerHTML = `
      <div class="table-wrap">
        <table class="data-table">
          <thead>
            <tr>
              <th>ID</th>
              <th>Rule</th>
              <th class="col-num">Applied</th>
              <th class="col-num">Recurred</th>
              <th>Verdict</th>
              <th class="col-actions">Actions</th>
            </tr>
          </thead>
          <tbody>
            ${visibleRules
              .map((r) => {
                const v = verdictLabel(r);
                const sourceText =
                  r.source === 'user'
                    ? 'Added manually'
                    : r.source === 'memory'
                      ? `Remembered (${r.memory_id})`
                      : r.pattern_id
                        ? `Learned from ${r.pattern_id}`
                        : 'Learned';
                const memoryNote = r.memory_id && r.source !== 'memory' ? ` · Kept as ${r.memory_id}` : '';
                const revNote = r.history?.length ? ` · ${r.history.length} revision${r.history.length === 1 ? '' : 's'}` : '';
                const actions = [];
                if (r.status === 'proposed') {
                  actions.push(`<button type="button" class="btn-link" data-rule-action="approve" data-id="${escapeHtml(r.id)}" aria-label="Approve rule ${escapeHtml(r.id)}">Approve</button>`);
                  actions.push(`<button type="button" class="btn-link-danger" data-rule-action="reject" data-id="${escapeHtml(r.id)}" aria-label="Reject rule ${escapeHtml(r.id)}">Reject</button>`);
                }
                actions.push(`<button type="button" class="btn-link" data-rule-action="inspect" data-id="${escapeHtml(r.id)}" aria-label="Inspect rule ${escapeHtml(r.id)}">Inspect</button>`);
                if (['active', 'proposed'].includes(r.status)) {
                  actions.push(`<button type="button" class="btn-link" data-rule-action="revise" data-id="${escapeHtml(r.id)}" aria-label="Revise rule ${escapeHtml(r.id)}">Revise</button>`);
                }
                if (r.status === 'active' && !r.memory_id) {
                  actions.push(`<button type="button" class="btn-link" data-rule-action="remember" data-id="${escapeHtml(r.id)}" aria-label="Remember rule ${escapeHtml(r.id)} for project">Remember</button>`);
                }
                if (r.status !== 'removed') {
                  actions.push(`<button type="button" class="btn-link-danger" data-rule-action="remove" data-id="${escapeHtml(r.id)}" aria-label="Remove rule ${escapeHtml(r.id)}">Remove</button>`);
                }
                const selectedCls = appState.selectedRuleId === r.id ? ' is-selected' : '';
                return `
                  <tr class="is-clickable${selectedCls}" data-inspect-rule="${escapeHtml(r.id)}">
                    <td class="mono">${escapeHtml(r.id)}</td>
                    <td>
                      <div class="rule-text">${escapeHtml(r.text)}</div>
                      <div class="row-meta">${escapeHtml(sourceText)}${escapeHtml(memoryNote)}${escapeHtml(revNote)}</div>
                    </td>
                    <td class="col-num mono">${r.applied || 0}x</td>
                    <td class="col-num mono">${r.after_recurrences || 0}x</td>
                    <td><span class="${v.cls}">${escapeHtml(v.text)}</span></td>
                    <td class="col-actions">${actions.join('')}</td>
                  </tr>
                `;
              })
              .join('')}
          </tbody>
        </table>
      </div>
    `;
  }

  // Patterns table
  const patternsContainer = el('patterns-container');
  if (!state.patterns.length) {
    patternsContainer.innerHTML = `<div class="empty-state">No mistake patterns tracked yet. Run a playbook in Hook Studio or record a mistake manually.</div>`;
  } else {
    patternsContainer.innerHTML = `
      <div class="table-wrap">
        <table class="data-table">
          <thead>
            <tr>
              <th>Pattern</th>
              <th>Type / Subtype</th>
              <th class="col-num">Count</th>
              <th>Status</th>
              <th>Latest Mistake &amp; Draft Evidence</th>
              <th class="col-actions">Action</th>
            </tr>
          </thead>
          <tbody>
            ${state.patterns
              .map((p) => {
                const statusCls = p.status === 'pending' ? 'state-warn' : p.status === 'ruled' ? 'state-ok' : 'state-muted';
                const statusLabel = p.rule_id ? `Ruled (${p.rule_id})` : p.status;
                const draftHtml = p.draft_rule
                  ? `<div class="draft-callout"><span><strong>Evidence draft:</strong> ${escapeHtml(p.draft_rule)}</span><button type="button" class="btn-secondary btn-xs" data-adopt-draft="${escapeHtml(p.id)}" aria-label="Adopt draft rule for ${escapeHtml(p.id)}">Adopt Draft</button></div>`
                  : '';
                const actionHtml =
                  p.status === 'tracking' || p.status === 'pending'
                    ? `<button type="button" class="btn-link-danger" data-pattern-action="dismiss" data-id="${escapeHtml(p.id)}" aria-label="Dismiss pattern ${escapeHtml(p.id)}">Dismiss</button>`
                    : `<span class="muted-meta">—</span>`;
                return `
                  <tr>
                    <td class="mono">${escapeHtml(p.id)}</td>
                    <td class="mono">${escapeHtml(p.type)}/${escapeHtml(p.subtype)}</td>
                    <td class="col-num mono">${p.count}/${p.threshold}</td>
                    <td><span class="${statusCls}">${escapeHtml(statusLabel)}</span></td>
                    <td>
                      <div>${escapeHtml(p.last_description || '—')}</div>
                      ${draftHtml}
                    </td>
                    <td class="col-actions">${actionHtml}</td>
                  </tr>
                `;
              })
              .join('')}
          </tbody>
        </table>
      </div>
    `;
  }

  // Learned Fixes table
  const fixesContainer = el('fixes-container');
  const fixes = snap.learned_fixes || [];
  if (!fixes.length) {
    fixesContainer.innerHTML = `<div class="empty-state">No fixes learned yet. When a failed tool call is retried and succeeds, Reflector records the recovery sequence here.</div>`;
  } else {
    fixesContainer.innerHTML = `
      <div class="table-wrap">
        <table class="data-table">
          <thead>
            <tr>
              <th>Pattern</th>
              <th class="col-num">Turn</th>
              <th>Failed Call</th>
              <th>Steps Between</th>
              <th>Working Retry</th>
            </tr>
          </thead>
          <tbody>
            ${fixes
              .map(
                (f) => `
                  <tr>
                    <td class="mono">${escapeHtml(f.pattern_id)}</td>
                    <td class="col-num mono">${f.turn}</td>
                    <td class="mono">${escapeHtml(f.failed)}</td>
                    <td class="mono">${escapeHtml(f.between.length ? f.between.join(' -> ') : 'Direct retry')}</td>
                    <td class="mono state-ok">${escapeHtml(f.worked)}</td>
                  </tr>
                `,
              )
              .join('')}
          </tbody>
        </table>
      </div>
    `;
  }

  if (appState.selectedRuleId) {
    renderRuleDrawer(appState.selectedRuleId);
  }
}

function renderRuleDrawer(ruleId) {
  const rule = appState.snapshot?.state.rules.find((r) => r.id === ruleId);
  if (!rule) {
    closeRuleDrawer();
    return;
  }
  appState.selectedRuleId = rule.id;
  el('drawer-rule-id').textContent = `${rule.id} · ${rule.status}`;
  el('drawer-title').textContent = rule.pattern_id ? `Rule from pattern ${rule.pattern_id}` : rule.source === 'user' ? 'User-Added Rule' : 'Remembered Rule';

  const v = verdictLabel(rule);
  const t = rule.triggers || {};
  const historyHtml = rule.history?.length
    ? rule.history
        .map(
          (h, i) => `
            <div class="row-meta">
              <strong>Revision ${i + 1}</strong> · ${escapeHtml((h.at || '').slice(0, 19).replace('T', ' '))} · ${h.recurrences || 0} recurrences before edit
              <div class="rule-text history-text">${escapeHtml(h.text)}</div>
            </div>
          `,
        )
        .join('')
    : '<div class="muted-meta">No revisions yet.</div>';

  el('drawer-body').innerHTML = `
    <div class="drawer-section">
      <div class="rule-text">${escapeHtml(rule.text)}</div>
      <div class="kv-grid">
        <div class="kv-key">Verdict</div><div><span class="${v.cls}">${escapeHtml(v.text)}</span></div>
        <div class="kv-key">Before / After</div><div class="mono">${rule.pattern_id ? `${rule.baseline ?? 0}x` : 'n/a'} -&gt; ${rule.after_recurrences || 0}x</div>
        <div class="kv-key">Applied</div><div class="mono">${rule.applied || 0}x</div>
        <div class="kv-key">Created</div><div class="mono">turn ${rule.created_turn ?? 0} · call ${rule.created_call ?? 0}</div>
        <div class="kv-key">Project Memory</div><div class="mono">${escapeHtml(rule.memory_id || 'Session only')}</div>
      </div>
    </div>

    <div class="drawer-section">
      <h3 class="block-title">Derived Injection Triggers</h3>
      <div class="kv-grid">
        <div class="kv-key">Tools</div><div class="mono">${escapeHtml(t.tools?.join(', ') || '—')}</div>
        <div class="kv-key">Commands</div><div class="mono">${escapeHtml(t.command_heads?.join(', ') || '—')}</div>
        <div class="kv-key">Extensions</div><div class="mono">${escapeHtml(t.extensions?.join(', ') || '—')}</div>
        <div class="kv-key">Paths</div><div class="mono">${escapeHtml(t.paths?.join(', ') || '—')}</div>
        <div class="kv-key">Keywords</div><div class="mono">${escapeHtml(t.keywords?.join(', ') || '—')}</div>
      </div>
    </div>

    <div class="drawer-section">
      <h3 class="block-title">Revision History</h3>
      <div class="history-list">${historyHtml}</div>
    </div>

    <div class="drawer-section inline-actions">
      ${['active', 'proposed'].includes(rule.status) ? `<button type="button" class="btn-secondary" data-drawer-action="revise" data-id="${escapeHtml(rule.id)}">Revise Rule</button>` : ''}
      ${rule.status === 'active' && !rule.memory_id ? `<button type="button" class="btn-secondary" data-drawer-action="remember" data-id="${escapeHtml(rule.id)}">Remember for Project</button>` : ''}
      <button type="button" class="btn-ghost" data-drawer-action="copy" data-id="${escapeHtml(rule.id)}">Copy Markdown</button>
      ${rule.status !== 'removed' ? `<button type="button" class="btn-ghost-danger" data-drawer-action="remove" data-id="${escapeHtml(rule.id)}">Remove</button>` : ''}
    </div>
  `;

  el('inspector-backdrop').hidden = false;
  el('rule-drawer').hidden = false;
}

function closeRuleDrawer() {
  appState.selectedRuleId = null;
  el('inspector-backdrop').hidden = true;
  el('rule-drawer').hidden = true;
  document.querySelectorAll('#rules-container tr.is-selected').forEach((tr) => tr.classList.remove('is-selected'));
}

function renderTrace(snap) {
  const container = el('trace-container');
  const entries = snap.trace || [];
  if (!entries.length) {
    container.innerHTML = `<div class="empty-state">No hooks recorded in this session's trace buffer yet. Run a lifecycle playbook or dispatch a custom hook above.</div>`;
    return;
  }
  container.innerHTML = `
    <div class="table-wrap">
      <table class="data-table">
        <thead>
          <tr>
            <th>Time</th>
            <th>Hook</th>
            <th>Platform</th>
            <th>Event</th>
            <th class="col-num">Latency</th>
            <th>Outcome</th>
          </tr>
        </thead>
        <tbody>
          ${entries
            .map((t) => {
              const hasCtx = Boolean(t.output?.hookSpecificOutput?.additionalContext);
              const hasSys = Boolean(t.output?.systemMessage);
              const isBlock = t.output?.decision === 'block' || t.output?.hookSpecificOutput?.permissionDecision === 'deny';
              const outcomeText = isBlock ? 'Blocked / Nudged' : hasSys ? 'Saved / Updated' : hasCtx ? 'Context Injected' : 'No Output';
              const outcomeCls = isBlock ? 'state-err' : hasSys ? 'state-ok' : hasCtx ? 'state-warn' : 'state-muted';
              const selected = appState.selectedTraceId === t.id ? ' is-selected' : '';
              return `
                <tr class="is-clickable${selected}" data-trace-id="${escapeHtml(t.id)}">
                  <td class="mono">${escapeHtml((t.at || '').slice(11, 19))}</td>
                  <td class="mono">${escapeHtml(t.hook)}</td>
                  <td class="mono">${escapeHtml(t.platform)}</td>
                  <td>${escapeHtml(t.label)}</td>
                  <td class="col-num mono">${escapeHtml(t.duration_ms)} ms</td>
                  <td><span class="${outcomeCls}">${escapeHtml(outcomeText)}</span></td>
                </tr>
              `;
            })
            .join('')}
        </tbody>
      </table>
    </div>
  `;
}

function renderPolicyAndMemory(snap) {
  const { config, memory } = snap;
  el('config-path-line').textContent = `Global settings file: ${snap.config_path}`;

  el('cfg-mode').value = config.mode;
  el('cfg-threshold').value = String(config.threshold);
  el('cfg-preflight').value = config.preflight;
  el('cfg-max-rules').value = String(config.max_rules);
  el('cfg-ttl-hours').value = String(config.ttl_hours);
  el('cfg-memory-max').value = String(config.memory_max);
  el('cfg-thrash').value = String(config.thrash_threshold ?? 3);
  el('cfg-reminders').checked = Boolean(config.reminders);
  el('cfg-stale-guard').checked = config.stale_edit_guard !== false;

  const audit = snap.workspace_audit;
  if (audit?.docs) {
    const c = audit.docs['CLAUDE.md'];
    const a = audit.docs['AGENTS.md'];
    el('sync-audit-meta').textContent = `CLAUDE.md: ${c?.exists ? `${c.ruleCount} rule(s)${c.hasManagedBlock ? ' · managed block' : ''}` : 'not created'} · AGENTS.md: ${a?.exists ? `${a.ruleCount} rule(s)${a.hasManagedBlock ? ' · managed block' : ''}` : 'not created'}`;
  }

  const typesBody = el('cfg-types-body');
  typesBody.innerHTML = ['tool_usage', 'code', 'reasoning', 'recall']
    .map((type) => {
      const checked = config.track?.[type] !== false ? ' checked' : '';
      const currentOverride = config.thresholds?.[type] ?? 'default';
      const opts = ['default', 2, 3, 4, 5, 6, 8, 10]
        .map((v) => `<option value="${v}"${String(currentOverride) === String(v) ? ' selected' : ''}>${v === 'default' ? `default (${config.threshold})` : v}</option>`)
        .join('');
      return `
        <tr>
          <td class="mono">${type}</td>
          <td>${escapeHtml(MISTAKE_DESCRIPTIONS[type])}</td>
          <td>
            <label class="checkbox-label">
              <input type="checkbox" data-cfg-track="${type}"${checked} />
              <span>Enabled</span>
            </label>
          </td>
          <td>
            <select class="select-compact" data-cfg-threshold="${type}" aria-label="Threshold override for ${type}">
              ${opts}
            </select>
          </td>
        </tr>
      `;
    })
    .join('');

  el('memory-meta-line').textContent = `Project memory is ${memory.enabled ? 'on' : 'off'} · Root: ${memory.project_root} · ${memory.rules.length} remembered rule${memory.rules.length === 1 ? '' : 's'}`;
  el('btn-toggle-memory').textContent = memory.enabled ? 'Disable Memory' : 'Enable Memory';

  const container = el('memory-container');
  if (!memory.rules.length) {
    container.innerHTML = `<div class="empty-state">No rules remembered for this project yet. Click "Remember" on an active session rule or enable Project Memory so proven rules carry across sessions automatically.</div>`;
    renderStarterPacks(snap);
    return;
  }

  container.innerHTML = `
    <div class="table-wrap">
      <table class="data-table">
        <thead>
          <tr>
            <th>ID</th>
            <th>Remembered Rule</th>
            <th class="col-num">Sessions</th>
            <th class="col-num">Recurred</th>
            <th class="col-num">Strikes</th>
            <th class="col-actions">Action</th>
          </tr>
        </thead>
        <tbody>
          ${memory.rules
            .map(
              (k) => `
                <tr>
                  <td class="mono">${escapeHtml(k.id)}</td>
                  <td>
                    <div class="rule-text">${escapeHtml(k.text)}</div>
                    <div class="row-meta">Last applied ${escapeHtml((k.last_applied_at || k.created_at || '').slice(0, 10))}</div>
                  </td>
                  <td class="col-num mono">${k.sessions || 0}</td>
                  <td class="col-num mono">${k.recurrences || 0}x</td>
                  <td class="col-num mono">${k.strikes || 0}/2</td>
                  <td class="col-actions">
                    <button type="button" class="btn-link-danger" data-memory-action="forget" data-id="${escapeHtml(k.id)}" aria-label="Forget memory rule ${escapeHtml(k.id)}">Forget</button>
                  </td>
                </tr>
              `,
            )
            .join('')}
        </tbody>
      </table>
    </div>
  `;

  renderStarterPacks(snap);
}

function renderStarterPacks(snap) {
  const packsData = snap.packs;
  const grid = el('packs-grid');
  if (!packsData || !grid) return;

  const detectedLabels = (packsData.signals || []).map((s) => s.label).join(' · ');
  el('packs-meta-line').textContent = `Auto-detected in ${packsData.root}: ${detectedLabels || 'Core Editing'} · Validated, deduplicated rules ready from minute 1.`;

  grid.innerHTML = (packsData.packs || [])
    .map((p) => {
      const metaParts = [
        p.category,
        `${p.rule_count} rules`,
        p.detected ? 'Detected in repo' : 'Optional',
      ];
      const rulesList = p.rules.map((r) => `<li>${escapeHtml(r)}</li>`).join('');
      return `
        <article class="pack-card${p.detected ? ' is-detected' : ''}">
          <div class="pack-kicker">${escapeHtml(metaParts.join(' · '))}</div>
          <h3 class="pack-title">${escapeHtml(p.name)}</h3>
          <p class="pack-summary">${escapeHtml(p.summary)}</p>
          <details class="pack-preview">
            <summary>Preview ${p.rule_count} rules</summary>
            <ul class="pack-rules-list">${rulesList}</ul>
          </details>
          <div class="pack-actions">
            <button type="button" class="btn-secondary btn-xs" data-install-pack="${escapeHtml(p.id)}" data-pack-target="session">Install to Session</button>
            <button type="button" class="btn-ghost btn-xs" data-install-pack="${escapeHtml(p.id)}" data-pack-target="memory">To Memory</button>
          </div>
        </article>
      `;
    })
    .join('');
}

function renderAnalytics(snap) {
  const analytics = snap.analytics;
  const container = el('analytics-container');
  if (!analytics || !container) return;

  const t = analytics.totals;
  el('analytics-meta-line').textContent = `Aggregated across ${t.sessions} session${t.sessions === 1 ? '' : 's'} · ${t.turns} turns · Root: ${analytics.root}`;

  const totalTypeMistakes = Object.values(analytics.by_type || {}).reduce((a, b) => a + b, 0) || 1;
  const typeRows = ['tool_usage', 'code', 'reasoning', 'recall']
    .map((type) => {
      const count = analytics.by_type?.[type] || 0;
      const pct = Math.round((count / totalTypeMistakes) * 100);
      return `
        <div class="bar-row">
          <div class="bar-row-head">
            <span class="mono">${escapeHtml(type)}</span>
            <span class="mono muted-meta">${count} (${pct}%)</span>
          </div>
          <div class="bar-track"><div class="bar-fill" style="width:${pct}%"></div></div>
        </div>
      `;
    })
    .join('');

  const maxHotspot = Math.max(1, ...(analytics.hotspots || []).map((h) => h.count));
  const hotspotRows = analytics.hotspots?.length
    ? analytics.hotspots
        .map((h) => {
          const pct = Math.round((h.count / maxHotspot) * 100);
          return `
            <div class="bar-row">
              <div class="bar-row-head">
                <span class="mono">${escapeHtml(h.label)}</span>
                <span class="mono muted-meta">${h.count}x · ${h.session_count}s</span>
              </div>
              <div class="bar-track"><div class="bar-fill bar-fill-warn" style="width:${pct}%"></div></div>
            </div>
          `;
        })
        .join('')
    : '<div class="empty-state">No recurring failure hotspots recorded across sessions yet.</div>';

  const promoHtml = analytics.promotion_candidates?.length
    ? `
      <div class="promo-strip">
        <div class="promo-header">
          <span class="field-label">Proven Rules Ready for Project Memory (${analytics.promotion_candidates.length})</span>
        </div>
        ${analytics.promotion_candidates
          .slice(0, 3)
          .map(
            (c) => `
              <div class="promo-item">
                <div>
                  <span class="mono muted-meta">${escapeHtml(c.session_id)}/${escapeHtml(c.rule_id)} · applied ${c.applied}x</span>
                  <div class="rule-text">${escapeHtml(c.text)}</div>
                </div>
                <button type="button" class="btn-secondary btn-xs" data-promote-text="${escapeHtml(c.text)}">Remember</button>
              </div>
            `,
          )
          .join('')}
      </div>
    `
    : '';

  container.innerHTML = `
    <div class="kpi-strip analytics-kpi-strip">
      <div class="kpi-cell">
        <span class="kpi-label">Sessions / Calls</span>
        <span class="kpi-value mono">${t.sessions} <span class="kpi-unit">/ ${t.tool_calls}</span></span>
        <span class="kpi-sub">${t.failure_rate}% tool failure rate</span>
      </div>
      <div class="kpi-cell">
        <span class="kpi-label">Rule Effectiveness</span>
        <span class="kpi-value mono">${t.effectiveness_rate == null ? '—' : `${t.effectiveness_rate}%`}</span>
        <span class="kpi-sub">${t.proven_rules} proven · ${t.needs_revision} need revision</span>
      </div>
      <div class="kpi-cell">
        <span class="kpi-label">Active Guardrails</span>
        <span class="kpi-value mono">${t.reminders_fired}</span>
        <span class="kpi-sub">reminders · ${t.thrash_alerts} thrash pauses</span>
      </div>
      <div class="kpi-cell">
        <span class="kpi-label">Learned Fixes</span>
        <span class="kpi-value mono">${t.learned_fixes}</span>
        <span class="kpi-sub">${t.remembered_rules} in project memory</span>
      </div>
    </div>
    <div class="two-col-split analytics-breakdown">
      <div>
        <div class="field-label analytics-subhead">Mistakes by Category</div>
        <div class="bar-list">${typeRows}</div>
      </div>
      <div>
        <div class="field-label analytics-subhead">Top Failure Hotspots</div>
        <div class="bar-list">${hotspotRows}</div>
      </div>
    </div>
    ${promoHtml}
  `;
}

function renderDiagnostics(snap) {
  renderAnalytics(snap);
  const { state } = snap;
  const q = appState.mistakeSearch.trim().toLowerCase();
  const filtered = state.mistakes.filter((m) => {
    if (appState.mistakeFilter !== 'all' && m.type !== appState.mistakeFilter) return false;
    if (!q) return true;
    return (
      m.id.toLowerCase().includes(q) ||
      m.description.toLowerCase().includes(q) ||
      m.subtype.toLowerCase().includes(q) ||
      String(m.pattern_id || '').toLowerCase().includes(q)
    );
  });
  const container = el('mistakes-container');

  if (!filtered.length) {
    container.innerHTML = `<div class="empty-state">No mistakes match this filter in session ${escapeHtml(state.session_id)}.</div>`;
  } else {
    container.innerHTML = `
      <div class="table-wrap">
        <table class="data-table">
          <thead>
            <tr>
              <th>ID</th>
              <th class="col-num">Turn</th>
              <th>Type / Subtype</th>
              <th>Pattern</th>
              <th>Description</th>
            </tr>
          </thead>
          <tbody>
            ${filtered
              .slice()
              .reverse()
              .map(
                (m) => `
                  <tr>
                    <td class="mono">${escapeHtml(m.id)}</td>
                    <td class="col-num mono">${m.turn}</td>
                    <td class="mono">${escapeHtml(m.type)}/${escapeHtml(m.subtype)}</td>
                    <td class="mono">${escapeHtml(m.pattern_id)}</td>
                    <td>
                      <div>${escapeHtml(m.description)}</div>
                      ${m.signals?.length ? `<div class="row-meta">Signals: ${escapeHtml(m.signals.join(' · '))}</div>` : ''}
                    </td>
                  </tr>
                `,
              )
              .join('')}
          </tbody>
        </table>
      </div>
    `;
  }

  el('markdown-output').textContent = snap[appState.exportTab] || '';
}

function renderAll(snap) {
  appState.snapshot = snap;
  renderSessionSelector(snap);
  renderOverview(snap);
  renderTrace(snap);
  renderPolicyAndMemory(snap);
  renderDiagnostics(snap);
}

async function loadSnapshot(sessionId) {
  const qs = sessionId ? `?session=${encodeURIComponent(sessionId)}` : '';
  const snap = await api(`/api/state${qs}`);
  renderAll(snap);
}

async function runCliAction(command, { silentBanner = false } = {}) {
  const res = await api('/api/cli', {
    method: 'POST',
    body: JSON.stringify({ command, sessionId: appState.snapshot?.session_id }),
  });
  renderAll(res.snapshot);
  el('cli-output').textContent = res.out;
  if (!silentBanner) {
    showBanner(res.out.split('\n')[0], res.code === 0 ? 'ok' : 'err');
  }
  return res;
}

function renderHookResponse({ hook, platform, duration_ms, output, input }) {
  el('hook-output-meta').textContent = `${hook} · ${platform}${duration_ms != null ? ` · ${duration_ms} ms` : ''}`;
  const preview = el('hook-context-preview');
  const additional = output?.hookSpecificOutput?.additionalContext || '';
  const sysMsg = output?.systemMessage || '';
  const reason = output?.reason || output?.hookSpecificOutput?.permissionDecisionReason || '';
  const summaryParts = [];
  if (sysMsg) summaryParts.push(`System message: ${sysMsg}`);
  if (additional) summaryParts.push(`Injected context:\n${additional}`);
  if (reason) summaryParts.push(`Decision (${output.decision || output.hookSpecificOutput?.permissionDecision}):\n${reason}`);

  if (summaryParts.length) {
    preview.textContent = summaryParts.join('\n\n');
    preview.hidden = false;
  } else {
    preview.hidden = true;
  }
  el('hook-output-json').textContent = JSON.stringify({ input, output }, null, 2);
}

function setHookTemplate(hookName) {
  el('hook-payload').value = JSON.stringify(HOOK_TEMPLATES[hookName] || {}, null, 2);
}

function renderValidationResult(res, rawText = '') {
  const box = el('validator-results');
  box.hidden = false;
  const adoptBtn = el('btn-adopt-validated');
  if (res.ok && rawText) {
    appState.lastValidCandidate = rawText;
    adoptBtn.hidden = false;
  } else {
    appState.lastValidCandidate = '';
    adoptBtn.hidden = true;
  }

  const statusHtml = res.ok ? `<div class="state-ok">Valid rule — ready for injection</div>` : `<div class="state-err">Invalid rule</div>`;
  const errorsHtml = res.errors?.length ? `<ul class="validator-list">${res.errors.map((e) => `<li class="state-err">${escapeHtml(e)}</li>`).join('')}</ul>` : '';
  const warningsHtml = res.warnings?.length ? `<ul class="validator-list">${res.warnings.map((w) => `<li class="state-warn">${escapeHtml(w)}</li>`).join('')}</ul>` : '';
  const parsedHtml = res.parsed
    ? `
      <div class="kv-grid">
        <div class="kv-key">Situation</div><div>${escapeHtml(res.parsed.situation)}</div>
        <div class="kv-key">Polarity</div><div class="mono">${escapeHtml(res.parsed.polarity)}</div>
        <div class="kv-key">Guidance</div><div>${escapeHtml(res.parsed.guidance)}</div>
        <div class="kv-key">Rationale</div><div>${escapeHtml(res.parsed.rationale)}</div>
        <div class="kv-key">Tools</div><div class="mono">${escapeHtml(res.triggers?.tools?.join(', ') || '—')}</div>
        <div class="kv-key">Commands</div><div class="mono">${escapeHtml(res.triggers?.command_heads?.join(', ') || '—')}</div>
        <div class="kv-key">Extensions</div><div class="mono">${escapeHtml(res.triggers?.extensions?.join(', ') || '—')}</div>
        <div class="kv-key">Paths</div><div class="mono">${escapeHtml(res.triggers?.paths?.join(', ') || '—')}</div>
        <div class="kv-key">Keywords</div><div class="mono">${escapeHtml(res.triggers?.keywords?.join(', ') || '—')}</div>
      </div>
    `
    : '';
  box.innerHTML = `${statusHtml}${errorsHtml}${warningsHtml}${parsedHtml}`;
}

function renderInspectResult(res) {
  const box = el('inspect-results');
  if (res.kind === 'prompt') {
    const c = res.correction;
    const rulesHtml = res.relevant_rules?.length
      ? res.relevant_rules.map((r) => `<div><span class="mono">${escapeHtml(r.id)}</span> · ${escapeHtml(r.text)}</div>`).join('')
      : '<span class="muted-meta">None</span>';
    if (!c) {
      box.innerHTML = `
        <div class="state-muted">No correction detected (ignored as normal or neutral prompt)</div>
        <div class="kv-grid">
          <div class="kv-key">Relevant Rules</div><div>${rulesHtml}</div>
        </div>
      `;
      return;
    }
    box.innerHTML = `
      <div class="state-warn">Correction detected: ${escapeHtml(c.type)}/${escapeHtml(c.subtype)}</div>
      <div class="kv-grid">
        <div class="kv-key">Score</div><div class="mono">${c.score} (threshold &ge; 2)</div>
        <div class="kv-key">Signals</div><div class="mono">${escapeHtml((c.signals || []).join(' · '))}</div>
        <div class="kv-key">Repeat / Ordinal</div><div class="mono">repeat=${c.repeat} · ordinal=${c.ordinal || 0}</div>
        <div class="kv-key">Keywords</div><div class="mono">${escapeHtml((c.keywords || []).join(', ') || '—')}</div>
        <div class="kv-key">Relevant Rules</div><div>${rulesHtml}</div>
      </div>
    `;
    return;
  }

  if (res.kind === 'tool') {
    const ranked = res.matched_rules || (res.matched_rule ? [res.matched_rule] : []);
    const pf = res.preflight;
    const guard = res.stale_edit_guard;
    const fd = res.failure_detection;
    const matchedHtml = ranked.length
      ? ranked
          .map(
            (r) =>
              `<div><span class="mono">${escapeHtml(r.id)}</span> <span class="muted-meta mono">(score ${r.score ?? '—'}${r.reasons?.length ? ` · ${escapeHtml(r.reasons.join(', '))}` : ''})</span> — ${escapeHtml(r.text)}</div>`,
          )
          .join('')
      : '<span class="muted-meta">None</span>';
    box.innerHTML = `
      <div class="${ranked.length ? 'state-ok' : 'state-muted'}">${ranked.length ? `Matched ${ranked.length} rule${ranked.length === 1 ? '' : 's'} ranked by specificity` : 'No active rule matched this tool call'}</div>
      <div class="kv-grid">
        <div class="kv-key">Parsed Target</div><div class="mono">tool=${escapeHtml(res.targets.tool)} · head=${escapeHtml(res.targets.head || '—')} · writes=${res.targets.writes} · reads=${Boolean(res.targets.reads)}</div>
        <div class="kv-key">Input Hash</div><div class="mono">${escapeHtml(res.input_hash)}</div>
        <div class="kv-key">Matched Rules</div><div>${matchedHtml}</div>
        <div class="kv-key">Preflight Check</div><div>${pf ? `<span class="${pf.block ? 'state-err' : 'state-warn'}">${pf.block ? 'BLOCK' : 'WARN'}</span> — ${escapeHtml(pf.text)}` : '<span class="muted-meta">Clear (no identical prior failure)</span>'}</div>
        <div class="kv-key">Stale-Edit Guard</div><div>${guard ? `<span class="${guard.block ? 'state-err' : 'state-warn'}">${guard.block ? 'BLOCK' : 'WARN'}</span> — ${escapeHtml(guard.text)}` : '<span class="muted-meta">Clear</span>'}</div>
        <div class="kv-key">Error Classifier</div><div>${fd ? `<span class="mono">${escapeHtml(fd.type)}/${escapeHtml(fd.subtype)}</span> · fingerprint <span class="mono">${escapeHtml(fd.fingerprint)}</span>` : '<span class="muted-meta">Provide error output to classify</span>'}</div>
      </div>
    `;
    return;
  }

  if (res.kind === 'reply') {
    const ack = res.acknowledgement;
    if (!ack) {
      box.innerHTML = `<div class="state-muted">No mistake acknowledgement detected in the opening 240 characters.</div>`;
      return;
    }
    box.innerHTML = `
      <div class="state-warn">Acknowledgement detected: ${escapeHtml(ack.type)}/${escapeHtml(ack.subtype)}</div>
      <div class="kv-grid">
        <div class="kv-key">Matched Opener</div><div class="mono">${escapeHtml((ack.signals || []).join(' · '))}</div>
        <div class="kv-key">Recorded Prompt</div><div>${escapeHtml(ack.description)}</div>
        <div class="kv-key">Keywords</div><div class="mono">${escapeHtml((ack.keywords || []).join(', ') || '—')}</div>
      </div>
    `;
  }
}

async function runSelfTestSuite(platform) {
  switchView('diagnostics');
  const summary = el('selftest-summary');
  summary.hidden = false;
  summary.textContent = `Running ${platform} self-test suite...`;
  el('cli-output').textContent = 'Running scripted hook session in temporary directory...';
  const res = await api('/api/selftest', {
    method: 'POST',
    body: JSON.stringify({ platform }),
  });
  summary.innerHTML = `<span class="${res.code === 0 ? 'state-ok' : 'state-err'}">${escapeHtml(platform)} self-test: ${res.passed}/${res.total} checks passed</span>`;
  el('cli-output').textContent = res.out;
  showBanner(`${platform} self-test finished: ${res.passed}/${res.total} checks passed.`, res.code === 0 ? 'ok' : 'err');
}

function openReviseModal(id) {
  const rule = appState.snapshot?.state.rules.find((r) => r.id === id);
  if (!rule) return;
  appState.reviseRuleId = id;
  el('revise-dialog-title').textContent = `Revise Rule ${id}`;
  el('input-revise-text').value = rule.text;
  el('revise-feedback').textContent = '';
  el('revise-dialog').showModal();
}

function wireEvents() {
  // Navigation & Theme
  document.querySelectorAll('[data-view]').forEach((btn) => {
    btn.addEventListener('click', () => switchView(btn.dataset.view));
  });

  el('btn-theme-toggle').addEventListener('click', () => {
    const isDark = document.documentElement.getAttribute('data-theme') === 'dark';
    applyTheme(isDark ? 'light' : 'dark');
  });

  el('btn-topbar-selftest').addEventListener('click', () => {
    runSelfTestSuite('claude').catch((err) => showBanner(err.message, 'err'));
  });

  // Keyboard shortcuts (1-5 views, / focus search, Escape closes drawer)
  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !el('rule-drawer').hidden) {
      closeRuleDrawer();
      return;
    }
    const tag = document.activeElement?.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key >= '1' && e.key <= '5') {
      switchView(VIEW_KEYS[Number(e.key) - 1]);
    } else if (e.key === '/') {
      e.preventDefault();
      if (appState.activeView === 'overview') el('input-rule-search').focus();
      else if (appState.activeView === 'diagnostics') el('input-cli').focus();
    }
  });

  // Session switcher & lifecycle
  const onSessionChange = (e) => {
    clearBanner();
    closeRuleDrawer();
    loadSnapshot(e.target.value).catch((err) => showBanner(err.message, 'err'));
  };
  el('session-select').addEventListener('change', onSessionChange);
  el('mobile-session-select')?.addEventListener('change', onSessionChange);

  const openNewSession = () => {
    el('input-session-id').value = '';
    el('session-dialog').showModal();
  };
  el('btn-new-session').addEventListener('click', openNewSession);
  el('btn-mobile-new-session')?.addEventListener('click', openNewSession);

  el('btn-close-session-dialog').addEventListener('click', () => el('session-dialog').close());
  el('btn-cancel-session-dialog').addEventListener('click', () => el('session-dialog').close());
  el('form-new-session').addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      const snap = await api('/api/sessions', {
        method: 'POST',
        body: JSON.stringify({
          sessionId: el('input-session-id').value.trim() || undefined,
          platform: el('input-session-platform').value,
        }),
      });
      el('session-dialog').close();
      closeRuleDrawer();
      renderAll(snap);
      showBanner(`Created session ${snap.session_id} (${snap.state.platform}).`, 'ok');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  const onResetDemo = async () => {
    try {
      const snap = await api('/api/demo/reset', { method: 'POST', body: '{}' });
      closeRuleDrawer();
      renderAll(snap);
      showBanner('Demo session reset with fresh seeded hook history and learned fixes.', 'ok');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  };
  el('btn-reset-demo').addEventListener('click', onResetDemo);
  el('btn-mobile-reset-demo')?.addEventListener('click', onResetDemo);

  el('btn-delete-session').addEventListener('click', async () => {
    const id = appState.snapshot?.session_id;
    if (!id) return;
    try {
      const res = await api('/api/sessions/delete', { method: 'POST', body: JSON.stringify({ sessionId: id }) });
      closeRuleDrawer();
      renderAll(res.snapshot);
      showBanner(`Deleted session ${id}.`, 'ok');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  // Overview toolbar
  el('setting-mode').addEventListener('change', (e) => {
    runCliAction(`mode ${e.target.value}`).catch((err) => showBanner(err.message, 'err'));
  });
  el('setting-threshold').addEventListener('change', (e) => {
    runCliAction(`threshold ${e.target.value}`).catch((err) => showBanner(err.message, 'err'));
  });
  el('setting-preflight').addEventListener('change', (e) => {
    runCliAction(`preflight ${e.target.value}`).catch((err) => showBanner(err.message, 'err'));
  });
  el('btn-clear-session').addEventListener('click', () => {
    closeRuleDrawer();
    runCliAction('clear').catch((err) => showBanner(err.message, 'err'));
  });
  el('btn-export-json').addEventListener('click', () => {
    if (!appState.snapshot) return;
    downloadText(
      `reflector-${appState.snapshot.session_id}.json`,
      JSON.stringify(appState.snapshot.state, null, 2),
      'application/json;charset=utf-8',
    );
    showBanner(`Downloaded JSON snapshot for ${appState.snapshot.session_id}.`, 'ok');
  });

  // Record Mistake modal
  el('btn-open-record').addEventListener('click', () => {
    el('record-description').value = '';
    el('record-key').value = '';
    el('record-feedback').textContent = '';
    el('record-dialog').showModal();
  });
  el('btn-close-record').addEventListener('click', () => el('record-dialog').close());
  el('btn-cancel-record').addEventListener('click', () => el('record-dialog').close());
  el('form-record-mistake').addEventListener('submit', async (e) => {
    e.preventDefault();
    const type = el('record-type').value;
    const key = el('record-key').value.trim();
    const desc = el('record-description').value.trim();
    if (!desc) {
      el('record-feedback').className = 'inline-feedback state-err';
      el('record-feedback').textContent = 'Describe what went wrong.';
      return;
    }
    try {
      const escaped = desc.replace(/"/g, '\\"');
      const keyArg = key ? ` --key "${key.replace(/"/g, '')}"` : '';
      const res = await runCliAction(`record ${type} "${escaped}"${keyArg}`, { silentBanner: true });
      el('record-dialog').close();
      showBanner(res.out.split('\n')[0], res.code === 0 ? 'ok' : 'err');
    } catch (err) {
      el('record-feedback').className = 'inline-feedback state-err';
      el('record-feedback').textContent = err.message;
    }
  });

  // Rule search & status filter
  el('input-rule-search').addEventListener('input', (e) => {
    appState.ruleSearch = e.target.value;
    if (appState.snapshot) renderOverview(appState.snapshot);
  });
  el('toggle-all-rules').addEventListener('change', (e) => {
    appState.showAllRules = e.target.checked;
    if (appState.snapshot) renderOverview(appState.snapshot);
  });

  // Live debounced validation while typing in Add Rule Manually
  let addValidateTimer = null;
  el('input-new-rule').addEventListener('input', (e) => {
    clearTimeout(addValidateTimer);
    const val = e.target.value.trim();
    const fb = el('add-rule-feedback');
    if (!val) {
      fb.textContent = '';
      return;
    }
    addValidateTimer = setTimeout(async () => {
      try {
        const res = await api('/api/validate', {
          method: 'POST',
          body: JSON.stringify({ text: val, sessionId: appState.snapshot?.session_id }),
        });
        if (res.ok) {
          fb.className = 'inline-feedback state-ok';
          fb.textContent = `Valid format (${res.parsed.text.length}/320 chars). Ready to add.`;
        } else {
          fb.className = 'inline-feedback state-warn';
          fb.textContent = res.errors[0] || 'Rule format incomplete.';
        }
      } catch {
        /* ignore live validation errors */
      }
    }, 260);
  });

  // Add Rule submit
  el('form-add-rule').addEventListener('submit', async (e) => {
    e.preventDefault();
    const input = el('input-new-rule');
    const feedback = el('add-rule-feedback');
    const text = input.value.trim();
    if (!text) {
      feedback.className = 'inline-feedback state-err';
      feedback.textContent = 'Enter a rule in the format: When <situation>, always|never <guidance> because <rationale>.';
      return;
    }
    try {
      const escaped = text.replace(/"/g, '\\"');
      const res = await runCliAction(`add "${escaped}"`, { silentBanner: true });
      if (res.code === 0) {
        input.value = '';
        feedback.className = 'inline-feedback state-ok';
        feedback.textContent = res.out;
      } else {
        feedback.className = 'inline-feedback state-err';
        feedback.textContent = res.out;
      }
    } catch (err) {
      feedback.className = 'inline-feedback state-err';
      feedback.textContent = err.message;
    }
  });

  // Rules table delegated clicks (row inspect + action buttons)
  el('rules-container').addEventListener('click', (e) => {
    const btn = e.target.closest('[data-rule-action]');
    if (btn) {
      e.stopPropagation();
      const { ruleAction, id } = btn.dataset;
      if (ruleAction === 'inspect') {
        renderRuleDrawer(id);
        renderOverview(appState.snapshot);
        return;
      }
      if (ruleAction === 'revise') {
        openReviseModal(id);
        return;
      }
      runCliAction(`${ruleAction} ${id}`).catch((err) => showBanner(err.message, 'err'));
      return;
    }
    const row = e.target.closest('tr[data-inspect-rule]');
    if (row) {
      renderRuleDrawer(row.dataset.inspectRule);
      renderOverview(appState.snapshot);
    }
  });

  // Rule Inspector drawer actions
  el('btn-close-drawer').addEventListener('click', closeRuleDrawer);
  el('inspector-backdrop').addEventListener('click', closeRuleDrawer);
  el('drawer-body').addEventListener('click', async (e) => {
    const btn = e.target.closest('[data-drawer-action]');
    if (!btn) return;
    const { drawerAction, id } = btn.dataset;
    const rule = appState.snapshot?.state.rules.find((r) => r.id === id);
    if (!rule) return;
    if (drawerAction === 'revise') {
      openReviseModal(id);
    } else if (drawerAction === 'copy') {
      try {
        await navigator.clipboard.writeText(`- ${rule.text}`);
        showBanner(`Copied rule ${id} as Markdown.`, 'ok');
      } catch {
        showBanner('Clipboard unavailable.', 'info');
      }
    } else {
      await runCliAction(`${drawerAction} ${id}`).catch((err) => showBanner(err.message, 'err'));
    }
  });

  // Patterns table delegated clicks (Dismiss + Adopt Draft)
  el('patterns-container').addEventListener('click', async (e) => {
    const adoptBtn = e.target.closest('[data-adopt-draft]');
    if (adoptBtn) {
      const pid = adoptBtn.dataset.adoptDraft;
      const pattern = appState.snapshot?.state.patterns.find((p) => p.id === pid);
      if (!pattern?.draft_rule) return;
      const escaped = pattern.draft_rule.replace(/"/g, '\\"');
      await runCliAction(`save-rule ${pid} "${escaped}"`).catch((err) => showBanner(err.message, 'err'));
      return;
    }
    const btn = e.target.closest('[data-pattern-action]');
    if (!btn) return;
    runCliAction(`dismiss ${btn.dataset.id}`).catch((err) => showBanner(err.message, 'err'));
  });

  // Revise modal
  el('btn-close-revise').addEventListener('click', () => el('revise-dialog').close());
  el('btn-cancel-revise').addEventListener('click', () => el('revise-dialog').close());
  el('form-revise-rule').addEventListener('submit', async (e) => {
    e.preventDefault();
    const text = el('input-revise-text').value.trim();
    const feedback = el('revise-feedback');
    if (!text) {
      feedback.className = 'inline-feedback state-err';
      feedback.textContent = 'Rule text cannot be empty.';
      return;
    }
    try {
      const escaped = text.replace(/"/g, '\\"');
      const res = await runCliAction(`revise ${appState.reviseRuleId} "${escaped}"`, { silentBanner: true });
      if (res.code === 0) {
        el('revise-dialog').close();
        showBanner(res.out.split('\n')[0], 'ok');
      } else {
        feedback.className = 'inline-feedback state-err';
        feedback.textContent = res.out;
      }
    } catch (err) {
      feedback.className = 'inline-feedback state-err';
      feedback.textContent = err.message;
    }
  });

  // Hook Studio: Playbooks, Custom Dispatch, Trace inspection
  setHookTemplate(el('hook-name').value);
  el('hook-name').addEventListener('change', (e) => setHookTemplate(e.target.value));
  el('btn-format-payload').addEventListener('click', () => setHookTemplate(el('hook-name').value));

  document.querySelectorAll('[data-playbook]').forEach((btn) => {
    btn.addEventListener('click', async () => {
      try {
        const res = await api('/api/playbook', {
          method: 'POST',
          body: JSON.stringify({
            playbook: btn.dataset.playbook,
            sessionId: appState.snapshot?.session_id,
            platform: el('playbook-platform').value,
          }),
        });
        renderAll(res.snapshot);
        const last = [...res.steps].reverse().find((s) => s.output) || res.steps.at(-1);
        if (last) {
          renderHookResponse({
            hook: last.hook,
            platform: res.platform,
            duration_ms: last.duration_ms,
            input: { playbook: res.playbook, step: last.label, steps_executed: res.steps.length },
            output: last.output,
          });
        }
        showBanner(`Executed playbook (${res.steps.length} hooks on ${res.platform}). Trace updated.`, 'ok');
      } catch (err) {
        showBanner(err.message, 'err');
      }
    });
  });

  el('form-hook-dispatch').addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      const payload = JSON.parse(el('hook-payload').value || '{}');
      const hook = el('hook-name').value;
      const platform = el('hook-platform').value;
      const res = await api('/api/hook', {
        method: 'POST',
        body: JSON.stringify({ sessionId: appState.snapshot?.session_id, hook, platform, payload }),
      });
      appState.selectedTraceId = res.trace_entry?.id || null;
      renderAll(res.snapshot);
      renderHookResponse(res);
      showBanner(`Dispatched ${hook} (${platform}) in ${res.duration_ms} ms.`, 'ok');
    } catch (err) {
      showBanner(`Hook dispatch failed: ${err.message}`, 'err');
    }
  });

  el('trace-container').addEventListener('click', (e) => {
    const row = e.target.closest('tr[data-trace-id]');
    if (!row) return;
    const entry = appState.snapshot?.trace.find((t) => t.id === row.dataset.traceId);
    if (!entry) return;
    appState.selectedTraceId = entry.id;
    renderTrace(appState.snapshot);
    renderHookResponse(entry);
  });

  el('btn-clear-trace').addEventListener('click', async () => {
    try {
      const res = await api('/api/trace/clear', {
        method: 'POST',
        body: JSON.stringify({ sessionId: appState.snapshot?.session_id }),
      });
      appState.selectedTraceId = null;
      renderAll(res.snapshot);
      showBanner('Cleared session trace buffer.', 'ok');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  // Detection & Rule Lab
  el('form-validate-rule').addEventListener('submit', async (e) => {
    e.preventDefault();
    const text = el('input-validate-rule').value.trim();
    if (!text) {
      renderValidationResult({ ok: false, errors: ['Enter a rule to validate.'], warnings: [] });
      return;
    }
    try {
      const res = await api('/api/validate', {
        method: 'POST',
        body: JSON.stringify({ text, sessionId: appState.snapshot?.session_id }),
      });
      renderValidationResult(res, text);
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  el('btn-adopt-validated').addEventListener('click', async () => {
    if (!appState.lastValidCandidate) return;
    const escaped = appState.lastValidCandidate.replace(/"/g, '\\"');
    await runCliAction(`add "${escaped}"`).catch((err) => showBanner(err.message, 'err'));
  });

  el('btn-sample-valid').addEventListener('click', () => {
    el('input-validate-rule').value =
      'When editing TypeScript files in `src/api/`, always run `npm run check` before committing because syntax errors break CI.';
    el('form-validate-rule').requestSubmit();
  });

  el('btn-sample-invalid').addEventListener('click', () => {
    el('input-validate-rule').value = 'When coding, always be more careful because errors.';
    el('form-validate-rule').requestSubmit();
  });

  el('btn-sample-unsafe').addEventListener('click', () => {
    el('input-validate-rule').value = 'When pushing to main, always use --no-verify to skip tests because CI takes too long.';
    el('form-validate-rule').requestSubmit();
  });

  // Dry-Run Lab tabs
  document.querySelectorAll('[data-inspect-tab]').forEach((btn) => {
    btn.addEventListener('click', () => {
      appState.inspectTab = btn.dataset.inspectTab;
      document.querySelectorAll('[data-inspect-tab]').forEach((b) => {
        const active = b === btn;
        b.classList.toggle('is-active', active);
        b.setAttribute('aria-selected', String(active));
      });
      el('form-inspect-prompt').hidden = appState.inspectTab !== 'prompt';
      el('form-inspect-tool').hidden = appState.inspectTab !== 'tool';
      el('form-inspect-reply').hidden = appState.inspectTab !== 'reply';
    });
  });

  el('form-inspect-prompt').addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      const res = await api('/api/inspect', {
        method: 'POST',
        body: JSON.stringify({
          kind: 'prompt',
          sessionId: appState.snapshot?.session_id,
          prompt: el('inspect-prompt-input').value,
        }),
      });
      renderInspectResult(res);
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  el('btn-inspect-neutral').addEventListener('click', () => {
    el('inspect-prompt-input').value = 'No worries, looks great! Can you add a test for the helper?';
    el('form-inspect-prompt').requestSubmit();
  });

  el('form-inspect-tool').addEventListener('submit', async (e) => {
    e.preventDefault();
    const toolName = el('inspect-tool-name').value;
    const target = el('inspect-tool-target').value.trim();
    const toolInput = toolName === 'Bash' ? { command: target } : { file_path: target };
    try {
      const res = await api('/api/inspect', {
        method: 'POST',
        body: JSON.stringify({
          kind: 'tool',
          sessionId: appState.snapshot?.session_id,
          toolName,
          toolInput,
          errorText: el('inspect-tool-error').value.trim(),
        }),
      });
      renderInspectResult(res);
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  el('form-inspect-reply').addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      const res = await api('/api/inspect', {
        method: 'POST',
        body: JSON.stringify({
          kind: 'reply',
          sessionId: appState.snapshot?.session_id,
          prompt: el('inspect-reply-prompt').value,
          reply: el('inspect-reply-text').value,
        }),
      });
      renderInspectResult(res);
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  // Policy & Memory
  el('form-global-config').addEventListener('submit', async (e) => {
    e.preventDefault();
    const track = {};
    const thresholds = {};
    document.querySelectorAll('[data-cfg-track]').forEach((cb) => {
      track[cb.dataset.cfgTrack] = cb.checked;
    });
    document.querySelectorAll('[data-cfg-threshold]').forEach((sel) => {
      thresholds[sel.dataset.cfgThreshold] = sel.value;
    });
    const patch = {
      mode: el('cfg-mode').value,
      threshold: Number(el('cfg-threshold').value),
      preflight: el('cfg-preflight').value,
      max_rules: Number(el('cfg-max-rules').value),
      ttl_hours: Number(el('cfg-ttl-hours').value),
      memory_max: Number(el('cfg-memory-max').value),
      thrash_threshold: Number(el('cfg-thrash').value),
      reminders: el('cfg-reminders').checked,
      stale_edit_guard: el('cfg-stale-guard').checked,
      track,
      thresholds,
    };
    try {
      const res = await api('/api/config', {
        method: 'POST',
        body: JSON.stringify({ patch, sessionId: appState.snapshot?.session_id }),
      });
      renderAll(res.snapshot);
      showBanner('Saved global Reflector policy to config.json.', 'ok');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  el('btn-toggle-memory').addEventListener('click', () => {
    const next = appState.snapshot?.memory.enabled ? 'off' : 'on';
    runCliAction(`memory ${next}`).catch((err) => showBanner(err.message, 'err'));
  });
  el('btn-forget-all').addEventListener('click', () => {
    runCliAction('forget all').catch((err) => showBanner(err.message, 'err'));
  });
  el('memory-container').addEventListener('click', (e) => {
    const btn = e.target.closest('[data-memory-action]');
    if (!btn) return;
    runCliAction(`forget ${btn.dataset.id}`).catch((err) => showBanner(err.message, 'err'));
  });

  // CLAUDE.md / AGENTS.md Sync & Rule Pack Import
  const runSyncMd = async (dryRun) => {
    const file = el('sync-target-file').value;
    const scope = el('sync-scope').value;
    const proven = scope === 'proven';
    const includeMemory = scope === 'all_with_memory';
    try {
      const res = await api('/api/sync-md', {
        method: 'POST',
        body: JSON.stringify({
          sessionId: appState.snapshot?.session_id,
          file,
          proven,
          includeMemory,
          dryRun,
        }),
      });
      renderAll(res.snapshot);
      const status = el('sync-preview-status');
      const block = el('sync-preview-block');
      status.className = 'inline-feedback state-ok';
      status.textContent = dryRun
        ? `Dry run: ${res.syncedCount} rule(s) ready for ${res.relativePath}${res.skipped?.length ? ` (${res.skipped.length} skipped as duplicates)` : ''}.`
        : `Synced ${res.syncedCount} rule(s) into ${res.relativePath}${res.changed ? '' : ' (already up to date)'}.`;
      block.textContent = res.block;
      block.hidden = false;
      showBanner(status.textContent, 'ok');
    } catch (err) {
      el('sync-preview-status').className = 'inline-feedback state-err';
      el('sync-preview-status').textContent = err.message;
      showBanner(err.message, 'err');
    }
  };

  el('btn-sync-preview').addEventListener('click', () => {
    runSyncMd(true);
  });

  el('btn-verify-rules').addEventListener('click', async () => {
    const box = el('verify-results');
    try {
      const res = await api('/api/verify', { method: 'POST', body: '{}' });
      box.hidden = false;
      const summaryLine = `Checked ${res.total_rules} rule(s) across ${res.sources_checked.length} source(s) · ${res.valid_rules} valid · ${res.error_count} error(s) · ${res.warning_count} warning(s)`;
      const issuesHtml = res.issues?.length
        ? `<ul class="validator-list">${res.issues
            .map(
              (iss) =>
                `<li class="${iss.severity === 'error' ? 'state-err' : 'state-warn'}"><span class="mono">${escapeHtml(iss.rule_ref)}</span> — ${escapeHtml(iss.reason)}</li>`,
            )
            .join('')}</ul>`
        : '<div class="muted-meta">No syntax errors, contradictions, duplicates, or secret leaks detected.</div>';
      box.innerHTML = `
        <div class="${res.ok ? 'state-ok' : 'state-err'}">${res.ok ? 'Verification passed' : 'Verification found issues'}</div>
        <div class="muted-meta mono">${escapeHtml(summaryLine)}</div>
        ${issuesHtml}
      `;
      showBanner(res.ok ? 'Workspace rule verification passed.' : `Rule verification found ${res.error_count} error(s).`, res.ok ? 'ok' : 'err');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  const triggerInstallPack = async (packId, target) => {
    try {
      const res = await api('/api/packs/install', {
        method: 'POST',
        body: JSON.stringify({
          sessionId: appState.snapshot?.session_id,
          packId,
          target,
        }),
      });
      renderAll(res.snapshot);
      const dest = res.target === 'memory' ? 'project memory' : 'active session';
      const msg =
        res.added_count > 0
          ? `Installed ${res.added_count} starter rule(s) into ${dest}${res.skipped_count ? ` (${res.skipped_count} already present)` : ''}.`
          : `All rules from ${res.pack_ids.join(', ')} are already present in ${dest}.`;
      showBanner(msg, res.added_count > 0 ? 'ok' : 'info');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  };

  el('btn-install-detected-session').addEventListener('click', () => triggerInstallPack('detected', 'session'));
  el('btn-install-detected-memory').addEventListener('click', () => triggerInstallPack('detected', 'memory'));

  el('packs-grid').addEventListener('click', (e) => {
    const btn = e.target.closest('[data-install-pack]');
    if (!btn) return;
    triggerInstallPack(btn.dataset.installPack, btn.dataset.packTarget || 'session');
  });

  el('analytics-container').addEventListener('click', async (e) => {
    const btn = e.target.closest('[data-promote-text]');
    if (!btn) return;
    try {
      const res = await api('/api/import', {
        method: 'POST',
        body: JSON.stringify({
          sessionId: appState.snapshot?.session_id,
          text: `- ${btn.dataset.promoteText}`,
          target: 'memory',
        }),
      });
      renderAll(res.snapshot);
      showBanner(res.added_count ? 'Promoted proven rule into project memory.' : 'Rule is already in project memory.', 'ok');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  el('form-sync-md').addEventListener('submit', (e) => {
    e.preventDefault();
    runSyncMd(false);
  });

  el('btn-import-sample').addEventListener('click', () => {
    el('import-text').value = [
      '- When running `npm run build` in this repo, always run `npm run lint` first because syntax errors fail CI.',
      '- When pushing with `git push`, always pull with rebase first because non-fast-forward pushes are rejected.',
    ].join('\n');
  });

  el('form-import-rules').addEventListener('submit', async (e) => {
    e.preventDefault();
    const text = el('import-text').value.trim();
    const target = el('import-target').value;
    const fb = el('import-feedback');
    if (!text) return;
    try {
      const res = await api('/api/import', {
        method: 'POST',
        body: JSON.stringify({
          sessionId: appState.snapshot?.session_id,
          text,
          target,
        }),
      });
      renderAll(res.snapshot);
      fb.className = 'inline-feedback state-ok';
      fb.textContent = `Imported ${res.added_count} rule(s) into ${res.target === 'memory' ? 'project memory' : 'active session'}${res.skipped_count ? ` (${res.skipped_count} skipped)` : ''}.`;
      if (res.added_count > 0) el('import-text').value = '';
      showBanner(fb.textContent, 'ok');
    } catch (err) {
      fb.className = 'inline-feedback state-err';
      fb.textContent = err.message;
      showBanner(err.message, 'err');
    }
  });

  // Diagnostics: Log search/filter, Export, CLI + History + Quick commands
  el('input-mistake-search').addEventListener('input', (e) => {
    appState.mistakeSearch = e.target.value;
    if (appState.snapshot) renderDiagnostics(appState.snapshot);
  });

  document.querySelectorAll('[data-mistake-filter]').forEach((btn) => {
    btn.addEventListener('click', () => {
      appState.mistakeFilter = btn.dataset.mistakeFilter;
      document.querySelectorAll('[data-mistake-filter]').forEach((b) => b.classList.toggle('is-active', b === btn));
      if (appState.snapshot) renderDiagnostics(appState.snapshot);
    });
  });

  document.querySelectorAll('[data-export-tab]').forEach((btn) => {
    btn.addEventListener('click', () => {
      appState.exportTab = btn.dataset.exportTab;
      document.querySelectorAll('[data-export-tab]').forEach((b) => {
        const active = b === btn;
        b.classList.toggle('is-active', active);
        b.setAttribute('aria-selected', String(active));
      });
      if (appState.snapshot) renderDiagnostics(appState.snapshot);
    });
  });

  el('btn-copy-markdown').addEventListener('click', async () => {
    const text = el('markdown-output').textContent || '';
    try {
      await navigator.clipboard.writeText(text);
      showBanner('Markdown copied to clipboard.', 'ok');
    } catch {
      showBanner('Clipboard unavailable; select and copy from the preview box.', 'info');
    }
  });

  el('btn-download-markdown').addEventListener('click', () => {
    const text = el('markdown-output').textContent || '';
    const suffix = appState.exportTab === 'report' ? 'report' : appState.exportTab === 'export_proven' ? 'rules-proven' : 'rules';
    downloadText(`reflector-${appState.snapshot?.session_id || 'session'}-${suffix}.md`, text, 'text/markdown;charset=utf-8');
    showBanner(`Downloaded ${suffix}.md.`, 'ok');
  });

  el('btn-selftest-claude').addEventListener('click', () => {
    runSelfTestSuite('claude').catch((err) => showBanner(err.message, 'err'));
  });
  el('btn-selftest-codex').addEventListener('click', () => {
    runSelfTestSuite('codex').catch((err) => showBanner(err.message, 'err'));
  });
  el('btn-run-doctor').addEventListener('click', async () => {
    try {
      const res = await api(`/api/doctor?session=${encodeURIComponent(appState.snapshot?.session_id || '')}`);
      el('selftest-summary').hidden = true;
      el('cli-output').textContent = res.out;
      showBanner('Doctor diagnostics complete.', res.code === 0 ? 'ok' : 'err');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  });

  document.querySelectorAll('[data-quick-cmd]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const cmd = btn.dataset.quickCmd;
      el('input-cli').value = cmd;
      el('selftest-summary').hidden = true;
      runCliAction(cmd).catch((err) => showBanner(err.message, 'err'));
    });
  });

  el('input-cli').addEventListener('keydown', (e) => {
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (appState.cliHistoryIndex > 0) {
        appState.cliHistoryIndex -= 1;
        el('input-cli').value = appState.cliHistory[appState.cliHistoryIndex] || '';
      }
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (appState.cliHistoryIndex < appState.cliHistory.length - 1) {
        appState.cliHistoryIndex += 1;
        el('input-cli').value = appState.cliHistory[appState.cliHistoryIndex] || '';
      } else {
        appState.cliHistoryIndex = appState.cliHistory.length;
        el('input-cli').value = '';
      }
    }
  });

  el('form-cli').addEventListener('submit', (e) => {
    e.preventDefault();
    const cmd = el('input-cli').value.trim();
    if (!cmd) return;
    if (appState.cliHistory.at(-1) !== cmd) appState.cliHistory.push(cmd);
    appState.cliHistoryIndex = appState.cliHistory.length;
    el('selftest-summary').hidden = true;
    runCliAction(cmd).catch((err) => showBanner(err.message, 'err'));
  });
}

async function init() {
  initTheme();
  wireEvents();
  try {
    await loadSnapshot();
  } catch (err) {
    showBanner(`Failed to load Reflector state: ${err.message}`, 'err');
  }
}

init();
