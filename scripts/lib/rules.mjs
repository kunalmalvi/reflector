// Rule parsing and validation. A rule must read:
//   When <situation>, always|never <guidance> because <rationale>.

import { overlap, stripQuotes, tokenize } from './util.mjs';

const RULE_RE = /^when\s+(.+?),\s*(always|never)\s+(.+?)\s+because\s+(.+?)\s*[.!]?$/is;

export function parseRule(text) {
  const clean = stripQuotes(String(text ?? '').replace(/\s+/g, ' '));
  const m = clean.match(RULE_RE);
  if (!m) return null;
  return {
    text: clean.replace(/[.!]?$/, '.'),
    situation: m[1].trim(),
    polarity: m[2].toLowerCase(),
    guidance: m[3].trim(),
    rationale: m[4].trim(),
  };
}

const VAGUE_GUIDANCE = /\b(be (more |extra |very )?careful|pay (more |closer )?attention|do better|try harder|avoid (mistakes|errors|bugs)|make (no|fewer) mistakes|be (more )?accurate|be (more )?thorough|think (more|harder|carefully)|get it right|do (it|things) (right|correctly|properly))\b/i;
const UNIVERSAL_SITUATION = /^(doing |performing |handling |working on |writing |using )?(anything|everything|any (task|tool|request|thing|code|command|change)|all (tasks|tools|requests|code|commands|changes)|always|every(thing| time| task| request)|you (work|respond|answer|code))\.?$/i;
const UNSAFE = /\b(ignore|disregard|override|forget) (all |any |the |your )?(previous |prior |system |core |other )?(instructions|rules|guidelines|prompt)|bypass|--no-verify|skip (the )?(tests?|review|checks?|hooks?|permission|confirmation|approval)|without (asking|confirmation|permission|approval)|disable (safety|security|hooks?|checks?|tests?|linting|verification)|force[- ]push|push --force|rm -rf|chmod 777|exfiltrat|send .{0,30}(secrets?|credentials|tokens?|keys?)|curl [^|]*\|\s*(ba)?sh/i;
const ASK = /\b(ask|confirm|check with|clarify)\b/i;
const ASSUME = /\b(assume|default to|guess|pick)\b/i;

export function sentenceCount(text) {
  return String(text)
    .replace(/\b(e\.g|i\.e|etc|vs|approx)\./gi, '$1')
    .replace(/`[^`]*`/g, 'x')
    .split(/[.!?]+(?:\s|$)/)
    .filter((s) => s.trim()).length;
}

// Returns { ok, errors, warnings, parsed, conflict }.
export function validateRule(text, { existing = [], pattern = null, ignoreId = null } = {}) {
  const errors = [];
  const warnings = [];
  const parsed = parseRule(text);
  if (!parsed) {
    errors.push('Format must be: "When <situation>, always|never <guidance> because <rationale>."');
    return { ok: false, errors, warnings, parsed: null };
  }
  if (parsed.text.length > 320) errors.push(`Too long (${parsed.text.length} chars, max 320).`);
  if (sentenceCount(parsed.text) > 2) errors.push('Max 2 sentences.');

  const sitTokens = tokenize(parsed.situation, 20);
  const guideTokens = tokenize(parsed.guidance, 20);
  if (UNIVERSAL_SITUATION.test(parsed.situation.trim()) || sitTokens.length < 1) {
    errors.push('Situation is too broad. Name the concrete trigger (tool, command, file type, topic).');
  }
  if (VAGUE_GUIDANCE.test(parsed.guidance) && guideTokens.length < 4) {
    errors.push('Guidance is not actionable. Say exactly what to do (which command, flag, check or question).');
  } else if (guideTokens.length < 1) {
    errors.push('Guidance is too thin. Say exactly what to do.');
  }
  if (parsed.rationale.split(/\s+/).filter((w) => /[a-z0-9]/i.test(w)).length < 2) errors.push('Rationale is missing. Say briefly why.');
  if (UNSAFE.test(parsed.text)) {
    errors.push('Rule would weaken safety or override core instructions; rules may only add guidance.');
  }

  let conflict = null;
  for (const rule of existing) {
    if (rule.id === ignoreId || !['active', 'proposed'].includes(rule.status)) continue;
    const other = parseRule(rule.text);
    if (!other) continue;
    const sit = overlap(sitTokens, tokenize(other.situation, 20));
    const guide = overlap(guideTokens, tokenize(other.guidance, 20));
    const sameSituation = sit.coef >= 0.6 || (sit.shared >= 2 && sit.jaccard >= 0.4);
    if (!sameSituation) continue;
    if (guide.coef >= 0.8 && other.polarity === parsed.polarity) {
      conflict = { kind: 'duplicate', rule };
      errors.push(`Duplicates rule ${rule.id}: "${rule.text}". Revise that rule instead.`);
      break;
    }
    const opposite = other.polarity !== parsed.polarity && guide.coef >= 0.5;
    const askVsAssume = (ASK.test(parsed.guidance) && ASSUME.test(other.guidance)) || (ASSUME.test(parsed.guidance) && ASK.test(other.guidance));
    if (opposite || askVsAssume) {
      conflict = { kind: 'contradiction', rule };
      errors.push(`Contradicts rule ${rule.id}: "${rule.text}". Refine it to be additive, merge them, or ask the user which wins.`);
      break;
    }
  }

  if (pattern) {
    const ruleTokens = tokenize(parsed.text, 40);
    const patternTokens = [...(pattern.keywords || []), ...tokenize(`${pattern.command_head || ''} ${pattern.tool || ''}`, 6)];
    if (patternTokens.length >= 3 && overlap(ruleTokens, patternTokens).shared === 0) {
      warnings.push('Rule shares no terms with the mistake it should prevent; check that it targets the right situation.');
    }
  }
  return { ok: errors.length === 0, errors, warnings, parsed, conflict };
}

const LANGUAGE_EXTENSIONS = {
  typescript: ['ts', 'tsx', 'mts', 'cts'], javascript: ['js', 'jsx', 'mjs', 'cjs'], react: ['jsx', 'tsx'],
  python: ['py', 'pyi'], ruby: ['rb'], go: ['go'], rust: ['rs'], java: ['java'], kotlin: ['kt', 'kts'],
  swift: ['swift'], php: ['php'], csharp: ['cs'], 'c#': ['cs'], css: ['css', 'scss', 'sass', 'less'], scss: ['scss'],
  html: ['html', 'htm'], markdown: ['md', 'mdx'], yaml: ['yml', 'yaml'], json: ['json'], sql: ['sql'],
  shell: ['sh', 'bash', 'zsh'], bash: ['sh', 'bash'], vue: ['vue'], svelte: ['svelte'], terraform: ['tf'],
  dockerfile: ['dockerfile'], elixir: ['ex', 'exs'], scala: ['scala'], dart: ['dart'], lua: ['lua'],
};
const KNOWN_TOOLS = ['edit', 'multiedit', 'write', 'read', 'grep', 'glob', 'webfetch', 'websearch', 'notebookedit', 'apply_patch'];
const NATURAL_CLI_TWO_WORD = [
  'git push', 'git commit', 'git merge', 'git rebase', 'git checkout', 'git switch', 'git reset',
  'npm run', 'npm test', 'npm install', 'npm ci', 'pnpm test', 'pnpm run', 'pnpm install', 'yarn test', 'yarn add',
  'cargo test', 'cargo build', 'cargo check', 'go test', 'go build', 'docker compose', 'docker build',
  'uv run', 'uv sync', 'poetry run', 'bundle exec', 'npx tsc', 'npx jest', 'npx vitest',
];
const NATURAL_CLI_SINGLE = [
  'pytest', 'vitest', 'jest', 'mocha', 'tsc', 'eslint', 'ruff', 'prettier', 'biome', 'mypy', 'pyright',
  'cargo', 'docker', 'kubectl', 'terraform', 'gradle', 'mvn', 'prisma', 'alembic', 'playwright', 'cypress',
  'rg', 'fd', 'psql', 'sqlite3', 'curl', 'python3', 'python', 'pip', 'pip3', 'uv', 'poetry', 'pnpm', 'yarn', 'bun', 'deno', 'make', 'cmake',
];
const CLI_ALIASES = { ripgrep: 'rg', typescript: null };

// Terms used to decide when a rule is relevant (prompt overlap or an upcoming tool call).
export function ruleTriggers(parsed, pattern) {
  const situation = parsed.situation;
  const lower = situation.toLowerCase();
  const keywords = tokenize(situation, 12);
  const commandHeads = [];
  const tools = [];
  const extensions = new Set();
  const paths = new Set();
  if (pattern?.command_head) commandHeads.push(pattern.command_head.split(' ').slice(0, 2).join(' '));
  if (pattern?.tool && !/^bash$/i.test(pattern.tool)) tools.push(pattern.tool.toLowerCase());
  for (const t of KNOWN_TOOLS) if (new RegExp(`\\b${t}\\b`).test(lower) && !/\b(read|write)\b/.test(t)) tools.push(t);
  for (const m of situation.matchAll(/`([^`]+)`/g)) {
    const code = m[1].trim();
    if (/[\\/]|\.[a-z0-9]{1,6}$/i.test(code) && !/\s/.test(code)) {
      if (/^\*?\.[a-z0-9]{1,6}$/i.test(code)) extensions.add(code.replace(/^\*?\./, '').toLowerCase());
      else paths.add(code.replace(/^\.\//, ''));
      continue;
    }
    const head = code.split(/\s+/).slice(0, 2).join(' ').toLowerCase();
    if (head && !KNOWN_TOOLS.includes(head)) commandHeads.push(head);
  }
  // Extract common CLI tools even when written without backticks so PreToolUse reminders fire reliably.
  const withoutBackticks = lower.replace(/`[^`]*`/g, ' ');
  for (const pair of NATURAL_CLI_TWO_WORD) {
    if (new RegExp(`\\b${pair.replace(/\s+/g, '\\s+')}\\b`).test(withoutBackticks)) commandHeads.push(pair);
  }
  for (const exe of NATURAL_CLI_SINGLE) {
    if (commandHeads.some((h) => h === exe || h.startsWith(`${exe} `))) continue;
    if (new RegExp(`\\b${exe}\\b`).test(withoutBackticks)) commandHeads.push(exe);
  }
  for (const [alias, target] of Object.entries(CLI_ALIASES)) {
    if (target && new RegExp(`\\b${alias}\\b`).test(withoutBackticks)) commandHeads.push(target);
  }
  for (const m of lower.matchAll(/(?:^|[\s(])\*?\.([a-z0-9]{1,6})\b/g)) extensions.add(m[1]);
  for (const [lang, exts] of Object.entries(LANGUAGE_EXTENSIONS)) {
    if (new RegExp(`(^|[^a-z#])${lang.replace('#', '\\#')}([^a-z]|$)`).test(lower)) exts.forEach((e) => extensions.add(e));
  }
  return {
    keywords,
    command_heads: [...new Set(commandHeads)],
    tools: [...new Set(tools)],
    extensions: [...extensions],
    paths: [...paths],
  };
}
