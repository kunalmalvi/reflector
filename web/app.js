// Reflector Workbench client application (ES module, zero external runtime dependencies).

const VIEW_TITLES = {
  overview: 'Overview & Rules',
  simulator: 'Hook Simulator',
  validator: 'Validator & Memory',
  diagnostics: 'Log, Report & CLI',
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
    prompt: "No, I already told you to use tabs instead of spaces in this project.",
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
  mistakeFilter: 'all',
  exportTab: 'report',
  reviseRuleId: null,
  simCounter: 10,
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
  const banner = el('feedback-banner');
  banner.hidden = true;
}

function switchView(view) {
  if (!VIEW_TITLES[view]) return;
  appState.activeView = view;
  el('topbar-title').textContent = VIEW_TITLES[view];

  for (const key of Object.keys(VIEW_TITLES)) {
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

  el('kpi-turns').textContent = String(summary.turns);
  el('kpi-calls').textContent = String(summary.tool_calls);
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

  // Rules table
  const rulesContainer = el('rules-container');
  const visibleRules = state.rules.filter((r) => appState.showAllRules || ['active', 'proposed'].includes(r.status));
  if (!visibleRules.length) {
    rulesContainer.innerHTML = `<div class="empty-state">No active or proposed rules in this session yet. Add one below or trigger repeated failures in Hook Simulator.</div>`;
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
                const actions = [];
                if (r.status === 'proposed') {
                  actions.push(`<button type="button" class="btn-link" data-rule-action="approve" data-id="${escapeHtml(r.id)}" aria-label="Approve rule ${escapeHtml(r.id)}">Approve</button>`);
                  actions.push(`<button type="button" class="btn-link-danger" data-rule-action="reject" data-id="${escapeHtml(r.id)}" aria-label="Reject rule ${escapeHtml(r.id)}">Reject</button>`);
                }
                if (['active', 'proposed'].includes(r.status)) {
                  actions.push(`<button type="button" class="btn-link" data-rule-action="revise" data-id="${escapeHtml(r.id)}" aria-label="Revise rule ${escapeHtml(r.id)}">Revise</button>`);
                }
                if (r.status === 'active' && !r.memory_id) {
                  actions.push(`<button type="button" class="btn-link" data-rule-action="remember" data-id="${escapeHtml(r.id)}" aria-label="Remember rule ${escapeHtml(r.id)} for project">Remember</button>`);
                }
                if (r.status !== 'removed') {
                  actions.push(`<button type="button" class="btn-link-danger" data-rule-action="remove" data-id="${escapeHtml(r.id)}" aria-label="Remove rule ${escapeHtml(r.id)}">Remove</button>`);
                }
                return `
                  <tr>
                    <td class="mono">${escapeHtml(r.id)}</td>
                    <td>
                      <div class="rule-text">${escapeHtml(r.text)}</div>
                      <div class="row-meta">${escapeHtml(sourceText)}${escapeHtml(memoryNote)}</div>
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
    patternsContainer.innerHTML = `<div class="empty-state">No mistake patterns tracked yet. Dispatch tool failures or user corrections in Hook Simulator to observe grouping.</div>`;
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
              <th>Latest Mistake</th>
              <th class="col-actions">Action</th>
            </tr>
          </thead>
          <tbody>
            ${state.patterns
              .map((p) => {
                const statusCls =
                  p.status === 'pending'
                    ? 'state-warn'
                    : p.status === 'ruled'
                      ? 'state-ok'
                      : p.status === 'dismissed'
                        ? 'state-muted'
                        : 'state-muted';
                const statusLabel = p.rule_id ? `Ruled (${p.rule_id})` : p.status;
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
                    <td>${escapeHtml(p.last_description || '—')}</td>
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
}

function renderMemory(snap) {
  const { memory } = snap;
  el('memory-meta-line').textContent = `Project memory is ${memory.enabled ? 'on' : 'off'} · Root: ${memory.project_root} · ${memory.rules.length} remembered rule${memory.rules.length === 1 ? '' : 's'}`;
  el('btn-toggle-memory').textContent = memory.enabled ? 'Disable Memory' : 'Enable Memory';

  const container = el('memory-container');
  if (!memory.rules.length) {
    container.innerHTML = `<div class="empty-state">No rules remembered for this project yet. Click "Remember" on an active session rule or enable Project Memory so proven rules are kept automatically.</div>`;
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
}

function renderDiagnostics(snap) {
  const { state } = snap;
  const filtered = state.mistakes.filter((m) => appState.mistakeFilter === 'all' || m.type === appState.mistakeFilter);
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
                    <td>${escapeHtml(m.description)}</td>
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
  renderMemory(snap);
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

function renderHookResponse(res) {
  el('hook-output-meta').textContent = `${res.hook} · ${res.platform} · session ${res.input.session_id}`;
  const preview = el('hook-context-preview');
  const additional = res.output?.hookSpecificOutput?.additionalContext || '';
  const sysMsg = res.output?.systemMessage || '';
  const reason = res.output?.reason || res.output?.hookSpecificOutput?.permissionDecisionReason || '';
  const summaryParts = [];
  if (sysMsg) summaryParts.push(`System message: ${sysMsg}`);
  if (additional) summaryParts.push(`Injected context:\n${additional}`);
  if (reason) summaryParts.push(`Decision (${res.output.decision || res.output.hookSpecificOutput?.permissionDecision}):\n${reason}`);

  if (summaryParts.length) {
    preview.textContent = summaryParts.join('\n\n');
    preview.hidden = false;
  } else {
    preview.hidden = true;
  }
  el('hook-output-json').textContent = JSON.stringify(res.output, null, 2);
}

async function dispatchSingleHook(hook, platform, payload) {
  const res = await api('/api/hook', {
    method: 'POST',
    body: JSON.stringify({
      sessionId: appState.snapshot?.session_id,
      hook,
      platform,
      payload,
    }),
  });
  renderAll(res.snapshot);
  renderHookResponse(res);
  return res;
}

function setHookTemplate(hookName) {
  const tpl = HOOK_TEMPLATES[hookName] || {};
  el('hook-payload').value = JSON.stringify(tpl, null, 2);
}

async function runPreset(preset) {
  clearBanner();
  const id = `sim-${++appState.simCounter}`;
  if (preset === 'edit-fail') {
    await dispatchSingleHook('pre-tool', 'claude', {
      tool_name: 'Edit',
      tool_use_id: id,
      tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
    });
    const res = await dispatchSingleHook('post-tool', 'claude', {
      hook_event_name: 'PostToolUseFailure',
      tool_name: 'Edit',
      tool_use_id: id,
      tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
      error: 'String to replace not found in file src/routes.ts',
    });
    showBanner(`Dispatched Edit failure (${id}). Session now has ${res.snapshot.summary.mistakes} mistakes.`, 'ok');
  } else if (preset === 'save-edit-rule') {
    const res = await dispatchSingleHook('stop', 'claude', {
      stop_hook_active: false,
      last_assistant_message:
        'I noticed I made this mistake 3 times. Adding rule [p2]: "When editing a file with Edit, always Read the file first and copy old_string from that output because edits from memory failed with String to replace not found."',
    });
    showBanner(res.output?.systemMessage || 'Dispatched Stop hook.', 'ok');
  } else if (preset === 'user-correction') {
    const res = await dispatchSingleHook('user-prompt', 'claude', {
      prompt: 'No, I already told you to use tabs instead of spaces in this project.',
    });
    showBanner(`Dispatched user correction prompt. Mistakes logged: ${res.snapshot.summary.mistakes}.`, 'ok');
  } else if (preset === 'preflight-retry') {
    const res = await dispatchSingleHook('pre-tool', 'claude', {
      tool_name: 'Edit',
      tool_use_id: id,
      tool_input: { file_path: 'src/routes.ts', old_string: 'app.get("/health")' },
    });
    showBanner(res.output ? 'Preflight hook returned a warning before executing the tool call.' : 'No prior matching failure found to flag.', 'ok');
  }
}

function renderValidationResult(res) {
  const box = el('validator-results');
  box.hidden = false;
  const statusHtml = res.ok
    ? `<div class="state-ok">Valid rule</div>`
    : `<div class="state-err">Invalid rule</div>`;
  const errorsHtml = res.errors?.length
    ? `<ul class="validator-list">${res.errors.map((e) => `<li class="state-err">${escapeHtml(e)}</li>`).join('')}</ul>`
    : '';
  const warningsHtml = res.warnings?.length
    ? `<ul class="validator-list">${res.warnings.map((w) => `<li class="state-warn">${escapeHtml(w)}</li>`).join('')}</ul>`
    : '';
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

function wireEvents() {
  // Navigation
  document.querySelectorAll('[data-view]').forEach((btn) => {
    btn.addEventListener('click', () => switchView(btn.dataset.view));
  });

  el('btn-topbar-selftest').addEventListener('click', () => {
    runSelfTestSuite('claude').catch((err) => showBanner(err.message, 'err'));
  });

  // Session switcher & lifecycle
  const onSessionChange = (e) => {
    clearBanner();
    loadSnapshot(e.target.value).catch((err) => showBanner(err.message, 'err'));
  };
  el('session-select').addEventListener('change', onSessionChange);
  el('mobile-session-select')?.addEventListener('change', onSessionChange);

  const onNewSession = async () => {
    try {
      const snap = await api('/api/sessions', { method: 'POST', body: JSON.stringify({ platform: 'claude' }) });
      renderAll(snap);
      showBanner(`Created new session ${snap.session_id}.`, 'ok');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  };
  el('btn-new-session').addEventListener('click', onNewSession);
  el('btn-mobile-new-session')?.addEventListener('click', onNewSession);

  const onResetDemo = async () => {
    try {
      const snap = await api('/api/demo/reset', { method: 'POST', body: '{}' });
      renderAll(snap);
      showBanner('Demo session reset with fresh seeded hook history.', 'ok');
    } catch (err) {
      showBanner(err.message, 'err');
    }
  };
  el('btn-reset-demo').addEventListener('click', onResetDemo);
  el('btn-mobile-reset-demo')?.addEventListener('click', onResetDemo);

  // Session settings toolbar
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
    runCliAction('clear').catch((err) => showBanner(err.message, 'err'));
  });

  el('toggle-all-rules').addEventListener('change', (e) => {
    appState.showAllRules = e.target.checked;
    if (appState.snapshot) renderOverview(appState.snapshot);
  });

  // Add Rule form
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

  // Delegated actions for rules, patterns, memory
  el('rules-container').addEventListener('click', (e) => {
    const btn = e.target.closest('[data-rule-action]');
    if (!btn) return;
    const { ruleAction, id } = btn.dataset;
    if (ruleAction === 'revise') {
      const rule = appState.snapshot?.state.rules.find((r) => r.id === id);
      if (!rule) return;
      appState.reviseRuleId = id;
      el('revise-dialog-title').textContent = `Revise Rule ${id}`;
      el('input-revise-text').value = rule.text;
      el('revise-feedback').textContent = '';
      el('revise-dialog').showModal();
      return;
    }
    runCliAction(`${ruleAction} ${id}`).catch((err) => showBanner(err.message, 'err'));
  });

  el('patterns-container').addEventListener('click', (e) => {
    const btn = e.target.closest('[data-pattern-action]');
    if (!btn) return;
    runCliAction(`dismiss ${btn.dataset.id}`).catch((err) => showBanner(err.message, 'err'));
  });

  el('memory-container').addEventListener('click', (e) => {
    const btn = e.target.closest('[data-memory-action]');
    if (!btn) return;
    runCliAction(`forget ${btn.dataset.id}`).catch((err) => showBanner(err.message, 'err'));
  });

  // Revise dialog
  const closeRevise = () => el('revise-dialog').close();
  el('btn-close-revise').addEventListener('click', closeRevise);
  el('btn-cancel-revise').addEventListener('click', closeRevise);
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
        closeRevise();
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

  // Hook simulator
  setHookTemplate(el('hook-name').value);
  el('hook-name').addEventListener('change', (e) => setHookTemplate(e.target.value));
  el('btn-format-payload').addEventListener('click', () => setHookTemplate(el('hook-name').value));

  document.querySelectorAll('[data-preset]').forEach((btn) => {
    btn.addEventListener('click', () => {
      runPreset(btn.dataset.preset).catch((err) => showBanner(err.message, 'err'));
    });
  });

  el('form-hook-dispatch').addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      const payload = JSON.parse(el('hook-payload').value || '{}');
      const hook = el('hook-name').value;
      const platform = el('hook-platform').value;
      await dispatchSingleHook(hook, platform, payload);
      showBanner(`Dispatched ${hook} (${platform}).`, 'ok');
    } catch (err) {
      showBanner(`Hook dispatch failed: ${err.message}`, 'err');
    }
  });

  // Rule validator & Memory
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
      renderValidationResult(res);
    } catch (err) {
      showBanner(err.message, 'err');
    }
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

  el('btn-toggle-memory').addEventListener('click', () => {
    const next = appState.snapshot?.memory.enabled ? 'off' : 'on';
    runCliAction(`memory ${next}`).catch((err) => showBanner(err.message, 'err'));
  });

  el('btn-forget-all').addEventListener('click', () => {
    runCliAction('forget all').catch((err) => showBanner(err.message, 'err'));
  });

  // Diagnostics: mistake filter, export tabs, CLI & selftest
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

  el('form-cli').addEventListener('submit', (e) => {
    e.preventDefault();
    const cmd = el('input-cli').value.trim();
    if (!cmd) return;
    el('selftest-summary').hidden = true;
    runCliAction(cmd).catch((err) => showBanner(err.message, 'err'));
  });
}

async function init() {
  wireEvents();
  try {
    await loadSnapshot();
  } catch (err) {
    showBanner(`Failed to load Reflector state: ${err.message}`, 'err');
  }
}

init();
