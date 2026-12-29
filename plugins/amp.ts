// Reflector for Amp. Written by `reflector install`, which fills in the two constants. It turns Amp's
// events into hook calls and applies the answers. A failure here is swallowed: Reflector must never
// stop the agent, and `tool.call` always gets an answer.
import { spawn } from "node:child_process"
import { fileURLToPath } from "node:url"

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
  (Array.isArray(content) ? content : [{ type: "text", text: content }])
    .filter((part) => part?.type === "text" && typeof part.text === "string")
    .map((part) => part.text)
    .join("\n")

/** What the agent said since the user last spoke, oldest first. */
function turnOf(messages) {
  const said = []
  for (const message of [...(messages || [])].reverse()) {
    if (message?.role === "user" && textOf(message.content)) break
    if (message?.role !== "assistant") continue
    const text = textOf(message.content)
    if (text) said.unshift(text)
  }
  return said
}

/** A tool's output as an object, where it is one. A shell tool reports `{output, exitCode}`. */
function resultOf(output) {
  if (typeof output !== "string") return output
  try {
    return JSON.parse(output)
  } catch {
    return undefined
  }
}

/** The result with `note` added, or nothing where its shape is not one to add to. */
function annotated(event, note) {
  if (event.status === "error") {
    return typeof event.error === "string" ? { status: "error", error: `${event.error}\n\n${note}` } : undefined
  }
  const { output, status } = event
  const parsed = resultOf(output)
  if (typeof parsed?.output === "string") {
    const next = { ...parsed, output: `${parsed.output}\n\n${note}` }
    return { status, output: typeof output === "string" ? JSON.stringify(next) : next }
  }
  if (typeof output === "string" && parsed === undefined) return { status, output: `${output}\n\n${note}` }
  return undefined
}

function directory(amp) {
  try {
    const root = amp.system.workspaceRoot
    if (root) return root.fsPath || fileURLToPath(String(root))
  } catch {}
  return process.cwd()
}

export default function reflector(amp) {
  const threads = new Map()
  const stateOf = (id) => {
    let state = threads.get(id)
    // `waiting` is text for the next point at which Amp accepts some.
    if (!state) threads.set(id, (state = { waiting: [], asked: false }))
    return state
  }
  const base = (event) => ({ session_id: event.thread.id, cwd: directory(amp) })

  const on = (name, handle, otherwise) =>
    amp.on(name, async (event, ctx) => {
      try {
        return (await handle(event, ctx)) ?? otherwise
      } catch {
        return otherwise
      }
    })

  on("session.start", async (event) => {
    const text = context(await hook("session-start", { ...base(event), source: "startup" }))
    if (text) stateOf(event.thread.id).waiting.push(text)
  })

  on("agent.start", async (event) => {
    const state = stateOf(event.thread.id)
    // Reflector's own request to go on is not a new turn.
    if (!/^\s*(\[Reflector\]|Reflector could not save)/.test(event.message)) state.asked = false
    const text = context(await hook("user-prompt", { ...base(event), prompt: event.message }))
    const content = [...state.waiting.splice(0), text].filter(Boolean).join("\n\n")
    if (content) return { message: { content, display: false } }
  })

  on(
    "tool.call",
    async (event) => {
      const out = await hook("pre-tool", {
        ...base(event),
        tool_use_id: event.toolUseID,
        tool_name: event.tool,
        tool_input: event.input,
      })
      const text = context(out)
      if (text) stateOf(event.thread.id).waiting.push(text)
      if (out?.hookSpecificOutput?.permissionDecision === "deny") {
        return { action: "reject-and-continue", message: out.hookSpecificOutput.permissionDecisionReason }
      }
    },
    { action: "allow" },
  )

  on("tool.result", async (event) => {
    if (event.status === "cancelled") return
    const result = resultOf(event.output)
    const code = result?.exitCode
    // A shell command that fails still has the status "done".
    const failed = event.status === "error" || (typeof code === "number" && code !== 0)
    const printed = typeof result?.output === "string" ? result.output : typeof event.output === "string" ? event.output : ""
    const reported = typeof event.error === "string" ? event.error : event.error?.message
    const error = [printed, reported].filter(Boolean).join("\n") || (code ? `Command failed with status ${code}` : "tool failed")
    const payload = { ...base(event), tool_use_id: event.toolUseID, tool_name: event.tool, tool_input: event.input }
    const response = code === 0 ? { success: true, exit_code: 0 } : { success: true }
    const out = await hook("post-tool", failed ? { ...payload, error } : { ...payload, tool_response: response })
    const state = stateOf(event.thread.id)
    if (context(out)) state.waiting.push(context(out))
    if (!state.waiting.length) return
    const next = annotated(event, state.waiting.join("\n\n"))
    if (next) state.waiting = []
    return next
  })

  on("agent.end", async (event, ctx) => {
    if (event.status !== "done") return
    const state = stateOf(event.thread.id)
    const out = await hook("stop", { ...base(event), turn_messages: turnOf(event.messages), stop_hook_active: state.asked })
    // Not awaited: showing a message must not hold up the turn.
    if (out?.systemMessage) Promise.resolve(ctx?.ui?.notify(out.systemMessage)).catch(() => {})
    if (out?.decision !== "block" || state.asked) return
    state.asked = true
    return { action: "continue", userMessage: out.reason }
  })
}
