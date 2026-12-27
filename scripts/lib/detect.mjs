// Mistake detection: tool failures (from hook payloads) and user corrections (from prompts).
// Everything here is deterministic and runs in a few milliseconds inside a hook.

import { clip, fingerprintError, firstErrorLine, oneLine, redact, tokenize, truncate } from './util.mjs';

// ---------------------------------------------------------------- tool failures

const RUN_COMMANDS = new Set([
  'python', 'python3', 'py', 'node', 'deno', 'bun', 'ruby', 'php', 'perl', 'java', 'javac', 'kotlinc', 'scala',
  'dotnet', 'swift', 'swiftc', 'go', 'cargo', 'rustc', 'gcc', 'g++', 'clang', 'clang++', 'make', 'cmake', 'ninja',
  'mvn', 'gradle', 'gradlew', 'tsc', 'jest', 'vitest', 'mocha', 'pytest', 'tox', 'nox', 'rspec', 'rake', 'mix',
  'elixir', 'ghc', 'stack', 'cabal', 'dart', 'flutter', 'eslint', 'ruff', 'mypy', 'pyright', 'flake8', 'pylint',
  'phpunit', 'ctest', 'playwright', 'cypress',
]);
const PKG_RUNNERS = new Set(['npm', 'pnpm', 'yarn', 'npx', 'pnpx', 'bunx', 'uv', 'poetry', 'pipenv', 'hatch', 'pdm']);
const READ_ONLY = new Set(['grep', 'rg', 'ag', 'cat', 'head', 'tail', 'less', 'more', 'ls', 'find', 'fd', 'tree', 'wc', 'echo', 'printf', 'sed', 'awk', 'jq', 'diff', 'file', 'stat', 'which', 'type']);
const WRAPPERS = new Set(['sudo', 'env', 'time', 'timeout', 'nice', 'command', 'exec', 'xargs', 'nohup', 'stdbuf']);

// First meaningful words of a shell command: "cd app && npm run test -- -x" -> "npm run test".
export function commandHead(command) {
  const cmd = String(command ?? '').trim();
  if (!cmd) return '';
  const segments = cmd.split(/&&|\|\||;|\n/).map((s) => s.trim()).filter(Boolean);
  const seg = segments.find((s) => !/^(cd|pushd|popd|export|source|\.|set|unset)\b/.test(s)) || segments[0] || '';
  const words = seg.split(/\s+/).filter((w) => w && !/^[A-Z_][A-Z0-9_]*=/.test(w));
  while (words.length && WRAPPERS.has(words[0])) {
    words.shift();
    while (words.length && /^-/.test(words[0])) words.shift();
    if (words[0] && /^\d+[smh]?$/.test(words[0])) words.shift();
  }
  if (!words.length) return '';
  const exe = words[0].split(/[\\/]/).pop().replace(/\.(exe|cmd|bat)$/i, '');
  const sub = [];
  for (const w of words.slice(1)) {
    if (/^[-<>|&]/.test(w) || /[\\/.=:]/.test(w) || sub.length >= ((PKG_RUNNERS.has(exe) || exe === 'git' || exe === 'go' || exe === 'cargo') ? 2 : 1)) break;
    sub.push(w);
  }
  return [exe, ...sub].join(' ').toLowerCase().slice(0, 60);
}

const FILE_TOOLS = /^(edit|multiedit|write|notebookedit|str_replace|create_file|apply_patch)$/i;
const READ_TOOLS = /^(read|view|notebookread)$/i;

// What a tool call touches: the command head and any file paths (including paths inside a Codex patch).
export function callTargets(toolName, toolInput = {}) {
  const tool = String(toolName || '');
  const input = toolInput && typeof toolInput === 'object' ? toolInput : {};
  const command = typeof input.command === 'string' ? input.command : typeof input.cmd === 'string' ? input.cmd : Array.isArray(input.command) ? input.command.join(' ') : '';
  const files = new Set();
  for (const k of ['file_path', 'path', 'notebook_path', 'filename']) if (typeof input[k] === 'string') files.add(input[k]);
  const patch = typeof input.patch === 'string' ? input.patch : typeof input.input === 'string' ? input.input : /apply_patch/i.test(tool) ? command : '';
  for (const m of String(patch).matchAll(/^\*\*\* (?:Update|Add|Delete) File: (.+)$/gm)) files.add(m[1].trim());
  const isPatch = /apply_patch/i.test(tool) || /^\*\*\* Begin Patch/m.test(patch);
  const writes = FILE_TOOLS.test(tool) || isPatch;
  const reads = READ_TOOLS.test(tool);
  return {
    tool,
    head: isPatch ? '' : commandHead(command),
    command: isPatch ? '' : command,
    files: [...files],
    writes,
    reads,
    // Anything that may change what the next run sees: file writes, installs, git state changes.
    changes: writes || (!isPatch && CHANGE_COMMAND.test(command)),
  };
}

const CHANGE_COMMAND = /(^|[\s;&|(])(sed -i|perl -p?i|tee|mv|cp|rm|mkdir|touch|chmod|ln|patch|git (apply|am|checkout|switch|restore|reset|stash|pull|merge|rebase|cherry-pick)|npm (i|install|ci|uninstall|update)|pnpm (i|install|add|remove|update)|yarn( add| install| remove)?\b|bun (i|install|add)|pip3? install|uv (add|sync|pip)|poetry (add|install|lock)|bundle( install)?\b|go (get|mod)|cargo (add|update)|brew install|apt(-get)? install|make (clean|install))(\s|$)|[^<>&0-9]>{1,2}\s*[^\s&>]/;

// One-line description of a call, used as evidence of what failed and what worked.
export function summarizeCall(toolName, toolInput = {}) {
  const t = callTargets(toolName, toolInput);
  if (t.command) return truncate(`${t.tool}: ${oneLine(redact(t.command))}`, 160);
  if (t.files.length) return truncate(`${t.tool} ${t.files.map((f) => f.split(/[\\/]/).slice(-2).join('/')).join(', ')}`, 160);
  const url = toolInput?.url || toolInput?.query;
  return truncate(url ? `${t.tool} ${oneLine(redact(url))}` : t.tool, 160);
}

function isRunCommand(head) {
  const [exe, sub] = head.split(' ');
  if (RUN_COMMANDS.has(exe)) return true;
  if (exe === 'go' || exe === 'cargo') return true;
  if (PKG_RUNNERS.has(exe)) return /^(test|run|build|exec|start|lint|check|typecheck|jest|vitest|tsc|pytest|x)?$/.test(sub || '') || exe.endsWith('x');
  return false;
}

const TEXT_FAILURE_SIGNALS = [
  /command not found|is not recognized as (an internal or external command|the name of a cmdlet)/i,
  /no such file or directory|cannot find the path|ENOENT/i,
  /Traceback \(most recent call last\)/,
  /^\s*(E\s{2,})?[A-Z][A-Za-z]*(Error|Exception)\b[:\s]/m,
  /^(ERROR|FAIL)\b|\b[1-9]\d* errors?\b( in |,|$)/m,
  /npm ERR!|^npm error /m,
  /^\s*error(\[E\d+\])?:\s/im,
  /:\d+:\d+:\s*error:|error TS\d+:/,
  /^fatal: /m,
  /permission denied/i,
  /^\s*FAILED\b|\b[1-9]\d* (failed|failing)\b|Tests?:\s+[1-9]\d* failed/m,
  /panicked at|Segmentation fault|core dumped/,
  /^(Process )?exit(ed)?( with)? (code|status):?\s*[1-9]/im,
  /apply_patch verification failed|failed to find expected lines|patch (rejected|failed)/i,
  /\b(EADDRINUSE|ECONNREFUSED|ENOTFOUND|ERESOLVE|SQLITE_BUSY)\b/,
  /CONFLICT \([^)]+\):|Cannot connect to the Docker daemon|relation "[^"]+" does not exist/i,
];
const HARD_TEXT_SIGNALS = /command not found|is not recognized as|no such file or directory|^fatal: |ENOENT/im;

function extractFailure(input) {
  if (input.is_interrupt) return null;
  if (typeof input.error === 'string' && input.error.trim()) return { text: input.error, explicit: true };
  const resp = input.tool_response;
  if (resp && typeof resp === 'object' && !Array.isArray(resp)) {
    const code = resp.exit_code ?? resp.exitCode ?? resp.returncode ?? resp.return_code;
    const flagged = resp.is_error === true || resp.isError === true || resp.success === false || (Number.isInteger(code) && code !== 0);
    if (resp.interrupted === true) return null;
    if (flagged || (typeof resp.error === 'string' && resp.error)) {
      const text = [resp.error, resp.stderr, resp.message, resp.output, resp.stdout, resp.content && JSON.stringify(resp.content)]
        .filter((x) => typeof x === 'string' && x.trim())
        .join('\n');
      return { text: text || `exit code ${code}`, explicit: true };
    }
    return null;
  }
  if (typeof resp === 'string' && resp.trim()) {
    // Codex passes shell output as plain text without an exit code, so look for error signatures.
    const head = commandHead(input.tool_input?.command ?? input.tool_input?.cmd ?? '');
    const exe = head.split(' ')[0];
    const sample = resp.length > 6000 ? `${resp.slice(0, 3000)}\n${resp.slice(-3000)}` : resp;
    if (READ_ONLY.has(exe) || /^git (log|diff|show|blame|grep)/.test(head)) {
      return HARD_TEXT_SIGNALS.test(sample.split('\n').slice(0, 5).join('\n')) ? { text: sample, explicit: false } : null;
    }
    if (TEXT_FAILURE_SIGNALS.some((re) => re.test(sample))) return { text: sample, explicit: false };
  }
  return null;
}

const USER_DENIAL = /user (doesn't|does not) want|was (rejected|denied) by the user|user (rejected|denied|declined)|permission to use .* (was )?denied|operation (was )?cancell?ed by (the )?user|interrupted by user/i;

function classifyTool(tool, head, text) {
  const t = text.toLowerCase();
  const isShell = /^(bash|shell|powershell|exec_command|local_shell|unified_exec)$/i.test(tool);
  if (/^(edit|multiedit|str_replace|notebookedit)$/i.test(tool) || /^apply_patch$/i.test(tool)) {
    if (/not been read|read it first|must read/.test(t)) return ['tool_usage', 'read_before_edit'];
    if (/not found|no match|did not match|failed to find|verification failed/.test(t)) return ['tool_usage', 'edit_mismatch'];
    if (/not unique|multiple (matches|occurrences)|found \d+ matches/.test(t)) return ['tool_usage', 'ambiguous_edit'];
    if (/modified since|has been modified|changed on disk/.test(t)) return ['tool_usage', 'stale_file'];
    return ['tool_usage', 'wrong_params'];
  }
  if (/^(write|create_file)$/i.test(tool)) {
    if (/not been read|read it first/.test(t)) return ['tool_usage', 'read_before_edit'];
    return ['tool_usage', 'wrong_params'];
  }
  if (/^(read|view|glob|grep|ls|notebookread)$/i.test(tool)) {
    if (/does not exist|no such file|not found|enoent/.test(t)) return ['tool_usage', 'wrong_path'];
    if (/too large|exceeds|maximum/.test(t)) return ['tool_usage', 'wrong_params'];
    return ['tool_usage', 'wrong_params'];
  }
  if (isShell) {
    if (/command not found|is not recognized as/.test(t)) return ['tool_usage', 'missing_command'];
    if (/unknown (option|flag|command|argument|switch|subcommand)|unrecognized (option|argument|arguments|flag|subcommand)|invalid (option|argument|flag|switch|value for)|illegal option|usage:|requires an argument|no such (option|subcommand)|unexpected argument|missing (required )?argument/.test(t)) return ['tool_usage', 'wrong_params'];
    if (/\beaddrinuse\b|address already in use|port \d+ is already in use/.test(t)) return ['tool_usage', 'port_in_use'];
    if (/timed? ?out|timeout/.test(t)) return ['tool_usage', 'timeout'];
    if (/permission denied|\beacces\b|operation not permitted/.test(t)) return ['tool_usage', 'permission'];
    if (/\beresolve\b|peer dep|could not resolve dependency|no matching distribution|resolutionimpossible|version solving failed|lockfile.*out of date/.test(t)) return ['tool_usage', 'dependency_error'];
    if (/^git\b/.test(head) && /merge conflict|conflict \(|not a git repository|non-fast-forward|uncommitted changes|would be overwritten|detached head|already exists/.test(t)) return ['tool_usage', 'git_error'];
    if (/\b(?:econnrefused|enotfound|econnreset)\b|socket hang up|502 bad gateway|503 service unavailable|429 too many requests/.test(t)) return ['tool_usage', 'network_error'];
    if (/cannot connect to the docker daemon|no such container|\bsqlite_busy\b|relation "[^"]+" does not exist|database .* does not exist/.test(t)) return ['tool_usage', 'env_error'];
    if (isRunCommand(head)) {
      if (/^(eslint|ruff|biome|prettier|flake8|pylint|clippy|golangci-lint)\b/.test(head)) return ['code', 'lint_error'];
      if (/syntaxerror|syntax error|unexpected token|parse error|indentationerror|unexpected (end|eof)/.test(t)) return ['code', 'syntax'];
      if (/error ts\d+|typeerror|type error|mismatched types|cannot find name|is not assignable|has no attribute|attributeerror/.test(t)) return ['code', 'type_error'];
      if (/assert|expect\(|\bfailed\b|failing|tests? failed/.test(t)) return ['code', 'test_failure'];
      if (/modulenotfounderror|cannot find module|no module named|importerror|could not resolve|unresolved import/.test(t)) return ['code', 'import_error'];
      if (/traceback|exception|panicked|segmentation fault|uncaught|unhandled/.test(t)) return ['code', 'runtime'];
      return ['code', 'build'];
    }
    if (/no such file or directory|cannot find the path|enoent|does not exist/.test(t)) return ['tool_usage', 'wrong_path'];
    return ['tool_usage', 'failed_command'];
  }
  if (/^mcp__/i.test(tool)) return ['tool_usage', 'wrong_params'];
  if (/^(webfetch|websearch|fetch)$/i.test(tool)) return ['tool_usage', 'failed_request'];
  return ['tool_usage', 'wrong_params'];
}

export function hashInput(tool, toolInput) {
  let h = 0x811c9dc5;
  const str = `${tool}\u0000${JSON.stringify(toolInput ?? null)}`;
  for (let i = 0; i < str.length; i++) {
    h ^= str.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16);
}

export function detectToolFailure(input) {
  const failure = extractFailure(input);
  if (!failure) return null;
  const text = redact(clip(failure.text));
  if (USER_DENIAL.test(text)) return null; // the user said no; that is a decision, not an agent mistake
  const tool = String(input.tool_name || 'unknown');
  const targets = callTargets(tool, input.tool_input);
  const command = targets.command;
  const head = targets.head;
  const [type, subtype] = classifyTool(tool, head, text);
  const fingerprint = fingerprintError(text);
  const errLine = truncate(oneLine(firstErrorLine(text)), 180);
  const target = input.tool_input?.file_path || input.tool_input?.path || input.tool_input?.url || '';
  const where = head ? ` in \`${truncate(head, 40)}\`` : '';
  const file = typeof target === 'string' && target ? ` [${truncate(target.split(/[\\/]/).pop(), 50)}]` : '';
  return {
    source: 'tool',
    type,
    subtype,
    tool,
    tool_use_id: input.tool_use_id || '',
    files: targets.files,
    command: command ? truncate(oneLine(redact(command)), 200) : '',
    call_summary: summarizeCall(tool, input.tool_input),
    input_hash: hashInput(tool, input.tool_input),
    error: errLine,
    command_head: head,
    fingerprint,
    key: `${tool.toLowerCase()}|${head}|${subtype}|${fingerprint}`,
    keywords: tokenize(`${head} ${subtype.replace(/_/g, ' ')} ${fingerprint.replace(/<\w+>/g, ' ')}`, 10),
    description: truncate(`${tool} ${subtype.replace(/_/g, ' ')}${where}: ${errLine}${file}`, 220),
    evidence: truncate(oneLine(redact([command, target, errLine].filter(Boolean).join(' | '))), 300),
  };
}

// ---------------------------------------------------------------- user corrections

const SIGNALS = [
  // recall: the user points back at something already said
  ['recall', 2, /\b(as|like) i (already |just |have |had )?(said|mentioned|told you|explained|asked|wrote|noted|specified|stated)\b/],
  ['recall', 2, /\bi (already|just|literally|specifically|explicitly|clearly|did) (said|say|told|tell|mentioned|asked|explained|wrote|specified|stated)\b/],
  ['recall', 2, /\bi('ve| have)? (told|asked) you\b/],
  ['recall', 2, /\byou (forgot|ignored|didn't remember|didn't listen|didn't read|keep forgetting|keep ignoring|are ignoring|missed what i)\b/],
  ['recall', 2, /\b(remember|recall) (that |when )?i (said|told|asked|mentioned)\b/],
  ['recall', 1.5, /\bwe (already )?(discussed|agreed|decided|covered|established) (this|that|on|it)\b/],
  ['recall', 1.5, /\b(re-?read|go back to|look at) (what i (said|wrote)|my (earlier|previous|last|original) (message|instructions?|request))\b/],
  ['recall', 2, /\bi said\b.{1,60}\bnot\b/],
  ['recall', 2, /\bwhy are you still\b/],
  // reasoning: wrong assumption, flawed logic, missed case
  ['reasoning', 2, /^\s*(no|nope|nah|wrong)\s*[,.!:;-]/],
  ['reasoning', 2, /\b(that's|that is|this is|it's|it is|you're|you are|that was|this was) (wrong|incorrect|not (right|correct|true|accurate|what i (asked|wanted|meant|said)))\b/],
  ['reasoning', 2, /\bnot what i (asked|meant|wanted|said|requested)\b/],
  ['reasoning', 2, /\byou (misunderstood|misread|misinterpreted|got (it|that|this) wrong|assumed wrong|made (a|an|the) (wrong )?assumption)\b/],
  ['reasoning', 2, /\b(?:don't|do not|never) use .{1,40}\b(?:use|switch to|prefer)\b/],
  ['reasoning', 2, /\b(?:please )?use .{1,35} instead of\b/],
  ['reasoning', 2, /\b(?:revert|undo|roll ?back) (?:that|this|those|the last|your)\b/],
  ['reasoning', 1.5, /\byou (missed|overlooked|didn't (consider|handle|account for|check|think about))\b/],
  ['reasoning', 1.5, /\b(don't|do not|stop|quit) (assume|assuming|guess|guessing|making assumptions|inventing|making (things|stuff) up)\b/],
  ['reasoning', 1.5, /\bwrong (file|function|method|class|approach|assumption|answer|language|version|path|directory|folder|branch|tool|command|api|library|package|framework|module|endpoint|repo|database|table|value|format|order)\b/],
  ['reasoning', 1.5, /\b(that|this|it) (doesn't|does not|won't|will not|can't|cannot) work because\b/],
  ['reasoning', 1.5, /\bstop (using|doing|adding|changing|writing|creating|calling|putting)\b/],
  ['reasoning', 1, /\bthat's not (it|how|why|right)\b/],
  ['reasoning', 1, /^\s*actually[,\s]/],
  ['reasoning', 1, /\bwhy (did|would|do) you (use|add|change|assume|do|pick|choose|delete|remove)\b/],
  // code: the produced code is broken
  ['code', 2, /\b(there's|there is|still|you (added|introduced)|has|have) (a |another )?(bug|regression)\b/],
  ['code', 2, /\b(you|that|this|it) broke\b/],
  ['code', 2, /\b(it|this|that|the (code|script|app|build|test|tests|function|page|program|query)|tests?) (still )?(crash(es|ed)?|throws?|threw|fails?|failed|is failing|are failing|breaks|broke|(doesn't|does not|won't|didn't) (compile|build|run|work)|is broken|is not working|isn't working|not working)\b/],
  ['code', 2, /\bstill (broken|failing|crashing|not working|doesn't work|does not work|getting (an |the )?(same )?error)\b/],
  ['code', 2, /\b(same|another|new) (error|exception|failure|stack ?trace)\b/],
  ['code', 2, /Traceback \(most recent call last\)|^\s*[A-Z]\w*(Error|Exception):\s|error TS\d+:|npm ERR!|panicked at|Uncaught \w*Error/m],
];

const REPEAT_MARKERS = /\b(again|still|once more|another time|keep (doing|making|getting|using|adding|ignoring|forgetting)|every (single )?time|how many times|repeatedly)\b/;
const ORDINAL = /\bfor the (second|2nd|third|3rd|fourth|4th|fifth|5th|sixth|6th|nth|umpteenth|hundredth|millionth|last|\d+(st|nd|rd|th)) time\b/;
const ORDINAL_VALUE = { second: 2, '2nd': 2, third: 3, '3rd': 3, fourth: 4, '4th': 4, fifth: 5, '5th': 5, sixth: 6, '6th': 6 };
const NEUTRAL_STARTS = /^\s*(no (worries|problem|prob|rush|pressure|need to (apologi[sz]e|worry))|no,? (thanks|thank you|that's (fine|great|good|perfect|ok|okay|all))|not bad|nope,? (that's|looks) (fine|good|great))/;
const PRIORITY = { code: 4, tool_usage: 3, recall: 2, reasoning: 1 };

export function detectCorrection(rawPrompt) {
  const prompt = String(rawPrompt ?? '');
  if (!prompt.trim() || /^\s*[\/$]/.test(prompt)) return null; // slash or skill commands are instructions, not feedback
  const lower = prompt.toLowerCase().replace(/[’‘]/g, "'");
  const head = lower.slice(0, 700);
  if (NEUTRAL_STARTS.test(head) && !/\b(but|however|wrong|again|still)\b/.test(head)) return null;

  const scores = { recall: 0, reasoning: 0, code: 0 };
  const matched = [];
  let stripped = head;
  for (const [type, weight, re] of SIGNALS) {
    const target = type === 'code' && re.flags.includes('m') ? prompt : head;
    const m = target.match(re);
    if (m) {
      scores[type] += weight;
      matched.push(m[0].trim().slice(0, 60));
      stripped = stripped.replace(m[0].toLowerCase(), ' ');
    }
  }

  let ordinal = 0;
  const om = head.match(ORDINAL);
  if (om) {
    const word = om[1];
    ordinal = ORDINAL_VALUE[word] || (/^\d+/.test(word) ? Number.parseInt(word, 10) : 3);
    scores.recall += 2;
    matched.push(om[0]);
    stripped = stripped.replace(om[0], ' ');
  }
  const total = scores.recall + scores.reasoning + scores.code;
  const repeat = REPEAT_MARKERS.test(head) || ordinal > 0;
  const score = total + (repeat && total > 0 ? 1 : 0);
  if (score < 2) return null;

  const type = Object.keys(scores).sort((a, b) => scores[b] - scores[a] || PRIORITY[b] - PRIORITY[a])[0];
  const subtype = {
    recall: /prefer|style|always use|convention/.test(head) ? 'forgot_preference' : /said|told|mentioned|asked/.test(head) ? 'forgot_context' : 'contradicted',
    reasoning: /assum|guess/.test(head) ? 'wrong_assumption' : /missed|overlooked|edge|case|didn't (consider|handle)/.test(head) ? 'missed_edge' : 'flawed_logic',
    code: /test/.test(head) ? 'test_failure' : /syntax|compile/.test(head) ? 'syntax' : 'logic_bug',
  }[type];

  return {
    source: 'prompt',
    type,
    subtype,
    score,
    signals: [...new Set(matched)].slice(0, 4),
    repeat,
    ordinal,
    keywords: tokenize(stripped, 12),
    description: truncate(oneLine(redact(prompt)), 200),
    evidence: truncate(oneLine(redact(prompt)), 300),
  };
}

// ---------------------------------------------------------------- the agent admitting a mistake

// Openers an agent uses when the user's last message corrected it. Matched only at the start of
// the reply, so "you're right that X is faster" deep in an answer does not count.
const ACK = /^(?:[\s*_>-]*)(?:(?:yes|ah|oh|okay|ok)[,!. ]+)?(?:you(?:'re| are) (?:absolutely |completely |totally |quite )?right|my (?:mistake|bad|apologies)|i apologi[sz]e|apologies|sorry(?: about that| for (?:the|that))?[,!. ]|good catch|oops|i (?:misread|misunderstood|overlooked|missed|forgot|ignored)|that was (?:my|a) mistake)/i;
const ACK_RECALL = /\b(you (?:said|mentioned|told me|asked|specified)|as you (?:said|mentioned)|i forgot|i ignored|earlier (?:message|instruction))\b/i;

// Returns a correction detection for the user's previous prompt when the agent's reply opens by
// acknowledging a mistake, so corrections without trigger words ("use tabs") are still caught.
export function detectAcknowledgement(reply, prompt) {
  const text = String(reply ?? '').replace(/[’‘]/g, "'");
  const p = String(prompt ?? '');
  if (!p.trim() || /^\s*[\/$]/.test(p)) return null;
  const opening = text.trimStart().slice(0, 240);
  const m = opening.match(ACK);
  if (!m) return null;
  const type = ACK_RECALL.test(opening) ? 'recall' : 'reasoning';
  return {
    source: 'prompt',
    type,
    subtype: type === 'recall' ? 'forgot_context' : 'acknowledged',
    score: 2,
    signals: [`agent: ${m[0].trim().slice(0, 40)}`],
    repeat: false,
    ordinal: 0,
    keywords: tokenize(p, 12),
    description: truncate(oneLine(redact(p)), 200),
    evidence: truncate(oneLine(redact(p)), 300),
  };
}
