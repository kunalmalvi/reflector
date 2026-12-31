// Reflector for OpenClaw. Written by `reflector install`, which fills in the two constants. It turns
// OpenClaw's plugin hooks into hook calls and applies the answers. A failure here is swallowed:
// Reflector must never stop the agent.
import { spawn } from "node:child_process"

const BINARY = __REFLECTOR_BINARY__
const PLATFORM = __REFLECTOR_PLATFORM__
// How the answer to "/reflector ..." begins. It is for one turn only.
const COMMAND_RAN = "[Reflector] The user ran a Reflector command"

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
// OpenClaw's shell tool is "exec" ("bash" is an old name for it).
const toolName = (name) => (name === "exec" || name === "bash" ? "Bash" : name)
// Scheduled runs, memory flushes and messages between sessions are not the user speaking.
const fromUser = (ctx) =>
  [undefined, "user", "manual"].includes(ctx.trigger) &&
  (!ctx.inputProvenance || ctx.inputProvenance.kind === "external_user")

// Kept here because OpenClaw may register a plugin more than once in a process.
const sessions = new Map()
// Compaction can move a conversation to a new session id. Reflector keeps the first one.
const aliases = new Map()
// Text for a tool call that had no result to carry it yet, by tool call id.
const waiting = new Map()

function register(api) {
  const root = (id) => aliases.get(id) || id
  const session = (id) => {
    let state = sessions.get(root(id))
    if (!state) sessions.set(root(id), (state = { cwd: "", started: false, run: "", asked: false, notes: [], command: "" }))
    return state
  }
  const base = (ctx) => ({
    session_id: root(ctx.sessionId),
    cwd: session(ctx.sessionId).cwd || ctx.workspaceDir || process.cwd(),
    // A subagent's task is not the user speaking, and its end is not the end of the user's turn.
    ...(ctx.sessionKey?.includes(":subagent:") ? { agent_id: ctx.sessionKey } : {}),
  })
  // OpenClaw keeps hook context out of the history, so what should last is sent again each turn.
  const keep = (state, text) => {
    if (!text || state.notes.includes(text)) return
    state.notes.push(text)
    while (state.notes.length > 8 || (state.notes.length > 1 && state.notes.join("\n\n").length > 9000)) state.notes.shift()
  }
  // A handler that throws would block the tool call (before_tool_call) or replace its result (the
  // middleware), so none of them does.
  const safely =
    (handler) =>
    async (event, ctx) => {
      try {
        return await handler(event, ctx)
      } catch {
        return undefined
      }
    }

  // Runs on every attempt of a run: retries, model fallbacks and revisions build the prompt again.
  // "session_start" does not fire in `openclaw agent --local`, so the session starts here.
  api.on(
    "before_prompt_build",
    safely(async (event, ctx) => {
      if (!ctx.sessionId) return
      const state = session(ctx.sessionId)
      state.cwd = ctx.workspaceDir || state.cwd
      if (!state.started) {
        state.started = true
        const source = event.messages?.length ? "resume" : "startup"
        keep(state, context(await hook("session-start", { ...base(ctx), source })))
      }
      if (!ctx.runId || ctx.runId !== state.run) {
        state.run = ctx.runId
        state.asked = false
        state.command = ""
        if (fromUser(ctx)) {
          const text = context(await hook("user-prompt", { ...base(ctx), prompt: event.prompt }))
          if (text?.startsWith(COMMAND_RAN)) state.command = text
          else keep(state, text)
        }
      }
      const notes = state.notes.join("\n\n")
      return {
        ...(state.command ? { appendContext: state.command } : {}),
        ...(notes ? { appendSystemContext: notes } : {}),
      }
    }),
  )

  api.on(
    "before_tool_call",
    safely(async (event, ctx) => {
      // Code mode's "exec" runs JavaScript. The tools it calls come through here on their own.
      if (!ctx.sessionId || event.toolKind === "code_mode_exec") return
      const id = event.toolCallId || ctx.toolCallId
      const out = await hook("pre-tool", {
        ...base(ctx),
        tool_use_id: id,
        tool_name: toolName(event.toolName),
        tool_input: event.params,
      })
      if (out?.hookSpecificOutput?.permissionDecision === "deny") {
        return { block: true, blockReason: out.hookSpecificOutput.permissionDecisionReason }
      }
      // This hook cannot add context. The text goes out with the call's result.
      const text = context(out)
      if (text) waiting.set(id, text)
    }),
  )

  // "after_tool_call" is not awaited and its answer is ignored. Result middleware runs before the
  // model sees the result, and can add to it. It needs the manifest's agentToolResultMiddleware.
  api.registerAgentToolResultMiddleware?.(
    safely(async (event, ctx) => {
      if (!ctx.sessionId || (event.toolName === "exec" && typeof event.args?.code === "string")) return
      const details = event.result?.details
      // Refused, awaiting approval or still running: there is no outcome to report.
      const open = ["blocked", "approval-pending", "approval-unavailable", "running"].includes(details?.status)
      let text
      if (!open) {
        const payload = {
          ...base(ctx),
          cwd: session(ctx.sessionId).cwd || event.cwd || process.cwd(),
          tool_use_id: event.toolCallId,
          tool_name: toolName(event.toolName),
          tool_input: event.args,
        }
        // A command that exits non-zero is "completed", not an error, to OpenClaw.
        const code = details?.exitCode
        const failed = event.isError || (typeof code === "number" && code !== 0)
        text = context(
          await hook(
            "post-tool",
            failed
              ? { ...payload, error: textOf(event.result.content) || "tool failed" }
              : { ...payload, tool_response: code === 0 ? { success: true, exit_code: 0 } : { success: true } },
          ),
        )
      }
      const notes = [waiting.get(event.toolCallId), text].filter(Boolean).join("\n\n")
      waiting.delete(event.toolCallId)
      if (notes) {
        return { result: { ...event.result, content: [...event.result.content, { type: "text", text: notes }] } }
      }
    }),
    { runtimes: ["openclaw"] },
  )

  // OpenClaw ignores "revise" once the run has started a command . Reflector then asks
  // again with the next prompt.
  api.on(
    "before_agent_finalize",
    safely(async (event, ctx) => {
      if (!ctx.sessionId) return
      const state = session(ctx.sessionId)
      const messages = event.messages || []
      const asked = messages.findLastIndex((message) => message?.role === "user")
      const said = messages
        .slice(asked + 1)
        .filter((message) => message?.role === "assistant")
        .map((message) => textOf(message.content))
        .filter(Boolean)
      const out = await hook("stop", {
        ...base(ctx),
        last_assistant_message: said.join("\n") || event.lastAssistantMessage || "",
        // The messages apart too: only the last may speak for the user.
        turn_messages: said.length ? said : undefined,
        stop_hook_active: state.asked,
      })
      if (out?.systemMessage) api.logger?.info?.(out.systemMessage)
      if (out?.decision !== "block" || state.asked) return
      state.asked = true
      return { action: "revise", reason: out.reason }
    }),
  )

  api.on(
    "session_end",
    safely(async (event, ctx) => {
      if (event.reason === "compaction") {
        if (event.nextSessionId) aliases.set(event.nextSessionId, root(event.sessionId))
        return
      }
      await hook("session-end", { ...base({ ...ctx, sessionId: event.sessionId }), reason: event.reason })
      sessions.delete(root(event.sessionId))
    }),
  )
}

export default { id: "reflector", name: "Reflector", register }
