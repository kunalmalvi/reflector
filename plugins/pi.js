// Reflector for Pi. Written by `reflector install`, which fills in the two constants. It turns Pi's
// events into hook calls and applies the answers. A failure here is swallowed: Reflector must never
// stop the agent.
import { spawn } from "node:child_process"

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
    .filter((part) => part?.type === "text")
    .map((part) => part.text)
    .join("\n")

export default function reflector(pi) {
  let said = []
  let asked = false
  // Text produced where Pi offers no way to add it, kept for the next tool result.
  let waiting = []

  const base = (ctx) => ({ session_id: ctx.sessionManager.getSessionId(), cwd: ctx.cwd })

  pi.on("session_start", async (event, ctx) => {
    const source = event.reason === "startup" ? "startup" : "resume"
    const text = context(await hook("session-start", { ...base(ctx), source }))
    if (text) waiting.push(text)
  })

  pi.on("before_agent_start", async (event, ctx) => {
    said = []
    asked = false
    const text = context(await hook("user-prompt", { ...base(ctx), prompt: event.prompt }))
    const content = [...waiting.splice(0), text].filter(Boolean).join("\n\n")
    if (content) return { message: { customType: "reflector", content, display: false } }
  })

  pi.on("tool_call", async (event, ctx) => {
    const out = await hook("pre-tool", {
      ...base(ctx),
      tool_use_id: event.toolCallId,
      tool_name: event.toolName,
      tool_input: event.input,
    })
    const text = context(out)
    if (text) waiting.push(text)
    if (out?.hookSpecificOutput?.permissionDecision === "deny") {
      return { block: true, reason: out.hookSpecificOutput.permissionDecisionReason }
    }
  })

  pi.on("tool_result", async (event, ctx) => {
    const payload = { ...base(ctx), tool_use_id: event.toolCallId, tool_name: event.toolName, tool_input: event.input }
    const code = event.structuredContent?.exit_code
    const failed = event.isError || (typeof code === "number" && code !== 0)
    const out = await hook(
      "post-tool",
      failed
        ? { ...payload, error: textOf(event.content) || "tool failed" }
        : { ...payload, tool_response: code === 0 ? { success: true, exit_code: 0 } : { success: true } },
    )
    const notes = [...waiting.splice(0), context(out)].filter(Boolean).join("\n\n")
    if (notes) return { content: [...event.content, { type: "text", text: notes }] }
  })

  pi.on("message_end", async (event) => {
    if (event.message?.role === "assistant") {
      const text = textOf(event.message.content)
      if (text) said.push(text)
    }
  })

  pi.on("agent_before_settle", async (event, ctx) => {
    if (event.outcome !== "completed") return
    // The messages apart too: only the last may speak for the user.
    const turn_messages = said.length ? [...said] : undefined
    const out = await hook("stop", { ...base(ctx), last_assistant_message: said.join("\n"), turn_messages, stop_hook_active: asked })
    if (out?.systemMessage && ctx.hasUI) ctx.ui.notify(out.systemMessage, "info")
    if (out?.decision !== "block" || asked) return
    asked = true
    said = []
    const reminder = { type: "custom_message", customType: "reflector", content: out.reason, display: false }
    return { entries: [...event.entries, reminder], continue: true }
  })

  pi.on("session_shutdown", async (event, ctx) => {
    await hook("session-end", { ...base(ctx), reason: event.reason })
  })
}
