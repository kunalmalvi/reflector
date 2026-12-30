// Reflector for Cline CLI. Written by `reflector install`, which fills in the two constants. It turns
// Cline's plugin hooks into hook calls and applies the answers. A failure here is swallowed:
// Reflector must never stop the agent.
import { spawn } from "node:child_process"

const BINARY = __REFLECTOR_BINARY__
const PLATFORM = __REFLECTOR_PLATFORM__

// Cline gives a plugin hook 3 seconds. Every call of the binary that one of them makes, together,
// gets less than that; what is left over when the time is up is not reported.
const BUDGET = 2500
const deadline = () => Date.now() + BUDGET

function hook(name, payload, until = deadline()) {
  return new Promise((resolve) => {
    const timeout = until - Date.now()
    if (timeout < 50) return resolve({})
    let out = ""
    try {
      const child = spawn(BINARY, ["hook", name, "--platform", PLATFORM], { stdio: ["pipe", "pipe", "ignore"], timeout })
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
const denial = (out) =>
  out?.hookSpecificOutput?.permissionDecision === "deny" ? out.hookSpecificOutput.permissionDecisionReason : undefined
const textOf = (content) =>
  (Array.isArray(content) ? content : [{ type: "text", text: content }])
    .filter((part) => part?.type === "text")
    .map((part) => part.text)
    .join("\n")

/** What the user typed: Cline wraps it in <user_input mode="..."> and may add a <mode_notice>. */
function promptOf(message) {
  const text = textOf(message?.content).replace(/<mode_notice\b[^>]*>[\s\S]*?<\/mode_notice>/g, "")
  const wrapped = /<user_input\b[^>]*>([\s\S]*?)<\/user_input>/.exec(text)
  return (wrapped ? wrapped[1] : text).trim()
}

const ours = (prompt) => prompt.startsWith("[Reflector]") || prompt.startsWith("Reflector could not save")

// ---------------------------------------------------------------- tools, in Claude Code's shapes
// Cline accepts several input shapes per tool (schemas.ts), and runs several commands or reads
// several files in one call. Each command or file becomes one Claude-shaped call.

function commandsOf(input) {
  const value = input?.commands ?? (input?.args ? input : (input?.command ?? input?.cmd ?? input))
  return [value].flat().map((entry) => (typeof entry === "string" ? entry : [entry?.command, ...(entry?.args ?? [])].join(" ")))
}

function filesOf(input) {
  const value = input?.files ?? input?.file_paths ?? input?.paths ?? input
  return [value].flat().map((entry) => (typeof entry === "string" ? entry : (entry?.path ?? entry?.file_path ?? entry?.filePath)))
}

function claudeCalls(toolName, input) {
  if (toolName === "run_commands") return commandsOf(input).map((command) => ({ tool_name: "Bash", tool_input: { command } }))
  if (toolName === "read_files") return filesOf(input).map((file_path) => ({ tool_name: "Read", tool_input: { file_path } }))
  if (toolName === "editor") {
    const file_path = input?.path
    if (typeof input?.old_text === "string") {
      return [{ tool_name: "Edit", tool_input: { file_path, old_string: input.old_text, new_string: input.new_text } }]
    }
    if (input?.insert_line != null) return [{ tool_name: "Edit", tool_input: { file_path, new_string: input.new_text } }]
    return [{ tool_name: "Write", tool_input: { file_path, content: input?.new_text } }]
  }
  if (toolName === "apply_patch") return [{ tool_name: toolName, tool_input: typeof input === "string" ? { input } : input }]
  return [{ tool_name: toolName, tool_input: input }]
}

function callsOf(toolCall, input) {
  const calls = claudeCalls(toolCall.toolName, input)
  const id = toolCall.toolCallId
  return calls.map((call, index) => ({ ...call, tool_use_id: calls.length > 1 ? `${id}-${index}` : id }))
}

/** A non-zero exit does not mark the tool result as an error: it is `success: false` on the item. */
function failureOf(item) {
  if (item?.success !== false) return undefined
  const printed =
    typeof item.result === "string" ? item.result.replace(/^\[Command (?:exited with code|terminated)[^\]]*\]\n?/, "").trim() : ""
  return printed || String(item.error || "tool failed")
}

/** One entry per call: the error text, or undefined for success. */
function failures(calls, result) {
  const items = [result?.output].flat()
  if (!result?.isError && items.length === calls.length) return items.map(failureOf)
  // The whole call failed, or Cline merged commands: report it once, against the first.
  const output = result?.output
  const error = result?.isError
    ? String(output?.error ?? (typeof output === "string" ? output : JSON.stringify(output)))
    : items.map(failureOf).find(Boolean)
  return calls.map((_, index) => (index === 0 ? error : undefined))
}

// ---------------------------------------------------------------- the plugin
// Cline loads each plugin in its own worker thread for each session, so this state is per session.

const SUBMIT = "submit_and_exit"

let sessionId
let cwd
let emit
let started = false
let asked = false
let submitted = false
let mark = 0 // messages before this index are not part of what Reflector has yet to read
const blocked = new Set()

const base = (snapshot) => ({
  session_id: sessionId || snapshot.conversationId || snapshot.agentId,
  cwd,
  ...(snapshot.parentAgentId ? { agent_id: snapshot.agentId } : {}),
})

/** Ends a turn. Returns what to send the agent to keep it going, if anything. */
async function stop(snapshot, summary) {
  const said = snapshot.messages
    .slice(mark)
    .filter((message) => message.role === "assistant")
    .map((message) => textOf(message.content))
  // The messages apart too: only the last may speak for the user. The summary given when the task
  // is completed belongs to it.
  const turn_messages = [...said.slice(0, -1), [said.at(-1), summary].filter(Boolean).join("\n")].filter(Boolean)
  const out = await hook("stop", {
    ...base(snapshot),
    last_assistant_message: [...said, summary].filter(Boolean).join("\n"),
    turn_messages,
    stop_hook_active: asked,
  })
  if (snapshot.parentAgentId || out?.decision !== "block" || asked) return
  asked = true
  mark = snapshot.messages.length
  return out.reason
}

const hooks = {
  async beforeRun({ snapshot }) {
    if (snapshot.parentAgentId) {
      const text = context(await hook("subagent-start", base(snapshot)))
      return text ? { appendContext: text } : undefined
    }
    const messages = snapshot.messages
    const prompt = promptOf([...messages].reverse().find((message) => message.role === "user"))
    mark = messages.length
    submitted = false
    if (ours(prompt)) return // the reminder queued by afterRun, not something the user typed
    asked = false
    const notes = []
    const until = deadline()
    if (!started) {
      started = true
      const source = messages.some((message) => message.role === "assistant") ? "resume" : "startup"
      notes.push(context(await hook("session-start", { ...base(snapshot), source }, until)))
    }
    notes.push(context(await hook("user-prompt", { ...base(snapshot), prompt }, until)))
    const text = notes.filter(Boolean).join("\n\n")
    if (text) return { appendContext: text }
  },

  async beforeTool({ snapshot, toolCall, input }) {
    // Unattended runs ("yolo") end only through this tool, so refusing it once is one more turn.
    if (toolCall.toolName === SUBMIT) {
      const reason = await stop(snapshot, input?.summary)
      if (reason) return { skip: true, reason: `${reason}\n\nThen call ${SUBMIT} again.` }
      submitted = true
      return
    }
    const notes = []
    const until = deadline()
    for (const call of callsOf(toolCall, input)) {
      const out = await hook("pre-tool", { ...base(snapshot), ...call }, until)
      if (context(out)) notes.push(context(out))
      const reason = denial(out)
      if (reason) {
        blocked.add(toolCall.toolCallId)
        return { skip: true, reason: [...notes, reason].join("\n\n") }
      }
    }
    if (notes.length) return { appendContext: notes.join("\n\n") }
  },

  async afterTool({ snapshot, toolCall, input, result }) {
    // Cline also reports calls this plugin refused; those are not the agent's mistakes.
    if (toolCall.toolName === SUBMIT || blocked.delete(toolCall.toolCallId)) return
    const calls = callsOf(toolCall, input)
    const errors = failures(calls, result)
    const notes = []
    const until = deadline()
    // Failures first: they are what there is to learn from, should the time run out.
    const failedFirst = [...calls.entries()].sort(([a], [b]) => (errors[a] === undefined) - (errors[b] === undefined))
    for (const [index, call] of failedFirst) {
      const error = errors[index]
      const payload = { ...base(snapshot), ...call }
      // Cline marks each command: true means it exited with 0.
      const item = [result?.output].flat()[index]
      // "Proceed while running" resolves as a success although the command has not finished.
      const running = /^\[Command is still running/.test(String(item?.result ?? ""))
      const exited = call.tool_name === "Bash" && item?.success === true && !running
      const response = exited ? { success: true, exit_code: 0 } : { success: true, ...(running ? { interrupted: true } : {}) }
      const out = await hook("post-tool", error === undefined ? { ...payload, tool_response: response } : { ...payload, error }, until)
      if (context(out)) notes.push(context(out))
    }
    if (notes.length) return { appendContext: notes.join("\n\n") }
  },

  // Act and plan mode have no submit tool: the run ends on a plain reply. A queued message gives one
  // more turn in sessions that stay open (TUI, ACP); a one-shot run exits and drops it.
  async afterRun({ snapshot, result }) {
    if (result.status !== "completed" || submitted) return
    const reason = await stop(snapshot)
    if (reason) emit?.("queue_message", { prompt: reason })
  },
}

const safely = (run) => async (event) => {
  try {
    return await run(event)
  } catch {
    return undefined
  }
}

export default {
  name: "reflector",
  manifest: { capabilities: ["hooks"] },
  setup(_api, ctx) {
    sessionId = ctx.session?.sessionId
    cwd = ctx.cwd || ctx.workspaceInfo?.rootPath || process.cwd()
    emit = ctx.emitEvent
  },
  hooks: Object.fromEntries(Object.entries(hooks).map(([name, run]) => [name, safely(run)])),
}
