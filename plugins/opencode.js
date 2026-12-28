// Reflector for OpenCode and Kilo Code. Written by `reflector install`, which fills in the two
// constants. It turns the harness's events into hook calls and applies the answers. A failure here
// is swallowed: Reflector must never stop the agent.
import { spawn } from "node:child_process"

const BINARY = __REFLECTOR_BINARY__
const PLATFORM = __REFLECTOR_PLATFORM__

function hook(name, payload) {
  return new Promise((resolve) => {
    let out = ""
    try {
      const child = spawn(BINARY, ["hook", name, "--platform", PLATFORM], { stdio: ["pipe", "pipe", "ignore"], timeout: 10000 })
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

/** What the shell tool printed and whether it failed, from either plugin API's result. */
function failure(status, output, exitCode, message) {
  if (status === "error") return String(message || output || "tool failed")
  if (typeof exitCode === "number" && exitCode !== 0) return String(output || `exit code ${exitCode}`)
  return undefined
}

/** The state of the sessions this process has seen, and the calls into the binary. */
function reflector(directory) {
  const sessions = new Map()
  const parents = new Map()

  const session = (id) => {
    const root = parents.get(id) || id
    let state = sessions.get(root)
    if (!state) sessions.set(root, (state = { id: root, started: false, notes: [], said: [], asked: false }))
    return state
  }
  const base = (id) => {
    const root = parents.get(id) || id
    return { session_id: root, cwd: directory, ...(root === id ? {} : { agent_id: id }) }
  }
  const keep = (id, text) => {
    const state = session(id)
    if (!text || state.notes.includes(text)) return
    state.notes.push(text)
    while (state.notes.length > 8 || (state.notes.length > 1 && state.notes.join("\n\n").length > 9000)) state.notes.shift()
  }

  return {
    child(id, parent) {
      if (parent) parents.set(id, parents.get(parent) || parent)
    },
    session,
    /** Text the model should see with its next request. */
    notes(id) {
      return session(id).notes.join("\n\n")
    },
    async prompt(id, text) {
      if (parents.has(id)) return
      const state = session(id)
      state.said = []
      state.asked = false
      if (!state.started) {
        state.started = true
        keep(id, context(await hook("session-start", { ...base(id), source: "resume" })))
      }
      keep(id, context(await hook("user-prompt", { ...base(id), prompt: text })))
    },
    /** Returns the reason to refuse the call, if any. */
    async before(id, call, tool, input) {
      const out = await hook("pre-tool", { ...base(id), tool_use_id: call, tool_name: tool, tool_input: input })
      keep(id, context(out))
      return denial(out)
    },
    async after(id, call, tool, input, error) {
      const payload = { ...base(id), tool_use_id: call, tool_name: tool, tool_input: input }
      keep(
        id,
        context(
          await hook("post-tool", error === undefined ? { ...payload, tool_response: { success: true } } : { ...payload, error }),
        ),
      )
    },
    said(id, text) {
      if (text) session(id).said.push(text)
    },
    /** Ends a turn. Returns what to send the agent to keep it going, if anything. */
    async stop(id, lastMessage) {
      if (parents.has(id)) return
      const state = session(id)
      const said = state.said.join("\n") || lastMessage || ""
      const out = await hook("stop", { ...base(id), last_assistant_message: said, stop_hook_active: state.asked })
      if (out?.decision !== "block" || state.asked) return
      state.asked = true
      return out.reason
    },
  }
}

// ---------------------------------------------------------------- OpenCode 2

async function setup(ctx) {
  const core = reflector(ctx.location?.directory || process.cwd())

  await ctx.session.hook("prompt", async (event) => {
    await core.prompt(event.sessionID, event.prompt?.text || "")
  })
  await ctx.session.hook("context", (event) => {
    const notes = core.notes(event.sessionID)
    if (notes) event.system.push({ type: "text", text: notes })
  })
  await ctx.tool.hook("execute.before", async (event) => {
    const reason = await core.before(event.sessionID, event.id, event.tool, event.input)
    if (reason) throw new Error(reason)
  })
  await ctx.tool.hook("execute.after", async (event) => {
    const output = event.result?.output
    const error = failure(event.status, output?.output, output?.exitCode, event.error?.message)
    await core.after(event.sessionID, event.id, event.tool, event.input, error)
  })
  await ctx.session.hook("experimental.idle", async (event) => {
    // The event stream is delivered on its own; give the last words a moment to arrive.
    await new Promise((resolve) => setTimeout(resolve, 100))
    const reason = await core.stop(event.sessionID)
    if (reason) await ctx.session.synthetic({ sessionID: event.sessionID, text: reason, delivery: "steer" })
  })
  ;(async () => {
    try {
      for await (const event of ctx.event.subscribe({})) {
        if (event.type === "session.text.ended") core.said(event.data.sessionID, event.data.text)
        if (event.type === "session.created") core.child(event.data.sessionID, event.data.info?.parentID || event.data.parentID)
      }
    } catch {
      /* the stream ends with the server */
    }
  })()
}

// ---------------------------------------------------------------- OpenCode 1 and Kilo Code

async function server({ directory, client }) {
  const core = reflector(directory || process.cwd())
  const messages = new Map()

  return {
    "chat.message": async ({ sessionID }, { parts }) => {
      const text = parts
        .filter((part) => part.type === "text" && !part.synthetic)
        .map((part) => part.text)
        .join("\n")
      if (text) await core.prompt(sessionID, text)
    },
    "experimental.chat.system.transform": async ({ sessionID }, { system }) => {
      const notes = sessionID ? core.notes(sessionID) : ""
      if (notes) system.push(notes)
    },
    "tool.execute.before": async ({ tool, sessionID, callID }, { args }) => {
      const reason = await core.before(sessionID, callID, tool, args)
      if (reason) throw new Error(reason)
    },
    "tool.execute.after": async ({ tool, sessionID, callID, args }, result) => {
      const error = failure("completed", result?.output, result?.metadata?.exit)
      await core.after(sessionID, callID, tool, args, error)
    },
    event: async ({ event }) => {
      const properties = event.properties || {}
      if (event.type === "session.created") core.child(properties.info?.id, properties.info?.parentID)
      if (event.type === "message.updated") messages.set(properties.info?.id, properties.info?.role)
      if (event.type === "message.part.updated") {
        const part = properties.part || {}
        if (part.type === "text" && part.time?.end && messages.get(part.messageID) === "assistant") {
          core.said(part.sessionID, part.text)
        }
        // A call that could not run at all never reaches "tool.execute.after".
        if (part.type === "tool" && part.state?.status === "error") {
          await core.after(part.sessionID, part.callID, part.tool, part.state.input, String(part.state.error))
        }
      }
      if (event.type === "session.idle") {
        const reason = await core.stop(properties.sessionID)
        if (reason) {
          await client.session.prompt({ path: { id: properties.sessionID }, body: { parts: [{ type: "text", text: reason, synthetic: true }] } })
        }
      }
    },
  }
}

export default { id: "reflector", setup, server }
