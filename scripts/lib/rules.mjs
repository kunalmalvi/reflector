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
  if (tokenize(parsed.rationale, 10).length < 1) errors.push('Rationale is missing. Say briefly why.');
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

// Terms used to decide when a rule is relevant (prompt overlap or an upcoming tool call).
export function ruleTriggers(parsed, pattern) {
  const keywords = tokenize(parsed.situation, 12);
  const commandHeads = [];
  const tools = [];
  if (pattern?.command_head) commandHeads.push(pattern.command_head.split(' ').slice(0, 2).join(' '));
  if (pattern?.tool && !/^bash$/i.test(pattern.tool)) tools.push(pattern.tool.toLowerCase());
  for (const m of parsed.situation.matchAll(/`([^`]+)`/g)) {
    const head = m[1].trim().split(/\s+/).slice(0, 2).join(' ').toLowerCase();
    if (head) commandHeads.push(head);
  }
  return { keywords, command_heads: [...new Set(commandHeads)], tools: [...new Set(tools)] };
}
