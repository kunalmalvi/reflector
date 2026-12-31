"""A scripted model server for end-to-end tests, speaking the four protocols agent CLIs use.

Anthropic Messages, OpenAI Responses, OpenAI Chat Completions, Gemini `generateContent` and the
service Kiro CLI calls. The script sees the whole conversation as text plus the number of tool results since the newest user
prompt, and answers with text, a shell command, or both.
"""

import json
import struct
import subprocess
import sys
import threading
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SHELL_TOOLS = ("Bash", "PowerShell", "bash", "powershell", "shell", "exec_command", "shell_command",
               "local_shell", "run_shell_command", "run_command", "run_terminal_command", "execute_bash",
               "execute_command", "terminal", "Execute", "exec", "run_commands", "pwsh")
COMMAND_ARGS = ("command", "cmd", "CommandLine", "commands")


def texts(value):
    """Every string inside a request, so checks do not depend on an API's nesting."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for item in value.values():
            yield from texts(item)
    elif isinstance(value, list):
        for item in value:
            yield from texts(item)


def shell_call(tools, command):
    """(tool name, arguments) for the shell tool among `tools`: [(name, JSON schema)]."""
    for name, schema in sorted(tools, key=lambda t: SHELL_TOOLS.index(t[0]) if t[0] in SHELL_TOOLS else 99):
        if name not in SHELL_TOOLS:
            continue
        properties = {k.lower(): (k, v) for k, v in (schema or {}).get("properties", {}).items()}
        for wanted in COMMAND_ARGS:
            if wanted.lower() in properties:
                key, spec = properties[wanted.lower()]
                if str(spec.get("type", "")).lower() == "array":
                    value = ["bash", "-lc", command] if key == "command" else [command]
                else:
                    value = command
                arguments = {key: value}
                # Fill the other required arguments some CLIs insist on.
                for required in (schema or {}).get("required", []):
                    if required in arguments:
                        continue
                    wanted_spec = schema["properties"].get(required) or {}
                    kind = str(wanted_spec.get("type", "string")).lower()
                    arguments[required] = {"boolean": False, "integer": 10000, "number": 10000,
                                           "array": [], "object": {}}.get(kind, "list files")
                    if wanted_spec.get("enum"):  # OpenHands requires a `security_risk` level
                        arguments[required] = wanted_spec["enum"][0]
                return name, arguments
        return name, {"command": command}
    sys.exit(f"FAIL no shell tool offered: {[name for name, _ in tools]}")


class Conversation:
    """One request, whatever the protocol."""

    def __init__(self, protocol, body, path):
        self.protocol, self.body, self.path = protocol, body, path
        self.tools, self.turns = [], []  # turns: (kind, strings) with kind user|assistant|result|system
        getattr(self, "_" + protocol)(body)

    def _messages(self, body):
        self.tools = [(t.get("name"), t.get("input_schema")) for t in body.get("tools", [])]
        for message in body.get("messages", []):
            content = message.get("content")
            parts = content if isinstance(content, list) else [{"type": "text", "text": content}]
            results = [p for p in parts if p.get("type") == "tool_result"]
            others = [p for p in parts if p.get("type") != "tool_result"]
            for part in results:
                self.turns.append(("result", list(texts(part))))
            if others:
                self.turns.append((message.get("role"), list(texts(others))))

    def _responses(self, body):
        for tool in body.get("tools", []):
            if tool.get("type") == "namespace":
                self.tools += [(t.get("name"), t.get("parameters")) for t in tool.get("tools", [])]
            else:
                self.tools.append((tool.get("name") or tool.get("type"), tool.get("parameters")))
        items = body.get("input", [])
        if isinstance(items, str):
            items = [{"type": "message", "role": "user", "content": items}]
        for item in items:
            kind = item.get("type", "message")
            if kind in ("function_call_output", "custom_tool_call_output", "local_shell_call_output"):
                self.turns.append(("result", list(texts(item))))
            elif kind == "message":
                self.turns.append((item.get("role"), list(texts(item.get("content")))))

    def _chat(self, body):
        self.tools = [(t.get("function", {}).get("name"), t.get("function", {}).get("parameters"))
                      for t in body.get("tools", [])]
        for message in body.get("messages", []):
            role = message.get("role")
            kind = "result" if role in ("tool", "function") else role
            self.turns.append((kind, list(texts(message.get("content")))))

    def _gemini(self, body):
        for group in body.get("tools", []):
            for f in group.get("functionDeclarations", []):
                self.tools.append((f.get("name"), f.get("parameters") or f.get("parametersJsonSchema")))
        self.turns.append(("system", list(texts(body.get("systemInstruction")))))
        for content in body.get("contents", []):
            parts = content.get("parts", [])
            for part in parts:
                if "functionResponse" in part:
                    self.turns.append(("result", list(texts(part))))
                elif "text" in part:
                    self.turns.append(("user" if content.get("role") == "user" else "assistant", [part["text"]]))

    def _kiro(self, body):
        state = body.get("conversationState") or {}
        for message in [*state.get("history", []), state.get("currentMessage") or {}]:
            user, reply = message.get("userInputMessage"), message.get("assistantResponseMessage")
            if user:
                context = user.get("userInputMessageContext") or {}
                for result in context.get("toolResults") or []:
                    self.turns.append(("result", list(texts(result.get("content")))))
                if user.get("content"):
                    self.turns.append(("user", [user["content"]]))
                for tool in context.get("tools") or []:
                    spec = tool.get("toolSpecification") or {}
                    self.tools.append((spec.get("name"), (spec.get("inputSchema") or {}).get("json")))
            elif reply:
                self.turns.append(("assistant", [reply.get("content") or ""]))

    @property
    def text(self):
        return "\n".join(t for _, strings in self.turns for t in strings)

    def results_since(self, markers):
        """Tool results after the newest user turn that holds one of `markers`."""
        count = 0
        for kind, strings in self.turns:
            if kind == "user" and any(m in s for s in strings for m in markers):
                count = 0
            count += kind == "result"
        return count


def protocol_of(path):
    if "count_tokens" in path or ":countTokens" in path:
        return "count"
    if ":generateContent" in path or ":streamGenerateContent" in path:
        return "gemini"
    if path.split("?")[0].endswith("/messages"):
        return "messages"
    if path.split("?")[0].endswith("/responses"):
        return "responses"
    if path.split("?")[0].endswith("/chat/completions"):
        return "chat"
    return None


# ------------------------------------------------------------------ replies


def messages_events(text, call, body, number):
    message = {"id": f"msg_{number}", "type": "message", "role": "assistant", "model": body.get("model", "m"),
               "content": [], "stop_reason": None, "stop_sequence": None,
               "usage": {"input_tokens": 1, "output_tokens": 1}}
    yield "message_start", {"type": "message_start", "message": message}
    blocks = []
    if text is not None:
        blocks.append(({"type": "text", "text": ""}, {"type": "text_delta", "text": text}))
    if call:
        blocks.append(({"type": "tool_use", "id": f"toolu_{number}", "name": call[0], "input": {}},
                       {"type": "input_json_delta", "partial_json": json.dumps(call[1])}))
    for index, (block, delta) in enumerate(blocks):
        yield "content_block_start", {"type": "content_block_start", "index": index, "content_block": block}
        yield "content_block_delta", {"type": "content_block_delta", "index": index, "delta": delta}
        yield "content_block_stop", {"type": "content_block_stop", "index": index}
    stop = "tool_use" if call else "end_turn"
    yield "message_delta", {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
                            "usage": {"output_tokens": 1}}
    yield "message_stop", {"type": "message_stop"}


def messages_reply(text, call, body, number):
    content = [{"type": "text", "text": text}] if text is not None else []
    if call:
        content.append({"type": "tool_use", "id": f"toolu_{number}", "name": call[0], "input": call[1]})
    return {"id": f"msg_{number}", "type": "message", "role": "assistant", "model": body.get("model", "m"),
            "content": content, "stop_reason": "tool_use" if call else "end_turn",
            "usage": {"input_tokens": 1, "output_tokens": 1}}


def responses_parts(text, call, number):
    items = []
    if text is not None:
        items.append({"type": "message", "id": f"msg_{number}", "role": "assistant", "status": "completed",
                      "content": [{"type": "output_text", "text": text, "annotations": []}]})
    if call:
        items.append({"type": "function_call", "id": f"fc_{number}", "call_id": f"call_{number}", "name": call[0],
                      "arguments": json.dumps(call[1]), "status": "completed"})
    usage = {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
             "input_tokens_details": {"cached_tokens": 0}, "output_tokens_details": {"reasoning_tokens": 0}}
    response = {"id": f"resp_{number}", "object": "response", "status": "completed", "output": items, "usage": usage}
    return items, response


def responses_events(text, call, body, number):
    items, response = responses_parts(text, call, number)
    sequence = 0

    def event(name, **data):
        nonlocal sequence
        sequence += 1
        return name, {"type": name, "sequence_number": sequence, **data}

    yield event("response.created", response={**response, "status": "in_progress", "output": []})
    for index, item in enumerate(items):
        if item["type"] == "message":
            part = item["content"][0]
            yield event("response.output_item.added", output_index=index, item={**item, "content": []})
            yield event("response.content_part.added", item_id=item["id"], output_index=index, content_index=0,
                        part={**part, "text": ""})
            yield event("response.output_text.delta", item_id=item["id"], output_index=index, content_index=0,
                        delta=part["text"])
            yield event("response.output_text.done", item_id=item["id"], output_index=index, content_index=0,
                        text=part["text"])
            yield event("response.content_part.done", item_id=item["id"], output_index=index, content_index=0,
                        part=part)
        else:
            yield event("response.output_item.added", output_index=index, item={**item, "arguments": ""})
            yield event("response.function_call_arguments.delta", item_id=item["id"], output_index=index,
                        delta=item["arguments"])
            yield event("response.function_call_arguments.done", item_id=item["id"], output_index=index,
                        arguments=item["arguments"])
        yield event("response.output_item.done", output_index=index, item=item)
    yield event("response.completed", response=response)


def chat_reply(text, call, body, number):
    message = {"role": "assistant", "content": text}
    if call:
        message["tool_calls"] = [{"id": f"call_{number}", "type": "function",
                                  "function": {"name": call[0], "arguments": json.dumps(call[1])}}]
    return {"id": f"chatcmpl-{number}", "object": "chat.completion", "created": 1700000000,
            "model": body.get("model", "m"),
            "choices": [{"index": 0, "message": message, "finish_reason": "tool_calls" if call else "stop"}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}}


def chat_events(text, call, body, number):
    base = {"id": f"chatcmpl-{number}", "object": "chat.completion.chunk", "created": 1700000000,
            "model": body.get("model", "m")}

    def chunk(delta, finish=None):
        return None, {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}

    yield chunk({"role": "assistant", "content": ""})
    if text is not None:
        yield chunk({"content": text})
    if call:
        yield chunk({"tool_calls": [{"index": 0, "id": f"call_{number}", "type": "function",
                                     "function": {"name": call[0], "arguments": ""}}]})
        yield chunk({"tool_calls": [{"index": 0, "function": {"arguments": json.dumps(call[1])}}]})
    yield chunk({}, "tool_calls" if call else "stop")
    if (body.get("stream_options") or {}).get("include_usage"):
        yield None, {**base, "choices": [], "usage": {"prompt_tokens": 1, "completion_tokens": 1,
                                                      "total_tokens": 2}}


def gemini_reply(text, call, body, number):
    parts = [{"text": text}] if text is not None else []
    if call:
        parts.append({"functionCall": {"name": call[0], "args": call[1], "id": f"call_{number}"}})
    return {"candidates": [{"content": {"role": "model", "parts": parts}, "finishReason": "STOP", "index": 0}],
            "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2},
            "modelVersion": "fake", "responseId": f"r{number}"}


# ------------------------------------------------------------------ Kiro

KIRO_MODEL = {"modelId": "fake-model", "modelName": "Fake"}


def event_frame(kind, payload):
    """One message of an AWS event stream."""
    headers = b""
    for name, value in ((":message-type", "event"), (":event-type", kind), (":content-type", "application/json")):
        headers += bytes([len(name)]) + name.encode() + b"\x07" + struct.pack(">H", len(value)) + value.encode()
    body = json.dumps(payload).encode()
    prelude = struct.pack(">II", 16 + len(headers) + len(body), len(headers))
    message = prelude + struct.pack(">I", zlib.crc32(prelude)) + headers + body
    return message + struct.pack(">I", zlib.crc32(message))


def kiro_stream(text, call, number):
    out = b""
    if text is not None:
        out += event_frame("assistantResponseEvent", {"content": text})
    if call:
        use = {"toolUseId": f"tooluse_{number}", "name": call[0]}
        out += event_frame("toolUseEvent", {**use, "input": json.dumps(call[1]), "stop": False})
        out += event_frame("toolUseEvent", {**use, "stop": True})
    return out + event_frame("metadataEvent", {"stopReason": "TOOL_USE" if call else "END_TURN"})


def serve(decide):
    """Starts the server. `decide(conversation)` returns (text or None, command or None).

    Returns (url, the list of conversations received so far).
    """
    seen = []

    class Model(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def send_json(self, value, status=200):
            data = json.dumps(value).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            models = [{"id": "fake-model", "object": "model", "name": "models/fake-model",
                       "supportedGenerationMethods": ["generateContent", "streamGenerateContent"]}]
            self.send_json({"object": "list", "data": models, "models": models})

        def do_HEAD(self):
            self.send_response(200)
            self.end_headers()

        def send_bytes(self, data, kind):
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def kiro(self, target, body):
            if target == "ListAvailableModels":
                return self.send_json({"models": [KIRO_MODEL], "defaultModel": KIRO_MODEL})
            if target != "GenerateAssistantResponse":
                return self.send_json({})
            conversation = Conversation("kiro", body, self.path)
            number = len(seen) + 1
            if conversation.tools:
                seen.append(conversation)
                text, command = decide(conversation)
            else:  # the request for a session title
                text, command = "ok", None
            call = command if isinstance(command, tuple) else None
            if call is None and command is not None:
                call = shell_call(conversation.tools, command)
            self.send_bytes(kiro_stream(text, call, number), "application/vnd.amazon.eventstream")

        def do_POST(self):
            raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            encoding = self.headers.get("Content-Encoding")
            if encoding == "zstd":
                raw = subprocess.run(["zstd", "-d"], input=raw, capture_output=True, check=True).stdout
            elif encoding == "gzip":
                import gzip
                raw = gzip.decompress(raw)
            body = json.loads(raw or b"{}")
            target = self.headers.get("X-Amz-Target", "")
            if target.startswith("Kiro"):
                return self.kiro(target.rsplit(".", 1)[-1], body)
            protocol = protocol_of(self.path)
            if protocol == "count":
                return self.send_json({"input_tokens": 1, "totalTokens": 1})
            if protocol is None:
                return self.send_json({})
            conversation = Conversation(protocol, body, self.path)
            number = len(seen) + 1
            if conversation.tools:
                seen.append(conversation)
                text, command = decide(conversation)
            else:  # side requests such as titles and summaries
                text, command = "ok", None
            if isinstance(command, tuple):  # (tool name, arguments) for a tool other than the shell
                call = command
            else:
                call = shell_call(conversation.tools, command) if command is not None else None
            stream = body.get("stream") or ":streamGenerateContent" in self.path
            if not stream:
                reply = {"messages": messages_reply, "chat": chat_reply, "gemini": gemini_reply,
                         "responses": lambda t, c, b, n: responses_parts(t, c, n)[1]}[protocol]
                return self.send_json(reply(text, call, body, number))
            if protocol == "gemini":
                events = [(None, gemini_reply(text, call, body, number))]
            else:
                events = {"messages": messages_events, "responses": responses_events,
                          "chat": chat_events}[protocol](text, call, body, number)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Connection", "close")
            self.end_headers()
            for name, data in events:
                head = f"event: {name}\n" if name else ""
                self.wfile.write(f"{head}data: {json.dumps(data)}\n\n".encode())
            if protocol == "chat":
                self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()

    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_address[1]}", seen
