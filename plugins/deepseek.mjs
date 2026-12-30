// Reflector for DeepSeek Harness. Written by `reflector install`, which fills in the two constants.
// It turns the harness's events into hook calls and applies the answers. A failure here is
// swallowed: Reflector must never stop the agent. It imports nothing from the harness, so it loads
// from any directory.
import { spawn } from "node:child_process"
import { randomUUID } from "node:crypto"

const BINARY = __REFLECTOR_BINARY__
const PLATFORM = __REFLECTOR_PLATFORM__

function hook(name, payload) {
  return new Promise((resolve) => {
    let out = ""
    try {
      const child = spawn(BINARY, ["hook", name, "--platform", PLATFORM], { stdio: ["pipe", "pipe", "ignore"], timeout: 5000 })
      child.on("error", () => resolve({}))
      child.stdout.on("data", (chunk) => (out += chunk))
      child.on("close", () => {
        try {
          resolve(out.trim() ? JSON.parse(out) : {})
        } catch {
          resolve({})
        }
      })
      child.stdin.on("error", () => {})
      child.stdin.end(JSON.stringify(payload))
    } catch {
      resolve({})
    }
  })
}

const context = (out) => out?.hookSpecificOutput?.additionalContext
const textOf = (content) =>
  (content ?? [])
    .filter((part) => part?.type === "text")
    .map((part) => part.text)
    .join("\n")

/** A context message. A source kind other than "user" keeps it from reading as a prompt. */
const message = (text) =>
  Object.freeze({
    id: randomUUID(),
    role: "user",
    content: Object.freeze([Object.freeze({ type: "text", text })]),
    source: Object.freeze({ kind: "reflector" }),
  })

// Their arguments already use Claude Code's names: command, file_path, old_string, new_string,
// content. apply_patch keeps its name; Reflector reads the patch in `input`.
const TOOLS = { bash: "Bash", pwsh: "PowerShell", read: "Read", edit: "Edit", write: "Write" }

const isSubagent = (agent) => agent.session.header.origin === "subagent"

/** What the shell tool printed, if the call failed. A non-zero exit does not set `isError`. */
function failureOf(tool, result) {
  const text = textOf(result.content)
  if (result.isError) return String(result.error?.message || text || "tool failed")
  if (tool !== "bash" && tool !== "pwsh") return undefined
  const value = result.value
  if (value?.kind === "background" || value?.kind === "promoted" || value?.stopped) return undefined
  const marker = /\n?\[(?:exit code:|Command finished with exit code) (\d+)\]\s*$/.exec(text)
  const failed = value?.kind === "foreground" ? value.exitCode !== 0 : marker !== null && marker[1] !== "0"
  if (!failed) return undefined
  const printed = text.replace(marker?.[0] ?? "", "").replace(/^\[stderr\]\n/gm, "").trim()
  if (printed && printed !== "(no output)") return printed
  return `exit code ${value?.exitCode ?? marker?.[1] ?? "unknown"}`
}

/** Whether the shell tool states exit status 0; a rule is only learned from such a command. */
const exitedWithZero = (result) => result.value?.kind === "foreground" && result.value.exitCode === 0

/** Cancelled or unapproved calls are someone's decision, not the agent's mistake. */
const notAMistake = (result) => /^(ABORTED|APPROVAL_)/.test(result.error?.info?.code ?? "")

export const name = "reflector"

export function apply(ctx) {
  const states = new WeakMap() // by Session
  const roots = new Map() // subagent session id -> the top session's id
  const calls = new WeakMap() // by tool execution, from pre-execute to post-execute

  const stateOf = (session) => {
    let state = states.get(session)
    if (!state) states.set(session, (state = { waiting: [], said: [], asked: false }))
    return state
  }

  const base = (agent) => {
    const { id, cwd, parentSession } = agent.session.header
    if (!isSubagent(agent) || !parentSession) return { session_id: id, cwd: cwd || process.cwd() }
    const root = roots.get(parentSession) || parentSession
    roots.set(id, root)
    return { session_id: root, cwd: cwd || process.cwd(), agent_id: id }
  }

  // Listeners on serial events must return nothing, or later listeners are skipped.
  ctx.on("agent/created", async ({ agent, source }) => {
    try {
      const out = isSubagent(agent)
        ? await hook("subagent-start", base(agent))
        : await hook("session-start", { ...base(agent), source })
      if (context(out)) stateOf(agent.session).waiting.push(context(out))
    } catch {
      /* never stop the agent */
    }
  })

  ctx.on("agent/pre-step", async ({ agent, messages }, next) => {
    let added = []
    try {
      const state = stateOf(agent.session)
      const prompt = isSubagent(agent)
        ? ""
        : textOf(messages.filter((m) => m.source?.kind === "user").flatMap((m) => m.content))
      if (prompt) {
        state.said = []
        state.asked = false
        added.push(context(await hook("user-prompt", { ...base(agent), prompt })))
      }
    } catch {
      added = []
    }
    const decision = await next()
    // Adding to an empty step would make the harness spend a model call on it.
    if (decision.kind !== "enter" || decision.messages.length === 0) return decision
    const text = [...stateOf(agent.session).waiting.splice(0), ...added].filter(Boolean).join("\n\n")
    return text ? { ...decision, messages: [...decision.messages, message(text)] } : decision
  })

  ctx.on("tools/pre-execute", async (exec, next) => {
    let out = {}
    try {
      if (exec.agent) {
        out = await hook("pre-tool", {
          ...base(exec.agent),
          tool_use_id: exec.callId,
          tool_name: TOOLS[exec.name] ?? exec.name,
          tool_input: exec.arguments,
        })
      }
    } catch {
      out = {}
    }
    const denied = out?.hookSpecificOutput?.permissionDecision === "deny"
    calls.set(exec, { note: context(out), denied })
    if (denied) return { kind: "deny", reason: out.hookSpecificOutput.permissionDecisionReason }
    return next()
  })

  // Refused calls pass through here too.
  ctx.on("tools/post-execute", async (exec, result, next) => {
    const before = calls.get(exec)
    calls.delete(exec)
    let after
    try {
      if (exec.agent && !before?.denied && !notAMistake(result)) {
        const payload = {
          ...base(exec.agent),
          tool_use_id: exec.callId,
          tool_name: TOOLS[exec.name] ?? exec.name,
          tool_input: exec.arguments,
        }
        const error = failureOf(exec.name, result)
        after = context(
          await hook(
            "post-tool",
            error === undefined
              ? { ...payload, tool_response: exitedWithZero(result) ? { success: true, exit_code: 0 } : { success: true } }
              : { ...payload, error },
          ),
        )
      }
    } catch {
      after = undefined
    }
    const downstream = await next()
    const text = [before?.note, after].filter(Boolean).join("\n\n")
    return text ? { ...downstream, additionalContexts: [message(text), ...(downstream.additionalContexts ?? [])] } : downstream
  })

  ctx.on("session/event", (session, event) => {
    try {
      if (event.type !== "assistant/message") return
      const text = textOf(event.data.message.content)
      if (text) stateOf(session).said.push(text)
    } catch {
      /* never stop the agent */
    }
  })

  ctx.on("agent/turn-stopping", async ({ agent }) => {
    try {
      const state = stateOf(agent.session)
      const out = await hook("stop", {
        ...base(agent),
        last_assistant_message: state.said.join("\n"),
        // The messages apart too: only the last may speak for the user.
        turn_messages: state.said.length ? [...state.said] : undefined,
        stop_hook_active: state.asked,
      })
      if (isSubagent(agent) || out?.decision !== "block" || state.asked) return
      state.asked = true
      state.said = []
      // Pending next-step input makes the loop run one more step.
      agent.steer(message(out.reason))
    } catch {
      /* never stop the agent */
    }
  })
}
