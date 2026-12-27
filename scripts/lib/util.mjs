// Small, dependency-free text helpers shared by the detector, rule validator and CLI.

const STOPWORDS = new Set(`
a about above after again against all already also always am an and any are as at be because been before being
below between both but by can could did do does doing done dont don't down during each else even ever every few
for from further get got had has have having he her here hers him his how i i'd i'll i'm i've if in into is isn't
it it's its itself just let like ll me more most much must my myself need no nor not now of off on once only or
other our ours out over own please really re same say said says she should so some still such than that that's
the their them then there these they this those through to too try under until up use used using very want was
we were what what's when where which while who why will with would yes yet you you're your yours yourself
thing things stuff one ok okay sure uses using used thanks thank told tell telling mention mentioned mentioning earlier before
again actually wrong incorrect right correct time times first second third fourth fifth nth umpteenth already
asked ask asking specifically explicitly clearly literally keep keeps kept forgot forget forgetting ignored ignore
ignoring remember recall didn't doesn't don't isn't wasn't aren't won't can't cannot instead just make made
work works working broken bug bugs error errors fail fails failed failing fix fixed still nope nah yeah hey
`.split(/\s+/).filter(Boolean));

export function truncate(text, max = 160) {
  const s = String(text ?? '');
  return s.length > max ? `${s.slice(0, max - 1)}…` : s;
}

export function oneLine(text) {
  return String(text ?? '').replace(/\s+/g, ' ').trim();
}

const SECRET_PATTERNS = [
  /\b(sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{16,})\b/g,
  /\b(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}\b/g, // Stripe
  /\bwhsec_[A-Za-z0-9]{16,}\b/g,
  /\b(gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b/g,
  /\bglpat-[A-Za-z0-9_-]{16,}/g,
  /\bhf_[A-Za-z0-9]{30,}\b/g,
  /\bSG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}/g, // SendGrid
  /\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/g,
  /\bAIza[0-9A-Za-z_-]{35}\b/g,
  /\b(?:npm_|pypi[_-])[A-Za-z0-9_-]{20,}\b/g,
  /\bxox[abprs]-[A-Za-z0-9-]{10,}\b/g,
  /\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g,
];

// Rules for secrets recognised by what surrounds them. Every repetition that can backtrack is
// bounded, so a long log line cannot stall a hook.
const CONTEXT_PATTERNS = [
  [/-----BEGIN [A-Z ]{0,40}PRIVATE KEY-----[\s\S]*?(-----END [A-Z ]{0,40}PRIVATE KEY-----|$)/g, '[redacted private key]'],
  [/(hooks\.slack\.com\/services\/|discord(?:app)?\.com\/api\/webhooks\/)[A-Za-z0-9_\/-]{10,}/gi, '$1[redacted]'],
  [/\b((?:set-)?cookie:[ \t]*[\w.-]{1,60}=)[^\s;"']{8,}/gi, '$1[redacted]'],
  [/\b(authorization["']?[ \t]*[:=][ \t]*["']?(?:(?:bearer|basic|token|apikey|bot)[ \t]+)?)(?=[^\s"',;]{0,200}\d)[^\s"',;]{8,}/gi, '$1[redacted]'],
  [/\b(bearer|basic)\s+[A-Za-z0-9._~+\/=-]{12,}/gi, '$1 [redacted]'],
  [/(--(?:password|passwd|token|secret|api-?key|access-?key|client-secret|auth-token)[ \t]+)("[^"]*"|'[^']*'|(?=[^\s"']{0,200}[\d!@#$%^&*])[^\s"'$<-][^\s"']{3,})/gi, '$1[redacted]'],
  [/\b([\w-]{0,60}?(?:password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret|auth(?!ors?\b|ori[sz]ation\b))[\w-]{0,60})(["']?\s*[=:]\s*)(?!(?:(?:bearer|basic|token|apikey|bot)[ \t]+)?\[redacted\])("[^"]*"|'[^']*'|[^\s,;]+)/gi, '$1$2[redacted]'],
  [/\b([a-z][a-z0-9+.-]{0,30}:\/\/[^\s:\/@]{0,200}:)[^\s@\/]{1,500}@/gi, '$1[redacted]@'],
];

// Mistake logs quote prompts and error output, so strip obvious credentials before anything touches disk.
export function redact(text) {
  let s = String(text ?? '');
  for (const re of SECRET_PATTERNS) s = s.replace(re, '[redacted]');
  for (const [re, replacement] of CONTEXT_PATTERNS) s = s.replace(re, replacement);
  return s;
}

// Keep the start and end of very large tool output; that is where errors are reported.
export function clip(text, max = 40000) {
  const s = String(text ?? '');
  return s.length > max ? `${s.slice(0, max / 2)}\n${s.slice(-max / 2)}` : s;
}

const SYNONYMS = {
  py: 'python', python3: 'python', js: 'javascript', ts: 'typescript', rb: 'ruby', golang: 'go', rs: 'rust',
  yml: 'yaml', k8s: 'kubernetes', pg: 'postgres', postgresql: 'postgres', psql: 'postgres', db: 'database',
  repo: 'repository', dir: 'directory', folder: 'directory', func: 'function', fn: 'function', env: 'environment',
  config: 'configuration', cfg: 'configuration', conf: 'configuration', deps: 'dependency', dep: 'dependency',
  pkg: 'package', msg: 'message', impl: 'implementation', param: 'parameter', params: 'parameter', arg: 'argument',
  args: 'argument', dependencies: 'dependency', tests: 'test', testing: 'test', specs: 'spec',
};

// Light suffix stripping so "editing", "edited" and "edits" all compare as "edit".
export function stem(word) {
  let w = SYNONYMS[word] || word;
  if (/[._\/-]/.test(w) || SYNONYMS[word]) return w;
  if (w.endsWith('ies') && w.length > 5) return `${w.slice(0, -3)}y`;
  if (/(ss|us|is)$/.test(w) || w.length <= 3) return w;
  if (w.length <= 4) return w.endsWith('e') && !/(ee|ie|ue)$/.test(w) ? w.slice(0, -1) : w;
  if (w.endsWith('ing') && w.length > 5) w = w.slice(0, -3);
  else if (w.endsWith('ed') && w.length > 4) w = w.slice(0, -2);
  else if (/(ss|sh|ch|x|z)es$/.test(w)) w = w.slice(0, -2);
  else if (w.endsWith('s')) w = w.slice(0, -1);
  if (/([b-df-hj-np-tv-z])\1$/.test(w) && !/(ll|ss|zz)$/.test(w)) w = w.slice(0, -1);
  if (SYNONYMS[w]) return SYNONYMS[w];
  // Drop a final "e" so "change", "changed" and "changing" meet at "chang".
  if (w.length >= 4 && w.endsWith('e') && !/(ee|ie|ue)$/.test(w)) w = w.slice(0, -1);
  return w;
}

// Content words used to decide whether two corrections are about the same situation.
export function tokenize(text, limit = 16) {
  const out = [];
  const seen = new Set();
  const raw = String(text ?? '').toLowerCase().match(/[a-z0-9][a-z0-9_.\/-]*[a-z0-9]|[a-z0-9]/g) || [];
  for (let tok of raw) {
    tok = tok.replace(/^[./-]+|[./-]+$/g, '');
    if (tok.length < 3 && !/^(go|js|ts|py|rb|c#|ui|db|ci|ai|vm|os)$/.test(tok)) continue;
    if (STOPWORDS.has(tok) || /^\d+$/.test(tok)) continue;
    tok = stem(tok);
    if (STOPWORDS.has(tok)) continue;
    if (seen.has(tok)) continue;
    seen.add(tok);
    out.push(tok);
    if (out.length >= limit) break;
  }
  return out;
}

export function overlap(a = [], b = []) {
  if (!a.length || !b.length) return { shared: 0, coef: 0, jaccard: 0 };
  const sb = new Set(b);
  const shared = [...new Set(a)].filter((x) => sb.has(x)).length;
  const union = new Set([...a, ...b]).size;
  return { shared, coef: shared / Math.min(new Set(a).size, sb.size), jaccard: shared / union };
}

const ERROR_LINE = /(error|exception|traceback|fatal|failed|failure|not found|no such|denied|cannot|can't|unable|invalid|unknown|unrecognized|illegal|missing|undefined|refused|timed? ?out|panicked|syntax)/i;

// Reduce an error message to a stable fingerprint so the "same" error is recognised across retries
// even when paths, line numbers, ids or quoted values differ.
export function fingerprintError(text) {
  const lines = String(text ?? '')
    .replace(/<\/?tool_use_error>/g, '')
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l && !/^exit (code|status):?\s*\d+$/i.test(l));
  const line = lines.find((l) => ERROR_LINE.test(l)) || lines[0] || '';
  return line
    .slice(0, 600)
    .toLowerCase()
    .replace(/(["'`]).*?\1/g, '<v>')
    .replace(/(?:[a-z]:)?[~.]?[\\/][^\s:,)]+/g, '<path>')
    .replace(/\b[\w.-]+\.(?:m?[jt]sx?|py|rb|go|rs|java|kt|cs|cpp|c|h|json|ya?ml|toml|md|txt|lock|sh)\b/g, '<file>')
    .replace(/\b0x[0-9a-f]+\b|\b[0-9a-f]{8,}\b/g, '<hex>')
    .replace(/\d+/g, '<n>')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 120);
}

export function firstErrorLine(text) {
  const lines = String(text ?? '')
    .replace(/<\/?tool_use_error>/g, '')
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l && !/^exit (code|status):?\s*\d+$/i.test(l));
  return lines.find((l) => ERROR_LINE.test(l)) || lines[0] || '';
}

// Minimal shell-style word splitter (quotes and backslash escapes). Used to parse
// "/reflector add '...'" typed into a prompt without ever invoking a shell.
export function splitArgs(input) {
  const out = [];
  let cur = '';
  let quote = null;
  let has = false;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote) {
      if (ch === quote) quote = null;
      else if (ch === '\\' && quote === '"' && i + 1 < input.length) cur += input[++i];
      else cur += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
      has = true;
    } else if (/\s/.test(ch)) {
      if (has || cur) out.push(cur);
      cur = '';
      has = false;
    } else if (ch === '\\' && i + 1 < input.length) {
      cur += input[++i];
      has = true;
    } else {
      cur += ch;
      has = true;
    }
  }
  if (has || cur) out.push(cur);
  return out;
}

export function shellQuote(s) {
  return `'${String(s).replace(/'/g, `'\\''`)}'`;
}

export function stripQuotes(s) {
  return String(s ?? '')
    .trim()
    .replace(/^[*_`]+|[*_`]+$/g, '')
    .replace(/^["“”'‘’]+|["“”'‘’]+$/g, '')
    .trim();
}
