// Run by plugins.rs: node plugins.mjs <reflector binary> <directory with the plugins filled in>
import assert from "node:assert/strict"
import { existsSync, readFileSync, utimesSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { pathToFileURL } from "node:url"

const [dir] = process.argv.slice(2)
const data = process.env.REFLECTOR_DATA_DIR
const load = async (name) => (await import(pathToFileURL(join(dir, name)).href)).default
const state = (id) => JSON.parse(readFileSync(join(data, "sessions", `${id}.json`), "utf8"))

// ---------------------------------------------------------------- OpenCode

const opencode = await load("opencode.mjs")
const client = { session: { prompt: async () => Promise.reject(new Error("server connection reset")) } }
const hooks = await opencode.server({ directory: dir, client })
const say = (sessionID, text) => hooks["chat.message"]({ sessionID }, { parts: [{ type: "text", text }] })
const args = { command: "npm test" }
const before = (callID) => hooks["tool.execute.before"]({ tool: "bash", sessionID: "s1", callID }, { args })
const after = (callID) =>
  hooks["tool.execute.after"]({ tool: "bash", sessionID: "s1", callID, args }, { output: "Error: missing script: test", metadata: { exit: 1 } })

// A session made in this process is new, so old ones are pruned.
const old = (name) => {
  const file = join(data, "sessions", `${name}.json`)
  writeFileSync(file, JSON.stringify({ session_id: name, mistakes: [] }))
  const then = new Date(Date.now() - 10 * 86400e3)
  utimesSync(file, then, then)
  return file
}
await say("first", "hello")
const kept = old("kept")
await say("continued", "hello")
assert.ok(existsSync(kept), "a continued session must not prune")
await hooks.event({ event: { type: "session.created", properties: { info: { id: "s1" } } } })
await say("s1", "run the tests")
assert.ok(!existsSync(kept), "a new session prunes")

// The call Reflector refuses is not the agent's mistake.
for (const id of ["a", "b"]) {
  await before(id).catch(() => {})
  await after(id)
}
const mistakes = state("s1").mistakes.length
const refusal = await before("c").then(
  () => assert.fail("preflight=block did not refuse"),
  (error) => error.message,
)
const part = { type: "tool", sessionID: "s1", callID: "c", tool: "bash", state: { status: "error", input: args, error: refusal } }
await hooks.event({ event: { type: "message.part.updated", properties: { part } } })
assert.equal(state("s1").mistakes.length, mistakes)

// A failing client call stays inside the handler.
for (let i = 0; i < 3; i++) await say("s2", "no, that's wrong, use pnpm")
await hooks.event({ event: { type: "session.idle", properties: { sessionID: "s2" } } })
await hooks["chat.message"]({ sessionID: "s2" }, {})

// ---------------------------------------------------------------- Cline, with a binary that is slow

const cline = await load("cline.mjs")
cline.setup({}, { session: { sessionId: "c1" }, cwd: dir, emitEvent() {} })
const snapshot = { conversationId: "c1", messages: [{ role: "user", content: "go" }] }
const commands = Array.from({ length: 20 }, (_, i) => `ls dir${i}`)
const toolCall = { toolCallId: "t", toolName: "run_commands" }
const output = commands.map((_, i) => ({ success: i < 19, result: `boom ${i}`, error: "x" }))
for (const [name, event] of [
  ["beforeRun", () => cline.hooks.beforeRun({ snapshot })],
  ["beforeTool", () => cline.hooks.beforeTool({ snapshot, toolCall, input: { commands } })],
  ["afterTool", () => cline.hooks.afterTool({ snapshot, toolCall, input: { commands }, result: { output } })],
]) {
  const started = Date.now()
  await event()
  assert.ok(Date.now() - started < 3000, `${name} took ${Date.now() - started} ms; Cline allows 3 s`)
}
// The one failure was reported first, so it was not lost to the time limit.
assert.match(readFileSync(join(dir, "slow.log"), "utf8").split("post-tool")[1], /boom 19/)

// The summary of a finished task belongs to the last message, so a line there still counts.
snapshot.messages.push({ role: "assistant", content: "Reflector rule from here" })
await cline.hooks.beforeTool({ snapshot, toolCall: { toolCallId: "s", toolName: "submit_and_exit" }, input: { summary: "All done." } })
assert.match(readFileSync(join(dir, "slow.log"), "utf8"), /"turn_messages":\["Reflector rule from here\\nAll done\."\]/)
